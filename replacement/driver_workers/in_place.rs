#![no_std]
#![forbid(unsafe_code)]

//! The driver workers linked into the stock extents they replace (`workers.ld`).

extern crate xm1_driver_workers;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::DriverWorkers);
