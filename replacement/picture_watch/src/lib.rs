//! Watches over a single picture beside stock's recording task (3): limits, refusals, and an end when stock gives none.
#![cfg_attr(target_arch = "arm", no_std)]

#[cfg(xm1_own_handlers)]
extern crate xm1_picture_machine;

mod closing;
mod message;
#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;
mod watch;

pub use closing::{Closing, ClosingLimits, ClosingOutlastsFaultPath, Order, Part, Route, Shutter};
pub use message::{Meaning, Message, Press};
pub use watch::{Counts, Devices, Machine, Mode, Notice, Restart, Task, Verdict, Wait, Watch, WatchLimits};
