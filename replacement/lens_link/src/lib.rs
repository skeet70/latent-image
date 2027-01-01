//! The camera's end of the serial link to the lens, behind stock's entries and in stock's memory.
//!
//! Every word goes out while another comes in: the lens answers a command in the transfer after its acknowledgement.
//! Four bytes carry a command or an acknowledgement; a page carries a table.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

mod attention;
mod driver;
#[allow(dead_code)]
#[path = "../../lens_transport/src/frame.rs"]
mod frame;
mod link;
mod reply;
mod shared;
#[allow(dead_code)]
#[path = "../../lens_transport/src/state.rs"]
mod state;
#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;
