//! Image 4's kernel wrappers for task control, semaphores, queues and cyclic callbacks, linked into the stock extents
//! they replace.
#![cfg_attr(not(test), no_std)]

mod area;
mod cyclic;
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
    pub const IN_USE: Self = Self(-18);
    pub const BAD_ARGUMENT: Self = Self(-30);
    pub const NO_MEMORY: Self = Self(-33);
    pub const NO_ID: Self = Self(-34);
    pub const TIMED_OUT: Self = Self(-50);
    pub const NOT_ALLOWED: Self = Self(-63);
    pub const STACK_OVERRUN: Self = Self(-64);
}
