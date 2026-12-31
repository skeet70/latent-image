//! The witness: a lamp word channel sent from the line-32 tick callback's return (`0x40b58`, core 0; `0xd0b58`,
//! core 1 failover), and W2's fault blink at the dispatcher's `bl 0x41668` (`0x40cf4` / `0xd0cf4`). A form
//! (`forms::k`, `forms::c1`) gives every address the code reads or writes.
#![cfg_attr(not(any(test, xm1_witness_host)), no_std)]

pub mod bus;
pub mod channel;
pub mod check;
pub mod core1;
pub mod fault;
pub mod form;
pub mod forms;
pub mod leaf;
pub mod off;
pub mod page;
pub mod spin;
pub mod regions;
pub mod watch;

#[cfg(any(test, xm1_witness_host))]
pub mod model;
#[cfg(any(test, xm1_witness_host))]
pub mod scenarios;

#[cfg(all(target_arch = "arm", not(test)))]
mod target;

#[cfg(test)]
mod off_tests;
#[cfg(test)]
mod tests;
