//! The register drivers below development, behind stock's entries: the reader of the raw frame at `0xfff40000`, the filters at
//! `0xfff30000` and the block at `0xfff38000`, whose work is not known.
#![cfg_attr(target_arch = "arm", no_std)]

pub mod device;
pub mod filters;
pub mod reader;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::DevelopmentDrivers);
