//! The owned player in stock's playback task. Stock keeps entry, the choice of a picture, every view but the single
//! one, and the exit.

#![cfg_attr(target_os = "none", no_std)]

#[cfg(target_os = "none")]
mod devices;
#[cfg(target_os = "none")]
#[path = "../../device_reset/device_reset.rs"]
mod device_reset;
mod own;
#[cfg(target_os = "none")]
mod stock;
mod task;
#[cfg(all(test, not(target_os = "none")))]
mod tests;

#[cfg(target_os = "none")]
use task::FILE_SOURCE;
pub use own::{Command, Kind, Name, Numbered, Reason, Screen, State, VERSION};
pub use task::{DecodeRequest, DeviceError, FileAnswer, FileHandle, Message, Notice, Port, Refused, Start, Tag, Task, Verdict, View, ZoomKey, ZoomMarks};
