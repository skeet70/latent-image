//! Reads a card's partition and boot sector into a [`Layout`]. X-M1 1.50 does this at 0x00705734.

use crate::filesystem_exfat::allocation_bitmap;
use crate::filesystem_file_cpu::ExfatAllocation;
use crate::filesystem_format::{Cluster, FatKind, FormatControl, FormatError, Layout, Sector, SectorCount};
use crate::filesystem_sector::SectorIo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MountError {
    Io(FormatError),
    /// No boot sector of a FAT or exFAT volume.
    Unformatted,
    /// A valid volume in a form the file code does not handle.
    Unsupported,
    /// The boot sector contradicts itself or the card's capacity.
    Inconsistent,
    /// The card holds another volume than the one mounted before.
    Changed,
}
impl From<FormatError> for MountError {
    fn from(error: FormatError) -> Self {
        Self::Io(error)
    }
}

/// A computer's format draws a new one. X-M1 1.50's leaves it 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VolumeSerial(pub u32);

/// Equal values name the same volume in the same place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mounted {
    pub layout: Layout,
    pub serial: VolumeSerial,
    /// Present for exFAT only.
    pub bitmap: Option<ExfatAllocation>,
}

impl Mounted {
    /// Mounts again and compares. A writer calls this in the session of each write, before it reads the directory entry
    /// and the chain: a format can leave old directory and table sectors that still name a file.
    pub fn confirm(&self, io: &mut impl SectorIo, capacity: SectorCount, control: &FormatControl) -> Result<(), MountError> {
        if mount(io, capacity, control)? == *self { Ok(()) } else { Err(MountError::Changed) }
    }
}

const SECTOR_BYTES: u16 = 512;
const PARTITION_TABLE: usize = 446;
/// The first cluster number of the data area.
const FIRST_CLUSTER: u32 = 2;
/// Fewer clusters are FAT12, up to the second bound FAT16.
const FAT16_CLUSTERS: u32 = 4085;
const FAT32_CLUSTERS: u32 = 65525;
/// The file code and the format write both copies of the table.
const FAT_COPIES: u8 = 2;

pub type BootSector = [u8; SECTOR_BYTES as usize];

pub fn mount(io: &mut impl SectorIo, capacity: SectorCount, control: &FormatControl) -> Result<Mounted, MountError> {
    mount_with(io, capacity, control, &mut [0; SECTOR_BYTES as usize])
}

/// [`mount`] for a stack that has no room for a sector.
pub fn mount_with(io: &mut impl SectorIo, capacity: SectorCount, control: &FormatControl, sector: &mut BootSector) -> Result<Mounted, MountError> {
    if io.sector_bytes() != SECTOR_BYTES {
        return Err(MountError::Unsupported);
    }
    read(io, control, Sector(0), sector)?;
    if !signed(sector) {
        return Err(MountError::Unformatted);
    }
    let layout = match partitioned(io, control, capacity, sector)? {
        Some(layout) => layout,
        None => {
            read(io, control, Sector(0), sector)?;
            volume(sector, Sector(0), capacity)?
        }
    };
    let serial = VolumeSerial(le32(sector, match layout.kind {
        FatKind::Fat12 | FatKind::Fat16 => 39,
        FatKind::Fat32 => 67,
        FatKind::ExFat => 100,
    }));
    let bitmap = match layout.kind {
        FatKind::ExFat => Some(allocation_bitmap(io, &layout, control)?),
        FatKind::Fat12 | FatKind::Fat16 | FatKind::Fat32 => None,
    };
    Ok(Mounted { layout, serial, bitmap })
}

/// The volume of the first partition that holds one. An error in a recognised volume ends the search.
/// `sector` holds the partition table, and the volume's boot sector on success.
fn partitioned(io: &mut impl SectorIo, control: &FormatControl, capacity: SectorCount, sector: &mut BootSector) -> Result<Option<Layout>, MountError> {
    let starts: [Sector; 4] = core::array::from_fn(|index| Sector(le32(sector, PARTITION_TABLE + 16 * index + 8)));
    for partition in starts {
        if partition.0 == 0 || partition.0 >= capacity.0 {
            continue;
        }
        read(io, control, partition, sector)?;
        if !signed(sector) {
            continue;
        }
        match volume(sector, partition, capacity) {
            Err(MountError::Unformatted) => continue,
            result => return result.map(Some),
        }
    }
    Ok(None)
}

fn volume(boot: &BootSector, partition: Sector, capacity: SectorCount) -> Result<Layout, MountError> {
    let layout = if &boot[3..11] == b"EXFAT   " { exfat(boot, partition)? } else { fat(boot, partition)? };
    let end = partition.0.checked_add(layout.volume_sectors.0).ok_or(MountError::Inconsistent)?;
    if end > capacity.0 { Err(MountError::Inconsistent) } else { Ok(layout) }
}

fn exfat(boot: &BootSector, partition: Sector) -> Result<Layout, MountError> {
    let (sector_shift, cluster_shift, tables) = (boot[108], boot[109], boot[110]);
    if sector_shift != 9 || cluster_shift > 15 || tables != 1 {
        return Err(MountError::Unsupported);
    }
    let volume = u32::try_from(le64(boot, 72)).map_err(|_| MountError::Unsupported)?;
    let (table, table_sectors, heap, clusters) = (le32(boot, 80), le32(boot, 84), le32(boot, 88), le32(boot, 92));
    let cluster_sectors = 1u16 << cluster_shift;
    within(table, table_sectors, heap)?;
    within(heap, clusters.checked_mul(u32::from(cluster_sectors)).ok_or(MountError::Inconsistent)?, volume)?;
    layout(partition, Fields {
        kind: FatKind::ExFat,
        volume,
        cluster_sectors,
        reserved: 0,
        table,
        table_sectors,
        data: heap,
        root: Root::Cluster(Cluster(le32(boot, 96))),
        root_entries: 0,
        clusters,
    })
}

fn fat(boot: &BootSector, partition: Sector) -> Result<Layout, MountError> {
    let (sector_bytes, cluster_sectors, reserved, copies) = (le16(boot, 11), boot[13], le16(boot, 14), boot[16]);
    if !matches!(boot[0], 0xe9 | 0xeb) || !sector_bytes.is_power_of_two() || !cluster_sectors.is_power_of_two() || reserved == 0 || copies == 0 {
        return Err(MountError::Unformatted);
    }
    let (short_table, root_entries) = (u32::from(le16(boot, 22)), le16(boot, 17));
    let fat32 = short_table == 0;
    // Bit 7 of FAT32's flags leaves one table live.
    if sector_bytes != SECTOR_BYTES || copies != FAT_COPIES || fat32 && (le16(boot, 40) & 0x80 != 0 || le16(boot, 42) != 0) {
        return Err(MountError::Unsupported);
    }
    let table_sectors = if fat32 { le32(boot, 36) } else { short_table };
    let volume = match le16(boot, 19) {
        0 => le32(boot, 32),
        short => u32::from(short),
    };
    let root = table_sectors.checked_mul(u32::from(copies)).and_then(|tables| tables.checked_add(u32::from(reserved))).ok_or(MountError::Inconsistent)?;
    let data = root.checked_add(u32::from(root_entries).div_ceil(u32::from(SECTOR_BYTES) / 32)).ok_or(MountError::Inconsistent)?;
    let clusters = volume.checked_sub(data).ok_or(MountError::Inconsistent)? / u32::from(cluster_sectors);
    let kind = match clusters {
        _ if fat32 => FatKind::Fat32,
        0..FAT16_CLUSTERS => FatKind::Fat12,
        FAT16_CLUSTERS..FAT32_CLUSTERS => FatKind::Fat16,
        _ => return Err(MountError::Inconsistent),
    };
    if fat32 != (root_entries == 0) {
        return Err(MountError::Inconsistent);
    }
    layout(partition, Fields {
        kind,
        volume,
        cluster_sectors: u16::from(cluster_sectors),
        reserved,
        table: u32::from(reserved),
        table_sectors,
        data,
        root: if fat32 { Root::Cluster(Cluster(le32(boot, 44))) } else { Root::Sector(root) },
        root_entries,
        clusters,
    })
}

enum Root {
    Cluster(Cluster),
    /// Of the fixed root directory, from the volume's start.
    Sector(u32),
}

/// Sector numbers count from the volume's start.
struct Fields {
    kind: FatKind,
    volume: u32,
    cluster_sectors: u16,
    reserved: u16,
    table: u32,
    table_sectors: u32,
    data: u32,
    root: Root,
    root_entries: u16,
    clusters: u32,
}

fn layout(partition: Sector, fields: Fields) -> Result<Layout, MountError> {
    let entry_bits = match fields.kind {
        FatKind::Fat12 => 12,
        FatKind::Fat16 => 16,
        FatKind::Fat32 | FatKind::ExFat => 32,
    };
    let entries = u64::from(fields.table_sectors) * u64::from(SECTOR_BYTES) * 8 / entry_bits;
    let end = fields.clusters.checked_add(FIRST_CLUSTER).ok_or(MountError::Inconsistent)?;
    if fields.clusters == 0 || entries < u64::from(end) {
        return Err(MountError::Inconsistent);
    }
    let absolute = |sector: u32| partition.0.checked_add(sector).ok_or(MountError::Inconsistent);
    let root = match fields.root {
        Root::Cluster(cluster) if (FIRST_CLUSTER..end).contains(&cluster.0) => cluster,
        Root::Cluster(_) => return Err(MountError::Inconsistent),
        Root::Sector(sector) => Cluster(absolute(sector)?),
    };
    Ok(Layout {
        kind: fields.kind,
        partition: partition,
        volume_sectors: SectorCount(fields.volume),
        sector_bytes: SECTOR_BYTES,
        cluster_sectors: fields.cluster_sectors,
        reserved_sectors: fields.reserved,
        fat_sectors: SectorCount(fields.table_sectors),
        fat_start: Sector(absolute(fields.table)?),
        data_start: Sector(absolute(fields.data)?),
        root,
        root_entries: fields.root_entries,
        clusters: fields.clusters,
        plan: None,
    })
}

fn within(first: u32, count: u32, end: u32) -> Result<(), MountError> {
    match first.checked_add(count) {
        Some(last) if last <= end => Ok(()),
        _ => Err(MountError::Inconsistent),
    }
}

fn read(io: &mut impl SectorIo, control: &FormatControl, sector: Sector, output: &mut BootSector) -> Result<(), MountError> {
    control.checkpoint()?;
    Ok(io.read(sector, output)?)
}

fn signed(sector: &BootSector) -> bool {
    sector[510..] == [0x55, 0xaa]
}
fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}
fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from(le16(bytes, at)) | u32::from(le16(bytes, at + 2)) << 16
}
fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from(le32(bytes, at)) | u64::from(le32(bytes, at + 4)) << 32
}

#[cfg(test)]
#[path = "filesystem_mount_tests.rs"]
mod tests;
