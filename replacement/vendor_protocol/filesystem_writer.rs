//! Writes one picture to a FAT card. Its name goes on the card last: data, then the chain from its end to its start in both
//! tables, then the finished folder entry. Until then every cluster it took is free on the card.

use crate::filesystem_catalog::{cluster_sector, Catalog, CatalogError, Drive, EntryLocation, EntryName, FatTimestamp, FileSize, MediaPath};
use crate::filesystem_file_cpu::FileError;
use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, Sector};
use crate::filesystem_sector::{Holds, SectorIo, WriteFault};
use crate::filesystem_tables::{edit_tables, FreeClusters, TableEdit, TableError, TablePages};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveError {
    /// A sector of this card reads neither as before nor as written. Nothing is written until the next start.
    Stopped,
    Busy,
    NotOpen,
    NameTaken,
    NoFolder,
    /// Not a plain 8.3 name in capitals, or a card that is not FAT.
    Unsupported,
    Full,
    /// The free space lies in more than [`MAX_RUNS`] pieces.
    Fragmented,
    /// The two table copies differ where the save needs them, or the folder is damaged.
    NeedsCheck,
    Read,
    Write,
}

/// Set once a write leaves a sector in an unknown state, and cleared by the next start alone.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CardStop(bool);
impl CardStop {
    pub const fn new() -> Self { Self(false) }
    pub fn stopped(self) -> bool { self.0 }
    pub fn set(&mut self) { self.0 = true; }
    fn fault(&mut self, holds: Holds) -> SaveError {
        self.0 |= holds == Holds::Neither;
        SaveError::Write
    }
    fn table(&mut self, error: TableError) -> SaveError {
        match error {
            TableError::CopiesDiffer | TableError::InvalidCluster => SaveError::NeedsCheck,
            TableError::Read(_) => SaveError::Read,
            TableError::Write { holds, .. } => self.fault(holds),
        }
    }
    fn catalog(&mut self, error: CatalogError) -> SaveError {
        match error {
            CatalogError::Write(WriteFault { holds, .. }) => self.fault(holds),
            CatalogError::File(FileError::Table(error)) => self.table(error),
            CatalogError::File(FileError::NoSpace) | CatalogError::DirectoryFull => SaveError::Full,
            CatalogError::File(FileError::Write) => SaveError::Write,
            CatalogError::Io(FormatError::Device(_)) => SaveError::Read,
            CatalogError::AlreadyExists => SaveError::NameTaken,
            CatalogError::NotFound => SaveError::NoFolder,
            CatalogError::InvalidName | CatalogError::InvalidPath | CatalogError::InvalidLayout | CatalogError::WrongDrive => SaveError::Unsupported,
            _ => SaveError::NeedsCheck,
        }
    }
}

#[derive(Clone, Copy)]
struct Run { first: Cluster, count: u32 }

/// Pieces of free space one picture can use.
pub const MAX_RUNS: usize = 512;
/// Entries of one table sector on FAT32.
const BATCH: usize = 128;
/// Bounds one transfer.
const MAX_SECTORS: usize = 128;
const SECTOR: usize = 512;

struct Open {
    layout: Layout,
    name: [u8; 11],
    place: EntryLocation,
    free: FreeClusters,
    runs: usize,
    size: u64,
}

/// Too large for a task's stack.
pub struct PictureWriter {
    open: Option<Open>,
    folder: MediaPath,
    pages: TablePages,
    runs: [Run; MAX_RUNS],
    /// The picture's last `size % SECTOR` bytes.
    tail: [u8; SECTOR],
    batch: [TableEdit; BATCH],
}
impl Default for PictureWriter { fn default() -> Self { Self::new() } }

impl PictureWriter {
    pub const fn new() -> Self {
        Self {
            open: None, folder: MediaPath::root(Drive::A), pages: TablePages::new(), runs: [Run { first: Cluster(0), count: 0 }; MAX_RUNS],
            tail: [0; SECTOR], batch: [TableEdit { cluster: Cluster(0), value: 0 }; BATCH],
        }
    }

    pub fn is_open(&self) -> bool { self.open.is_some() }

    /// `partner` may exist: the file of the same picture that was saved before. The folder has to exist.
    pub fn open(&mut self, io: &mut impl SectorIo, stop: &mut CardStop, layout: Layout, folder: &str, name: &str, partner: Option<&str>) -> Result<(), SaveError> {
        if stop.stopped() { return Err(SaveError::Stopped); }
        if self.open.is_some() { return Err(SaveError::Busy); }
        if layout.kind == FatKind::ExFat || usize::from(layout.sector_bytes) != SECTOR { return Err(SaveError::Unsupported); }
        self.folder.set(folder).map_err(|error| stop.catalog(error))?;
        let long = EntryName::parse(name).map_err(|error| stop.catalog(error))?;
        let short = long.plain_short().ok_or(SaveError::Unsupported)?;
        let mut catalog = Catalog::new(io, layout, self.folder.drive()).map_err(|error| stop.catalog(error))?;
        if catalog.name_taken(&self.folder, &long).map_err(|error| stop.catalog(error))? { return Err(SaveError::NameTaken); }
        if let Some(other) = other_file(&short).filter(|other| partner != Some(other.as_str())) {
            let other = EntryName::parse(other.as_str()).map_err(|error| stop.catalog(error))?;
            if catalog.name_taken(&self.folder, &other).map_err(|error| stop.catalog(error))? { return Err(SaveError::NameTaken); }
        }
        let place = catalog.free_entry(&self.folder).map_err(|error| stop.catalog(error))?;
        self.open = Some(Open { layout, name: short, place, free: FreeClusters::new(), runs: 0, size: 0 });
        Ok(())
    }

    /// Appends. After an error only [`Self::release`] is left.
    pub fn write(&mut self, io: &mut impl SectorIo, stop: &mut CardStop, mut input: &[u8]) -> Result<(), SaveError> {
        if stop.stopped() { return Err(SaveError::Stopped); }
        let file = self.open.as_mut().ok_or(SaveError::NotOpen)?;
        if file.size + input.len() as u64 > u64::from(u32::MAX) { return Err(SaveError::Full); }
        let cluster_bytes = u64::from(file.layout.cluster_sectors) * SECTOR as u64;
        while !input.is_empty() {
            let held = (file.size % SECTOR as u64) as usize;
            if held != 0 || input.len() < SECTOR {
                let count = input.len().min(SECTOR - held);
                self.tail[held..held + count].copy_from_slice(&input[..count]);
                input = &input[count..];
                if held + count == SECTOR {
                    let at = place(file, &mut self.runs, io, &mut self.pages, stop, file.size - held as u64)?;
                    io.write(at, &self.tail).map_err(|_| SaveError::Write)?;
                }
                file.size += count as u64;
                continue;
            }
            let at = place(file, &mut self.runs, io, &mut self.pages, stop, file.size)?;
            let room = (cluster_bytes - file.size % cluster_bytes) as usize;
            let count = (input.len() / SECTOR * SECTOR).min(room).min(MAX_SECTORS * SECTOR);
            io.write(at, &input[..count]).map_err(|_| SaveError::Write)?;
            input = &input[count..];
            file.size += count as u64;
        }
        Ok(())
    }

    /// Finishes the picture. The writer is free afterwards, whatever the result.
    pub fn close(&mut self, io: &mut impl SectorIo, stop: &mut CardStop, written: FatTimestamp) -> Result<(), SaveError> {
        let mut file = self.open.take().ok_or(SaveError::NotOpen)?;
        if stop.stopped() { return Err(SaveError::Stopped); }
        let held = (file.size % SECTOR as u64) as usize;
        if held != 0 {
            let last = file.size - held as u64;
            let at = place(&mut file, &mut self.runs, io, &mut self.pages, stop, last)?;
            self.tail[held..].fill(0);
            io.write(at, &self.tail).map_err(|_| SaveError::Write)?;
        }
        io.flush().map_err(|_| SaveError::Write)?;
        self.link(io, stop, &file)?;
        let first = if file.runs == 0 { Cluster(0) } else { self.runs[0].first };
        let mut catalog = Catalog::new(io, file.layout, self.folder.drive()).map_err(|error| stop.catalog(error))?;
        catalog.publish(file.place, &file.name, first, FileSize(file.size), written).map_err(|error| stop.catalog(error))
    }

    /// Gives the picture up. Its clusters were never taken in the tables.
    pub fn release(&mut self) { self.open = None; }

    /// Writes the chain from its end, so that every part of it on the card ends properly.
    fn link(&mut self, io: &mut impl SectorIo, stop: &mut CardStop, file: &Open) -> Result<(), SaveError> {
        let mut next = match file.layout.kind { FatKind::Fat12 => 0xfff, FatKind::Fat16 => 0xffff, _ => 0x0fff_ffff };
        let mut held = 0;
        for run in self.runs[..file.runs].iter().rev() {
            for cluster in (run.first.0..run.first.0 + run.count).rev().map(Cluster) {
                let edit = TableEdit { cluster, value: next };
                if held == BATCH || held != 0 && !edit.shares_sector(&self.batch[0], &file.layout) {
                    edit_tables(io, &file.layout, &self.batch[..held], &mut self.pages).map_err(|error| stop.table(error))?;
                    held = 0;
                }
                self.batch[held] = edit;
                held += 1;
                next = cluster.0;
            }
        }
        edit_tables(io, &file.layout, &self.batch[..held], &mut self.pages).map_err(|error| stop.table(error))
    }
}

/// The sector for the picture's byte `at`, in its last cluster or in the next free one.
fn place(file: &mut Open, runs: &mut [Run; MAX_RUNS], io: &mut impl SectorIo, pages: &mut TablePages, stop: &mut CardStop, at: u64) -> Result<Sector, SaveError> {
    let cluster_bytes = u64::from(file.layout.cluster_sectors) * SECTOR as u64;
    if at % cluster_bytes == 0 {
        let cluster = file.free.next(io, &file.layout, pages).map_err(|error| stop.table(error))?;
        let cluster = cluster.ok_or_else(|| file.free.closed().map_or(SaveError::Full, |error| stop.table(error)))?;
        match file.runs.checked_sub(1).map(|last| &mut runs[last]) {
            Some(run) if run.first.0 + run.count == cluster.0 => run.count += 1,
            _ => {
                *runs.get_mut(file.runs).ok_or(SaveError::Fragmented)? = Run { first: cluster, count: 1 };
                file.runs += 1;
            }
        }
    }
    let run = runs[file.runs - 1];
    let first = cluster_sector(&file.layout, Cluster(run.first.0 + run.count - 1)).map_err(|error| stop.catalog(error))?;
    Ok(Sector(first.0 + (at % cluster_bytes / SECTOR as u64) as u32))
}

/// `DSCF0001.RAF` for `DSCF0001 JPG` and the reverse.
struct Name { bytes: [u8; 12], length: usize }
impl Name {
    fn as_str(&self) -> &str { core::str::from_utf8(&self.bytes[..self.length]).unwrap_or("") }
}
fn other_file(padded: &[u8; 11]) -> Option<Name> {
    let extension: &[u8; 3] = match &padded[8..] { b"JPG" => b"RAF", b"RAF" => b"JPG", _ => return None };
    let stem = padded[..8].iter().position(|byte| *byte == b' ').unwrap_or(8);
    let mut bytes = [0; 12];
    bytes[..stem].copy_from_slice(&padded[..stem]);
    bytes[stem] = b'.';
    bytes[stem + 1..stem + 4].copy_from_slice(extension);
    Some(Name { bytes, length: stem + 4 })
}

#[cfg(test)]
#[path = "filesystem_writer_tests.rs"]
mod tests;
