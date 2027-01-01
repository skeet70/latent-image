//! Checks a picture's cluster chain, and the whole card before a list.

use crate::erase::Workspace;
use crate::exfat;
use crate::filesystem_catalog::{cluster_sector, next_cluster, CatalogError, Cursor, EXFAT};
use crate::filesystem_exfat_save::Extent;
use crate::filesystem_file_cpu::fat_address;
use crate::filesystem_format::{Cluster, FatKind, Layout, Sector};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::{entry_in_both, TableError, TablePages};
use crate::filesystem_permit::{Page, ENTRY, ERASED, SECTOR};
use crate::identity::HeadDigest;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Damage {
    /// A folder entry or a folder's own chain contradicts itself.
    Folder,
    TablesDiffer,
    /// The chain does not fit the file.
    Chain,
    /// Another file or folder uses a cluster of the chain.
    Shared,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Read,
    Damaged(Damage),
}
impl From<CatalogError> for Fault {
    fn from(error: CatalogError) -> Self {
        match error {
            CatalogError::Io(_) => Self::Read,
            _ => Self::Damaged(Damage::Folder),
        }
    }
}
impl From<TableError> for Fault {
    fn from(error: TableError) -> Self {
        match error {
            TableError::CopiesDiffer => Self::Damaged(Damage::TablesDiffer),
            TableError::InvalidCluster => Self::Damaged(Damage::Chain),
            _ => Self::Read,
        }
    }
}

/// One bit for each cluster.
pub struct Marks<'a>(&'a mut [u8]);
impl<'a> Marks<'a> {
    /// Refuses memory that is too small for the volume.
    pub fn new(memory: &'a mut [u8], layout: &Layout) -> Option<Self> {
        let memory = memory.get_mut(..(layout.clusters as usize + 2).div_ceil(8))?;
        memory.fill(0);
        Some(Self(memory))
    }
    pub(crate) fn has(&self, cluster: Cluster) -> bool {
        self.0.get(cluster.0 as usize / 8).is_some_and(|byte| byte >> (cluster.0 % 8) & 1 != 0)
    }
    /// Returns whether the mark is new.
    pub(crate) fn set(&mut self, cluster: Cluster) -> bool {
        let new = !self.has(cluster);
        self.0[cluster.0 as usize / 8] |= 1 << (cluster.0 % 8);
        new
    }
}

pub(crate) fn valid(layout: &Layout, cluster: Cluster) -> bool {
    cluster.0 >= 2 && cluster.0 - 2 < layout.clusters
}
fn ends(layout: &Layout, value: u32) -> bool {
    value >= match layout.kind {
        FatKind::Fat12 => 0xff8,
        FatKind::Fat16 => 0xfff8,
        FatKind::Fat32 | FatKind::ExFat => 0x0fff_fff8,
    }
}
pub(crate) fn clusters_of(layout: &Layout, size: u32) -> u32 {
    size.div_ceil(u32::from(layout.sector_bytes) * u32::from(layout.cluster_sectors))
}

/// Marks the clusters of a file that is whole in both tables.
pub(crate) fn check(io: &mut impl SectorIo, layout: &Layout, first: Cluster, size: u32, marks: &mut Marks<'_>, pages: &mut TablePages) -> Result<(), Fault> {
    let count = clusters_of(layout, size);
    if count == 0 {
        return if first.0 == 0 { Ok(()) } else { Err(Fault::Damaged(Damage::Chain)) };
    }
    let mut cluster = first;
    for left in (0..count).rev() {
        if !valid(layout, cluster) || !marks.set(cluster) {
            return Err(Fault::Damaged(Damage::Chain));
        }
        let next = entry_in_both(io, layout, cluster, pages)?;
        if (left == 0) != ends(layout, next) {
            return Err(Fault::Damaged(Damage::Chain));
        }
        cluster = Cluster(next);
    }
    Ok(())
}

/// Whether a chain in table 1 meets a mark.
pub(crate) fn meets(io: &mut impl SectorIo, layout: &Layout, first: Cluster, marks: &Marks<'_>) -> Result<bool, Fault> {
    let mut cluster = Some(first);
    for _ in 0..layout.clusters {
        let Some(current) = cluster else { return Ok(false) };
        if marks.has(current) {
            return Ok(true);
        }
        cluster = next_cluster(io, layout, current)?;
    }
    Err(Fault::Damaged(Damage::Folder))
}

/// Ends at a damaged chain, on the camera's side and on the player's alike.
pub(crate) fn head_digest(io: &mut impl SectorIo, layout: &Layout, file: Extent, page: &mut [u8; SECTOR]) -> Result<HeadDigest, Fault> {
    let mut left = file.bytes.min(HeadDigest::BYTES.into()) as usize;
    let mut digest = HeadDigest::START;
    let mut cluster = Some(file.first);
    while let Some(current) = cluster.filter(|current| left > 0 && valid(layout, *current)) {
        let start = cluster_sector(layout, current)?;
        for sector in 0..u32::from(layout.cluster_sectors) {
            if left == 0 {
                break;
            }
            io.read(Sector(start.0 + sector), page).map_err(|_| Fault::Read)?;
            let bytes = left.min(SECTOR);
            digest = digest.add(&page[..bytes]);
            left -= bytes;
        }
        if left == 0 {
            break;
        }
        cluster = match next_cluster(io, layout, current) {
            _ if !file.chained => Some(Cluster(current.0 + 1)),
            Err(CatalogError::Io(_)) => return Err(Fault::Read),
            Err(_) => None,
            Ok(next) => next,
        };
    }
    Ok(digest)
}

/// Folders inside folders that the pass before a list follows.
const DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CardFault {
    Read,
    /// Two chains lead into one cluster, or a folder's chain is broken.
    Damaged,
    TooDeep,
    /// The marks do not fit the volume.
    Memory,
    Unsupported,
}
impl From<Fault> for CardFault {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Read => Self::Read,
            Fault::Damaged(_) => Self::Damaged,
        }
    }
}
impl From<CatalogError> for CardFault {
    fn from(error: CatalogError) -> Self {
        Fault::from(error).into()
    }
}

/// Whether every cluster is entered at most once, from another cluster or as the start of a file or folder.
#[inline(never)]
pub fn uncrossed(io: &mut impl SectorIo, layout: &Layout, memory: &mut [u8], workspace: &mut Workspace) -> Result<(), CardFault> {
    if layout.kind == FatKind::ExFat && !EXFAT || usize::from(layout.sector_bytes) != SECTOR {
        return Err(CardFault::Unsupported);
    }
    let mut marks = Marks::new(memory, layout).ok_or(CardFault::Memory)?;
    if EXFAT && layout.kind == FatKind::ExFat { exfat::uncrossed(io, layout, &mut marks, &mut workspace.tables, &mut workspace.folders) } else { single_entries(io, layout, &mut marks, &mut workspace.page) }
}

#[inline(never)]
fn single_entries(io: &mut impl SectorIo, layout: &Layout, marks: &mut Marks<'_>, page: &mut Page) -> Result<(), CardFault> {
    let mut held = None;
    for cluster in (2..layout.clusters + 2).map(Cluster) {
        let next = Cluster(entry(io, layout, cluster, page, &mut held)?);
        if valid(layout, next) && !marks.set(next) {
            return Err(CardFault::Damaged);
        }
    }
    if layout.kind == FatKind::Fat32 && !marks.set(layout.root) {
        return Err(CardFault::Damaged);
    }
    let mut folders = [Cursor::root(layout); DEPTH];
    let mut depth = 1usize;
    while let Some(folder) = depth.checked_sub(1).map(|at| &mut folders[at]) {
        let entry = match folder.raw(io, layout)? {
            Some((entry, _)) if entry[0] != 0 => entry,
            _ => {
                depth -= 1;
                continue;
            }
        };
        let Some(start) = start(layout, &entry) else { continue };
        if !valid(layout, start) || !marks.set(start) {
            return Err(CardFault::Damaged);
        }
        if entry[ATTRIBUTES] & FOLDER != 0 {
            *folders.get_mut(depth).ok_or(CardFault::TooDeep)? = Cursor::chain(start);
            depth += 1;
        }
    }
    Ok(())
}

pub(crate) const ATTRIBUTES: usize = 11;
pub(crate) const FOLDER: u8 = 0x10;
const LABEL: u8 = 0x08;
pub(crate) const LONG_NAME: u8 = 0x0f;

/// The first cluster of a file or folder that has one, `.` and `..` left out.
pub(crate) fn start(layout: &Layout, entry: &[u8; ENTRY]) -> Option<Cluster> {
    let counts = entry[0] != ERASED && entry[0] != b'.' && entry[ATTRIBUTES] & LABEL == 0;
    Some(first_cluster(layout, entry)).filter(|first| counts && first.0 != 0)
}
pub(crate) fn first_cluster(layout: &Layout, entry: &[u8; ENTRY]) -> Cluster {
    let high = if layout.kind == FatKind::Fat32 { u16::from_le_bytes([entry[20], entry[21]]) } else { 0 };
    Cluster(u32::from(high) << 16 | u32::from(u16::from_le_bytes([entry[26], entry[27]])))
}

/// An entry of table 1. `held` names the sector in `page`.
fn entry(io: &mut impl SectorIo, layout: &Layout, cluster: Cluster, page: &mut Page, held: &mut Option<Sector>) -> Result<u32, CardFault> {
    let (address, width) = fat_address(layout, cluster).map_err(|_| CardFault::Damaged)?;
    let mut value = [0; 4];
    for (at, byte) in (address..).zip(&mut value[..width]) {
        let sector = Sector(layout.fat_start.0 + (at / SECTOR as u64) as u32);
        if *held != Some(sector) {
            *held = None;
            io.read(sector, page).map_err(|_| CardFault::Read)?;
            *held = Some(sector);
        }
        *byte = page[at as usize % SECTOR];
    }
    let value = u32::from_le_bytes(value);
    Ok(match layout.kind {
        FatKind::Fat12 if cluster.0 & 1 != 0 => value >> 4,
        FatKind::Fat12 => value & 0xfff,
        FatKind::Fat32 => value & 0x0fff_ffff,
        FatKind::Fat16 | FatKind::ExFat => value,
    })
}
