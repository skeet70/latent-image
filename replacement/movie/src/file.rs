//! The clip's file: a header of fixed length, then one piece a second, each its sound and then its pictures.
//!
//! The header is byte for byte stock's (`0x11d60ac`, `0x11d7154`, `0x11cb4a0`). While the clip runs, a `free` box holds
//! its place, and an index behind the data takes its part. [`LENGTH_SECTOR`] says which index counts.

use core::ops::Range;

use crate::format::{Format, Size, SOUND_FRAME_BYTES, SOUND_RATE};

/// With the start of `mdat`.
pub const HEADER_BYTES: usize = 0xf_85c0;
const MDAT: usize = HEADER_BYTES - 8;

pub const SECTOR: usize = 512;
/// The sector with the length of `mdat`. It ends with the first bytes of the data.
pub const LENGTH_SECTOR: usize = MDAT / SECTOR * SECTOR;
pub const FIRST_DATA_BYTES: usize = LENGTH_SECTOR + SECTOR - HEADER_BYTES;

/// The tables have room for 7200 seconds. Stock's file is broken at 7199, where four bytes are left over.
pub const MOST_SECONDS: u32 = 7198;

const PICTURE_SIZES: usize = 0x28e;
const PICTURE_SIZES_END: usize = 0xd_318e;
const PICTURE_PIECES: usize = PICTURE_SIZES_END + 0x10;
const PICTURE_PIECES_END: usize = 0xd_a21e;
const KEY_PICTURES_END: usize = 0xe_12ae;
const SOUND_PIECES_END: usize = 0xe_84db;

pub const MOST_TAG_BYTES: usize = 0x1_0000 - 8;

/// Seconds since the start of 1904, in the camera's local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileTime(pub u32);

/// H.264 parameter sets as the engine gives them, without start code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParameterSets {
    pub sequence: [u8; 28],
    pub picture: [u8; 4],
}

/// A coded picture's length in the file, a multiple of 64 bytes. The rest is filled with zeros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredLength(u32);

impl StoredLength {
    pub const fn of(coded: u32) -> Option<Self> {
        if coded < 5 {
            return None;
        }
        match coded.checked_next_multiple_of(64) {
            Some(stored) => Some(Self(stored)),
            None => None,
        }
    }

    pub const fn bytes(self) -> u32 {
        self.0
    }

    /// Replaces the start code in the picture's first four bytes.
    pub const fn prefix(self) -> [u8; 4] {
        (self.0 - 4).to_be_bytes()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub at: u32,
    pub sound: u32,
    pub pictures: u32,
}

impl Piece {
    pub const fn bytes(self) -> u32 {
        self.sound + self.pictures
    }

    pub const fn end(self) -> u32 {
        self.at + self.bytes()
    }
}

/// Which seconds have an index behind them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indexes {
    /// As stock writes it.
    None,
    FirstAndEvery(u32),
}

impl Indexes {
    pub const fn follows(self, seconds: u32) -> bool {
        match self {
            Self::None => false,
            Self::FirstAndEvery(period) => seconds == 1 || seconds % period == 0,
        }
    }
}

/// The file ends with the second before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

/// Collects the tables, in their places in the header.
pub struct Header<'a> {
    bytes: &'a mut [u8; HEADER_BYTES],
    format: Format,
    most_bytes: u32,
    indexes: Indexes,
    seconds: u32,
    /// Pictures of the second that is not complete.
    open: u32,
    open_bytes: u32,
    end: u32,
}

impl<'a> Header<'a> {
    /// `bytes` becomes the file's beginning while the clip runs.
    pub fn new(bytes: &'a mut [u8; HEADER_BYTES], format: Format, most_bytes: u32, indexes: Indexes) -> Self {
        let mut file = Atoms::at_the_front(bytes);
        file.file_type();
        file.fill(MDAT);
        file.word(8);
        file.put(b"mdat");
        Self { bytes, format, most_bytes, indexes, seconds: 0, open: 0, open_bytes: 0, end: HEADER_BYTES as u32 }
    }

    pub fn bytes(&self) -> &[u8; HEADER_BYTES] {
        self.bytes
    }

    pub const fn seconds(&self) -> u32 {
        self.seconds
    }

    /// The last picture of a second completes its piece.
    pub fn picture(&mut self, stored: StoredLength) -> Result<Option<Piece>, Full> {
        if self.seconds == MOST_SECONDS {
            return Err(Full);
        }
        let pictures = self.format.rate().pictures();
        let entry = PICTURE_SIZES + 4 * (self.seconds * pictures + self.open) as usize;
        self.bytes[entry..][..4].copy_from_slice(&stored.bytes().to_be_bytes());
        self.open += 1;
        self.open_bytes = self.open_bytes.saturating_add(stored.bytes());
        if self.open < pictures {
            return Ok(None);
        }
        let piece = Piece { at: self.end, sound: self.format.rate().sound_bytes(), pictures: self.open_bytes };
        (self.open, self.open_bytes) = (0, 0);
        let end = u64::from(piece.at) + u64::from(piece.sound) + u64::from(piece.pictures);
        let index = match self.indexes {
            Indexes::None => 0,
            Indexes::FirstAndEvery(_) => index_bytes(self.format, self.seconds + 1),
        };
        if end + u64::from(index) > self.most_bytes.into() {
            return Err(Full);
        }
        self.put(PICTURE_PIECES, self.seconds, piece.at + piece.sound);
        self.seconds += 1;
        self.end = end as u32 + if self.indexes.follows(self.seconds) { index } else { 0 };
        Ok(Some(piece))
    }

    pub fn keep(&mut self, seconds: u32) {
        if seconds < self.seconds {
            self.end = self.piece(seconds);
            self.seconds = seconds;
        }
        (self.open, self.open_bytes) = (0, 0);
    }

    /// After [`Self::keep`]: the last second gets an index too, if it has none. Returns whether one has to be written.
    pub fn close(&mut self) -> bool {
        if self.indexes == Indexes::None || self.seconds == 0 || self.indexes.follows(self.seconds) {
            return false;
        }
        self.end += index_bytes(self.format, self.seconds);
        true
    }

    /// The index of the first `seconds` in `to`, which has room for [`index_bytes`].
    pub fn index<'b>(&self, seconds: u32, created: FileTime, sets: &ParameterSets, to: &'b mut [u8]) -> &'b [u8] {
        let length = index_bytes(self.format, seconds) as usize;
        let mut file = Atoms { bytes: &mut to[..length], at: 0, tables: Tables::From(self.bytes) };
        file.atom(b"moov", |file| {
            file.tracks(self.format, created, sets, seconds);
            file.pad(length);
        });
        &to[..length]
    }

    /// [`LENGTH_SECTOR`] when the index of the first `seconds` counts. `first` is the beginning of the data.
    pub fn length_sector(&mut self, seconds: u32, first: &[u8; FIRST_DATA_BYTES]) -> [u8; SECTOR] {
        let index = index_bytes(self.format, seconds);
        let end = if seconds < self.seconds { self.piece(seconds) } else { self.end };
        self.bytes[MDAT..][..4].copy_from_slice(&(end - index - MDAT as u32).to_be_bytes());
        let mut sector = [0; SECTOR];
        let (front, data) = sector.split_at_mut(SECTOR - FIRST_DATA_BYTES);
        front.copy_from_slice(&self.bytes[LENGTH_SECTOR..]);
        data.copy_from_slice(first);
        sector
    }

    /// `None` if no second is complete. `tags` is the camera's Exif block.
    pub fn finish(&mut self, created: FileTime, sets: &ParameterSets, tags: &[u8]) -> Option<&[u8; HEADER_BYTES]> {
        if self.seconds == 0 || tags.len() > MOST_TAG_BYTES {
            return None;
        }
        let (format, seconds) = (self.format, self.seconds);
        let data = self.end - HEADER_BYTES as u32;
        let mut file = Atoms::at_the_front(self.bytes);

        file.file_type();
        file.atom(b"moov", |file| {
            file.tracks(format, created, sets, seconds);
            file.atom(b"udta", |file| {
                file.text(b"\xa9fmt", b"Digital Camera", 0x0e);
                file.text(b"\xa9inf", b"FUJIFILM DIGITAL CAMERA X-M1", 0x38);
                file.atom(b"FFMV", |file| {
                    file.put(b"FUJIFILM MOV STREAM 0100");
                    file.zeros(2);
                    let size = match format.size() {
                        Size::Full => 0x14,
                        Size::Hd => 0x13,
                        Size::Vga => 2,
                    };
                    file.put(&[size, format.rate().pictures() as u8, 6, megabytes(data)]);
                });
                file.atom(b"MVTG", |file| {
                    file.words([0, 1]);
                    file.put(&(tags.len() as u32 + 4).to_le_bytes());
                    file.put(&1u32.to_le_bytes());
                    file.put(tags);
                });
                file.fill(MDAT);
            });
        });
        file.word(data + 8);
        file.put(b"mdat");
        Some(self.bytes)
    }

    fn put(&mut self, table: usize, index: u32, value: u32) {
        self.bytes[table + 4 * index as usize..][..4].copy_from_slice(&value.to_be_bytes());
    }

    fn piece(&self, second: u32) -> u32 {
        let entry = PICTURE_PIECES + 4 * second as usize;
        u32::from_be_bytes(self.bytes[entry..][..4].try_into().unwrap()) - self.format.rate().sound_bytes()
    }
}

/// Wraps at 410 MB, as in stock.
const fn megabytes(data: u32) -> u8 {
    let tenths = data.wrapping_add(0x10_0000).wrapping_mul(5) << 1 >> 20;
    let whole = tenths.div_ceil(10);
    if whole > 0xff { 0xff } else { whole as u8 }
}

/// Bytes of [`Header::index`] for as many seconds.
pub const fn index_bytes(format: Format, seconds: u32) -> u32 {
    const BOXES: u32 = 1071;
    const LEAST_PAD: u32 = 8;
    (BOXES + 4 * seconds * (format.rate().pictures() + 3) + LEAST_PAD).next_multiple_of(64)
}

/// Where the lengths of the pictures and the places of the pieces are.
#[derive(Clone, Copy)]
enum Tables<'a> {
    InPlace,
    From(&'a [u8; HEADER_BYTES]),
}

struct Atoms<'a> {
    bytes: &'a mut [u8],
    at: usize,
    tables: Tables<'a>,
}

impl<'a> Atoms<'a> {
    fn at_the_front(bytes: &'a mut [u8; HEADER_BYTES]) -> Self {
        Self { bytes, at: 0, tables: Tables::InPlace }
    }

    fn file_type(&mut self) {
        self.atom(b"ftyp", |file| {
            file.put(b"qt  ");
            file.word(0);
            file.put(b"qt  ");
        });
    }

    fn tracks(&mut self, format: Format, created: FileTime, sets: &ParameterSets, seconds: u32) {
        let rate = format.rate();
        let pictures = seconds * rate.pictures();
        let picture_time = pictures * rate.picture_time();
        let sound_frames = seconds * rate.sound_frames();

        self.atom(b"mvhd", |file| {
            file.times(created);
            file.words([rate.time_scale(), picture_time, 0x0001_0000]);
            file.half(0x0100);
            file.zeros(10);
            file.matrix();
            file.zeros(24);
            file.word(3);
        });
        self.atom(b"trak", |file| {
            file.track(created, 1, picture_time, false, format.size());
            file.atom(b"mdia", |file| {
                file.media(created, rate.time_scale(), picture_time, b"vide");
                file.atom(b"minf", |file| {
                    file.atom(b"vmhd", |file| file.words([1, 0, 0]));
                    file.data_reference();
                    file.atom(b"stbl", |file| {
                        file.picture_description(format.size(), sets);
                        file.even_times(pictures, rate.picture_time());
                        file.even_pieces(rate.pictures());
                        file.table(b"stsz", &[0], Some(PICTURE_SIZES), pictures, PICTURE_SIZES_END);
                        file.table(b"stco", &[], Some(PICTURE_PIECES), seconds, PICTURE_PIECES_END);
                        for second in 0..seconds {
                            file.entry(0x10, second, second * rate.pictures() + 1);
                        }
                        file.table(b"stss", &[], None, seconds, KEY_PICTURES_END);
                    });
                });
            });
        });
        self.atom(b"trak", |file| {
            file.track(created, 2, picture_time, true, format.size());
            file.atom(b"mdia", |file| {
                file.media(created, SOUND_RATE, sound_frames, b"soun");
                file.atom(b"minf", |file| {
                    file.atom(b"smhd", |file| file.zeros(8));
                    file.data_reference();
                    file.atom(b"stbl", |file| {
                        file.sound_description();
                        file.even_times(sound_frames, 1);
                        file.even_pieces(rate.sound_frames());
                        // Half a frame, as stock writes it.
                        file.atom(b"stsz", |file| file.words([0, SOUND_FRAME_BYTES / 2, sound_frames]));
                        for second in 0..seconds {
                            let piece = file.collected(PICTURE_PIECES + 4 * second as usize) - rate.sound_bytes();
                            file.entry(0x10, second, piece);
                        }
                        file.table(b"stco", &[], None, seconds, SOUND_PIECES_END);
                    });
                });
            });
        });
    }

    fn atom(&mut self, tag: &[u8; 4], body: impl FnOnce(&mut Self)) {
        let start = self.at;
        self.at += 4;
        self.put(tag);
        body(self);
        let length = (self.at - start) as u32;
        self.bytes[start..][..4].copy_from_slice(&length.to_be_bytes());
    }

    fn next(&mut self, count: usize) -> Range<usize> {
        let start = self.at;
        self.at += count;
        start..self.at
    }

    fn put(&mut self, bytes: &[u8]) {
        let place = self.next(bytes.len());
        self.bytes[place].copy_from_slice(bytes);
    }

    fn zeros(&mut self, count: usize) {
        let place = self.next(count);
        self.bytes[place].fill(0);
    }

    fn word(&mut self, value: u32) {
        self.put(&value.to_be_bytes());
    }

    fn words<const N: usize>(&mut self, values: [u32; N]) {
        for value in values {
            self.word(value);
        }
    }

    fn half(&mut self, value: u16) {
        self.put(&value.to_be_bytes());
    }

    /// A word of the tables that [`Header::picture`] filled.
    fn collected(&self, at: usize) -> u32 {
        let from: &[u8] = match self.tables {
            Tables::InPlace => self.bytes,
            Tables::From(tables) => tables,
        };
        u32::from_be_bytes(from[at..][..4].try_into().unwrap())
    }

    /// Version, flags, and created and changed.
    fn times(&mut self, created: FileTime) {
        self.words([0, created.0, created.0]);
    }

    fn matrix(&mut self) {
        self.words([0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000]);
    }

    fn track(&mut self, created: FileTime, number: u32, time: u32, sound: bool, size: Size) {
        self.atom(b"tkhd", |file| {
            file.words([3, created.0, created.0, number, 0, time]);
            file.zeros(12);
            file.half(if sound { 0x0100 } else { 0 });
            file.half(0);
            file.matrix();
            let (width, height) = if sound { (0, 0) } else { (size.width(), size.height()) };
            file.words([u32::from(width) << 16, u32::from(height) << 16]);
        });
        self.atom(b"edts", |file| file.atom(b"elst", |file| file.words([0, 1, time, 0, 0x0001_0000])));
    }

    fn media(&mut self, created: FileTime, scale: u32, time: u32, kind: &[u8; 4]) {
        self.atom(b"mdhd", |file| {
            file.times(created);
            file.words([scale, time, 0]);
        });
        self.atom(b"hdlr", |file| {
            file.word(0);
            file.put(b"mhlr");
            file.put(kind);
            file.zeros(13);
        });
    }

    fn data_reference(&mut self) {
        self.atom(b"dinf", |file| {
            file.atom(b"dref", |file| {
                file.words([0, 1]);
                file.atom(b"url ", |file| file.word(1));
            })
        });
    }

    fn picture_description(&mut self, size: Size, sets: &ParameterSets) {
        self.atom(b"stsd", |file| {
            file.words([0, 1]);
            file.atom(b"avc1", |file| {
                file.zeros(6);
                file.half(1);
                file.zeros(16);
                file.half(size.width());
                file.half(size.height());
                file.words([0x0048_0000, 0x0048_0000, 0]);
                file.half(1);
                file.put(b"\x0aAVC Coding");
                file.zeros(21);
                file.half(24);
                file.half(0xffff);
                file.atom(b"avcC", |file| {
                    file.put(&[1, sets.sequence[1], sets.sequence[2], sets.sequence[3], 0xff, 0xe1]);
                    file.half(sets.sequence.len() as u16);
                    file.put(&sets.sequence);
                    file.put(&[1]);
                    file.half(sets.picture.len() as u16);
                    file.put(&sets.picture);
                });
            });
        });
    }

    fn sound_description(&mut self) {
        self.atom(b"stsd", |file| {
            file.words([0, 1]);
            file.atom(b"sowt", |file| {
                file.zeros(6);
                file.half(1);
                file.zeros(8);
                file.half(2);
                file.half(16);
                file.zeros(4);
                file.word(SOUND_RATE << 16);
            });
        });
    }

    fn even_times(&mut self, samples: u32, time: u32) {
        self.atom(b"stts", |file| file.words([0, 1, samples, time]));
    }

    fn even_pieces(&mut self, samples: u32) {
        self.atom(b"stsc", |file| file.words([0, 1, 1, samples, 1]));
        self.fill(self.at + 12);
    }

    /// A table with filler up to `end`. Its `count` entries are in place, or [`Header::picture`] put them at `collected`.
    fn table(&mut self, tag: &[u8; 4], before: &[u32], collected: Option<usize>, count: u32, end: usize) {
        self.atom(tag, |file| {
            file.word(0);
            for &value in before {
                file.word(value);
            }
            file.word(count);
            let place = file.next(4 * count as usize);
            if let (Tables::From(tables), Some(at)) = (file.tables, collected) {
                let bytes = place.len();
                file.bytes[place].copy_from_slice(&tables[at..][..bytes]);
            }
        });
        self.fill(end);
    }

    /// Entry of a table that starts here with a head of `head` bytes.
    fn entry(&mut self, head: usize, index: u32, value: u32) {
        self.bytes[self.at + head + 4 * index as usize..][..4].copy_from_slice(&value.to_be_bytes());
    }

    fn text(&mut self, tag: &[u8; 4], text: &[u8], length: u16) {
        self.atom(tag, |file| {
            file.half(length);
            file.half(0);
            file.put(text);
            file.zeros(usize::from(length) - text.len());
        });
    }

    fn pad(&mut self, end: usize) {
        self.atom(b"free", |file| file.zeros(end - file.at));
    }

    /// Filler keeps the tables at the front in their places. An index has none.
    fn fill(&mut self, end: usize) {
        if let Tables::From(_) = self.tables {
            return;
        }
        self.atom(b"free", |file| {
            let place = file.next(end - file.at);
            for (index, byte) in file.bytes[place].iter_mut().enumerate() {
                *byte = (index / 2) as u8 & 0x7f | ((index % 2) as u8) << 7;
            }
        });
    }
}
