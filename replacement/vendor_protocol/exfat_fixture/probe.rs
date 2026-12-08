//! Host-only fixture consumer. The volume was formatted by mkfs.exfat, not by this crate.
use std::{fs, io::Write, path::Path};
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CreateKind, Drive, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{FileError, OpenMode};
use xm1_vendor_protocol::filesystem_format::SectorCount;
use xm1_vendor_protocol::filesystem_mount::mount_exfat;
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::filesystem_worker::SectorFileWorker;
use xm1_vendor_protocol::playback_browse::{Direction, PhotoSource, PlaybackBrowse};
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner};
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
use save_fixture_support::{Profile, save_one};

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be a regular file");
    fs::read(path).unwrap()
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

fn save_numbered(mut catalog: Catalog<'_, HostVolume<'_>>, frames: &[Frame]) {
    let root = MediaPath::parse("A:/").unwrap();
    catalog.create(&root, EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut profile = Profile::new(NumberPair { directory: 0, file: 0 });
    let mut pairs = Vec::new();
    {
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
        for frame in frames {
            let selected = save_one(&mut owner, &frame.bytes, false);
            assert_eq!(selected.as_str(), frame.path);
            pairs.push(selected.pair());
        }
    }
    assert_eq!(profile.reads, frames.len());
    assert_eq!(profile.resets, 0);
    assert_eq!(profile.writes, pairs);
    assert_eq!(profile.pair, *pairs.last().unwrap());
    for frame in frames {
        let path = MediaPath::parse(&frame.path).unwrap();
        assert_eq!(worker.catalog().resolve(&path).unwrap().size.0, frame.bytes.len() as u64);
    }
    println!("numbered exFAT: {} JPEG develop/save-facade sessions, actual worker completions", frames.len());
}

fn verify(catalog: Catalog<'_, HostVolume<'_>>, frames: &[Frame], protected: bool, change: Option<bool>) {
    let directory = MediaPath::parse(DIRECTORY).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut browse = PlaybackBrowse::open(worker.catalog(), directory, None).unwrap();
    for index in (0..frames.len()).rev() {
        let frame = &frames[index];
        let (catalog, files) = worker.file_context();
        let mut photo = browse.inspect_current(catalog, files, &mut [0; 32]).unwrap();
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
        if index > 0 { browse.step(worker.catalog(), Direction::Previous).unwrap().unwrap(); }
    }
    assert_eq!(browse.step(worker.catalog(), Direction::Previous).unwrap(), None);
    if let Some(value) = change {
        browse.select(worker.catalog(), &frames[1].name).unwrap();
        let updated = browse.protect_current(&mut worker, value).unwrap();
        assert_eq!(updated.attributes.raw(), 0x20 | u16::from(value));
    }
    println!("reopened, browsed and compared {} JPEGs byte-for-byte; protected={protected}, change={change:?}", frames.len());
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 12);
    let mut image = regular_file(&args[1]);
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let backing = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let mut catalog = mount_exfat(&mut volume, backing, Drive::parse(b'A').unwrap()).unwrap();
    let layout = catalog.layout();
    let bitmap = catalog.allocation_bitmap().unwrap().unwrap();
    println!("boot: sectors={} fat={}+{} heap={} clusters={} root={} sectors/cluster={}; bitmap={}+{} bytes",
        layout.volume_sectors.0, layout.fat_start.0, layout.fat_sectors.0, layout.data_start.0, layout.clusters,
        layout.root.0, layout.cluster_sectors, bitmap.bitmap_first.0, bitmap.bitmap_bytes);
    let frames: Vec<_> = args[3..].chunks_exact(3).map(|fields| {
        let name = Path::new(&fields[0]).file_name().unwrap().to_str().unwrap();
        let bytes = regular_file(&fields[0]);
        assert!(bytes.len() > usize::from(layout.sector_bytes) * usize::from(layout.cluster_sectors));
        Frame { name: EntryName::parse(name).unwrap(), path: format!("{DIRECTORY}/{name}"), bytes,
            dimensions: (fields[1].parse().unwrap(), fields[2].parse().unwrap()) }
    }).collect();
    match args[0].as_str() {
        "save" => save(catalog, &frames),
        "save-session" => save_numbered(catalog, &frames),
        "protect" => verify(catalog, &frames, false, Some(true)),
        "unprotect" => verify(catalog, &frames, true, Some(false)),
        "verify" => { verify(catalog, &frames, false, None); return; }
        _ => panic!("fixture operation"),
    }
    fs::OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}
