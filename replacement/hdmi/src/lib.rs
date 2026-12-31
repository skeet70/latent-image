//! The hardware-free part of the owned HDMI output: which format a television gets, which output is on, where the
//! interface's plane lies, and the transmitter's register writes.
//!
//! Stock addresses are X-M1 1.50, read from the bytes and from x70view
//! `55436fc85c0560dd252b0410af6f2427fe198cd3`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod capabilities;
#[cfg(test)]
mod capabilities_tests;
pub mod channel;
pub mod driver;
#[cfg(test)]
mod driver_tests;
pub mod output;
#[cfg(test)]
mod output_tests;
pub mod placement;
pub mod transmitter;

/// The formats stock can choose with the configuration of Body B.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Interlaced1080At60,
    Interlaced1080At50,
    Progressive480,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Interlaced1080At60, Self::Interlaced1080At50, Self::Progressive480];

    /// CTA-861 video identification code.
    pub const fn code(self) -> u8 {
        match self {
            Self::Interlaced1080At60 => 5,
            Self::Interlaced1080At50 => 20,
            Self::Progressive480 => 2,
        }
    }
}

/// Whether the television takes HDMI's data packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Hdmi,
    Dvi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub format: Format,
    pub link: Link,
}
