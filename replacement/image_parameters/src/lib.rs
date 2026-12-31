//! The parameter registers at `0xfff19000`, behind stock's entries: fifteen groups of fields, packed from a configuration of live
//! view into stock's copy of the registers and from there into the block.
#![cfg_attr(target_arch = "arm", no_std)]

pub mod fields;
pub mod parts;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImageParameters);
