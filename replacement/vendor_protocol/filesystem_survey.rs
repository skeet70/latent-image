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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Highest {
    pub folder: FolderNumber,
    /// Another folder has the same number.
    pub doubled: bool,
    pub file: Option<FileNumber>,
    /// Files with a number.
    pub files: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Survey {
    /// Among the folders this camera names.
    pub own: Option<Highest>,
    /// Among all folders. Stock numbers on from this one.
    pub any: Option<Highest>,
    /// A long name carries a higher folder or file number than every name stock reads.
    pub long_name_higher: bool,
}

/// Too large for Task 28's stack.
pub struct Workspace {
    entry: Entry,
    own: Entry,
    any: Entry,
    path: MediaPath,
}
impl Workspace {
    pub const fn new() -> Self {
        Self { entry: Entry::EMPTY, own: Entry::EMPTY, any: Entry::EMPTY, path: MediaPath::root(Drive::A) }
    }
}

fn raise(highest: &mut Option<Highest>, number: FolderNumber, entry: &Entry, folder: &mut Entry) {
    match highest {
        Some(highest) if highest.folder == number => highest.doubled = true,
        Some(highest) if highest.folder > number => {}
        _ => {
            *highest = Some(Highest { folder: number, doubled: false, file: None, files: 0 });
            *folder = *entry;
        }
    }
}

/// A card without a `DCIM` folder is `NotFound`.
pub fn survey<I: SectorIo>(io: &mut I, layout: Layout, workspace: &mut Workspace) -> Result<Survey, CatalogError> {
    let Workspace { entry, own: own_folder, any: any_folder, path } = workspace;
    path.set("A:/DCIM")?;
    let mut catalog = Catalog::new(io, &layout, path.drive())?;
    let mut survey = Survey { own: None, any: None, long_name_higher: false };
    let mut long_folder = None;
    catalog.each(Folder::Path(path), entry, |entry, short| {
        if !entry.attributes.directory() {
            return;
        }
        let long = entry.name.padded().as_ref().and_then(folder_number);
        long_folder = long_folder.max(long.map(|(number, _)| number));
        let Some((number, is_own)) = short.as_ref().map_or(long, folder_number) else { return };
        raise(&mut survey.any, number, entry, any_folder);
        if is_own {
            raise(&mut survey.own, number, entry, own_folder);
        }
    })?;
    survey.long_name_higher = long_folder > survey.any.map(|any| any.folder);
    let same = own_folder.location == any_folder.location;
    for (highest, folder) in [(&mut survey.any, &*any_folder), (&mut survey.own, &*own_folder)] {
        let Some(highest) = highest else { continue };
        let mut long_file = None;
        catalog.each(Folder::Entry(folder), entry, |entry, short| {
            if entry.attributes.directory() {
                return;
            }
            let long = entry.name.padded().as_ref().and_then(file_number);
            long_file = long_file.max(long);
            let read = short.as_ref().map_or(long, file_number);
            highest.file = highest.file.max(read);
            highest.files += u32::from(read.is_some());
        })?;
        survey.long_name_higher |= long_file > highest.file;
        if same {
            break;
        }
    }
    if same {
        survey.own = survey.own.and(survey.any);
    }
    Ok(survey)
}

#[cfg(test)]
#[path = "filesystem_survey_tests.rs"]
mod tests;
