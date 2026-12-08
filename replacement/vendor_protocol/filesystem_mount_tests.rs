use super::*;

struct BootIo {
    boot: [u8; 512],
    bytes: u16,
    fail: bool,
    reads: u32,
}
impl BootIo {
    fn fixture() -> Self {
        let mut io = Self { boot: [0; 512], bytes: 512, fail: false, reads: 0 };
        io.word(11, 512);
        io.boot[13] = 2;
        io.word(14, 1);
        io.boot[16] = 2;
        io.word(17, 512);
        io.word(19, 10074);
        io.word(22, 20);
        io.boot[510..].copy_from_slice(&[0x55, 0xaa]);
        io
    }
    fn word(&mut self, at: usize, value: u16) { self.boot[at..at + 2].copy_from_slice(&value.to_le_bytes()); }
    fn dword(&mut self, at: usize, value: u32) { self.boot[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
    fn mount(&mut self, backing: u32) -> Result<Layout, MountError> {
        mount_fat16(self, SectorCount(backing), Drive::parse(b'A').unwrap()).map(|catalog| catalog.layout())
    }
}
impl SectorIo for BootIo {
    fn sector_bytes(&self) -> u16 { self.bytes }
    fn read(&mut self, sector: Sector, out: &mut [u8]) -> Result<(), FormatError> {
        assert_eq!(sector, Sector(0));
        self.reads += 1;
        if self.fail { return Err(FormatError::Device(3)); }
        out.copy_from_slice(&self.boot);
        Ok(())
    }
    fn write(&mut self, _: Sector, _: &[u8]) -> Result<(), FormatError> { panic!("mount wrote media") }
    fn flush(&mut self) -> Result<(), FormatError> { panic!("mount flushed media") }
}

#[test]
fn geometry_bounds_use_declared_volume_and_complete_clusters() {
    let mut io = BootIo::fixture();
    let layout = io.mount(11000).unwrap();
    assert_eq!(io.reads, 1);
    assert_eq!(layout.kind, FatKind::Fat16);
    assert_eq!(layout.partition, Sector(0));
    assert_eq!(layout.fat_start, Sector(1));
    assert_eq!(layout.fat_sectors, SectorCount(20));
    assert_eq!(layout.root, Cluster(41));
    assert_eq!(layout.root_entries, 512);
    assert_eq!(layout.data_start, Sector(73));
    assert_eq!(layout.cluster_sectors, 2);
    assert_eq!(layout.volume_sectors, SectorCount(10074));
    assert_eq!(layout.clusters, 5000);
    assert_eq!(crate::filesystem_catalog::cluster_sector(&layout, Cluster(5001)), Ok(Sector(10071)));
    assert_eq!(crate::filesystem_catalog::cluster_sector(&layout, Cluster(5002)), Err(CatalogError::CorruptChain));

    // A non-sector-aligned fixed root still occupies complete sectors.
    io.word(17, 513);
    assert_eq!(io.mount(11000).unwrap().data_start, Sector(74));
}

#[test]
fn rejects_unsigned_and_unsupported_boot_shapes() {
    let mut io = BootIo::fixture();
    io.boot[510] = 0;
    assert_eq!(io.mount(11000), Err(MountError::InvalidBootSector));
    for (at, value) in [(11, 2048), (14, 0), (17, 0), (22, 0)] {
        let mut io = BootIo::fixture();
        io.word(at, value);
        assert_eq!(io.mount(11000), Err(MountError::UnsupportedGeometry));
    }
    for (at, value) in [(13, 0), (13, 3), (16, 1), (16, 3), (28, 1)] {
        let mut io = BootIo::fixture();
        io.boot[at] = value;
        assert_eq!(io.mount(11000), Err(MountError::UnsupportedGeometry));
    }
    let mut io = BootIo::fixture();
    io.bytes = 2048;
    assert_eq!(io.mount(11000), Err(MountError::UnsupportedGeometry));
    assert_eq!(io.reads, 0);
    let mut io = BootIo::fixture();
    io.word(19, 0);
    assert_eq!(io.mount(11000), Err(MountError::InvalidBootSector));
    io.word(19, 10074);
    io.dword(32, 10074);
    assert_eq!(io.mount(11000), Err(MountError::InvalidBootSector));
}

#[test]
fn rejects_short_fat_backing_and_out_of_volume_regions() {
    let mut io = BootIo::fixture();
    assert_eq!(io.mount(0), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.reads, 0);
    assert_eq!(io.mount(10073), Err(MountError::VolumeExceedsBacking));
    io.word(22, 19);
    assert_eq!(io.mount(11000), Err(MountError::FatTooShort));
    let mut io = BootIo::fixture();
    // 20 FAT sectors store 5120 entries; 5119 data clusters need 5121 entries.
    io.word(19, 73 + 5119 * 2);
    assert_eq!(io.mount(11000), Err(MountError::FatTooShort));
    io.word(19, 73 + 5118 * 2);
    assert_eq!(io.mount(11000).unwrap().clusters, 5118);
    for total in [1, 40, 41, 72, 73] {
        let mut io = BootIo::fixture();
        io.word(19, total);
        assert_eq!(io.mount(11000), Err(MountError::InvalidRegions));
    }
    let mut io = BootIo::fixture();
    io.word(19, 0);
    io.dword(32, u32::MAX);
    assert_eq!(io.mount(11000), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.mount(u32::MAX), Err(MountError::UnsupportedGeometry));
}

#[test]
fn checks_fat16_cluster_class_and_preserves_read_error() {
    let mut io = BootIo::fixture();
    io.word(22, 256);
    io.word(19, 0);
    for (count, accepted) in [(4084, false), (4085, true), (65524, true), (65525, false)] {
        let total = 545 + count * 2;
        io.dword(32, total);
        let result = io.mount(total);
        if accepted { assert_eq!(result.unwrap().clusters, count); }
        else { assert_eq!(result, Err(MountError::UnsupportedGeometry)); }
    }
    io.fail = true;
    assert_eq!(io.mount(11000), Err(MountError::Io(FormatError::Device(3))));
}

// In-memory sectors only: ordinary geometry from the independent 16 MiB
// fixture. Sparse storage keeps each defensive test bounded and isolated.
struct ExfatIo {
    sectors: std::collections::BTreeMap<u32, [u8; 512]>,
    bytes: u16,
    backing: u32,
    reads: u32,
    fail: Option<u32>,
}
const EXFAT_VOLUME: u32 = 32768;
const EXFAT_FAT: u32 = 2048;
const EXFAT_HEAP: u32 = 4096;
const EXFAT_CLUSTERS: u32 = 14336;
const EXFAT_ROOT: u32 = 10;
const ROOT_NEXT: u32 = 12;
const BITMAP_ROOT_SECTOR: u32 = EXFAT_HEAP + (ROOT_NEXT - 2) * 2;

impl ExfatIo {
    fn fixture() -> Self {
        let mut io = Self { sectors: std::collections::BTreeMap::new(), bytes: 512,
            backing: EXFAT_VOLUME + 32, reads: 0, fail: None };
        let boot = io.sector(0);
        boot[..11].copy_from_slice(b"\xeb\x76\x90EXFAT   ");
        boot[72..80].copy_from_slice(&u64::from(EXFAT_VOLUME).to_le_bytes());
        boot[80..84].copy_from_slice(&EXFAT_FAT.to_le_bytes());
        boot[84..88].copy_from_slice(&120u32.to_le_bytes());
        boot[88..92].copy_from_slice(&EXFAT_HEAP.to_le_bytes());
        boot[92..96].copy_from_slice(&EXFAT_CLUSTERS.to_le_bytes());
        boot[96..100].copy_from_slice(&EXFAT_ROOT.to_le_bytes());
        boot[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        boot[108..113].copy_from_slice(&[9, 1, 1, 0x80, 0xff]);
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        for sector in 1..=8 { io.sector(sector)[508..].copy_from_slice(&[0, 0, 0x55, 0xaa]); }
        io.mirror_boot();
        // Root and bitmap both have non-contiguous two-cluster chains. Place
        // the bitmap directory record in the second root cluster.
        io.fat(EXFAT_ROOT, ROOT_NEXT);
        io.fat(ROOT_NEXT, u32::MAX);
        io.fat(2, 5);
        io.fat(5, u32::MAX);
        for sector in EXFAT_HEAP + (EXFAT_ROOT - 2) * 2..EXFAT_HEAP + (EXFAT_ROOT - 2) * 2 + 2 {
            for entry in io.sector(sector).chunks_exact_mut(32) { entry[0] = 0x05; }
        }
        let record = io.sector(BITMAP_ROOT_SECTOR);
        record[0] = 0x81;
        record[20..24].copy_from_slice(&2u32.to_le_bytes());
        record[24..32].copy_from_slice(&1792u64.to_le_bytes());
        io
    }
    fn sector(&mut self, sector: u32) -> &mut [u8; 512] {
        self.sectors.entry(sector).or_insert([0; 512])
    }
    fn fat(&mut self, cluster: u32, next: u32) {
        let at = cluster * 4;
        let offset = (at % 512) as usize;
        self.sector(EXFAT_FAT + at / 512)[offset..offset + 4].copy_from_slice(&next.to_le_bytes());
    }
    fn checksum(&mut self, start: u32) {
        let mut sum = 0u32;
        for sector in start..start + 11 {
            for (offset, byte) in self.sector(sector).iter().enumerate() {
                if sector == start && matches!(offset, 106 | 107 | 112) { continue; }
                sum = ((sum >> 1) | (sum << 31)).wrapping_add(u32::from(*byte));
            }
        }
        for word in self.sector(start + 11).chunks_exact_mut(4) { word.copy_from_slice(&sum.to_le_bytes()); }
    }
    fn mirror_boot(&mut self) {
        for sector in 0..11 { let source = *self.sector(sector); *self.sector(sector + 12) = source; }
        self.checksum(0);
        self.checksum(12);
    }
    fn mount(&mut self) -> Result<Layout, MountError> {
        let backing = SectorCount(self.backing);
        mount_exfat_layout(self, backing)
    }
}
impl SectorIo for ExfatIo {
    fn sector_bytes(&self) -> u16 { self.bytes }
    fn read(&mut self, sector: Sector, out: &mut [u8]) -> Result<(), FormatError> {
        self.reads += 1;
        assert!(sector.0 < self.backing, "mount read outside trusted backing");
        assert_eq!(out.len(), 512);
        if self.fail == Some(sector.0) { return Err(FormatError::Device(7)); }
        if let Some(bytes) = self.sectors.get(&sector.0) { out.copy_from_slice(bytes); }
        else { out.fill(0); }
        Ok(())
    }
    fn write(&mut self, _: Sector, _: &[u8]) -> Result<(), FormatError> { panic!("mount wrote media") }
    fn flush(&mut self) -> Result<(), FormatError> { panic!("mount flushed media") }
}

#[test]
fn exfat_mount_reads_real_geometry_and_fragmented_system_chains() {
    let mut io = ExfatIo::fixture();
    // These excluded backup fields may be stale, including volume flags.
    io.sector(12)[106] = 0x0e;
    io.sector(12)[112] = 91;
    let drive = Drive::parse(b'B').unwrap();
    let mut catalog = mount_exfat(&mut io, SectorCount(EXFAT_VOLUME), drive).unwrap();
    let layout = catalog.layout();
    assert_eq!(catalog.current_drive(), drive);
    assert_eq!(layout.kind, FatKind::ExFat);
    assert_eq!(layout.partition, Sector(0));
    assert_eq!(layout.sector_bytes, 512);
    assert_eq!(layout.cluster_sectors, 2);
    assert_eq!(layout.volume_sectors, SectorCount(EXFAT_VOLUME));
    assert_eq!(layout.fat_start, Sector(EXFAT_FAT));
    assert_eq!(layout.fat_sectors, SectorCount(120));
    assert_eq!(layout.data_start, Sector(EXFAT_HEAP));
    assert_eq!(layout.root, Cluster(EXFAT_ROOT));
    assert_eq!(layout.root_entries, 0);
    assert_eq!(layout.clusters, EXFAT_CLUSTERS);
    let bitmap = catalog.allocation_bitmap().unwrap().unwrap();
    assert_eq!((bitmap.bitmap_first, bitmap.bitmap_bytes), (Cluster(2), 1792));
}

#[test]
fn exfat_mount_rejects_unsupported_media_without_trusting_boot_geometry() {
    let mut io = ExfatIo::fixture();
    io.backing = 23;
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.reads, 0);
    io.backing = EXFAT_VOLUME;
    io.bytes = 2048;
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    assert_eq!(io.reads, 0);
    io.bytes = 512;
    io.backing = EXFAT_VOLUME - 1;
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.reads, 1);
    let mut io = ExfatIo::fixture();
    io.sector(0)[72..80].copy_from_slice(&(u64::from(u32::MAX) + 1).to_le_bytes());
    io.backing = u32::MAX;
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
    for (offset, value) in [(64, 1), (104, 1), (106, 1), (106, 2), (106, 4), (106, 8),
                            (108, 10), (109, 16), (110, 2), (112, 101)] {
        let mut io = ExfatIo::fixture();
        io.sector(0)[offset] = value;
        io.mirror_boot();
        assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry), "field {offset}");
    }
}

#[test]
fn exfat_mount_checks_region_arithmetic_fat_capacity_and_root_bounds() {
    for (offset, value, expected) in [
        (80, 23u32, MountError::InvalidRegions),
        (84, 0, MountError::InvalidRegions),
        (84, u32::MAX, MountError::InvalidRegions),
        (88, EXFAT_FAT, MountError::InvalidRegions),
        (88, EXFAT_VOLUME, MountError::InvalidRegions),
        (92, EXFAT_CLUSTERS - 1, MountError::InvalidRegions),
        (92, u32::MAX, MountError::InvalidRegions),
        (96, 1, MountError::InvalidRegions),
        (96, EXFAT_CLUSTERS + 2, MountError::InvalidRegions),
        (84, 112, MountError::FatTooShort),
    ] {
        let mut io = ExfatIo::fixture();
        io.sector(0)[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        io.mirror_boot();
        assert_eq!(io.mount(), Err(expected), "field {offset}");
        assert_eq!(io.reads, 1, "invalid geometry must not be used for later reads");
    }
}

#[test]
fn exfat_mount_checks_both_boot_regions_and_every_checksum_word() {
    for (sector, offset, value, expected) in [
        (0, 3, 0, MountError::InvalidBootSector),
        (0, 11, 1, MountError::InvalidBootSector),
        (0, 510, 0, MountError::InvalidBootSector),
        (1, 508, 1, MountError::InvalidBootSector),
        (12, 510, 0, MountError::InvalidBootSector),
        (13, 508, 1, MountError::InvalidBootSector),
        (9, 0, 1, MountError::InvalidBootChecksum),
        (21, 0, 1, MountError::InvalidBootChecksum),
    ] {
        let mut io = ExfatIo::fixture();
        io.sector(sector)[offset] = value;
        assert_eq!(io.mount(), Err(expected), "sector {sector}, byte {offset}");
    }
    for sector in [11, 23] {
        let mut io = ExfatIo::fixture();
        io.sector(sector)[511] ^= 1;
        assert_eq!(io.mount(), Err(MountError::InvalidBootChecksum));
    }
    let mut io = ExfatIo::fixture();
    io.sector(12)[100] = 1; // Distinct serial, independently checksummed.
    io.checksum(12);
    assert_eq!(io.mount(), Err(MountError::BootRegionMismatch));
    let mut io = ExfatIo::fixture();
    io.fail = Some(22);
    assert_eq!(io.mount(), Err(MountError::Io(FormatError::Device(7))));
}

#[test]
fn exfat_mount_refuses_bad_root_and_bitmap_metadata_or_chains() {
    let chain_error = MountError::Catalog(CatalogError::CorruptChain);
    let entry_error = MountError::Catalog(CatalogError::CorruptEntry);
    for next in [0, EXFAT_CLUSTERS + 2, EXFAT_ROOT] {
        let mut io = ExfatIo::fixture();
        io.fat(EXFAT_ROOT, next);
        assert_eq!(io.mount(), Err(chain_error));
        assert!(io.reads < 30, "must stop before scanning a bad root");
    }
    let mut io = ExfatIo::fixture();
    io.fat(ROOT_NEXT, EXFAT_ROOT);
    assert_eq!(io.mount(), Err(chain_error));
    assert!(io.reads < 32, "cycle must not traverse the full cluster limit");
    for offset in [0, 1] {
        let mut io = ExfatIo::fixture();
        io.sector(BITMAP_ROOT_SECTOR)[offset] = if offset == 0 { 0 } else { 1 };
        assert_eq!(io.mount(), Err(entry_error));
    }
    let mut io = ExfatIo::fixture();
    io.sector(BITMAP_ROOT_SECTOR).copy_within(0..32, 32);
    assert_eq!(io.mount(), Err(entry_error));
    for length in [0u64, 1791, 1793, u64::MAX] {
        let mut io = ExfatIo::fixture();
        io.sector(BITMAP_ROOT_SECTOR)[24..32].copy_from_slice(&length.to_le_bytes());
        assert_eq!(io.mount(), Err(MountError::InvalidAllocationBitmap));
    }
    let mut io = ExfatIo::fixture();
    io.sector(BITMAP_ROOT_SECTOR)[20..24].copy_from_slice(&(EXFAT_CLUSTERS + 2).to_le_bytes());
    assert_eq!(io.mount(), Err(MountError::InvalidAllocationBitmap));
    let mut io = ExfatIo::fixture();
    io.fat(2, u32::MAX);
    assert_eq!(io.mount(), Err(MountError::InvalidAllocationBitmap)); // short bitmap
    for next in [2, 6, 0] {
        let mut io = ExfatIo::fixture();
        io.fat(5, next);
        io.fat(6, u32::MAX);
        assert_eq!(io.mount(), Err(chain_error)); // cycle, excess chain or free cluster
    }
    let mut io = ExfatIo::fixture();
    io.fat(2, ROOT_NEXT);
    assert_eq!(io.mount(), Err(MountError::InvalidAllocationBitmap)); // overlapping system chains
    let mut io = ExfatIo::fixture();
    io.fail = Some(BITMAP_ROOT_SECTOR);
    assert_eq!(io.mount(), Err(MountError::Catalog(CatalogError::Io(FormatError::Device(7)))));
}

const FAT32_FAT: u32 = 32;
const FAT32_FAT_SECTORS: u32 = 512;
const FAT32_DATA: u32 = FAT32_FAT + 2 * FAT32_FAT_SECTORS;
const FAT32_CLUSTERS: u32 = 65525;
const FAT32_VOLUME: u32 = FAT32_DATA + FAT32_CLUSTERS;

struct Fat32Io {
    sparse: ExfatIo,
    writable: bool,
}
impl Fat32Io {
    fn fixture() -> Self {
        let mut io = Self { sparse: ExfatIo { sectors: std::collections::BTreeMap::new(), bytes: 512,
            backing: FAT32_VOLUME, reads: 0, fail: None }, writable: false };
        let boot = io.sparse.sector(0);
        boot[0..3].copy_from_slice(&[0xeb, 0x58, 0x90]);
        boot[11..13].copy_from_slice(&512u16.to_le_bytes());
        boot[13] = 1;
        boot[14..16].copy_from_slice(&(FAT32_FAT as u16).to_le_bytes());
        boot[16] = 2;
        boot[21] = 0xf8;
        boot[32..36].copy_from_slice(&FAT32_VOLUME.to_le_bytes());
        boot[36..40].copy_from_slice(&FAT32_FAT_SECTORS.to_le_bytes());
        boot[44..48].copy_from_slice(&7u32.to_le_bytes());
        boot[48..50].copy_from_slice(&1u16.to_le_bytes());
        boot[50..52].copy_from_slice(&6u16.to_le_bytes());
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        let boot = *boot;
        *io.sparse.sector(6) = boot;
        let info = io.sparse.sector(1);
        info[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        info[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        info[488..492].copy_from_slice(&(FAT32_CLUSTERS - 2).to_le_bytes());
        info[492..496].copy_from_slice(&2u32.to_le_bytes());
        info[508..512].copy_from_slice(&0xaa55_0000u32.to_le_bytes());
        let info = *info;
        *io.sparse.sector(7) = info;
        for (cluster, value) in [(0, 0x0fff_fff8), (1, 0x0fff_ffff), (7, 131), (131, 0x0fff_ffff)] {
            io.fat(cluster, value);
        }
        io
    }
    fn fat(&mut self, cluster: u32, value: u32) {
        for copy in 0..2 {
            let sector = FAT32_FAT + copy * FAT32_FAT_SECTORS + cluster / 128;
            let offset = (cluster % 128 * 4) as usize;
            self.sparse.sector(sector)[offset..offset+4].copy_from_slice(&value.to_le_bytes());
        }
    }
    fn mount(&mut self) -> Result<Layout, MountError> {
        let backing = SectorCount(self.sparse.backing);
        mount_fat32_layout(self, backing)
    }
    fn free_info(&mut self, free: u32, next: u32) {
        let info = self.sparse.sector(1);
        info[488..492].copy_from_slice(&free.to_le_bytes());
        info[492..496].copy_from_slice(&next.to_le_bytes());
    }
    fn read_info(&mut self) -> (u32, u32) {
        let info = self.sparse.sector(1);
        (u32::from_le_bytes(info[488..492].try_into().unwrap()), u32::from_le_bytes(info[492..496].try_into().unwrap()))
    }
}
impl SectorIo for Fat32Io {
    fn sector_bytes(&self) -> u16 { self.sparse.sector_bytes() }
    fn read(&mut self, sector: Sector, out: &mut [u8]) -> Result<(), FormatError> { self.sparse.read(sector, out) }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        assert!(self.writable, "mount wrote media");
        assert!(sector.0 < self.sparse.backing);
        self.sparse.sector(sector.0).copy_from_slice(bytes);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FormatError> { assert!(self.writable, "mount flushed media"); Ok(()) }
}

#[test]
fn fat32_mount_bounds_and_checks_mirrored_fats_and_fragmented_root() {
    let mut io = Fat32Io::fixture();
    let layout = io.mount().unwrap();
    assert_eq!(layout.kind, FatKind::Fat32);
    assert_eq!(layout.partition, Sector(0));
    assert_eq!(layout.volume_sectors, SectorCount(FAT32_VOLUME));
    assert_eq!(layout.fat_start, Sector(FAT32_FAT));
    assert_eq!(layout.fat_sectors, SectorCount(FAT32_FAT_SECTORS));
    assert_eq!(layout.data_start, Sector(FAT32_DATA));
    assert_eq!(layout.root, Cluster(7));
    assert_eq!(layout.clusters, FAT32_CLUSTERS);
    assert_eq!(layout.cluster_sectors, 1);
    assert_eq!(layout.root_entries, 0);
    assert_eq!(io.sparse.reads, 3 + 2 * FAT32_FAT_SECTORS + 2);
    assert_eq!(crate::filesystem_catalog::cluster_sector(&layout, Cluster(FAT32_CLUSTERS + 1)), Ok(Sector(FAT32_VOLUME - 1)));
    assert_eq!(crate::filesystem_catalog::cluster_sector(&layout, Cluster(FAT32_CLUSTERS + 2)), Err(CatalogError::CorruptChain));
}

#[test]
fn fat32_mount_refuses_invalid_geometry_before_reading_declared_regions() {
    for (offset, value, error) in [
        (28, 1, MountError::UnsupportedGeometry), (32, 0, MountError::InvalidRegions),
        (32, FAT32_VOLUME + 1, MountError::VolumeExceedsBacking),
        (32, FAT32_VOLUME - 1, MountError::UnsupportedGeometry),
        (36, u32::MAX, MountError::InvalidRegions), (36, 0, MountError::InvalidRegions),
        (36, 511, MountError::FatTooShort), (44, 1, MountError::InvalidRegions),
        (44, FAT32_CLUSTERS + 2, MountError::InvalidRegions),
    ] {
        let mut io = Fat32Io::fixture();
        io.sparse.sector(0)[offset..offset+4].copy_from_slice(&value.to_le_bytes());
        assert_eq!(io.mount(), Err(error), "field {offset}");
        assert_eq!(io.sparse.reads, 1);
    }
    for (offset, value, error) in [
        (11, 2048, MountError::UnsupportedGeometry), (14, 0, MountError::InvalidRegions),
        (17, 1, MountError::UnsupportedGeometry), (19, 1, MountError::UnsupportedGeometry),
        (22, 1, MountError::UnsupportedGeometry), (40, 0x80, MountError::UnsupportedGeometry),
        (42, 1, MountError::UnsupportedGeometry), (48, 32, MountError::InvalidRegions),
        (50, 1, MountError::InvalidRegions), (50, 32, MountError::InvalidRegions),
    ] {
        let mut io = Fat32Io::fixture();
        io.sparse.sector(0)[offset..offset+2].copy_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
        assert_eq!(io.mount(), Err(error), "field {offset}");
        assert_eq!(io.sparse.reads, 1);
    }
    for (offset, value) in [(13, 3), (13, 128), (16, 1), (16, 3)] {
        let mut io = Fat32Io::fixture();
        io.sparse.sector(0)[offset] = value;
        assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    }
    let mut io = Fat32Io::fixture();
    io.sparse.bytes = 2048;
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    io.sparse.bytes = 512;
    io.sparse.backing = 0;
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.sparse.reads, 0);
}

#[test]
fn fat32_mount_refuses_dirty_mismatched_or_corrupt_metadata() {
    for value in [0x07ff_ffff, 0x0bff_ffff, 0x0fff_fff0] {
        let mut io = Fat32Io::fixture();
        io.fat(1, value);
        assert_eq!(io.mount(), Err(MountError::UncleanFat));
    }
    let mut io = Fat32Io::fixture();
    io.sparse.sector(FAT32_DATA - 1)[511] = 1;
    assert_eq!(io.mount(), Err(MountError::FatMirrorMismatch));
    let mut io = Fat32Io::fixture();
    io.sparse.sector(6)[44] = 9;
    assert_eq!(io.mount(), Err(MountError::BootRegionMismatch));
    for (free, next) in [(FAT32_CLUSTERS + 1, 2), (FAT32_CLUSTERS - 1, 2), (u32::MAX, 1), (u32::MAX, FAT32_CLUSTERS + 2)] {
        let mut io = Fat32Io::fixture();
        io.free_info(free, next);
        assert_eq!(io.mount(), Err(MountError::InvalidFsInfo));
    }
    let mut io = Fat32Io::fixture();
    io.sparse.sector(1)[484] = 0;
    assert_eq!(io.mount(), Err(MountError::InvalidFsInfo));
    for invalid in [7, 0, 0x0fff_fff7, FAT32_CLUSTERS + 2] {
        let mut io = Fat32Io::fixture();
        io.free_info(u32::MAX, u32::MAX);
        io.fat(131, invalid);
        assert_eq!(io.mount(), Err(MountError::Catalog(CatalogError::CorruptChain)));
        assert!(io.sparse.reads < 3 + 2 * FAT32_FAT_SECTORS + 10);
    }
    let mut io = Fat32Io::fixture();
    io.sparse.fail = Some(FAT32_DATA - 1);
    assert_eq!(io.mount(), Err(MountError::Io(FormatError::Device(7))));
}

#[test]
fn mounted_fat32_allocation_counts_transitions_and_preserves_unknown_hints() {
    use crate::filesystem_file_cpu::{allocate_cluster, release_chain, set_fat_entry};
    for (free, next) in [(FAT32_CLUSTERS - 2, 2), (u32::MAX, 2), (FAT32_CLUSTERS - 2, u32::MAX), (u32::MAX, u32::MAX)] {
        let mut io = Fat32Io::fixture();
        io.free_info(free, next);
        let backup_info = *io.sparse.sector(7);
        let layout = io.mount().unwrap();
        io.writable = true;
        let first = allocate_cluster(&mut io, &layout, None, None).unwrap();
        let second = allocate_cluster(&mut io, &layout, None, Some(first)).unwrap();
        assert_eq!((first, second), (Cluster(2), Cluster(3)));
        let count_after = if free == u32::MAX { free } else { free - 2 };
        let hint_after = if next == u32::MAX { next } else { 4 };
        assert_eq!(io.read_info(), (count_after, hint_after));
        set_fat_entry(&mut io, &layout, second, 0x0fff_fff8).unwrap();
        assert_eq!(io.read_info(), (count_after, hint_after));
        release_chain(&mut io, &layout, None, first, 1024, false).unwrap();
        assert_eq!(io.read_info(), (free, next));
        assert_eq!(*io.sparse.sector(7), backup_info);
        io.writable = false;
        assert_eq!(io.mount().unwrap(), layout);
    }
}

#[test]
fn mounted_fat32_directory_dot_dot_uses_zero_for_root_parent() {
    use crate::filesystem_catalog::{cluster_sector, CreateKind, EntryName, MediaPath};
    let mut io = Fat32Io::fixture();
    let layout = io.mount().unwrap();
    io.writable = true;
    let drive = Drive::parse(b'A').unwrap();
    let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
    let entry = catalog.create(&MediaPath::root(drive), EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
    let sector = cluster_sector(&layout, entry.first_cluster).unwrap();
    let mut data = [0; 512];
    catalog.io().read(sector, &mut data).unwrap();
    assert_eq!(&data[32..43], b"..         ");
    assert_eq!(&data[52..54], &[0, 0]);
    assert_eq!(&data[58..60], &[0, 0]);
}

const PARTITION_START: u32 = 100_000;
struct PartitionIo<I> {
    inner: I,
    mbr: [u8; 512],
    start: u32,
    count: u32,
    backing: u32,
    mbr_reads: u32,
    partition_reads: u32,
}
impl<I: SectorIo> PartitionIo<I> {
    fn new(inner: I, kind: u8, count: u32) -> Self {
        let mut io = Self { inner, mbr: [0; 512], start: PARTITION_START, count,
            backing: PARTITION_START + count + 16, mbr_reads: 0, partition_reads: 0 };
        io.mbr[510..].copy_from_slice(&[0x55, 0xaa]);
        io.entry(0, 0x83, 1, 31);
        io.entry(2, kind, PARTITION_START, count);
        io.entry(3, 0x83, PARTITION_START + count + 1, 8);
        io
    }
    fn entry(&mut self, index: usize, kind: u8, start: u32, count: u32) {
        let record = &mut self.mbr[446 + index * 16..462 + index * 16];
        record.fill(0);
        record[4] = kind;
        record[8..12].copy_from_slice(&start.to_le_bytes());
        record[12..16].copy_from_slice(&count.to_le_bytes());
    }
    fn mount(&mut self) -> Result<Layout, MountError> {
        let backing = SectorCount(self.backing);
        mount_primary_layout(self, backing, PrimaryPartition::Third)
    }
    fn relative(&self, sector: Sector) -> Sector {
        assert!((self.start..self.start + self.count).contains(&sector.0), "partition operation escaped selected extent: {:?}", sector);
        Sector(sector.0 - self.start)
    }
}
impl<I: SectorIo> SectorIo for PartitionIo<I> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, out: &mut [u8]) -> Result<(), FormatError> {
        if sector.0 == 0 {
            self.mbr_reads += 1;
            out.copy_from_slice(&self.mbr);
            Ok(())
        } else {
            let relative = self.relative(sector);
            self.partition_reads += 1;
            self.inner.read(relative, out)
        }
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        let relative = self.relative(sector);
        self.inner.write(relative, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> { self.inner.flush() }
}

fn partitioned_fat16(kind: u8) -> PartitionIo<BootIo> {
    let mut boot = BootIo::fixture();
    boot.dword(28, PARTITION_START);
    PartitionIo::new(boot, kind, 10100)
}

#[test]
fn primary_fat16_rebases_fixed_root_and_allows_smaller_declared_volume() {
    for kind in [0x04, 0x06, 0x0e] {
        let mut io = partitioned_fat16(kind);
        let layout = io.mount().unwrap();
        assert_eq!(io.mbr_reads, 1);
        assert_eq!(io.partition_reads, 1);
        assert_eq!(layout.kind, FatKind::Fat16);
        assert_eq!(layout.partition, Sector(PARTITION_START));
        assert_eq!(layout.volume_sectors, SectorCount(10074));
        assert_eq!(layout.fat_start, Sector(PARTITION_START + 1));
        assert_eq!(layout.root, Cluster(PARTITION_START + 41));
        assert_eq!(layout.data_start, Sector(PARTITION_START + 73));
        assert_eq!(crate::filesystem_catalog::cluster_sector(&layout, Cluster(5001)), Ok(Sector(PARTITION_START + 10071)));
    }
}

#[test]
fn primary_mbr_checks_table_before_any_partition_access() {
    let mut io = partitioned_fat16(0x06);
    io.mbr[510] = 0;
    assert_eq!(io.mount(), Err(MountError::InvalidPartitionTable));
    assert_eq!(io.partition_reads, 0);
    for (kind, start, count, error) in [
        (0, PARTITION_START, 10100, MountError::InvalidPartitionTable),
        (0x06, 0, 10100, MountError::InvalidPartitionTable),
        (0x06, PARTITION_START, 0, MountError::InvalidPartitionTable),
        (0x06, u32::MAX - 3, 8, MountError::PartitionExceedsBacking),
        (0x06, PARTITION_START, 10117, MountError::PartitionExceedsBacking),
        (0x06, 30, 10100, MountError::InvalidPartitionTable),
        (0x06, PARTITION_START, 10102, MountError::InvalidPartitionTable),
        (0x83, PARTITION_START, 10100, MountError::UnsupportedPartitionType),
        (0x01, PARTITION_START, 10100, MountError::UnsupportedPartitionType),
        (0x00, 0, 0, MountError::MissingPartition),
    ] {
        let mut io = partitioned_fat16(0x06);
        io.entry(2, kind, start, count);
        assert_eq!(io.mount(), Err(error));
        assert_eq!(io.partition_reads, 0);
    }
    for kind in [0x05, 0x0f, 0x85, 0xee] {
        let mut io = partitioned_fat16(0x06);
        io.entry(0, kind, 1, 31);
        assert_eq!(io.mount(), Err(MountError::UnsupportedPartitionType));
        assert_eq!(io.partition_reads, 0);
        io.entry(0, 0x83, 1, 31);
        io.entry(2, kind, PARTITION_START, 10100);
        assert_eq!(io.mount(), Err(MountError::UnsupportedPartitionType));
        assert_eq!(io.partition_reads, 0);
    }
    let mut io = partitioned_fat16(0x06);
    io.mbr[446 + 2 * 16] = 2;
    assert_eq!(io.mount(), Err(MountError::InvalidPartitionTable));
    assert_eq!(io.partition_reads, 0);
    let mut io = partitioned_fat16(0x06);
    assert_eq!(mount_primary_layout(&mut io, SectorCount(0), PrimaryPartition::Third), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.mbr_reads, 0);
    let backing = SectorCount(io.backing);
    assert_eq!(mount_primary_layout(&mut io, backing, PrimaryPartition::Second), Err(MountError::MissingPartition));
    assert_eq!(io.partition_reads, 0);
    io.inner.bytes = 2048;
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    assert_eq!(io.mbr_reads, 1);
}

#[test]
fn primary_mount_checks_hidden_sectors_and_declared_length_without_fallback() {
    let mut io = partitioned_fat16(0x06);
    io.inner.dword(28, 0);
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    io.inner.dword(28, PARTITION_START + 1);
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    io.inner.dword(28, PARTITION_START);
    io.inner.word(19, 10101);
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
    io.inner.word(19, 10074);
    io.entry(2, 0x07, PARTITION_START, 10100);
    assert_eq!(io.mount(), Err(MountError::InvalidBootSector));
    let backing = SectorCount(io.backing);
    assert_eq!(mount_fat16_layout(&mut io, backing), Err(MountError::UnsupportedGeometry));
}

fn partitioned_fat32(kind: u8) -> PartitionIo<Fat32Io> {
    let mut inner = Fat32Io::fixture();
    for sector in [0, 6] {
        inner.sparse.sector(sector)[28..32].copy_from_slice(&PARTITION_START.to_le_bytes());
    }
    PartitionIo::new(inner, kind, FAT32_VOLUME)
}

#[test]
fn primary_fat32_rebases_both_fats_and_primary_fsinfo_but_not_root_cluster() {
    use crate::filesystem_file_cpu::{allocate_cluster, release_chain};
    for kind in [0x0b, 0x0c] {
        let mut io = partitioned_fat32(kind);
        let layout = io.mount().unwrap();
        assert_eq!(layout.kind, FatKind::Fat32);
        assert_eq!(layout.partition, Sector(PARTITION_START));
        assert_eq!(layout.fat_start, Sector(PARTITION_START + FAT32_FAT));
        assert_eq!(layout.data_start, Sector(PARTITION_START + FAT32_DATA));
        assert_eq!(layout.root, Cluster(7));
        assert_eq!(layout.fat32_fsinfo, Some(Sector(PARTITION_START + 1)));
        let mbr = io.mbr;
        io.inner.writable = true;
        let prior = io.inner.read_info();
        let allocated = allocate_cluster(&mut io, &layout, None, None).unwrap();
        assert_eq!(io.inner.read_info().0, prior.0 - 1);
        release_chain(&mut io, &layout, None, allocated, 512, false).unwrap();
        assert_eq!(io.inner.read_info(), prior);
        assert_eq!(io.mbr, mbr);
        io.inner.writable = false;
        assert_eq!(io.mount().unwrap(), layout);
    }
    let mut io = partitioned_fat32(0x0c);
    io.inner.sparse.sector(6)[28..32].fill(0);
    assert_eq!(io.mount(), Err(MountError::BootRegionMismatch));
    io.inner.sparse.sector(0)[28..32].fill(0);
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    let mut io = partitioned_fat32(0x0c);
    io.inner.sparse.sector(0)[32..36].copy_from_slice(&(FAT32_VOLUME + 1).to_le_bytes());
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
    assert_eq!(io.partition_reads, 1);
}

#[test]
fn primary_exfat_rebases_both_boot_regions_and_bitmap_geometry() {
    let mut inner = ExfatIo::fixture();
    inner.sector(0)[64..72].copy_from_slice(&u64::from(PARTITION_START).to_le_bytes());
    inner.mirror_boot();
    let mut io = PartitionIo::new(inner, 0x07, EXFAT_VOLUME);
    let layout = io.mount().unwrap();
    assert_eq!(layout.kind, FatKind::ExFat);
    assert_eq!(layout.partition, Sector(PARTITION_START));
    assert_eq!(layout.fat_start, Sector(PARTITION_START + EXFAT_FAT));
    assert_eq!(layout.data_start, Sector(PARTITION_START + EXFAT_HEAP));
    assert_eq!(layout.root, Cluster(EXFAT_ROOT));
    let backing = SectorCount(io.backing);
    let mut catalog = mount_primary(&mut io, backing, PrimaryPartition::Third, Drive::parse(b'B').unwrap()).unwrap();
    let bitmap = catalog.allocation_bitmap().unwrap().unwrap();
    assert_eq!((bitmap.bitmap_first, bitmap.bitmap_bytes), (Cluster(2), 1792));
    io.inner.sector(12)[64..72].fill(0);
    io.inner.checksum(12);
    assert_eq!(io.mount(), Err(MountError::BootRegionMismatch));
    io.inner.sector(0)[64..72].fill(0);
    io.inner.mirror_boot();
    assert_eq!(io.mount(), Err(MountError::UnsupportedGeometry));
    io.inner.sector(0)[64..72].copy_from_slice(&u64::from(PARTITION_START).to_le_bytes());
    io.inner.sector(0)[72..80].copy_from_slice(&u64::from(EXFAT_VOLUME + 1).to_le_bytes());
    io.inner.mirror_boot();
    assert_eq!(io.mount(), Err(MountError::VolumeExceedsBacking));
}
