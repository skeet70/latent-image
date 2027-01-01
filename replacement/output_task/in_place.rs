#![no_std]
#![forbid(unsafe_code)]

//! Task 40 linked into the stock extents it replaces (`output.ld`).

extern crate xm1_output_task;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::OutputTask);
