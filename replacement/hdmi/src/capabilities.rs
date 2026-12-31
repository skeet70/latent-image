//! The television's capability blocks (EDID with CTA-861 extensions) and the format chosen from them, stock `0x6d658c`.
//!
//! Stock checks neither the checksum nor the kind of a data block, takes the format list only from the first data block
//! of the second block, and finds the HDMI mark at any offset.

use crate::{Format, Link, Signal};

pub const BLOCK_BYTES: usize = 128;

/// Further blocks that are read; a television that announces more keeps them to itself.
pub const MOST_FURTHER_BLOCKS: u8 = 3;

const BASE_HEADER: [u8; 8] = [0, 255, 255, 255, 255, 255, 255, 0];
const CTA_TAG: u8 = 2;
/// Data blocks exist from this revision of the extension on.
const FIRST_REVISION_WITH_DATA: u8 = 3;
const DATA_START: usize = 4;
const CHECKSUM: usize = BLOCK_BYTES - 1;

const VIDEO: u8 = 2;
const VENDOR: u8 = 3;
/// `0x000c03`, least significant byte first.
const HDMI_VENDOR: [u8; 3] = [0x03, 0x0c, 0x00];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockFault {
    Checksum,
    Header,
    /// A data block runs over the end of the data.
    Length,
}

/// What the television has said so far. The default is a television that said nothing usable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    interlaced_1080_at_60: bool,
    interlaced_1080_at_50: bool,
    hdmi: bool,
}

fn checked(block: &[u8; BLOCK_BYTES]) -> Result<(), BlockFault> {
    match block.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) {
        0 => Ok(()),
        _ => Err(BlockFault::Checksum),
    }
}

/// The number of further blocks to read, from the television's first block.
pub fn further_blocks(first: &[u8; BLOCK_BYTES]) -> Result<u8, BlockFault> {
    checked(first)?;
    if first[..BASE_HEADER.len()] != BASE_HEADER {
        return Err(BlockFault::Header);
    }
    Ok(first[126].min(MOST_FURTHER_BLOCKS))
}

impl Capabilities {
    pub const NONE: Self = Self { interlaced_1080_at_60: false, interlaced_1080_at_50: false, hdmi: false };

    /// Takes nothing from a block with a fault.
    pub fn add(self, further: &[u8; BLOCK_BYTES]) -> Result<Self, BlockFault> {
        checked(further)?;
        let [tag, revision, end, ..] = *further;
        if tag != CTA_TAG || revision < FIRST_REVISION_WITH_DATA || end == 0 {
            return Ok(self);
        }
        let mut data = further[..CHECKSUM].get(DATA_START..end.into()).ok_or(BlockFault::Length)?;
        let mut found = self;
        while let [header, rest @ ..] = data {
            let (body, next) = rest.split_at_checked(usize::from(header & 0x1f)).ok_or(BlockFault::Length)?;
            match header >> 5 {
                VIDEO => {
                    let lists = |format: Format| body.iter().any(|code| code & 0x7f == format.code());
                    found.interlaced_1080_at_60 |= lists(Format::Interlaced1080At60);
                    found.interlaced_1080_at_50 |= lists(Format::Interlaced1080At50);
                }
                VENDOR => found.hdmi |= body.starts_with(&HDMI_VENDOR),
                _ => {}
            }
            data = next;
        }
        Ok(found)
    }

    pub const fn signal(self) -> Signal {
        let (format, link) = match self {
            Self { hdmi: false, .. } => (Format::Progressive480, Link::Dvi),
            Self { interlaced_1080_at_60: true, .. } => (Format::Interlaced1080At60, Link::Hdmi),
            Self { interlaced_1080_at_50: true, .. } => (Format::Interlaced1080At50, Link::Hdmi),
            _ => (Format::Progressive480, Link::Hdmi),
        };
        Signal { format, link }
    }
}
