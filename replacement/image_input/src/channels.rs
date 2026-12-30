use crate::registers::{at_most, field, flag, with, Device, Error, Half, Register};
use bounded_wait::{until, Timer};

/// One of the five channels that move data for the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    /// Commands to the sensor, from memory.
    Commands(Half),
    /// Frames as the sensor delivers them, to memory.
    Raw(Half),
    /// Processed rows, to memory.
    Output,
}
impl Channel {
    pub(crate) const COUNT: usize = 5;
    pub(crate) const fn new(number: u32) -> Option<Self> {
        match number {
            0 => Some(Self::Commands(Half::First)),
            1 => Some(Self::Commands(Half::Second)),
            2 => Some(Self::Raw(Half::First)),
            3 => Some(Self::Raw(Half::Second)),
            4 => Some(Self::Output),
            _ => None,
        }
    }
    pub(crate) const fn index(self) -> usize {
        match self { Self::Commands(half) => half as usize, Self::Raw(half) => 2 + half as usize, Self::Output => 4 }
    }
    const fn interrupt(self) -> Option<Interrupt> {
        match self {
            Self::Commands(_) => None,
            Self::Raw(Half::First) => Some(Interrupt::FirstRaw),
            Self::Raw(Half::Second) => Some(Interrupt::SecondRaw),
            Self::Output => Some(Interrupt::Output),
        }
    }

    #[inline(never)]
    pub(crate) fn acknowledge(self, device: &mut impl Device, causes: Causes) {
        match self {
            Self::Commands(half) => device.write(commands(0x15c, half), causes.0),
            Self::Raw(half) => device.write(raw(0x350, half), causes.0),
            Self::Output => device.write(Register::OUTPUT_CAUSES, (causes.0 & 1) << 28 | causes.0 >> 1),
        }
    }
    /// Whether the end of a transfer raises the channel's interrupt.
    #[inline(never)]
    fn enable_interrupt(self, device: &mut impl Device, on: bool) {
        let register = match self { Self::Commands(half) => commands(0x170, half), Self::Raw(half) => raw(0x354, half), Self::Output => Register::OUTPUT_FORMAT };
        let others = device.read(register);
        device.write(register, match self {
            Self::Output if on => others | OUTPUT_INTERRUPT,
            Self::Output => others & !(OUTPUT_INTERRUPT | OUTPUT_ENABLE),
            _ => with(others, 28, 1, on.into()),
        });
    }
    /// The raw channels run with the frame timing.
    #[inline(never)]
    fn run(self, device: &mut impl Device, on: bool) {
        match (self, on) {
            (Self::Commands(half), _) => device.write(commands(0x154, half), if on { 0x10001 } else { 0 }),
            (Self::Raw(_), _) => {}
            (Self::Output, true) => {
                let others = device.read(Register::OUTPUT_FORMAT);
                device.write(Register::OUTPUT_FORMAT, others | OUTPUT_ENABLE);
                device.write(Register::OUTPUT_START, 1);
            }
            (Self::Output, false) => stop_output(device),
        }
    }
    fn rests(self, device: &mut impl Device) -> bool {
        match self {
            Self::Commands(half) => device.read(commands(0x160, half)) == 0,
            Self::Raw(_) => true,
            Self::Output => device.read(Register::CONTROL) & OUTPUT_RESTS != 0,
        }
    }
}

/// The end of a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interrupt { FirstRaw = 0, SecondRaw = 1, Output = 2 }
impl Interrupt {
    pub(crate) const COUNT: usize = 3;
    /// Takes the interrupt. Whether its caller is to hear of it.
    pub(crate) fn serve(self, device: &mut impl Device, paused: bool) -> bool {
        let channel = match self { Self::FirstRaw => Channel::Raw(Half::First), Self::SecondRaw => Channel::Raw(Half::Second), Self::Output => Channel::Output };
        if paused && self != Self::Output { return false; }
        channel.acknowledge(device, Causes::DONE);
        true
    }
}
const OUTPUT_RESTS: u32 = 1 << 1;
const OUTPUT_ENABLE: u32 = 1 << 14;
const OUTPUT_INTERRUPT: u32 = 1 << 15;
const fn commands(first: u16, half: Half) -> Register { Register::repeated(first, 0x100, half as usize) }
const fn raw(first: u16, half: Half) -> Register { Register::repeated(first, 0x1c, half as usize) }

pub(crate) fn stop_commands(device: &mut impl Device, half: Half) { device.write(commands(0x150, half), 0); }

pub(crate) fn stop_output(device: &mut impl Device) {
    let others = device.read(Register::CONTROL);
    device.write(Register::CONTROL, others & !OUTPUT_RESTS);
}

/// The interrupt causes a channel reports, bits 0 to 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Causes(u32);
impl Causes {
    pub(crate) const DONE: Self = Self(1);
    pub(crate) const ALL: Self = Self(7);
}

/// The settings of a memory channel in stock's order. What a word does not name, a channel does not take.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct MemoryWords { order: u32, burst: u32, address: u32, second: u32, limit: u32, option: u8 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Memory {
    Commands { half: Half, order: u32, burst: u32, address: u32, second: u32, option: u32 },
    Raw { half: Half, bit0: bool, burst: u32, address: u32, limit: u32, option: u32 },
}
impl Memory {
    pub(crate) fn commands(channel: Channel, words: &MemoryWords) -> Result<Self, Error> {
        let Channel::Commands(half) = channel else { return Err(Error::Handle) };
        let order = at_most(words.order, 3).ok_or(Error::Argument)?;
        let burst = at_most(words.burst, BURSTS).ok_or(Error::Argument)?;
        Ok(Self::Commands { half, order, burst, address: words.address & 0x3fff_fffc, second: words.second & 0x3fff_fffc, option: words.option.into() })
    }
    pub(crate) fn raw(channel: Channel, words: &MemoryWords) -> Result<Self, Error> {
        let Channel::Raw(half) = channel else { return Err(Error::Handle) };
        let burst = at_most(words.burst, BURSTS).ok_or(Error::Argument)?;
        let bit0 = match words.order { 1 => false, 2 => true, _ => return Err(Error::Argument) };
        Ok(Self::Raw { half, bit0, burst, address: words.address & 0x3fff_fff0, limit: words.limit & 0x7fff_fff0, option: words.option.into() })
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        match self {
            Self::Commands { half, order, burst, address, second, option } => {
                // 0x10c bytes apart, as stock has it, where the channel's other registers are 0x100 apart.
                device.write(Register::repeated(0x140, 0x10c, half as usize), option);
                let others = device.read(commands(0x170, half));
                device.write(commands(0x170, half), with(with(others, 12, 2, order), 20, 3, burst));
                device.write(commands(0x174, half), address);
                device.write(commands(0x178, half), second);
            }
            Self::Raw { half, bit0, burst, address, limit, option } => {
                let others = device.read(raw(0x354, half));
                device.write(raw(0x354, half), with(with(others, 0, 8, option), 20, 3, burst));
                device.write(raw(0x35c, half), STOCK_LEFTOVER | u32::from(bit0));
                device.write(raw(0x358, half), address);
                device.write(raw(0x360, half), limit);
            }
        }
    }
}
const BURSTS: u32 = 4;
/// Bits 1 to 31 of `0x35c` at a raw channel's start: stock leaves the return address of its own stack there.
const STOCK_LEFTOVER: u32 = 0x66_2f90;
impl MemoryWords {
    pub(crate) fn read_raw(&mut self, device: &mut impl Device, channel: Channel) -> Result<(), Error> {
        let Channel::Raw(half) = channel else { return Err(Error::Handle) };
        let control = device.read(raw(0x354, half));
        let burst = field(control, 20, 3);
        self.option = control as u8;
        self.burst = if burst <= BURSTS { burst } else { 0 };
        self.order = 1 + (device.read(raw(0x35c, half)) & 1);
        self.address = device.read(raw(0x358, half));
        self.limit = device.read(raw(0x360, half));
        self.second = 0;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct OutputWords { bit24: u32, bit20: u32, bit8: u32, option: u8, width: u16, lines: u16, first_limit: u16, second_limit: u16, stride: u16, address: u32, format: u32, threshold: u8 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Output { switches: u32, line: u32, lines: u32, limits: u32, stride: u32, address: u32, format: u32, threshold: u32 }
impl Output {
    pub(crate) fn parse(channel: Channel, words: &OutputWords) -> Result<Self, Error> {
        if channel != Channel::Output { return Err(Error::Handle); }
        (|| Some(Self {
            switches: u32::from(flag(words.bit24)?) << 24 | u32::from(flag(words.bit20)?) << 20 | u32::from(flag(words.bit8)?) << 8,
            line: at_most(words.width.into(), 0x2000)? << 16 | u32::from(words.option),
            lines: at_most(words.lines.into(), 0x1fff)?,
            limits: at_most(words.first_limit.into(), 0x1fff)? << 16 | at_most(words.second_limit.into(), 0x1fff)?,
            stride: words.stride.into(),
            address: words.address,
            format: at_most(words.format, 4)?,
            threshold: at_most(words.threshold.into(), 0x1f)? << 8 | 0xfb00_0000,
        }))().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        device.write(Register::OUTPUT_CONTROL, self.switches);
        device.write(Register::OUTPUT_LINE, self.line);
        device.write(Register::OUTPUT_LINES, self.lines);
        device.write(Register::OUTPUT_LIMITS, self.limits);
        device.write(Register::OUTPUT_STRIDE, self.stride);
        device.write(Register::OUTPUT_ADDRESS, self.address);
        let others = device.read(Register::OUTPUT_FORMAT);
        device.write(Register::OUTPUT_FORMAT, with(others, 0, 3, self.format));
        device.write(Register::OUTPUT_THRESHOLD, self.threshold);
    }
}

/// What gives a caller the use of a channel or of the block, never 0.
pub(crate) type Handle = u32;
/// The session's handle while nobody holds it.
const NOBODY: u16 = 0xffff;
const LAST_SESSION: u16 = 0x1000;

/// What the block's requests and waits showed, read over USB.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct Telemetry { magic: u32, pub(crate) refused: u32, pub(crate) lost: u32, pub(crate) longest: u32, pub(crate) longest_polls: u32 }
/// "IMI1".
const MAGIC: u32 = 0x3149_4d49;

#[repr(C)]
pub(crate) struct State {
    pub(crate) telemetry: Telemetry,
    handles: [Handle; Channel::COUNT],
    interrupts: [Handle; Interrupt::COUNT],
    session: u16,
    next_session: u16,
    started: [bool; Channel::COUNT],
}
impl State {
    pub(crate) const fn new() -> Self {
        Self {
            telemetry: Telemetry { magic: MAGIC, refused: 0, lost: 0, longest: 0, longest_polls: 0 },
            handles: [0; Channel::COUNT],
            interrupts: [0; Interrupt::COUNT],
            session: NOBODY,
            next_session: 1,
            started: [false; Channel::COUNT],
        }
    }
    /// The new session's handle. The error holds the handle to give out with it, which releases a session nobody holds.
    pub(crate) fn acquire(&mut self) -> Result<Handle, Handle> {
        if self.session != NOBODY { return Err(NOBODY.into()); }
        self.session = self.next_session;
        self.next_session = if self.session == LAST_SESSION { 1 } else { self.session + 1 };
        Ok(self.session.into())
    }
    pub(crate) fn release(&mut self, session: Handle) -> Result<(), Error> {
        if session != u32::from(self.session) { return Err(Error::Handle); }
        self.session = NOBODY;
        Ok(())
    }
    #[inline(never)]
    pub(crate) fn channel(&self, handle: Handle) -> Result<Channel, Error> {
        let index = if handle == 0 { None } else { self.handles.iter().position(|open| *open == handle) };
        index.and_then(|index| Channel::new(index as u32)).ok_or(Error::Handle)
    }
    #[inline(never)]
    pub(crate) fn close(&mut self, handle: Handle) -> Result<(), Error> {
        let channel = self.channel(handle)?;
        self.handles[channel.index()] = 0;
        Ok(())
    }
    fn begin(&mut self, handle: Handle) -> Result<Channel, Error> {
        let channel = self.channel(handle)?;
        if core::mem::replace(&mut self.started[channel.index()], true) { Err(Error::Busy) } else { Ok(channel) }
    }
    fn running(&self, handle: Handle) -> Result<Channel, Error> {
        let channel = self.channel(handle)?;
        if self.started[channel.index()] { Ok(channel) } else { Err(Error::Idle) }
    }
    /// Gives a free channel's place in `handles` a handle no other has.
    pub(crate) fn open(&mut self, channel: Channel, allocate: impl FnOnce(usize, &mut [Handle; Channel::COUNT]) -> bool) -> Result<Handle, Error> {
        if allocate(channel.index(), &mut self.handles) { Ok(self.handles[channel.index()]) } else { Err(Error::Handle) }
    }
}

/// The address of a caller's function, never 0.
pub(crate) type Callback = core::num::NonZeroU32;

/// The block with its interrupts and its state.
pub(crate) trait Board: Device + Timer {
    fn exclusively<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T;
    fn set_callback(&mut self, interrupt: Interrupt, callback: Option<Callback>);
    /// Whether raw frames are kept from their callers.
    fn paused(&mut self) -> bool;
    fn attach_interrupt(&mut self, interrupt: Interrupt) -> Option<Handle>;
    fn detach_interrupt(&mut self, handle: Handle);
}

/// 100 ms, in ticks of 10 ms. No time has been measured on a camera; `Telemetry::longest` measures it.
const LIMIT: u32 = 10;
fn await_device<B: Board>(board: &mut B, ready: impl FnMut(&mut B) -> bool) -> Result<(), Error> {
    let waited = until(board, LIMIT, ready);
    board.exclusively(|state| {
        let telemetry = &mut state.telemetry;
        let took = match waited { Ok(took) => took, Err(took) => { telemetry.lost = telemetry.lost.saturating_add(1); took } };
        telemetry.longest = telemetry.longest.max(took.counts);
        telemetry.longest_polls = telemetry.longest_polls.max(took.polls);
    });
    waited.map(|_| ()).map_err(|_| Error::Failed)
}

#[inline(never)]
pub(crate) fn reset(board: &mut impl Board) -> Result<(), Error> {
    let others = board.read(Register::CONTROL);
    board.write(Register::CONTROL, others & !1);
    await_device(board, |board| board.read(Register::CONTROL) & 1 != 0)
}

/// Starts a channel. Without a callback, and on the command channels, its end raises no interrupt.
#[inline(never)]
pub(crate) fn start(board: &mut impl Board, handle: Handle, callback: Option<Callback>) -> Result<(), Error> {
    let channel = board.exclusively(|state| state.begin(handle))?;
    channel.acknowledge(board, Causes::ALL);
    if let (Some(interrupt), Some(_)) = (channel.interrupt(), callback) {
        board.set_callback(interrupt, callback);
        let Some(attached) = board.attach_interrupt(interrupt) else {
            board.exclusively(|state| state.started[channel.index()] = false);
            return Err(Error::Failed);
        };
        board.exclusively(|state| state.interrupts[interrupt as usize] = attached);
        if interrupt != Interrupt::FirstRaw || !board.paused() { channel.enable_interrupt(board, true); }
    } else {
        channel.enable_interrupt(board, false);
    }
    channel.run(board, true);
    Ok(())
}

/// Stops a channel. One that does not come to rest is given back all the same, with `Error::Failed`.
#[inline(never)]
pub(crate) fn stop(board: &mut impl Board, handle: Handle) -> Result<(), Error> {
    let channel = board.exclusively(|state| state.running(handle))?;
    channel.acknowledge(board, Causes::ALL);
    channel.run(board, false);
    let rested = await_rest(board, channel);
    channel.enable_interrupt(board, false);
    if let Some(interrupt) = channel.interrupt() {
        let attached = board.exclusively(|state| core::mem::take(&mut state.interrupts[interrupt as usize]));
        if attached != 0 {
            board.detach_interrupt(attached);
            board.set_callback(interrupt, None);
        }
    }
    board.exclusively(|state| state.started[channel.index()] = false);
    rested
}
#[inline(never)]
fn await_rest(board: &mut impl Board, channel: Channel) -> Result<(), Error> {
    if let Channel::Raw(_) = channel { return Ok(()); }
    await_device(board, |board| channel.rests(board))
}

/// Sends the output channel's rows to another address. A channel that does not come to rest keeps its old one, stopped.
#[inline(never)]
pub(crate) fn redirect_output(board: &mut impl Board, handle: Handle, address: u32) -> Result<(), Error> {
    let channel = board.exclusively(|state| state.channel(handle))?;
    if channel != Channel::Output { return Err(Error::Handle); }
    channel.acknowledge(board, Causes::ALL);
    channel.run(board, false);
    await_rest(board, channel)?;
    board.write(Register::OUTPUT_ADDRESS, address);
    channel.run(board, true);
    Ok(())
}

/// Lets raw frames reach their callers again, without those that came meanwhile.
#[inline(never)]
pub(crate) fn resume_raw(device: &mut impl Device) {
    for half in [Half::First, Half::Second] { Channel::Raw(half).acknowledge(device, Causes::DONE); }
    Channel::Raw(Half::First).enable_interrupt(device, true);
}
