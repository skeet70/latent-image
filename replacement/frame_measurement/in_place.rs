#![no_std]
#![forbid(unsafe_code)]

//! Message 0x3d00 linked into the stock extent it replaces.

extern crate xm1_frame_measurement;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::FrameMeasurement);
