//! Reading the camera's memory over the control endpoint.

use crate::descriptors::CONTROL_PACKET;

/// Linux takes no longer control transfer.
pub const LONGEST_READ: usize = 4096;

const MARK: [u8; 8] = *b"XM1READ1";
pub const IDENTITY_BYTES: usize = 32;
pub const AREA_BYTES: usize = 8;
/// So that the list always ends with a short packet.
pub const MOST_AREAS: usize = (LONGEST_READ - CONTROL_PACKET) / AREA_BYTES;

/// Memory answers there past the cache.
const PAST_CACHE: u32 = 0x4000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Build(pub u32);

/// Physical, `end` not included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub start: u32,
    pub end: u32,
}

/// What a computer may read.
#[derive(Clone, Copy, Debug)]
pub struct Areas(&'static [Area]);

impl Areas {
    /// Panics on rows that are empty, out of order, overlapping or above physical memory.
    pub const fn new(rows: &'static [Area]) -> Self {
        assert!(rows.len() <= MOST_AREAS);
        let mut above = 0;
        let mut row = 0;
        while row < rows.len() {
            assert!(rows[row].start >= above && rows[row].start < rows[row].end && rows[row].end <= PAST_CACHE);
            above = rows[row].end;
            row += 1;
        }
        Self(rows)
    }

    /// Fills `to` from the front.
    pub fn list(&self, to: &mut [u8; LONGEST_READ]) -> usize {
        for (place, area) in to.chunks_exact_mut(AREA_BYTES).zip(self.0) {
            place[..4].copy_from_slice(&area.start.to_le_bytes());
            place[4..].copy_from_slice(&area.end.to_le_bytes());
        }
        self.0.len() * AREA_BYTES
    }

    pub fn admit(&self, address: u32, bytes: usize) -> Option<Window> {
        if !(1..=LONGEST_READ).contains(&bytes) {
            return None;
        }
        let start = address.checked_sub(PAST_CACHE).unwrap_or(address);
        let end = start + bytes as u32;
        let inside = |area: &Area| start >= area.start && end <= area.end;
        self.0.iter().any(inside).then_some(Window { address, bytes })
    }
}

/// Lies in one row of `Areas`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    address: u32,
    bytes: usize,
}

impl Window {
    pub const fn address(&self) -> u32 {
        self.address
    }

    pub const fn bytes(&self) -> usize {
        self.bytes
    }
}

/// The memory gave an abort instead of bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Abort;

pub trait Memory {
    /// `to` has the window's length.
    fn copy(&self, window: Window, to: &mut [u8]) -> Result<(), Abort>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reads {
    pub answered: u32,
    pub refused: u32,
    pub aborted: u32,
}

pub fn identity(build: Build, reads: Reads) -> [u8; IDENTITY_BYTES] {
    let mut bytes = [0; IDENTITY_BYTES];
    bytes[..8].copy_from_slice(&MARK);
    let words = [build.0, LONGEST_READ as u32, reads.answered, reads.refused, reads.aborted];
    for (place, word) in bytes[8..].chunks_exact_mut(4).zip(words) {
        place.copy_from_slice(&word.to_le_bytes());
    }
    bytes
}
