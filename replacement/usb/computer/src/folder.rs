//! A folder of this computer in place of the camera's list of files.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use xm1_usb::ptp::{Card, File, FileIndex, FolderIndex, Kind, Space, Taken};

const TAKEN: Taken = Taken { year: 2026, month: 10, day: 9, hour: 11, minute: 1, second: 47 };

pub struct Folder {
    folders: Vec<[u8; 8]>,
    files: Vec<(PathBuf, File)>,
}

impl Folder {
    /// `path` holds folders as they lie in `DCIM`.
    pub fn read(path: &Path) -> Self {
        let sorted = |path: &Path| {
            let mut entries: Vec<PathBuf> = fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()).collect();
            entries.sort();
            entries
        };
        let name = |path: &Path| path.file_name().unwrap().as_encoded_bytes().to_vec();
        let mut card = Self { folders: Vec::new(), files: Vec::new() };
        for folder in sorted(path) {
            let index = FolderIndex(card.folders.len() as u16);
            card.folders.push(name(&folder).try_into().expect("a folder's name has 8 letters"));
            for path in sorted(&folder) {
                let kind = match path.extension().and_then(|extension| extension.to_str()) {
                    Some("JPG") => Kind::Photo,
                    Some("RAF") => Kind::Raw,
                    _ => Kind::Clip,
                };
                let file = File {
                    folder: index,
                    kind,
                    name: name(&path).try_into().expect("a file's name has 12 letters"),
                    bytes: fs::metadata(&path).unwrap().len(),
                    taken: TAKEN,
                    thumbnail: small(&path).map(|bytes| bytes.len() as u32),
                };
                card.files.push((path, file));
            }
        }
        card
    }

    pub fn part(&self, index: FileIndex, from: u32, bytes: u32) -> Option<Vec<u8>> {
        let (path, file) = &self.files[index.0 as usize];
        if file.name.starts_with(b"FAIL") && u64::from(from) + u64::from(bytes) > file.bytes / 2 {
            return None;
        }
        let mut data = vec![0; bytes as usize];
        let mut source = fs::File::open(path).ok()?;
        source.seek(SeekFrom::Start(from.into())).ok()?;
        source.read_exact(&mut data).ok()?;
        Some(data)
    }

    pub fn thumbnail(&self, index: FileIndex) -> Option<Vec<u8>> {
        small(&self.files[index.0 as usize].0)
    }
}

/// The second picture in a JPEG's first segment.
fn small(path: &Path) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    fs::File::open(path).ok()?.take(0x1_0000).read_to_end(&mut head).ok()?;
    let rest = head.strip_prefix(&[0xff, 0xd8, 0xff, 0xe1])?;
    let segment = &rest[..usize::from(u16::from_be_bytes([rest[0], rest[1]])).min(rest.len())];
    let start = segment.windows(3).position(|bytes| bytes == [0xff, 0xd8, 0xff])?;
    let end = segment[start..].windows(2).position(|bytes| bytes == [0xff, 0xd9])? + 2;
    Some(segment[start..start + end].to_vec())
}

impl Card for Folder {
    fn space(&self) -> Option<Space> {
        Some(Space { capacity: 32 << 30, free: 16 << 30 })
    }
    fn folders(&self) -> u16 {
        self.folders.len() as u16
    }
    fn folder(&self, index: FolderIndex) -> Option<[u8; 8]> {
        self.folders.get(usize::from(index.0)).copied()
    }
    fn files(&self) -> u32 {
        self.files.len() as u32
    }
    fn file(&self, index: FileIndex) -> Option<File> {
        self.files.get(index.0 as usize).map(|(_, file)| *file)
    }
}
