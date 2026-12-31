//! The keys, dials and shutter button behind stock's driver entries.
#![cfg_attr(target_arch = "arm", no_std)]
#![deny(unsafe_code)]

pub mod controls;
pub mod dial;
pub mod driver;
#[cfg(target_arch = "arm")]
mod stock;
pub mod table;
pub mod telemetry;
#[cfg(test)]
mod tests;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::Input);
