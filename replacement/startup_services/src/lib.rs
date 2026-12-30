//! Image 4's start-up phases and its kernel wrappers for messages, driver handles and short delays, linked into the
//! stock extents they replace.
#![cfg_attr(not(test), no_std)]

mod delay;
mod handles;
#[cfg(target_os = "none")]
mod stock;
#[cfg(test)]
mod tests;

/// A stock result word: 0, or a negative error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Status(pub i32);

impl Status {
    pub const DONE: Self = Self(0);
    pub const IN_USE: Self = Self(-20);
    /// The answer to a task start before the kernel runs. The kernel starts a created task itself then.
    pub const NOT_RUNNING: Self = Self(-25);
    pub const UNKNOWN: Self = Self(-30);
    pub const TIMED_OUT: Self = Self(-50);
    pub const TOO_LONG: Self = Self(-60);
    pub const NO_BLOCK: Self = Self(-62);
}

/// `number` in the upper half, the status in the lower.
pub(crate) fn failure(number: u32, status: Status) -> u32 { number << 16 | status.0 as u32 & 0xffff }

/// The line of a start-up panic: a thousand times the step, then the status's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Step {
    InterfaceTable = 5,
}

impl Step {
    pub(crate) fn line(self, detail: u32) -> u32 { self as u32 * 1000 + if detail < 999 { detail } else { 999 } }
}
