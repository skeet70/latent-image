//! Which picture is meant, and what the camera allows.

use crate::filesystem_format::Cluster;
use crate::filesystem_permit::Insertions;
use crate::order::{digest, Identity, HEAD_BYTES, NO_BYTES};
use crate::filesystem_survey::{file_number, folder_number};

/// An 8.3 name in capitals, padded with spaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct ShortName(pub [u8; 11]);
impl ShortName {
    fn of(text: &[u8]) -> Option<Self> {
        let mut parts = text.split(|&byte| byte == b'.');
        let (stem, extension) = (parts.next()?, parts.next().unwrap_or_default());
        let mut name = [b' '; 11];
        name.get_mut(..8)?.get_mut(..stem.len())?.copy_from_slice(stem);
        name[8..].get_mut(..extension.len())?.copy_from_slice(extension);
        parts.next().is_none().then_some(Self(name.map(|byte| byte.to_ascii_uppercase())))
    }
}

/// A folder of `DCIM` and a picture in it, by the DCF rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureName {
    folder: ShortName,
    file: ShortName,
}

impl PictureName {
    pub fn new(folder: ShortName, file: ShortName) -> Option<Self> {
        folder_number(&folder.0)?;
        file_number(&file.0)?;
        Some(Self { folder, file })
    }
    /// From `A:\\DCIM\\100_FUJI\\DSCF0001.JPG`.
    pub fn from_path(path: &[u8]) -> Option<Self> {
        let path = path.split(|&byte| byte == 0).next()?.get(1..)?;
        let mut parts = path.split(|&byte| byte == b'\\');
        let named = parts.next()? == b":" && parts.next()?.eq_ignore_ascii_case(b"DCIM");
        let (folder, file) = (ShortName::of(parts.next()?)?, ShortName::of(parts.next()?)?);
        if named && parts.next().is_none() { Self::new(folder, file) } else { None }
    }
    pub fn folder(&self) -> ShortName {
        self.folder
    }
    pub fn file(&self) -> ShortName {
        self.file
    }
    pub fn is_raw(&self) -> bool {
        self.file.0[8..] == *b"RAF"
    }
    /// The picture's name with its other file.
    pub fn with_partner(&self) -> Option<Self> {
        self.partner().map(|file| Self { file, ..*self })
    }
    /// The picture's other file, if it can have one.
    pub fn partner(&self) -> Option<ShortName> {
        let mut name = self.file;
        let other = match &name.0[8..] {
            b"JPG" => b"RAF",
            b"RAF" => b"JPG",
            _ => return None,
        };
        name.0[8..].copy_from_slice(other);
        Some(name)
    }
}

/// CRC-32 of a file's first 4 KiB.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeadDigest(pub u32);
impl HeadDigest {
    pub const BYTES: u32 = HEAD_BYTES;
    pub(crate) const START: Self = Self(NO_BYTES);
    pub(crate) fn add(self, bytes: &[u8]) -> Self {
        Self(digest(self.0, bytes))
    }
}

/// FAT date in the upper half, time in the lower.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Modified(pub u32);

/// The player takes it from the file it opened for the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureIdentity {
    /// It names the card: an identity ends with the camera's memory.
    pub card: Insertions,
    pub name: PictureName,
    pub size: u32,
    pub first: Cluster,
    pub modified: Modified,
    pub head: HeadDigest,
}

impl From<PictureIdentity> for Identity {
    fn from(picture: PictureIdentity) -> Self {
        Self {
            folder: picture.name.folder.0,
            file: picture.name.file.0,
            reserved: [0; 2],
            bytes: picture.size,
            first: picture.first.0,
            modified: picture.modified.0,
            head: picture.head.0,
            insertions: picture.card.0,
        }
    }
}
impl PictureIdentity {
    pub fn from_order(order: &Identity) -> Option<Self> {
        Some(Self {
            card: Insertions(order.insertions),
            name: PictureName::new(ShortName(order.folder), ShortName(order.file))?,
            size: order.bytes,
            first: Cluster(order.first),
            modified: Modified(order.modified),
            head: HeadDigest(order.head),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Supply {
    Sufficient,
    Low,
}
impl Supply {
    /// From stock's word at `0x95039c`. 3 is "empty", and stock acts on it; erasing stops one step earlier.
    pub fn from_level(level: u32) -> Self {
        match level {
            0 | 1 | 4 => Self::Sufficient,
            _ => Self::Low,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Conditions {
    pub supply: Supply,
    pub file_open: bool,
    pub write_protected: bool,
}
