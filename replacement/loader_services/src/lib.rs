//! The kernel's log and the mailbox services of both loaders, each entry at its stock address.
#![no_std]

mod entries;
mod log;
#[cfg(feature = "domain-a")]
mod mailbox;
mod target;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::LoaderServices);
