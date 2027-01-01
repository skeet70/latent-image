//! Keeps stock's file open from creating over a name that a folder below `DCIM` already holds.
//!
//! Stock's own search compares 8.3 names on FAT and does not fold case on exFAT. [`holds`] finds the spellings it misses.
//! A picture's RAW and JPEG share a number, so a name counts as taken when the folder holds either of the two.

#![cfg_attr(not(test), no_std)]

#[cfg(not(test))]
mod stock;
#[cfg(any(card_writer, test))]
pub mod picture;
#[cfg(all(card_writer, not(test)))]
mod picture_stock;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_card.rs"]
pub mod filesystem_card;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_catalog.rs"]
pub mod filesystem_catalog;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_exfat.rs"]
pub mod filesystem_exfat;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_exfat_save.rs"]
pub mod filesystem_exfat_save;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_file_cpu.rs"]
pub mod filesystem_file_cpu;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_format.rs"]
pub mod filesystem_format;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_mount.rs"]
pub mod filesystem_mount;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_permit.rs"]
pub mod filesystem_permit;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_sector.rs"]
pub mod filesystem_sector;
#[cfg(card_erase)]
#[path = "../../vendor_protocol/filesystem_survey.rs"]
pub mod filesystem_survey;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_tables.rs"]
pub mod filesystem_tables;
#[cfg(card_writer)]
#[path = "../../vendor_protocol/filesystem_writer.rs"]
pub mod filesystem_writer;
#[cfg(card_erase)]
#[path = "../../picture_erase/src/chain.rs"]
pub mod chain;
#[cfg(card_erase)]
#[path = "../../picture_erase/src/erase.rs"]
pub mod erase;
#[cfg(card_erase)]
#[path = "../../picture_erase/src/exfat.rs"]
mod exfat;
#[cfg(card_erase)]
#[path = "../../picture_erase/src/identity.rs"]
pub mod identity;
#[cfg(card_listing)]
#[path = "../../picture_erase/src/listing.rs"]
pub mod listing;
#[cfg(card_erase)]
#[path = "../../picture_erase/src/order.rs"]
pub mod order;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Failure(pub u32);

pub type Slot = [u8; 32];

/// The 32-byte slots of one folder, up to its end.
pub trait Folder {
    fn next(&mut self) -> Result<Option<&Slot>, Failure>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Fat,
    ExFat,
}

/// An 8.3 name written out, `DSCF0001.JPG`.
pub struct Name {
    bytes: [u8; 12],
    length: usize,
}

impl Name {
    /// From the 11 padded upper-case bytes of stock's search.
    pub fn from_padded(padded: &[u8; 11]) -> Self {
        let mut name = Self { bytes: [0; 12], length: 0 };
        let (stem, extension) = padded.split_at(8);
        for &byte in stem.iter().filter(|&&byte| byte != b' ') {
            name.push(byte);
        }
        if extension[0] != b' ' {
            name.push(b'.');
        }
        for &byte in extension.iter().filter(|&&byte| byte != b' ') {
            name.push(byte);
        }
        name
    }

    /// The other file of a picture: `.JPG` for `.RAF`, `.RAF` for `.JPG`.
    pub fn partner(padded: &[u8; 11]) -> Option<[u8; 11]> {
        let [a, b, c, d, e, f, g, h, extension @ ..] = *padded;
        let [x, y, z] = match &extension {
            b"JPG" => *b"RAF",
            b"RAF" => *b"JPG",
            _ => return None,
        };
        Some([a, b, c, d, e, f, g, h, x, y, z])
    }

    fn push(&mut self, byte: u8) {
        if let Some(place) = self.bytes.get_mut(self.length) {
            *place = byte;
            self.length += 1;
        }
    }

    /// Whether `unit` is this name's letter at `index`, or the zero behind it.
    fn is_at(&self, index: usize, unit: u16) -> bool {
        let Some(&byte) = self.bytes.get(index).filter(|_| index < self.length) else {
            return index > self.length || unit == 0;
        };
        // The up-case table also maps U+0131 to `I` and U+017F to `S`.
        let folded = match unit {
            0x61..=0x7a => unit - 0x20,
            0x131 => 0x49,
            0x17f => 0x53,
            unit => unit,
        };
        folded == u16::from(byte)
    }
}

fn letters(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.chunks_exact(2).map(|pair| pair.iter().rev().fold(0, |unit, &byte| unit << 8 | u16::from(byte)))
}
const ONLY_LONG_SLOT: u8 = 0x41;
const LONG_NAME: u8 = 0x0f;
const FILE: u8 = 0x85;
const STREAM: u8 = 0xc0;
const LABEL: u8 = 8;
const LETTERS: u8 = 0xc1;

/// Whether a name in `folder` equals one of the `padded` ones. A damaged entry set that holds the name counts.
pub fn holds(folder: &mut impl Folder, format: Format, padded: &[[u8; 11]]) -> Result<bool, Failure> {
    let mut previous = 0;
    let mut length = 0;
    while let Some(slot) = folder.next()? {
        for padded in padded {
            if is_in(slot, format, padded, if previous == STREAM { length } else { 0 }) {
                return Ok(true);
            }
        }
        let kind = slot[0];
        if kind == STREAM {
            length = if previous == FILE { slot[3].into() } else { 0 };
        }
        previous = kind;
    }
    Ok(false)
}

/// `length` is the name's, from the slot before an exFAT name's letters.
#[inline(never)]
fn is_in(slot: &Slot, format: Format, padded: &[u8; 11], length: usize) -> bool {
    let name = Name::from_padded(padded);
    match format {
        Format::Fat if slot[11] == LONG_NAME => {
            slot[0] == ONLY_LONG_SLOT && letters(&slot[1..11]).chain(letters(&slot[14..26])).chain(letters(&slot[28..])).enumerate().all(|(index, unit)| name.is_at(index, unit))
        }
        Format::Fat => slot[11] & LABEL == 0 && slot[..11] == *padded,
        Format::ExFat => slot[0] == LETTERS && length == name.length && letters(&slot[2..]).take(length).enumerate().all(|(index, unit)| name.is_at(index, unit)),
    }
}

pub fn below_dcim(path: &[u8; 8]) -> bool {
    path[1..3] == *b":\\" && path[3..7].eq_ignore_ascii_case(b"DCIM") && path[7] == b'\\'
}

/// A path without its extension.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stem([u8; 32]);

impl Stem {
    pub const NONE: Self = Self([0; 32]);

    /// `None` for a path without an extension in its first 32 bytes.
    pub fn of(path: impl Iterator<Item = u8>) -> Option<Self> {
        let mut stem = Self::NONE;
        for (place, byte) in stem.0.iter_mut().zip(path) {
            match byte {
                b'.' => return Some(stem),
                0 => return None,
                byte => *place = byte.to_ascii_uppercase(),
            }
        }
        None
    }
}

pub fn creates(mode: u8) -> bool {
    matches!(mode.to_ascii_lowercase(), b'w' | b's')
}
