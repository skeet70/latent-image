#![no_std]
#![forbid(unsafe_code)]

//! The time services linked into the stock extents they replace (`in-place.ld`).

extern crate xm1_time_services;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::TimeServices);
