//! Sums of a cell's red, green and blue pixels: their full scale, their weighing, and what they are divided by so
//! that a weighted sum stays within a word.
use core::num::NonZeroU32;

/// Weights in 1/256, in the order of stock's table: green, red, blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Weights { pub green: u16, pub red: u16, pub blue: u16 }

#[derive(Clone, Copy, Debug)]
pub struct Colours<T> { pub red: T, pub green: T, pub blue: T }

impl<T> Colours<T> {
    pub fn zip<U, V>(self, other: Colours<U>, with: impl Fn(T, U) -> V) -> Colours<V> {
        Colours { red: with(self.red, other.red), green: with(self.green, other.green), blue: with(self.blue, other.blue) }
    }
}

impl Colours<u32> {
    /// With `brightness`: `0xfa6dfc`.
    pub fn weighted(self, weights: &Weights) -> Self {
        let share = |sum: u32, weight: u16| sum.wrapping_mul(u32::from(weight)) >> 8;
        Self { red: share(self.red, weights.red), green: share(self.green, weights.green), blue: share(self.blue, weights.blue) }
    }

    pub fn brightness(self, weights: &Weights) -> u32 {
        let Self { red, green, blue } = self.weighted(weights);
        red.wrapping_add(green).wrapping_mul(3).wrapping_add(blue)
    }
}

impl Colours<u64> {
    /// Brightness, red, green and blue (`0xfa6cb0`).
    pub fn weighted(&self, weights: &Weights) -> [u64; 4] {
        let [red, green, blue] = [(self.red, weights.red), (self.green, weights.green), (self.blue, weights.blue)].map(|(sum, weight)| sum.wrapping_mul(u64::from(weight)));
        // Three shares are rounded together.
        [(red.wrapping_mul(3) >> 8).wrapping_add(green.wrapping_mul(3) >> 8).wrapping_add(blue >> 8), red >> 8, green >> 8, blue >> 8]
    }
}

/// Stock's configuration, tables and arithmetic.
pub trait Stock {
    /// For red and blue, in 1/128.
    fn gains(&self, feature: u32) -> [u8; 2];
    fn white_balance(&self) -> Weights;
    fn cell_size(&self, pixels: u32) -> u32;
    fn scaled(&self, sum: u64) -> u64;
    fn divide(&self, dividend: u32, divisor: u32) -> u32;
    fn level(&self, value: u32, reference: u32) -> i32;
    fn long_level(&self, value: u64, reference: u64) -> i32;
}

/// The sums of a cell in which every pixel is full.
pub fn full_scale(size: u32, gains: [u8; 2]) -> Colours<u32> {
    let green = (u64::from(size) * 0x3fff >> 2) as u32;
    let [red, blue] = gains.map(|gain| (u64::from(green) * u64::from(gain) >> 7) as u32);
    Colours { red, green: green << 1, blue }
}

/// `0xf53c60`.
pub fn divisor(full: &Colours<u32>, weights: &Weights, stock: &impl Stock) -> NonZeroU32 {
    let pairs = [(full.red, weights.red), (full.green, weights.green), (full.blue, weights.blue)].map(|(full, weight)| (stock.divide(u32::MAX, full), u32::from(weight)));
    if pairs.iter().all(|(largest, weight)| largest >= weight) { return NonZeroU32::MIN; }
    let divisor = pairs.into_iter().map(|(largest, weight)| stock.divide(weight, largest).wrapping_add(1) & 0xff).fold(0, u32::max);
    NonZeroU32::new(divisor).unwrap_or(NonZeroU32::MIN)
}
