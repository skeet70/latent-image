//! The camera without a sound of its own: each request that stock's sound code answered is answered at once.
#![no_std]

mod stock;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::SilentSound);
