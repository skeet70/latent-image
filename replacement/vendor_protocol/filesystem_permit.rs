//! The camera's card for the parts that write FAT volumes. Each write goes through a [`Permit`], which names the only bytes
//! it may change.

use crate::filesystem_catalog::{cluster_sector, EntryLocation, EXFAT};
use crate::filesystem_exfat_save::{chain_links, change_extent, clear_links, pass_end, put_set, set_bits, Extent, Run, Use, SET};
use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, Sector};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::TableEdit;

pub(crate) const SECTOR: usize = 512;
pub type Page = [u8; SECTOR];
pub(crate) const ENTRY: usize = 32;
pub(crate) const ERASED: u8 = 0xe5;
/// An entry's first byte once its name is gone.
pub(crate) fn unnamed(layout: &Layout, first: u8) -> u8 {
    if EXFAT && layout.kind == FatKind::ExFat { first & 0x7f } else { ERASED }
}
/// The free count and the next free cluster in FAT32's information sector.
pub(crate) const HINT: core::ops::Range<usize> = 488..496;

/// How many cards the camera has seen since its start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Insertions(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Cause {
    Folder = 1,
    /// A table or the free count.
    Table = 2,
}

/// Set once a write leaves a sector in an unknown state, and cleared by the next start alone. The screen reads the word.
#[derive(Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct CardStop(u32);
impl CardStop {
    pub const fn new() -> Self {
        Self(0)
    }
    pub fn stopped(&self) -> bool {
        self.0 != 0
    }
    /// The first cause stays.
    pub fn set(&mut self, cause: Cause) {
        if self.0 == 0 {
            self.0 = cause as u32;
        }
    }
}
impl Default for CardStop {
    fn default() -> Self {
        Self::new()
    }
}

pub trait Card: SectorIo {
    fn insertions(&self) -> Insertions;
    fn stop(&mut self) -> &mut CardStop;
}

#[derive(Clone, Copy)]
pub enum Permit<'a> {
    /// The first byte of these entries of the sector, bit 0 for the first entry, to [`unnamed`].
    Names { sector: Sector, entries: u16 },
    /// This entry, in a place that is free.
    Entry { at: EntryLocation, record: &'a [u8; ENTRY] },
    Hint { sector: Sector },
    /// These entries in both tables, from their old values.
    Table(&'a [TableEdit]),
    /// The bits of these clusters in the bitmap, none of which has the new value. `sector` is the bitmap's sector `index`.
    Bits { sector: Sector, index: u32, runs: &'a [Run], to: Use },
    /// The entries of these clusters in exFAT's table: the chain through them, or 0.
    Links { runs: &'a [Run], chained: bool },
    /// This entry set, in three places that are free.
    Set { at: EntryLocation, set: &'a [u8; SET] },
    /// A file's entry or entry set in place of its last one.
    Replace { at: EntryLocation, from: &'a [u8], to: &'a [u8] },
    /// The length and the clusters in the entry set of a folder.
    Extent { at: EntryLocation, extent: Extent },
    /// The entries from here to the end of the sector, all behind the folder's end, to unused ones.
    PassEnd(EntryLocation),
    /// Anything in the sectors of clusters in a row that no file owns.
    Clusters { first: Cluster, count: u32 },
}

fn tables(layout: &Layout) -> u32 {
    if layout.kind == FatKind::ExFat { 1 } else { 2 }
}

impl Permit<'_> {
    /// Turns the sector's content into the only one that may be written.
    pub(crate) fn apply(&self, layout: &Layout, sector: Sector, page: &mut Page) -> bool {
        match *self {
            Self::Names { sector: named, entries } if named == sector => {
                for entry in (0..SECTOR / ENTRY).filter(|entry| entries >> entry & 1 != 0) {
                    page[entry * ENTRY] = unnamed(layout, page[entry * ENTRY]);
                }
                true
            }
            Self::Entry { at, record } if at.sector == sector => {
                let place = &mut page[usize::from(at.offset)..][..ENTRY];
                let free = matches!(place[0], 0 | ERASED);
                place.copy_from_slice(record);
                free
            }
            Self::Hint { sector: named } if named == sector => {
                page[HINT].fill(0xff);
                true
            }
            Self::Table(edits) => {
                let Some(within) = sector.0.checked_sub(layout.fat_start.0).filter(|within| *within < tables(layout) * layout.fat_sectors.0) else { return false };
                edits.iter().all(|edit| edit.apply(layout, within % layout.fat_sectors.0, page))
            }
            Self::Bits { sector: named, index, runs, to } if EXFAT && named == sector => set_bits(index, runs, to, page),
            Self::Links { runs, chained } if EXFAT => {
                let within = sector.0.checked_sub(layout.fat_start.0).filter(|within| *within < tables(layout) * layout.fat_sectors.0);
                if let Some(index) = within { if chained { chain_links(index, runs, page) } else { clear_links(index, runs, page) } }
                within.is_some() && layout.kind == FatKind::ExFat
            }
            Self::Replace { at, from, to } if at.sector == sector && from.len() == to.len() => {
                let Some(place) = page.get_mut(usize::from(at.offset)..usize::from(at.offset) + to.len()) else { return false };
                let same = *place == *from;
                place.copy_from_slice(to);
                same
            }
            Self::Set { at, set } if EXFAT && at.sector == sector => put_set(page, at.offset, set),
            Self::Extent { at, extent } if EXFAT && at.sector == sector => change_extent(page, at.offset, extent),
            Self::PassEnd(at) if EXFAT && at.sector == sector => pass_end(page, at.offset),
            _ => false,
        }
    }

    fn holds_whole(&self, layout: &Layout, first: Sector, bytes: usize) -> bool {
        let Self::Clusters { first: cluster, count } = *self else { return false };
        let Some(last) = count.checked_sub(1).and_then(|more| cluster.0.checked_add(more)) else { return false };
        let sectors = (bytes / SECTOR) as u32;
        cluster_sector(layout, Cluster(last)).is_ok()
            && cluster_sector(layout, cluster).is_ok_and(|start| start <= first && first.0 - start.0 + sectors <= count * u32::from(layout.cluster_sectors))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holds {
    New,
    /// As intended, but the card reported an error and may not keep it.
    NewUnconfirmed,
    Old,
    Other,
    /// The card was taken out.
    Gone,
}

/// A sector before a write, and what the permit makes of it. A small task's stack cannot hold them.
pub struct Compared { old: Page, allowed: Page }
impl Compared {
    pub const fn new() -> Self {
        Self { old: [0; SECTOR], allowed: [0; SECTOR] }
    }
}
impl Default for Compared {
    fn default() -> Self {
        Self::new()
    }
}

/// The volume can start anywhere on a small card, so its own bounds are the limit.
fn in_volume(layout: &Layout, first: Sector, bytes: usize) -> bool {
    let sectors = (bytes / SECTOR) as u64;
    first >= layout.partition && u64::from(first.0) + sectors <= u64::from(layout.partition.0) + u64::from(layout.volume_sectors.0)
}

/// The card under a permit. Each write is flushed. After one the card reported as failed it writes no more.
pub struct Permitted<'a, C> {
    card: &'a mut C,
    layout: &'a Layout,
    permit: Permit<'a>,
    insertions: Insertions,
    pages: &'a mut Compared,
    written: Option<Sector>,
    failed: bool,
}

impl<'a, C: Card> Permitted<'a, C> {
    pub fn new(card: &'a mut C, layout: &'a Layout, permit: Permit<'a>, insertions: Insertions, pages: &'a mut Compared) -> Self {
        Self { card, layout, permit, insertions, pages, written: None, failed: false }
    }

    /// The last sector written, read from the card again. Not for [`Permit::Clusters`].
    pub fn holds(&mut self, page: &mut Page) -> Holds {
        let Some(sector) = self.written else { return if self.card.insertions() == self.insertions { Holds::Old } else { Holds::Gone } };
        let read = self.card.read(sector, page);
        if self.card.insertions() != self.insertions {
            return Holds::Gone;
        }
        if read.is_err() {
            return Holds::Other;
        }
        // A stale chain in exFAT's table can hold the new values already.
        match (*page == self.pages.allowed, self.failed) {
            (true, false) => Holds::New,
            _ if *page == self.pages.old => Holds::Old,
            (true, true) => Holds::NewUnconfirmed,
            (false, _) => Holds::Other,
        }
    }
}

impl<C: Card> SectorIo for Permitted<'_, C> {
    fn sector_bytes(&self) -> u16 {
        self.card.sector_bytes()
    }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.card.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.failed || !in_volume(self.layout, sector, bytes.len()) || self.card.stop().stopped() || self.card.insertions() != self.insertions {
            return Err(FormatError::WriteProtected);
        }
        if !self.permit.holds_whole(self.layout, sector, bytes.len()) {
            let Compared { old, allowed } = &mut *self.pages;
            self.card.read(sector, old)?;
            allowed.copy_from_slice(old);
            let permitted = self.permit.apply(self.layout, sector, allowed) && bytes == *allowed;
            if !permitted && !cfg!(picture_erase_control_permit_open) {
                return Err(FormatError::WriteProtected);
            }
            self.written = Some(sector);
        }
        let result = self.card.write(sector, bytes).and_then(|()| self.card.flush());
        self.failed = result.is_err();
        result
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        self.card.flush()
    }
}

/// Why FAT32's free count still stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CountFault {
    Read,
    /// The sector is as before, or the card may not keep the change.
    NotWritten,
    CardGone,
    /// The card is stopped.
    Damaged,
}

/// Sets FAT32's free count and next free cluster to "unknown" in both information sectors. A place that does not carry the
/// marks of such a sector is left alone.
pub fn forget_free_count(card: &mut impl Card, layout: &Layout, insertions: Insertions, pages: &mut Compared, page: &mut Page) -> Result<(), CountFault> {
    if layout.kind != FatKind::Fat32 {
        return Ok(());
    }
    card.read(layout.partition, page).map_err(|_| CountFault::Read)?;
    let (information, copy) = (u16::from_le_bytes([page[48], page[49]]), u16::from_le_bytes([page[50], page[51]]));
    let reserved = |sector: u16| (sector != 0 && sector != copy && sector < layout.reserved_sectors).then_some(sector);
    let second = information.checked_add(copy).filter(|_| copy != 0);
    for sector in [Some(information), second].into_iter().flatten().filter_map(reserved) {
        let sector = Sector(layout.partition.0 + u32::from(sector));
        card.read(sector, page).map_err(|_| CountFault::Read)?;
        let marked = page[..4] == *b"RRaA" && page[484..488] == *b"rrAa" && page[508..] == [0, 0, 0x55, 0xaa];
        if !marked || page[HINT] == [0xff; 8] {
            continue;
        }
        page[HINT].fill(0xff);
        let mut permitted = Permitted::new(card, layout, Permit::Hint { sector }, insertions, pages);
        // What the sector holds afterwards decides.
        let _ = permitted.write(sector, page);
        match permitted.holds(page) {
            Holds::New => {}
            Holds::Gone => return Err(CountFault::CardGone),
            Holds::NewUnconfirmed | Holds::Old => return Err(CountFault::NotWritten),
            Holds::Other => {
                card.stop().set(Cause::Table);
                return Err(CountFault::Damaged);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "filesystem_permit_tests.rs"]
mod tests;
