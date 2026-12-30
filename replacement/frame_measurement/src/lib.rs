//! Message 0x3d00 of stock's calculation task on core 1 (45), linked into the stock extent it replaces. It answers through
//! the callback in its request.
#![no_std]

mod measurement;
mod stock;
