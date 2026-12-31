#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

pub mod writer;
#[cfg(target_arch = "arm")]
#[allow(unsafe_code)]
mod stock;
#[cfg(target_arch = "arm")]
#[path = "../../dcf_numbering/src/taken.rs"]
mod taken;

#[cfg(test)]
mod tests;
