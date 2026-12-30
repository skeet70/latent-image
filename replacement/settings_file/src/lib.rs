//! Where 0.1 keeps what the owner changed: two alternating slots over one medium.
#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

pub mod card_a;
pub mod notes;
pub mod raw;
pub mod record;
pub mod store;

#[cfg(test)]
mod tests;
