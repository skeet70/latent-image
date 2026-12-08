//! Mount ordinary FAT16 media from the BPB, independently of the formatter.
use crate::filesystem_catalog::{Catalog, CatalogError, Drive};
use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, MountedGeometry, Sector, SectorCount};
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
}

/// Decode the layout of a FAT16 superfloppy with two FAT copies and 512-byte sectors.
/// `backing` is the trusted accessible sector count, not a number read from the BPB.
/// Only the boot sector is read; this checks geometry, not FAT or directory consistency.
/// No writes or flushes occur, including on refusal.
pub fn mount_fat16_layout(io: &mut impl SectorIo, backing: SectorCount) -> Result<Layout, MountError> {
    if io.sector_bytes() != 512 { return Err(MountError::UnsupportedGeometry); }
    if backing.0 == 0 { return Err(MountError::VolumeExceedsBacking); }
    let mut boot = [0; 512];
    io.read(Sector(0), &mut boot).map_err(MountError::Io)?;
    if boot[510..] != [0x55, 0xaa] { return Err(MountError::InvalidBootSector); }
    let word = |at: usize| u16::from_le_bytes([boot[at], boot[at + 1]]);
    let dword = |at: usize| u32::from_le_bytes(boot[at..at + 4].try_into().unwrap());
    let cluster_sectors = u16::from(boot[13]);
    let reserved_sectors = word(14);
    let root_entries = word(17);
    let fat_sectors = u32::from(word(22));
    // FAT16 has a fixed root directory and a 16-bit FAT length. The existing
    // writer mirrors exactly two FATs. This entry does not locate partitions.
    if word(11) != 512 || !cluster_sectors.is_power_of_two() || boot[16] != 2
        || reserved_sectors == 0 || root_entries == 0 || fat_sectors == 0 || dword(28) != 0 {
        return Err(MountError::UnsupportedGeometry);
    }
    let volume_sectors = match (word(19), dword(32)) {
        (0, n) if n != 0 => n,
        (n, 0) if n != 0 => u32::from(n),
        _ => return Err(MountError::InvalidBootSector),
    };
    if volume_sectors > backing.0 { return Err(MountError::VolumeExceedsBacking); }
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
        kind: FatKind::Fat16, partition: Sector(0), volume_sectors: SectorCount(volume_sectors),
        sector_bytes: 512, cluster_sectors, reserved_sectors, fat_sectors: SectorCount(fat_sectors),
        fat_start: Sector(fat_start), data_start: Sector(data_start), root: Cluster(root), root_entries, clusters,
    }))
}

/// Return a catalog for an ordinary FAT16 volume, with the same read-only mount checks.
pub fn mount_fat16<I: SectorIo>(io: &mut I, backing: SectorCount, drive: Drive) -> Result<Catalog<'_, I>, MountError> {
    let layout = mount_fat16_layout(io, backing)?;
    Catalog::new(io, layout, drive).map_err(MountError::Catalog)
}

#[cfg(test)]
#[path = "filesystem_mount_tests.rs"]
mod tests;
