//! The image input at `0xfff10000`, behind stock's entries: the sensor's frame timing and command link, the routing and
//! windows of what it delivers, and the channels that store it.
#![cfg_attr(target_arch = "arm", no_std)]

mod channels;
mod link;
mod planes;
mod registers;
mod routing;
#[cfg(target_arch = "arm")]
mod stock;
mod timing;
mod windows;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::ImageInput);
