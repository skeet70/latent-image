//! The card's photos and clips, as the computer sees them during a session.

use crate::ptp::{Card, File, FileIndex, FolderIndex, Kind, Space, Taken};

/// An entry of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `DSCF0001.JPG`, zeros behind the end.
    pub name: [u8; 12],
    pub folder: bool,
    pub bytes: u32,
    pub written: Taken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

pub struct List<'a> {
    space: Option<Space>,
    folders: &'a mut [[u8; 8]],
    folder_count: usize,
    files: &'a mut [File],
    file_count: usize,
}

const fn letter(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'A'..=b'Z' | b'_')
}

/// Three digits from 100 on and five letters.
fn folder_name(name: &[u8; 12]) -> Option<[u8; 8]> {
    let (name, rest) = name.split_first_chunk::<8>()?;
    let good = name[0] != b'0' && name[..3].iter().all(u8::is_ascii_digit) && name[3..].iter().copied().all(letter) && rest == [0; 4];
    good.then_some(*name)
}

/// Four letters, four digits and the ending of a photo or a clip.
fn file_kind(name: &[u8; 12]) -> Option<Kind> {
    let good = name[..4].iter().copied().all(letter) && name[4..8].iter().all(u8::is_ascii_digit);
    match &name[8..] {
        b".JPG" if good => Some(Kind::Photo),
        b".RAF" if good => Some(Kind::Raw),
        b".MOV" if good => Some(Kind::Clip),
        _ => None,
    }
}

impl<'a> List<'a> {
    pub fn new(folders: &'a mut [[u8; 8]], files: &'a mut [File]) -> Self {
        Self { space: None, folders, folder_count: 0, files, file_count: 0 }
    }

    pub fn clear(&mut self, space: Option<Space>) {
        *self = Self { space, folder_count: 0, file_count: 0, folders: core::mem::take(&mut self.folders), files: core::mem::take(&mut self.files) };
    }

    /// `within`: the folder of the entry, `None` for an entry of `DCIM`. What DCF does not know is left out.
    pub fn add(&mut self, within: Option<FolderIndex>, entry: &Entry) -> Result<(), Full> {
        match (within, entry.folder) {
            (None, true) => {
                let Some(name) = folder_name(&entry.name) else { return Ok(()) };
                *self.folders.get_mut(self.folder_count).ok_or(Full)? = name;
                self.folder_count += 1;
            }
            (Some(folder), false) => {
                let Some(kind) = file_kind(&entry.name) else { return Ok(()) };
                let file = File { folder, kind, name: entry.name, bytes: entry.bytes.into(), taken: entry.written, thumbnail: kind != Kind::Clip };
                *self.files.get_mut(self.file_count).ok_or(Full)? = file;
                self.file_count += 1;
            }
            _ => {}
        }
        Ok(())
    }
}

impl Card for List<'_> {
    fn space(&self) -> Option<Space> {
        self.space
    }

    fn folders(&self) -> u16 {
        self.folder_count as u16
    }

    fn folder(&self, index: FolderIndex) -> Option<[u8; 8]> {
        self.folders[..self.folder_count].get(usize::from(index.0)).copied()
    }

    fn files(&self) -> u32 {
        self.file_count as u32
    }

    fn file(&self, index: FileIndex) -> Option<File> {
        self.files[..self.file_count].get(index.0 as usize).copied()
    }
}
