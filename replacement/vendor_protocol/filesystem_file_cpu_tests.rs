use crate::filesystem_catalog::{Catalog, CatalogError, Drive, Entry, EntryName, MediaPath};
use crate::filesystem_file_cpu::{CloseOptions, ExfatAllocation, FileCpu, FileError, OpenMode, SeekFrom, WriteOutcome};
use crate::filesystem_format::{Cluster, FatKind, FormatClass, FormatError, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState};
use crate::filesystem_runtime::{HostVolume, SectorIo};
use crate::filesystem_worker::SectorFileWorker;
use crate::playback_browse::{Direction, PlaybackBrowse};
use core::num::NonZeroU16;

fn layout(kind: FatKind) -> Layout {
    let volume = VolumeDescriptor { sectors: SectorCount(8192), geometry: Geometry {
        cylinders: 16, heads: NonZeroU16::new(4).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Capacity, write_state: WriteState(0), metadata_status: MetadataStatus(0),
        sector_bytes: 512, layout: None, next_free: Cluster(2), free_count: 0 };
    let mut layout = Layout::select(&volume).unwrap();
    layout.kind = kind;
    layout.partition = Sector(0);
    layout.volume_sectors = SectorCount(1024);
    layout.sector_bytes = 512;
    layout.cluster_sectors = 1;
    layout.fat_start = Sector(1);
    layout.fat_sectors = SectorCount(4);
    layout.data_start = Sector(10);
    layout.root = if matches!(kind, FatKind::Fat12 | FatKind::Fat16) { Cluster(9) } else { Cluster(2) };
    layout.root_entries = 16;
    layout.clusters = 400;
    layout
}
fn put_fat(image: &mut [u8], layout: &Layout, cluster: u32, value: u32) {
    let copies = if layout.kind == FatKind::ExFat { 1 } else { 2 };
    for copy in 0..copies {
        let start = (layout.fat_start.0 + copy * layout.fat_sectors.0) as usize * 512;
        match layout.kind {
            FatKind::Fat12 => {
                let at = start + cluster as usize * 3 / 2;
                if cluster & 1 == 0 { image[at] = value as u8; image[at + 1] = (image[at + 1] & 0xf0) | ((value >> 8) as u8 & 15); }
                else { image[at] = (image[at] & 15) | (value << 4) as u8; image[at + 1] = (value >> 4) as u8; }
            }
            FatKind::Fat16 => { let at = start + cluster as usize * 2; image[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes()); }
            FatKind::Fat32 | FatKind::ExFat => { let at = start + cluster as usize * 4; image[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        }
    }
}
fn fat_image(kind: FatKind, readonly: bool) -> (Layout, Vec<u8>) {
    let layout = layout(kind);
    let mut image = vec![0; 1024 * 512];
    if kind == FatKind::Fat32 { put_fat(&mut image, &layout, 2, 0x0fff_ffff); }
    put_fat(&mut image, &layout, 5, 9);
    put_fat(&mut image, &layout, 9, 0x0fff_ffff);
    let root = if kind == FatKind::Fat32 { 10 } else { 9 };
    let entry = &mut image[root * 512..root * 512 + 32];
    entry[..11].copy_from_slice(b"PHOTO   JPG");
    entry[11] = if readonly { 0x21 } else { 0x20 };
    entry[26..28].copy_from_slice(&5u16.to_le_bytes());
    entry[28..32].copy_from_slice(&700u32.to_le_bytes());
    image[13 * 512..14 * 512].fill(0x31);
    image[17 * 512..18 * 512].fill(0x72);
    (layout, image)
}

// Distinguishable synthetic JPEG-named payloads, in directory order rather than name order.
fn browse_image(kind: FatKind) -> (Layout, Vec<u8>) {
    let (layout, mut image) = fat_image(kind, false);
    let root = if kind == FatKind::Fat32 { 10 } else { 9 };
    for (index, (name, clusters, size, first, second)) in [
        (b"ZPHOTO  JPG", [3u32, 8], 600u32, 0x52, 0x19),
        (b"APHOTO  JPG", [4u32, 10], 900u32, 0x84, 0x2b),
    ].into_iter().enumerate() {
        put_fat(&mut image, &layout, clusters[0], clusters[1]);
        put_fat(&mut image, &layout, clusters[1], 0x0fff_ffff);
        let start = root * 512 + (index + 1) * 32;
        let record = &mut image[start..start + 32];
        record[..11].copy_from_slice(name);
        record[11] = 0x20;
        record[26..28].copy_from_slice(&(clusters[0] as u16).to_le_bytes());
        record[28..32].copy_from_slice(&size.to_le_bytes());
        let a = (layout.data_start.0 + clusters[0] - 2) as usize * 512;
        let b = (layout.data_start.0 + clusters[1] - 2) as usize * 512;
        image[a..a + 512].fill(first);
        image[b..b + 512].fill(second);
    }
    (layout, image)
}

fn assert_frame_read<I: SectorIo>(browse: &PlaybackBrowse, catalog: &mut Catalog<'_, I>,
    files: &mut FileCpu, name: &str, size: usize, patterns: [u8; 2]) {
    let mut reader = browse.open_current(catalog, files).unwrap();
    let metadata = reader.metadata().unwrap();
    assert_eq!(metadata.name, EntryName::parse(name).unwrap());
    assert_eq!(metadata.size.0, size as u64);
    let mut output = [0xff; 1024];
    assert_eq!(reader.read(&mut output[..513]), Ok(513));
    assert_eq!(reader.read(&mut output[513..]), Ok(size - 513));
    assert!(output[..512].iter().all(|byte| *byte == patterns[0]));
    assert!(output[512..size].iter().all(|byte| *byte == patterns[1]));
    assert!(output[size..].iter().all(|byte| *byte == 0xff));
    assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
    let closed = reader.close().unwrap();
    assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
}

#[test]
fn playback_reads_browsed_and_protected_frames_across_fragmented_clusters_and_reopen() {
    let drive = Drive::parse(b'A').unwrap();
    let root = MediaPath::root(drive);
    let selected = EntryName::parse("zphoto.jpg").unwrap();
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        let (layout, mut image) = browse_image(kind);
        let mut expected = image.clone();
        {
            let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
            let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
            let mut worker = SectorFileWorker::new(catalog).unwrap();
            let mut browse = PlaybackBrowse::open(worker.catalog(), root, None).unwrap();
            {
                let (catalog, files) = worker.file_context();
                assert_frame_read(&browse, catalog, files, "APHOTO.JPG", 900, [0x84, 0x2b]);
                browse.step(catalog, Direction::Previous).unwrap().unwrap();
                assert_frame_read(&browse, catalog, files, "ZPHOTO.JPG", 600, [0x52, 0x19]);
                browse.step(catalog, Direction::Previous).unwrap().unwrap();
                assert_frame_read(&browse, catalog, files, "PHOTO.JPG", 700, [0x31, 0x72]);
                browse.step(catalog, Direction::Next).unwrap().unwrap();
            }
            assert!(browse.protect_current(&mut worker, true).unwrap().attributes.protected());
            let (catalog, files) = worker.file_context();
            browse.step(catalog, Direction::Next).unwrap().unwrap();
            browse.select(catalog, &selected).unwrap();
            assert_frame_read(&browse, catalog, files, "ZPHOTO.JPG", 600, [0x52, 0x19]);
        }
        let root_sector = if kind == FatKind::Fat32 { 10 } else { 9 };
        expected[root_sector * 512 + 32 + 11] |= 1;
        assert_eq!(image, expected);
        {
            let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
            let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
            let mut worker = SectorFileWorker::new(catalog).unwrap();
            let (catalog, files) = worker.file_context();
            let mut browse = PlaybackBrowse::open(catalog, root, Some(&selected)).unwrap();
            assert!(browse.current(catalog).unwrap().unwrap().attributes.protected());
            assert_frame_read(&browse, catalog, files, "ZPHOTO.JPG", 600, [0x52, 0x19]);
            browse.step(catalog, Direction::Previous).unwrap().unwrap();
            assert_frame_read(&browse, catalog, files, "PHOTO.JPG", 700, [0x31, 0x72]);
        }
        assert_eq!(image, expected);
    }
}

#[test]
fn mounted_browse_protection_refuses_dirty_selected_writer_and_preserves_reader_and_sibling() {
    use crate::filesystem_worker::{FileCompletion, FileRequest, WorkerReply, completion::{translate, RawStatus}};

    struct MutationVolume<'a> { inner: HostVolume<'a>, writes: usize, flushes: usize }
    impl SectorIo for MutationVolume<'_> {
        fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
        fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
            self.inner.read(sector, output)
        }
        fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
            self.writes += 1;
            self.inner.write(sector, bytes)
        }
        fn flush(&mut self) -> Result<(), FormatError> {
            self.flushes += 1;
            self.inner.flush()
        }
    }

    let (layout, mut image) = browse_image(FatKind::Fat16);
    let drive = Drive::parse(b'A').unwrap();
    let root = MediaPath::root(drive);
    let selected = EntryName::parse("PHOTO.JPG").unwrap();
    let sibling = EntryName::parse("ZPHOTO.JPG").unwrap();
    let selected_path = root.join(&selected).unwrap();
    let sibling_path = root.join(&sibling).unwrap();
    let suffix = [0xa7; 400];
    let sibling_suffix = [0xb3; 37];
    let ok = Ok(translate(RawStatus(0)));
    let readonly = Ok(translate(RawStatus(FileError::ReadOnly.status())));
    let expected = [&[0x31; 512][..], &[0x72; 188], &suffix].concat();
    {
        let mut io = MutationVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(), writes: 0, flushes: 0 };
        let catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let browse = PlaybackBrowse::open(worker.catalog(), root, Some(&selected)).unwrap();
        let original = browse.current(worker.catalog()).unwrap().unwrap();
        let writer = worker.open("A:/PHOTO.JPG", OpenMode::Append).value.unwrap();
        let other = worker.open("A:/ZPHOTO.JPG", OpenMode::Append).value.unwrap();
        assert_eq!(worker.write(writer, &suffix), WorkerReply { value: suffix.len() as u32, status: ok });
        assert_eq!(worker.write(other, &sibling_suffix), WorkerReply { value: sibling_suffix.len() as u32, status: ok });
        assert_eq!(browse.current(worker.catalog()).unwrap(), Some(original));
        let selected_stat = worker.stat(writer).unwrap();
        let sibling_stat = worker.stat(other).unwrap();
        assert_eq!(selected_stat.bytes, expected.len() as u64);
        let before = worker.catalog().io().inner.bytes().to_vec();
        let activity = { let io = worker.catalog().io(); (io.writes, io.flushes) };
        assert_eq!(browse.protect_current(&mut worker, true), Err(CatalogError::FileInUse));
        assert_eq!(browse.protect_current(&mut worker, false), Err(CatalogError::FileInUse));
        {
            let mut service = worker.playback();
            assert_eq!(completed(&mut service, FileRequest::Select(&selected_path)),
                FileCompletion::Selected(WorkerReply { value: Some(original), status: ok }));
            assert_eq!(completed(&mut service, FileRequest::Protect { protected: true, cancelled: true }),
                FileCompletion::Protected(WorkerReply { value: None, status: Ok(translate(RawStatus(FileError::Cancelled.status()))) }));
            assert_eq!(completed(&mut service, FileRequest::Protect { protected: true, cancelled: false }),
                FileCompletion::Protected(WorkerReply { value: None, status: Err(CatalogError::FileInUse) }));
            assert_eq!(service.selected_path(), Some(&selected_path));
        }
        assert_eq!(browse.current(worker.catalog()).unwrap(), Some(original));
        assert_eq!(worker.stat(writer), Ok(selected_stat));
        assert_eq!(worker.stat(other), Ok(sibling_stat));
        assert_eq!(worker.catalog().io().inner.bytes(), &before);
        { let io = worker.catalog().io(); assert_eq!((io.writes, io.flushes), activity); }

        assert_eq!(worker.close(writer).status, ok);
        let after_append = browse.current(worker.catalog()).unwrap().unwrap();
        assert_eq!(after_append.location, original.location);
        assert_eq!(after_append.size.0, expected.len() as u64);
        assert!(!after_append.attributes.protected());
        let reader = worker.open("A:/PHOTO.JPG", OpenMode::Read).value.unwrap();
        {
            let (catalog, files) = worker.file_context();
            let mut prefix = [0; 17];
            assert_eq!(files.read(catalog.io(), reader, &mut prefix), Ok(prefix.len()));
            assert_eq!(prefix, expected[..17]);
        }
        let reader_stat = worker.stat(reader).unwrap();
        let mut protected_image = worker.catalog().io().inner.bytes().to_vec();
        protected_image[after_append.location.sector.0 as usize*512 + usize::from(after_append.location.offset) + 11] |= 1;
        let protected = browse.protect_current(&mut worker, true).unwrap();
        assert_eq!(protected.location, original.location);
        assert!(protected.attributes.protected());
        assert_eq!(browse.current(worker.catalog()).unwrap(), Some(protected));
        assert_eq!(worker.catalog().io().inner.bytes(), &protected_image);
        assert_eq!(worker.stat(reader), Ok(reader_stat));
        assert_eq!(worker.stat(other), Ok(sibling_stat));
        {
            let (catalog, files) = worker.file_context();
            let mut rest = vec![0; expected.len()-17];
            assert_eq!(files.read(catalog.io(), reader, &mut rest), Ok(rest.len()));
            assert_eq!(rest, expected[17..]);
        }
        assert_eq!(worker.close(reader).status, ok);
        assert_eq!(worker.close(other).status, ok);
        assert_eq!(browse.current(worker.catalog()).unwrap(), Some(protected));
        let sibling_entry = worker.catalog().resolve(&sibling_path).unwrap();
        assert!(!sibling_entry.attributes.protected());
        assert_eq!(sibling_entry.size.0, 600 + sibling_suffix.len() as u64);
        let before_delete = worker.catalog().io().inner.bytes().to_vec();
        assert_eq!(worker.delete("A:/PHOTO.JPG").status, readonly);
        assert_eq!(worker.catalog().io().inner.bytes(), &before_delete);
    }
    let persisted = image.clone();
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut browse = PlaybackBrowse::open(worker.catalog(), root, Some(&selected)).unwrap();
        assert!(browse.current(worker.catalog()).unwrap().unwrap().attributes.protected());
        let (catalog, files) = worker.file_context();
        let mut reader = browse.open_current(catalog, files).unwrap();
        let mut actual = vec![0; expected.len()];
        assert_eq!(reader.read(&mut actual), Ok(expected.len()));
        assert_eq!(actual, expected);
        assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
        assert_eq!(reader.close().unwrap().status, 0);
        browse.select(worker.catalog(), &sibling).unwrap();
        assert!(!browse.current(worker.catalog()).unwrap().unwrap().attributes.protected());
        let (catalog, files) = worker.file_context();
        let mut reader = browse.open_current(catalog, files).unwrap();
        let mut actual = [0; 637];
        assert_eq!(reader.read(&mut actual), Ok(actual.len()));
        assert_eq!(actual[..512], [0x52; 512]);
        assert_eq!(actual[512..600], [0x19; 88]);
        assert_eq!(actual[600..], sibling_suffix);
        assert_eq!(reader.close().unwrap().status, 0);
        assert_eq!(worker.delete("A:/PHOTO.JPG").status, readonly);
    }
    assert_eq!(image, persisted);
}
fn resolve(io: &mut impl SectorIo, layout: Layout) -> Entry {
    Catalog::new(io, layout, Drive::parse(b'A').unwrap()).unwrap()
        .resolve(&MediaPath::parse("A:/PHOTO.JPG").unwrap()).unwrap()
}

#[test]
fn fragmented_fat_data_seek_permissions_and_close_are_observable() {
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        let (layout, mut image) = fat_image(kind, false);
        let mut io = HostVolume::adopt(&mut image, 512).unwrap();
        let entry = resolve(&mut io, layout);
        let mut files = FileCpu::new(layout, None).unwrap();
        let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
        let mut bytes = [0; 700];
        assert_eq!(files.read(&mut io, handle, &mut bytes), Ok(700));
        assert_eq!(&bytes[..512], &[0x31; 512]);
        assert_eq!(&bytes[512..], &[0x72; 188]);
        assert_eq!(files.read(&mut io, handle, &mut [0]), Err(FileError::EndOfFile));
        assert_eq!(files.seek(&mut io, handle, SeekFrom::End(-190)), Ok(510));
        assert_eq!(files.read(&mut io, handle, &mut bytes[..4]), Ok(4));
        assert_eq!(&bytes[..4], &[0x31, 0x31, 0x72, 0x72]);
        assert_eq!(files.seek(&mut io, handle, SeekFrom::End(1)), Err(FileError::InvalidSeek));
        assert_eq!(files.write(&mut io, handle, &[1]).error, Some(FileError::WrongMode));
        files.close(&mut io, handle).unwrap();
        assert_eq!(files.stat(handle), Err(FileError::InvalidHandle));
    }
}

#[test]
fn cyclic_photo_reads_and_seeks_fail_without_losing_position_or_neighbor() {
    let drive = Drive::parse(b'A').unwrap();
    let root = MediaPath::root(drive);
    let selected = EntryName::parse("PHOTO.JPG").unwrap();
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        for (links, bytes) in [(&[(5, 5)][..], 1024u32),
            (&[(5, 9), (9, 5)][..], 1536),
            (&[(5, 9), (9, 11), (11, 9)][..], 2048)] {
            let (layout, mut image) = browse_image(kind);
            for &(cluster, next) in links { put_fat(&mut image, &layout, cluster, next); }
            let root_sector = if kind == FatKind::Fat32 { 10 } else { 9 };
            image[root_sector * 512 + 28..root_sector * 512 + 32].copy_from_slice(&bytes.to_le_bytes());
            let original = image.clone();
            let mut io = HostVolume::adopt(&mut image, 512).unwrap();
            let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
            let mut files = FileCpu::new(layout, None).unwrap();
            let mut browse = PlaybackBrowse::open(&mut catalog, root, Some(&selected)).unwrap();
            let mut output = [0; 2048];

            // Exercise the actual browse reader in both transfer patterns.
            let mut reader = browse.open_current(&mut catalog, &mut files).unwrap();
            assert_eq!(reader.read(&mut output), Err(FileError::Read));
            let closed = reader.close().unwrap();
            assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
            let mut reader = browse.open_current(&mut catalog, &mut files).unwrap();
            assert_eq!(reader.read(&mut output[..512]), Ok(512));
            assert_eq!(&output[..512], &[0x31; 512]);
            let mut rejected = false;
            for _ in 1..bytes / 512 {
                match reader.read(&mut output[..512]) {
                    Ok(512) => (),
                    Err(FileError::Read) => { rejected = true; break; }
                    other => panic!("unexpected read: {other:?}"),
                }
            }
            assert!(rejected);
            reader.close().unwrap();

            // The shared reader exposes the rollback position and seek status.
            let entry = browse.current(&mut catalog).unwrap().unwrap();
            let handle = files.open(catalog.io(), entry, OpenMode::Read).unwrap();
            assert_eq!(files.read(catalog.io(), handle, &mut output), Err(FileError::Read));
            assert_eq!(files.stat(handle).unwrap().position, 0);
            assert_eq!(files.read(catalog.io(), handle, &mut output[..512]), Ok(512));
            assert_eq!(files.read(catalog.io(), handle, &mut output), Err(FileError::Read));
            assert_eq!(files.stat(handle).unwrap().position, 512);
            assert_eq!(files.seek(catalog.io(), handle, SeekFrom::End(-1)), Err(FileError::Chain));
            assert_eq!(files.stat(handle).unwrap().position, 512);
            assert_eq!(files.seek(catalog.io(), handle, SeekFrom::Start(1)), Ok(1));
            assert_eq!(files.read(catalog.io(), handle, &mut output[..1]), Ok(1));
            assert_eq!(output[0], 0x31);
            let mut previous = 2;
            let mut rejected = false;
            for target in (512..u64::from(bytes)).step_by(512) {
                match files.seek(catalog.io(), handle, SeekFrom::Start(target)) {
                    Ok(position) => { assert_eq!(position, target); previous = position; }
                    Err(FileError::Chain) => {
                        assert_eq!(files.stat(handle).unwrap().position, previous);
                        rejected = true;
                        break;
                    }
                    other => panic!("unexpected seek: {other:?}"),
                }
            }
            assert!(rejected);
            files.close(catalog.io(), handle).unwrap();
            assert_eq!(files.stat(handle), Err(FileError::InvalidHandle));

            browse.step(&mut catalog, Direction::Next).unwrap().unwrap();
            assert_frame_read(&browse, &mut catalog, &mut files, "ZPHOTO.JPG", 600, [0x52, 0x19]);
            assert_eq!(catalog.io().bytes(), original);
        }
    }
}

struct CountingVolume<'a> { inner: HostVolume<'a>, layout: Layout, fat_reads: usize }
impl SectorIo for CountingVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        if (self.layout.fat_start.0..self.layout.fat_start.0 + self.layout.fat_sectors.0).contains(&sector.0) {
            self.fat_reads += 1;
        }
        self.inner.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> { self.inner.write(sector, bytes) }
    fn flush(&mut self) -> Result<(), FormatError> { self.inner.flush() }
}

#[test]
fn fragmented_sequential_reads_and_forward_seeks_walk_the_fat_linearly() {
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let count = 128;
    let clusters: Vec<_> = (0..count).map(|i| 20 + (i * 31) % count).collect();
    for (i, &cluster) in clusters.iter().enumerate() {
        put_fat(&mut image, &layout, cluster, clusters.get(i + 1).copied().unwrap_or(0xffff));
        let start = (layout.data_start.0 + cluster - 2) as usize * 512;
        image[start..start + 512].fill(i as u8);
    }
    image[9 * 512 + 26..9 * 512 + 28].copy_from_slice(&(clusters[0] as u16).to_le_bytes());
    image[9 * 512 + 28..9 * 512 + 32].copy_from_slice(&(count * 512).to_le_bytes());
    let mut io = CountingVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(), layout, fat_reads: 0 };
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
    let mut output = [0; 512];
    for i in 0..count {
        // Alternate forward seeking across the cluster boundary with sequential reads.
        if i % 2 == 0 {
            assert_eq!(files.seek(&mut io, handle, SeekFrom::Start(u64::from(i) * 512)), Ok(u64::from(i) * 512));
            assert_eq!(files.read(&mut io, handle, &mut output[..511]), Ok(511));
            assert_eq!(&output[..511], &[i as u8; 511]);
            assert_eq!(files.read(&mut io, handle, &mut output[511..]), Ok(1));
        } else {
            assert_eq!(files.read(&mut io, handle, &mut output), Ok(512));
        }
        assert_eq!(output, [i as u8; 512]);
    }
    assert!(io.fat_reads <= 3 * count as usize, "{} FAT sector reads", io.fat_reads);
    assert_eq!(files.seek(&mut io, handle, SeekFrom::Start(511)), Ok(511));
    assert_eq!(files.read(&mut io, handle, &mut output[..2]), Ok(2));
    assert_eq!(&output[..2], &[0, 1]);
    files.close(&mut io, handle).unwrap();
}

#[test]
fn append_overwrite_and_truncate_publish_bytes_to_a_reopened_catalog() {
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        let (layout, mut image) = fat_image(kind, false);
        let mut io = HostVolume::adopt(&mut image, 512).unwrap();
        let entry = resolve(&mut io, layout);
        let mut files = FileCpu::new(layout, None).unwrap();
        let handle = files.open(&mut io, entry, OpenMode::Append).unwrap();
        assert_eq!(files.stat(handle).unwrap().position, 700);
        assert_eq!(files.write(&mut io, handle, &[0x93; 800]), WriteOutcome { bytes: 800, error: None });
        files.seek(&mut io, handle, SeekFrom::Start(511)).unwrap();
        assert_eq!(files.write(&mut io, handle, &[0xa4, 0xb5]).bytes, 2);
        files.close_with_options(&mut io, handle, CloseOptions { final_size: Some(1100), modified: None }).unwrap();
        let entry = resolve(&mut io, layout);
        assert_eq!(entry.size.0, 1100);
        let reader = files.open(&mut io, entry, OpenMode::Read).unwrap();
        let mut bytes = [0; 1100];
        files.read(&mut io, reader, &mut bytes).unwrap();
        assert_eq!(&bytes[..511], &[0x31; 511]);
        assert_eq!(&bytes[511..513], &[0xa4, 0xb5]);
        assert_eq!(&bytes[513..700], &[0x72; 187]);
        assert_eq!(&bytes[700..], &[0x93; 400]);
        files.close(&mut io, reader).unwrap();
    }
}

#[test]
fn write_open_releases_the_old_chain_and_publishes_new_content() {
    let (layout, mut image) = fat_image(FatKind::Fat12, false);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Write).unwrap();
    assert_eq!(files.stat(handle).unwrap().bytes, 0);
    assert_eq!(files.read(&mut io, handle, &mut [0]), Err(FileError::WrongMode));
    assert_eq!(files.write(&mut io, handle, b"new bytes").bytes, 9);
    files.close(&mut io, handle).unwrap();
    let entry = resolve(&mut io, layout);
    assert_eq!(entry.size.0, 9);
    let reader = files.open(&mut io, entry, OpenMode::Read).unwrap();
    let mut output = [0; 9];
    files.read(&mut io, reader, &mut output).unwrap();
    assert_eq!(&output, b"new bytes");
}

#[test]
fn cancellation_and_readonly_refuse_without_writing_data() {
    let (layout, mut image) = fat_image(FatKind::Fat16, true);
    let before = image.clone();
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    assert_eq!(files.open(&mut io, entry, OpenMode::Append), Err(FileError::ReadOnly));
    let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
    files.cancel(handle).unwrap();
    assert_eq!(files.read(&mut io, handle, &mut [0]), Err(FileError::Cancelled));
    files.close(&mut io, handle).unwrap();
    assert_eq!(io.bytes(), before);
}

#[test]
fn fat12_sector_boundary_mutation_preserves_neighbor_and_both_copies() {
    let layout = layout(FatKind::Fat12);
    let mut image = vec![0; 1024 * 512];
    put_fat(&mut image, &layout, 340, 0x456);
    put_fat(&mut image, &layout, 341, 0x789);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    crate::filesystem_file_cpu::set_fat_entry(&mut io, &layout, Cluster(341), 0xabc).unwrap();
    for start in [512usize, 5 * 512] {
        assert_eq!(&io.bytes()[start + 510..start + 513], &[0x56, 0xc4, 0xab]);
    }
}

fn exfat_image(size: u64, contiguous: bool) -> (Layout, Vec<u8>, ExfatAllocation) {
    let layout = layout(FatKind::ExFat);
    let mut image = vec![0; 1024 * 512];
    put_fat(&mut image, &layout, 2, u32::MAX);
    put_fat(&mut image, &layout, 3, u32::MAX);
    let root = 10 * 512;
    image[root] = 0x81;
    image[root + 20..root + 24].copy_from_slice(&3u32.to_le_bytes());
    image[root + 24..root + 32].copy_from_slice(&50u64.to_le_bytes());
    let primary = root + 32;
    image[primary] = 0x85;
    image[primary + 1] = 2;
    image[primary + 4] = 0x20;
    let stream = primary + 32;
    image[stream] = 0xc0;
    image[stream + 1] = if contiguous { 3 } else { 1 };
    image[stream + 3] = 9;
    image[stream + 8..stream + 16].copy_from_slice(&600u64.to_le_bytes());
    image[stream + 20..stream + 24].copy_from_slice(&4u32.to_le_bytes());
    image[stream + 24..stream + 32].copy_from_slice(&size.to_le_bytes());
    let name = stream + 32;
    image[name] = 0xc1;
    for (index, unit) in "PHOTO.JPG".encode_utf16().enumerate() { image[name + 2 + index * 2..name + 4 + index * 2].copy_from_slice(&unit.to_le_bytes()); }
    let checksum = image[primary..primary + 96].iter().enumerate().filter(|(index, _)| *index != 2 && *index != 3)
        .fold(0u16, |sum, (_, byte)| sum.rotate_right(1).wrapping_add(u16::from(*byte)));
    image[primary + 2..primary + 4].copy_from_slice(&checksum.to_le_bytes());
    image[11 * 512] = 3; // root directory and allocation bitmap
    let clusters = if contiguous { [4, 5, 6] } else { [4, 7, 9] };
    let clusters = &clusters[..size.div_ceil(512) as usize];
    for (index, &cluster) in clusters.iter().enumerate() {
        image[11 * 512] |= 1 << (cluster - 2);
        if !contiguous {
            put_fat(&mut image, &layout, cluster, clusters.get(index + 1).copied().unwrap_or(u32::MAX));
        }
        let start = (layout.data_start.0 + cluster - 2) as usize * 512;
        image[start..start + 512].fill(if index == 0 { 0x31 } else { 0x72 });
    }
    (layout, image, ExfatAllocation { bitmap_first: Cluster(3), bitmap_bytes: 50 })
}

#[test]
fn playback_raf_embedded_range_requires_initialized_exfat_bytes() {
    use crate::media_parser::{MediaError, MediaFormat, ThumbRange};
    use crate::playback_browse::{BrowseError, PhotoSource};
    let (layout, mut image, bitmap) = exfat_image(700, true);
    // Keep the 600 initialized bytes but declare a 512-byte JPEG at offset
    // 144. Its header fits, while the full declaration would include 56
    // logical zero-fill bytes. The partial header metadata remains usable.
    let primary = 10 * 512 + 32;
    let name = primary + 64;
    for (index, unit) in "PHOTO.RAF".encode_utf16().enumerate() {
        image[name + 2 + index * 2..name + 4 + index * 2].copy_from_slice(&unit.to_le_bytes());
    }
    let checksum = image[primary..primary + 96].iter().enumerate().filter(|(index, _)| *index != 2 && *index != 3)
        .fold(0u16, |sum, (_, byte)| sum.rotate_right(1).wrapping_add(u16::from(*byte)));
    image[primary + 2..primary + 4].copy_from_slice(&checksum.to_le_bytes());
    let data = (layout.data_start.0 + 2) as usize * 512;
    let header = &mut image[data..data + 0x90];
    header.fill(0);
    header[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
    header[0x54..0x58].copy_from_slice(&0x90u32.to_be_bytes());
    header[0x58..0x5c].copy_from_slice(&512u32.to_be_bytes());
    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0, 7, b'J', b'F', b'I', b'F', 0,
        0xff, 0xc0, 0, 17, 8, 0, 120, 0, 160, 3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1, 0xff, 0xd9];
    image[data + 0x90..data + 0x90 + jpeg.len()].copy_from_slice(&jpeg);
    let drive = Drive::parse(b'A').unwrap();
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, Some(bitmap)).unwrap();
    let browse = PlaybackBrowse::open(&mut catalog, MediaPath::root(drive), None).unwrap();
    let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut [0; 32]).unwrap();
    assert_eq!(photo.information().format, MediaFormat::Raf);
    assert_eq!(photo.information().embedded_image, Some(ThumbRange { offset: 0x90, bytes: 512 }));
    assert!(matches!(photo.open_source(PhotoSource::Embedded), Err(BrowseError::Media(MediaError::Truncated))));
    let mut full = photo.open_source(PhotoSource::Full).unwrap();
    let mut bytes = [0xff; 700];
    assert_eq!(full.read(&mut bytes), Ok(700));
    assert_eq!(&bytes[0x90..0x90 + jpeg.len()], &jpeg);
    assert_eq!(&bytes[600..], &[0; 100]);
    assert_eq!(full.read(&mut [0]), Err(FileError::EndOfFile));
    let close = full.close().unwrap();
    drop(photo);
    assert_eq!(files.stat(close.handle), Err(FileError::InvalidHandle));
}

#[test]
fn exfat_contiguous_tail_zeros_and_extension_survive_reopen() {
    let (layout, mut image, bitmap) = exfat_image(700, true);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, Some(bitmap)).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Append).unwrap();
    files.seek(&mut io, handle, SeekFrom::Start(590)).unwrap();
    let mut tail = [0xff; 110];
    files.read(&mut io, handle, &mut tail).unwrap();
    assert_eq!(&tail[..10], &[0x72; 10]);
    assert_eq!(&tail[10..], &[0; 100]);
    assert_eq!(files.write(&mut io, handle, &[0xa9; 500]), WriteOutcome { bytes: 500, error: None });
    files.close(&mut io, handle).unwrap();
    let entry = resolve(&mut io, layout);
    assert_eq!(entry.size.0, 1200);
    assert_eq!(entry.valid_size.0, 1200);
    assert!(!entry.contiguous);
    let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
    files.seek(&mut io, handle, SeekFrom::Start(590)).unwrap();
    let mut output = [0; 610];
    files.read(&mut io, handle, &mut output).unwrap();
    assert_eq!(&output[..10], &[0x72; 10]);
    assert_eq!(&output[10..110], &[0; 100]);
    assert_eq!(&output[110..], &[0xa9; 500]);
}

struct FaultVolume<'a> { inner: HostVolume<'a>, fail_sector: Option<Sector>, read_error: Option<Sector>, flush_error: bool }
impl SectorIo for FaultVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        if self.read_error == Some(sector) {
            self.read_error = None;
            return Err(FormatError::Device(0x101));
        }
        self.inner.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.fail_sector == Some(sector) { return Err(FormatError::Device(0x101)); }
        self.inner.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> { if self.flush_error { Err(FormatError::Flush) } else { self.inner.flush() } }
}

#[test]
fn exfat_read_and_seek_zero_fill_without_reading_uninitialized_sectors() {
    for contiguous in [true, false] {
        let (layout, mut image, bitmap) = exfat_image(1500, contiguous);
        let uninitialized = Sector(layout.data_start.0 + if contiguous { 6 - 2 } else { 9 - 2 });
        let mut io = FaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
            fail_sector: None, read_error: Some(uninitialized), flush_error: false };
        let entry = resolve(&mut io, layout);
        let mut files = FileCpu::new(layout, Some(bitmap)).unwrap();
        let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
        let mut output = [0xff; 1500];
        assert_eq!(files.read(&mut io, handle, &mut output), Ok(1500));
        assert_eq!(&output[..512], &[0x31; 512]);
        assert_eq!(&output[512..600], &[0x72; 88]);
        assert_eq!(&output[600..], &[0; 900]);
        assert_eq!(files.seek(&mut io, handle, SeekFrom::Start(1200)), Ok(1200));
        output[..300].fill(0xff);
        assert_eq!(files.read(&mut io, handle, &mut output[..300]), Ok(300));
        assert_eq!(&output[..300], &[0; 300]);
        assert_eq!(io.read_error, Some(uninitialized));
        files.close(&mut io, handle).unwrap();
    }
}

#[test]
fn partial_write_reports_completed_bytes_and_close_failure_releases_handle() {
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let mut io = FaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(), fail_sector: None, read_error: None, flush_error: false };
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Append).unwrap();
    files.seek(&mut io, handle, SeekFrom::Start(0)).unwrap();
    io.fail_sector = Some(Sector(17));
    assert_eq!(files.write(&mut io, handle, &[0x8b; 700]), WriteOutcome { bytes: 512, error: Some(FileError::Write) });
    assert_eq!(files.stat(handle).unwrap().position, 512);
    io.fail_sector = None;
    files.close(&mut io, handle).unwrap();
    let entry = resolve(&mut io, layout);
    let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
    let mut output = [0; 700];
    files.read(&mut io, handle, &mut output).unwrap();
    assert_eq!(&output[..512], &[0x8b; 512]);
    assert_eq!(&output[512..], &[0x72; 188]);
    io.flush_error = true;
    assert_eq!(files.close(&mut io, handle), Err(FileError::Flush));
    assert_eq!(files.stat(handle), Err(FileError::InvalidHandle));
}

#[test]
fn playback_read_and_close_errors_leave_no_shared_handle_leaks() {
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let original = image.clone();
    let drive = Drive::parse(b'A').unwrap();
    {
        let mut io = FaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
            fail_sector: None, read_error: Some(Sector(17)), flush_error: false };
        let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut files = FileCpu::new(layout, None).unwrap();
        let browse = PlaybackBrowse::open(&mut catalog, MediaPath::root(drive), None).unwrap();
        let mut output = [0; 700];
        {
            let mut reader = browse.open_current(&mut catalog, &mut files).unwrap();
            assert_eq!(reader.read(&mut []), Err(FileError::EmptyTransfer));
            assert_eq!(reader.read(&mut output), Err(FileError::Read));
            assert_eq!(reader.read(&mut output), Ok(700));
            assert_eq!(&output[..512], &[0x31; 512]);
            assert_eq!(&output[512..], &[0x72; 188]);
            assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
        }

        catalog.io().read_error = Some(Sector(17));
        {
            let mut reader = browse.open_current(&mut catalog, &mut files).unwrap();
            assert_eq!(reader.read(&mut output), Err(FileError::Read));
        }

        catalog.io().flush_error = true;
        let reader = browse.open_current(&mut catalog, &mut files).unwrap();
        assert_eq!(reader.close(), Err(FileError::Flush));
        catalog.io().flush_error = false;

        let entry = browse.current(&mut catalog).unwrap().unwrap();
        let handles: Vec<_> = (0..16).map(|_| files.open(catalog.io(), entry, OpenMode::Read).unwrap()).collect();
        assert!(matches!(browse.open_current(&mut catalog, &mut files), Err(CatalogError::File(FileError::TooManyOpenFiles))));
        for handle in handles { files.close(catalog.io(), handle).unwrap(); }
        assert_frame_read(&browse, &mut catalog, &mut files, "PHOTO.JPG", 700, [0x31, 0x72]);
    }
    assert_eq!(image, original);
}

#[test]
fn handle_exhaustion_and_reuse_do_not_revive_closed_handles() {
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handles: Vec<_> = (0..16).map(|_| files.open(&mut io, entry, OpenMode::Read).unwrap()).collect();
    assert_eq!(files.open(&mut io, entry, OpenMode::Read), Err(FileError::TooManyOpenFiles));
    assert_eq!(files.read(&mut io, handles[0], &mut []), Err(FileError::EmptyTransfer));
    files.close(&mut io, handles[0]).unwrap();
    let replacement = files.open(&mut io, entry, OpenMode::Read).unwrap();
    assert_ne!(replacement, handles[0]);
    assert_eq!(files.close(&mut io, handles[0]), Err(FileError::InvalidHandle));
    assert_eq!(files.stat(replacement).unwrap().bytes, 700);
}

#[test]
fn no_space_preflight_preserves_the_original_file_and_position() {
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    for cluster in 2..layout.clusters + 2 {
        if cluster != 5 { put_fat(&mut image, &layout, cluster, 0xffff); }
    }
    let original = image.clone();
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Append).unwrap();
    assert_eq!(files.write(&mut io, handle, &[0xa6; 400]), WriteOutcome { bytes: 0, error: Some(FileError::NoSpace) });
    assert_eq!(files.stat(handle).unwrap().position, 700);
    assert_eq!(io.bytes(), original);
}

#[test]
fn sector_2048_partial_writes_preserve_surrounding_bytes() {
    let mut layout = layout(FatKind::Fat16);
    layout.sector_bytes = 2048;
    let mut image = vec![0; 1024 * 2048];
    for start in [2048usize, 5 * 2048] {
        image[start + 10..start + 12].copy_from_slice(&9u16.to_le_bytes());
        image[start + 18..start + 20].copy_from_slice(&0xffffu16.to_le_bytes());
    }
    let entry = &mut image[9 * 2048..9 * 2048 + 32];
    entry[..11].copy_from_slice(b"PHOTO   JPG");
    entry[11] = 0x20;
    entry[26..28].copy_from_slice(&5u16.to_le_bytes());
    entry[28..32].copy_from_slice(&3000u32.to_le_bytes());
    image[13 * 2048..14 * 2048].fill(0x31);
    image[17 * 2048..18 * 2048].fill(0x72);
    let mut io = HostVolume::adopt(&mut image, 2048).unwrap();
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Append).unwrap();
    files.seek(&mut io, handle, SeekFrom::Start(2047)).unwrap();
    assert_eq!(files.write(&mut io, handle, &[0xac, 0xbd]).bytes, 2);
    files.close(&mut io, handle).unwrap();
    assert_eq!(&io.bytes()[13 * 2048 + 2046..14 * 2048], &[0x31, 0xac]);
    assert_eq!(&io.bytes()[17 * 2048..17 * 2048 + 2], &[0xbd, 0x72]);
}

struct CancellingVolume<'a, 'c> {
    inner: HostVolume<'a>,
    cancellation: &'c crate::filesystem_file_cpu::FileCancellation,
    cancel_after: Sector,
}
impl SectorIo for CancellingVolume<'_, '_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> { self.inner.read(sector, output) }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.inner.write(sector, bytes)?;
        if sector == self.cancel_after { self.cancellation.cancel(); }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), FormatError> { self.inner.flush() }
}

#[test]
fn in_flight_cancellation_publishes_only_completed_write_sectors() {
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let cancellation = crate::filesystem_file_cpu::FileCancellation::new();
    let mut io = CancellingVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
        cancellation: &cancellation, cancel_after: Sector(13) };
    let entry = resolve(&mut io, layout);
    let mut files = FileCpu::new(layout, None).unwrap();
    let handle = files.open(&mut io, entry, OpenMode::Append).unwrap();
    files.seek(&mut io, handle, SeekFrom::Start(0)).unwrap();
    assert_eq!(files.write_controlled(&mut io, handle, &[0x9c; 700], &cancellation),
        WriteOutcome { bytes: 512, error: Some(FileError::Cancelled) });
    files.close(&mut io, handle).unwrap();
    let entry = resolve(&mut io, layout);
    let reader = files.open(&mut io, entry, OpenMode::Read).unwrap();
    let mut output = [0; 700];
    files.read(&mut io, reader, &mut output).unwrap();
    assert_eq!(&output[..512], &[0x9c; 512]);
    assert_eq!(&output[512..], &[0x72; 188]);
}

#[test]
fn sector_worker_creates_appends_and_reopens_dcf_files() {
    use crate::filesystem_worker::{SectorFileWorker, completion::ClientStatus};
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let drive = Drive::parse(b'A').unwrap();
    let mut catalog = Catalog::new(&mut io, layout, drive).unwrap();
    catalog.create(&MediaPath::root(drive), EntryName::parse("DCIM").unwrap(),
        crate::filesystem_catalog::CreateKind::Directory).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let path = "A:/DCIM/100_FUJI/DSCF0001.JPG";
    assert_eq!(worker.open(path, OpenMode::Append).status, Err(CatalogError::NotFound));
    assert_eq!(worker.open("A:/MISSING/DSCF0001.JPG", OpenMode::Write).status,
        Err(CatalogError::NotFound));
    let opened = worker.open(path, OpenMode::Write);
    assert_eq!(opened.status.unwrap().status, ClientStatus::OK);
    let handle = opened.value.unwrap();
    let written = worker.write(handle, &[0xa6; 777]);
    assert_eq!((written.status.unwrap().status, written.value), (ClientStatus::OK, 777));
    assert_eq!(worker.delete(path).status, Err(CatalogError::FileInUse));
    assert_eq!(worker.close(handle).status.unwrap().status, ClientStatus::OK);
    assert_eq!(worker.stat(handle), Err(FileError::InvalidHandle));

    let appended = worker.open(path, OpenMode::Append);
    assert_eq!(appended.status.unwrap().status, ClientStatus::OK);
    let append_handle = appended.value.unwrap();
    assert_ne!(append_handle, handle);
    let stale = worker.write(handle, b"x");
    assert_eq!((stale.status.unwrap().status, stale.value), (ClientStatus(14), 0));
    let seek = worker.seek_end(append_handle);
    assert_eq!((seek.status.unwrap().status, seek.value), (ClientStatus::OK, 0));
    assert_eq!(worker.stat(append_handle).unwrap().position, 777);
    let tail = worker.write(append_handle, &[0x6b; 350]);
    assert_eq!((tail.status.unwrap().status, tail.value), (ClientStatus::OK, 350));
    assert_eq!(worker.close(append_handle).status.unwrap().status, ClientStatus::OK);
    let (catalog, files) = worker.file_context();
    let path = MediaPath::parse(path).unwrap();
    let entry = catalog.resolve(&path).unwrap();
    assert_eq!(entry.name, EntryName::parse("DSCF0001.JPG").unwrap());
    assert_eq!(entry.size.0, 1127);
    let reader = files.open(catalog.io(), entry, OpenMode::Read).unwrap();
    let mut bytes = [0; 1127];
    assert_eq!(files.read(catalog.io(), reader, &mut bytes), Ok(1127));
    assert_eq!(&bytes[..777], &[0xa6; 777]);
    assert_eq!(&bytes[777..], &[0x6b; 350]);
    files.close(catalog.io(), reader).unwrap();
}

fn completed<I: SectorIo>(service: &mut crate::filesystem_worker::PlaybackFileService<'_, '_, I>,
    request: crate::filesystem_worker::FileRequest<'_>) -> crate::filesystem_worker::FileCompletion {
    let mut response = None;
    service.submit(request, |completion| response = Some(completion));
    response.unwrap()
}

#[test]
fn playback_requests_require_selection_after_same_slot_replacement_and_refuse_active_writer() {
    use crate::filesystem_worker::{FileCompletion, FileRequest, SectorFileWorker, WorkerReply,
        completion::{translate, RawStatus}};

    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let mut io = HostVolume::adopt(&mut image, 512).unwrap();
    let drive = Drive::parse(b'A').unwrap();
    let catalog = Catalog::new(&mut io, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let path = MediaPath::parse("A:/PHOTO.JPG").unwrap();
    let previous = {
        let mut playback = worker.playback();
        let FileCompletion::Selected(reply) = completed(&mut playback, FileRequest::Select(&path)) else { panic!() };
        assert_eq!(reply.status, Ok(translate(RawStatus(0))));
        reply.value.unwrap()
    };
    assert_eq!(worker.delete("A:/PHOTO.JPG").status, Ok(translate(RawStatus(0))));
    let opened = worker.create_exclusive(&path);
    assert_eq!(opened.status, Ok(translate(RawStatus(0))));
    let handle = opened.value.unwrap();
    assert_eq!(worker.write(handle, b"replacement").status, Ok(translate(RawStatus(0))));
    assert_eq!(worker.close(handle).status, Ok(translate(RawStatus(0))));
    let replacement = worker.catalog().resolve(&path).unwrap();
    assert_eq!(previous.location, replacement.location);
    assert_ne!(previous.size, replacement.size);
    let replacement_image = worker.catalog().io().bytes().to_vec();
    {
        let mut playback = worker.playback();
        // No selection token escaped the old service, even though the path
        // and physical record location have been reused.
        assert_eq!(completed(&mut playback, FileRequest::Protect { protected: true, cancelled: false }),
            FileCompletion::Protected(WorkerReply { value: None, status: Err(CatalogError::NotFound) }));
        assert_eq!(completed(&mut playback, FileRequest::Select(&path)),
            FileCompletion::Selected(WorkerReply { value: Some(replacement), status: Ok(translate(RawStatus(0))) }));
        let missing = MediaPath::parse("A:/NOFILE.JPG").unwrap();
        assert_eq!(completed(&mut playback, FileRequest::Select(&missing)),
            FileCompletion::Selected(WorkerReply { value: None, status: Err(CatalogError::NotFound) }));
        assert_eq!(completed(&mut playback, FileRequest::Protect { protected: true, cancelled: false }),
            FileCompletion::Protected(WorkerReply { value: None, status: Err(CatalogError::NotFound) }));
    }
    assert_eq!(worker.catalog().io().bytes(), &replacement_image);
    assert_eq!(worker.catalog().resolve(&path).unwrap(), replacement);
    let writer = worker.open("A:/PHOTO.JPG", OpenMode::Append).value.unwrap();
    {
        let mut playback = worker.playback();
        assert_eq!(completed(&mut playback, FileRequest::Select(&path)),
            FileCompletion::Selected(WorkerReply { value: Some(replacement), status: Ok(translate(RawStatus(0))) }));
        assert_eq!(completed(&mut playback, FileRequest::Protect { protected: true, cancelled: false }),
            FileCompletion::Protected(WorkerReply { value: None, status: Err(CatalogError::FileInUse) }));
        assert_eq!(completed(&mut playback, FileRequest::OpenRead),
            FileCompletion::Opened(WorkerReply { value: (), status: Ok(translate(RawStatus(FileError::WrongMode.status()))) }));
        let mut output = [0x7f; 4];
        assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut output }),
            FileCompletion::Read(WorkerReply { value: 0, status: Ok(translate(RawStatus(FileError::InvalidHandle.status()))) }));
        assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Start(0))),
            FileCompletion::Sought(WorkerReply { value: None, status: Ok(translate(RawStatus(FileError::InvalidHandle.status()))) }));
        assert_eq!(output, [0x7f; 4]);
        assert_eq!(completed(&mut playback, FileRequest::Close),
            FileCompletion::Closed(WorkerReply { value: 0, status: Ok(translate(RawStatus(FileError::InvalidHandle.status()))) }));
    }
    assert_eq!(worker.close(writer).status, Ok(translate(RawStatus(0))));
    assert_eq!(worker.catalog().resolve(&path).unwrap(), replacement);
    assert_eq!(worker.catalog().io().bytes(), &replacement_image);
    {
        let mut playback = worker.playback();
        assert_eq!(completed(&mut playback, FileRequest::Select(&path)),
            FileCompletion::Selected(WorkerReply { value: Some(replacement), status: Ok(translate(RawStatus(0))) }));
        let FileCompletion::Protected(reply) = completed(&mut playback, FileRequest::Protect { protected: true, cancelled: false }) else { panic!() };
        assert_eq!(reply.status, Ok(translate(RawStatus(0))));
        assert!(reply.value.unwrap().attributes.protected());
    }
    assert!(worker.catalog().resolve(&path).unwrap().attributes.protected());
}

#[test]
fn playback_requests_own_only_the_selected_read_stream_on_each_mount() {
    use crate::filesystem_worker::{FileCompletion, FileRequest, SectorFileWorker, WorkerReply,
        completion::{translate, RawStatus}};
    let ok = Ok(translate(RawStatus(0)));
    let invalid = Ok(translate(RawStatus(FileError::InvalidHandle.status())));
    let root = MediaPath::root(Drive::parse(b'A').unwrap());
    let selected = root.join(&EntryName::parse("ZPHOTO.JPG").unwrap()).unwrap();
    let other = root.join(&EntryName::parse("APHOTO.JPG").unwrap()).unwrap();
    let mut previous_mount_handle = None;
    for _ in 0..2 {
        let (layout, mut image) = browse_image(FatKind::Fat16);
        let before = image.clone();
        let mut io = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = Catalog::new(&mut io, layout, root.drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let foreign = worker.open("A:/PHOTO.JPG", OpenMode::Read).value.unwrap();
        if let Some(previous) = previous_mount_handle {
            // The raw table generations actually collide across mounts.
            assert_eq!(foreign, previous);
        }
        previous_mount_handle = Some(foreign);
        {
            let (catalog, files) = worker.file_context();
            let mut prefix = [0; 17];
            assert_eq!(files.read(catalog.io(), foreign, &mut prefix), Ok(17));
            assert_eq!(prefix, [0x31; 17]);
        }
        let foreign_stat = worker.stat(foreign).unwrap();
        {
            let mut playback = worker.playback();
            let mut output = [0xff; 600];
            let refused_read = FileCompletion::Read(WorkerReply { value: 0, status: invalid });
            let refused_close = FileCompletion::Closed(WorkerReply { value: 0, status: invalid });
            let refused_seek = FileCompletion::Sought(WorkerReply { value: None, status: invalid });
            // A fresh session cannot address any unrelated reader, even if
            // an application still knows its raw handle from another mount.
            assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut output }), refused_read);
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Start(1))), refused_seek);
            assert_eq!(completed(&mut playback, FileRequest::Close), refused_close);
            assert_eq!(completed(&mut playback, FileRequest::OpenRead),
                FileCompletion::Opened(WorkerReply { value: (), status: Err(CatalogError::NotFound) }));
            assert_eq!(output, [0xff; 600]);
            let FileCompletion::Selected(reply) = completed(&mut playback, FileRequest::Select(&selected)) else { panic!() };
            assert_eq!(reply.status, ok);
            assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut output }), refused_read);
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Start(1))), refused_seek);
            assert_eq!(completed(&mut playback, FileRequest::Close), refused_close);
            assert_eq!(completed(&mut playback, FileRequest::OpenRead),
                FileCompletion::Opened(WorkerReply { value: (), status: ok }));
            assert_eq!(completed(&mut playback, FileRequest::OpenRead),
                FileCompletion::Opened(WorkerReply { value: (), status: Err(CatalogError::FileInUse) }));
            assert_eq!(completed(&mut playback, FileRequest::Select(&other)),
                FileCompletion::Selected(WorkerReply { value: None, status: Err(CatalogError::FileInUse) }));
            assert_eq!(playback.selected_path(), Some(&selected));
            assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut output }),
                FileCompletion::Read(WorkerReply { value: 600, status: ok }));
            assert_eq!(&output[..512], &[0x52; 512]);
            assert_eq!(&output[512..], &[0x19; 88]);
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Current(-100))),
                FileCompletion::Sought(WorkerReply { value: Some(500), status: ok }));
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Current(-501))),
                FileCompletion::Sought(WorkerReply { value: None, status: Ok(translate(RawStatus(FileError::InvalidSeek.status()))) }));
            let mut across = [0; 25];
            assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut across }),
                FileCompletion::Read(WorkerReply { value: 25, status: ok }));
            assert_eq!(&across[..12], &[0x52; 12]);
            assert_eq!(&across[12..], &[0x19; 13]);
            let size = reply.value.unwrap().size.0;
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Start(size + 1))),
                FileCompletion::Sought(WorkerReply { value: None, status: Ok(translate(RawStatus(FileError::InvalidSeek.status()))) }));
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::End(-1))),
                FileCompletion::Sought(WorkerReply { value: Some(size - 1), status: ok }));
            let mut tail = [0xff; 2];
            assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut tail }),
                FileCompletion::Read(WorkerReply { value: 1, status: ok }));
            assert_eq!(tail, [0x19, 0xff]);
            assert_eq!(completed(&mut playback, FileRequest::Read { output: &mut tail }),
                FileCompletion::Read(WorkerReply { value: 0, status: Ok(translate(RawStatus(FileError::EndOfFile.status()))) }));
            assert_eq!(completed(&mut playback, FileRequest::Close),
                FileCompletion::Closed(WorkerReply { value: 0, status: ok }));
            assert_eq!(completed(&mut playback, FileRequest::Close), refused_close);
            assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Start(0))), refused_seek);
        }
        // Abandon enough sessions to exhaust the sixteen-slot table if
        // any reader is leaked. The unrelated read handle stays live.
        for _ in 0..17 {
            let mut playback = worker.playback();
            let FileCompletion::Selected(reply) = completed(&mut playback, FileRequest::Select(&other)) else { panic!() };
            assert_eq!(reply.status, ok);
            assert_eq!(completed(&mut playback, FileRequest::OpenRead),
                FileCompletion::Opened(WorkerReply { value: (), status: ok }));
        }
        assert_eq!(worker.stat(foreign), Ok(foreign_stat));
        {
            let (catalog, files) = worker.file_context();
            let mut rest = [0; 683];
            assert_eq!(files.read(catalog.io(), foreign, &mut rest), Ok(683));
            assert_eq!(&rest[..495], &[0x31; 495]);
            assert_eq!(&rest[495..], &[0x72; 188]);
        }
        assert_eq!(worker.close(foreign).status, ok);
        assert_eq!(worker.catalog().io().bytes(), &before);
    }
}

#[test]
fn playback_requests_close_failure_is_terminal_and_abandoned_readers_do_not_leak() {
    use crate::filesystem_worker::{FileCompletion, FileRequest, SectorFileWorker, WorkerReply,
        completion::{translate, RawStatus}};
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let original = image.clone();
    let mut io = FaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
        fail_sector: None, read_error: None, flush_error: true };
    let path = MediaPath::parse("A:/PHOTO.JPG").unwrap();
    let mut worker = SectorFileWorker::new(Catalog::new(&mut io, layout, path.drive()).unwrap()).unwrap();
    let ok = Ok(translate(RawStatus(0)));
    {
        let mut playback = worker.playback();
        let FileCompletion::Selected(reply) = completed(&mut playback, FileRequest::Select(&path)) else { panic!() };
        assert_eq!(reply.status, ok);
        assert_eq!(completed(&mut playback, FileRequest::OpenRead),
            FileCompletion::Opened(WorkerReply { value: (), status: ok }));
        assert_eq!(completed(&mut playback, FileRequest::Close),
            FileCompletion::Closed(WorkerReply { value: 0, status: Ok(translate(RawStatus(FileError::Flush.status()))) }));
        assert_eq!(completed(&mut playback, FileRequest::Close),
            FileCompletion::Closed(WorkerReply { value: 0, status: Ok(translate(RawStatus(FileError::InvalidHandle.status()))) }));
        assert_eq!(completed(&mut playback, FileRequest::Seek(SeekFrom::Start(0))),
            FileCompletion::Sought(WorkerReply { value: None, status: Ok(translate(RawStatus(FileError::InvalidHandle.status()))) }));
        assert_eq!(completed(&mut playback, FileRequest::OpenRead),
            FileCompletion::Opened(WorkerReply { value: (), status: ok }));
        // Drop abandons the current read slot without reporting a successful
        // flush or performing another close on the failed provider.
    }
    for _ in 0..16 {
        let opened = worker.open("A:/PHOTO.JPG", OpenMode::Read);
        assert_eq!(opened.status, ok);
        assert!(opened.value.is_some());
    }
    assert_eq!(worker.catalog().io().inner.bytes(), &original);
}

#[test]
fn sector_worker_reports_partial_write_and_consumes_failed_close() {
    use crate::filesystem_worker::{SectorFileWorker, completion::{ClientStatus, MediaReport}};
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let mut io = FaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
        fail_sector: Some(Sector(10)), read_error: None, flush_error: true };
    let catalog = Catalog::new(&mut io, layout, Drive::parse(b'A').unwrap()).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let opened = worker.open("A:/PHOTO.JPG", OpenMode::Append);
    assert_eq!(opened.status.unwrap().status, ClientStatus::OK);
    let handle = opened.value.unwrap();
    let written = worker.write(handle, &[0x8b; 500]);
    assert_eq!(written.value, 324);
    assert_eq!(written.status.unwrap().status, ClientStatus::FAILED);
    assert_eq!(worker.stat(handle).unwrap().position, 1024);
    assert_eq!(worker.close(handle).status.unwrap().status, ClientStatus::FAILED);
    assert_eq!(worker.stat(handle), Err(FileError::InvalidHandle));
    assert_eq!(worker.close(handle).status.unwrap().report, Some(MediaReport(0x64)));
}

#[test]
fn frame_erase_success_is_not_inferred_from_zero_worker_return() {
    use crate::filesystem_worker::{SectorFileWorker, completion::ClientStatus};
    let (layout, mut image) = fat_image(FatKind::Fat16, false);
    let original = image.clone();
    let drive = Drive::parse(b'A').unwrap();
    {
        let mut io = FaultVolume { inner: HostVolume::adopt(&mut image, 512).unwrap(),
            fail_sector: Some(Sector(9)), read_error: None, flush_error: false };
        let catalog = Catalog::new(&mut io, layout, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut browse = PlaybackBrowse::open(worker.catalog(), MediaPath::root(drive), None).unwrap();
        let selected = browse.current(worker.catalog()).unwrap().unwrap();
        {
            let mut frame = browse.enter_frame_erase(&mut worker);
            let reply = frame.confirm().unwrap();
            assert_eq!(reply.value, 0);
            assert_eq!(reply.status.unwrap().status, ClientStatus::FAILED);
            assert_eq!(frame.current().unwrap(), Some(selected));
            frame.leave();
        }
        assert_eq!(worker.catalog().io().inner.bytes(), &original);
        worker.catalog().io().fail_sector = None;
        worker.catalog().io().flush_error = true;
        let mut frame = browse.enter_frame_erase(&mut worker);
        let reply = frame.confirm().unwrap();
        assert_eq!(reply.value, 0);
        assert_eq!(reply.status.unwrap().status, ClientStatus::FAILED);
        // A late failure doesn't imply rollback; the old name is retained,
        // and a missing entry is distinguishable from a cleared cursor.
        assert_eq!(frame.current(), Err(CatalogError::NotFound));
        assert_eq!(frame.step(Direction::Next), Err(CatalogError::NotFound));
        frame.leave();
    }
}
