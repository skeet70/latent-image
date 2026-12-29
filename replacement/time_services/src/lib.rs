#![no_std]
#![deny(unsafe_code)]

mod timers;
pub use timers::*;
pub mod interrupts;
pub mod driver;
#[cfg(target_arch = "arm")]
#[allow(unsafe_code)]
mod stock;

#[cfg(test)]
mod tests;
