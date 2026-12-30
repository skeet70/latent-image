//! The built-in flash: charging, its limits, and the length of the pulse that fires it.
#![no_std]
#![forbid(unsafe_code)]

pub mod charge;
pub mod light;
pub mod limit;
pub mod supply;

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod charge_tests;
#[cfg(test)]
mod light_tests;
#[cfg(test)]
mod supply_tests;
