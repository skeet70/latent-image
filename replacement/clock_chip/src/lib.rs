//! The hardware-free part of the owned clock and power unit: the companion chip's transactions, the calendar, what the
//! chip's status asks of a start, the power switch, and the pads.
//!
//! Stock addresses are X-M1 1.50, read from the bytes and from x70view
//! `55436fc85c0560dd252b0410af6f2427fe198cd3`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod calendar;
#[cfg(test)]
mod calendar_tests;
pub mod chip;
pub mod ports;
#[cfg(test)]
mod chip_tests;
pub mod requests;
#[cfg(test)]
mod requests_tests;
pub mod start;
