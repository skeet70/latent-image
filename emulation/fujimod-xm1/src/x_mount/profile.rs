//! What a lens says of itself: its description, a second page and its profile.

use super::wire::{Page, PageHeader};
use serde::{Deserialize, Serialize};

const DESCRIPTION_BYTES: usize = 0x80;
const PROFILE_PAGE_BYTES: usize = 0x800;
/// The profile's last pages, which stock keeps in front of the others.
const FRONT_PAGES: usize = 4;

/// A key of stock's settings, among which it keeps the profile.
#[derive(Clone, Copy)]
struct Key(usize);
const FRONT: usize = 0x3e_0000;
const TABLES: usize = 0x3e_2000;

const STOP_COUNT: Key = Key(0x3e_0f82);
const FIRST_STOP: Key = Key(0x3e_22c8);
const LAST_STOP: Key = Key(0x3e_232d);
/// The f-numbers a stop's code stands for, in hundredths.
const F_NUMBERS: Key = Key(0x3e_2530);
const F_NUMBER_CODES: usize = 87;
/// Aperture values in thousandths, a halfword for each stop.
const APERTURE_VALUES: Key = Key(0x3f_2400);
const STOP_CODES: Key = Key(0x3f_4600);
const FOCAL_LENGTH_COUNT: Key = Key(0x3e_0f80);
/// In hundredths of a millimetre, three bytes each.
const FOCAL_LENGTHS_FINE: Key = Key(0x3e_2007);
/// In tenths of a millimetre.
const FOCAL_LENGTHS: Key = Key(0x3e_2134);
/// The same field of view on 36 by 24 mm, in tenths of a millimetre.
const EQUIVALENTS: Key = Key(0x3e_21fd);
/// The third letter of a lens's kind: `S` one focal length, `Z` several.
const KIND: Key = Key(0x3e_0002);
const DESCRIBED_KIND: usize = 10;
const MOST_FOCAL_LENGTHS: usize = 10;
/// Tables with a record of so many bytes for each focal length. The recorded lens leaves every record but the first at `0xff`.
const BY_FOCAL_LENGTH: [(Key, usize); 48] = [
    (Key(0x3e_0317), 2), (Key(0x3e_03e0), 2), (Key(0x3e_04a9), 2), (Key(0x3e_0572), 2), (Key(0x3e_063b), 2), (Key(0x3e_0704), 2), (Key(0x3e_07cd), 2),
    (Key(0x3e_07e2), 2), (Key(0x3e_07f7), 2), (Key(0x3e_08c0), 2), (Key(0x3e_0989), 2), (Key(0x3e_09a2), 2), (Key(0x3e_0a6b), 2), (Key(0x3e_0b40), 2),
    (Key(0x3e_0c09), 2), (Key(0x3e_0cd2), 2), (Key(0x3e_0d9b), 2), (FIRST_STOP, 1), (LAST_STOP, 1), (Key(0x3e_23a0), 2), (Key(0x3e_2469), 2),
    (Key(0x3e_2643), 2), (Key(0x3e_2800), 2), (Key(0x3e_28c9), 2), (Key(0x3e_2992), 2), (Key(0x3e_2a5b), 2), (Key(0x3e_2b24), 2), (Key(0x3e_2bed), 2),
    (Key(0x3e_2cf4), 2), (Key(0x3e_2dbd), 2), (Key(0x3e_2e86), 2), (Key(0x3e_4999), 2), (Key(0x3e_c000), 12), (Key(0x3e_c4b0), 63), (Key(0x3e_dd4c), 84),
    (Key(0x3f_0000), 12), (Key(0x3f_04b0), 28), (Key(0x3f_0fa0), 28), (Key(0x3f_1b00), 22), (APERTURE_VALUES, 62), (Key(0x3f_3d00), 22), (STOP_CODES, 31),
    (Key(0x3f_5300), 12), (Key(0x3f_5560), 12), (Key(0x3f_57c0), 12), (Key(0x3f_5a20), 12), (Key(0x3e_4761), 1), (Key(0x3e_47c6), 1),
];
/// Stops in a row of stock's tables. An order names a stop of the second half by its number plus this.
pub(crate) const MOST_STOPS: u8 = 31;

/// In hundredths.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub(crate) struct FNumber(u16);
impl FNumber {
    /// The profile uses nominal thirds of a stop.
    pub(crate) fn aperture_value(self) -> ApertureValue {
        let thirds = (6.0 * (f64::from(self.0) / 100.0).log2()).round() as i32;
        ApertureValue(thirds * 1000 / 3)
    }
}
 
/// APEX aperture in thousandths.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub(crate) struct ApertureValue(i32);

impl ApertureValue {
    pub(crate) fn transmission(self) -> f64 { (-f64::from(self.0) / 1000.0).exp2() }
}

/// In tenths of a millimetre.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub(crate) struct FocalLength(u16);
impl FocalLength {
    fn equivalent(self) -> u16 { (u32::from(self.0) * 3 / 2) as u16 }
}

pub(crate) struct LensData(Vec<u8>);
impl LensData {
    pub(crate) fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let profile = bytes.len().checked_sub(2 * DESCRIPTION_BYTES).filter(|bytes| bytes % PROFILE_PAGE_BYTES == 0).ok_or("the lens data end inside a page")?;
        // Stock writes past its bank from 129 pages on.
        if !(FRONT_PAGES..=128).contains(&(profile / PROFILE_PAGE_BYTES)) { return Err("a lens profile has 4 to 128 pages".into()); }
        Ok(Self(bytes))
    }

    pub(crate) fn profile_pages(&self) -> u16 { ((self.0.len() - 2 * DESCRIPTION_BYTES) / PROFILE_PAGE_BYTES) as u16 }

    pub(crate) fn page(&self, page: Page, header: PageHeader) -> &[u8] {
        let (description, rest) = self.0.split_at(DESCRIPTION_BYTES);
        let (second, profile) = rest.split_at(DESCRIPTION_BYTES);
        match page {
            Page::Description => description,
            Page::Second => second,
            Page::Camera => &[],
            Page::Profile => profile.chunks_exact(PROFILE_PAGE_BYTES).nth(header.0.into()).unwrap_or(&[]),
        }
    }

    fn at(&mut self, Key(key): Key, offset: usize, bytes: usize) -> Result<&mut [u8], String> {
        let front = self.0.len() - FRONT_PAGES * PROFILE_PAGE_BYTES;
        let (start, end) = if key < TABLES { (front + key - FRONT, self.0.len()) } else { (2 * DESCRIPTION_BYTES + key - TABLES, front) };
        let place = start + offset..start + offset + bytes;
        if place.end > end { return Err(format!("the lens's profile ends before {:#x}", key + offset)); }
        Ok(&mut self.0[place])
    }

    /// In thousandths, for the first focal length, the widest stop first.
    pub(crate) fn aperture_values(&mut self) -> Result<Vec<ApertureValue>, String> {
        let count = self.at(STOP_COUNT, 0, 1)?[0];
        if !(1..=MOST_STOPS).contains(&count) { return Err("the scene needs a lens with a declared aperture".into()); }
        Ok(self.at(APERTURE_VALUES, 0, 2 * usize::from(count))?.chunks_exact(2).map(|word| ApertureValue(i16::from_le_bytes([word[0], word[1]]).into())).collect())
    }

    /// Every focal length has the first one's focus places, stops and corrections. After `set_stops`.
    pub(crate) fn set_focal_lengths(&mut self, lengths: &[FocalLength]) -> Result<(), String> {
        if !(2..=MOST_FOCAL_LENGTHS).contains(&lengths.len()) || !lengths.is_sorted_by(|shorter, longer| shorter < longer) {
            return Err("a zoom has 2 to 10 focal lengths, the shortest first".into());
        }
        for (key, bytes) in BY_FOCAL_LENGTH { self.at(key, 0, bytes * lengths.len())?.chunks_exact_mut(bytes).reduce(|first, record| { record.copy_from_slice(first); first }); }
        for (index, length) in lengths.iter().enumerate() {
            self.at(FOCAL_LENGTHS_FINE, 3 * index, 3)?.copy_from_slice(&(u32::from(length.0) * 10).to_le_bytes()[..3]);
            self.at(FOCAL_LENGTHS, 2 * index, 2)?.copy_from_slice(&length.0.to_le_bytes());
            self.at(EQUIVALENTS, 2 * index, 2)?.copy_from_slice(&length.equivalent().to_le_bytes());
        }
        self.at(FOCAL_LENGTH_COUNT, 0, 1)?[0] = lengths.len() as u8;
        self.at(KIND, 0, 1)?[0] = b'Z';
        self.0[DESCRIBED_KIND] = b'Z';
        Ok(())
    }

    /// For the first focal length.
    pub(crate) fn set_stops(&mut self, stops: &[FNumber]) -> Result<(), String> {
        let count = u8::try_from(stops.len()).ok().filter(|count| (1..=MOST_STOPS).contains(count)).ok_or("a lens has 1 to 31 stops")?;
        if !stops.is_sorted_by(|wider, narrower| wider < narrower) { return Err("a lens's stops go from the widest on".into()); }
        let known: Vec<FNumber> = self.at(F_NUMBERS, 0, 2 * F_NUMBER_CODES)?.chunks_exact(2).map(|word| FNumber(u16::from_le_bytes([word[0], word[1]]))).collect();
        for (index, stop) in stops.iter().enumerate() {
            let code = known.iter().skip(1).position(|known| known == stop).ok_or_else(|| format!("the profile has no code for f/{}", f64::from(stop.0) / 100.0))? + 1;
            self.at(STOP_CODES, index, 1)?[0] = code as u8;
            self.at(APERTURE_VALUES, 2 * index, 2)?.copy_from_slice(&(stop.aperture_value().0 as i16).to_le_bytes());
        }
        for (key, value) in [(STOP_COUNT, count), (FIRST_STOP, 0), (LAST_STOP, count - 1)] { self.at(key, 0, 1)?[0] = value; }
        Ok(())
    }
}
