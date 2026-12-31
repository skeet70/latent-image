//! Which files the owned writer takes, and stock's numbers for its results.

use crate::below_dcim;

const CLIPS: bool = cfg!(card_clips);

/// What the file service hands an open.
pub type OpenPath = [u8; 48];

/// A picture in a folder of `DCIM`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Picture<'a> {
    pub folder_path: &'a str,
    pub folder: &'a str,
    pub name: &'a str,
}

impl<'a> Picture<'a> {
    pub fn of(path: &'a OpenPath) -> Option<Self> {
        if !below_dcim(path.first_chunk()?) {
            return None;
        }
        let path = core::str::from_utf8(path.split(|byte| *byte == 0).next()?).ok()?;
        let (folder_path, name) = path.rsplit_once('\\')?;
        let (_, folder) = folder_path.rsplit_once('\\')?;
        let depth = folder_path.bytes().filter(|byte| *byte == b'\\').count();
        let picture = Self { folder_path, folder, name };
        (depth == 2 && (name.ends_with(".JPG") || name.ends_with(".RAF") || picture.is_clip())).then_some(picture)
    }

    pub fn is_clip(&self) -> bool { CLIPS && self.name.ends_with(".MOV") }

    /// The numbers in `100_FUJI` and `DSCF0001.JPG`, 0 for one without digits.
    pub fn number(&self) -> PictureNumber {
        let digits = |text: &str, at: core::ops::Range<usize>| text.get(at).and_then(|digits| digits.parse().ok()).unwrap_or(0);
        PictureNumber { folder: digits(self.folder, 0..3), file: digits(self.name, 4..8) }
    }

    /// The picture's other file.
    pub fn partner(&self) -> Partner {
        let mut bytes = [0; 12];
        let length = self.name.len().min(bytes.len());
        bytes[..length].copy_from_slice(&self.name.as_bytes()[..length]);
        let extension = if self.name.ends_with("JPG") { b"RAF" } else { b"JPG" };
        bytes[length - 3..length].copy_from_slice(extension);
        Partner { bytes, length }
    }
}

/// The folder's name in `A:\DCIM\100_FUJI` or `A:\DCIM\100_FUJI\`, `None` for any other path.
pub fn folder_below_dcim(path: &OpenPath) -> Option<&str> {
    if !below_dcim(path.first_chunk()?) {
        return None;
    }
    let name = core::str::from_utf8(path[8..].split(|byte| *byte == 0).next()?).ok()?;
    let name = name.strip_suffix('\\').unwrap_or(name);
    (!name.is_empty() && !name.contains('\\')).then_some(name)
}

pub struct Partner {
    bytes: [u8; 12],
    length: usize,
}
impl Partner {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureNumber {
    pub folder: u32,
    pub file: u32,
}

/// Why a picture was lost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Loss {
    CardFull = 1,
    CardLocked = 2,
    CardRemoved = 3,
    WriteFailed = 4,
    CardNeedsCheck = 5,
    Other = 6,
}

impl Loss {
    /// `None` for a result after which the caller takes another name or folder.
    pub fn of(raw: u32) -> Option<Self> {
        const NO_CARD: u32 = Raw::NoCard as u32;
        const READ_FAILED: u32 = Raw::ReadFailed as u32;
        const WRITE_FAILED: u32 = Raw::WriteFailed as u32;
        const NOT_WRITTEN: u32 = Raw::CachesNotWritten as u32;
        const PROTECTED: u32 = Raw::WriteProtected as u32;
        const TAKEN: u32 = Raw::NameTaken as u32;
        const FULL: u32 = Raw::CardFull as u32;
        const CHECK: u32 = Raw::CardNeedsCheck as u32;
        const UNUSABLE: u32 = Raw::FolderUnusable as u32;
        Some(match raw {
            TAKEN | UNUSABLE => return None,
            FULL => Self::CardFull,
            PROTECTED => Self::CardLocked,
            NO_CARD => Self::CardRemoved,
            READ_FAILED | WRITE_FAILED | NOT_WRITTEN => Self::WriteFailed,
            CHECK => Self::CardNeedsCheck,
            _ => Self::Other,
        })
    }
}

/// A raw result of stock's filesystem. 40 to 42 are not stock's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Raw {
    Done = 0,
    NoCard = 1,
    TooManyOpen = 3,
    Unformatted = 4,
    NoFolder = 8,
    NotOpen = 13,
    ReadFailed = 15,
    WriteFailed = 16,
    WriteProtected = 18,
    BadArgument = 19,
    NameTaken = 21,
    BadSeek = 31,
    CardFull = 32,
    NothingToWrite = 35,
    CachesNotWritten = 38,
    CardNeedsCheck = 40,
    /// Another folder can take the picture.
    FolderUnusable = 41,
    /// A picture is being written.
    PictureOpen = 42,
}
