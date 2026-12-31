//! What the drivers of the image blocks have in common: their errors, register fields, the session stock's callers hold, and
//! the end of a wait for a block that never answers.
#![no_std]

pub mod imaging;

use bounded_wait::{until, Timer};

/// Stock's answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Error {
    Argument = -30,
    Handle = -20,
    Busy = -12,
    Idle = -11,
    Failed = -255,
}

/// One of two equal parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half { First = 0, Second = 1 }
impl Half {
    pub const fn new(number: u32) -> Option<Self> { match number { 0 => Some(Self::First), 1 => Some(Self::Second), _ => None } }
}

pub const fn flag(word: u32) -> Option<bool> { match word { 0 => Some(false), 1 => Some(true), _ => None } }
pub const fn at_most(word: u32, limit: u32) -> Option<u32> { if word <= limit { Some(word) } else { None } }
pub const fn within(value: u32, first: u32, last: u32) -> Option<u32> { if first <= value && value <= last { Some(value) } else { None } }
/// `register` with the `width` bits from `shift` set to `field`.
pub const fn with(register: u32, shift: u32, width: u32, field: u32) -> u32 { register & !(((1 << width) - 1) << shift) | field << shift }
pub const fn field(register: u32, shift: u32, width: u32) -> u32 { register >> shift & ((1 << width) - 1) }

/// What gives a caller the use of a block or of a channel, never 0.
pub type Handle = u32;

/// Who holds a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Session { active: u16, next: u16 }
/// The handle while nobody holds the block.
const NOBODY: u16 = 0xffff;
const LAST: u16 = 0x1000;
impl Session {
    pub const fn new() -> Self { Self { active: NOBODY, next: 1 } }
    /// The new session's handle. The error holds the handle to give out with it, which releases a session nobody holds.
    pub fn acquire(&mut self) -> Result<Handle, Handle> {
        if self.active != NOBODY { return Err(NOBODY.into()); }
        self.active = self.next;
        self.next = if self.active == LAST { 1 } else { self.active + 1 };
        Ok(self.active.into())
    }
    pub fn release(&mut self, session: Handle) -> Result<(), Error> {
        if session != u32::from(self.active) { return Err(Error::Handle); }
        self.active = NOBODY;
        Ok(())
    }
}

/// What a block's requests and waits showed: the refused requests, the waits that never ended, and the longest wait in counts
/// of the tick timer and in polls. Read over USB.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Telemetry { pub refused: u16, pub lost: u16, pub longest: u32, pub longest_polls: u32 }
impl Telemetry {
    pub const fn new() -> Self { Self { refused: 0, lost: 0, longest: 0, longest_polls: 0 } }
    pub fn refuse(&mut self) { self.refused = self.refused.saturating_add(1); }
}
pub trait Waiting: Timer {
    fn note(&mut self, act: impl FnOnce(&mut Telemetry));
}
/// Waits at most `ticks` of 10 ms.
pub fn await_device<W: Waiting>(waiting: &mut W, ticks: u32, ready: impl FnMut(&mut W) -> bool) -> Result<(), Error> {
    let waited = until(waiting, ticks, ready);
    waiting.note(|telemetry| {
        let took = match waited { Ok(took) => took, Err(took) => { telemetry.lost = telemetry.lost.saturating_add(1); took } };
        telemetry.longest = telemetry.longest.max(took.counts);
        telemetry.longest_polls = telemetry.longest_polls.max(took.polls);
    });
    waited.map(|_| ()).map_err(|_| Error::Failed)
}
