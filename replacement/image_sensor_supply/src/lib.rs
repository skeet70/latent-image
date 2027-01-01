//! The image sensor's supply, behind stock's entries: its pins in stock's order and with stock's waits, one switch at a time.
#![cfg_attr(target_arch = "arm", no_std)]

pub mod pins;
#[cfg(target_arch = "arm")]
mod stock;
pub mod supply;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::SensorSupply);
