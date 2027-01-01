//! What the player needs from the first bytes of a camera JPEG or RAF: sizes, orientation and the 320x240 preview. A RAF
//! is shown by its embedded JPEG, which has no preview.

use crate::geometry::{Margins, Picture, PictureKind};
use crate::request::EdgePadding;
use crate::session::Header;
use crate::{BusAddress, Orientation, Size};

/// Stock reads this much before it shows the preview.
pub const HEAD_BYTES: u32 = 0x1_9000;

const DECODER_OUTPUT: BusAddress = BusAddress(0x4383_cc00);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sampling {
    /// 4:2:2, blocks of 8 lines.
    HalfWidth,
    /// 4:2:0, blocks of 16 lines.
    HalfWidthAndHeight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegSize {
    pub size: Size,
    pub sampling: Sampling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    pub offset: u32,
    pub bytes: u32,
    pub jpeg: JpegSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhotoFile {
    pub photo: JpegSize,
    pub preview: Option<Preview>,
    pub orientation: Orientation,
    /// Offset in the file and length of the block behind `Exif\0\0`.
    pub exif: Option<(u32, u32)>,
    /// Where the photo's JPEG starts in the file, 0 for a JPEG file.
    pub jpeg_offset: u32,
    /// The bytes of the file up to the end of that JPEG.
    pub bytes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    NotJpeg,
    /// The embedded JPEG lies outside the file.
    Truncated,
    /// No picture size before the end of the head.
    NoSize,
    Unsupported,
}

struct Segments<'a> {
    bytes: &'a [u8],
    next: usize,
}

struct Segment<'a> {
    marker: u8,
    start: usize,
    body: &'a [u8],
}

impl<'a> Iterator for Segments<'a> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Segment<'a>> {
        let &[0xff, marker, high, low] = self.bytes.get(self.next..self.next + 4)? else { return None };
        let start = self.next + 4;
        let end = self.next + 2 + usize::from(u16::from_be_bytes([high, low]));
        let body = self.bytes.get(start..end)?;
        self.next = end;
        Some(Segment { marker, start, body })
    }
}

const BASELINE: u8 = 0xc0;
const EXIF: u8 = 0xe1;
const FLASHPIX: u8 = 0xe2;

fn segments(jpeg: &[u8]) -> Result<Segments<'_>, FileError> {
    if jpeg.starts_with(&[0xff, 0xd8]) {
        Ok(Segments { bytes: jpeg, next: 2 })
    } else {
        Err(FileError::NotJpeg)
    }
}

fn jpeg_size(frame: &[u8]) -> Result<JpegSize, FileError> {
    let &[8, h1, h0, w1, w0, 3, _, luma, ..] = frame else { return Err(FileError::Unsupported) };
    let sampling = match luma {
        0x21 => Sampling::HalfWidth,
        0x22 => Sampling::HalfWidthAndHeight,
        _ => return Err(FileError::Unsupported),
    };
    Ok(JpegSize { size: Size::new(u16::from_be_bytes([w1, w0]), u16::from_be_bytes([h1, h0])), sampling })
}

/// The preview is the stream of a FlashPix segment, behind that stream's own header. Stock writes the start marker over
/// the first two bytes (`0x0122013c`), whatever the file holds there.
fn preview(segment: &Segment<'_>) -> Option<Preview> {
    const STREAM: u8 = 2;
    const JPEG: usize = 60;
    if !segment.body.starts_with(b"FPXR\0") || segment.body.get(6) != Some(&STREAM) {
        return None;
    }
    let jpeg = segment.body.get(JPEG..)?;
    let frame = Segments { bytes: jpeg, next: 2 }.find(|segment| segment.marker == BASELINE)?;
    Some(Preview { offset: (segment.start + JPEG) as u32, bytes: jpeg.len() as u32, jpeg: jpeg_size(frame.body).ok()? })
}

/// Start and end of a RAF's JPEG, from the two big-endian words of its directory.
fn embedded_jpeg(raf: &[u8]) -> Option<(u32, u32)> {
    const DIRECTORY: usize = 0x54;
    let word = |at: usize| Some(u32::from_be_bytes(*raf.get(at..)?.first_chunk()?));
    let offset = word(DIRECTORY)?;
    Some((offset, offset.checked_add(word(DIRECTORY + 4)?)?))
}

fn orientation(exif: &[u8]) -> Option<Orientation> {
    const ORIENTATION: u16 = 0x0112;
    let tiff = exif.strip_prefix(b"Exif\0\0")?;
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let half = |at: usize| {
        let bytes = tiff.get(at..)?.first_chunk()?;
        Some(if little { u16::from_le_bytes(*bytes) } else { u16::from_be_bytes(*bytes) })
    };
    let word = |at: usize| {
        let bytes = tiff.get(at..)?.first_chunk()?;
        Some(if little { u32::from_le_bytes(*bytes) } else { u32::from_be_bytes(*bytes) })
    };
    let directory = usize::try_from(word(4)?).ok()?;
    let entries = directory.checked_add(2)?;
    let entry = (0..usize::from(half(directory)?)).map(|index| entries + index * 12).find(|&at| half(at) == Some(ORIENTATION))?;
    match half(entry + 8)? {
        1 => Some(Orientation::Upright),
        3 => Some(Orientation::Half),
        6 => Some(Orientation::Quarter),
        8 => Some(Orientation::ThreeQuarters),
        _ => None,
    }
}

impl PhotoFile {
    pub fn read(head: &[u8], bytes: u32) -> Result<Self, FileError> {
        if !head.starts_with(b"FUJIFILMCCD-RAW ") {
            return Self::read_jpeg(head, 0, bytes);
        }
        let (jpeg_offset, end) = embedded_jpeg(head).filter(|&(_, end)| end <= bytes).ok_or(FileError::Truncated)?;
        Self::read_jpeg(head.get(jpeg_offset as usize..).ok_or(FileError::NoSize)?, jpeg_offset, end)
    }

    fn read_jpeg(head: &[u8], jpeg_offset: u32, bytes: u32) -> Result<Self, FileError> {
        let mut file = Self {
            photo: JpegSize { size: Size::default(), sampling: Sampling::HalfWidth },
            preview: None,
            orientation: Orientation::Upright,
            exif: None,
            jpeg_offset,
            bytes,
        };
        for segment in segments(head)? {
            match segment.marker {
                BASELINE => {
                    file.photo = jpeg_size(segment.body)?;
                    return Ok(file);
                }
                EXIF if segment.body.starts_with(b"Exif\0\0") => {
                    const MARK: usize = 6;
                    file.orientation = orientation(segment.body).unwrap_or(file.orientation);
                    file.exif = Some((jpeg_offset + (segment.start + MARK) as u32, (segment.body.len() - MARK) as u32));
                }
                FLASHPIX => file.preview = preview(&segment).or(file.preview),
                _ => {}
            }
        }
        Err(FileError::NoSize)
    }

    pub fn header(&self) -> Header {
        let shape = (self.photo.size.width.into(), self.photo.size.height.into());
        let picture = |jpeg: JpegSize| Picture {
            address: DECODER_OUTPUT,
            size: jpeg.size,
            unused: Margins::default(),
            edge: EdgePadding::default(),
            slack: jpeg.size.width.wrapping_neg() % 16,
            shape,
            kind: PictureKind::Still,
            always_whole: false,
        };
        Header {
            preview: self.preview.map(|preview| picture(preview.jpeg)),
            photo: picture(self.photo),
            photo_bytes: self.bytes,
            orientation: self.orientation,
            focus_point: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut segment = vec![0xff, marker];
        segment.extend((body.len() as u16 + 2).to_be_bytes());
        segment.extend(body);
        segment
    }

    fn frame(width: u16, height: u16, luma: u8) -> Vec<u8> {
        let mut body = vec![8];
        body.extend(height.to_be_bytes());
        body.extend(width.to_be_bytes());
        body.extend([3, 1, luma, 0, 2, 0x11, 1, 3, 0x11, 1]);
        segment(BASELINE, &body)
    }

    fn exif(orientation: u16) -> Vec<u8> {
        let mut body = b"Exif\0\0II*\0\x08\0\0\0\x02\0".to_vec();
        body.extend([0x0f, 0x01, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
        body.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0]);
        body.extend(orientation.to_le_bytes());
        body.extend([0, 0]);
        segment(EXIF, &body)
    }

    fn photo(orientation: u16) -> Vec<u8> {
        let mut stream = b"FPXR\0\0\x02\0\x02".to_vec();
        stream.resize(60, 0);
        stream.extend([0xff, 0xd8]);
        stream.extend(frame(320, 240, 0x21));
        let mut file = vec![0xff, 0xd8];
        file.extend(exif(orientation));
        file.extend(segment(FLASHPIX, b"FPXR\0\0\x01\0\x03"));
        file.extend(segment(FLASHPIX, &stream));
        file.extend(frame(4896, 2760, 0x21));
        file
    }

    #[test]
    fn a_camera_photo_gives_both_pictures_and_its_orientation() {
        let bytes = photo(6);
        let file = PhotoFile::read(&bytes, 3_000_000).unwrap();
        assert_eq!(file.photo, JpegSize { size: Size::new(4896, 2760), sampling: Sampling::HalfWidth });
        assert_eq!(file.orientation, Orientation::Quarter);
        let (exif, length) = file.exif.unwrap();
        assert_eq!((&bytes[exif as usize..][..4], length), (&b"II*\0"[..], 34));
        let preview = file.preview.unwrap();
        assert_eq!(preview.jpeg.size, Size::new(320, 240));
        assert_eq!(bytes[preview.offset as usize..][..2], [0xff, 0xd8]);
        let header = file.header();
        assert_eq!((header.photo_bytes, header.preview.unwrap().shape), (3_000_000, (4896, 2760)));
    }

    #[test]
    fn a_preview_without_its_start_marker_is_found() {
        let mut bytes = photo(1);
        let start = PhotoFile::read(&bytes, 3_000_000).unwrap().preview.unwrap();
        bytes[start.offset as usize..][..2].fill(0);
        assert_eq!(PhotoFile::read(&bytes, 3_000_000).unwrap().preview, Some(start));
    }

    #[test]
    fn a_width_between_multiples_of_sixteen_leaves_slack() {
        let mut file = vec![0xff, 0xd8];
        file.extend(frame(1000, 750, 0x22));
        let read = PhotoFile::read(&file, 1).unwrap();
        assert_eq!(read.photo.sampling, Sampling::HalfWidthAndHeight);
        assert_eq!((read.header().photo.slack, read.header().preview), (8, None));
    }

    fn raf(jpeg: &[u8]) -> Vec<u8> {
        let mut file = b"FUJIFILMCCD-RAW 0201".to_vec();
        file.resize(0x94, 0);
        file[0x54..0x58].copy_from_slice(&0x94u32.to_be_bytes());
        file[0x58..0x5c].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        file.extend(jpeg);
        file.extend([0x55; 64]);
        file
    }

    #[test]
    fn a_raf_is_shown_by_its_embedded_jpeg() {
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend(exif(8));
        jpeg.extend(frame(1920, 1280, 0x21));
        let file = raf(&jpeg);
        let read = PhotoFile::read(&file, file.len() as u32).unwrap();
        assert_eq!((read.photo.size, read.orientation, read.preview), (Size::new(1920, 1280), Orientation::ThreeQuarters, None));
        assert_eq!((read.jpeg_offset, read.bytes), (0x94, 0x94 + jpeg.len() as u32));
        assert_eq!(PhotoFile::read(&file, 0x94 + jpeg.len() as u32 - 1), Err(FileError::Truncated));
    }

    #[test]
    fn no_damaged_start_is_taken_for_a_photo_or_leaves_the_bytes() {
        let bytes = photo(1);
        for end in 0..bytes.len() - 1 {
            assert!(PhotoFile::read(&bytes[..end], 1).is_err(), "{end}");
        }
        for at in 0..bytes.len() {
            for value in [0, 0x7f, 0xff] {
                let mut bytes = bytes.clone();
                bytes[at] = value;
                let _ = PhotoFile::read(&bytes, 1);
            }
        }
        assert_eq!(PhotoFile::read(b"GIF89a", 1), Err(FileError::NotJpeg));
    }
}
