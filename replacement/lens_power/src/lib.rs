//! The lens's supply and contacts, as stock's lens watch switches them.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

mod supply;
#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;
