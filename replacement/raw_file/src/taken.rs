//! What the preview's Exif data says about the picture.

use crate::Refusal;

/// How the camera was held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Level,
    UpsideDown,
    Clockwise,
    Counterclockwise,
}
impl Orientation {
    pub const fn from_exif(value: u16) -> Self {
        match value {
            3 => Self::UpsideDown,
            6 => Self::Clockwise,
            8 => Self::Counterclockwise,
            _ => Self::Level,
        }
    }
}

/// An f-number in hundredths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hundredths(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub orientation: Orientation,
    /// `DateTimeOriginal` and `DateTimeDigitized`.
    pub dates: [[u8; 20]; 2],
    /// `MaxApertureValue`, in the APEX unit.
    pub largest_aperture: Hundredths,
    pub stabilized: bool,
    pub rating: u32,
}

impl Taken {
    /// `exif` starts behind `Exif\0\0`. A tag that is missing reads as 0.
    pub fn read(exif: &[u8]) -> Result<Self, Refusal> {
        let tiff = Tiff { bytes: exif, little: match exif.get(..4) {
            Some(b"II\x2a\0") => true,
            Some(b"MM\0\x2a") => false,
            _ => return Err(Refusal::Damaged),
        } };
        let main = tiff.word(4)?;
        let detail = tiff.find(main, 0x8769)?.map(|entry| tiff.word(entry.value)).transpose()?.ok_or(Refusal::Damaged)?;
        let orientation = tiff.find(main, 0x0112)?.map(|entry| tiff.half(entry.value)).transpose()?.unwrap_or(1);
        let mut dates = [[0; 20]; 2];
        for (date, tag) in dates.iter_mut().zip([0x9003, 0x9004]) {
            if let Some(entry) = tiff.find(detail, tag)?.filter(|entry| entry.count == 20) {
                date.copy_from_slice(tiff.bytes(entry.value, 20)?);
            }
        }
        let largest_aperture = Hundredths(tiff.find(detail, 0x9205)?.map(|entry| tiff.hundredths(entry.value)).transpose()?.unwrap_or(0));
        let maker = tiff.find(detail, 0x927c)?.map(|entry| tiff.maker(&entry)).transpose()?;
        let (mut stabilized, mut rating) = (false, 0);
        if let Some(maker) = maker {
            stabilized = maker.find(MAKER_DIRECTORY, 0x1422)?.map(|entry| maker.half(entry.value)).transpose()? == Some(1);
            rating = maker.find(MAKER_DIRECTORY, 0x1431)?.map(|entry| maker.word(entry.value)).transpose()?.unwrap_or(0);
        }
        Ok(Self { orientation: Orientation::from_exif(orientation), dates, largest_aperture, stabilized, rating })
    }
}

const MAKER_DIRECTORY: u32 = 12;

struct Tiff<'a> {
    bytes: &'a [u8],
    little: bool,
}
struct Entry {
    count: u32,
    value: u32,
}
impl<'a> Tiff<'a> {
    fn bytes(&self, at: u32, count: u32) -> Result<&'a [u8], Refusal> {
        let end = at.checked_add(count).ok_or(Refusal::Damaged)?;
        self.bytes.get(at as usize..end as usize).ok_or(Refusal::Damaged)
    }
    fn half(&self, at: u32) -> Result<u16, Refusal> {
        let bytes = self.bytes(at, 2)?.try_into().unwrap();
        Ok(if self.little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    }
    fn word(&self, at: u32) -> Result<u32, Refusal> {
        let bytes = self.bytes(at, 4)?.try_into().unwrap();
        Ok(if self.little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) })
    }
    fn hundredths(&self, at: u32) -> Result<u32, Refusal> {
        let (over, under) = (self.word(at)?, self.word(at + 4)?);
        (u64::from(over) * 100).checked_div(under.into()).and_then(|value| value.try_into().ok()).ok_or(Refusal::Damaged)
    }

    fn find(&self, directory: u32, tag: u16) -> Result<Option<Entry>, Refusal> {
        for index in 0..u32::from(self.half(directory)?) {
            let entry = directory.checked_add(2 + 12 * index).ok_or(Refusal::Damaged)?;
            if self.half(entry)? != tag {
                continue;
            }
            let unit = match self.half(entry + 2)? {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 => 4,
                5 | 10 => 8,
                _ => return Err(Refusal::Damaged),
            };
            let count = self.word(entry + 4)?;
            let value = if count.checked_mul(unit).ok_or(Refusal::Damaged)? <= 4 { entry + 8 } else { self.word(entry + 8)? };
            return Ok(Some(Entry { count, value }));
        }
        Ok(None)
    }

    /// Its places count from its own start, and it is little-endian in every file.
    fn maker(&self, entry: &Entry) -> Result<Self, Refusal> {
        let bytes = self.bytes(entry.value, entry.count)?;
        if bytes.starts_with(b"FUJIFILM\x0c\0\0\0") { Ok(Self { bytes, little: true }) } else { Err(Refusal::Damaged) }
    }
}
