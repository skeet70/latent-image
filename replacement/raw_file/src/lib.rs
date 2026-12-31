//! Reads the X-M1's RAF: where its parts lie, and the picture's record that stock saved in it.
//!
//! A reader loads three parts one after the other: [`HEADER_BYTES`] from the start, the block at [`Header::tags`], and
//! [`DIRECTORY_BYTES`] from the start of [`Header::raw`]. The pixels follow and go into the raw frame as they are.
#![no_std]

pub mod taken;

pub const HEADER_BYTES: usize = 0x94;
pub const TAG_BLOCK_BYTES: usize = 22_064;
pub const DIRECTORY_BYTES: usize = 0x800;
/// The part of a picture's record that [`Saved::restore`] writes into, from the record's start.
pub const RECORD_BYTES: usize = 0x27d0;

/// Why a file is not converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotRaf,
    OtherCamera,
    /// Written by a firmware whose record has another layout.
    OtherVersion,
    Damaged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub offset: u32,
    pub bytes: u32,
}
impl Extent {
    fn within(self, file_bytes: u32) -> Option<Self> {
        (self.offset.checked_add(self.bytes)? <= file_bytes).then_some(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// A whole JPEG with the picture's Exif data.
    pub preview: Extent,
    pub tags: Extent,
    pub raw: Extent,
}
impl Header {
    pub fn parse(bytes: &[u8; HEADER_BYTES], file_bytes: u32) -> Result<Self, Refusal> {
        if !bytes.starts_with(b"FUJIFILMCCD-RAW ") {
            return Err(Refusal::NotRaf);
        }
        if &bytes[0x1c..0x21] != b"X-M1\0" {
            return Err(Refusal::OtherCamera);
        }
        let extent = |at| Extent { offset: big(bytes, at), bytes: big(bytes, at + 4) }.within(file_bytes).ok_or(Refusal::Damaged);
        let header = Self { preview: extent(0x54)?, tags: extent(0x5c)?, raw: extent(0x64)? };
        if header.tags.bytes as usize != TAG_BLOCK_BYTES || header.raw.bytes != DIRECTORY_BYTES as u32 + frame::BYTES {
            return Err(Refusal::Damaged);
        }
        Ok(header)
    }
}

/// The sensor's frame as the RAF and the development both hold it: lines of packed 12-bit pixels.
pub mod frame {
    pub const WIDTH: u32 = 5120;
    pub const LINES: u32 = 3288;
    pub const LINE_BYTES: u32 = WIDTH * 12 / 8;
    pub const BYTES: u32 = LINE_BYTES * LINES;
    /// The development's frame has 3298 lines. The file's first pixel is its 33rd in line 8.
    pub const LEAD_BYTES: u32 = 8 * LINE_BYTES + 32 * 12 / 8;
}

/// The black level of each place in the 6 x 6 pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Black(pub [u16; 36]);

/// Checks that the pixels lie as [`frame`] says.
pub fn black_level(directory: &[u8; DIRECTORY_BYTES]) -> Result<Black, Refusal> {
    const ENTRIES: usize = 26;
    const LEVELS: u32 = 224;
    let laid_out: [(u16, u32); 10] = [
        (0xf001, frame::WIDTH), (0xf002, frame::LINES), (0xf003, 12), (0xf004, 4), (0xf005, frame::WIDTH * 12 / 32),
        (0xf006, 0), (0xf007, DIRECTORY_BYTES as u32), (0xf008, frame::BYTES), (0xf009, 142), (0xf00a, LEVELS),
    ];
    let whole = directory.starts_with(b"II\x2a\0\x08\0\0\0")
        && laid_out.iter().enumerate().all(|(index, &(tag, value))| {
            let entry = ENTRIES + 2 + 12 * index;
            // `0xf009` is a property of the camera's configuration, not of the layout.
            half(directory, entry) == tag && (tag == 0xf009 || little(directory, entry + 8) == value)
        });
    if !whole {
        return Err(Refusal::Damaged);
    }
    let mut levels = [0; 36];
    for (index, level) in levels.iter_mut().enumerate() {
        *level = little(directory, LEVELS as usize + 4 * index).try_into().map_err(|_| Refusal::Damaged)?;
    }
    Ok(Black(levels))
}

pub const COEFFICIENT_BLOCK_BYTES: usize = 57;

/// The record's pieces in the file.
struct Piece {
    record: usize,
    saved: usize,
    bytes: usize,
}

const PIECES: [Piece; 8] = [
    Piece { record: 0x424, saved: 0, bytes: 132 },
    Piece { record: 0x4a8, saved: 0x84, bytes: 400 },
    Piece { record: 0x638, saved: 0x214, bytes: 220 },
    Piece { record: 0x714, saved: 0x2f0, bytes: 4768 },
    Piece { record: 0x19b4, saved: 0x1590, bytes: 2136 },
    Piece { record: 0x2210, saved: 0x1de8, bytes: 16 },
    Piece { record: 0x2220, saved: 0x1df8, bytes: 1268 },
    Piece { record: 0x2718, saved: 0x22ec, bytes: 184 },
];

/// The record of the picture as it was when the RAF was written.
#[derive(Clone, Copy)]
pub struct Saved<'a>(&'a [u8]);
impl<'a> Saved<'a> {
    const TAG: u32 = 0xc000;
    const TAGS: u32 = 10;
    /// The last digit differs between firmwares, and stock reads them all.
    const VERSION: u8 = 1;
    const PIECES_BYTES: usize = 0x23a4;
    const COEFFICIENT_BLOCK: usize = 0x53f8;

    pub fn find(block: &'a [u8; TAG_BLOCK_BYTES]) -> Result<Self, Refusal> {
        if big(block, 0) != Self::TAGS {
            return Err(Refusal::Damaged);
        }
        let mut rest = &block[4..];
        loop {
            let (head, tail) = rest.split_first_chunk::<4>().ok_or(Refusal::Damaged)?;
            let tag = u32::from(u16::from_be_bytes([head[0], head[1]]));
            let bytes = usize::from(u16::from_be_bytes([head[2], head[3]]));
            let value = tail.get(..bytes).ok_or(Refusal::Damaged)?;
            if tag == Self::TAG {
                return Self::open(value);
            }
            rest = &tail[bytes..];
        }
    }

    fn open(value: &'a [u8]) -> Result<Self, Refusal> {
        let (version, rest) = value.split_first_chunk::<4>().ok_or(Refusal::Damaged)?;
        if version[3] != Self::VERSION {
            return Err(Refusal::OtherVersion);
        }
        let saved = Self(rest.get(..Self::COEFFICIENT_BLOCK + COEFFICIENT_BLOCK_BYTES).ok_or(Refusal::Damaged)?);
        // The record's own word for the length that stock wrote.
        const LENGTH: usize = 0x19ac - 0x714 + 0x2f0;
        if little(saved.0, LENGTH) as usize != version.len() + Self::PIECES_BYTES {
            return Err(Refusal::Damaged);
        }
        Ok(saved)
    }

    /// What stock selects the coefficients of a conversion with, besides the record.
    pub fn coefficient_block(&self) -> &'a [u8; COEFFICIENT_BLOCK_BYTES] {
        self.0[Self::COEFFICIENT_BLOCK..][..COEFFICIENT_BLOCK_BYTES].try_into().unwrap()
    }

    /// Every byte outside the pieces stays as it is.
    pub fn restore(&self, record: &mut [u8; RECORD_BYTES]) {
        for piece in &PIECES {
            record[piece.record..][..piece.bytes].copy_from_slice(&self.0[piece.saved..][..piece.bytes]);
        }
    }
}

fn big(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn little(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}
