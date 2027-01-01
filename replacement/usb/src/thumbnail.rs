//! The small picture in the head of a photo.

use core::ops::Range;

use crate::ptp::Kind;

/// As much of a file as `find` needs: a RAF's own head and the first segment of a JPEG.
pub const HEAD_BYTES: u32 = 0x1_0800;

const RAF_JPEG: usize = 0x54;
const FROM: u16 = 0x201;
const BYTES: u16 = 0x202;

struct Tiff<'a> {
    bytes: &'a [u8],
    big: bool,
}

impl Tiff<'_> {
    fn half(&self, at: usize) -> Option<u16> {
        let bytes = self.bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.big { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) })
    }

    fn word(&self, at: usize) -> Option<usize> {
        let bytes = self.bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.big { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) } as usize)
    }

    fn after(&self, directory: usize) -> Option<usize> {
        self.word(directory + 2 + 12 * usize::from(self.half(directory)?)).filter(|&next| next != 0)
    }

    fn value(&self, directory: usize, tag: u16) -> Option<usize> {
        (0..usize::from(self.half(directory)?))
            .map(|number| directory + 2 + 12 * number)
            .find(|&entry| self.half(entry) == Some(tag))
            .and_then(|entry| self.word(entry + 8))
    }
}

/// `head` is the front of the file.
pub fn find(head: &[u8], kind: Kind) -> Option<Range<usize>> {
    let jpeg = match kind {
        Kind::Photo => 0,
        Kind::Raw => u32::from_be_bytes(head.get(RAF_JPEG..RAF_JPEG + 4)?.try_into().ok()?) as usize,
        Kind::Folder | Kind::Clip => return None,
    };
    let segment = head.get(jpeg..)?;
    if !segment.starts_with(&[0xff, 0xd8, 0xff, 0xe1]) || segment.get(6..12)? != b"Exif\0\0" {
        return None;
    }
    let bytes = segment.get(12..)?;
    let tiff = Tiff { bytes, big: bytes.starts_with(b"MM") };
    let directory = tiff.after(tiff.word(4)?)?;
    let from = tiff.value(directory, FROM)?;
    let to = from.checked_add(tiff.value(directory, BYTES)?)?;
    bytes.get(from..to)?.starts_with(&[0xff, 0xd8]).then(|| jpeg + 12 + from..jpeg + 12 + to)
}
