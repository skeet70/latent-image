//! The owned player in stock's playback task. Stock keeps entry, the choice of a picture, every view but the single
//! one, and the exit.

#![cfg_attr(target_os = "none", no_std)]

mod task;
#[cfg(target_os = "none")]
mod stock;
#[cfg(all(test, not(target_os = "none")))]
mod tests;

#[cfg(target_os = "none")]
use task::FILE_SOURCE;
pub use task::{DecodeRequest, DeviceError, FileAnswer, FileHandle, Message, Notice, Port, Refused, Start, Tag, Task, Verdict, View};
