//! The analog inputs: the converter's start and the reader of its results at `0xfff8a030`.
#![cfg_attr(target_arch = "arm", no_std)]

mod converter;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::Adc);
