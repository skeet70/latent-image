//! One hit of the block.

use crate::{Pair, ANGLES, SIZES, UNIT};

/// The search's size step, 0 for the smallest face.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Size(u8);

impl Size {
    pub const LARGEST: Self = Self(SIZES as u8 - 1);
    /// Half a face's edge in 128ths of the grid.
    const HALF: [u16; SIZES] = [0x0800, 0x0a82, 0x0cf1, 0x1040, 0x14da, 0x19f6, 0x20c0, 0x298b, 0x3400, 0x41c0];
    const HALF_IN_GRID: [u16; SIZES] = [0x20, 0x2a, 0x34, 0x41, 0x53, 0x68, 0x83, 0xa6, 0xd0, 0x107];

    pub fn new(step: u8) -> Option<Self> {
        (usize::from(step) < SIZES).then_some(Self(step))
    }

    pub fn step(self) -> u8 {
        self.0
    }

    pub fn half(self) -> u16 {
        Self::HALF[usize::from(self.0)]
    }

    pub fn half_in_grid(self) -> u16 {
        Self::HALF_IN_GRID[usize::from(self.0)]
    }
}

/// Twelfths of a turn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Angle(u8);

impl Angle {
    pub fn new(twelfths: u8) -> Option<Self> {
        (usize::from(twelfths) < ANGLES).then_some(Self(twelfths))
    }

    pub fn twelfths(self) -> u8 {
        self.0
    }

    /// -5 to 6.
    fn signed(self) -> i32 {
        let twelfths = i32::from(self.0);
        if twelfths > 6 { twelfths - 12 } else { twelfths }
    }

    /// `to` seen from here, -5 to 6 twelfths.
    pub fn turn_to(self, to: Self) -> i8 {
        Self((to.0 + 12 - self.0) % 12).signed() as i8
    }

    /// Stock's rule: on either side of twelve o'clock, or on the same side of six o'clock.
    pub fn within(self, other: Self, twelfths: u8) -> bool {
        let limit = i32::from(twelfths);
        (self.signed() - other.signed()).abs() <= limit || (i32::from(self.0) - i32::from(other.0)).abs() <= limit
    }

    pub fn turned(self, by: i8) -> Self {
        Self((i32::from(self.0) + i32::from(by)).rem_euclid(12) as u8)
    }
}

/// Which way the face looks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Side {
    #[default]
    Front,
    One,
    Other,
}

impl Side {
    pub fn new(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Front),
            1 => Some(Self::One),
            2 => Some(Self::Other),
            _ => None,
        }
    }

    pub fn bit(self) -> u8 {
        1 << self as u8
    }

    fn signed(self) -> i8 {
        match self {
            Self::Front => 0,
            Self::One => 1,
            Self::Other => -1,
        }
    }

    pub fn within(self, other: Self, steps: u8) -> bool {
        self.signed().abs_diff(other.signed()) <= steps
    }
}

/// A place with its extent around it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Area {
    pub centre: Pair,
    pub corner: Pair,
    pub extent: Pair,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Hit {
    pub area: Area,
    pub size: Size,
    pub side: Side,
    pub angle: Angle,
    pub score: u16,
    /// The face's share of the grid's height, in percent.
    pub share: u16,
}

/// The three words of a hit: what, and its corner.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Words(pub [u32; 3]);

impl Hit {
    /// `None` for a size, side or angle the search does not have.
    pub fn read(Words([what, x, y]): Words) -> Option<Self> {
        let size = Size::new((what & 0xf) as u8)?;
        let half = size.half();
        let corner = Pair { x: x as u16, y: y as u16 };
        Some(Self {
            area: Area { centre: Pair { x: half.wrapping_add(corner.x), y: half.wrapping_add(corner.y) }, corner, extent: Pair { x: half << 1, y: half << 1 } },
            size,
            side: Side::new((what >> 12 & 3) as u8)?,
            angle: Angle::new((what >> 8 & 0xf) as u8)?,
            score: (what >> 16) as u16,
            share: ((u32::from(half) - 64) * 2 / 306 * 100 >> 7) as u16,
        })
    }

    pub fn grid(&self) -> Pair {
        Pair { x: self.area.centre.x / UNIT, y: self.area.centre.y / UNIT }
    }
}
