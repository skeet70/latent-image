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
