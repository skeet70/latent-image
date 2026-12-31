//! The fault path's limits for a switch-off, in ticks of core 0's 10 ms tick.
#![no_std]

/// From the hold's release until a camera that is still running blinks.
pub const RELEASE_TICKS: u32 = 200;
/// From the last part's answer. The report parks core 0.
pub const HANG_TICKS: u32 = 1500;
/// From the switch-off's begin, and again from each `switch_off_progress::PICTURE_ENDED`, until stock asks its parts to stop,
/// which it does after the end of the last picture. A camera switched off in a series stays on while its pictures keep ending.
pub const UNASKED_TICKS: u32 = 6000;
/// In place of `HANG_TICKS`, for every open part, while the file task's answer is open.
pub const FILE_TICKS: u32 = 6000;

/// Where a staged path holds `STAGED`, for a stage that has to fit its parent's limits.
pub const STAGED_AT: u32 = 0xb2_87e4;
/// "LIMS". A path with it takes `switch_off_progress::PICTURE_ENDED`. It changes with the meaning of either.
pub const STAGED_MARKER: u32 = 0x534d_494c;
pub const STAGED: [u32; 5] = [STAGED_MARKER, UNASKED_TICKS, FILE_TICKS, HANG_TICKS, RELEASE_TICKS];
