//! The lens's correction profile: found in the camera's store, read from the lens, or stock's default.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

mod profile;
#[path = "../../lens_link/src/shared.rs"]
mod shared;

#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;
