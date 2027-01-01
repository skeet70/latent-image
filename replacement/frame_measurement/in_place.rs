#![no_std]
#![forbid(unsafe_code)]

//! Messages 0x3d00, 0x3d01 and 0x3d02 linked into the stock extents they replace.

extern crate xm1_frame_measurement;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::FrameMeasurement);
