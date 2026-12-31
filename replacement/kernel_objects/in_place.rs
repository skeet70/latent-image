#![no_std]
#![forbid(unsafe_code)]

//! The kernel object wrappers linked into the stock extents they replace (`objects.ld`).

extern crate xm1_kernel_objects;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::KernelWrappers);
