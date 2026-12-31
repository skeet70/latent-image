//! The exposure of a picture, from the EXIF block of its file.

use crate::live::{nearest_aperture, nearest_iso, nearest_shutter};
use crate::values::{Aperture, Iso, ShutterSpeed, Stops};
use ui_drawing::Short;

/// What a picture's file says of it. `None` where the file has no such field.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Exposed {
    pub shutter: Option<ShutterSpeed>,
    pub aperture: Option<Aperture>,
    pub iso: Option<Iso>,
    pub compensation: Option<Stops>,
    /// `2026-12-30`
    pub date: Option<Short>,
    /// `21:45`
    pub time: Option<Short>,
}

const EXIF_DIRECTORY: u16 = 0x8769;
const EXPOSURE_TIME: u16 = 0x829a;
const F_NUMBER: u16 = 0x829d;
const SENSITIVITY: u16 = 0x8827;
const TAKEN: u16 = 0x9003;
const EXPOSURE_BIAS: u16 = 0x9204;

/// A TIFF block. Every place in it counts from its start.
struct Block<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl<'a> Block<'a> {
    /// `bytes` begins behind `Exif\0\0`.
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let little = match bytes.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { bytes, little })
    }
    fn array<const N: usize>(&self, at: u32) -> Option<[u8; N]> {
        let at = usize::try_from(at).ok()?;
        self.bytes.get(at..at.checked_add(N)?)?.try_into().ok()
    }
    fn half(&self, at: u32) -> Option<u16> {
        self.array(at).map(if self.little { u16::from_le_bytes } else { u16::from_be_bytes })
    }
    fn word(&self, at: u32) -> Option<u32> {
        self.array(at).map(if self.little { u32::from_le_bytes } else { u32::from_be_bytes })
    }
    /// The place of an entry's value field.
    fn entry(&self, directory: u32, tag: u16) -> Option<u32> {
        const ENTRY_BYTES: u32 = 12;
        let first = directory.checked_add(2)?;
        (0..u32::from(self.half(directory)?))
            .map_while(|index| first.checked_add(index * ENTRY_BYTES))
            .find(|entry| self.half(*entry) == Some(tag))?
            .checked_add(8)
    }
    fn ratio(&self, directory: u32, tag: u16) -> Option<(u32, u32)> {
        let at = self.word(self.entry(directory, tag)?)?;
        let ratio = (self.word(at)?, self.word(at.checked_add(4)?)?);
        (ratio.1 != 0).then_some(ratio)
    }
}

fn shutter((above, below): (u32, u32)) -> Option<ShutterSpeed> {
    /// Slower than any time this camera has, and small enough for the arithmetic of `nearest_shutter`.
    const MOST: u64 = 400_000;
    let hundredths = |above: u32, below: u32| u64::from(above) * 100 / u64::from(below.max(1));
    let (sign, size) = if above < below { (1, hundredths(below, above)) } else { (-1, hundredths(above, below)) };
    (above != 0 && size <= MOST).then(|| nearest_shutter(sign * size as i32))?
}

fn aperture((above, below): (u32, u32)) -> Option<Aperture> {
    u32::try_from(u64::from(above) * 100 / u64::from(below)).ok().filter(|hundredths| *hundredths < 10_000).and_then(nearest_aperture)
}

impl Exposed {
    /// `block` begins behind `Exif\0\0`. A field that is damaged or missing stays `None`.
    pub fn read(block: &[u8]) -> Self {
        Self::parse(block).unwrap_or_default()
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let block = Block::new(bytes)?;
        let directory = block.word(block.entry(block.word(4)?, EXIF_DIRECTORY)?)?;
        let sensitivity = || block.half(block.entry(directory, SENSITIVITY)?).map(u32::from);
        let bias = || {
            let (above, below) = block.ratio(directory, EXPOSURE_BIAS)?;
            let thirds = (i64::from(above as i32) * 6 / i64::from(below as i32) + (above as i32).signum() as i64) / 2;
            Stops::from_thirds(i8::try_from(thirds).ok()?)
        };
        // `2026:12:30 21:45:10`
        let taken: Option<[u8; 16]> = block.entry(directory, TAKEN).and_then(|entry| block.array(block.word(entry)?));
        let digits = |bytes: &[u8]| bytes.iter().all(u8::is_ascii_digit);
        let taken = taken.filter(|text| digits(&text[..4]) && digits(&text[5..7]) && digits(&text[8..10]) && digits(&text[11..13]) && digits(&text[14..16]));
        let text = |bytes: &[u8]| core::str::from_utf8(bytes).map_or(Short::default(), |text| Short::default().text(text));
        let part = |text: Short, bytes: &[u8]| text.text(core::str::from_utf8(bytes).unwrap_or(""));
        Some(Self {
            shutter: block.ratio(directory, EXPOSURE_TIME).and_then(shutter),
            aperture: block.ratio(directory, F_NUMBER).and_then(aperture),
            iso: sensitivity().and_then(nearest_iso),
            compensation: bias(),
            date: taken.map(|taken| part(part(text(&taken[..4]).text("-"), &taken[5..7]).text("-"), &taken[8..10])),
            time: taken.map(|taken| part(text(&taken[11..13]).text(":"), &taken[14..16])),
        })
    }
}
