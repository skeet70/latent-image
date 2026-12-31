//! USB: the computer reads the camera's memory and copies its files.
//!
//! Stock addresses are X-M1 1.50, read from the bytes and from x70view
//! `55436fc85c0560dd252b0410af6f2427fe198cd3`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod control;
pub mod copy;
pub mod descriptors;
pub mod device;
pub mod list;
pub mod port;
pub mod ptp;
pub mod readback;
mod thumbnail;

#[cfg(test)]
mod copy_tests;
#[cfg(test)]
mod device_tests;
#[cfg(test)]
mod ptp_tests;
#[cfg(test)]
mod thumbnail_tests;
