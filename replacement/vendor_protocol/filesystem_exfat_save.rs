//! What a picture on an exFAT card needs beside its data: free clusters by the bitmap, the bitmap's bits, the chain of a file
//! in pieces, and entry sets. exFAT keeps no second copy of any of them.

use crate::filesystem_catalog::{cluster_sector, next_cluster, CatalogError, Entry, EntryLocation};
use crate::filesystem_file_cpu::ExfatAllocation;
use crate::filesystem_format::{Cluster, FormatError, Layout, Sector};
use crate::filesystem_permit::{Page, ENTRY, SECTOR};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::TablePages;

/// The entries of a set with a name of up to 15 letters.
pub const SET_ENTRIES: usize = 3;
pub const SET: usize = SET_ENTRIES * ENTRY;
const IN_USE: u8 = 0x80;
const FILE: u8 = 0x85;
const STREAM: u8 = 0xc0;
const NAME: u8 = 0xc1;
const UNUSED: u8 = FILE & !IN_USE;
const NAME_UNITS: usize = 15;
/// Flags of the stream entry.
const ALLOCATION_POSSIBLE: u8 = 1;
const NO_CHAIN: u8 = 2;
const FOLDER: u16 = 0x10;
const END: u32 = u32::MAX;
const BITS: u32 = SECTOR as u32 * 8;
const LINKS: u32 = SECTOR as u32 / 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Run { pub first: Cluster, pub count: u32 }
impl Run {
    fn end(&self) -> u32 { self.first.0 + self.count }
    fn within(&self, from: u32, to: u32) -> core::ops::Range<u32> { self.first.0.max(from)..self.end().min(to) }
}

/// The table's value for `cluster`, which lies in `runs[piece]`.
fn link(runs: &[Run], piece: usize, cluster: u32) -> u32 {
    if cluster + 1 < runs[piece].end() { cluster + 1 } else { runs.get(piece + 1).map_or(END, |next| next.first.0) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Use { Taken, Free }

/// Changes the bits of `runs` in the bitmap's sector `index`. False if one has the new value already.
pub(crate) fn set_bits(index: u32, runs: &[Run], to: Use, page: &mut Page) -> bool {
    let from = 2 + index * BITS;
    let mut changed = true;
    for cluster in runs.iter().flat_map(|run| run.within(from, from + BITS)) {
        let bit = cluster - from;
        let byte = &mut page[(bit / 8) as usize];
        changed &= (*byte >> (bit % 8) & 1 == 0) == (to == Use::Taken);
        *byte ^= 1 << (bit % 8);
    }
    changed
}

/// Clears the entries of `runs` in the table's sector `index`. Stock follows an entry that is not 0, whatever the entry set
/// says, and its erase frees what the entry leads to.
pub(crate) fn clear_links(index: u32, runs: &[Run], page: &mut Page) {
    let from = index * LINKS;
    for cluster in runs.iter().flat_map(|run| run.within(from, from + LINKS)) { page[(cluster - from) as usize * 4..][..4].fill(0); }
}

/// Writes the chain through `runs` into the table's sector `index`.
pub(crate) fn chain_links(index: u32, runs: &[Run], page: &mut Page) {
    let from = index * LINKS;
    for (piece, run) in runs.iter().enumerate() {
        for cluster in run.within(from, from + LINKS) {
            page[(cluster - from) as usize * 4..][..4].copy_from_slice(&link(runs, piece, cluster).to_le_bytes());
        }
    }
}

#[inline(never)]
pub(crate) fn holds_links(index: u32, runs: &[Run], chained: bool, page: &Page) -> bool {
    let from = index * LINKS;
    runs.iter().enumerate().all(|(piece, run)| run.within(from, from + LINKS).all(|cluster| {
        page[(cluster - from) as usize * 4..][..4] == if chained { link(runs, piece, cluster) } else { 0 }.to_le_bytes()
    }))
}

/// The sectors that say something of a run, each of `per` clusters.
pub(crate) struct Sectors { per: u32, base: u32 }
pub(crate) const OF_BITMAP: Sectors = Sectors { per: BITS, base: 2 };
pub(crate) const OF_TABLE: Sectors = Sectors { per: LINKS, base: 0 };
impl Sectors {
    pub(crate) fn of(&self, run: &Run) -> core::ops::RangeInclusive<u32> { (run.first.0 - self.base) / self.per..=(run.end() - 1 - self.base) / self.per }
    /// Whether a run before `piece` has the sector too.
    #[inline(never)]
    pub(crate) fn before(&self, runs: &[Run], piece: usize, index: u32) -> bool { runs[..piece].iter().any(|earlier| self.of(earlier).contains(&index)) }
}


pub(crate) fn bitmap_sector(io: &mut impl SectorIo, layout: &Layout, bitmap: &ExfatAllocation, index: u32) -> Result<Sector, CatalogError> {
    if u64::from(index) * SECTOR as u64 >= bitmap.bitmap_bytes { return Err(CatalogError::CorruptChain); }
    let mut cluster = bitmap.bitmap_first;
    for _ in 0..index / u32::from(layout.cluster_sectors) { cluster = next_cluster(io, layout, cluster)?.ok_or(CatalogError::CorruptChain)?; }
    Ok(Sector(cluster_sector(layout, cluster)?.0 + index % u32::from(layout.cluster_sectors)))
}

fn in_use(io: &mut impl SectorIo, layout: &Layout, bitmap: &ExfatAllocation, cluster: Cluster) -> Result<bool, CatalogError> {
    let bit = cluster.0.checked_sub(2).ok_or(CatalogError::CorruptChain)?;
    let sector = bitmap_sector(io, layout, bitmap, bit / BITS)?;
    let mut byte = [0];
    io.read_bytes(sector, (bit % BITS / 8) as usize, &mut byte)?;
    Ok(byte[0] >> (bit % 8) & 1 != 0)
}

/// The first clusters of a file, as many as lie in the pieces that `runs` can hold, each of them in use by the bitmap. Says how
/// many pieces it filled, and `file` then holds the rest.
pub(crate) fn next_runs(io: &mut impl SectorIo, layout: &Layout, bitmap: &ExfatAllocation, file: &mut Extent, runs: &mut [Run]) -> Result<usize, CatalogError> {
    let cluster_bytes = u64::from(layout.cluster_sectors) * SECTOR as u64;
    let clusters = file.bytes.div_ceil(cluster_bytes);
    if clusters > u64::from(layout.clusters) { return Err(CatalogError::CorruptEntry); }
    let (mut cluster, mut count) = (file.first, 0);
    let mut rest = 0;
    for number in 1..=clusters {
        cluster_sector(layout, cluster)?;
        match count {
            1.. if runs[count - 1].end() == cluster.0 => runs[count - 1].count += 1,
            _ => {
                let Some(run) = runs.get_mut(count) else { rest = file.bytes - (number - 1) * cluster_bytes; break };
                *run = Run { first: cluster, count: 1 };
                count += 1;
            }
        }
        cluster = if !file.chained { Cluster(cluster.0 + 1) } else {
            match (next_cluster(io, layout, cluster)?, number == clusters) {
                (Some(next), false) => next,
                (None, true) => cluster,
                _ => return Err(CatalogError::CorruptChain),
            }
        };
    }
    // The bits after the chain: the card holds one sector at a time.
    for cluster in runs[..count].iter().flat_map(|run| run.first.0..run.end()) {
        if !in_use(io, layout, bitmap, Cluster(cluster))? { return Err(CatalogError::CorruptChain); }
    }
    (file.first, file.bytes) = (cluster, rest);
    Ok(count)
}

fn is_empty(io: &mut impl SectorIo, layout: &Layout, cluster: Cluster) -> Result<bool, CatalogError> {
    let first = cluster_sector(layout, cluster)?;
    let mut entry = [0; ENTRY];
    for sector in 0..u32::from(layout.cluster_sectors) {
        for offset in (0..SECTOR).step_by(ENTRY) {
            io.read_bytes(Sector(first.0 + sector), offset, &mut entry)?;
            if entry != [0; ENTRY] { return Ok(false); }
        }
    }
    Ok(true)
}

/// Goes once over the volume's clusters, and never hands one out twice.
#[derive(Clone, Copy)]
pub(crate) struct FreeBits {
    bitmap: ExfatAllocation,
    next: u32,
    /// Where the way round began and has to end.
    start: u32,
    passed_end: bool,
    /// The bitmap's sector in the first of the pages, and `TablePages::loads` after it was read.
    held: Option<(u32, u32)>,
}
impl FreeBits {
    /// Begins at the first `wanted` free clusters in a row, if there are any: a file in one piece needs no write to the table,
    /// which has no second copy.
    pub(crate) fn new(io: &mut impl SectorIo, layout: &Layout, bitmap: ExfatAllocation, wanted: u32, pages: &mut TablePages) -> Result<Self, CatalogError> {
        let mut free = Self { bitmap, next: 2, start: 2, passed_end: false, held: None };
        let (mut first, mut count) = (2, 0);
        while let Some(cluster) = free.next(io, layout, pages)? {
            if cluster.0 == first + count { count += 1; } else { (first, count) = (cluster.0, 1); }
            if count == wanted { (free.next, free.start) = (first, first); return Ok(free); }
        }
        (free.next, free.passed_end) = (2, false);
        Ok(free)
    }
    /// Begins at the longest free stretch, for a file whose length nobody knows yet.
    pub(crate) fn widest(io: &mut impl SectorIo, layout: &Layout, bitmap: ExfatAllocation, pages: &mut TablePages) -> Result<Self, CatalogError> {
        let mut free = Self { bitmap, next: 2, start: 2, passed_end: false, held: None };
        let (mut first, mut count, mut widest) = (2, 0, (2, 0));
        while let Some(cluster) = free.next(io, layout, pages)? {
            if cluster.0 == first + count { count += 1; } else { (first, count) = (cluster.0, 1); }
            if count > widest.1 { widest = (first, count); }
        }
        (free.next, free.start, free.passed_end) = (widest.0, widest.0, false);
        Ok(free)
    }
    pub(crate) fn bitmap(&self) -> ExfatAllocation { self.bitmap }

    pub(crate) fn next(&mut self, io: &mut impl SectorIo, layout: &Layout, pages: &mut TablePages) -> Result<Option<Cluster>, CatalogError> {
        loop {
            if self.next - 2 >= layout.clusters { (self.next, self.passed_end) = (2, true); }
            if self.passed_end && self.next >= self.start { return Ok(None); }
            let bit = self.next - 2;
            let index = bit / BITS;
            if self.held != Some((index, pages.loads())) {
                let sector = bitmap_sector(io, layout, &self.bitmap, index)?;
                pages.load(io, sector)?;
                self.held = Some((index, pages.loads()));
            }
            let byte = pages.first()[(bit % BITS / 8) as usize];
            if byte == 0xff && bit % 8 == 0 { self.next += 8; continue; }
            self.next += 1;
            if byte >> (bit % 8) & 1 == 0 { return Ok(Some(Cluster(bit + 2))); }
        }
    }
}

fn add(sum: u16, bytes: &[u8]) -> u16 { bytes.iter().fold(sum, |sum, byte| sum.rotate_right(1).wrapping_add(u16::from(*byte))) }
/// Over a whole entry set but for the checksum itself.
fn checksum(set: &[u8]) -> u16 { add(add(0, &set[..2]), &set[4..]) }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Extent { pub(crate) first: Cluster, pub(crate) bytes: u64, pub(crate) chained: bool }

#[derive(Clone, Copy)]
pub(crate) struct Times { pub(crate) created: u32, pub(crate) created_hundredths: u8, pub(crate) modified: u32, pub(crate) modified_hundredths: u8 }

/// `name` holds at most 15 letters, all in the capitals that every up-case table leaves as they are.
pub(crate) fn set(name: &str, attributes: u8, extent: Extent, times: Times, set: &mut [u8; SET]) {
    set.fill(0);
    set[0] = FILE;
    set[1] = SET_ENTRIES as u8 - 1;
    set[4] = attributes;
    set[8..12].copy_from_slice(&times.created.to_le_bytes());
    set[12..16].copy_from_slice(&times.modified.to_le_bytes());
    set[16..20].copy_from_slice(&times.modified.to_le_bytes());
    set[20] = times.created_hundredths;
    set[21] = times.modified_hundredths;
    let stream = &mut set[ENTRY..2 * ENTRY];
    stream[0] = STREAM;
    stream[1] = ALLOCATION_POSSIBLE;
    stream[3] = name.len().min(NAME_UNITS) as u8;
    let hash = name.bytes().fold(0, |sum, letter| add(sum, &u16::from(letter).to_le_bytes()));
    stream[4..6].copy_from_slice(&hash.to_le_bytes());
    let named = &mut set[2 * ENTRY..];
    named[0] = NAME;
    for (unit, letter) in named[2..].chunks_exact_mut(2).zip(name.bytes()) { unit[0] = letter; }
    place(set, extent);
}

fn place(set: &mut [u8], extent: Extent) {
    let stream = &mut set[ENTRY..2 * ENTRY];
    stream[1] = ALLOCATION_POSSIBLE | if extent.chained || extent.first.0 == 0 { 0 } else { NO_CHAIN };
    stream[8..16].copy_from_slice(&extent.bytes.to_le_bytes());
    stream[20..24].copy_from_slice(&extent.first.0.to_le_bytes());
    stream[24..32].copy_from_slice(&extent.bytes.to_le_bytes());
    let sum = checksum(set);
    set[2..4].copy_from_slice(&sum.to_le_bytes());
}

/// The entry set at `offset`, if it lies whole in this sector and its checksum is right.
fn whole_set(page: &mut Page, offset: u16) -> Option<&mut [u8]> {
    let from = usize::from(offset);
    let entries = usize::from(*page.get(from + 1)?) + 1;
    let set = page.get_mut(from..from + entries * ENTRY)?;
    (entries >= SET_ENTRIES && set[0] == FILE && set[ENTRY] == STREAM && set[2..4] == checksum(set).to_le_bytes()).then_some(set)
}

/// False if the set does not lie whole in this sector.
pub(crate) fn change_extent(page: &mut Page, offset: u16, extent: Extent) -> bool {
    match whole_set(page, offset) {
        Some(set) => { place(set, extent); true }
        None => false,
    }
}

/// False if one of the three entries is in use.
pub(crate) fn put_set(page: &mut Page, offset: u16, set: &[u8; SET]) -> bool {
    let Some(place) = page.get_mut(usize::from(offset)..usize::from(offset) + SET) else { return false };
    let free = place.chunks_exact(ENTRY).all(|entry| entry[0] & IN_USE == 0);
    place.copy_from_slice(set);
    free
}

/// Turns the entries from `offset` on, all behind the folder's end, into unused ones. The folder then goes on in the next sector.
pub(crate) fn pass_end(page: &mut Page, offset: u16) -> bool {
    let rest = &mut page[usize::from(offset)..];
    let ended = rest.iter().all(|byte| *byte == 0);
    for entry in rest.chunks_exact_mut(ENTRY) { entry[0] = UNUSED; }
    ended
}

/// Where a folder's clusters lie, all of them in use by the bitmap.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Folder {
    first: Cluster,
    clusters: u32,
    pub(crate) last: Cluster,
    pub(crate) chained: bool,
    /// An empty cluster the chain goes on to behind the folder's length. A cut between the two leaves it.
    pub(crate) beyond: Option<Cluster>,
    /// The folder's own entry set. The root has none.
    set: Option<EntryLocation>,
}
impl Folder {
    pub(crate) fn root(io: &mut impl SectorIo, layout: &Layout, bitmap: &ExfatAllocation) -> Result<Self, CatalogError> {
        let mut last = layout.root;
        for clusters in 1..=layout.clusters {
            if !in_use(io, layout, bitmap, last)? { return Err(CatalogError::CorruptChain); }
            match next_cluster(io, layout, last)? {
                Some(next) => last = next,
                None => return Ok(Self { first: layout.root, clusters, last, chained: true, beyond: None, set: None }),
            }
        }
        Err(CatalogError::CorruptChain)
    }

    pub(crate) fn of(io: &mut impl SectorIo, layout: &Layout, bitmap: &ExfatAllocation, entry: &Entry) -> Result<Self, CatalogError> {
        let cluster_bytes = u64::from(layout.cluster_sectors) * SECTOR as u64;
        if entry.attributes.raw() & FOLDER == 0 { return Err(CatalogError::NotDirectory); }
        if entry.size.0 == 0 || entry.size.0 % cluster_bytes != 0 || entry.valid_size != entry.size || entry.size.0 / cluster_bytes > u64::from(layout.clusters) {
            return Err(CatalogError::CorruptEntry);
        }
        let clusters = (entry.size.0 / cluster_bytes) as u32;
        let mut last = entry.first_cluster;
        let mut beyond = None;
        for number in 1..=clusters {
            if !in_use(io, layout, bitmap, last)? { return Err(CatalogError::CorruptChain); }
            let next = if entry.contiguous { (number < clusters).then_some(Cluster(last.0 + 1)) } else { next_cluster(io, layout, last)? };
            match next {
                Some(next) if number < clusters => last = next,
                None if number == clusters => {}
                Some(next) if in_use(io, layout, bitmap, next)? && next_cluster(io, layout, next)?.is_none() && is_empty(io, layout, next)? => beyond = Some(next),
                _ => return Err(CatalogError::CorruptChain),
            }
        }
        Ok(Self { first: entry.first_cluster, clusters, last, chained: !entry.contiguous, beyond, set: Some(entry.location) })
    }

    pub(crate) fn new(cluster: Cluster, set: EntryLocation) -> Self { Self { first: cluster, clusters: 1, last: cluster, chained: true, beyond: None, set: Some(set) } }

    /// For a folder without a chain.
    pub(crate) fn run(&self) -> Run { Run { first: self.first, count: self.clusters } }

    /// What the folder's entry set says once a cluster has joined. The root has no length.
    pub(crate) fn grown(&self, layout: &Layout) -> Option<(EntryLocation, Extent)> {
        let bytes = (u64::from(self.clusters) + 1) * u64::from(layout.cluster_sectors) * SECTOR as u64;
        Some((self.set?, Extent { first: self.first, bytes, chained: true }))
    }

    /// Whether the folder's length can be changed in one write.
    pub(crate) fn can_grow(&self, io: &mut impl SectorIo, page: &mut Page) -> Result<bool, CatalogError> {
        let Some(at) = self.set else { return Ok(true) };
        io.read(at.sector, page)?;
        Ok(whole_set(page, at.offset).is_some())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Room {
    /// Three free entries in one sector. `None` if the folder has to grow for them.
    pub(crate) at: Option<EntryLocation>,
    /// Entries to turn into unused ones before, from here to the end of the sector: the folder's end lies in them.
    pub(crate) pass: Option<EntryLocation>,
}

/// Looks for the first place. An error if anything but zeros lies behind the folder's end where the set or a reader would go.
#[inline(never)]
pub(crate) fn room(io: &mut impl SectorIo, layout: &Layout, folder: &Folder, page: &mut Page) -> Result<Room, CatalogError> {
    let mut cluster = folder.first;
    let mut pass = None;
    for number in 0..folder.clusters {
        let first = cluster_sector(layout, cluster)?;
        for sector in (0..u32::from(layout.cluster_sectors)).map(|within| Sector(first.0 + within)) {
            io.read(sector, page)?;
            let at = |entry: usize| EntryLocation { sector, offset: (entry * ENTRY) as u16 };
            if pass.is_some() {
                return if page.iter().all(|byte| *byte == 0) { Ok(Room { at: Some(at(0)), pass }) } else { Err(CatalogError::CorruptEntry) };
            }
            let kinds: [u8; SECTOR / ENTRY] = core::array::from_fn(|entry| page[entry * ENTRY]);
            let end = kinds.iter().position(|kind| *kind == 0).unwrap_or(kinds.len());
            if page[end * ENTRY..].iter().any(|byte| *byte != 0) { return Err(CatalogError::CorruptEntry); }
            let free = |from: usize| kinds[from..from + SET_ENTRIES].iter().all(|kind| kind & IN_USE == 0);
            match (0..=kinds.len() - SET_ENTRIES).find(|from| free(*from)) {
                // A set that takes the sector's last entry moves the folder's end into the next sector.
                Some(from) if end == kinds.len() || from + SET_ENTRIES <= end || from + SET_ENTRIES < kinds.len() => return Ok(Room { at: Some(at(from)), pass: None }),
                Some(from) => {
                    let next = following(io, layout, folder, cluster, number, sector)?;
                    let mut kind = [0];
                    if let Some(next) = next { io.read_bytes(next, 0, &mut kind)?; }
                    return if kind[0] == 0 { Ok(Room { at: Some(at(from)), pass: None }) } else { Err(CatalogError::CorruptEntry) };
                }
                None if end < kinds.len() => pass = Some(at(end)),
                None => {}
            }
        }
        if number + 1 < folder.clusters { cluster = after(io, layout, folder, cluster)?; }
    }
    Ok(Room { at: None, pass })
}

fn after(io: &mut impl SectorIo, layout: &Layout, folder: &Folder, cluster: Cluster) -> Result<Cluster, CatalogError> {
    if folder.chained { next_cluster(io, layout, cluster)?.ok_or(CatalogError::CorruptChain) } else { Ok(Cluster(cluster.0 + 1)) }
}
/// The folder's sector after `sector`, which lies in its cluster `number`.
fn following(io: &mut impl SectorIo, layout: &Layout, folder: &Folder, cluster: Cluster, number: u32, sector: Sector) -> Result<Option<Sector>, CatalogError> {
    if sector.0 + 1 < cluster_sector(layout, cluster)?.0 + u32::from(layout.cluster_sectors) { return Ok(Some(Sector(sector.0 + 1))); }
    if number + 1 == folder.clusters { return Ok(None); }
    let next = after(io, layout, folder, cluster)?;
    cluster_sector(layout, next).map(Some)
}

pub(crate) fn bitmap_of(io: &mut impl SectorIo, layout: &Layout) -> Result<ExfatAllocation, CatalogError> {
    let bitmap = crate::filesystem_exfat::allocation_bitmap(io, layout, &crate::filesystem_format::FormatControl::new())?;
    if in_use(io, layout, &bitmap, bitmap.bitmap_first)? { Ok(bitmap) } else { Err(CatalogError::Io(FormatError::Layout)) }
}

/// Folders below each other that [`check`] follows. Stock makes two.
const DEPTH: usize = 8;
/// The slots of the pages in [`check`].
const ENTRIES: usize = 0;
const BITMAP: usize = 1;
const TABLE: usize = 2;

#[derive(Clone, Copy)]
struct Place { cluster: Cluster, entry: u32, left: u64, chained: bool }

/// The folders that [`owners`] is in. Too large for Task 28's stack.
pub(crate) struct OpenFolders([Place; DEPTH]);
impl OpenFolders {
    pub(crate) const fn new() -> Self { Self([Place { cluster: Cluster(0), entry: 0, left: 0, chained: false }; DEPTH]) }
}

pub(crate) struct Checked<'a, I> { io: &'a mut I, layout: &'a Layout, bitmap: ExfatAllocation, pages: &'a mut TablePages, held: [Option<Sector>; 3], bits: Option<(u32, Sector)> }
impl<I: SectorIo> Checked<'_, I> {
    fn after(&mut self, cluster: Cluster) -> Result<Option<Cluster>, CatalogError> {
        cluster_sector(self.layout, cluster)?;
        let sector = Sector(self.layout.fat_start.0 + cluster.0 / LINKS);
        let entry = &self.pages.cached(self.io, TABLE, sector, &mut self.held)?[(cluster.0 % LINKS) as usize * 4..][..4];
        let next = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
        Ok((next < END - 7).then_some(Cluster(next)))
    }
    fn used(&mut self, cluster: Cluster) -> Result<bool, CatalogError> {
        cluster_sector(self.layout, cluster)?;
        let bit = cluster.0 - 2;
        let sector = match self.bits {
            Some((index, sector)) if index == bit / BITS => sector,
            _ => bitmap_sector(self.io, self.layout, &self.bitmap, bit / BITS)?,
        };
        self.bits = Some((bit / BITS, sector));
        Ok(self.pages.cached(self.io, BITMAP, sector, &mut self.held)?[(bit % BITS / 8) as usize] >> (bit % 8) & 1 != 0)
    }
    /// Whether every cluster of a file passes.
    pub(crate) fn all(&mut self, extent: Extent, mut passes: impl FnMut(&mut Self, Cluster) -> Result<bool, CatalogError>) -> Result<bool, CatalogError> {
        let cluster_bytes = u64::from(self.layout.cluster_sectors) * SECTOR as u64;
        let clusters = extent.bytes.div_ceil(cluster_bytes);
        if clusters > u64::from(self.layout.clusters) { return Ok(false); }
        let mut cluster = extent.first;
        for number in 1..=clusters {
            if !passes(self, cluster)? { return Ok(false); }
            if number == clusters { break; }
            cluster = if extent.chained { self.after(cluster)?.ok_or(CatalogError::CorruptChain)? } else { Cluster(cluster.0 + 1) };
        }
        Ok(true)
    }
    /// `entry` holds it only after `Some`.
    fn next(&mut self, place: &mut Place, entry: &mut [u8; ENTRY]) -> Result<Option<EntryLocation>, CatalogError> {
        let per = u32::from(self.layout.cluster_sectors) * (SECTOR / ENTRY) as u32;
        if place.left == 0 { return Ok(None); }
        if place.entry == per {
            let next = if place.chained { self.after(place.cluster)? } else { Some(Cluster(place.cluster.0 + 1)) };
            let Some(next) = next else { return Ok(None) };
            (place.cluster, place.entry) = (next, 0);
        }
        let sector = Sector(cluster_sector(self.layout, place.cluster)?.0 + place.entry / (SECTOR / ENTRY) as u32);
        entry.copy_from_slice(&self.pages.cached(self.io, ENTRIES, sector, &mut self.held)?[place.entry as usize % (SECTOR / ENTRY) * ENTRY..][..ENTRY]);
        let offset = (place.entry as usize % (SECTOR / ENTRY) * ENTRY) as u16;
        place.entry += 1;
        place.left -= 1;
        Ok(Some(EntryLocation { sector, offset }))
    }
}

fn long(bytes: &[u8]) -> u64 { bytes.iter().rev().fold(0, |value, byte| value << 8 | u64::from(*byte)) }
/// The extent in a stream entry, or in the entry of the bitmap or the up-case table.
fn extent_in(entry: &[u8; ENTRY], chained: bool) -> Extent { Extent { first: Cluster(long(&entry[20..24]) as u32), bytes: long(&entry[24..32]), chained } }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Owner {
    /// The root, the bitmap or the up-case table.
    Volume,
    Folder,
    /// By the place of its first entry.
    File(EntryLocation),
}

/// Whether the bitmap calls every cluster in use that a file, a folder or the volume itself owns. A bitmap sector torn by a
/// supply cut fails here, and nothing else on the card tells of it.
#[inline(never)]
pub(crate) fn check(io: &mut impl SectorIo, layout: &Layout, bitmap: ExfatAllocation, pages: &mut TablePages, open: &mut OpenFolders) -> Result<bool, CatalogError> {
    owners(io, layout, bitmap, pages, open, |card, _, extent| card.all(extent, |card, cluster| card.used(cluster)))
}

/// Whether everything on the card that owns clusters passes. An entry set without its checksum counts as well.
#[inline(always)]
pub(crate) fn owners<I: SectorIo>(io: &mut I, layout: &Layout, bitmap: ExfatAllocation, pages: &mut TablePages, OpenFolders(open): &mut OpenFolders, mut passes: impl FnMut(&mut Checked<'_, I>, Owner, Extent) -> Result<bool, CatalogError>) -> Result<bool, CatalogError> {
    let mut card = Checked { io, layout, bitmap, pages, held: [None; 3], bits: None };
    let cluster_bytes = u64::from(layout.cluster_sectors) * SECTOR as u64;
    // The root's length is its chain's.
    let mut root = Extent { first: layout.root, bytes: cluster_bytes, chained: true };
    let mut last = layout.root;
    while let Some(next) = card.after(last)? {
        (last, root.bytes) = (next, root.bytes + cluster_bytes);
        if root.bytes / cluster_bytes > u64::from(layout.clusters) { return Err(CatalogError::CorruptChain); }
    }
    if !passes(&mut card, Owner::Volume, root)? { return Ok(false); }
    open[0] = Place { cluster: layout.root, entry: 0, left: root.bytes / ENTRY as u64, chained: true };
    let mut depth = 1;
    let mut entry = [0; ENTRY];
    while depth != 0 {
        let Some(at) = card.next(&mut open[depth - 1], &mut entry)? else { depth -= 1; continue };
        match entry[0] {
            0 => depth -= 1,
            0x81 | 0x82 => if !passes(&mut card, Owner::Volume, extent_in(&entry, true))? { return Ok(false); },
            FILE => {
                let before = open[depth - 1];
                let folder = entry[4] & FOLDER as u8 != 0;
                if card.next(&mut open[depth - 1], &mut entry)?.is_none() { continue; }
                if entry[0] != STREAM {
                    open[depth - 1] = before;
                    continue;
                }
                let extent = extent_in(&entry, entry[1] & NO_CHAIN == 0);
                if extent.first.0 == 0 { continue; }
                if !passes(&mut card, if folder { Owner::Folder } else { Owner::File(at) }, extent)? { return Ok(false); }
                if folder {
                    if depth == DEPTH { return Ok(false); }
                    open[depth] = Place { cluster: extent.first, entry: 0, left: extent.bytes / ENTRY as u64, chained: extent.chained };
                    depth += 1;
                }
            }
            _ => {}
        }
    }
    Ok(true)
}
