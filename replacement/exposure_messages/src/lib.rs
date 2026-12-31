//! Messages of stock's calculation task on core 0 (44) for the exposure of a half press and a shot, each linked into the stock
//! extent it replaces. They answer through the callback in their requests.
#![no_std]

mod colour;
mod evaluation;
mod stock;
