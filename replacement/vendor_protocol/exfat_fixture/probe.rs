//! Host-only fixture consumer. The volume was formatted by mkfs.exfat, not by this crate.
use std::{fs, io::Write, num::NonZeroU16, path::Path};
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CreateKind, Drive, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{FileCpu, FileError, OpenMode};
use xm1_vendor_protocol::filesystem_format::{Cluster, FatKind, FormatClass, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState};
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::filesystem_worker::SectorFileWorker;
use xm1_vendor_protocol::playback_browse::{Direction, PhotoSource, PlaybackBrowse};

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be a regular file");
    fs::read(path).unwrap()
}

fn le32(bytes: &[u8], at: usize) -> u32 { u32::from_le_bytes(bytes[at..at+4].try_into().unwrap()) }
fn le64(bytes: &[u8], at: usize) -> u64 { u64::from_le_bytes(bytes[at..at+8].try_into().unwrap()) }

// Microsoft exFAT Main Boot Sector and Allocation Bitmap Directory Entry.
// Only the formatter's private fields come from select; every mounted geometry
// field is read from the independently formatted superfloppy.
fn mounted_layout(image: &[u8]) -> (Layout, Cluster, u64) {
    assert_eq!(&image[3..11], b"EXFAT   ");
    assert_eq!(le64(image, 64), 0);
    assert_eq!(image[108], 9);
    assert_eq!(image[110], 1);
    let sectors = SectorCount(u32::try_from(le64(image, 72)).unwrap());
    assert_eq!(image.len(), sectors.0 as usize * 512);
    let volume = VolumeDescriptor {
        sectors, geometry: Geometry { cylinders: 256, heads: NonZeroU16::new(4).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Capacity, write_state: WriteState(0), metadata_status: MetadataStatus(0),
        sector_bytes: 512, layout: None, next_free: Cluster(2), free_count: 0,
    };
    let mut layout = Layout::select(&volume).unwrap();
    layout.kind = FatKind::ExFat;
    layout.partition = Sector(0);
    layout.volume_sectors = sectors;
    layout.sector_bytes = 1 << image[108];
    layout.cluster_sectors = 1 << image[109];
    layout.fat_start = Sector(le32(image, 80));
    layout.reserved_sectors = u16::try_from(layout.fat_start.0).unwrap();
    layout.fat_sectors = SectorCount(le32(image, 84));
    layout.data_start = Sector(le32(image, 88));
    layout.clusters = le32(image, 92);
    layout.root = Cluster(le32(image, 96));
    layout.root_entries = 0;
    let root = (layout.data_start.0 + (layout.root.0 - 2) * u32::from(layout.cluster_sectors)) as usize * 512;
    let cluster_bytes = usize::from(layout.sector_bytes) * usize::from(layout.cluster_sectors);
    let record = image[root..root + cluster_bytes].chunks_exact(32).take_while(|raw| raw[0] != 0)
        .find(|raw| raw[0] == 0x81 && raw[1] == 0).unwrap();
    let bitmap_first = Cluster(le32(record, 20));
    let bitmap_bytes = le64(record, 24);
    assert_eq!(bitmap_bytes, u64::from(layout.clusters).div_ceil(8));
    println!("boot: sectors={} fat={}+{} heap={} clusters={} root={} sectors/cluster={}; bitmap={}+{} bytes",
        sectors.0, layout.fat_start.0, layout.fat_sectors.0, layout.data_start.0, layout.clusters,
        layout.root.0, layout.cluster_sectors, bitmap_first.0, bitmap_bytes);
    (layout, bitmap_first, bitmap_bytes)
}

struct Frame { name: EntryName, path: String, bytes: Vec<u8>, dimensions: (u32, u32) }
const DIRECTORY: &str = "A:/DCIM/100_FUJI";

fn save(catalog: Catalog<'_, HostVolume<'_>>, frames: &[Frame]) {
    let mut catalog = catalog;
    let root = MediaPath::parse("A:/").unwrap();
    let dcim = MediaPath::parse("A:/DCIM").unwrap();
    catalog.create(&root, EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
    catalog.create(&dcim, EntryName::parse("100_FUJI").unwrap(), CreateKind::Directory).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut previous = None;
    for frame in frames {
        let reply = worker.open(&frame.path, OpenMode::Write);
        assert_eq!(reply.status.unwrap().status.0, 0);
        let handle = reply.value.unwrap();
        if let Some(old) = previous {
            assert_ne!(old, handle);
            assert_eq!(worker.stat(old), Err(FileError::InvalidHandle));
        }
        let mut written = 0;
        for chunk in frame.bytes.chunks(777) {
            let reply = worker.write(handle, chunk);
            assert_eq!(reply.status.unwrap().status.0, 0);
            assert_eq!(reply.value as usize, chunk.len());
            written += chunk.len();
            let stat = worker.stat(handle).unwrap();
            assert_eq!((stat.bytes, stat.position), (written as u64, written as u64));
        }
        assert_eq!(worker.close(handle).status.unwrap().status.0, 0);
        assert_eq!(worker.stat(handle), Err(FileError::InvalidHandle));
        previous = Some(handle);
    }
    println!("worker created and closed {} cluster-spanning JPEGs; retired handles checked", frames.len());
}

fn verify(mut catalog: Catalog<'_, HostVolume<'_>>, frames: &[Frame], protected: bool, change: Option<bool>) {
    let directory = MediaPath::parse(DIRECTORY).unwrap();
    let mut files = FileCpu::new(catalog.layout(), catalog.allocation_bitmap().unwrap()).unwrap();
    let mut browse = PlaybackBrowse::open(&mut catalog, directory, None).unwrap();
    for index in (0..frames.len()).rev() {
        let frame = &frames[index];
        let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut [0; 32]).unwrap();
        assert_eq!(photo.entry().name, frame.name);
        assert_eq!(photo.entry().size.0, frame.bytes.len() as u64);
        assert_eq!(photo.entry().attributes.raw(), 0x20 | u16::from(protected && index == 1));
        let info = photo.information();
        assert_eq!((info.image_width, info.image_height), frame.dimensions);
        let mut reader = photo.open_source(PhotoSource::Full).unwrap();
        let mut chunk = [0; 777];
        let mut position = 0;
        while position < frame.bytes.len() {
            let n = reader.read(&mut chunk).unwrap();
            assert!(n > 0);
            assert_eq!(&chunk[..n], &frame.bytes[position..position+n]);
            position += n;
        }
        assert_eq!(reader.read(&mut chunk), Err(FileError::EndOfFile));
        let close = reader.close().unwrap();
        assert_eq!(close.status, 0);
        drop(photo);
        assert_eq!(files.stat(close.handle), Err(FileError::InvalidHandle));
        if index > 0 { browse.step(&mut catalog, Direction::Previous).unwrap().unwrap(); }
    }
    assert_eq!(browse.step(&mut catalog, Direction::Previous).unwrap(), None);
    if let Some(value) = change {
        browse.select(&mut catalog, &frames[1].name).unwrap();
        let updated = browse.protect_current(&mut catalog, value).unwrap();
        assert_eq!(updated.attributes.raw(), 0x20 | u16::from(value));
    }
    println!("reopened, browsed and compared {} JPEGs byte-for-byte; protected={protected}, change={change:?}", frames.len());
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 12);
    let mut image = regular_file(&args[1]);
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let (layout, bitmap_first, bitmap_bytes) = mounted_layout(&image);
    let frames: Vec<_> = args[3..].chunks_exact(3).map(|fields| {
        let name = Path::new(&fields[0]).file_name().unwrap().to_str().unwrap();
        let bytes = regular_file(&fields[0]);
        assert!(bytes.len() > usize::from(layout.sector_bytes) * usize::from(layout.cluster_sectors));
        Frame { name: EntryName::parse(name).unwrap(), path: format!("{DIRECTORY}/{name}"), bytes,
            dimensions: (fields[1].parse().unwrap(), fields[2].parse().unwrap()) }
    }).collect();
    let mut volume = HostVolume::adopt(&mut image, layout.sector_bytes).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, Drive::parse(b'A').unwrap()).unwrap();
    let bitmap = catalog.allocation_bitmap().unwrap().unwrap();
    assert_eq!((bitmap.bitmap_first, bitmap.bitmap_bytes), (bitmap_first, bitmap_bytes));
    match args[0].as_str() {
        "save" => save(catalog, &frames),
        "protect" => verify(catalog, &frames, false, Some(true)),
        "unprotect" => verify(catalog, &frames, true, Some(false)),
        "verify" => { verify(catalog, &frames, false, None); return; }
        _ => panic!("fixture operation"),
    }
    fs::OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}
