//! The clock levels at `0xfff88000`, the clock gates and the AV clock, behind stock's entries.
#![cfg_attr(target_arch = "arm", no_std)]

mod clocks;
mod gates;
#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::Clocks);
