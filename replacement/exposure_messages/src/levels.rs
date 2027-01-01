//! Levels, in hundredths of a stop, and the amounts of light they stand for.
use crate::settings::{Setting, Settings};

pub const CELLS: usize = 256;
pub type Grid = [i16; CELLS];

/// `amount / 100`. At this crate's size setting the compiler calls the division routine for a constant divisor, some 60
/// instructions a cell.
pub const fn hundredth(amount: u32) -> u32 { ((amount as u64 * 0x51eb_851f) >> 37) as u32 }

/// A table in stock's image, by its address.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Table(pub u32);

pub trait Scale: Settings {
    /// The amount of a level; 100 at 0.
    fn amount(&self, level: i16) -> u32;
    /// The level of a mean amount.
    fn level(&self, amount: u64) -> i16;
    fn short_level(&self, amount: u32) -> i16;
    /// The level between two amounts.
    fn between(&self, value: u32, reference: u32) -> i16;
    /// Where the settings from this one on lie.
    fn settings_from(&self, first: Setting) -> Table;
    fn byte(&self, table: Table, index: u32) -> u8;
    fn half(&self, table: Table, index: u32) -> u16;
    /// The film's level at stock's third sensitivity.
    fn standard_film(&self) -> i16;
}

/// Amounts and the weight they were added with.
#[derive(Clone, Copy, Default)]
pub struct Sum { pub amount: u64, pub weight: u32 }

impl Sum {
    pub fn add(&mut self, amount: u32, weight: u8) {
        self.amount += u64::from(amount) * u64::from(weight);
        self.weight += u32::from(weight);
    }

    /// 0 without weight: `0xf53850`.
    #[inline(never)]
    pub fn mean(self, scale: &impl Scale) -> i16 {
        match core::num::NonZeroU64::new(u64::from(self.weight)) {
            Some(weight) => scale.level(self.amount / weight),
            None => 0,
        }
    }

    pub fn of(levels: impl IntoIterator<Item = i16>, scale: &impl Scale) -> Self {
        let mut sum = Self::default();
        for level in levels { sum.add(scale.amount(level), 1); }
        sum
    }
}

/// `0xf538d4`.
pub fn highest(levels: &[i16]) -> i16 { levels.iter().copied().fold(i16::MIN, i16::max) }
