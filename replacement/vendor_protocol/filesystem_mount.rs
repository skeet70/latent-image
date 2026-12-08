//! Mount ordinary FAT16, FAT32 and exFAT media independently of the formatter.
use crate::filesystem_catalog::{next_cluster, Catalog, CatalogError, Drive};
use crate::filesystem_format::{Cluster, Fat32FreeInfo, FatKind, FormatError, Layout, MountedGeometry, Sector, SectorCount};
use crate::filesystem_runtime::SectorIo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MountError {
    Io(FormatError),
    InvalidBootSector,
    UnsupportedGeometry,
    InvalidRegions,
    VolumeExceedsBacking,
    FatTooShort,
    Catalog(CatalogError),
    InvalidBootChecksum,
    BootRegionMismatch,
    InvalidAllocationBitmap,
    FatMirrorMismatch,
    UncleanFat,
    InvalidFsInfo,
    InvalidPartitionTable,
    UnsupportedPartitionType,
    PartitionExceedsBacking,
    MissingPartition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrimaryPartition { First, Second, Third, Fourth }

#[derive(Clone, Copy)]
struct VolumeExtent {
    start: Sector,
    sectors: SectorCount,
}
impl VolumeExtent {
    fn superfloppy(backing: SectorCount) -> Self { Self { start: Sector(0), sectors: backing } }
    fn at(self, relative: u32) -> Result<Sector, MountError> {
        if relative >= self.sectors.0 { return Err(MountError::InvalidRegions); }
        self.start.0.checked_add(relative).map(Sector).ok_or(MountError::InvalidRegions)
    }
}

#[derive(Clone, Copy)]
struct PrimaryEntry {
    kind: u8,
    extent: VolumeExtent,
    end: u32,
}

/// Select one of the four primary entries of an ordinary MBR data disk.
/// Only partition table bytes and its signature are used. GPT and extended
/// tables are unsupported; other nonoverlapping primary entries are opaque.
/// The selected filesystem is determined by its type, with no fallback to
/// another filesystem or to sector zero if its on-media geometry is refused.
pub fn mount_primary_layout(io: &mut impl SectorIo, backing: SectorCount, selected: PrimaryPartition) -> Result<Layout, MountError> {
    if io.sector_bytes() != 512 { return Err(MountError::UnsupportedGeometry); }
    if backing.0 == 0 { return Err(MountError::VolumeExceedsBacking); }
    let mut mbr = [0; 512];
    io.read(Sector(0), &mut mbr).map_err(MountError::Io)?;
    if mbr[510..] != [0x55, 0xaa] { return Err(MountError::InvalidPartitionTable); }
    let mut entries: [Option<PrimaryEntry>; 4] = [None; 4];
    for (index, bytes) in mbr[446..510].chunks_exact(16).enumerate() {
        let kind = bytes[4];
        let start = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let sectors = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        if kind == 0 && start == 0 && sectors == 0 && bytes[0] == 0 { continue; }
        if matches!(kind, 0x05 | 0x0f | 0x85 | 0xee) { return Err(MountError::UnsupportedPartitionType); }
        if !matches!(bytes[0], 0 | 0x80) || kind == 0 || start == 0 || sectors == 0 {
            return Err(MountError::InvalidPartitionTable);
        }
        let end = start.checked_add(sectors).filter(|end| *end <= backing.0)
            .ok_or(MountError::PartitionExceedsBacking)?;
        if entries[..index].iter().flatten().any(|entry| start < entry.end && entry.extent.start.0 < end) {
            return Err(MountError::InvalidPartitionTable);
        }
        entries[index] = Some(PrimaryEntry { kind, extent: VolumeExtent { start: Sector(start), sectors: SectorCount(sectors) }, end });
    }
    let entry = entries[selected as usize].ok_or(MountError::MissingPartition)?;
    match entry.kind {
        0x04 | 0x06 | 0x0e => fat16_in_extent(io, entry.extent),
        0x0b | 0x0c => fat32_in_extent(io, entry.extent),
        0x07 => exfat_in_extent(io, entry.extent),
        _ => Err(MountError::UnsupportedPartitionType),
    }
}

pub fn mount_primary<I: SectorIo>(io: &mut I, backing: SectorCount, selected: PrimaryPartition, drive: Drive) -> Result<Catalog<'_, I>, MountError> {
    let layout = mount_primary_layout(io, backing, selected)?;
    Catalog::new(io, layout, drive).map_err(MountError::Catalog)
}

/// Decode the layout of a FAT16 superfloppy with two FAT copies and 512-byte sectors.
/// `backing` is the trusted accessible sector count, not a number read from the BPB.
/// Only the boot sector is read; this checks geometry, not FAT or directory consistency.
/// No writes or flushes occur, including on refusal.
pub fn mount_fat16_layout(io: &mut impl SectorIo, backing: SectorCount) -> Result<Layout, MountError> {
    fat16_in_extent(io, VolumeExtent::superfloppy(backing))
}

fn fat16_in_extent(io: &mut impl SectorIo, extent: VolumeExtent) -> Result<Layout, MountError> {
    if io.sector_bytes() != 512 { return Err(MountError::UnsupportedGeometry); }
    if extent.sectors.0 == 0 { return Err(MountError::VolumeExceedsBacking); }
    let mut boot = [0; 512];
    io.read(extent.start, &mut boot).map_err(MountError::Io)?;
    if boot[510..] != [0x55, 0xaa] { return Err(MountError::InvalidBootSector); }
    let word = |at: usize| u16::from_le_bytes([boot[at], boot[at + 1]]);
    let dword = |at: usize| u32::from_le_bytes(boot[at..at + 4].try_into().unwrap());
    let cluster_sectors = u16::from(boot[13]);
    let reserved_sectors = word(14);
    let root_entries = word(17);
    let fat_sectors = u32::from(word(22));
    // FAT16's root directory is a fixed sector region, not a data cluster.
    if word(11) != 512 || !cluster_sectors.is_power_of_two() || boot[16] != 2
        || reserved_sectors == 0 || root_entries == 0 || fat_sectors == 0 || dword(28) != extent.start.0 {
        return Err(MountError::UnsupportedGeometry);
    }
    let volume_sectors = match (word(19), dword(32)) {
        (0, n) if n != 0 => n,
        (n, 0) if n != 0 => u32::from(n),
        _ => return Err(MountError::InvalidBootSector),
    };
    if volume_sectors > extent.sectors.0 { return Err(MountError::VolumeExceedsBacking); }
    let fat_start = u32::from(reserved_sectors);
    let root = fat_sectors.checked_mul(2).and_then(|n| fat_start.checked_add(n))
        .ok_or(MountError::InvalidRegions)?;
    let root_sectors = (u32::from(root_entries) * 32).div_ceil(512);
    let data_start = root.checked_add(root_sectors).ok_or(MountError::InvalidRegions)?;
    let data_sectors = volume_sectors.checked_sub(data_start).filter(|n| *n != 0)
        .ok_or(MountError::InvalidRegions)?;
    let clusters = data_sectors / u32::from(cluster_sectors);
    // FAT type is determined by the data cluster count, not the filesystem label.
    if !(4085..65525).contains(&clusters) { return Err(MountError::UnsupportedGeometry); }
    let fat_entries = fat_sectors.checked_mul(512 / 2).ok_or(MountError::InvalidRegions)?;
    let required = clusters.checked_add(2).ok_or(MountError::InvalidRegions)?;
    if fat_entries < required { return Err(MountError::FatTooShort); }
    Ok(Layout::from_mounted(MountedGeometry {
        kind: FatKind::Fat16, partition: extent.start, volume_sectors: SectorCount(volume_sectors),
        sector_bytes: 512, cluster_sectors, reserved_sectors, fat_sectors: SectorCount(fat_sectors),
        fat_start: extent.at(fat_start)?, data_start: extent.at(data_start)?,
        root: Cluster(extent.at(root)?.0), root_entries, clusters, fat32_fsinfo: None,
    }))
}

/// Return a catalog for an ordinary FAT16 volume, with the same read-only mount checks.
pub fn mount_fat16<I: SectorIo>(io: &mut I, backing: SectorCount, drive: Drive) -> Result<Catalog<'_, I>, MountError> {
    let layout = mount_fat16_layout(io, backing)?;
    Catalog::new(io, layout, drive).map_err(MountError::Catalog)
}

/// Decode a standard FAT32 superfloppy with 512-byte sectors, two mirrored FATs
/// and a valid primary FSInfo sector. The mount reads both entire FAT copies
/// once to compare them and validate any known free count, then checks the
/// bounded root chain. This is not a whole-volume consistency check or repair.
/// Neither success nor refusal writes or flushes the medium.
pub fn mount_fat32_layout(io: &mut impl SectorIo, backing: SectorCount) -> Result<Layout, MountError> {
    fat32_in_extent(io, VolumeExtent::superfloppy(backing))
}

fn fat32_in_extent(io: &mut impl SectorIo, extent: VolumeExtent) -> Result<Layout, MountError> {
    if io.sector_bytes() != 512 { return Err(MountError::UnsupportedGeometry); }
    if extent.sectors.0 == 0 { return Err(MountError::VolumeExceedsBacking); }
    let mut boot = [0; 512];
    io.read(extent.start, &mut boot).map_err(MountError::Io)?;
    if boot[510..] != [0x55, 0xaa] || !(boot[0] == 0xe9 || boot[0] == 0xeb && boot[2] == 0x90) {
        return Err(MountError::InvalidBootSector);
    }
    let word = |at: usize| u16::from_le_bytes(boot[at..at + 2].try_into().unwrap());
    let dword = |at: usize| u32::from_le_bytes(boot[at..at + 4].try_into().unwrap());
    let cluster_sectors = u16::from(boot[13]);
    let reserved_sectors = word(14);
    let fat_sectors = dword(36);
    let root = dword(44);
    let fsinfo = word(48);
    let backup = word(50);
    let volume_sectors = dword(32);
    // Require FAT32 0.0, short ordinary FAT32 cluster sizes, and no
    // active-FAT selection.
    if word(11) != 512 || !cluster_sectors.is_power_of_two() || cluster_sectors > 64 ||
        boot[16] != 2 || word(17) != 0 || word(19) != 0 || word(22) != 0 ||
        dword(28) != extent.start.0 || word(40) != 0 || word(42) != 0 ||
        !(boot[21] == 0xf0 || boot[21] >= 0xf8) {
        return Err(MountError::UnsupportedGeometry);
    }
    if volume_sectors > extent.sectors.0 { return Err(MountError::VolumeExceedsBacking); }
    if reserved_sectors == 0 || fat_sectors == 0 || fsinfo == 0 || fsinfo >= reserved_sectors ||
        (backup != 0 && backup != u16::MAX && (backup >= reserved_sectors || backup == fsinfo)) {
        return Err(MountError::InvalidRegions);
    }
    let fat_start = u32::from(reserved_sectors);
    let data_start = fat_sectors.checked_mul(2).and_then(|n| fat_start.checked_add(n))
        .ok_or(MountError::InvalidRegions)?;
    let data_sectors = volume_sectors.checked_sub(data_start).filter(|n| *n != 0)
        .ok_or(MountError::InvalidRegions)?;
    let clusters = data_sectors / u32::from(cluster_sectors);
    if !(65525..=0x0fff_ffee).contains(&clusters) { return Err(MountError::UnsupportedGeometry); }
    if !(2..=clusters + 1).contains(&root) { return Err(MountError::InvalidRegions); }
    if u64::from(fat_sectors) * 128 < u64::from(clusters) + 2 { return Err(MountError::FatTooShort); }
    let fat_start = extent.at(fat_start)?.0;
    let data_start = extent.at(data_start)?;
    let fsinfo = extent.at(u32::from(fsinfo))?;
    let mut primary = [0; 512];
    io.read(fsinfo, &mut primary).map_err(MountError::Io)?;
    let info = Fat32FreeInfo::decode(&primary, clusters).ok_or(MountError::InvalidFsInfo)?;
    if backup != 0 && backup != u16::MAX {
        io.read(extent.at(u32::from(backup))?, &mut primary).map_err(MountError::Io)?;
        if primary[510..] != [0x55, 0xaa] || primary[11..64] != boot[11..64] {
            return Err(MountError::BootRegionMismatch);
        }
    }

    let mut mirror = [0; 512];
    let mut free = 0;
    for page in 0..fat_sectors {
        io.read(Sector(fat_start + page), &mut primary).map_err(MountError::Io)?;
        io.read(Sector(fat_start + fat_sectors + page), &mut mirror).map_err(MountError::Io)?;
        if primary != mirror { return Err(MountError::FatMirrorMismatch); }
        if page == 0 {
            let media = u32::from_le_bytes(primary[..4].try_into().unwrap()) & 0x0fff_ffff;
            let status = u32::from_le_bytes(primary[4..8].try_into().unwrap()) & 0x0fff_ffff;
            if media != 0x0fff_ff00 | u32::from(boot[21]) || status < 0x0fff_fff8 {
                return Err(MountError::UncleanFat);
            }
        }
        if info.free.is_some() {
            let first = u64::from(page) * 128;
            for (index, bytes) in primary.chunks_exact(4).enumerate() {
                if (2..=u64::from(clusters) + 1).contains(&(first + index as u64)) &&
                    u32::from_le_bytes(bytes.try_into().unwrap()) & 0x0fff_ffff == 0 {
                    free += 1;
                }
            }
        }
    }
    if info.free.is_some_and(|count| count != free) { return Err(MountError::InvalidFsInfo); }
    let layout = Layout::from_mounted(MountedGeometry {
        kind: FatKind::Fat32, partition: extent.start, volume_sectors: SectorCount(volume_sectors),
        sector_bytes: 512, cluster_sectors, reserved_sectors, fat_sectors: SectorCount(fat_sectors),
        fat_start: Sector(fat_start), data_start, root: Cluster(root),
        root_entries: 0, clusters, fat32_fsinfo: Some(fsinfo),
    });
    checked_chain(io, &layout, layout.root, clusters)?;
    Ok(layout)
}

pub fn mount_fat32<I: SectorIo>(io: &mut I, backing: SectorCount, drive: Drive) -> Result<Catalog<'_, I>, MountError> {
    let layout = mount_fat32_layout(io, backing)?;
    Catalog::new(io, layout, drive).map_err(MountError::Catalog)
}

fn check_exfat_boot_identity(boot: &[u8; 512]) -> Result<(), MountError> {
    if boot[..3] != [0xeb, 0x76, 0x90] || &boot[3..11] != b"EXFAT   " ||
        boot[11..64].iter().any(|byte| *byte != 0) || boot[510..] != [0x55, 0xaa] {
        return Err(MountError::InvalidBootSector);
    }
    Ok(())
}

// exFAT specification §3.4: the first eleven sectors are checksummed, apart
// from the mutable VolumeFlags and PercentInUse bytes in the boot sector.
fn check_exfat_boot_region(io: &mut impl SectorIo, start: u32, boot: &[u8; 512]) -> Result<(), MountError> {
    let mut sum = 0u32;
    for (offset, byte) in boot.iter().enumerate() {
        if !matches!(offset, 106 | 107 | 112) { sum = sum.rotate_right(1).wrapping_add(u32::from(*byte)); }
    }
    let mut sector = [0; 512];
    for offset in 1..11 {
        io.read(Sector(start + offset), &mut sector).map_err(MountError::Io)?;
        if offset <= 8 && sector[508..] != [0, 0, 0x55, 0xaa] {
            return Err(MountError::InvalidBootSector);
        }
        for byte in &sector { sum = sum.rotate_right(1).wrapping_add(u32::from(*byte)); }
    }
    io.read(Sector(start + 11), &mut sector).map_err(MountError::Io)?;
    if sector.chunks_exact(4).any(|word| word != sum.to_le_bytes()) {
        return Err(MountError::InvalidBootChecksum);
    }
    Ok(())
}

// Bound walks by the declared number of clusters, detecting cycles early
// with Brent's algorithm and no retained cluster list or extra FAT reads.
fn checked_chain(io: &mut impl SectorIo, layout: &Layout, first: Cluster, limit: u32)
    -> Result<(u32, Cluster), MountError> {
    let (mut current, mut anchor) = (first, first);
    let (mut span, mut power) = (0u32, 1u32);
    for count in 1..=limit {
        let Some(next) = next_cluster(io, layout, current).map_err(MountError::Catalog)? else {
            return Ok((count, current));
        };
        span += 1;
        if next == anchor { return Err(MountError::Catalog(CatalogError::CorruptChain)); }
        if span == power {
            anchor = next;
            span = 0;
            power = power.saturating_mul(2);
        }
        current = next;
    }
    Err(MountError::Catalog(CatalogError::CorruptChain))
}

/// Decode a clean exFAT 1.00 superfloppy with 512-byte sectors and one FAT.
/// `backing` is the trusted accessible sector count. Validate both boot regions,
/// declared geometry and the root and active bitmap FAT chains. This is not
/// directory/file consistency checking, bitmap reconciliation or repair.
/// Neither successful nor refused mounts write or flush sectors.
pub fn mount_exfat_layout(io: &mut impl SectorIo, backing: SectorCount) -> Result<Layout, MountError> {
    exfat_in_extent(io, VolumeExtent::superfloppy(backing))
}

fn exfat_in_extent(io: &mut impl SectorIo, extent: VolumeExtent) -> Result<Layout, MountError> {
    if io.sector_bytes() != 512 { return Err(MountError::UnsupportedGeometry); }
    if extent.sectors.0 < 24 { return Err(MountError::VolumeExceedsBacking); }
    let mut boot = [0; 512];
    io.read(extent.start, &mut boot).map_err(MountError::Io)?;
    check_exfat_boot_identity(&boot)?;
    let word = |at: usize| u16::from_le_bytes(boot[at..at + 2].try_into().unwrap());
    let dword = |at: usize| u32::from_le_bytes(boot[at..at + 4].try_into().unwrap());
    let qword = |at: usize| u64::from_le_bytes(boot[at..at + 8].try_into().unwrap());
    // The writer has no TexFAT or dirty-media recovery.
    // Layout's u16 cluster sector count cannot represent the 32 MiB option.
    if qword(64) != u64::from(extent.start.0) || word(104) != 0x0100 || word(106) & 0xf != 0 ||
        boot[108] != 9 || boot[109] > 15 || boot[110] != 1 ||
        (boot[112] > 100 && boot[112] != 0xff) {
        return Err(MountError::UnsupportedGeometry);
    }
    let volume_sectors = qword(72);
    if volume_sectors > u64::from(extent.sectors.0) { return Err(MountError::VolumeExceedsBacking); }
    let volume_sectors = volume_sectors as u32;
    let cluster_sectors = 1u16 << boot[109];
    let fat_start = dword(80);
    let fat_sectors = dword(84);
    let data_start = dword(88);
    let clusters = dword(92);
    let root = dword(96);
    if volume_sectors < 2048 || fat_start < 24 || fat_sectors == 0 ||
        fat_start.checked_add(fat_sectors).is_none_or(|end| end > data_start) ||
        data_start >= volume_sectors || clusters == 0 || clusters > u32::MAX - 10 ||
        clusters != (volume_sectors - data_start) / u32::from(cluster_sectors) ||
        !(2..=clusters + 1).contains(&root) {
        return Err(MountError::InvalidRegions);
    }
    if u64::from(fat_sectors) * (512 / 4) < u64::from(clusters) + 2 {
        return Err(MountError::FatTooShort);
    }
    check_exfat_boot_region(io, extent.start.0, &boot)?;
    let mut backup = [0; 512];
    let backup_start = extent.at(12)?;
    io.read(backup_start, &mut backup).map_err(MountError::Io)?;
    check_exfat_boot_identity(&backup)?;
    check_exfat_boot_region(io, backup_start.0, &backup)?;
    // Compare identity/geometry, not mutable flags and percent-in-use whose
    // backup values are explicitly stale. Boot code is not used for mounting.
    if boot[64..106] != backup[64..106] || boot[108..112] != backup[108..112] {
        return Err(MountError::BootRegionMismatch);
    }
    let layout = Layout::from_mounted(MountedGeometry {
        kind: FatKind::ExFat, partition: extent.start, volume_sectors: SectorCount(volume_sectors),
        sector_bytes: 512, cluster_sectors, reserved_sectors: 0, fat_sectors: SectorCount(fat_sectors),
        fat_start: extent.at(fat_start)?, data_start: extent.at(data_start)?, root: Cluster(root),
        root_entries: 0, clusters, fat32_fsinfo: None,
    });
    let (_, root_tail) = checked_chain(io, &layout, layout.root, clusters)?;
    let bitmap = Catalog::new(io, layout, Drive::parse(b'A').unwrap()).map_err(MountError::Catalog)?
        .mount_allocation_bitmap().map_err(MountError::Catalog)?;
    if bitmap.bitmap_bytes != u64::from(clusters).div_ceil(8) ||
        !(2..=clusters + 1).contains(&bitmap.bitmap_first.0) {
        return Err(MountError::InvalidAllocationBitmap);
    }
    let bitmap_clusters = bitmap.bitmap_bytes.div_ceil(u64::from(cluster_sectors) * 512) as u32;
    let (actual, bitmap_tail) = checked_chain(io, &layout, bitmap.bitmap_first, bitmap_clusters)?;
    // Terminating FAT chains intersect exactly when they share their tail.
    if actual != bitmap_clusters || root_tail == bitmap_tail {
        return Err(MountError::InvalidAllocationBitmap);
    }
    Ok(layout)
}

/// Return a catalog after the same read-only exFAT mount checks.
pub fn mount_exfat<I: SectorIo>(io: &mut I, backing: SectorCount, drive: Drive) -> Result<Catalog<'_, I>, MountError> {
    let layout = mount_exfat_layout(io, backing)?;
    Catalog::new(io, layout, drive).map_err(MountError::Catalog)
}

#[cfg(test)]
#[path = "filesystem_mount_tests.rs"]
mod tests;
