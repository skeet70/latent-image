//! Messages of stock's calculation task (44), linked into the stock extents they replace. Each answers through the
//! callback in its request.
#![cfg_attr(not(test), no_std)]

mod flicker;
mod floor;
#[cfg(target_os = "none")]
mod stock;
#[cfg(test)]
mod tests;
