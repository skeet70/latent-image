//! Writes one picture to a card. Its name goes on the card last: data, then the chain from its end to its start in both
//! tables, then the finished folder entry. On exFAT the bitmap's bits stand for the chain, which only a picture in pieces
//! has. Until then every cluster it took is free on the card.

use crate::filesystem_catalog::{cluster_sector, next_cluster, Catalog, CatalogError, Drive, EntryLocation, EntryName, FatTimestamp, MediaPath, NameSearch, CLIPS, EXFAT};
use crate::filesystem_exfat_save::{bitmap_of, bitmap_sector, check, holds_links, room, OpenFolders, set, Extent, Folder, FreeBits, OF_BITMAP, OF_TABLE, Room, Run, Times, Use, SET};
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
    /// Further writes are refused after a failed metadata update.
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
    /// In [`Target`].
    ExFat,
}
/// The exFAT folder that takes the next entry set, between the steps of an open or of a new folder. On the stack it would lie
/// below every write.
struct Target { folder: Folder, room: Room, free: Free, fresh: Cluster }

/// What the volume has left, by both tables or by the bitmap.
#[derive(Clone, Copy)]
enum Free { Tables(FreeClusters), Bits(FreeBits) }

/// Too large for a task's stack.
pub struct PictureWriter {
    open: Option<Open>,
    /// The card whose exFAT bitmap was checked against its files.
    checked: Option<Insertions>,
    looked: Looked,
    target: Option<Target>,
    folder: MediaPath,
    dcim: MediaPath,
    wanted: EntryName,
    search: NameSearch,
    folders: OpenFolders,
    work: Work,
}
/// What the writes need, apart from the open file: a write borrows both.
struct Work {
    taken: u32,
    pages: TablePages,
    runs: [Run; MAX_RUNS],
    /// The picture's last `size % SECTOR` bytes.
    tail: Page,
    compared: Compared,
    batch: [TableEdit; BATCH],
    /// The exFAT entry set on its way to the card.
    set: [u8; SET],
}
impl Default for PictureWriter { fn default() -> Self { Self::new() } }

impl PictureWriter {
    pub const fn new() -> Self {
        Self {
            open: None, checked: None, looked: Looked { name: [0; 11], last: None, exfat: None, found: None }, target: None, folder: MediaPath::root(Drive::A), dcim: MediaPath::root(Drive::A), wanted: EntryName::EMPTY, search: NameSearch::new(), folders: OpenFolders::new(),
            work: Work { taken: 0, pages: TablePages::new(), runs: [Run { first: Cluster(0), count: 0 }; MAX_RUNS], tail: [0; SECTOR], compared: Compared::new(), batch: [TableEdit { cluster: Cluster(0), from: 0, value: 0 }; BATCH], set: [0; SET] },
        }
    }

    pub fn is_open(&self) -> bool { self.open.is_some() }

    /// Every call but a close or a release now ends with the same error.
    pub fn has_failed(&self) -> bool { self.open.as_ref().is_some_and(|file| file.failed.is_some()) }

    /// Of the open picture.
    pub fn size(&self) -> Option<u32> { self.open.as_ref().map(|file| file.size as u32) }

    /// Clusters that left the card's free space since the last call.
    pub fn take_count(&mut self) -> u32 { core::mem::take(&mut self.work.taken) }

    /// `insertions` was read before the mount that gave `layout`. `folder` is one of `DCIM` and has to exist. `partner` may exist:
    /// the file of the same picture that was saved before.
    pub fn open(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, folder: &str, name: &str, partner: Option<&str>) -> Result<(), SaveError> {
        self.look(card, insertions, layout, folder, name, partner)?;
        self.begin(card, insertions, layout)
    }

    #[inline(never)]
    fn begin(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout) -> Result<(), SaveError> {
        let name = self.looked.name;
        let (place, pass, free) = match self.looked.found.take().ok_or(SaveError::NotOpen)? {
            Found { place: Place::Fat(Ok(place)), free } => (place, None, free),
            Found { place: Place::Fat(Err(last)), mut free } => (self.work.grow(card, layout, insertions, last.ok_or(SaveError::FolderFull)?, &mut free)?, None, free),
            Found { place: Place::ExFat, .. } => {
                let place = self.grow_exfat(card, layout, insertions)?;
                let Target { room, free, .. } = self.target.take().ok_or(SaveError::NotOpen)?;
                (place, room.pass, free)
            }
        };
        self.open = Some(Open { layout: *layout, insertions, name, place, pass, free, runs: 0, room: 0, size: 0, limit: None, failed: None, clip: None });
        Ok(())
    }

    /// Whether [`Self::open`] would find the name free and room for it in the folder. Writes nothing.
    pub fn check(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, folder: &str, name: &str) -> Result<(), SaveError> {
        self.look(card, insertions, layout, folder, name, None)?;
        self.has_room(card, insertions, layout)
    }

    #[inline(never)]
    fn has_room(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout) -> Result<(), SaveError> {
        let mut found = self.looked.found.take().ok_or(SaveError::NotOpen)?;
        match found.place {
            Place::Fat(Ok(_)) => return Ok(()),
            Place::Fat(Err(last)) => match entry_in_both(card, layout, last.ok_or(SaveError::FolderFull)?, &mut self.work.pages) {
                Err(TableError::CopiesDiffer) => return Err(SaveError::FolderFull),
                end => { end.map_err(|error| table_error(card, insertions, error))?; }
            },
            Place::ExFat if !EXFAT => return Err(SaveError::Unsupported),
            Place::ExFat => {
                let Self { target: Some(target), work: Work { tail, pages, .. }, .. } = self else { return Err(SaveError::NotOpen) };
                if target.room.at.is_some() { return Ok(()); }
                if !target.folder.can_grow(card, tail).map_err(|error| catalog_error(card, insertions, error))? { return Err(SaveError::FolderFull); }
                return next_free(card, layout, insertions, &mut target.free, pages).map(|_| ());
            }
        }
        next_free(card, layout, insertions, &mut found.free, &mut self.work.pages).map(|_| ())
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
        self.start_look(card, insertions, layout, folder, name)?;
        let Self { folder: path, dcim, wanted, search, looked, .. } = self;
        if EXFAT && layout.kind == FatKind::ExFat { exfat_folder(card, layout, insertions, path, dcim, wanted, search, &mut looked.exfat)?; } else { looked.last = own_folder(card, layout, insertions, path, dcim, search)?; }
        self.look_for_names(card, layout, insertions, partner)?;
        self.check_found_bitmap(card, layout, insertions)?;
        self.find_place(card, insertions, layout)
    }

    #[inline(never)]
    fn start_look(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, folder: &str, name: &str) -> Result<(), SaveError> {
        self.admit(card, insertions, layout)?;
        // An open that was refused leaves what it had found.
        (self.looked.exfat, self.looked.found, self.target) = (None, None, None);
        self.folder.set(folder).map_err(|error| catalog_error(card, insertions, error))?;
        self.dcim.set(DCIM).map_err(|error| catalog_error(card, insertions, error))?;
        self.wanted.set(name).map_err(|error| catalog_error(card, insertions, error))?;
        self.looked.name = self.wanted.plain_short().ok_or(SaveError::Unsupported)?;
        Ok(())
    }

    /// Neither the name nor the picture's other file may exist, except for `partner`.
    #[inline(never)]
    fn look_for_names(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, partner: Option<&str>) -> Result<(), SaveError> {
        if taken(card, layout, insertions, &self.folder, &self.wanted, &mut self.search)? { return Err(SaveError::NameTaken); }
        if !self.set_other_file(partner).map_err(|error| catalog_error(card, insertions, error))? { return Ok(()); }
        if taken(card, layout, insertions, &self.folder, &self.wanted, &mut self.search)? { Err(SaveError::NameTaken) } else { Ok(()) }
    }

    #[inline(never)]
    fn set_other_file(&mut self, partner: Option<&str>) -> Result<bool, CatalogError> {
        let Some(other) = other_file(&self.looked.name).filter(|other| partner != Some(other.as_str())) else { return Ok(false) };
        self.wanted.set(other.as_str())?;
        Ok(true)
    }

    #[inline(never)]
    fn check_found_bitmap(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        match self.looked.exfat.filter(|_| EXFAT) {
            Some((bitmap, _)) => self.check_bitmap(card, layout, insertions, bitmap),
            None => Ok(()),
        }
    }

    #[inline(never)]
    fn find_place(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout) -> Result<(), SaveError> {
        if let Some((bitmap, folder)) = self.looked.exfat.take().filter(|_| EXFAT) {
            self.take_target(card, layout, insertions, bitmap, folder)?;
            self.find_room(card, layout, insertions)?;
            self.looked.found = Some(Found { place: Place::ExFat, free: Free::Tables(FreeClusters::new()) });
            return Ok(());
        }
        self.find_place_in_fat(card, layout, insertions)
    }

    /// In `self.folder`, which ends at `looked.last`.
    fn find_place_in_fat(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { folder: path, search, .. } = self;
        let place = Catalog::new(card, layout, path.drive()).and_then(|mut catalog| catalog.free_entry(path, search));
        let place = place.map_err(|error| catalog_error(card, insertions, error))?;
        self.looked.found = Some(Found { place: Place::Fat(place.ok_or(self.looked.last)), free: Free::Tables(FreeClusters::new()) });
        Ok(())
    }

    /// Makes the picture folder, and `DCIM` before it on a card that has none.
    pub fn create_folder(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, name: &str, now: FatTimestamp) -> Result<(), SaveError> {
        self.admit(card, insertions, layout)?;
        self.dcim.set(DCIM).map_err(|error| catalog_error(card, insertions, error))?;
        self.wanted.set(name).map_err(|error| catalog_error(card, insertions, error))?;
        let short = self.wanted.plain_short().ok_or(SaveError::Unsupported)?;
        if EXFAT && layout.kind == FatKind::ExFat { return self.create_exfat_folder(card, insertions, layout, &short, now); }
        self.create_fat_folder(card, insertions, layout, &short, now)
    }

    #[inline(never)]
    fn create_fat_folder(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, name: &[u8; 11], now: FatTimestamp) -> Result<(), SaveError> {
        if layout.kind == FatKind::Fat32 { chain(card, layout, insertions, layout.root)?; }
        let dcim = match resolve(card, layout, insertions, &self.dcim, &mut self.search) {
            Err(SaveError::NoFolder) => self.add_folder(card, layout, insertions, None, b"DCIM       ", now)?,
            found => found?,
        };
        self.folder = self.dcim;
        self.add_folder(card, layout, insertions, Some(dcim), name, now).map(|_| ())
    }

    /// `parent` is `self.folder`, or the root for `None`. In steps, because the search needs the stack.
    #[inline(always)]
    fn add_folder(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, parent: Option<Cluster>, name: &[u8; 11], now: FatTimestamp) -> Result<Cluster, SaveError> {
        if parent.is_none() { self.folder = MediaPath::root(self.dcim.drive()); }
        self.find_fat_place(card, layout, insertions, parent)?;
        let (place, cluster) = self.take_fat_place(card, layout, insertions)?;
        self.write_folder(card, layout, insertions, place, cluster, parent, name, now)?;
        Ok(cluster)
    }

    #[inline(never)]
    fn find_fat_place(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, parent: Option<Cluster>) -> Result<(), SaveError> {
        self.looked.last = match parent.or((layout.kind == FatKind::Fat32).then_some(layout.root)) {
            Some(first) => chain(card, layout, insertions, first)?,
            None => None,
        };
        if parent.is_some() && taken(card, layout, insertions, &self.folder, &self.wanted, &mut self.search)? { return Err(SaveError::NameTaken); }
        self.find_place_in_fat(card, layout, insertions)
    }

    #[inline(never)]
    fn take_fat_place(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(EntryLocation, Cluster), SaveError> {
        let Some(Found { place: Place::Fat(place), free }) = &mut self.looked.found else { return Err(SaveError::NotOpen) };
        let place = match *place {
            Ok(place) => place,
            Err(last) => self.work.grow(card, layout, insertions, last.ok_or(SaveError::FolderFull)?, free)?,
        };
        Ok((place, next_free(card, layout, insertions, free, &mut self.work.pages)?))
    }

    #[inline(never)]
    fn write_folder(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, place: EntryLocation, cluster: Cluster, parent: Option<Cluster>, name: &[u8; 11], now: FatTimestamp) -> Result<(), SaveError> {
        let stamp = Stamp { attributes: FOLDER, ..now.into() };
        let dots = [record(b".          ", cluster, 0, stamp), record(b"..         ", parent.unwrap_or(Cluster(0)), 0, stamp)];
        self.work.fill(card, layout, insertions, cluster, &dots)?;
        self.work.edit(card, layout, insertions, &[TableEdit { cluster, from: 0, value: end_of_chain(layout) }])?;
        self.work.publish(card, layout, insertions, place, &record(name, cluster, 0, stamp))?;
        let _ = forget_free_count(card, layout, insertions, &mut self.work.compared, &mut self.work.tail);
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
        let file = self.open.as_mut().ok_or(SaveError::NotOpen)?;
        self.work.append_to(card, file, input)
    }

    /// Keeps at most the first `bytes`.
    pub fn cut(&mut self, bytes: u32) -> Result<(), SaveError> {
        self.open.as_mut().ok_or(SaveError::NotOpen)?.limit = Some(bytes);
        Ok(())
    }

    /// Finishes the picture. The writer is free afterwards, whatever the result.
    pub fn close(&mut self, card: &mut impl Card, stamp: impl Into<Stamp>) -> Result<(), SaveError> {
        let result = match &mut self.open {
            Some(file) => self.work.close(card, file, stamp.into()),
            None => Err(SaveError::NotOpen),
        };
        self.open = None;
        result
    }

    /// Gives the picture up. Its clusters were never taken in the tables.
    pub fn release(&mut self) { self.open = None; }
}

impl Work {
    /// Adds an empty cluster to a folder that ends in `last`.
    fn grow(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, last: Cluster, free: &mut Free) -> Result<EntryLocation, SaveError> {
        let (end, cluster, first) = self.fill_next(card, layout, insertions, last, free)?;
        self.change_link(card, layout, insertions, cluster, 0, end_of_chain(layout))?;
        self.change_link(card, layout, insertions, last, end, cluster.0)?;
        Ok(EntryLocation { sector: first, offset: 0 })
    }

    /// Clears the next free cluster. Returns what the tables hold for `last`, the cluster and its first sector.
    #[inline(never)]
    fn fill_next(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, last: Cluster, free: &mut Free) -> Result<(u32, Cluster, Sector), SaveError> {
        let end = match entry_in_both(card, layout, last, &mut self.pages) {
            Err(TableError::CopiesDiffer) => return Err(SaveError::FolderFull),
            end => end.map_err(|error| table_error(card, insertions, error))?,
        };
        let cluster = next_free(card, layout, insertions, free, &mut self.pages)?;
        Ok((end, cluster, self.fill(card, layout, insertions, cluster, &[])?))
    }

    #[inline(never)]
    fn change_link(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, cluster: Cluster, from: u32, value: u32) -> Result<(), SaveError> {
        self.edit(card, layout, insertions, &[TableEdit { cluster, from, value }])
    }

    #[inline(never)]
    fn close(&mut self, card: &mut impl Card, file: &mut Open, stamp: Stamp) -> Result<(), SaveError> {
        if let Some(error) = file.failed { return Err(error); }
        if card.stop().stopped() { return Err(SaveError::Stopped); }
        let held = (file.size % SECTOR as u64) as usize;
        if held != 0 {
            let last = file.size - held as u64;
            self.tail[held..].fill(0);
            put(file, &mut self.runs, card, &mut self.pages, &mut self.compared, last, &self.tail)?;
        }
        if let Some(limit) = file.limit.map(u64::from).filter(|limit| *limit < file.size) { shorten(file, &mut self.runs, limit); }
        let first = if file.runs == 0 { Cluster(0) } else { self.runs[0].first };
        if EXFAT && file.layout.kind == FatKind::ExFat { return self.close_exfat(card, file, first, stamp); }
        let record = record(&file.name, first, file.size as u32, stamp);
        #[cfg(test)]
        if control() == Control::NameFirst { self.publish(card, &file.layout, file.insertions, file.place, &record)?; return self.link(card, file); }
        self.link(card, file)?;
        self.publish(card, &file.layout, file.insertions, file.place, &record)?;
        // The picture is safe already. A damaged count stops the card for the next one.
        let _ = forget_free_count(card, &file.layout, file.insertions, &mut self.compared, &mut self.tail);
        Ok(())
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

    fn edit(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, edits: &[TableEdit]) -> Result<(), SaveError> {
        let mut permitted = Permitted::new(card, layout, Permit::Table(edits), insertions, &mut self.compared);
        edit_tables(&mut permitted, layout, edits, &mut self.pages).map_err(|error| table_error(card, insertions, error))?;
        self.taken += edits.iter().filter(|edit| edit.from == 0).count() as u32;
        Ok(())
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
        if card.read(place.sector, page).is_err() {
            let error = read_error(card, insertions);
            if error == SaveError::Read { card.stop().set(Cause::Folder); }
            return Err(error);
        }
        page[usize::from(place.offset)..][..ENTRY].copy_from_slice(record);
        let mut permitted = Permitted::new(card, layout, Permit::Entry { at: place, record }, insertions, &mut self.compared);
        // What the sector holds afterwards decides.
        let reported = permitted.write(place.sector, page);
        #[cfg(test)]
        if control() == Control::NameUnread && reported.is_ok() { return Ok(()); }
        let _ = reported;
        match permitted.holds(page) {
            Holds::New => Ok(()),
            Holds::Gone => Err(SaveError::CardChanged),
            Holds::NewUnconfirmed | Holds::Old | Holds::Other => {
                card.stop().set(Cause::Folder);
                Err(SaveError::Write)
            }
        }
    }
}

impl PictureWriter {

    /// Once for each card that is put in.
    fn check_bitmap(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: ExfatAllocation) -> Result<(), SaveError> {
        if self.checked == Some(insertions) { return Ok(()); }
        if !check(card, layout, bitmap, &mut self.work.pages, &mut self.folders).map_err(|error| catalog_error(card, insertions, error))? { return Err(SaveError::NeedsCheck); }
        self.checked = Some(insertions);
        Ok(())
    }

    #[inline(never)]
    fn free_bits(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: ExfatAllocation) -> Result<Free, SaveError> {
        let wanted = ROOM_BYTES.div_ceil(u32::from(layout.cluster_sectors) * SECTOR as u32);
        FreeBits::new(card, layout, bitmap, wanted, &mut self.work.pages).map(Free::Bits).map_err(|error| catalog_error(card, insertions, error))
    }

    /// The folder's place for the set: where `room` says, or in a cluster more.
    fn grow_exfat(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<EntryLocation, SaveError> {
        if !EXFAT { return Err(SaveError::Unsupported); }
        let Some(target) = &self.target else { return Err(SaveError::NotOpen) };
        if let Some(at) = target.room.at { return Ok(at); }
        if self.find_growth(card, layout, insertions)? {
            self.clear_fresh(card, layout, insertions)?;
            self.take_fresh(card, layout, insertions)?;
            self.chain_fresh(card, layout, insertions)?;
        }
        self.lengthen(card, layout, insertions)
    }

    /// Whether the cluster was free until now. A cut can have left one behind the folder's length.
    #[inline(never)]
    fn find_growth(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<bool, SaveError> {
        let Self { target: Some(target), work: Work { tail, pages, .. }, .. } = self else { return Err(SaveError::NotOpen) };
        if !target.folder.can_grow(card, tail).map_err(|error| catalog_error(card, insertions, error))? { return Err(SaveError::FolderFull); }
        target.fresh = match target.folder.beyond {
            Some(cluster) => cluster,
            None => next_free(card, layout, insertions, &mut target.free, pages)?,
        };
        Ok(target.folder.beyond.is_none())
    }

    #[inline(never)]
    fn take_fresh(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { target: Some(Target { free: Free::Bits(bits), fresh, .. }), work: Work { tail, compared, .. }, .. } = self else { return Err(SaveError::NotOpen) };
        mark_clusters(card, layout, insertions, &bits.bitmap(), &[Run { first: *fresh, count: 1 }], Use::Taken, tail, compared)?;
        self.work.taken += 1;
        Ok(())
    }

    #[inline(never)]
    fn chain_fresh(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { target: Some(Target { folder, fresh, .. }), work: Work { tail, pages, compared, .. }, .. } = self else { return Err(SaveError::NotOpen) };
        let joined = [folder.run(), Run { first: *fresh, count: 1 }];
        if !folder.chained { return write_links(card, layout, insertions, &joined, true, tail, compared); }
        write_links(card, layout, insertions, &joined[1..], true, tail, compared)?;
        let (last, next) = (folder.last, *fresh);
        let from = entry_in_both(card, layout, last, pages).map_err(|error| table_error(card, insertions, error))?;
        self.work.edit(card, layout, insertions, &[TableEdit { cluster: last, from, value: next.0 }])
    }

    /// The folder's own entry set gets the new length.
    #[inline(never)]
    fn lengthen(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<EntryLocation, SaveError> {
        let Some(Target { folder, fresh, .. }) = &self.target else { return Err(SaveError::NotOpen) };
        let first = cluster_sector(layout, *fresh).map_err(|error| catalog_error(card, insertions, error))?;
        if let Some((at, extent)) = folder.grown(layout) { self.work.change(card, layout, insertions, at.sector, Permit::Extent { at, extent }, Cause::Folder)?; }
        Ok(EntryLocation { sector: first, offset: 0 })
    }

    #[inline(never)]
    fn take_target(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, bitmap: ExfatAllocation, folder: Folder) -> Result<(), SaveError> {
        let free = self.free_bits(card, layout, insertions, bitmap)?;
        self.target = Some(Target { folder, room: Room { at: None, pass: None }, free, fresh: Cluster(0) });
        Ok(())
    }

    fn find_room(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { target: Some(target), work: Work { tail, .. }, .. } = self else { return Err(SaveError::NotOpen) };
        target.room = room(card, layout, &target.folder, tail).map_err(|error| catalog_error(card, insertions, error))?;
        Ok(())
    }

    fn clear_fresh(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Some(fresh) = self.target.as_ref().map(|target| target.fresh) else { return Err(SaveError::NotOpen) };
        self.work.clear(card, layout, insertions, fresh)
    }

    #[inline(never)]
    fn create_exfat_folder(&mut self, card: &mut impl Card, insertions: Insertions, layout: &Layout, name: &[u8; 11], now: FatTimestamp) -> Result<(), SaveError> {
        self.start_at_root(card, layout, insertions)?;
        self.check_target_bitmap(card, layout, insertions)?;
        if !self.find_dcim(card, layout, insertions)? { self.add_exfat_folder(card, layout, insertions, b"DCIM       ", now)?; }
        if taken(card, layout, insertions, &self.dcim, &self.wanted, &mut self.search)? { return Err(SaveError::NameTaken); }
        self.add_exfat_folder(card, layout, insertions, name, now)
    }

    #[inline(never)]
    fn start_at_root(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let bitmap = bitmap_of(card, layout).map_err(|error| catalog_error(card, insertions, error))?;
        let root = Folder::root(card, layout, &bitmap).map_err(|error| catalog_error(card, insertions, error))?;
        self.take_target(card, layout, insertions, bitmap, root)
    }

    #[inline(never)]
    fn check_target_bitmap(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Some(Target { free: Free::Bits(bits), .. }) = &self.target else { return Err(SaveError::NotOpen) };
        self.check_bitmap(card, layout, insertions, bits.bitmap())
    }

    /// Goes from the root to `DCIM`, if there is one.
    #[inline(never)]
    fn find_dcim(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<bool, SaveError> {
        match resolve(card, layout, insertions, &self.dcim, &mut self.search) {
            Err(SaveError::NoFolder) => {
                self.folder = MediaPath::root(self.dcim.drive());
                taken(card, layout, insertions, &self.folder, &self.wanted, &mut self.search)?;
                return Ok(false);
            }
            found => found?,
        };
        self.enter_dcim(card, layout, insertions)?;
        Ok(true)
    }

    #[inline(never)]
    fn enter_dcim(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { target: Some(Target { folder, free: Free::Bits(bits), .. }), search, .. } = self else { return Err(SaveError::NotOpen) };
        *folder = Folder::of(card, layout, &bits.bitmap(), search.entry()).map_err(|error| catalog_error(card, insertions, error))?;
        Ok(())
    }

    /// Adds a folder to the target, which then is the new one.
    #[inline(never)]
    fn add_exfat_folder(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, name: &[u8; 11], now: FatTimestamp) -> Result<(), SaveError> {
        self.find_room(card, layout, insertions)?;
        let at = self.grow_exfat(card, layout, insertions)?;
        self.find_cluster(card, layout, insertions)?;
        self.clear_fresh(card, layout, insertions)?;
        self.end_fresh(card, layout, insertions)?;
        self.take_fresh(card, layout, insertions)?;
        self.publish_folder(card, layout, insertions, at, name, now)
    }

    #[inline(never)]
    fn find_cluster(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { target: Some(target), work: Work { pages, .. }, .. } = self else { return Err(SaveError::NotOpen) };
        target.fresh = next_free(card, layout, insertions, &mut target.free, pages)?;
        Ok(())
    }

    /// The new folder's chain ends with its one cluster.
    #[inline(never)]
    fn end_fresh(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions) -> Result<(), SaveError> {
        let Self { target: Some(target), work: Work { tail, compared, .. }, .. } = self else { return Err(SaveError::NotOpen) };
        write_links(card, layout, insertions, &[Run { first: target.fresh, count: 1 }], true, tail, compared)
    }

    #[inline(never)]
    fn publish_folder(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, at: EntryLocation, name: &[u8; 11], now: FatTimestamp) -> Result<(), SaveError> {
        let Some(Target { room, fresh, .. }) = &self.target else { return Err(SaveError::NotOpen) };
        let (pass, fresh) = (room.pass, *fresh);
        let extent = Extent { first: fresh, bytes: u64::from(layout.cluster_sectors) * SECTOR as u64, chained: true };
        self.work.publish_set(card, layout, insertions, at, pass, name, extent, Stamp { attributes: FOLDER, ..now.into() })?;
        if let Some(target) = &mut self.target { target.folder = Folder::new(fresh, at); }
        Ok(())
    }
}

impl Work {
    /// Changes one sector as `permit` allows, and nothing else in it.
    fn change(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, sector: Sector, permit: Permit<'_>, cause: Cause) -> Result<(), SaveError> {
        change(card, layout, insertions, sector, permit, cause, &mut self.tail, &mut self.compared)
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
    fn publish_set(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, at: EntryLocation, pass: Option<EntryLocation>, name: &[u8; 11], extent: Extent, stamp: Stamp) -> Result<(), SaveError> {
        file_set(name, extent, stamp, &mut self.set);
        self.put_new_set(card, layout, insertions, at, pass)
    }

    /// Of `self.set`.
    fn put_new_set(&mut self, card: &mut impl Card, layout: &Layout, insertions: Insertions, at: EntryLocation, pass: Option<EntryLocation>) -> Result<(), SaveError> {
        if let Some(end) = pass { self.change(card, layout, insertions, end.sector, Permit::PassEnd(end), Cause::Folder)?; }
        change(card, layout, insertions, at.sector, Permit::Set { at, set: &self.set }, Cause::Folder, &mut self.tail, &mut self.compared)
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

fn file_set(name: &[u8; 11], extent: Extent, stamp: Stamp, to: &mut [u8; SET]) {
    let times = Times { created: stamp.created.0, created_hundredths: if stamp.odd_second { 100 } else { 0 }, modified: stamp.modified.0, modified_hundredths: 0 };
    set(spelled(&name[..8], &name[8..]).as_str(), stamp.attributes, extent, times, to);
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
    for (piece, run) in runs.iter().enumerate() {
        for index in OF_BITMAP.of(run) {
            if OF_BITMAP.before(runs, piece, index) { continue; }
            let sector = bitmap_sector(card, layout, bitmap, index).map_err(|error| catalog_error(card, insertions, error))?;
            change(card, layout, insertions, sector, Permit::Bits { sector, index, runs, to }, Cause::Table, page, compared)?;
        }
    }
    Ok(())
}
/// A sector that holds the entries already is not written: exFAT's table has no second copy.
fn write_links(card: &mut impl Card, layout: &Layout, insertions: Insertions, runs: &[Run], chained: bool, page: &mut Page, compared: &mut Compared) -> Result<(), SaveError> {
    for (piece, run) in runs.iter().enumerate() {
        for index in OF_TABLE.of(run) {
            if OF_TABLE.before(runs, piece, index) { continue; }
            let sector = Sector(layout.fat_start.0 + index);
            if card.read(sector, page).is_err() { return Err(read_error(card, insertions)); }
            if holds_links(index, runs, chained, page) { continue; }
            change(card, layout, insertions, sector, Permit::Links { runs, chained }, Cause::Table, page, compared)?;
        }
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
    let found = Catalog::new(card, layout, path.drive()).and_then(|mut catalog| catalog.resolve_with(path, search));
    found.map_err(|error| catalog_error(card, insertions, error))?;
    Ok(search.entry().first_cluster)
}

fn taken(card: &mut impl Card, layout: &Layout, insertions: Insertions, folder: &MediaPath, name: &EntryName, search: &mut NameSearch) -> Result<bool, SaveError> {
    let taken = Catalog::new(card, layout, folder.drive()).and_then(|mut catalog| catalog.name_taken(folder, name, search));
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
    check_dots(card, layout, insertions, first, parent)?;
    Ok(last)
}

/// The first two entries of a folder name itself and its parent.
#[inline(never)]
fn check_dots(card: &mut impl Card, layout: &Layout, insertions: Insertions, first: Cluster, parent: Cluster) -> Result<(), SaveError> {
    let start = cluster_sector(layout, first).map_err(|error| catalog_error(card, insertions, error))?;
    let mut dots = [0; 2 * ENTRY];
    card.read_bytes(start, 0, &mut dots).map_err(|_| SaveError::Read)?;
    for (name, entry, points_to) in [(b".          ", &dots[..ENTRY], first), (b"..         ", &dots[ENTRY..], parent)] {
        let high = if layout.kind == FatKind::Fat32 { [entry[20], entry[21]] } else { [0; 2] };
        let cluster = u32::from_le_bytes([entry[26], entry[27], high[0], high[1]]);
        if entry[..11] != *name || cluster != points_to.0 { return Err(SaveError::NeedsCheck); }
    }
    Ok(())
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
    walk_root(card, layout, &bitmap).map_err(|error| checked(card, error))?;
    if let Err(error) = resolve(card, layout, insertions, dcim, search) {
        *dcim = MediaPath::root(dcim.drive());
        return missing(card, layout, insertions, error, dcim, name, search);
    }
    enter(card, layout, &bitmap, search, found).map_err(|error| checked(card, error))?;
    if let Err(error) = resolve(card, layout, insertions, folder, search) { return missing(card, layout, insertions, error, dcim, name, search); }
    enter(card, layout, &bitmap, search, found).map_err(|error| checked(card, error))
}

#[inline(never)]
fn walk_root(card: &mut impl Card, layout: &Layout, bitmap: &ExfatAllocation) -> Result<(), CatalogError> { Folder::root(card, layout, bitmap).map(|_| ()) }

/// The folder that the search has found.
#[inline(never)]
fn enter(card: &mut impl Card, layout: &Layout, bitmap: &ExfatAllocation, search: &mut NameSearch, found: &mut Option<(ExfatAllocation, Folder)>) -> Result<(), CatalogError> {
    *found = Some((*bitmap, Folder::of(card, layout, bitmap, search.entry())?));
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
