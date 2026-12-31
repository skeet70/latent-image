//! A folder of this computer in place of the camera's card.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use xm1_usb::copy::{Buffer, CardError, FileHandle, Message};
use xm1_usb::list::Entry;
use xm1_usb::ptp::Taken;

const WRITTEN: Taken = Taken { year: 2026, month: 10, day: 9, hour: 11, minute: 1, second: 47 };

pub enum Order {
    Find(Option<[u8; 8]>),
    FindNext,
    Open([u8; 8], [u8; 12]),
    Position(u32),
    Read(u32, Buffer),
    Close,
}

struct Open {
    file: fs::File,
    /// Reads up to here succeed.
    good: u64,
    position: u64,
}

/// `path` holds folders as they lie in `DCIM`.
pub struct Folder {
    path: PathBuf,
    found: Vec<Entry>,
    open: Option<Open>,
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

impl Folder {
    pub fn new(path: &Path) -> Self {
        Self { path: path.to_owned(), found: Vec::new(), open: None }
    }

    pub fn carry_out(&mut self, order: Order, buffers: &[Mutex<Vec<u8>>; 2]) -> Message<'static> {
        match order {
            Order::Find(folder) => {
                self.found = self.entries(folder);
                Message::Found(Ok(self.found.pop()))
            }
            Order::FindNext => Message::Found(Ok(self.found.pop())),
            Order::Open(folder, name) => Message::Opened(self.open(&folder, &name).map(|()| FileHandle(1)).map_err(|_| CardError)),
            Order::Position(offset) => {
                self.open.as_mut().unwrap().position = offset.into();
                Message::Positioned(Ok(()))
            }
            Order::Read(bytes, to) => Message::Read(self.open.as_mut().unwrap().read(&mut buffers[to as usize].lock().unwrap()[..bytes as usize])),
            Order::Close => {
                self.open = None;
                Message::Closed
            }
        }
    }

    /// The first one last.
    fn entries(&self, folder: Option<[u8; 8]>) -> Vec<Entry> {
        let path = folder.map_or_else(|| self.path.clone(), |folder| self.path.join(text(&folder)));
        let mut entries: Vec<Entry> = fs::read_dir(path)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let about = entry.metadata().unwrap();
                let mut name = [0; 12];
                let own = entry.file_name();
                name[..own.len()].copy_from_slice(own.as_encoded_bytes());
                Entry { name, folder: about.is_dir(), bytes: about.len() as u32, written: WRITTEN }
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.name));
        entries
    }

    fn open(&mut self, folder: &[u8; 8], name: &[u8; 12]) -> std::io::Result<()> {
        let file = fs::File::open(self.path.join(text(folder)).join(text(name)))?;
        let bytes = file.metadata()?.len();
        let good = if name.starts_with(b"FAIL") { bytes / 2 } else { bytes };
        self.open = Some(Open { file, good, position: 0 });
        Ok(())
    }
}

impl Open {
    fn read(&mut self, to: &mut [u8]) -> Result<(), CardError> {
        let end = self.position + to.len() as u64;
        if end > self.good {
            return Err(CardError);
        }
        self.file.seek(SeekFrom::Start(self.position)).and_then(|_| self.file.read_exact(to)).map_err(|_| CardError)?;
        self.position = end;
        Ok(())
    }
}
