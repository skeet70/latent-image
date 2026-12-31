use crate::settings::{read, write, CONTROL};
use core::num::NonZeroU32;
use image_blocks::{await_device, with, Error, Half, Handle, Session, Waiting, Waits};
use xm1_saclac_imaging::driver::Isp;

const FORMAT: u16 = 0x880;
const RUN: u16 = 0x884;
const CAUSES: u16 = 0x88c;
const REMAINING: u16 = 0x890;
const MEMORY: u16 = 0x8a0;
const BURST: u16 = 0x8c4;
const DONE: u16 = 0x8f4;
const INTERRUPT: u16 = 0x8f8;

/// One of the two channels that store what the block measures: for exposure and for contrast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Channel(Half);
impl Channel {
    pub(crate) const COUNT: usize = 2;
    pub(crate) const ALL: [Self; Self::COUNT] = [Self(Half::First), Self(Half::Second)];
    pub(crate) fn new(number: u32) -> Option<Self> { Half::new(number).map(Self) }
    pub(crate) const fn index(self) -> usize { self.0 as usize }
    const fn register(self, first: u16) -> u16 { first + 0x100 * self.0 as u16 }

    fn acknowledge(self, isp: &mut impl Isp) {
        write(isp, self.register(CAUSES), 0);
        write(isp, self.register(DONE), 1);
    }
    /// Stock reads the causes before each look at the mark, and the emulator's block refuses a look without that.
    fn acknowledged(self, isp: &mut impl Isp) -> bool {
        let _ = read(isp, self.register(CAUSES));
        read(isp, self.register(DONE)) & 1 == 0
    }
    fn prepare(self, isp: &mut impl Isp) {
        self.acknowledge(isp);
        write(isp, self.register(MEMORY), 0x8000_3000 | match self.0 { Half::First => 0, Half::Second => 4 << 20 });
        write(isp, self.register(INTERRUPT), 0);
        write(isp, self.register(BURST), 2);
    }
    fn rests(self, isp: &mut impl Isp) -> bool { read(isp, self.register(REMAINING)) == 0 }
}

#[repr(C)]
pub(crate) struct State {
    handles: [Handle; Channel::COUNT],
    /// 0 while neither channel has a caller to tell.
    interrupt: Handle,
    pub(crate) session: Session,
    started: [bool; Channel::COUNT],
}
impl State {
    pub(crate) const fn new() -> Self { Self { handles: [0; Channel::COUNT], interrupt: 0, session: Session::new(), started: [false; Channel::COUNT] } }
    pub(crate) fn channel(&self, handle: Handle) -> Result<Channel, Error> {
        Channel::ALL.into_iter().find(|channel| handle != 0 && self.handles[channel.index()] == handle).ok_or(Error::Handle)
    }
    /// Gives a free channel's place in `handles` a handle no other has.
    pub(crate) fn open(&mut self, channel: Channel, allocate: impl FnOnce(usize, &mut [Handle; Channel::COUNT]) -> bool) -> Result<Handle, Error> {
        if allocate(channel.index(), &mut self.handles) { Ok(self.handles[channel.index()]) } else { Err(Error::Handle) }
    }
    #[inline(never)]
    pub(crate) fn close(&mut self, handle: Handle) -> Result<(), Error> {
        let channel = self.channel(handle)?;
        self.handles[channel.index()] = 0;
        Ok(())
    }
}

/// What the block's requests and waits showed, read over USB.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct Telemetry { pub(crate) refused: u32, pub(crate) waits: Waits }
impl Telemetry {
    pub(crate) const fn new() -> Self { Self { refused: 0, waits: Waits::new() } }
}

/// The address of a caller's function, never 0.
pub(crate) type Callback = NonZeroU32;
/// The block with its interrupt and its state.
pub(crate) trait Board: Isp + Waiting {
    fn locked<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T;
    fn callback(&mut self, channel: Channel) -> Option<Callback>;
    fn set_callback(&mut self, channel: Channel, callback: Option<Callback>);
    fn attach_interrupt(&mut self) -> Option<Handle>;
    fn detach_interrupt(&mut self, handle: Handle);
}

/// 100 ms, in ticks of 10 ms. No time has been measured on a camera; `Telemetry::waits` measures it.
const LIMIT: u32 = 10;
/// The same for the interrupt, which holds up every other one.
const ACKNOWLEDGE_LIMIT: u32 = 1;

/// Stops both channels and the block. One that does not come to rest does not keep the other from being stopped.
#[inline(never)]
pub(crate) fn stop_all(board: &mut impl Board) -> Result<(), Error> {
    let stopped = Channel::ALL.map(|channel| {
        write(board, channel.register(RUN), 0);
        await_device(board, LIMIT, |board| channel.rests(board))
    });
    // Stock stores what its stack held above bit 0 of these three, 0 in every recording.
    for channel in Channel::ALL { write(board, channel.register(FORMAT), 0); }
    write(board, CONTROL, 0);
    stopped[0].and(stopped[1])
}

/// Starts a channel. Without a callback its end raises no interrupt.
#[inline(never)]
pub(crate) fn start(board: &mut impl Board, handle: Handle, callback: Option<Callback>) -> Result<(), Error> {
    let (channel, attached) = board.locked(|state| {
        let channel = state.channel(handle)?;
        if core::mem::replace(&mut state.started[channel.index()], true) { Err(Error::Busy) } else { Ok((channel, state.interrupt != 0)) }
    })?;
    channel.prepare(board);
    if callback.is_some() {
        board.set_callback(channel, callback);
        if !attached {
            let Some(interrupt) = board.attach_interrupt() else {
                board.set_callback(channel, None);
                board.locked(|state| state.started[channel.index()] = false);
                return Err(Error::Failed);
            };
            board.locked(|state| state.interrupt = interrupt);
        }
        write(board, channel.register(INTERRUPT), 1 << 28);
    }
    let others = read(board, channel.register(RUN));
    write(board, channel.register(RUN), with(with(others, 16, 1, 0), 0, 1, 1));
    Ok(())
}

/// Stops a channel. One that does not come to rest is given back all the same, with `Error::Failed`.
#[inline(never)]
pub(crate) fn stop(board: &mut impl Board, handle: Handle) -> Result<(), Error> {
    let channel = board.locked(|state| {
        let channel = state.channel(handle)?;
        if state.started[channel.index()] { Ok(channel) } else { Err(Error::Idle) }
    })?;
    let others = read(board, channel.register(RUN));
    write(board, channel.register(RUN), with(with(others, 16, 1, 0), 0, 1, 0));
    let rested = await_device(board, LIMIT, |board| channel.rests(board));
    write(board, channel.register(INTERRUPT), 0);
    board.set_callback(channel, None);
    let unused = board.locked(|state| {
        state.started[channel.index()] = false;
        if state.started.contains(&true) { None } else { Some(core::mem::take(&mut state.interrupt)) }
    });
    if let Some(interrupt) = unused { board.detach_interrupt(interrupt); }
    rested
}

/// Takes the interrupt of both channels, and gives the callers to tell.
pub(crate) fn serve(board: &mut impl Board) -> [Option<Callback>; Channel::COUNT] {
    let callbacks = Channel::ALL.map(|channel| board.callback(channel));
    for channel in Channel::ALL {
        channel.acknowledge(board);
        // `Waits::lost` counts a channel that keeps its mark. Its caller hears of the end all the same.
        let _ = await_device(board, ACKNOWLEDGE_LIMIT, |board| channel.acknowledged(board));
    }
    callbacks
}
