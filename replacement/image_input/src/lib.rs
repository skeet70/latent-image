//! The image input at `0xfff10000`, behind stock's entries: the sensor's frame timing and command link, the routing and
//! windows of what it delivers, and the channels that store it. `routes` is what Task 47 asks of it.
#![cfg_attr(target_arch = "arm", no_std)]

mod channels;
mod link;
mod planes;
mod registers;
pub mod routes;
pub mod routing;
#[cfg(target_arch = "arm")]
mod stock;
pub mod timing;
pub mod windows;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImageInput);
