//! The owned player in stock's playback task. It answers every message of the task's queue.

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
pub use task::{CardFault, CardWord, Choice, DecodeRequest, DeviceError, Entry, FileAnswer, FileHandle, Message, Notice, Numbering, Output, Port, Refused, Start, Tag, Task, View, ZoomKey, ZoomMarks};
