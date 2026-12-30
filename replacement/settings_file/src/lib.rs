//! Where 0.1 keeps what the owner changed: two alternating slots on one medium.
#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

pub mod area;
pub mod notes;
pub mod raw;
pub mod record;
pub mod store;

#[cfg(test)]
mod tests;
