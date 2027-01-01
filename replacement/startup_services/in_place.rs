#![no_std]
#![forbid(unsafe_code)]

//! The start-up services linked into the stock extents they replace (`wrappers.ld`, `start.ld`).

extern crate xm1_startup_services;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::KernelWrappers);
