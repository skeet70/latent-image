//! The status lamp's two colours, the light at the front, and the light on pin 15.1.
#![cfg_attr(target_arch = "arm", no_std)]

mod front;
mod lamps;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::Lamps);
