use core::num::NonZeroU32;
use image_blocks::{await_device, with, Error, Half, Handle, Waiting};
use xm1_saclac_imaging::driver::{Bank, Isp, Register};

const CONTROL: u16 = 0x00;
/// Clears the marks it is given.
const CLEAR: u16 = 0xd4;
const INTERRUPT: u16 = 0xd8;
const FRAME_END: u32 = 1;
const EVERY_MARK: u32 = 0x3_3ff1;

/// One of the two channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Channel(Half);
impl Channel {
    pub(crate) const COUNT: usize = 2;
    pub(crate) const ALL: [Self; Self::COUNT] = [Self(Half::First), Self(Half::Second)];
    pub(crate) fn new(number: u32) -> Option<Self> { Half::new(number).map(Self) }
    pub(crate) const fn index(self) -> usize { self.0 as usize }
    pub(crate) const fn bank(self) -> Bank { match self.0 { Half::First => Bank::First, Half::Second => Bank::Second } }
    const fn register(self, offset: u16) -> Register { Register::Mvrec(self.bank(), offset) }
}

/// All zeros as the image is loaded: the block has no start-up.
#[repr(C)]
pub(crate) struct State {
    handles: [Handle; Channel::COUNT],
    /// 0 for a channel without a caller to tell.
    interrupts: [Handle; Channel::COUNT],
    started: [bool; Channel::COUNT],
}
impl State {
    pub(crate) const fn new() -> Self { Self { handles: [0; Channel::COUNT], interrupts: [0; Channel::COUNT], started: [false; Channel::COUNT] } }
    fn check(&self, channel: Channel, handle: Handle) -> Result<(), Error> { if handle != 0 && handle == self.handles[channel.index()] { Ok(()) } else { Err(Error::Handle) } }
    /// Gives a free channel's place in `handles` a handle no other has.
    pub(crate) fn open(&mut self, channel: Channel, allocate: impl FnOnce(&mut Handle) -> bool) -> Result<Handle, Error> {
        let handle = &mut self.handles[channel.index()];
        if allocate(handle) { Ok(*handle) } else { Err(Error::Handle) }
    }
    pub(crate) fn close(&mut self, channel: Channel, handle: Handle) -> Result<(), Error> {
        self.check(channel, handle)?;
        self.handles[channel.index()] = 0;
        Ok(())
    }
}

/// The address of a caller's function, never 0.
pub(crate) type Callback = NonZeroU32;
/// The block with its interrupts and its state.
pub(crate) trait Board: Isp + Waiting {
    fn channels<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T;
    fn set_callback(&mut self, channel: Channel, callback: Option<Callback>);
    fn attach_interrupt(&mut self, channel: Channel) -> Option<Handle>;
    fn detach_interrupt(&mut self, handle: Handle);
}

/// 100 ms, in ticks of 10 ms. No time has been measured on a camera; `Telemetry` measures it.
const LIMIT: u32 = 10;

pub(crate) fn set_bit16(isp: &mut impl Isp, channel: Channel, on: bool) {
    let control = isp.read(channel.register(CONTROL));
    isp.write(channel.register(CONTROL), with(control, 16, 1, on.into()));
}
/// Ends what the channel does. Its bit 0 is set again once it rests.
#[inline(never)]
pub(crate) fn reset(board: &mut impl Board, channel: Channel) -> Result<(), Error> {
    let control = board.read(channel.register(CONTROL));
    board.write(channel.register(CONTROL), with(with(control, 0, 1, 0), 16, 1, 0));
    await_device(board, LIMIT, |board| board.read(channel.register(CONTROL)) & 1 != 0)
}
/// Resets both channels and clears their marks. One that does not come to rest does not keep the other from being reset.
pub(crate) fn reset_all(board: &mut impl Board) -> Result<(), Error> {
    let [first, second] = Channel::ALL.map(|channel| {
        let rested = reset(board, channel);
        board.write(channel.register(CLEAR), EVERY_MARK);
        rested
    });
    first.and(second)
}

/// Lets a channel's end raise its interrupt, for a caller to tell if there is one.
pub(crate) fn start(board: &mut impl Board, channel: Channel, handle: Handle, callback: Option<Callback>) -> Result<(), Error> {
    board.channels(|state| {
        state.check(channel, handle)?;
        if core::mem::replace(&mut state.started[channel.index()], true) { Err(Error::Busy) } else { Ok(()) }
    })?;
    board.write(channel.register(INTERRUPT), FRAME_END);
    if callback.is_none() { return Ok(()); }
    board.set_callback(channel, callback);
    let attached = board.attach_interrupt(channel);
    if attached.is_none() { board.set_callback(channel, None); }
    board.channels(|state| {
        state.interrupts[channel.index()] = attached.unwrap_or(0);
        state.started[channel.index()] = attached.is_some();
    });
    attached.map(|_| ()).ok_or(Error::Failed)
}
pub(crate) fn stop(board: &mut impl Board, channel: Channel, handle: Handle) -> Result<(), Error> {
    let interrupt = board.channels(|state| {
        state.check(channel, handle)?;
        if state.started[channel.index()] { Ok(core::mem::take(&mut state.interrupts[channel.index()])) } else { Err(Error::Idle) }
    })?;
    if interrupt != 0 {
        board.detach_interrupt(interrupt);
        board.set_callback(channel, None);
    }
    board.channels(|state| state.started[channel.index()] = false);
    Ok(())
}

pub(crate) fn acknowledge(isp: &mut impl Isp, channel: Channel) { isp.write(channel.register(CLEAR), FRAME_END); }
