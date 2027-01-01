//! The image sensor's clocks, behind stock's entries: the AV clock, its divider, the sensor's gate and two clock levels. The
//! sensor's supply is not here.
#![cfg_attr(target_arch = "arm", no_std)]

pub mod clocks;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::SensorClocks);
