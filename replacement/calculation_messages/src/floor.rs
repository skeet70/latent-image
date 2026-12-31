//! Message `0x3c0e`, a capture's third calculation: its darkest cell as a level, in 1/64 steps.

/// Configuration bytes.
pub mod key {
    pub const LIMIT: u32 = 0xce4c;
    pub const PERCENT: u32 = 0xce4d;
    /// Offsets by lens reference, ten to a row, a row for every hundred of the lens's calibration.
    pub const OFFSETS: u32 = 0x3e4400;
    /// The lens references the offsets' columns end at.
    pub const COLUMNS: u32 = 0x3e446e;
}

/// The request without its callback.
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Request {
    pub scene: u32,
    pub scene_flags: u16,
    pub at_0022: u16,
    pub statistics: u32,
    pub buffers: [u32; 2],
    pub reference: u16,
    pub _22: u16,
    pub extent: [u32; 2],
    pub grid: [u32; 2],
    pub lens_reference: i32,
    pub profile: u32,
    /// For the record's lens, then for lens 0.
    pub calibration: [i16; 2],
    pub detail: u32,
}

const _: () = assert!(size_of::<Request>() == 56);

pub trait Stock {
    fn key(&self, key: u32) -> u8;
    /// The darkest cell's sum in each of two colours.
    fn darkest(&self) -> [u32; 2];
    /// Whether the scene takes an offset (`0xfb1c6c`).
    fn takes_offset(&self, scene: u32, flags: u16) -> bool;
    /// Stock's division, with its result for a zero divisor.
    fn divide(&self, dividend: u32, divisor: u32) -> u32;
}

pub fn answer(request: &Request, stock: &impl Stock) -> u32 {
    let pixels = stock.divide(request.extent[0].wrapping_mul(request.extent[1]), 4);
    let level = stock.darkest().map(|sum| stock.divide(sum, pixels)).into_iter().fold(u32::MAX, u32::min);
    let offset = if stock.takes_offset(request.scene, request.scene_flags) { offset(request, stock) } else { 0 };
    let raised = (u32::from(offset) << 6).wrapping_add(level.wrapping_mul(u32::from(stock.key(key::PERCENT))) / 100);
    raised.min(u32::from(stock.key(key::LIMIT)) << 6)
}

fn offset(request: &Request, stock: &impl Stock) -> u8 {
    let [own, base] = request.calibration;
    let mut bound = if base <= 0 { 100u16 } else { (base as u16 / 100) * 100 + 100 };
    let mut row = 0;
    if own >= bound as i16 {
        bound = bound.wrapping_add(100) & 0xfffc;
        row = 1;
        while row < 10 && own >= bound as i16 { (bound, row) = (bound.wrapping_add(100), row + 1); }
    }
    let column = (0..9).find(|column| i32::from(stock.key(key::COLUMNS + column)) >= request.lens_reference).unwrap_or(9);
    stock.key(key::OFFSETS + 10 * row + column)
}
