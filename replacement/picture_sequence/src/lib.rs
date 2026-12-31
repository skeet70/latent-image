//! The order of one picture, from the full press to its last notice, in place of stock's recording task (3).
#![cfg_attr(not(test), no_std)]

mod mode;
mod picture;
mod time;
#[cfg(test)]
mod tests;

pub use mode::Mode;
pub use picture::{
    Action, Actions, CardError, Ending, ExposureFailure, Fault, File, FrameEvent, Input, NextName, Notice, Picture, Refusal, Request, RequestId,
    Sequence, ShutterWord,
};
pub use time::{FaultPathLimits, LimitError, Limits, Tick, Ticks};
