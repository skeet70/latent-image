//! The clip's file: a header of fixed length, then one piece a second, each its sound and then its pictures.
//!
//! The header is byte for byte stock's (`0x11d60ac`, `0x11d7154`, `0x11cb4a0`).

use core::ops::Range;

use crate::format::{Format, Size, SOUND_FRAME_BYTES, SOUND_RATE};

/// With the start of `mdat`.
pub const HEADER_BYTES: usize = 0xf_85c0;
const MDAT: usize = HEADER_BYTES - 8;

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

/// The file ends with the second before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

/// Collects the tables, in their places in the header.
pub struct Header<'a> {
    bytes: &'a mut [u8; HEADER_BYTES],
    format: Format,
    most_bytes: u32,
    seconds: u32,
    /// Pictures of the second that is not complete.
    open: u32,
    open_bytes: u32,
    end: u32,
}

impl<'a> Header<'a> {
    pub fn new(bytes: &'a mut [u8; HEADER_BYTES], format: Format, most_bytes: u32) -> Self {
        Self { bytes, format, most_bytes, seconds: 0, open: 0, open_bytes: 0, end: HEADER_BYTES as u32 }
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
        if end > self.most_bytes.into() {
            return Err(Full);
        }
        self.put(PICTURE_PIECES, self.seconds, piece.at + piece.sound);
        self.seconds += 1;
        self.end = end as u32;
        Ok(Some(piece))
    }

    pub fn keep(&mut self, seconds: u32) {
        if seconds < self.seconds {
            self.end = self.piece(seconds);
            self.seconds = seconds;
        }
        (self.open, self.open_bytes) = (0, 0);
    }

    /// `None` if no second is complete. `tags` is the camera's Exif block.
    pub fn finish(&mut self, created: FileTime, sets: &ParameterSets, tags: &[u8]) -> Option<&[u8; HEADER_BYTES]> {
        if self.seconds == 0 || tags.len() > MOST_TAG_BYTES {
            return None;
        }
        let (format, rate, seconds) = (self.format, self.format.rate(), self.seconds);
        let pictures = seconds * rate.pictures();
        let picture_time = pictures * rate.picture_time();
        let sound_frames = seconds * rate.sound_frames();
        let data = self.end - HEADER_BYTES as u32;
        let mut file = Atoms { bytes: self.bytes, at: 0 };

        file.atom(b"ftyp", |file| {
            file.put(b"qt  ");
            file.word(0);
            file.put(b"qt  ");
        });
        file.atom(b"moov", |file| {
            file.atom(b"mvhd", |file| {
                file.times(created);
                file.words([rate.time_scale(), picture_time, 0x0001_0000]);
                file.half(0x0100);
                file.zeros(10);
                file.matrix();
                file.zeros(24);
                file.word(3);
            });
            file.atom(b"trak", |file| {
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
                            file.table(b"stsz", &[0], pictures, PICTURE_SIZES_END);
                            file.table(b"stco", &[], seconds, PICTURE_PIECES_END);
                            for second in 0..seconds {
                                file.entry(0x10, second, second * rate.pictures() + 1);
                            }
                            file.table(b"stss", &[], seconds, KEY_PICTURES_END);
                        });
                    });
                });
            });
            file.atom(b"trak", |file| {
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
                                let piece = file.word_at(PICTURE_PIECES + 4 * second as usize) - rate.sound_bytes();
                                file.entry(0x10, second, piece);
                            }
                            file.table(b"stco", &[], seconds, SOUND_PIECES_END);
                        });
                    });
                });
            });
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
                    file.put(&[size, rate.pictures() as u8, 6, megabytes(data)]);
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

struct Atoms<'a> {
    bytes: &'a mut [u8; HEADER_BYTES],
    at: usize,
}

impl Atoms<'_> {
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

    fn word_at(&self, at: usize) -> u32 {
        u32::from_be_bytes(self.bytes[at..][..4].try_into().unwrap())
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

    /// A table whose `count` entries are already in place, and filler up to `end`.
    fn table(&mut self, tag: &[u8; 4], before: &[u32], count: u32, end: usize) {
        self.atom(tag, |file| {
            file.word(0);
            for &value in before {
                file.word(value);
            }
            file.word(count);
            file.at += 4 * count as usize;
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

    fn fill(&mut self, end: usize) {
        self.atom(b"free", |file| {
            let place = file.next(end - file.at);
            for (index, byte) in file.bytes[place].iter_mut().enumerate() {
                *byte = (index / 2) as u8 & 0x7f | ((index % 2) as u8) << 7;
            }
        });
    }
}
