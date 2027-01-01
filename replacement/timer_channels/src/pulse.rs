use crate::owners::{self, Board, Callback, Handle, Refused};
use core::num::NonZeroU32;

pub(crate) const CHANNELS: usize = 12;
const BASE: u32 = 0xfffa_9000;
/// Runs the channels of its lower half that its upper half names.
const SWITCH: u32 = BASE;
/// Four bits for each of channels 0 to 7, and for each of channels 8 to 11. What they choose is not known.
const CHOICES: [u32; 2] = [BASE + 0x10, BASE + 0x18];

/// What stock's callers ask a channel for: the number of a use, each with its channel.
const USES: [u8; 41] = [7, 4, 2, 9, 1, 0, 7, 3, 5, 6, 5, 0, 1, 2, 8, 0, 8, 0, 0, 6, 3, 7, 2, 1, 7, 0, 1, 0, 1, 8, 4, 4, 6, 5, 1, 7, 7, 10, 0, 11, 2];
/// One of the twelve channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Channel(usize);
impl Channel {
    pub(crate) fn of_use(number: u32) -> Option<Self> { USES.get(number as usize).map(|channel| Self((*channel).into())) }
    pub(crate) const fn index(self) -> usize { self.0 }
}
#[derive(Clone, Copy)]
enum Register { Control = 0x0, Level = 0x4, Length = 0x8, Reload = 0xc, Edge = 0x10 }
const fn at(channel: usize, register: Register) -> u32 { BASE + 0x100 + 0x100 * channel as u32 + register as u32 }

/// 24 MHz through a divider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Divider { By1 = 0, By8 = 1, By32 = 2, By128 = 3 }
impl Divider {
    const ALL: [Self; 4] = [Self::By1, Self::By8, Self::By32, Self::By128];
    const fn shift(self) -> u32 { match self { Self::By1 => 0, Self::By8 => 3, Self::By32 => 5, Self::By128 => 7 } }
    /// The longest time of each, in nanoseconds.
    const fn longest(self) -> u64 { match self { Self::By1 => 2_730_624, Self::By8 => 21_844_999, Self::By32 => 87_379_999, Self::By128 => 349_519_999 } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit { Milliseconds, Microseconds, Nanoseconds }
impl Unit { fn new(word: u32) -> Option<Self> { match word { 0 => Some(Self::Milliseconds), 1 => Some(Self::Microseconds), 2 => Some(Self::Nanoseconds), _ => None } } }
/// A 125th, without the runtime's division.
fn per_125(value: u32) -> u32 { (u64::from(value) * 0x1062_4dd3 >> 35) as u32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Time { count: u32, unit: Unit }
impl Time {
    fn nanoseconds(self) -> u64 { u64::from(self.count) * match self.unit { Unit::Milliseconds => 1_000_000, Unit::Microseconds => 1_000, Unit::Nanoseconds => 1 } }
    fn divider(self) -> Option<Divider> {
        let time = self.nanoseconds();
        Divider::ALL.into_iter().find(|divider| time <= divider.longest())
    }
    /// The lower half of the counts, never 0.
    fn counts(self, divider: Divider) -> Option<u16> {
        let whole = match self.unit {
            Unit::Milliseconds => u64::from(self.count) * 24_000,
            Unit::Microseconds => u64::from(self.count) * 24,
            // Three counts for 125 ns.
            Unit::Nanoseconds => {
                let whole = per_125(self.count);
                u64::from(3 * whole + per_125(3 * (self.count - 125 * whole)))
            }
        };
        Some((whole >> divider.shift()) as u16).filter(|counts| *counts != 0)
    }
}

/// An interrupt of the kernel's list with the function it calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Told { pub(crate) pad: u32, pub(crate) callback: Callback }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Interval { once: bool },
    /// The output changes after `edge` counts of each period.
    Train { edge: u16 },
    Wave,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Request { shape: Shape, divider: Divider, counts: u16, told: Option<Told> }

const ENABLE: u32 = 1 << 15;
impl Request {
    fn control(&self) -> u32 {
        let shape = match self.shape { Shape::Interval { once } => u32::from(once) << 14, Shape::Train { .. } => 1 << 11, Shape::Wave => 1 << 14 | 1 << 13 | 1 << 11 };
        ENABLE | shape | self.divider as u32
    }
    fn program<B: Board<CHANNELS>>(&self, board: &mut B, channel: usize) {
        board.write(at(channel, Register::Control), self.control());
        if let Shape::Wave = self.shape {
            let choices = CHOICES[channel / 8];
            let others = board.read(choices) & !(0xf << (4 * (channel % 8)));
            board.write(choices, others);
        }
        let level = board.read(at(channel, Register::Level));
        board.write(at(channel, Register::Level), level & !1);
        let (reload, edge) = match self.shape { Shape::Interval { .. } => (self.counts - 1, 0), Shape::Train { edge } => (self.counts - 1, edge), Shape::Wave => (self.counts, 1) };
        board.write(at(channel, Register::Length), self.counts.into());
        board.write(at(channel, Register::Reload), reload.into());
        board.write(at(channel, Register::Edge), edge.into());
    }
}

/// Stock's words for a request. `inverted` and `group` are 0 in every caller; another value is refused.
#[repr(C)]
pub(crate) struct IntervalWords { count: u32, unit: u32, repeats: u32, inverted: u32, group: u32, pad: u32, callback: u32 }
#[repr(C)]
pub(crate) struct TrainWords { period: u32, edge: u32, unit: u32, inverted: u32, group: u32 }
#[repr(C)]
pub(crate) struct WaveWords { control: u32, choice: u32, inverted: u32, group: u32, counts: [u16; 4], pad: u32, callback: u32 }

fn told(pad: u32, callback: u32) -> Option<Told> { Callback::new(callback).map(|callback| Told { pad, callback }) }
impl IntervalWords {
    pub(crate) fn request(&self) -> Option<Request> {
        if self.repeats > 1 || self.inverted | self.group != 0 { return None; }
        let time = Time { count: self.count, unit: Unit::new(self.unit)? };
        let divider = time.divider()?;
        Some(Request { shape: Shape::Interval { once: self.repeats == 0 }, divider, counts: time.counts(divider)?, told: told(self.pad, self.callback) })
    }
}
impl TrainWords {
    pub(crate) fn request(&self) -> Option<Request> {
        if self.inverted | self.group != 0 { return None; }
        let unit = Unit::new(self.unit)?;
        let period = Time { count: self.period, unit };
        let divider = period.divider()?;
        Some(Request { shape: Shape::Train { edge: Time { count: self.edge, unit }.counts(divider)? }, divider, counts: period.counts(divider)?, told: None })
    }
}
impl WaveWords {
    /// Takes what stock's one caller builds.
    pub(crate) fn request(&self) -> Option<Request> {
        if self.choice | self.inverted | self.group != 0 { return None; }
        let [counts, again, 1, _] = self.counts else { return None };
        if counts != again { return None; }
        let divider = Divider::ALL[self.control as usize & 3];
        Some(Request { shape: Shape::Wave, divider, counts, told: told(self.pad, self.callback) }).filter(|request| request.control() == self.control)
    }
}

pub(crate) fn start<B: Board<CHANNELS>>(board: &mut B, handle: Handle, request: Option<Request>, attach: impl FnOnce(&mut B, Told) -> Result<Handle, NonZeroU32>) -> Result<(), Refused> {
    owners::start(board, handle, request
        , |board, channel, request| request.program(board, channel)
        , |board, _, request| request.told.map(|told| attach(board, told))
        , |board, channel, _| board.write(SWITCH, 0x1_0001 << channel))
}
pub(crate) fn stop(board: &mut impl Board<CHANNELS>, handle: Handle) -> Result<(), Refused> { owners::stop(board, handle, |board, channel| board.write(SWITCH, 0x1_0000 << channel)) }
