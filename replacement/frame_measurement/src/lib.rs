//! Messages 0x3d00 and 0x3d02 of stock's calculation task on core 1 (45), each linked into the stock extent it replaces. They
//! answer through the callback in their requests.
#![no_std]

mod balance;
mod measurement;
mod stock;
