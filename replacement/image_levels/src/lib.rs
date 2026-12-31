//! The level block at `0xfff28000`, behind stock's entries: levels, gains, curves and windows before the measurement and the
//! live picture. The settings are `xm1_saclac_imaging::raid0`'s.
#![cfg_attr(target_arch = "arm", no_std)]

mod control;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImageLevels);
