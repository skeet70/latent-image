//! Writes one picture to a FAT card. Its name goes on the card last: data, then the chain from its end to its start in both
//! tables, then the finished folder entry. Until then every cluster it took is free on the card.

use crate::filesystem_catalog::{cluster_sector, Catalog, CatalogError, Drive, Entry, EntryLocation, EntryName, FatTimestamp, MediaPath};
use crate::filesystem_file_cpu::FileError;
use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, Sector};
use crate::filesystem_permit::{forget_free_count, Card, Cause, Holds, Insertions, Page, Permit, Permitted, ENTRY, SECTOR};
use crate::filesystem_sector::{Holds as Reads, SectorIo, WriteFault};
use crate::filesystem_tables::{agreed_chain, edit_tables, end_of_chain, entry_in_both, FreeClusters, TableEdit, TableError, TablePages};
#[cfg(test)]
use crate::filesystem_tables::tests::{control, Control};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveError {
    /// A sector of this card reads neither as before nor as written. Nothing is written until the next start.
    Stopped,
    Busy,
    NotOpen,
    NameTaken,
    NoFolder,
    /// The folder has no free place and cannot grow. Another folder can take the picture.
    FolderFull,
    /// Not a plain 8.3 name in capitals in a folder of `DCIM`, or a card that is not FAT.
    Unsupported,
    Full,
    /// The free space lies in more than [`MAX_RUNS`] pieces.
    Fragmented,
    /// The two table copies differ where the save needs them, or the folder is damaged.
    NeedsCheck,
    CardChanged,
    Read,
    Write,
}

fn write_error(card: &impl Card, insertions: Insertions) -> SaveError {
    if card.insertions() == insertions { SaveError::Write } else { SaveError::CardChanged }
}
fn stopped_by(card: &mut impl Card, insertions: Insertions, cause: Cause, holds: Reads) -> SaveError {
    let error = write_error(card, insertions);
    if error == SaveError::Write && holds == Reads::Neither { card.stop().set(cause); }
    error
}
fn table_error(card: &mut impl Card, insertions: Insertions, error: TableError) -> SaveError {
    match error {
        TableError::Write { holds, .. } => stopped_by(card, insertions, Cause::Table, holds),
        _ if card.insertions() != insertions => SaveError::CardChanged,
        TableError::CopiesDiffer | TableError::InvalidCluster => SaveError::NeedsCheck,
        TableError::Read(_) => SaveError::Read,
        TableError::Changed => SaveError::Write,
    }
}
fn catalog_error(card: &mut impl Card, insertions: Insertions, error: CatalogError) -> SaveError {
    match error {
        CatalogError::Write(WriteFault { holds, .. }) => stopped_by(card, insertions, Cause::Folder, holds),
        CatalogError::File(FileError::Table(error)) => table_error(card, insertions, error),
        _ if card.insertions() != insertions => SaveError::CardChanged,
        CatalogError::Io(FormatError::Device(_)) => SaveError::Read,
        CatalogError::NotFound => SaveError::NoFolder,
        CatalogError::InvalidName | CatalogError::InvalidPath | CatalogError::InvalidLayout | CatalogError::WrongDrive => SaveError::Unsupported,
        _ => SaveError::NeedsCheck,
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
/// FAT's limit for a folder.
const MAX_FOLDER_BYTES: u64 = 65536 * ENTRY as u64;

struct Open {
    layout: Layout,
    insertions: Insertions,
    name: [u8; 11],
    place: EntryLocation,
    free: FreeClusters,
    runs: usize,
    size: u64,
    /// The first error. The picture then gets no name.
    failed: Option<SaveError>,
}

/// Too large for a task's stack.
pub struct PictureWriter {
    open: Option<Open>,
    folder: MediaPath,
    pages: TablePages,
    runs: [Run; MAX_RUNS],
    /// The picture's last `size % SECTOR` bytes.
    tail: Page,
    old: Page,
    batch: [TableEdit; BATCH],
}
impl Default for PictureWriter { fn default() -> Self { Self::new() } }

impl PictureWriter {
    pub const fn new() -> Self {
        Self {
            open: None, folder: MediaPath::root(Drive::A), pages: TablePages::new(), runs: [Run { first: Cluster(0), count: 0 }; MAX_RUNS],
            tail: [0; SECTOR], old: [0; SECTOR], batch: [TableEdit { cluster: Cluster(0), from: 0, value: 0 }; BATCH],
        }
    }

    pub fn is_open(&self) -> bool { self.open.is_some() }

    /// `insertions` was read before the mount that gave `layout`. `folder` is one of `DCIM` and has to exist. `partner` may exist: the file of the same picture that was saved before.
    pub fn open(&mut self, card: &mut impl Card, insertions: Insertions, layout: Layout, folder: &str, name: &str, partner: Option<&str>) -> Result<(), SaveError> {
        if card.stop().stopped() { return Err(SaveError::Stopped); }
        if self.open.is_some() { return Err(SaveError::Busy); }
        if layout.kind == FatKind::ExFat || usize::from(layout.sector_bytes) != SECTOR { return Err(SaveError::Unsupported); }
        if card.insertions() != insertions { return Err(SaveError::CardChanged); }
        let failed = |card: &mut _, error| catalog_error(card, insertions, error);
        self.folder.set(folder).map_err(|error| failed(card, error))?;
        let long = EntryName::parse(name).map_err(|error| failed(card, error))?;
        let short = long.plain_short().ok_or(SaveError::Unsupported)?;
        let last = own_folder(card, &layout, insertions, &self.folder)?;
        let drive = self.folder.drive();
        let taken = Catalog::new(card, layout, drive).and_then(|mut catalog| catalog.name_taken(&self.folder, &long));
        if taken.map_err(|error| failed(card, error))? { return Err(SaveError::NameTaken); }
        if let Some(other) = other_file(&short).filter(|other| partner != Some(other.as_str())) {
            let other = EntryName::parse(other.as_str()).map_err(|error| failed(card, error))?;
            let taken = Catalog::new(card, layout, drive).and_then(|mut catalog| catalog.name_taken(&self.folder, &other));
            if taken.map_err(|error| failed(card, error))? { return Err(SaveError::NameTaken); }
        }
        let place = Catalog::new(card, layout, drive).and_then(|mut catalog| catalog.free_entry(&self.folder));
        let mut free = FreeClusters::new();
        let place = match place.map_err(|error| failed(card, error))? {
            Some(place) => place,
            None => self.grow(card, &layout, insertions, last.ok_or(SaveError::FolderFull)?, &mut free)?,
        };
        self.open = Some(Open { layout, insertions, name: short, place, free, runs: 0, size: 0, failed: None });
        Ok(())
    }

    /// Adds an empty cluster to a folder that ends in `last`.
    fn grow(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, last: Cluster, free: &mut FreeClusters) -> Result<EntryLocation, SaveError> {
        let end = match entry_in_both(card, layout, last, &mut self.pages) {
            Err(TableError::CopiesDiffer) => return Err(SaveError::FolderFull),
            end => end.map_err(|error| table_error(card, insertions, error))?,
        };
        let cluster = next_free(card, layout, insertions, free, &mut self.pages)?;
        let first = cluster_sector(layout, cluster).map_err(|error| catalog_error(card, insertions, error))?;
        self.tail.fill(0);
        let mut permitted = Permitted::new(card, layout, Permit::Cluster(cluster), insertions, &mut self.old);
        for sector in 0..u32::from(layout.cluster_sectors) {
            if permitted.write(Sector(first.0 + sector), &self.tail).is_err() { return Err(write_error(card, insertions)); }
        }
        for edit in [TableEdit { cluster, from: 0, value: end_of_chain(layout) }, TableEdit { cluster: last, from: end, value: cluster.0 }] {
            self.edit(card, layout, insertions, &[edit])?;
        }
        Ok(EntryLocation { sector: first, offset: 0 })
    }

    fn edit(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, edits: &[TableEdit]) -> Result<(), SaveError> {
        let mut permitted = Permitted::new(card, layout, Permit::Table(edits), insertions, &mut self.old);
        edit_tables(&mut permitted, layout, edits, &mut self.pages).map_err(|error| table_error(card, insertions, error))
    }

    /// Appends. After an error the picture can only be given up.
    pub fn write(&mut self, card: &mut impl Card, input: &[u8]) -> Result<(), SaveError> {
        if let Some(error) = self.open.as_ref().ok_or(SaveError::NotOpen)?.failed { return Err(error); }
        let result = self.append(card, input);
        if let Some(file) = &mut self.open { file.failed = result.err(); }
        result
    }

    fn append(&mut self, card: &mut impl Card, mut input: &[u8]) -> Result<(), SaveError> {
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
                    put(file, &mut self.runs, card, &mut self.pages, &mut self.old, file.size - held as u64, &self.tail)?;
                }
                file.size += count as u64;
                continue;
            }
            let room = (cluster_bytes - file.size % cluster_bytes) as usize;
            let count = (input.len() / SECTOR * SECTOR).min(room).min(MAX_SECTORS * SECTOR);
            put(file, &mut self.runs, card, &mut self.pages, &mut self.old, file.size, &input[..count])?;
            input = &input[count..];
            file.size += count as u64;
        }
        Ok(())
    }

    /// Finishes the picture. The writer is free afterwards, whatever the result.
    pub fn close(&mut self, card: &mut impl Card, written: FatTimestamp) -> Result<(), SaveError> {
        let mut file = self.open.take().ok_or(SaveError::NotOpen)?;
        if let Some(error) = file.failed { return Err(error); }
        if card.stop().stopped() { return Err(SaveError::Stopped); }
        let held = (file.size % SECTOR as u64) as usize;
        if held != 0 {
            let last = file.size - held as u64;
            self.tail[held..].fill(0);
            put(&mut file, &mut self.runs, card, &mut self.pages, &mut self.old, last, &self.tail)?;
        }
        #[cfg(test)]
        if control() == Control::NameFirst { self.publish(card, &file, written)?; return self.link(card, &file); }
        self.link(card, &file)?;
        self.publish(card, &file, written)?;
        // The picture is safe already. A damaged count stops the card for the next one.
        let _ = forget_free_count(card, &file.layout, file.insertions, &mut self.old, &mut self.tail);
        Ok(())
    }

    /// Gives the picture up. Its clusters were never taken in the tables.
    pub fn release(&mut self) { self.open = None; }

    /// Writes the chain from its end, so that every part of it on the card ends properly.
    fn link(&mut self, card: &mut impl Card, file: &Open) -> Result<(), SaveError> {
        let mut next = end_of_chain(&file.layout);
        let mut held = 0;
        for index in (0..file.runs).rev() {
            let run = self.runs[index];
            for cluster in (run.first.0..run.first.0 + run.count).rev().map(Cluster) {
                let edit = TableEdit { cluster, from: 0, value: next };
                if held == BATCH || held != 0 && !edit.shares_sector(&self.batch[0], &file.layout) {
                    self.edit_batch(card, file, held)?;
                    held = 0;
                }
                self.batch[held] = edit;
                held += 1;
                next = cluster.0;
            }
        }
        self.edit_batch(card, file, held)
    }

    fn edit_batch(&mut self, card: &mut impl Card, file: &Open, held: usize) -> Result<(), SaveError> {
        let edits = &self.batch[..held];
        let mut permitted = Permitted::new(card, &file.layout, Permit::Table(edits), file.insertions, &mut self.old);
        edit_tables(&mut permitted, &file.layout, edits, &mut self.pages).map_err(|error| table_error(card, file.insertions, error))
    }

    fn publish(&mut self, card: &mut impl Card, file: &Open, written: FatTimestamp) -> Result<(), SaveError> {
        let first = if file.runs == 0 { Cluster(0) } else { self.runs[0].first };
        let record = record(&file.name, first, file.size as u32, written);
        let page = &mut self.tail;
        if card.read(file.place.sector, page).is_err() { return Err(SaveError::Read); }
        page[usize::from(file.place.offset)..][..ENTRY].copy_from_slice(&record);
        let mut permitted = Permitted::new(card, &file.layout, Permit::Entry { at: file.place, record: &record }, file.insertions, &mut self.old);
        // What the sector holds afterwards decides.
        let reported = permitted.write(file.place.sector, page);
        #[cfg(test)]
        if control() == Control::NameUnread && reported.is_ok() { return Ok(()); }
        let _ = reported;
        match permitted.holds(page) {
            Holds::New => Ok(()),
            Holds::NewUnconfirmed | Holds::Old => Err(SaveError::Write),
            Holds::Gone => Err(SaveError::CardChanged),
            Holds::Other => {
                card.stop().set(Cause::Folder);
                Err(SaveError::Write)
            }
        }
    }
}

fn record(name: &[u8; 11], first: Cluster, size: u32, written: FatTimestamp) -> [u8; ENTRY] {
    const ARCHIVE: u8 = 0x20;
    let (time, cluster) = (written.0.to_le_bytes(), first.0.to_le_bytes());
    let mut record = [0; ENTRY];
    record[..11].copy_from_slice(name);
    record[11] = ARCHIVE;
    record[14..18].copy_from_slice(&time);
    record[18..20].copy_from_slice(&time[2..]);
    record[20..22].copy_from_slice(&cluster[2..]);
    record[22..26].copy_from_slice(&time);
    record[26..28].copy_from_slice(&cluster[..2]);
    record[28..].copy_from_slice(&size.to_le_bytes());
    record
}

/// Checks that both tables lead to the folder and through it, and that it is a folder of `DCIM`. A name written after a
/// damaged chain could land in another picture. Returns the folder's last cluster, or `None` if it cannot take another one.
fn own_folder(card: &mut impl Card, layout: &Layout, insertions: Insertions, folder: &MediaPath) -> Result<Option<Cluster>, SaveError> {
    let mut chain = |card: &mut _, first| agreed_chain(card, layout, first).map_err(|error| table_error(card, insertions, error));
    if layout.kind == FatKind::Fat32 { chain(card, layout.root)?; }
    let mut entry = Entry::EMPTY;
    let mut resolve = |card: &mut _, path: &MediaPath| {
        let found = Catalog::new(card, *layout, path.drive()).and_then(|mut catalog| catalog.resolve_into(path, &mut entry));
        found.map(|()| entry.first_cluster).map_err(|error| catalog_error(card, insertions, error))
    };
    let dcim = resolve(card, &MediaPath::dcim(folder.drive()))?;
    chain(card, dcim)?;
    let first = resolve(card, folder)?;
    let found = chain(card, first)?;
    let start = cluster_sector(layout, first).map_err(|error| catalog_error(card, insertions, error))?;
    let mut dots = [0; 2 * ENTRY];
    card.read_bytes(start, 0, &mut dots).map_err(|_| SaveError::Read)?;
    for (name, entry, points_to) in [(b".          ", &dots[..ENTRY], first), (b"..         ", &dots[ENTRY..], dcim)] {
        let high = if layout.kind == FatKind::Fat32 { [entry[20], entry[21]] } else { [0; 2] };
        let cluster = u32::from_le_bytes([entry[26], entry[27], high[0], high[1]]);
        if entry[..11] != *name || cluster != points_to.0 { return Err(SaveError::NeedsCheck); }
    }
    let bytes = u64::from(found.clusters) * u64::from(layout.cluster_sectors) * SECTOR as u64;
    Ok((bytes < MAX_FOLDER_BYTES).then_some(found.last))
}

fn next_free(card: &mut impl Card, layout: &Layout, insertions: Insertions, free: &mut FreeClusters, pages: &mut TablePages) -> Result<Cluster, SaveError> {
    match free.next(card, layout, pages).map_err(|error| table_error(card, insertions, error))? {
        Some(cluster) => Ok(cluster),
        None => Err(free.closed().map_or(SaveError::Full, |error| table_error(card, insertions, error))),
    }
}

/// Writes whole sectors at the picture's byte `at`, into its last cluster or into the next free one.
fn put(file: &mut Open, runs: &mut [Run; MAX_RUNS], card: &mut impl Card, pages: &mut TablePages, old: &mut Page, at: u64, bytes: &[u8]) -> Result<(), SaveError> {
    let cluster_bytes = u64::from(file.layout.cluster_sectors) * SECTOR as u64;
    if at % cluster_bytes == 0 {
        let cluster = next_free(card, &file.layout, file.insertions, &mut file.free, pages)?;
        match file.runs.checked_sub(1).map(|last| &mut runs[last]) {
            Some(run) if run.first.0 + run.count == cluster.0 => run.count += 1,
            _ => {
                *runs.get_mut(file.runs).ok_or(SaveError::Fragmented)? = Run { first: cluster, count: 1 };
                file.runs += 1;
            }
        }
    }
    let run = runs[file.runs - 1];
    let cluster = Cluster(run.first.0 + run.count - 1);
    let first = cluster_sector(&file.layout, cluster).map_err(|error| catalog_error(card, file.insertions, error))?;
    let sector = Sector(first.0 + (at % cluster_bytes / SECTOR as u64) as u32);
    let written = Permitted::new(card, &file.layout, Permit::Cluster(cluster), file.insertions, old).write(sector, bytes);
    written.map_err(|_| write_error(card, file.insertions))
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
