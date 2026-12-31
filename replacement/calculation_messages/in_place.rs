#![no_std]
#![forbid(unsafe_code)]

//! The calculation messages linked into the stock extents they replace (`flicker.ld`, `floor.ld`).

extern crate xm1_calculation_messages;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::CalculationMessages);
