//! The statistics block at `0xfff18000`, behind stock's entries: the grids and windows it measures in, how it weighs what it
//! measures, and the two channels that store it. The grids and windows are `xm1_saclac_imaging::auto`'s.
#![cfg_attr(target_arch = "arm", no_std)]

mod channels;
mod settings;
#[cfg(target_arch = "arm")]
mod stock;
mod windows;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImageStatistics);
