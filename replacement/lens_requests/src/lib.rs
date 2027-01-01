//! What the camera asks of the lens: each question as the commands the link sends.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

mod request;
#[allow(dead_code)]
#[path = "../../lens_link/src/shared.rs"]
mod shared;

#[cfg(target_arch = "arm")]
mod stock;
