//! The stock boundary: image-5 table and state addresses and layouts, and the stock entries
//! this layer calls.

pub mod areas;
pub mod dumps;
pub mod layout;
pub mod records;
pub mod statistics;
pub mod tables;

pub use records::{Parameters, StatusSnapshot};
pub use tables::StockTables;

use crate::numeric::FloatLog;

const LOG_FLOAT: usize = 0x894778;

/// The runtime's logarithm, entered with the value's bits in r0 as the soft-float ABI passes it.
#[derive(Clone, Copy, Debug, Default)]
pub struct StockFloatLog;

impl FloatLog for StockFloatLog {
    fn ln(&mut self, value: f32) -> f32 {
        let entry: extern "C" fn(u32) -> u32 = unsafe { core::mem::transmute(LOG_FLOAT as *const ()) };
        // C1: site 0x0187.
        #[cfg(xm1_c1)]
        { let (_, caller) = xm1_trace::registers(); xm1_trace::retained_enter(0x0187, 0, LOG_FLOAT as u32, caller); }
        f32::from_bits(entry(value.to_bits()))
    }
}
