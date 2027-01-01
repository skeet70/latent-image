//! The order of the pictures under way, from the full press to the last notice, in place of stock's recording task (3).
#![cfg_attr(not(test), no_std)]

mod mode;
mod picture;
mod time;
#[cfg(test)]
mod tests;

pub use mode::Mode;
pub use picture::{
    Action, Actions, CardError, Ending, ExposureFailure, Fault, File, FrameEvent, GivenUp, Input, NextName, Notice, Refusal, Request, RequestId,
    Sequence, ShutterWord, PICTURES,
};
pub use time::{FaultPathLimits, LimitError, Limits, Tick, Ticks};
