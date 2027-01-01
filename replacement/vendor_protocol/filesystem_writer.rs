//! Writes one picture to a card. Its name goes on the card last: data, then the chain from its end to its start in both
//! tables, then the finished folder entry. On exFAT the bitmap's bits stand for the chain, which only a picture in pieces
//! has. Until then every cluster it took is free on the card.

use crate::filesystem_catalog::{cluster_sector, next_cluster, Catalog, CatalogError, Drive, EntryLocation, EntryName, FatTimestamp, MediaPath, NameSearch, CLIPS, EXFAT};
use crate::filesystem_exfat_save::{bitmap_of, bitmap_sector, bitmap_sectors, check, holds_links, room, OpenFolders, set, table_sectors, Extent, Folder, FreeBits, Room, Run, Times, Use, SET};
use crate::filesystem_file_cpu::{ExfatAllocation, FileError};
use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, Sector};
use crate::filesystem_permit::{forget_free_count, Card, Cause, Compared, Holds, Insertions, Page, Permit, Permitted, ENTRY, SECTOR};
use crate::filesystem_sector::{Holds as Reads, SectorIo, WriteFault};
use crate::filesystem_tables::{agreed_chain, edit_tables, end_of_chain, entry_in_both, FreeClusters, TableEdit, TableError, TablePages};
#[cfg(test)]
use crate::filesystem_tables::tests::{control, Control};

#[path = "filesystem_clip.rs"]
mod clip;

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
    /// Not a plain 8.3 name in capitals in a folder of `DCIM`, or a card this writer does not take.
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
fn read_error(card: &impl Card, insertions: Insertions) -> SaveError {
    if card.insertions() == insertions { SaveError::Read } else { SaveError::CardChanged }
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

const FOLDER: u8 = 0x10;
const ARCHIVE: u8 = 0x20;

/// What a finished picture's entry says beside its place and size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    pub attributes: u8,
    pub created: FatTimestamp,
    /// Added to `created`, whose seconds are even.
    pub odd_second: bool,
    pub modified: FatTimestamp,
}
impl From<FatTimestamp> for Stamp {
    fn from(time: FatTimestamp) -> Self { Self { attributes: ARCHIVE, created: time, odd_second: false, modified: time } }
}

/// Pieces of free space one picture can use.
pub const MAX_RUNS: usize = 512;
/// Entries of one table sector on FAT32.
const BATCH: usize = 128;
/// More than a picture needs.
const ROOM_BYTES: u32 = 32 << 20;
/// Between two transfers the card's stop and removal are looked at. The camera's driver splits at the same length.
const MAX_SECTORS: usize = 2048;
/// FAT's limit for a folder.
const MAX_FOLDER_BYTES: u64 = 65536 * ENTRY as u64;

struct Open {
    layout: Layout,
    insertions: Insertions,
    name: [u8; 11],
    place: EntryLocation,
    /// See [`Room::pass`].
    pass: Option<EntryLocation>,
    free: Free,
    runs: usize,
    /// Bytes of the clusters in the runs.
    room: u64,
    size: u64,
    limit: Option<u32>,
    /// The first error. The picture then gets no name.
    failed: Option<SaveError>,
    clip: Option<clip::Clip>,
}

struct Found { place: Place, free: Free }
/// Between the steps of an open. On the stack it would lie below every search.
struct Looked {
    name: [u8; 11],
    /// The FAT folder's last cluster, if it can take another one.
    last: Option<Cluster>,
    exfat: Option<(ExfatAllocation, Folder)>,
    found: Option<Found>,
}
enum Place {
    /// The entry, or the folder's last cluster if it can take another one.
    Fat(Result<EntryLocation, Option<Cluster>>),
    ExFat { folder: Folder, room: Room },
}

/// What the volume has left, by both tables or by the bitmap.
#[derive(Clone, Copy)]
enum Free { Tables(FreeClusters), Bits(FreeBits) }

/// Too large for a task's stack.
pub struct PictureWriter {
    open: Option<Open>,
    /// The card whose exFAT bitmap was checked against its files.
    checked: Option<Insertions>,
    looked: Looked,
    taken: u32,
    folder: MediaPath,
    dcim: MediaPath,
    wanted: EntryName,
    search: NameSearch,
    pages: TablePages,
    folders: OpenFolders,
    runs: [Run; MAX_RUNS],
    /// The picture's last `size % SECTOR` bytes.
    tail: Page,
    compared: Compared,
    batch: [TableEdit; BATCH],
}
impl Default for PictureWriter { fn default() -> Self { Self::new() } }

impl PictureWriter {
    pub const fn new() -> Self {
        Self {
            open: None, checked: None, looked: Looked { name: [0; 11], last: None, exfat: None, found: None }, taken: 0, folder: MediaPath::root(Drive::A), dcim: MediaPath::root(Drive::A), wanted: EntryName::EMPTY, search: NameSearch::new(), pages: TablePages::new(), folders: OpenFolders::new(), runs: [Run { first: Cluster(0), count: 0 }; MAX_RUNS],
            tail: [0; SECTOR], compared: Compared::new(), batch: [TableEdit { cluster: Cluster(0), from: 0, value: 0 }; BATCH],
        }
    }

    pub fn is_open(&self) -> bool { self.open.is_some() }

    /// Every call but a close or a release now ends with the same error.
    pub fn has_failed(&self) -> bool { self.open.as_ref().is_some_and(|file| file.failed.is_some()) }

    /// Of the open picture.
    pub fn size(&self) -> Option<u32> { self.open.as_ref().map(|file| file.size as u32) }

    /// Clusters that left the card's free space since the last call.
    pub fn take_count(&mut self) -> u32 { core::mem::take(&mut self.taken) }

    /// `insertions` was read before the mount that gave `layout`. `folder` is one of `DCIM` and has to exist. `partner` may exist:
    /// the file of the same picture that was saved before.
    pub fn open(&mut self, card: &mut impl Card, insertions: Insertions, layout: Layout, folder: &str, name: &str, partner: Option<&str>) -> Result<(), SaveError> {
        self.look(card, insertions, &layout, folder, name, partner)?;
        self.begin(card, insertions, layout)
    }

    #[inline(never)]
    fn begin(&mut self, card: &mut impl Card, insertions: Insertions, layout: Layout) -> Result<(), SaveError> {
        let Found { place, mut free } = self.looked.found.take().ok_or(SaveError::NotOpen)?;
        let name = self.looked.name;
        let (place, pass) = match place {
            Place::Fat(Ok(place)) => (place, None),
            Place::Fat(Err(last)) => (self.grow(card, &layout, insertions, last.ok_or(SaveError::FolderFull)?, &mut free)?, None),
            Place::ExFat { folder, room } => (self.set_place(card, &layout, insertions, &folder, room, &mut free)?, room.pass),
        };
        self.open = Some(Open { layout, insertions, name, place, pass, free, runs: 0, room: 0, size: 0, limit: None, failed: None, clip: None });
        Ok(())
    }

    /// Whether [`Self::open`] would find the name free and room for it in the folder. Writes nothing.
    pub fn check(&mut self, card: &mut impl Card, insertions: Insertions, layout: Layout, folder: &str, name: &str) -> Result<(), SaveError> {
        self.look(card, insertions, &layout, folder, name, None)?;
        self.has_room(card, insertions, &layout)
    }

    #[inline(never)]
    fn has_room(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout) -> Result<(), SaveError> {
        let mut found = self.looked.found.take().ok_or(SaveError::NotOpen)?;
        match found.place {
            Place::Fat(Ok(_)) | Place::ExFat { room: Room { at: Some(_), .. }, .. } => return Ok(()),
            Place::Fat(Err(last)) => match entry_in_both(card, layout, last.ok_or(SaveError::FolderFull)?, &mut self.pages) {
                Err(TableError::CopiesDiffer) => return Err(SaveError::FolderFull),
                end => { end.map_err(|error| table_error(card, insertions, error))?; }
            },
            Place::ExFat { .. } if !EXFAT => return Err(SaveError::Unsupported),
            Place::ExFat { folder, .. } => if !folder.can_grow(card, &mut self.tail).map_err(|error| catalog_error(card, insertions, error))? { return Err(SaveError::FolderFull); },
        }
        next_free(card, layout, insertions, &mut found.free, &mut self.pages).map(|_| ())
    }

    fn admit(&self, card: &mut impl Card, insertions: Insertions, layout: &Layout) -> Result<(), SaveError> {
        if card.stop().stopped() { return Err(SaveError::Stopped); }
        if self.open.is_some() { return Err(SaveError::Busy); }
        if !EXFAT && layout.kind == FatKind::ExFat || usize::from(layout.sector_bytes) != SECTOR { return Err(SaveError::Unsupported); }
        if card.insertions() != insertions { return Err(SaveError::CardChanged); }
        Ok(())
    }

    #[inline(never)]
    fn look(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, folder: &str, name: &str, partner: Option<&str>) -> Result<(), SaveError> {
        self.admit(card, insertions, layout)?;
        // An open that was refused leaves what it had found.
        (self.looked.exfat, self.looked.found) = (None, None);
        let Self { folder: path, dcim, wanted, search, looked, .. } = self;
        path.set(folder).map_err(|error| catalog_error(card, insertions, error))?;
        dcim.set(DCIM).map_err(|error| catalog_error(card, insertions, error))?;
        wanted.set(name).map_err(|error| catalog_error(card, insertions, error))?;
        looked.name = wanted.plain_short().ok_or(SaveError::Unsupported)?;
        if EXFAT && layout.kind == FatKind::ExFat { exfat_folder(card, layout, insertions, path, dcim, wanted, search, &mut looked.exfat)?; } else { looked.last = own_folder(card, layout, insertions, path, dcim, search)?; }
        if taken(card, layout, insertions, path, wanted, search)? { return Err(SaveError::NameTaken); }
        if let Some(other) = other_file(&looked.name).filter(|other| partner != Some(other.as_str())) {
            wanted.set(other.as_str()).map_err(|error| catalog_error(card, insertions, error))?;
            if taken(card, layout, insertions, path, wanted, search)? { return Err(SaveError::NameTaken); }
        }
        if let Some((bitmap, _)) = self.looked.exfat.filter(|_| EXFAT) { self.check_bitmap(card, layout, insertions, bitmap)?; }
        self.find_place(card, insertions, layout)
    }

    #[inline(never)]
    fn find_place(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout) -> Result<(), SaveError> {
        if let Some((bitmap, folder)) = self.looked.exfat.take().filter(|_| EXFAT) {
            let room = room(card, layout, &folder, &mut self.tail).map_err(|error| catalog_error(card, insertions, error))?;
            self.looked.found = Some(Found { place: Place::ExFat { folder, room }, free: self.free_bits(card, layout, insertions, bitmap)? });
            return Ok(());
        }
        let Self { folder: path, search, .. } = self;
        let place = Catalog::new(card, *layout, path.drive()).and_then(|mut catalog| catalog.free_entry(path, search.entry()));
        let place = place.map_err(|error| catalog_error(card, insertions, error))?;
        self.looked.found = Some(Found { place: Place::Fat(place.ok_or(self.looked.last)), free: Free::Tables(FreeClusters::new()) });
        Ok(())
    }

    /// Makes the picture folder, and `DCIM` before it on a card that has none.
    pub fn create_folder(&mut self, card: &mut impl Card, insertions: Insertions, layout: Layout, name: &str, now: FatTimestamp) -> Result<(), SaveError> {
        self.admit(card, insertions, &layout)?;
        self.dcim.set(DCIM).map_err(|error| catalog_error(card, insertions, error))?;
        self.wanted.set(name).map_err(|error| catalog_error(card, insertions, error))?;
        let short = self.wanted.plain_short().ok_or(SaveError::Unsupported)?;
        if EXFAT && layout.kind == FatKind::ExFat { return self.create_exfat_folder(card, insertions, &layout, &short, now); }
        if layout.kind == FatKind::Fat32 { chain(card, &layout, insertions, layout.root)?; }
        let dcim = match resolve(card, &layout, insertions, &self.dcim, &mut self.search) {
            Err(SaveError::NoFolder) => self.add_folder(card, &layout, insertions, None, b"DCIM       ", now)?,
            found => found?,
        };
        self.folder = self.dcim;
        self.add_folder(card, &layout, insertions, Some(dcim), &short, now).map(|_| ())
    }

    /// `parent` is `self.folder`, or the root for `None`.
    fn add_folder(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, parent: Option<Cluster>, name: &[u8; 11], now: FatTimestamp) -> Result<Cluster, SaveError> {
        if parent.is_none() { self.folder = MediaPath::root(self.dcim.drive()); }
        let last = match parent.or((layout.kind == FatKind::Fat32).then_some(layout.root)) {
            Some(first) => chain(card, layout, insertions, first)?,
            None => None,
        };
        let Self { folder, wanted, search, .. } = self;
        if parent.is_some() && taken(card, layout, insertions, folder, wanted, search)? { return Err(SaveError::NameTaken); }
        let mut free = Free::Tables(FreeClusters::new());
        let place = Catalog::new(card, *layout, folder.drive()).and_then(|mut catalog| catalog.free_entry(folder, search.entry()));
        let place = match place.map_err(|error| catalog_error(card, insertions, error))? {
            Some(place) => place,
            None => self.grow(card, layout, insertions, last.ok_or(SaveError::FolderFull)?, &mut free)?,
        };
        let cluster = next_free(card, layout, insertions, &mut free, &mut self.pages)?;
        let stamp = Stamp { attributes: FOLDER, ..now.into() };
        let dots = [record(b".          ", cluster, 0, stamp), record(b"..         ", parent.unwrap_or(Cluster(0)), 0, stamp)];
        self.fill(card, layout, insertions, cluster, &dots)?;
        self.edit(card, layout, insertions, &[TableEdit { cluster, from: 0, value: end_of_chain(layout) }])?;
        self.publish(card, layout, insertions, place, &record(name, cluster, 0, stamp))?;
        let _ = forget_free_count(card, layout, insertions, &mut self.compared, &mut self.tail);
        Ok(cluster)
    }

    /// Fills a free cluster with `entries` and zeros.
    fn fill(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, cluster: Cluster, entries: &[[u8; ENTRY]]) -> Result<Sector, SaveError> {
        let first = cluster_sector(layout, cluster).map_err(|error| catalog_error(card, insertions, error))?;
        let mut permitted = Permitted::new(card, layout, Permit::Clusters { first: cluster, count: 1 }, insertions, &mut self.compared);
        for sector in 0..u32::from(layout.cluster_sectors) {
            self.tail.fill(0);
            if sector == 0 { for (place, entry) in self.tail.chunks_exact_mut(ENTRY).zip(entries) { place.copy_from_slice(entry); } }
            if permitted.write(Sector(first.0 + sector), &self.tail).is_err() { return Err(write_error(card, insertions)); }
        }
        Ok(first)
    }

    /// Adds an empty cluster to a folder that ends in `last`.
    fn grow(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, last: Cluster, free: &mut Free) -> Result<EntryLocation, SaveError> {
        let end = match entry_in_both(card, layout, last, &mut self.pages) {
            Err(TableError::CopiesDiffer) => return Err(SaveError::FolderFull),
            end => end.map_err(|error| table_error(card, insertions, error))?,
        };
        let cluster = next_free(card, layout, insertions, free, &mut self.pages)?;
        let first = self.fill(card, layout, insertions, cluster, &[])?;
        for edit in [TableEdit { cluster, from: 0, value: end_of_chain(layout) }, TableEdit { cluster: last, from: end, value: cluster.0 }] {
            self.edit(card, layout, insertions, &[edit])?;
        }
        Ok(EntryLocation { sector: first, offset: 0 })
    }

    fn edit(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, edits: &[TableEdit]) -> Result<(), SaveError> {
        let mut permitted = Permitted::new(card, layout, Permit::Table(edits), insertions, &mut self.compared);
        edit_tables(&mut permitted, layout, edits, &mut self.pages).map_err(|error| table_error(card, insertions, error))?;
        self.taken += edits.iter().filter(|edit| edit.from == 0).count() as u32;
        Ok(())
    }

    /// Appends. After an error the picture can only be given up.
    pub fn write(&mut self, card: &mut impl Card, input: &[u8]) -> Result<(), SaveError> {
        if let Some(error) = self.open.as_ref().ok_or(SaveError::NotOpen)?.failed { return Err(error); }
        let before = if CLIPS { self.before_append() } else { None };
        let result = self.append(card, input);
        if let Some(file) = &mut self.open { file.failed = result.err(); }
        if let (Err(SaveError::Full), Some(before)) = (result, before) { self.go_back(before); }
        result
    }

    fn append(&mut self, card: &mut impl Card, input: &[u8]) -> Result<(), SaveError> {
        let mut file = self.open.take().ok_or(SaveError::NotOpen)?;
        let result = self.append_to(card, &mut file, input);
        self.open = Some(file);
        result
    }

    fn append_to(&mut self, card: &mut impl Card, file: &mut Open, mut input: &[u8]) -> Result<(), SaveError> {
        if file.size + input.len() as u64 > u64::from(u32::MAX) { return Err(SaveError::Full); }
        while !input.is_empty() {
            // One write adds up to two runs.
            if CLIPS && file.clip.is_some() && file.runs + 2 > MAX_RUNS { self.join_keeping_tail(card, file)?; }
            let held = (file.size % SECTOR as u64) as usize;
            if held != 0 || input.len() < SECTOR {
                let count = input.len().min(SECTOR - held);
                self.tail[held..held + count].copy_from_slice(&input[..count]);
                input = &input[count..];
                if held + count == SECTOR {
                    put(file, &mut self.runs, card, &mut self.pages, &mut self.compared, file.size - held as u64, &self.tail)?;
                }
                file.size += count as u64;
                continue;
            }
            let whole = (input.len() / SECTOR).min(MAX_SECTORS) * SECTOR;
            let count = put(file, &mut self.runs, card, &mut self.pages, &mut self.compared, file.size, &input[..whole])?;
            input = &input[count..];
            file.size += count as u64;
        }
        Ok(())
    }

    /// Keeps at most the first `bytes`.
    pub fn cut(&mut self, bytes: u32) -> Result<(), SaveError> {
        self.open.as_mut().ok_or(SaveError::NotOpen)?.limit = Some(bytes);
        Ok(())
    }

    /// Finishes the picture. The writer is free afterwards, whatever the result.
    pub fn close(&mut self, card: &mut impl Card, stamp: impl Into<Stamp>) -> Result<(), SaveError> {
        let mut file = self.open.take().ok_or(SaveError::NotOpen)?;
        if let Some(error) = file.failed { return Err(error); }
        if card.stop().stopped() { return Err(SaveError::Stopped); }
        let held = (file.size % SECTOR as u64) as usize;
        if held != 0 {
            let last = file.size - held as u64;
            self.tail[held..].fill(0);
            put(&mut file, &mut self.runs, card, &mut self.pages, &mut self.compared, last, &self.tail)?;
        }
        if let Some(limit) = file.limit.map(u64::from).filter(|limit| *limit < file.size) { shorten(&mut file, &mut self.runs, limit); }
        let first = if file.runs == 0 { Cluster(0) } else { self.runs[0].first };
        if EXFAT && file.layout.kind == FatKind::ExFat { return self.close_exfat(card, &file, first, stamp.into()); }
        let record = record(&file.name, first, file.size as u32, stamp.into());
        #[cfg(test)]
        if control() == Control::NameFirst { self.publish(card, &file.layout, file.insertions, file.place, &record)?; return self.link(card, &file); }
        self.link(card, &file)?;
        self.publish(card, &file.layout, file.insertions, file.place, &record)?;
        // The picture is safe already. A damaged count stops the card for the next one.
        let _ = forget_free_count(card, &file.layout, file.insertions, &mut self.compared, &mut self.tail);
        Ok(())
    }

    /// Gives the picture up. Its clusters were never taken in the tables.
    pub fn release(&mut self) { self.open = None; }

    /// Writes the chain from its end, so that every part of it on the card ends properly.
    fn link(&mut self, card: &mut impl Card, file: &Open) -> Result<(), SaveError> { self.link_from(card, file, 0) }
    fn link_from(&mut self, card: &mut impl Card, file: &Open, from: usize) -> Result<(), SaveError> {
        let mut next = end_of_chain(&file.layout);
        let mut held = 0;
        for index in (from..file.runs).rev() {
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
        let mut permitted = Permitted::new(card, &file.layout, Permit::Table(edits), file.insertions, &mut self.compared);
        edit_tables(&mut permitted, &file.layout, edits, &mut self.pages).map_err(|error| table_error(card, file.insertions, error))?;
        self.taken += held as u32;
        Ok(())
    }

    fn publish(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, place: EntryLocation, record: &[u8; ENTRY]) -> Result<(), SaveError> {
        let page = &mut self.tail;
        if card.read(place.sector, page).is_err() { return Err(SaveError::Read); }
        page[usize::from(place.offset)..][..ENTRY].copy_from_slice(record);
        let mut permitted = Permitted::new(card, layout, Permit::Entry { at: place, record }, insertions, &mut self.compared);
        // What the sector holds afterwards decides.
        let reported = permitted.write(place.sector, page);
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

impl PictureWriter {
    /// Changes one sector as `permit` allows, and nothing else in it.
    fn change(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, sector: Sector, permit: Permit<'_>, cause: Cause) -> Result<(), SaveError> {
        change(card, layout, insertions, sector, permit, cause, &mut self.tail, &mut self.compared)
    }

    /// Once for each card that is put in.
    fn check_bitmap(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: ExfatAllocation) -> Result<(), SaveError> {
        if self.checked == Some(insertions) { return Ok(()); }
        if !check(card, layout, bitmap, &mut self.pages, &mut self.folders).map_err(|error| catalog_error(card, insertions, error))? { return Err(SaveError::NeedsCheck); }
        self.checked = Some(insertions);
        Ok(())
    }

    #[inline(never)]
    fn free_bits(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: ExfatAllocation) -> Result<Free, SaveError> {
        let wanted = ROOM_BYTES.div_ceil(u32::from(layout.cluster_sectors) * SECTOR as u32);
        FreeBits::new(card, layout, bitmap, wanted, &mut self.pages).map(Free::Bits).map_err(|error| catalog_error(card, insertions, error))
    }

    /// `room` says where, or the folder grows.
    #[inline(never)]
    fn set_place(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, folder: &Folder, room: Room, free: &mut Free) -> Result<EntryLocation, SaveError> {
        if !EXFAT { return Err(SaveError::Unsupported); }
        if let Some(at) = room.at { return Ok(at); }
        let failed = |card: &mut _, error| catalog_error(card, insertions, error);
        if !folder.can_grow(card, &mut self.tail).map_err(|error| failed(card, error))? { return Err(SaveError::FolderFull); }
        let Free::Bits(bits) = &*free else { return Err(SaveError::Unsupported) };
        let bitmap = bits.bitmap();
        let cluster = match folder.beyond {
            Some(cluster) => cluster,
            None => next_free(card, layout, insertions, free, &mut self.pages)?,
        };
        let first = cluster_sector(layout, cluster).map_err(|error| failed(card, error))?;
        if folder.beyond.is_none() {
            self.clear(card, layout, insertions, cluster)?;
            let joined = [folder.run(), Run { first: cluster, count: 1 }];
            mark_clusters(card, layout, insertions, &bitmap, &joined[1..], Use::Taken, &mut self.tail, &mut self.compared)?;
            self.taken += 1;
            if folder.chained {
                write_links(card, layout, insertions, &joined[1..], true, &mut self.tail, &mut self.compared)?;
                let from = entry_in_both(card, layout, folder.last, &mut self.pages).map_err(|error| table_error(card, insertions, error))?;
                self.edit(card, layout, insertions, &[TableEdit { cluster: folder.last, from, value: cluster.0 }])?;
            } else {
                write_links(card, layout, insertions, &joined, true, &mut self.tail, &mut self.compared)?;
            }
        }
        if let Some((at, extent)) = folder.grown(layout) { self.change(card, layout, insertions, at.sector, Permit::Extent { at, extent }, Cause::Folder)?; }
        Ok(EntryLocation { sector: first, offset: 0 })
    }

    /// Fills a free cluster with zeros.
    fn clear(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, cluster: Cluster) -> Result<(), SaveError> {
        let first = cluster_sector(layout, cluster).map_err(|error| catalog_error(card, insertions, error))?;
        let zeros = self.pages.zeros();
        let mut permitted = Permitted::new(card, layout, Permit::Clusters { first: cluster, count: 1 }, insertions, &mut self.compared);
        let mut sector = 0;
        while sector < u32::from(layout.cluster_sectors) {
            let count = (zeros.len() / SECTOR).min((u32::from(layout.cluster_sectors) - sector) as usize);
            if permitted.write(Sector(first.0 + sector), &zeros[..count * SECTOR]).is_err() { return Err(write_error(card, insertions)); }
            sector += count as u32;
        }
        Ok(())
    }

    #[inline(never)]
    fn create_exfat_folder(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, name: &[u8; 11], now: FatTimestamp) -> Result<(), SaveError> {
        let failed = |card: &mut _, error| catalog_error(card, insertions, error);
        let bitmap = bitmap_of(card, layout).map_err(|error| failed(card, error))?;
        let root = Folder::root(card, layout, &bitmap).map_err(|error| failed(card, error))?;
        self.check_bitmap(card, layout, insertions, bitmap)?;
        let mut free = self.free_bits(card, layout, insertions, bitmap)?;
        let dcim = match resolve(card, layout, insertions, &self.dcim, &mut self.search) {
            Err(SaveError::NoFolder) => {
                self.folder = MediaPath::root(self.dcim.drive());
                taken(card, layout, insertions, &self.folder, &self.wanted, &mut self.search)?;
                self.add_exfat_folder(card, layout, insertions, &root, b"DCIM       ", now, &mut free)?
            }
            found => { found?; Folder::of(card, layout, &bitmap, self.search.entry()).map_err(|error| failed(card, error))? }
        };
        if taken(card, layout, insertions, &self.dcim, &self.wanted, &mut self.search)? { return Err(SaveError::NameTaken); }
        self.add_exfat_folder(card, layout, insertions, &dcim, name, now, &mut free).map(|_| ())
    }

    #[inline(never)]
    fn add_exfat_folder(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, parent: &Folder, name: &[u8; 11], now: FatTimestamp, free: &mut Free) -> Result<Folder, SaveError> {
        let room = room(card, layout, parent, &mut self.tail).map_err(|error| catalog_error(card, insertions, error))?;
        let at = self.set_place(card, layout, insertions, parent, room, free)?;
        let cluster = next_free(card, layout, insertions, free, &mut self.pages)?;
        self.clear(card, layout, insertions, cluster)?;
        let Free::Bits(bits) = &*free else { return Err(SaveError::Unsupported) };
        write_links(card, layout, insertions, &[Run { first: cluster, count: 1 }], true, &mut self.tail, &mut self.compared)?;
        mark_clusters(card, layout, insertions, &bits.bitmap(), &[Run { first: cluster, count: 1 }], Use::Taken, &mut self.tail, &mut self.compared)?;
        self.taken += 1;
        let extent = Extent { first: cluster, bytes: u64::from(layout.cluster_sectors) * SECTOR as u64, chained: true };
        self.publish_set(card, layout, insertions, at, room.pass, name, extent, Stamp { attributes: FOLDER, ..now.into() })?;
        Ok(Folder::new(cluster, at))
    }

    #[inline(never)]
    fn publish_set(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, at: EntryLocation, pass: Option<EntryLocation>, name: &[u8; 11], extent: Extent, stamp: Stamp) -> Result<(), SaveError> {
        self.put_new_set(card, layout, insertions, at, pass, &file_set(name, extent, stamp))
    }

    fn put_new_set(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, at: EntryLocation, pass: Option<EntryLocation>, set: &[u8; SET]) -> Result<(), SaveError> {
        if let Some(end) = pass { self.change(card, layout, insertions, end.sector, Permit::PassEnd(end), Cause::Folder)?; }
        self.change(card, layout, insertions, at.sector, Permit::Set { at, set }, Cause::Folder)
    }

    fn close_exfat(&mut self, card: &mut impl Card, file: &Open, first: Cluster, stamp: Stamp) -> Result<(), SaveError> {
        let runs = &self.runs[..file.runs];
        let extent = Extent { first, bytes: file.size, chained: runs.len() > 1 };
        let Free::Bits(bits) = &file.free else { return Err(SaveError::Unsupported) };
        write_links(card, &file.layout, file.insertions, runs, extent.chained, &mut self.tail, &mut self.compared)?;
        #[cfg(test)]
        if control() == Control::NameFirst { self.publish_set(card, &file.layout, file.insertions, file.place, file.pass, &file.name, extent, stamp)?; return mark_clusters(card, &file.layout, file.insertions, &bits.bitmap(), &self.runs[..file.runs], Use::Taken, &mut self.tail, &mut self.compared); }
        mark_clusters(card, &file.layout, file.insertions, &bits.bitmap(), runs, Use::Taken, &mut self.tail, &mut self.compared)?;
        self.taken += runs.iter().map(|run| run.count).sum::<u32>();
        self.publish_set(card, &file.layout, file.insertions, file.place, file.pass, &file.name, extent, stamp)
    }
}

fn file_set(name: &[u8; 11], extent: Extent, stamp: Stamp) -> [u8; SET] {
    let times = Times { created: stamp.created.0, created_hundredths: if stamp.odd_second { 100 } else { 0 }, modified: stamp.modified.0, modified_hundredths: 0 };
    set(spelled(&name[..8], &name[8..]).as_str(), stamp.attributes, extent, times)
}

fn change(card: &mut impl Card, layout: &Layout, insertions: Insertions, sector: Sector, permit: Permit<'_>, cause: Cause, page: &mut Page, compared: &mut Compared) -> Result<(), SaveError> {
    if card.read(sector, page).is_err() { return Err(if card.insertions() == insertions { SaveError::Read } else { SaveError::CardChanged }); }
    if !permit.apply(layout, sector, page) { return Err(write_error(card, insertions)); }
    let mut permitted = Permitted::new(card, layout, permit, insertions, compared);
    // What the sector holds afterwards decides.
    let reported = permitted.write(sector, page);
    #[cfg(test)]
    if control() == Control::NameUnread && reported.is_ok() { return Ok(()); }
    let _ = reported;
    match permitted.holds(page) {
        Holds::New => Ok(()),
        Holds::NewUnconfirmed | Holds::Old => Err(SaveError::Write),
        Holds::Gone => Err(SaveError::CardChanged),
        Holds::Other => {
            card.stop().set(cause);
            Err(SaveError::Write)
        }
    }
}
/// Gives the clusters back that no name leads to any more, their entries in the table first.
pub fn give_back(card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: &ExfatAllocation, runs: &[Run], page: &mut Page, compared: &mut Compared) -> Result<(), SaveError> {
    write_links(card, layout, insertions, runs, false, page, compared)?;
    mark_clusters(card, layout, insertions, bitmap, runs, Use::Free, page, compared)
}
fn mark_clusters(card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: &ExfatAllocation, runs: &[Run], to: Use, page: &mut Page, compared: &mut Compared) -> Result<(), SaveError> {
    for index in bitmap_sectors(runs) {
        let sector = bitmap_sector(card, layout, bitmap, index).map_err(|error| catalog_error(card, insertions, error))?;
        change(card, layout, insertions, sector, Permit::Bits { sector, index, runs, to }, Cause::Table, page, compared)?;
    }
    Ok(())
}
/// A sector that holds the entries already is not written: exFAT's table has no second copy.
fn write_links(card: &mut impl Card, layout: &Layout, insertions: Insertions, runs: &[Run], chained: bool, page: &mut Page, compared: &mut Compared) -> Result<(), SaveError> {
    for index in table_sectors(runs) {
        let sector = Sector(layout.fat_start.0 + index);
        if card.read(sector, page).is_err() { return Err(if card.insertions() == insertions { SaveError::Read } else { SaveError::CardChanged }); }
        if holds_links(index, runs, chained, page) { continue; }
        change(card, layout, insertions, sector, Permit::Links { runs, chained }, Cause::Table, page, compared)?;
    }
    Ok(())
}

fn record(name: &[u8; 11], first: Cluster, size: u32, stamp: Stamp) -> [u8; ENTRY] {
    let (created, modified, cluster) = (stamp.created.0.to_le_bytes(), stamp.modified.0.to_le_bytes(), first.0.to_le_bytes());
    let mut record = [0; ENTRY];
    record[..11].copy_from_slice(name);
    record[11] = stamp.attributes;
    record[13] = if stamp.odd_second { 100 } else { 0 };
    record[14..18].copy_from_slice(&created);
    record[18..20].copy_from_slice(&modified[2..]);
    record[20..22].copy_from_slice(&cluster[2..]);
    record[22..26].copy_from_slice(&modified);
    record[26..28].copy_from_slice(&cluster[..2]);
    record[28..].copy_from_slice(&size.to_le_bytes());
    record
}

const DCIM: &str = "A:/DCIM";

fn chain(card: &mut impl Card, layout: &Layout, insertions: Insertions, first: Cluster) -> Result<Option<Cluster>, SaveError> {
    let found = agreed_chain(card, layout, first).map_err(|error| table_error(card, insertions, error))?;
    let bytes = u64::from(found.clusters) * u64::from(layout.cluster_sectors) * SECTOR as u64;
    Ok((bytes < MAX_FOLDER_BYTES).then_some(found.last))
}

fn resolve(card: &mut impl Card, layout: &Layout, insertions: Insertions, path: &MediaPath, search: &mut NameSearch) -> Result<Cluster, SaveError> {
    let found = Catalog::new(card, *layout, path.drive()).and_then(|mut catalog| catalog.resolve_into(path, search.entry()));
    found.map_err(|error| catalog_error(card, insertions, error))?;
    Ok(search.entry().first_cluster)
}

fn taken(card: &mut impl Card, layout: &Layout, insertions: Insertions, folder: &MediaPath, name: &EntryName, search: &mut NameSearch) -> Result<bool, SaveError> {
    let taken = Catalog::new(card, *layout, folder.drive()).and_then(|mut catalog| catalog.name_taken(folder, name, search));
    taken.map_err(|error| catalog_error(card, insertions, error))
}

/// Checks that both tables lead to the folder and through it, and that it is a folder of `dcim`. A name written after a
/// damaged chain could land in another picture. Returns the folder's last cluster, or `None` if it cannot take another one.
fn own_folder(card: &mut impl Card, layout: &Layout, insertions: Insertions, folder: &MediaPath, dcim: &MediaPath, search: &mut NameSearch) -> Result<Option<Cluster>, SaveError> {
    if layout.kind == FatKind::Fat32 { chain(card, layout, insertions, layout.root)?; }
    let parent = resolve(card, layout, insertions, dcim, search)?;
    chain(card, layout, insertions, parent)?;
    let first = resolve(card, layout, insertions, folder, search)?;
    let last = chain(card, layout, insertions, first)?;
    let start = cluster_sector(layout, first).map_err(|error| catalog_error(card, insertions, error))?;
    let mut dots = [0; 2 * ENTRY];
    card.read_bytes(start, 0, &mut dots).map_err(|_| SaveError::Read)?;
    for (name, entry, points_to) in [(b".          ", &dots[..ENTRY], first), (b"..         ", &dots[ENTRY..], parent)] {
        let high = if layout.kind == FatKind::Fat32 { [entry[20], entry[21]] } else { [0; 2] };
        let cluster = u32::from_le_bytes([entry[26], entry[27], high[0], high[1]]);
        if entry[..11] != *name || cluster != points_to.0 { return Err(SaveError::NeedsCheck); }
    }
    Ok(last)
}

/// A search by name passes over a damaged entry set, which may be the folder that was looked for.
#[inline(never)]
fn missing<T>(card: &mut impl Card, layout: &Layout, insertions: Insertions, error: SaveError, parent: &MediaPath, name: &EntryName, search: &mut NameSearch) -> Result<T, SaveError> {
    if error == SaveError::NoFolder { taken(card, layout, insertions, parent, name, search)?; }
    Err(error)
}

/// The volume's bitmap and the picture folder, with every cluster on the way to it in use.
#[inline(never)]
fn exfat_folder(card: &mut impl Card, layout: &Layout, insertions: Insertions, folder: &MediaPath, dcim: &mut MediaPath, name: &EntryName, search: &mut NameSearch, found: &mut Option<(ExfatAllocation, Folder)>) -> Result<(), SaveError> {
    let checked = |card: &mut _, error| catalog_error(card, insertions, error);
    let bitmap = bitmap_of(card, layout).map_err(|error| checked(card, error))?;
    Folder::root(card, layout, &bitmap).map_err(|error| checked(card, error))?;
    if let Err(error) = resolve(card, layout, insertions, dcim, search) {
        *dcim = MediaPath::root(dcim.drive());
        return missing(card, layout, insertions, error, dcim, name, search);
    }
    Folder::of(card, layout, &bitmap, search.entry()).map_err(|error| checked(card, error))?;
    if let Err(error) = resolve(card, layout, insertions, folder, search) { return missing(card, layout, insertions, error, dcim, name, search); }
    *found = Some((bitmap, Folder::of(card, layout, &bitmap, search.entry()).map_err(|error| checked(card, error))?));
    Ok(())
}

fn shorten(file: &mut Open, runs: &mut [Run; MAX_RUNS], bytes: u64) {
    let mut clusters = bytes.div_ceil(u64::from(file.layout.cluster_sectors) * SECTOR as u64) as u32;
    let mut kept = 0;
    while clusters != 0 {
        runs[kept].count = runs[kept].count.min(clusters);
        clusters -= runs[kept].count;
        kept += 1;
    }
    (file.runs, file.size) = (kept, bytes);
}

fn next_free(card: &mut impl Card, layout: &Layout, insertions: Insertions, free: &mut Free, pages: &mut TablePages) -> Result<Cluster, SaveError> {
    let free = match free {
        Free::Tables(free) => free,
        Free::Bits(_) if !EXFAT => return Err(SaveError::Unsupported),
        Free::Bits(free) => return free.next(card, layout, pages).map_err(|error| catalog_error(card, insertions, error))?.ok_or(SaveError::Full),
    };
    match free.next(card, layout, pages).map_err(|error| table_error(card, insertions, error))? {
        Some(cluster) => Ok(cluster),
        None => Err(free.closed().map_or(SaveError::Full, |error| table_error(card, insertions, error))),
    }
}

/// Writes whole sectors at the picture's byte `at`, as many as lie in one piece on the card, and says how many bytes went.
fn put(file: &mut Open, runs: &mut [Run; MAX_RUNS], card: &mut impl Card, pages: &mut TablePages, compared: &mut Compared, at: u64, bytes: &[u8]) -> Result<usize, SaveError> {
    let cluster_bytes = u64::from(file.layout.cluster_sectors) * SECTOR as u64;
    if at == file.room { take(file, runs, card, pages)?; }
    let run = file.runs - 1;
    let start = file.room - u64::from(runs[run].count) * cluster_bytes;
    let wanted = at + bytes.len() as u64;
    let mut end = file.room;
    while end < wanted {
        take(file, runs, card, pages)?;
        // The new cluster lies elsewhere and is the next call's.
        if file.runs - 1 != run { break; }
        end = file.room;
    }
    let Run { first, count } = runs[run];
    let count_bytes = (end.min(wanted) - at) as usize;
    let sector = cluster_sector(&file.layout, first).map_err(|error| catalog_error(card, file.insertions, error))?;
    let sector = Sector(sector.0 + ((at - start) / SECTOR as u64) as u32);
    let written = Permitted::new(card, &file.layout, Permit::Clusters { first, count }, file.insertions, compared).write(sector, &bytes[..count_bytes]);
    written.map_err(|_| write_error(card, file.insertions))?;
    Ok(count_bytes)
}

/// The next free cluster, for the picture.
fn take(file: &mut Open, runs: &mut [Run; MAX_RUNS], card: &mut impl Card, pages: &mut TablePages) -> Result<(), SaveError> {
    let cluster = next_free(card, &file.layout, file.insertions, &mut file.free, pages)?;
    match file.runs.checked_sub(1).map(|last| &mut runs[last]) {
        Some(run) if run.first.0 + run.count == cluster.0 => run.count += 1,
        _ => {
            *runs.get_mut(file.runs).ok_or(SaveError::Fragmented)? = Run { first: cluster, count: 1 };
            file.runs += 1;
        }
    }
    file.room += u64::from(file.layout.cluster_sectors) * SECTOR as u64;
    Ok(())
}

/// `DSCF0001.RAF` for `DSCF0001 JPG` and the reverse.
struct Name { bytes: [u8; 12], length: usize }
impl Name {
    fn as_str(&self) -> &str { core::str::from_utf8(&self.bytes[..self.length]).unwrap_or("") }
}
fn other_file(padded: &[u8; 11]) -> Option<Name> {
    let extension = match &padded[8..] { b"JPG" => b"RAF", b"RAF" => b"JPG", _ => return None };
    Some(spelled(&padded[..8], extension))
}
fn spelled(stem: &[u8], extension: &[u8]) -> Name {
    let mut name = Name { bytes: [0; 12], length: 0 };
    let dot: &[u8] = if extension[0] == b' ' { b"" } else { b"." };
    for byte in stem.iter().chain(dot).chain(extension).filter(|byte| **byte != b' ') {
        name.bytes[name.length] = *byte;
        name.length += 1;
    }
    name
}

#[cfg(test)]
#[path = "filesystem_writer_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "filesystem_writer_exfat_tests.rs"]
mod exfat_tests;
