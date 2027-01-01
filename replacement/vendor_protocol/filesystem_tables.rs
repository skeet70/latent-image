//! Writes to the file allocation tables. A sector whose two copies differ is damaged or half written, and one of the copies
//! may be the last good one, so nothing here writes to it.

use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, Sector};
use crate::filesystem_sector::{write_checked, SectorIo, WriteFault};
pub use crate::filesystem_sector::Holds;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableEdit { pub cluster: Cluster, pub from: u32, pub value: u32 }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableCopy { First, Second }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableError {
    /// Nothing was written.
    CopiesDiffer,
    /// The copy could not be read, or table 2 reads differently than before table 1 was written. That copy was not written.
    Read(TableCopy),
    /// See [`WriteFault`].
    Write { copy: TableCopy, reported: bool, holds: Holds },
    /// A cluster outside the volume, or edits that start in different sectors.
    InvalidCluster,
    /// An entry no longer holds the value it is to be changed from. Nothing was written.
    Changed,
}

/// Cards have sectors of 512 bytes, and the camera's memory is short.
const LARGEST_SECTOR: usize = if cfg!(card_writer) { 512 } else { 2048 };
/// Three sectors of the largest size.
#[repr(C, align(32))]
pub struct TablePages {
    pages: [[u8; LARGEST_SECTOR]; 3],
    /// Counts what was loaded.
    loads: u32,
}
impl TablePages {
    pub const fn new() -> Self { Self { pages: [[0; LARGEST_SECTOR]; 3], loads: 0 } }
    pub(crate) fn loads(&self) -> u32 { self.loads }
    /// The sector in `slot`, read only if `held` names another one there.
    pub(crate) fn cached(&mut self, io: &mut impl SectorIo, slot: usize, sector: Sector, held: &mut [Option<Sector>; 3]) -> Result<&[u8], FormatError> {
        if held[slot] != Some(sector) {
            held[slot] = None;
            self.loads = self.loads.wrapping_add(1);
            io.read(sector, &mut self.pages[slot][..512])?;
            held[slot] = Some(sector);
        }
        Ok(&self.pages[slot][..512])
    }
    /// Whole sectors of zeros.
    pub(crate) fn zeros(&mut self) -> &[u8] {
        self.loads = self.loads.wrapping_add(1);
        self.pages.as_flattened_mut().fill(0);
        self.pages.as_flattened()
    }
    pub(crate) fn first(&self) -> &[u8] { &self.pages[0][..512] }
    pub(crate) fn load(&mut self, io: &mut impl SectorIo, sector: Sector) -> Result<(), FormatError> {
        self.loads = self.loads.wrapping_add(1);
        io.read(sector, &mut self.pages[0][..512])
    }
}
impl Default for TablePages { fn default() -> Self { Self::new() } }

/// The bits of entry 1 that say whether a computer removed the card cleanly: byte and mask. Some computers keep them in
/// table 1 alone.
fn clean_marks(layout: &Layout, page: u32) -> Option<(usize, u8)> {
    match layout.kind {
        FatKind::Fat16 if page == 0 => Some((3, 0xc0)),
        FatKind::Fat32 if page == 0 => Some((7, 0x0c)),
        _ => None,
    }
}
/// Whether two copies of a table sector say the same about every cluster.
fn agree(layout: &Layout, page: u32, one: &[u8], other: &[u8]) -> bool {
    match clean_marks(layout, page) {
        Some((at, marks)) => one[..at] == other[..at] && (one[at] ^ other[at]) & !marks == 0 && one[at + 1..] == other[at + 1..],
        None => one == other,
    }
}

/// An entry's bytes in the table and the bits of them that belong to it.
#[derive(Clone, Copy)]
struct Place { at: u64, width: usize, shift: u32, mask: u32 }
impl Place {
    fn of(layout: &Layout, cluster: Cluster) -> Result<Self, TableError> {
        if cluster.0 < 2 || cluster.0 - 2 >= layout.clusters { return Err(TableError::InvalidCluster); }
        let number = u64::from(cluster.0);
        let place = match layout.kind {
            FatKind::Fat12 => Self { at: number * 3 / 2, width: 2, shift: (cluster.0 & 1) * 4, mask: 0xfff },
            FatKind::Fat16 => Self { at: number * 2, width: 2, shift: 0, mask: 0xffff },
            FatKind::Fat32 => Self { at: number * 4, width: 4, shift: 0, mask: 0x0fff_ffff },
            FatKind::ExFat => Self { at: number * 4, width: 4, shift: 0, mask: u32::MAX },
        };
        if place.last_page(layout) >= layout.fat_sectors.0 { return Err(TableError::InvalidCluster); }
        Ok(place)
    }
    fn page(self, layout: &Layout) -> u32 { (self.at / u64::from(layout.sector_bytes)) as u32 }
    /// Differs from [`Self::page`] only on FAT12.
    fn last_page(self, layout: &Layout) -> u32 { ((self.at + self.width as u64 - 1) / u64::from(layout.sector_bytes)) as u32 }
    /// The entry's bytes that lie in `page`: index in the entry and in the page.
    fn within(self, layout: &Layout, page: u32) -> impl Iterator<Item = (usize, usize)> {
        let bytes = u64::from(layout.sector_bytes);
        (0..self.width).filter_map(move |index| {
            let at = self.at + index as u64;
            (at / bytes == u64::from(page)).then_some((index, (at % bytes) as usize))
        })
    }
    /// Whether the entry's bytes in `page` are those of `value`.
    fn has(self, layout: &Layout, page: u32, bytes: &[u8], value: u32) -> bool {
        let (mask, value) = ((self.mask << self.shift).to_le_bytes(), ((value & self.mask) << self.shift).to_le_bytes());
        self.within(layout, page).all(|(index, at)| bytes[at] & mask[index] == value[index])
    }
    fn put(self, layout: &Layout, page: u32, bytes: &mut [u8], value: u32) {
        let (mask, value) = ((self.mask << self.shift).to_le_bytes(), ((value & self.mask) << self.shift).to_le_bytes());
        for (index, at) in self.within(layout, page) { bytes[at] = bytes[at] & !mask[index] | value[index]; }
    }
}

fn copies(layout: &Layout) -> &'static [TableCopy] {
    if layout.kind == FatKind::ExFat { &[TableCopy::First] } else { &[TableCopy::First, TableCopy::Second] }
}
fn sector(layout: &Layout, copy: TableCopy, page: u32) -> Sector {
    Sector(layout.fat_start.0 + page + if copy == TableCopy::Second { layout.fat_sectors.0 } else { 0 })
}

/// Reads `page` of table 1 into the first of `pages` and compares it with table 2.
pub(crate) fn read_equal(io: &mut impl SectorIo, layout: &Layout, page: u32, pages: &mut TablePages) -> Result<(), TableError> {
    pages.loads = pages.loads.wrapping_add(1);
    let [one, other, _] = &mut pages.pages;
    let (one, other) = (&mut one[..usize::from(layout.sector_bytes)], &mut other[..usize::from(layout.sector_bytes)]);
    io.read(sector(layout, TableCopy::First, page), one).map_err(|_| TableError::Read(TableCopy::First))?;
    if layout.kind == FatKind::ExFat { return Ok(()); }
    #[cfg(test)]
    if tests::control() == tests::Control::TableOneOnly { return Ok(()); }
    io.read(sector(layout, TableCopy::Second, page), other).map_err(|_| TableError::Read(TableCopy::Second))?;
    if agree(layout, page, one, other) { Ok(()) } else { Err(TableError::CopiesDiffer) }
}

/// The entry, if the table sectors that hold it are equal in both copies.
pub fn entry_in_both(io: &mut impl SectorIo, layout: &Layout, cluster: Cluster, pages: &mut TablePages) -> Result<u32, TableError> {
    let place = Place::of(layout, cluster)?;
    let mut encoded = [0; 4];
    for page in place.page(layout)..=place.last_page(layout) {
        read_equal(io, layout, page, pages)?;
        for (index, at) in place.within(layout, page) { encoded[index] = pages.pages[0][at]; }
    }
    Ok(u32::from_le_bytes(encoded) >> place.shift & place.mask)
}

/// The entry, if both copies hold the same. The rest of the sector may differ.
fn agreed_entry(io: &mut impl SectorIo, layout: &Layout, cluster: Cluster) -> Result<u32, TableError> {
    let place = Place::of(layout, cluster)?;
    let mut value = None;
    for &copy in copies(layout) {
        let mut encoded = [0; 4];
        for page in place.page(layout)..=place.last_page(layout) {
            let mut bytes = place.within(layout, page);
            let Some((index, at)) = bytes.next() else { continue };
            let end = index + 1 + bytes.count();
            io.read_bytes(sector(layout, copy, page), at, &mut encoded[index..end]).map_err(|_| TableError::Read(copy))?;
        }
        let entry = u32::from_le_bytes(encoded) >> place.shift & place.mask;
        if *value.get_or_insert(entry) != entry { return Err(TableError::CopiesDiffer); }
    }
    value.ok_or(TableError::InvalidCluster)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chain { pub last: Cluster, pub clusters: u32 }

/// Follows a chain that both copies hold alike to its end.
pub fn agreed_chain(io: &mut impl SectorIo, layout: &Layout, first: Cluster) -> Result<Chain, TableError> {
    let mut last = first;
    for clusters in 1..=layout.clusters {
        let next = agreed_entry(io, layout, last)?;
        if next >= end_of_chain(layout) & !7 { return Ok(Chain { last, clusters }); }
        last = Cluster(next);
    }
    Err(TableError::InvalidCluster)
}

pub(crate) fn end_of_chain(layout: &Layout) -> u32 {
    match layout.kind { FatKind::Fat12 => 0xfff, FatKind::Fat16 => 0xffff, FatKind::Fat32 => 0x0fff_ffff, FatKind::ExFat => u32::MAX }
}

impl TableEdit {
    /// Makes the change in a table's sector `page`. False if the entry is not `from`.
    pub(crate) fn apply(&self, layout: &Layout, page: u32, bytes: &mut [u8]) -> bool {
        let Ok(place) = Place::of(layout, self.cluster) else { return false };
        let expected = place.has(layout, page, bytes, self.from);
        place.put(layout, page, bytes, self.value);
        expected
    }
    /// Whether [`edit_tables`] takes both in one call.
    pub(crate) fn shares_sector(&self, other: &Self, layout: &Layout) -> bool {
        let page = |edit: &Self| Place::of(layout, edit.cluster).map(|place| place.page(layout));
        page(self) == page(other)
    }
}

/// Goes once over the volume's clusters, and never hands one out twice.
#[derive(Clone, Copy)]
pub(crate) struct FreeClusters {
    next: u32,
    /// The table sector compared last, and whether it may be written.
    compared: Option<(u32, bool)>,
    /// `TablePages::loads` after that. Another load leaves another sector in the pages.
    loads: u32,
    closed: Option<TableError>,
}
impl FreeClusters {
    pub(crate) const fn new() -> Self { Self { next: 2, compared: None, loads: 0, closed: None } }
    /// Why the volume has fewer free clusters than table 1 says.
    pub(crate) fn closed(&self) -> Option<TableError> { self.closed }

    /// The next cluster that both tables call free, in table sectors that are equal in both. Ends at the first one that cannot be read. `pages` keeps the last sector
    /// between two calls.
    pub(crate) fn next(&mut self, io: &mut impl SectorIo, layout: &Layout, pages: &mut TablePages) -> Result<Option<Cluster>, TableError> {
        while self.next - 2 < layout.clusters {
            let cluster = Cluster(self.next);
            self.next += 1;
            let place = Place::of(layout, cluster)?;
            let mut encoded = [0; 4];
            let mut open = true;
            for page in place.page(layout)..=place.last_page(layout) {
                if self.loads != pages.loads || self.compared.is_none_or(|(compared, _)| compared != page) {
                    let result = read_equal(io, layout, page, pages);
                    // A card that is out or no longer answers fails in every table sector.
                    if let Err(error @ TableError::Read(_)) = result { return Err(error); }
                    self.closed = self.closed.or(result.err());
                    self.compared = Some((page, result.is_ok()));
                    self.loads = pages.loads;
                }
                open &= self.compared == Some((page, true));
                for (index, at) in place.within(layout, page) { encoded[index] = pages.pages[0][at]; }
            }
            if open && u32::from_le_bytes(encoded) >> place.shift & place.mask == 0 { return Ok(Some(cluster)); }
        }
        Ok(None)
    }
}

/// Changes entries that start in one table sector: table 1 first, and table 2 only after table 1 reads as intended.
pub fn edit_tables(io: &mut impl SectorIo, layout: &Layout, edits: &[TableEdit], pages: &mut TablePages) -> Result<(), TableError> {
    let Some(first) = edits.first() else { return Ok(()) };
    let page = Place::of(layout, first.cluster)?.page(layout);
    let mut last = page;
    for edit in edits {
        let place = Place::of(layout, edit.cluster)?;
        if place.page(layout) != page { return Err(TableError::InvalidCluster); }
        last = last.max(place.last_page(layout));
    }
    for page in page..=last {
        match read_equal(io, layout, page, pages) {
            #[cfg(test)]
            Err(TableError::CopiesDiffer) if tests::control_accepts(io, layout, edits) => {}
            result => result?,
        }
    }
    for &copy in copies(layout) {
        for page in page..=last { edit_page(io, layout, copy, page, edits, pages)?; }
    }
    Ok(())
}

fn edit_page(io: &mut impl SectorIo, layout: &Layout, copy: TableCopy, page: u32, edits: &[TableEdit], pages: &mut TablePages) -> Result<(), TableError> {
    let at = sector(layout, copy, page);
    pages.loads = pages.loads.wrapping_add(1);
    let [intended, read, before] = &mut pages.pages;
    let bytes = usize::from(layout.sector_bytes);
    let (intended, read, before) = (&mut intended[..bytes], &mut read[..bytes], &mut before[..bytes]);
    io.read(at, intended).map_err(|_| TableError::Read(copy))?;
    before.copy_from_slice(intended);
    for edit in edits {
        if !edit.apply(layout, page, intended) { return Err(TableError::Changed); }
    }
    if copy == TableCopy::Second {
        io.read(sector(layout, TableCopy::First, page), read).map_err(|_| TableError::Read(TableCopy::First))?;
        let differs = !agree(layout, page, intended, read);
        #[cfg(test)]
        let differs = differs && tests::control() == tests::Control::None;
        if differs { return Err(TableError::Read(copy)); }
    }
    if intended == before { return Ok(()); }
    write_checked(io, at, before, intended, read).map_err(|WriteFault { reported, holds }| TableError::Write { copy, reported, holds })
}

#[cfg(test)]
#[path = "filesystem_tables_tests.rs"]
pub(crate) mod tests;
