//! The lens watch: a lens comes on, gets its supply, tells what it is, and is asked for its status until it goes.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

mod identify;
mod memory;
#[path = "../../lens_link/src/shared.rs"]
mod shared;
#[path = "../../lens_power/src/supply.rs"]
mod supply;
mod values;
mod watch;

#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;
