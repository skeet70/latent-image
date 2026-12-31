//! The block at `0xfff42000`, behind stock's entries. It adds up the windows of a picture, or compares the windows of two, and
//! leaves eight bytes for each window. Live view's scene recognition and the development share it.
#![cfg_attr(target_arch = "arm", no_std)]

pub mod block;
pub mod converter;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::WindowConverter);
