//! The highest folder and file number on the card, by the rules stock numbers new pictures with.

use crate::filesystem_catalog::{Catalog, CatalogError, Drive, Entry, Folder, MediaPath};
use crate::filesystem_format::Layout;
use crate::filesystem_sector::SectorIo;

/// 100 to 999.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct FolderNumber(pub u16);
/// 1 to 9999.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct FileNumber(pub u16);

/// An 8.3 name in capitals, padded with spaces.
pub(crate) type Padded = [u8; 11];

const OWN_SUFFIX: &[u8] = b"_FUJI";
/// `0x713264` takes them from a table in RAM. Read here from the camera's own files.
const EXTENSIONS: [&[u8]; 3] = [b"JPG", b"RAF", b"MOV"];

fn free_character(byte: &u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_'
}

fn number(digits: &[u8]) -> Option<u16> {
    digits.iter().try_fold(0, |number, digit| digit.is_ascii_digit().then(|| number * 10 + u16::from(digit - b'0')))
}

pub(crate) fn folder_number(name: &Padded) -> Option<(FolderNumber, bool)> {
    let number = number(&name[..3]).filter(|&number| number >= 100)?;
    (name[3..8].iter().all(free_character) && name[8..] == *b"   ").then_some((FolderNumber(number), name[3..8] == *OWN_SUFFIX))
}

pub(crate) fn file_number(name: &Padded) -> Option<FileNumber> {
    let number = number(&name[4..8]).filter(|&number| number > 0)?;
    (name[..4].iter().all(free_character) && EXTENSIONS.contains(&&name[8..])).then_some(FileNumber(number))
}

/// The highest number by the names stock reads, and by the long names.
struct Highest<N> {
    read: Option<N>,
    long: Option<N>,
}
impl<N: Copy + Ord> Highest<N> {
    const NONE: Self = Self { read: None, long: None };
    fn long_is_higher(&self) -> bool {
        self.long > self.read
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Survey {
    pub own_folder: Option<FolderNumber>,
    /// Two folders have the number `own_folder` or `highest_folder`.
    pub doubled: bool,
    pub highest_folder: Option<FolderNumber>,
    /// In `own_folder`.
    pub highest_file: Option<FileNumber>,
    /// In `own_folder`: files with a number.
    pub files: u32,
    /// A long name carries a higher folder or file number than every name stock reads.
    pub long_name_higher: bool,
}
impl Survey {
    const EMPTY: Self = Self { own_folder: None, doubled: false, highest_folder: None, highest_file: None, files: 0, long_name_higher: false };
}

/// Too large for Task 28's stack.
pub struct Workspace {
    entry: Entry,
    own: Entry,
    path: MediaPath,
}
impl Workspace {
    pub const fn new() -> Self {
        Self { entry: Entry::EMPTY, own: Entry::EMPTY, path: MediaPath::root(Drive::A) }
    }
}

/// A card without a `DCIM` folder is `NotFound`.
pub fn survey<I: SectorIo>(io: &mut I, layout: Layout, workspace: &mut Workspace) -> Result<Survey, CatalogError> {
    let Workspace { entry, own, path } = workspace;
    path.set("A:/DCIM")?;
    let mut catalog = Catalog::new(io, layout, path.drive())?;
    let mut survey = Survey::EMPTY;
    let mut folders = Highest::NONE;
    let mut twice = [None; 2];
    catalog.each(Folder::Path(path), entry, |entry, short| {
        if !entry.attributes.directory() {
            return;
        }
        let long = entry.name.padded().as_ref().and_then(folder_number);
        folders.long = folders.long.max(long.map(|(number, _)| number));
        let Some((number, is_own)) = short.as_ref().map_or(long, folder_number) else { return };
        if folders.read == Some(number) {
            twice[0] = Some(number);
        }
        folders.read = folders.read.max(Some(number));
        if is_own {
            if survey.own_folder == Some(number) {
                twice[1] = Some(number);
            }
            if survey.own_folder < Some(number) {
                survey.own_folder = Some(number);
                *own = *entry;
            }
        }
    })?;
    survey.highest_folder = folders.read;
    survey.doubled = twice.iter().any(|number| number.is_some() && (*number == folders.read || *number == survey.own_folder));
    let mut files = Highest::NONE;
    if survey.own_folder.is_some() {
        catalog.each(Folder::Entry(own), entry, |entry, short| {
            if entry.attributes.directory() {
                return;
            }
            let long = entry.name.padded().as_ref().and_then(file_number);
            files.long = files.long.max(long);
            let read = short.as_ref().map_or(long, file_number);
            files.read = files.read.max(read);
            survey.files += u32::from(read.is_some());
        })?;
    }
    survey.highest_file = files.read;
    survey.long_name_higher = folders.long_is_higher() || files.long_is_higher();
    Ok(survey)
}

#[cfg(test)]
#[path = "filesystem_survey_tests.rs"]
mod tests;
