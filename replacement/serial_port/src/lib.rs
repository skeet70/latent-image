//! The four serial ports at `0xfff84000`, behind stock's driver entries and in stock's port table.
#![cfg_attr(target_arch = "arm", no_std)]

mod descriptor;
mod port;
#[cfg(target_arch = "arm")]
mod stock;
#[cfg(test)]
mod tests;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::SerialPort);
