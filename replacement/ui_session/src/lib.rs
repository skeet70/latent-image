//! The owned interface between its input, its screens and the display: when it takes the display from stock, what it
//! shows and what it asks of stock's application task.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod gate;
mod request;
mod ring;
mod session;
mod stock_codes;

pub use gate::{Gate, Route, Screens};
pub use request::{player_words, Request};
pub use ring::Ring;
pub use session::{Body, Session, StockScreen, REFRESH_TICKS};
pub use stock_codes::StockCode;
