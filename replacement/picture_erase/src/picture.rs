//! Which picture is meant, and what the camera allows.

use crate::filesystem_format::Cluster;
use crate::filesystem_survey::{file_number, folder_number};

/// An 8.3 name in capitals, padded with spaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShortName(pub [u8; 11]);

/// A folder of `DCIM` and a picture in it, by the DCF rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureName {
    folder: ShortName,
    file: ShortName,
}

impl PictureName {
    pub fn new(folder: ShortName, file: ShortName) -> Option<Self> {
        folder_number(&folder.0)?;
        file_number(&file.0)?;
        Some(Self { folder, file })
    }
    pub fn folder(&self) -> ShortName {
        self.folder
    }
    pub fn file(&self) -> ShortName {
        self.file
    }
}

/// The card's own number and how many cards the camera has seen since its start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CardIdentity {
    pub number: [u8; 16],
    pub insertions: Insertions,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Insertions(pub u32);

/// CRC-32 of a file's first 4 KiB.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeadDigest(pub u32);
impl HeadDigest {
    pub const BYTES: u32 = 4096;
    pub(crate) const START: Self = Self(u32::MAX);
    pub(crate) fn add(self, bytes: &[u8]) -> Self {
        Self(bytes.iter().fold(self.0, |crc, &byte| {
            (0..8).fold(crc ^ u32::from(byte), |word, _| (word >> 1) ^ ((word & 1).wrapping_neg() & 0xedb8_8320))
        }))
    }
}

/// FAT date in the upper half, time in the lower.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Modified(pub u32);

/// The player takes it from the file it opened for the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureIdentity {
    pub card: CardIdentity,
    pub name: PictureName,
    pub size: u32,
    pub first: Cluster,
    pub modified: Modified,
    pub head: HeadDigest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Supply {
    Sufficient,
    Low,
}
impl Supply {
    /// From stock's word at `0x95039c`. 3 is "empty", and stock acts on it; erasing stops one step earlier.
    pub fn from_level(level: u32) -> Self {
        match level {
            0 | 1 | 4 => Self::Sufficient,
            _ => Self::Low,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Conditions {
    pub supply: Supply,
    pub file_open: bool,
    pub write_protected: bool,
}
