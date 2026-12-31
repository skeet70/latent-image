#![no_std]
#![forbid(unsafe_code)]

//! Task 34 linked into the stock extents it replaces (`panel.ld`).

extern crate xm1_panel_task;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::PanelTask);
