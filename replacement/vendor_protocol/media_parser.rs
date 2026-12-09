//! Shared byte and sector-backed media metadata parsing for X-M1 1.50.

use crate::filesystem_catalog::{Catalog, Entry};
use crate::filesystem_file_cpu::{FileCpu, FileError, FileHandle, OpenMode, SeekFrom};
use crate::filesystem_runtime::SectorIo;
use crate::filesystem_catalog::CatalogError;
use crate::filesystem_worker::{completion::Translation, PlaybackDispatchError};

#[path = "media_parser_jpeg.rs"]
mod jpeg;
#[path = "media_parser_raf.rs"]
mod raf;
#[path = "media_parser_movie.rs"]
pub mod movie;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaFormat { Jpeg, ExifJpeg, Raf, FujiRaf, Movie }
impl MediaFormat {
    pub fn from_ptp(value: u16) -> Result<Self, MediaError> {
        match value {
            0x3801 => Ok(Self::Jpeg), 0x3808 => Ok(Self::ExifJpeg),
            0x3800 => Ok(Self::Raf), 0xb103 => Ok(Self::FujiRaf),
            0x300d => Ok(Self::Movie), _ => Err(MediaError::UnsupportedFormat),
        }
    }
    pub const fn ptp(self) -> u16 {
        match self { Self::Jpeg => 0x3801, Self::ExifJpeg => 0x3808,
            Self::Raf => 0x3800, Self::FujiRaf => 0xb103, Self::Movie => 0x300d }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaError {
    UnsupportedFormat, InvalidSignature, Malformed, Truncated, MissingDimensions,
    SizeOverflow, ScratchTooSmall, File(FileError),
    Playback(PlaybackReadError),
}
impl From<FileError> for MediaError { fn from(error: FileError) -> Self { Self::File(error) } }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackReadError {
    Status { status: Result<Translation, CatalogError>, read_count: Option<u32> },
    PostRefused,
    Dispatch(PlaybackDispatchError),
    Cancelled,
    UnexpectedReceipt,
}
impl From<PlaybackReadError> for MediaError {
    fn from(error: PlaybackReadError) -> Self { Self::Playback(error) }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThumbRange { pub offset: u32, pub bytes: u32 }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageDimensions {
    pub width: u32, pub height: u32, pub precision: u8, pub components: u8,
    pub sampling: u8,
}

/// Recorded Fujifilm maker-note FocusWarning (not a diagnosis of image sharpness).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusWarning {
    Good,
    OutOfFocus,
    Unknown(u16),
}

/// An original EXIF date string, without a timezone or filesystem-date fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExifDate([u8; 19]);
impl ExifDate {
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.0).unwrap() }

    fn from_ascii(encoded: [u8; 20]) -> Result<Self, MediaError> {
        // EXIF's fixed-width date may also contain the unknown-date blanks.
        // Preserve the recorded text; do not infer or validate civil time.
        let value: [u8; 19] = encoded[..19].try_into().unwrap();
        let canonical = value.iter().enumerate().all(|(index, &byte)| match index {
            4 | 7 | 13 | 16 => byte == b':',
            10 => byte == b' ',
            _ => byte.is_ascii_digit(),
        });
        let unknown = value.iter().enumerate().all(|(index, &byte)|
            byte == b' ' || (matches!(index, 4 | 7 | 13 | 16) && byte == b':'));
        if encoded[19] != 0 || !(canonical || unknown) { return Err(MediaError::Malformed); }
        Ok(Self(value))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExifDates {
    /// IFD0 DateTime (also known as ModifyDate), not the IFD1 thumbnail's date.
    pub modified: Option<ExifDate>,
    /// ExifIFD DateTimeOriginal.
    pub original: Option<ExifDate>,
    /// ExifIFD DateTimeDigitized (also known as CreateDate).
    pub digitized: Option<ExifDate>,
}

/// A recorded unsigned EXIF RATIONAL, without reducing its fraction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExifRational {
    pub numerator: u32,
    pub denominator: u32,
}

/// Values recorded in ExifIFD, not measured exposure or current camera settings.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExifExposure {
    /// ExposureTime, in seconds.
    pub exposure_time: Option<ExifRational>,
    pub f_number: Option<ExifRational>,
    /// Single SHORT PhotographicSensitivity (ISO, tag 0x8827).
    pub iso: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaMetadata {
    pub format: MediaFormat,
    pub primary_width: u32, pub primary_height: u32,
    pub secondary_width: u32, pub secondary_height: u32,
    pub image_width: u32, pub image_height: u32, pub orientation: u16,
    pub focus_warning: Option<FocusWarning>,
    pub exif_dates: ExifDates,
    pub exif_exposure: ExifExposure,
    pub data_size: u32, pub secondary_size: u32,
    pub thumbnail: Option<ThumbRange>, pub bit_depth: u32, pub components: u32,
    pub embedded_image: Option<ThumbRange>,
    pub duration: u32, pub average_size: u32, pub sample_count: u16,
    pub sample_format: u16, pub sample_rate: u32, pub reserved: u32, pub stream_flags: u32,
}
impl MediaMetadata {
    fn image(format: MediaFormat, dimensions: ImageDimensions) -> Self {
        Self { format, primary_width: 0, primary_height: 0,
            secondary_width: 0, secondary_height: 0, image_width: dimensions.width,
            image_height: dimensions.height, orientation: 0, data_size: 0, secondary_size: 0,
            focus_warning: None,
            exif_dates: ExifDates::default(),
            exif_exposure: ExifExposure::default(),
            thumbnail: None, embedded_image: None, bit_depth: u32::from(dimensions.precision) * u32::from(dimensions.components),
            components: u32::from(dimensions.components) * u32::from(dimensions.sampling),
            duration: 0, average_size: 0, sample_count: 0, sample_format: 0,
            sample_rate: 0, reserved: 0, stream_flags: 0 }
    }
}

trait Source {
    fn len(&self) -> u32;
    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), MediaError>;
}
struct Bytes<'a>(&'a [u8]);
impl Source for Bytes<'_> {
    fn len(&self) -> u32 { self.0.len() as u32 }
    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), MediaError> {
        let end = (offset as usize).checked_add(output.len()).ok_or(MediaError::SizeOverflow)?;
        output.copy_from_slice(self.0.get(offset as usize..end).ok_or(MediaError::Truncated)?);
        Ok(())
    }
}
fn bytes<const N: usize>(source: &mut impl Source, at: u32) -> Result<[u8; N], MediaError> {
    let mut output = [0; N]; source.read(at, &mut output)?; Ok(output)
}
fn add(left: u32, right: u32) -> Result<u32, MediaError> {
    left.checked_add(right).ok_or(MediaError::SizeOverflow)
}
fn range(source: &impl Source, start: u32, size: u32) -> Result<u32, MediaError> {
    let end = add(start, size)?;
    if end > source.len() { return Err(MediaError::Truncated); }
    Ok(end)
}
fn be32(source: &mut impl Source, at: u32) -> Result<u32, MediaError> {
    Ok(u32::from_be_bytes(bytes(source, at)?))
}
fn parse_source(source: &mut impl Source, format: MediaFormat) -> Result<MediaMetadata, MediaError> {
    let length = source.len();
    match format {
        MediaFormat::Jpeg | MediaFormat::ExifJpeg => jpeg::parse(source, 0, length, format),
        MediaFormat::Raf | MediaFormat::FujiRaf => raf::parse(source, format),
        MediaFormat::Movie => movie::parse(source),
    }
}
pub fn parse(input: &[u8], format: MediaFormat) -> Result<MediaMetadata, MediaError> {
    u32::try_from(input.len()).map_err(|_| MediaError::SizeOverflow)?;
    parse_source(&mut Bytes(input), format)
}
pub fn parse_thumbnail(input: &[u8]) -> Result<ImageDimensions, MediaError> {
    let length = u32::try_from(input.len()).map_err(|_| MediaError::SizeOverflow)?;
    jpeg::dimensions(&mut Bytes(input), 0, length, false)
}

pub(crate) trait ReadSeek {
    fn seek(&mut self, offset: u32) -> Result<(), MediaError>;
    fn read(&mut self, output: &mut [u8]) -> Result<usize, MediaError>;
}

struct FileReader<'a, I> {
    files: &'a mut FileCpu, io: &'a mut I, handle: FileHandle,
}
impl<I: SectorIo> ReadSeek for FileReader<'_, I> {
    fn seek(&mut self, offset: u32) -> Result<(), MediaError> {
        self.files.seek(self.io, self.handle, SeekFrom::Start(u64::from(offset)))?;
        Ok(())
    }
    fn read(&mut self, output: &mut [u8]) -> Result<usize, MediaError> {
        Ok(self.files.read(self.io, self.handle, output)?)
    }
}

struct FileSource<'a, R> {
    reader: &'a mut R, length: u32,
    scratch: &'a mut [u8], window_start: u32, window_bytes: usize,
}
impl<R: ReadSeek> Source for FileSource<'_, R> {
    fn len(&self) -> u32 { self.length }
    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), MediaError> {
        let end = range(self, offset, u32::try_from(output.len()).map_err(|_| MediaError::SizeOverflow)?)?;
        let mut at = offset;
        while at < end {
            if at < self.window_start || u64::from(at) >= u64::from(self.window_start) + self.window_bytes as u64 {
                self.reader.seek(at)?;
                let expected = self.scratch.len().min((self.length - at) as usize);
                self.window_start = at;
                self.window_bytes = self.reader.read(self.scratch)?;
                if self.window_bytes != expected { return Err(MediaError::Truncated); }
            }
            let start = (at - self.window_start) as usize;
            let count = (end - at) as usize;
            let count = count.min(self.window_bytes - start);
            let destination = (at - offset) as usize;
            output[destination..destination + count].copy_from_slice(&self.scratch[start..start + count]);
            at += count as u32;
        }
        Ok(())
    }
}

pub(crate) fn metadata_from_reader(reader: &mut impl ReadSeek, length: u32,
    format: MediaFormat, scratch: &mut [u8]) -> Result<MediaMetadata, MediaError> {
    if scratch.len() < 32 { return Err(MediaError::ScratchTooSmall); }
    let mut source = FileSource { reader, length, scratch, window_start: 0, window_bytes: 0 };
    parse_source(&mut source, format)
}
pub fn metadata<I: SectorIo>(files: &mut FileCpu, catalog: &mut Catalog<I>, entry: Entry,
    format: MediaFormat, scratch: &mut [u8]) -> Result<MediaMetadata, MediaError> {
    if scratch.len() < 32 { return Err(MediaError::ScratchTooSmall); }
    let handle = files.open(catalog.io(), entry, OpenMode::Read)?;
    let result = (|| {
        let length = u32::try_from(files.stat(handle)?.bytes).map_err(|_| MediaError::SizeOverflow)?;
        let mut reader = FileReader { files, io: catalog.io(), handle };
        metadata_from_reader(&mut reader, length, format, scratch)
    })();
    let closed = files.close(catalog.io(), handle);
    match result { Err(error) => Err(error), Ok(value) => { closed?; Ok(value) } }
}

#[cfg(test)]
#[path = "media_parser_tests.rs"]
mod tests;
