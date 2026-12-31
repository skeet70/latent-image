//! The fault path's limits for a switch-off, in ticks of core 0's 10 ms tick.
#![no_std]

/// From the hold's release until a camera that is still running blinks.
pub const RELEASE_TICKS: u32 = 200;
/// From the last part's answer. The report parks core 0.
pub const HANG_TICKS: u32 = 1500;
/// From the switch-off's begin until stock asks its parts to stop, which it does after the end of a picture.
pub const UNASKED_TICKS: u32 = 6000;
/// In place of `HANG_TICKS`, for every open part, while the file task's answer is open.
pub const FILE_TICKS: u32 = 6000;
