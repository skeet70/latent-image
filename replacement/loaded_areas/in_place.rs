#![no_std]
#![forbid(unsafe_code)]

//! The loaded areas linked into the stock extents they replace (`areas.ld`).

extern crate xm1_loaded_areas;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::LoadedAreas);
