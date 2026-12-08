use crate::filesystem_catalog::*;
use crate::filesystem_worker::SectorFileWorker;
use crate::filesystem_format::{Cluster, FatKind, FormatClass, FormatError, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState};
use crate::filesystem_runtime::{HostVolume, SectorIo};
use crate::playback_browse::{BrowseError, Direction, PlaybackBrowse};
use core::num::NonZeroU16;

fn layout()->Layout {
    Layout::select(&VolumeDescriptor {sectors:SectorCount(32768),geometry:Geometry {cylinders:32,heads:NonZeroU16::new(16).unwrap(),sectors_per_track:NonZeroU16::new(32).unwrap()},format:FormatClass::Tables,write_state:WriteState(0),metadata_status:MetadataStatus(0),sector_bytes:512,layout:None,next_free:Cluster(2),free_count:0}).unwrap()
}
fn root_sector(layout:&Layout)->usize {if matches!(layout.kind,FatKind::Fat12|FatKind::Fat16) {(layout.fat_start.0+2*layout.fat_sectors.0) as usize}else{cluster_sector(layout,layout.root).unwrap().0 as usize}}
fn fat_record(name:&[u8;11],attributes:u8,size:u32)->[u8;32] {let mut record=[0;32];record[..11].copy_from_slice(name);record[11]=attributes;record[28..32].copy_from_slice(&size.to_le_bytes());record}

#[test]
fn scan_filters_real_directory_records_and_resolves_case_insensitive_paths() {
    let layout=layout();let mut image=vec![0u8;32768*512];let offset=root_sector(&layout)*512;
    image[offset..offset+32].copy_from_slice(&fat_record(b"IMG00001JPG",32,1234));
    image[offset+32..offset+64].copy_from_slice(&fat_record(b"IMG00002RAF",33,5678));
    image[offset+64..offset+96].copy_from_slice(&fat_record(b"IGNORED JPG",32,9));image[offset+64]=0xe5;
    image[offset+96..offset+128].copy_from_slice(&fat_record(b"DCIM       ",16,0));
    let mut volume=HostVolume::adopt(&mut image,512).unwrap();let drive=Drive::parse(b'A').unwrap();let mut catalog=Catalog::new(&mut volume,layout,drive).unwrap();
    let root=MediaPath::root(drive);let mut scan=storage_path_pair_option(&mut catalog,&root,Pattern::parse("*.jpg").unwrap()).unwrap();
    let entry=scan.next().unwrap().unwrap();assert_eq!(entry.size,FileSize(1234));assert_eq!(scan.next().unwrap(),None);scan.close();
    let entry=catalog.resolve(&MediaPath::parse("A:/img00002.raf").unwrap()).unwrap();assert!(entry.attributes.protected());assert_eq!(entry.size,FileSize(5678));
    let mut scan=storage_catalog_scan_wrapper(&mut catalog,&root,Pattern::all()).unwrap();assert!(scan.next().unwrap().unwrap().attributes.directory());assert_eq!(scan.next().unwrap(),None);
}

#[test]
fn cancelled_scan_releases_media_for_a_new_scan() {
    let layout=layout();let mut image=vec![0u8;32768*512];let offset=root_sector(&layout)*512;image[offset..offset+32].copy_from_slice(&fat_record(b"ONE     JPG",32,1));
    let mut volume=HostVolume::adopt(&mut image,512).unwrap();let drive=Drive::parse(b'A').unwrap();let mut catalog=Catalog::new(&mut volume,layout,drive).unwrap();let root=MediaPath::root(drive);
    catalog.scan(&root,Pattern::all(),EntryFilter::All).unwrap().cancel();
    let mut scan=catalog.scan(&root,Pattern::all(),EntryFilter::Files).unwrap();assert_eq!(scan.next().unwrap().unwrap().size,FileSize(1));
}

#[test]
fn long_name_creation_metadata_commit_and_deletion_round_trip() {
    let layout=layout();let mut image=vec![0u8;32768*512];let mut volume=HostVolume::adopt(&mut image,512).unwrap();let drive=Drive::parse(b'A').unwrap();let mut catalog=Catalog::new(&mut volume,layout,drive).unwrap();let root=MediaPath::root(drive);
    let name=EntryName::parse("A long synthetic image.jpg").unwrap();let path=root.join(&name).unwrap();let mut entry=catalog.create(&root,name,CreateKind::File).unwrap();assert_eq!(entry.name,name);
    // A long-name file occupies its DOS alias as well as its visible name.
    let offset=entry.location.sector.0 as usize*512+usize::from(entry.location.offset);
    let raw=&catalog.io().bytes()[offset..offset+11];
    let alias=format!("{}.{}",core::str::from_utf8(&raw[..8]).unwrap().trim_end(),core::str::from_utf8(&raw[8..]).unwrap().trim_end());
    assert_eq!(catalog.create(&root,EntryName::parse(&alias).unwrap(),CreateKind::File),Err(CatalogError::AlreadyExists));
    entry.size=FileSize(27);entry.valid_size=FileSize(27);entry.modified=FatTimestamp(0x58210000);commit_file(catalog.io(),&layout,&entry).unwrap();
    let stored=catalog.resolve(&path).unwrap();assert_eq!(stored.size,FileSize(27));assert_eq!(stored.modified,entry.modified);
    catalog.delete(&path).unwrap();assert_eq!(catalog.resolve(&path),Err(CatalogError::NotFound));
    assert_eq!(catalog.scan(&root,Pattern::all(),EntryFilter::All).unwrap().next().unwrap(),None);
}

fn exfat_card(attributes: u8) -> (Layout, Vec<u8>) {
    let mut layout = layout();
    layout.kind = FatKind::ExFat;
    layout.root = Cluster(2);
    let offset = cluster_sector(&layout, layout.root).unwrap().0 as usize * 512;
    let data = cluster_sector(&layout, Cluster(3)).unwrap().0 as usize * 512;
    let bitmap = cluster_sector(&layout, Cluster(4)).unwrap().0 as usize * 512;
    let bitmap_bytes = layout.clusters.div_ceil(8) as usize;
    let mut image = vec![0u8; bitmap + bitmap_bytes.div_ceil(512)*512];
    let mut records = [[0u8; 32]; 3];
    records[0][0] = 0x85;
    records[0][1] = 2;
    records[0][4] = attributes;
    records[1][0] = 0xc0;
    records[1][1] = 3;
    records[1][3] = 7;
    records[1][8..16].copy_from_slice(&4u64.to_le_bytes());
    records[1][20..24].copy_from_slice(&3u32.to_le_bytes());
    records[1][24..32].copy_from_slice(&0x100000004u64.to_le_bytes());
    records[2][0] = 0xc1;
    for (index, unit) in "one.jpg".encode_utf16().enumerate() {
        records[2][2+index*2..4+index*2].copy_from_slice(&unit.to_le_bytes());
    }
    let mut sum = 0u16;
    for (index, record) in records.iter().enumerate() {
        for (at, byte) in record.iter().enumerate() {
            if index != 0 || !matches!(at, 2|3) {
                sum = sum.rotate_right(1).wrapping_add(u16::from(*byte));
            }
        }
    }
    records[0][2..4].copy_from_slice(&sum.to_le_bytes());
    for (index, record) in records.iter().enumerate() {
        image[offset+index*32..offset+(index+1)*32].copy_from_slice(record);
    }
    let descriptor = &mut image[offset+96..offset+128];
    descriptor[0] = 0x81;
    descriptor[20..24].copy_from_slice(&4u32.to_le_bytes());
    descriptor[24..32].copy_from_slice(&(bitmap_bytes as u64).to_le_bytes());
    let bitmap_clusters = bitmap_bytes.div_ceil(usize::from(layout.cluster_sectors)*512);
    for bit in 0..2+bitmap_clusters { image[bitmap + bit/8] |= 1 << (bit%8); }
    image[data..data+4].copy_from_slice(&[1, 2, 3, 4]);
    (layout, image)
}

#[test]
fn exfat_entry_sets_publish_64bit_sizes_and_contiguous_state() {
    let (layout, mut image) = exfat_card(33);
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let drive = Drive::parse(b'A').unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let entry = catalog.resolve(&MediaPath::parse("A:/ONE.JPG").unwrap()).unwrap();
    assert_eq!(entry.size, FileSize(0x100000004));
    assert_eq!(entry.valid_size, FileSize(4));
    assert!(entry.contiguous);
    assert!(entry.attributes.readonly());
}

#[test]
fn playback_browse_exfat_protect_and_unprotect_preserve_entry_checksum_and_data() {
    let (layout, mut image) = exfat_card(6);
    let original = image.clone();
    let (_, protected_image) = exfat_card(7);
    let drive = Drive::parse(b'A').unwrap();
    let root = MediaPath::root(drive);
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let browse = PlaybackBrowse::open(worker.catalog(), root, None).unwrap();
        let mut expected = browse.current(worker.catalog()).unwrap().unwrap();
        assert_eq!(expected.attributes, Attributes(6));
        expected.attributes = Attributes(7);
        assert_eq!(browse.protect_current(&mut worker, true).unwrap(), expected);
    }
    assert_eq!(image, protected_image);
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let browse = PlaybackBrowse::open(worker.catalog(), root, None).unwrap();
        let mut expected = browse.current(worker.catalog()).unwrap().unwrap();
        assert_eq!(expected.attributes, Attributes(7));
        expected.attributes = Attributes(6);
        assert_eq!(browse.protect_current(&mut worker, false).unwrap(), expected);
    }
    assert_eq!(image, original);
}

#[test]
fn wrong_drive_and_sector_failures_remain_errors() {
    let layout=layout();let mut image=[0u8;512];let mut volume=HostVolume::adopt(&mut image,512).unwrap();let mut catalog=Catalog::new(&mut volume,layout,Drive::parse(b'A').unwrap()).unwrap();
    assert_eq!(catalog.resolve(&MediaPath::parse("B:/ONE.JPG").unwrap()),Err(CatalogError::WrongDrive));assert!(matches!(catalog.resolve(&MediaPath::parse("A:/ONE.JPG").unwrap()),Err(CatalogError::Io(_))));
}

#[test]
fn directory_creation_nested_lookup_and_nonempty_delete() {
    let layout=layout();let mut image=vec![0u8;32768*512];let mut volume=HostVolume::adopt(&mut image,512).unwrap();let drive=Drive::parse(b'A').unwrap();let mut catalog=Catalog::new(&mut volume,layout,drive).unwrap();let root=MediaPath::root(drive);
    let directory_name=EntryName::parse("DCIM").unwrap();let directory=root.join(&directory_name).unwrap();let entry=catalog.create(&root,directory_name,CreateKind::Directory).unwrap();assert!(entry.attributes.directory());
    let file_name=EntryName::parse("IMG_0001.JPG").unwrap();let file=directory.join(&file_name).unwrap();catalog.create(&directory,file_name,CreateKind::File).unwrap();
    assert_eq!(catalog.delete(&directory),Err(CatalogError::DirectoryNotEmpty));assert_eq!(catalog.resolve(&file).unwrap().name,file_name);
    catalog.delete(&file).unwrap();catalog.delete(&directory).unwrap();assert_eq!(catalog.resolve(&directory),Err(CatalogError::NotFound));
}

#[test]
fn modified_timestamp_digits_follow_scan_record_written_timestamp() {
    let timestamp=FatTimestamp(((2026-1980)<<25)|(11<<21)|(10<<16)|(23<<11)|(7<<5)|29);
    assert_eq!(timestamp.digits(),*b"20261110230758");
    assert_eq!(FatTimestamp(0).digits(),*b"19800000000000");
}

// Synthetic FAT directory entries and independent content markers.
fn playback_card(layout: &Layout) -> Vec<u8> {
    let offset = root_sector(layout) * 512;
    let data_end = cluster_sector(layout, Cluster(5)).unwrap().0 as usize * 512 + 512;
    let mut image = vec![0; data_end];
    for (i, (name, attributes, size)) in [
        (b"DSCF0001JPG", 32, 11),
        (b"DSCF0002JPG", 2, 22),
        (b"DSCF0002RAF", 32, 33),
        (b"DSCF0003JPG", 32, 44),
    ].into_iter().enumerate() {
        let cluster = i as u16 + 2;
        let mut record = fat_record(name, attributes, size);
        record[26..28].copy_from_slice(&cluster.to_le_bytes());
        record[22..26].copy_from_slice(&(0x58210000 + i as u32).to_le_bytes());
        image[offset+32*i..offset+32*(i+1)].copy_from_slice(&record);
        let data = cluster_sector(layout, Cluster(u32::from(cluster))).unwrap().0 as usize * 512;
        image[data..data+size as usize].fill(i as u8 + 1);
    }
    image
}

#[test]
fn playback_browse_round_trip_protects_only_the_selected_file_and_reopens() {
    let layout = layout();
    let drive = Drive::parse(b'A').unwrap();
    let root = MediaPath::root(drive);
    let mut image = playback_card(&layout);
    let mut expected = image.clone();
    let selected = EntryName::parse("dscf0002.jpg").unwrap();
    let previous = Direction::from_selection(u32::MAX).unwrap();
    let next = Direction::from_selection(1).unwrap();
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut browse = PlaybackBrowse::open(worker.catalog(), root, None).unwrap();
        assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().size, FileSize(44));
        assert_eq!(browse.step(worker.catalog(), next).unwrap(), None);
        assert_eq!(browse.step(worker.catalog(), previous).unwrap().unwrap().size, FileSize(33));
        assert_eq!(browse.step(worker.catalog(), previous).unwrap().unwrap().size, FileSize(22));
        assert_eq!(browse.step(worker.catalog(), previous).unwrap().unwrap().size, FileSize(11));
        assert_eq!(browse.step(worker.catalog(), previous).unwrap(), None);
        assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().size, FileSize(11));
        assert_eq!(browse.step(worker.catalog(), next).unwrap().unwrap().size, FileSize(22));
        assert_eq!(browse.step(worker.catalog(), next).unwrap().unwrap().size, FileSize(33));
        assert_eq!(browse.step(worker.catalog(), next).unwrap().unwrap().size, FileSize(44));
        let raf = browse.select(worker.catalog(), &EntryName::parse("DSCF0002.RAF").unwrap()).unwrap();
        assert_eq!(raf.size, FileSize(33));
        let before = browse.select(worker.catalog(), &selected).unwrap();
        assert_eq!(before.size, FileSize(22));
        let mut after = before;
        after.attributes = Attributes(3);
        assert_eq!(browse.protect_current(&mut worker, true).unwrap(), after);
        assert_eq!(browse.current(worker.catalog()).unwrap(), Some(after));
        assert_eq!(browse.step(worker.catalog(), next).unwrap().unwrap(), raf);
        assert_eq!(browse.step(worker.catalog(), next).unwrap().unwrap().size, FileSize(44));
        assert!(!browse.current(worker.catalog()).unwrap().unwrap().attributes.protected());
    }
    expected[root_sector(&layout)*512 + 32 + 11] |= 1;
    assert_eq!(image, expected, "only the selected FAT read-only bit may change");
    {
        let mut reopened = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = Catalog::new(&mut reopened, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut browse = PlaybackBrowse::open(worker.catalog(), root, Some(&selected)).unwrap();
        assert!(browse.current(worker.catalog()).unwrap().unwrap().attributes.protected());
        assert!(!browse.step(worker.catalog(), previous).unwrap().unwrap().attributes.protected());
        assert!(browse.step(worker.catalog(), next).unwrap().unwrap().attributes.protected());
        assert!(!browse.step(worker.catalog(), next).unwrap().unwrap().attributes.protected());
        assert!(!browse.step(worker.catalog(), next).unwrap().unwrap().attributes.protected());
        browse.select(worker.catalog(), &selected).unwrap();
        assert_eq!(browse.protect_current(&mut worker, false).unwrap().attributes, Attributes(2));
    }
    expected[root_sector(&layout)*512 + 32 + 11] &= !1;
    assert_eq!(image, expected, "unprotect restores the original FAT record");
}

struct FaultVolume<'a> {
    inner: HostVolume<'a>,
    write_denied: bool,
    flush_denied: bool,
}

impl SectorIo for FaultVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> { self.inner.read(sector, output) }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.write_denied { return Err(FormatError::WriteProtected); }
        self.inner.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        if self.flush_denied { return Err(FormatError::Flush); }
        self.inner.flush()
    }
}

fn protection_failures(layout: Layout, image: &mut [u8], filename: &str) {
    let drive = Drive::parse(b'A').unwrap();
    let mut volume = FaultVolume { inner: HostVolume::adopt(image, 512).unwrap(), write_denied: true, flush_denied: false };
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let selected = EntryName::parse(filename).unwrap();
    let browse = PlaybackBrowse::open(worker.catalog(), MediaPath::root(drive), Some(&selected)).unwrap();
    let before = browse.current(worker.catalog()).unwrap().unwrap();
    assert_eq!(browse.protect_current(&mut worker, true), Err(CatalogError::Io(FormatError::WriteProtected)));
    assert_eq!(browse.current(worker.catalog()).unwrap(), Some(before));
    worker.catalog().io().write_denied = false;
    worker.catalog().io().flush_denied = true;
    assert_eq!(browse.protect_current(&mut worker, true), Err(CatalogError::Io(FormatError::Flush)));
    assert_eq!(browse.protect_current(&mut worker, true), Err(CatalogError::Io(FormatError::Flush)));
    worker.catalog().io().flush_denied = false;
    assert!(browse.protect_current(&mut worker, true).unwrap().attributes.protected());
    assert_eq!(browse.protect_current(&mut worker, false).unwrap(), before);
}

#[test]
fn playback_browse_reports_write_and_flush_failures_without_losing_selection() {
    let layout = layout();
    let mut image = playback_card(&layout);
    let original = image.clone();
    protection_failures(layout, &mut image, "DSCF0002.JPG");
    assert_eq!(image, original);

    let (layout, mut image) = exfat_card(6);
    let original = image.clone();
    protection_failures(layout, &mut image, "ONE.JPG");
    assert_eq!(image, original);
}

#[test]
fn playback_browse_empty_directory_has_no_frame_to_protect_or_read() {
    let layout = layout();
    let drive = Drive::parse(b'A').unwrap();
    let mut image = vec![0; (root_sector(&layout)+1)*512];
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut browse = PlaybackBrowse::open(worker.catalog(), MediaPath::root(drive), None).unwrap();
    assert_eq!(browse.current(worker.catalog()).unwrap(), None);
    assert_eq!(browse.step(worker.catalog(), Direction::Previous).unwrap(), None);
    assert_eq!(browse.protect_current(&mut worker, true), Err(CatalogError::NotFound));
    let (catalog, files) = worker.file_context();
    assert!(matches!(browse.open_current(catalog, files), Err(CatalogError::NotFound)));
    assert!(matches!(browse.inspect_current(catalog, files, &mut [0; 32]), Err(BrowseError::Catalog(CatalogError::NotFound))));
}
