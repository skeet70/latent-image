use bounded_wait::{until, Timer, Waited};

/// One of the twelve results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Channel(u8);
impl Channel {
    pub(crate) const fn new(number: u32) -> Option<Self> { if number < 12 { Some(Self(number as u8)) } else { None } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Register {
    Control,
    Mode,
    Channels,
    Timing,
    /// A bit per channel that has a result, cleared by writing it.
    Done,
    Interval,
    Result(Channel),
}
impl Register {
    pub(crate) const fn offset(self) -> u32 {
        match self {
            Self::Control => 0x00,
            Self::Mode => 0x04,
            Self::Channels => 0x08,
            Self::Timing => 0x0c,
            Self::Done => 0x24,
            Self::Interval => 0x28,
            Self::Result(channel) => 0x30 + 4 * channel.0 as u32,
        }
    }
}

pub(crate) trait Board: Timer {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    fn delay(&mut self, microseconds: u32);
}

const POWERED: u32 = 0x8000;
const RELEASED: u32 = 0x0004;
const CONVERTING: u32 = 0x0001;
/// Ten channels convert in turn.
const CHANNELS: u32 = 0x3ff;
const REPEATS: u32 = 8;
const TIMING: u32 = 0xff0b_0005;
const INTERVAL: u32 = 16;
/// 100 ms, in ticks. Stock has no limit here: the count it asks for the time starts later.
const FIRST_ROUND: u32 = 10;

/// `Err` if no full round came.
pub(crate) fn start(board: &mut impl Board) -> Result<Waited, Waited> {
    board.write(Register::Control, POWERED);
    board.delay(1);
    for (register, value) in [(Register::Mode, REPEATS), (Register::Channels, CHANNELS), (Register::Timing, TIMING), (Register::Interval, INTERVAL), (Register::Control, POWERED | RELEASED)] {
        board.write(register, value);
    }
    board.delay(2);
    board.write(Register::Control, POWERED | RELEASED | CONVERTING);
    let waited = until(board, FIRST_ROUND, |board| board.read(Register::Done) & CHANNELS == CHANNELS)?;
    board.write(Register::Done, CHANNELS);
    Ok(waited)
}
pub(crate) fn stop(board: &mut impl Board) { board.write(Register::Control, POWERED | RELEASED); }
pub(crate) fn result(board: &mut impl Board, channel: Channel) -> u16 { board.read(Register::Result(channel)) as u16 }
