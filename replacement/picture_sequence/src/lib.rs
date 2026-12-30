//! The order of one picture, from the full press to its last notice, in place of stock's recording task (3).
#![cfg_attr(not(test), no_std)]

mod picture;
mod time;
#[cfg(test)]
mod tests;

pub use picture::{
    Action, Actions, CardError, Ending, ExposureFailure, Fault, FrameEvent, Input, Notice, Picture, Refusal, Request, RequestId, Sequence,
};
pub use time::{LimitError, Limits, Tick, Ticks};
