#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

//! The sensor's frame and exposure arithmetic that tasks 47 and 48 and the pipeline controller share.

pub mod gain;
#[allow(unsafe_code)]
pub mod stock;
pub mod timing;

#[cfg(test)]
mod tests;
