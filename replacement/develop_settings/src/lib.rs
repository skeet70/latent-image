//! From the picture settings of the menus and the facts of a shot to the record that selects the development's
//! coefficients.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod conditions;
pub mod faces;
pub mod readout;
pub mod record;
pub mod settings;
pub mod shot;
#[cfg(test)]
mod tests;
