//! The built-in flash: charging, its limits, and the length of the pulse that fires it.
#![no_std]
#![deny(unsafe_code)]

pub mod charge;
pub mod charger;
pub mod light;
pub mod limit;
pub mod supply;

#[cfg(xm1_flash_charger)]
mod target;

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod charger_tests;
#[cfg(test)]
mod light_tests;
#[cfg(test)]
mod supply_tests;
