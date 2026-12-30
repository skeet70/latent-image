//! The owned player: which picture, which requests to the decoder and the scaler, and what the screen may show.
//!
//! Stock addresses are X-M1 1.50, read from the bytes and from x70view
//! `55436fc85c0560dd252b0410af6f2427fe198cd3`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod border;
pub mod erase;
pub mod geometry;
pub mod measure;
pub mod photo_file;
pub mod pieces;
pub mod request;
pub mod session;
#[cfg(test)]
mod session_tests;
pub mod view;
pub mod zoom;
#[cfg(test)]
mod stock_tests;

pub use request::{EdgePadding, ScaleRequest};

/// Packed 4:2:2.
pub const BYTES_PER_PIXEL: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct BusAddress(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Size {
    pub width: u16,
    pub height: u16,
}

impl Size {
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }

    pub const fn turned(self) -> Self {
        Self { width: self.height, height: self.width }
    }
}

/// How far a picture in memory has to be turned clockwise to be seen upright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Upright,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Orientation {
    pub const fn is_quarter(self) -> bool {
        matches!(self, Self::Quarter | Self::ThreeQuarters)
    }

    pub const fn rotation(self) -> Rotation {
        match self {
            Self::Upright => Rotation::None,
            Self::Quarter => Rotation::Quarter,
            Self::Half => Rotation::Half,
            Self::ThreeQuarters => Rotation::ThreeQuarters,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    EmptyPicture,
    Shape,
    Target,
    Alignment,
    Reduction,
    Rotation,
}
