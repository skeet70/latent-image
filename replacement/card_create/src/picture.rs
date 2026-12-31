//! Which files the owned writer takes, and its errors in stock's numbers.

use crate::below_dcim;
use crate::filesystem_mount::MountError;
use crate::filesystem_writer::SaveError;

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
        (depth == 2 && (name.ends_with(".JPG") || name.ends_with(".RAF"))).then_some(Self { folder_path, folder, name })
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

pub struct Partner {
    bytes: [u8; 12],
    length: usize,
}
impl Partner {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).unwrap_or("")
    }
}

/// A raw result of stock's filesystem. 40 and 41 are not stock's.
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
}

impl From<SaveError> for Raw {
    fn from(error: SaveError) -> Self {
        match error {
            SaveError::Stopped | SaveError::NeedsCheck => Self::CardNeedsCheck,
            SaveError::Busy => Self::TooManyOpen,
            SaveError::NotOpen => Self::NotOpen,
            SaveError::NameTaken => Self::NameTaken,
            SaveError::NoFolder => Self::NoFolder,
            SaveError::FolderFull => Self::FolderUnusable,
            SaveError::Unsupported => Self::BadArgument,
            SaveError::Full | SaveError::Fragmented => Self::CardFull,
            SaveError::CardChanged => Self::NoCard,
            SaveError::Read => Self::ReadFailed,
            SaveError::Write => Self::WriteFailed,
        }
    }
}
impl From<MountError> for Raw {
    fn from(error: MountError) -> Self {
        match error {
            MountError::Io(_) => Self::ReadFailed,
            MountError::Unformatted => Self::Unformatted,
            MountError::Unsupported => Self::BadArgument,
            MountError::Inconsistent | MountError::Changed => Self::CardNeedsCheck,
        }
    }
}

/// The answer to the question before a shot. A folder that needs a check does not keep the picture from another folder.
pub fn answer(checked: Result<(), SaveError>) -> Raw {
    match checked {
        Ok(()) | Err(SaveError::NoFolder) => Raw::Done,
        Err(SaveError::NeedsCheck) => Raw::FolderUnusable,
        Err(error) => error.into(),
    }
}
