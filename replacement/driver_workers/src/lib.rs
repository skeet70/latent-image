//! Image 4's jobs for core 1, interval and device timers, driver start and idle work, linked into the stock extents they
//! replace.
#![cfg_attr(not(test), no_std)]

mod intervals;
mod jobs;
#[cfg(target_os = "none")]
mod stock;
#[cfg(test)]
mod tests;
mod timers;

/// A stock result word: 0, or a negative error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Status(pub i32);

impl Status {
    pub const DONE: Self = Self(0);
    pub const NO_SLOT: Self = Self(-20);
    pub const BAD_ARGUMENT: Self = Self(-30);
    pub const STACK_OVERRUN: Self = Self(-64);
    pub const FAILED: Self = Self(-255);
}
