//! Recording a clip: the file, the order of the work, the video engine and the sound.
//!
//! Stock addresses are X-M1 1.50, read from the bytes and from x70view
//! `55436fc85c0560dd252b0410af6f2427fe198cd3`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod clip;
#[cfg(test)]
mod clip_tests;
pub mod codec;
pub mod engine;
#[cfg(test)]
mod engine_tests;
pub mod file;
#[cfg(test)]
mod file_tests;
pub mod format;
pub mod sound;
#[cfg(test)]
mod sound_tests;
pub mod task;
#[cfg(test)]
mod task_tests;
