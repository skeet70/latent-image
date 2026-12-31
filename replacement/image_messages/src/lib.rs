//! Messages of stock's image tasks: exposure and readout (task 47) and live view (task 48), X-M1 1.50.
//!
//! An operation that has a handler in stock's tables but no sender has no variant.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod completion;
mod operation;
mod payload;
#[cfg(test)]
mod tests;

pub use completion::{Completion, Exchange};
pub use operation::{ExposureOperation, LiveViewOperation, OperationNumber, Origin, Output, TaskId};
pub use payload::{
    Block, Callback, CaptureDisplay, CaptureRequest, DisplayRequest, ExposureStatistics, GuestAddress, ImageUnitStart, LiveStart, LiveStop,
    LiveViewDuringCapture, LiveViewStop, MeteredDisplayRequest, MeteredFrames, MeteredFramesEnd, PayloadError, ResultSlot, SyncedUpdate,
};
