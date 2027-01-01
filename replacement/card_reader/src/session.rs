//! One open file of the reader on Task 28.

use crate::camera::{StockVolume, Volume};
use crate::filesystem_card::{CardSectors, CardTransfer, Page};
use crate::filesystem_catalog::{Catalog, CatalogError, Drive, Entry, MediaPath};
use crate::filesystem_file_cpu::{FileCancellation, FileReader};
use crate::filesystem_format::{FormatControl, FormatError, Sector, SectorCount};
use crate::filesystem_mount::{mount, MountError};
use core::ptr::read_volatile;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Refusal {
    /// Stock holds a file open for writing, and with it folder and table pages the card does not have yet.
    WriterOpen = 1,
    Unreadable = 2,
    Unsupported = 3,
    Missing = 4,
    NotOpen = 5,
}

impl From<MountError> for Refusal {
    fn from(error: MountError) -> Self {
        match error {
            MountError::Io(FormatError::Device(_)) => Self::Unreadable,
            _ => Self::Unsupported,
        }
    }
}
impl From<CatalogError> for Refusal {
    fn from(error: CatalogError) -> Self {
        match error {
            CatalogError::NotFound => Self::Missing,
            CatalogError::Io(FormatError::Device(_)) => Self::Unreadable,
            _ => Self::Unsupported,
        }
    }
}

/// A card that lies in a volume, `start` sectors behind its first.
#[derive(Clone, Copy)]
pub struct Place {
    pub volume: Volume,
    pub start: u32,
    pub capacity: SectorCount,
}
impl CardTransfer for Place {
    fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let sector = first.0.checked_add(self.start).ok_or(FormatError::InvalidGeometry)?;
        StockVolume(self.volume).transfer(Sector(sector), output)
    }
}
impl Place {
    /// The whole card, with the capacity in stock's volume record.
    pub fn whole(volume: Volume) -> Self {
        // SAFETY: stock's volume records exist from its start-up on.
        let capacity = unsafe { read_volatile((read_volatile(VOLUMES as *const u32) + volume.0 * VOLUME_BYTES + 4) as *const u32) };
        Self { volume, start: 0, capacity: SectorCount(capacity) }
    }
}

/// Holds the address of stock's volume records.
const VOLUMES: u32 = 0x8f_c87c;
const VOLUME_BYTES: u32 = 0xa4;
/// Holds the address of stock's open files.
const FILES: u32 = 0x8f_c880;
const FILE_COUNT: u32 = 0x94_4468;
const FILE_BYTES: u32 = 0xe00;
const FILE_MODE: u32 = 0x84;
const FREE: u32 = u32::MAX;

pub(crate) fn writer_open() -> bool {
    // SAFETY: as for the volume records. Only Task 28 changes them.
    unsafe {
        let files = read_volatile(FILES as *const u32);
        (0..read_volatile(FILE_COUNT as *const u32)).map(|index| files + index * FILE_BYTES)
            .any(|file| read_volatile(file as *const u32) != FREE && read_volatile((file + FILE_MODE) as *const u8) != b'r')
    }
}

/// Task 28's stack cannot hold it.
pub struct Session {
    page: Page,
    path: MediaPath,
    entry: Entry,
    reader: FileReader,
    place: Option<Place>,
}

impl Session {
    pub const fn new() -> Self {
        Self { page: Page::new(), path: MediaPath::root(Drive::A), entry: Entry::EMPTY, reader: FileReader::new(), place: None }
    }

    /// Returns the file's size.
    pub fn open(&mut self, place: Place, path: &str) -> Result<u32, Refusal> {
        self.place = None;
        if writer_open() {
            return Err(Refusal::WriterOpen);
        }
        self.path.set(path)?;
        let mut io = CardSectors::new(place, place.capacity, &mut self.page);
        let layout = mount(&mut io, place.capacity, &FormatControl::new())?.layout;
        Catalog::new(&mut io, &layout, self.path.drive())?.resolve_into(&self.path, &mut self.entry)?;
        self.reader.open(&layout, &self.entry).map_err(|_| Refusal::Unsupported)?;
        self.place = Some(place);
        Ok(self.entry.size.0 as u32)
    }

    /// Reads on from the last read. Fewer bytes than `output` holds are the file's last.
    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, Refusal> {
        let place = self.place.ok_or(Refusal::NotOpen)?;
        if writer_open() {
            return Err(Refusal::WriterOpen);
        }
        let mut io = CardSectors::new(place, place.capacity, &mut self.page);
        self.reader.read(&mut io, output, &FileCancellation::new()).map_err(|_| Refusal::Unreadable)
    }
}
