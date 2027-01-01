//! The block at `0xfff11000`, behind stock's entries. Stock sets it up for every readout of the sensor, always alike. What the
//! block does with the image is not known.
#![cfg_attr(target_arch = "arm", no_std)]

pub mod block;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImagePage11);
