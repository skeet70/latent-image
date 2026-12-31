//! The two output channels at `0xfff12000` and `0xfff13000`, behind stock's entries: each one's size, place and memory for the
//! live picture, and the interrupt at its end. The settings are `xm1_saclac_imaging::mvrec`'s.
#![cfg_attr(target_arch = "arm", no_std)]

mod channels;
mod readers;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImageOutputs);
