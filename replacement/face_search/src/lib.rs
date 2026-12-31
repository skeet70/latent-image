//! The search for faces: what the block at `0xfff14000` is told to look for, and what its hits mean.
//!
//! Places in a picture are in 128ths of the search's own grid of 408 by 305, whatever the picture's size.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod aim;
pub mod answer;
pub mod areas;
pub mod block;
pub mod choice;
pub mod history;
pub mod hit;
pub mod session;
pub mod settings;
pub mod steady;

pub const PICTURES: usize = 10;
pub const HITS: usize = 10;
pub const SIZES: usize = 10;
pub const ANGLES: usize = 12;

pub const GRID: Pair = Pair { x: 408, y: 305 };
pub const UNIT: u16 = 128;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pair {
    pub x: u16,
    pub y: u16,
}

impl Pair {
    /// `x` in the low half, as the block's registers hold it.
    pub const fn word(self) -> u32 {
        self.x as u32 | (self.y as u32) << 16
    }

    pub const fn from_word(word: u32) -> Self {
        Self { x: word as u16, y: (word >> 16) as u16 }
    }
}
