//! Host-only consumer of a separately formatted FAT16 image and its parsed geometry.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::num::NonZeroU16;
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CatalogError, CreateKind, Drive, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{CloseCompletion, FileCpu, FileError, OpenMode, WriteOutcome};
use xm1_vendor_protocol::filesystem_format::{Cluster, FatKind, FormatClass, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState};
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::playback_browse::{Direction, PhotoSource, PlaybackBrowse};

struct Frame {
    name: EntryName,
    dimensions: (u32, u32),
    bytes: Vec<u8>,
}

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be an ordinary file");
    fs::read(path).unwrap()
}

fn number(value: &str) -> u32 { value.parse().unwrap() }

fn mounted_layout(words: &[String], bytes: usize) -> Layout {
    let [first_fat, root, data, cluster_sectors, cluster_limit, root_entries] =
        core::array::from_fn::<_, 6, _>(|index| number(&words[index]));
    let sectors = SectorCount(u32::try_from(bytes / 512).unwrap());
    let volume = VolumeDescriptor {
        sectors,
        geometry: Geometry { cylinders: 256, heads: NonZeroU16::new(4).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Capacity, write_state: WriteState(0), metadata_status: MetadataStatus(0),
        sector_bytes: 512, layout: None, next_free: Cluster(2), free_count: 0,
    };
    // Layout::select supplies only the formatter's private fields. No mounted free-space
    // descriptor is consumed: FileCpu checks and allocates against the actual FAT.
    // All fields used for mounted sector I/O come from the independent parser or the
    // known superfloppy/two-FAT fixture contract.
    let mut layout = Layout::select(&volume).unwrap();
    layout.kind = FatKind::Fat16;
    layout.partition = Sector(0);
    layout.volume_sectors = sectors;
    layout.sector_bytes = 512;
    layout.cluster_sectors = u16::try_from(cluster_sectors).unwrap();
    layout.reserved_sectors = u16::try_from(first_fat).unwrap();
    layout.fat_sectors = SectorCount((root - first_fat) / 2);
    layout.fat_start = Sector(first_fat);
    layout.data_start = Sector(data);
    layout.root = Cluster(root);
    layout.root_entries = u16::try_from(root_entries).unwrap();
    layout.clusters = cluster_limit - 2;
    layout
}

fn read_frame(browse: &PlaybackBrowse, catalog: &mut Catalog<'_, HostVolume<'_>>, files: &mut FileCpu,
    frame: &Frame, protected: bool) {
    let mut photo = browse.inspect_current(catalog, files, &mut [0; 32]).unwrap();
    assert_eq!(photo.entry().name, frame.name);
    assert_eq!(photo.entry().attributes.protected(), protected);
    assert_eq!(photo.entry().size.0, frame.bytes.len() as u64);
    let info = photo.information();
    assert_eq!((info.image_width, info.image_height), frame.dimensions);
    let mut reader = photo.open_source(PhotoSource::Full).unwrap();
    let mut output = [0; 777];
    let mut at = 0;
    while at < frame.bytes.len() {
        let count = reader.read(&mut output).unwrap();
        assert_ne!(count, 0);
        assert_eq!(&output[..count], &frame.bytes[at..at + count]);
        at += count;
    }
    assert_eq!(reader.read(&mut output), Err(FileError::EndOfFile));
    let closed = reader.close().unwrap();
    assert_eq!(closed.status, 0);
    drop(photo);
    assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
}

fn exercise(image: &mut [u8], layout: Layout, frames: &[Frame], protect: bool) {
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    {
        let mut volume = HostVolume::adopt(image, 512).unwrap();
        let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        let mut files = FileCpu::new(layout, None).unwrap();
        let mut browse = PlaybackBrowse::open(&mut catalog, directory, None).unwrap();
        for index in [2, 1, 0] {
            read_frame(&browse, &mut catalog, &mut files, &frames[index], index == 1 && !protect);
            if index != 0 { browse.step(&mut catalog, Direction::Previous).unwrap().unwrap(); }
        }
        assert_eq!(browse.step(&mut catalog, Direction::Previous).unwrap(), None);
        for index in [1, 2] {
            browse.step(&mut catalog, Direction::Next).unwrap().unwrap();
            read_frame(&browse, &mut catalog, &mut files, &frames[index], index == 1 && !protect);
        }
        assert_eq!(browse.step(&mut catalog, Direction::Next).unwrap(), None);
        let selected = browse.select(&mut catalog, &frames[1].name).unwrap();
        assert_eq!(selected.attributes.protected(), !protect);
        let updated = browse.protect_current(&mut catalog, protect).unwrap();
        assert_eq!(updated.attributes.raw(), (selected.attributes.raw() & !1) | u16::from(protect));
        read_frame(&browse, &mut catalog, &mut files, &frames[1], protect);
    }
    let mut volume = HostVolume::adopt(image, 512).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, None).unwrap();
    let browse = PlaybackBrowse::open(&mut catalog, directory, Some(&frames[1].name)).unwrap();
    read_frame(&browse, &mut catalog, &mut files, &frames[1], protect);
}

fn save(image: &mut [u8], layout: Layout, frames: &[Frame]) {
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    assert!(catalog.resolve(&directory).unwrap().attributes.directory());
    let mut files = FileCpu::new(layout, catalog.allocation_bitmap().unwrap()).unwrap();
    let mut previous = None;
    for frame in frames {
        let path = directory.join(&frame.name).unwrap();
        assert_eq!(catalog.resolve(&path), Err(CatalogError::NotFound));
        let entry = catalog.create(&directory, frame.name, CreateKind::File).unwrap();
        assert_eq!(entry.size.0, 0);
        let handle = files.open(catalog.io(), entry, OpenMode::Write).unwrap();
        if let Some(old) = previous {
            assert_ne!(old, handle);
            assert_eq!(files.stat(old), Err(FileError::InvalidHandle));
        }
        let mut written = 0;
        // Deliberately cross sector/cluster boundaries within and between writes.
        for (index, chunk) in frame.bytes.chunks(777).enumerate() {
            assert_eq!(files.write(catalog.io(), handle, chunk),
                WriteOutcome { bytes: chunk.len(), error: None });
            written += chunk.len();
            let stat = files.stat(handle).unwrap();
            assert_eq!((stat.bytes, stat.position, stat.mode),
                (written as u64, written as u64, OpenMode::Write));
            if index == 0 {
                files.flush(catalog.io(), handle).unwrap();
                assert_eq!(catalog.resolve(&path).unwrap().size.0, written as u64);
            }
        }
        // Close must publish the data written after the explicit flush.
        assert_eq!(files.close(catalog.io(), handle).unwrap(), CloseCompletion { handle, status: 0 });
        assert_eq!(files.stat(handle), Err(FileError::InvalidHandle));
        assert_eq!(files.flush(catalog.io(), handle), Err(FileError::InvalidHandle));
        assert_eq!(files.write(catalog.io(), handle, b"x"),
            WriteOutcome { bytes: 0, error: Some(FileError::InvalidHandle) });
        let stored = catalog.resolve(&path).unwrap();
        assert_eq!(stored.name, frame.name);
        assert_eq!(stored.attributes.raw(), 0x20);
        assert_eq!(stored.size.0, frame.bytes.len() as u64);
        previous = Some(handle);
    }
}

fn verify_saves(image: &mut [u8], layout: Layout, frames: &[Frame]) {
    let drive = Drive::parse(b'A').unwrap();
    let directory = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut files = FileCpu::new(layout, catalog.allocation_bitmap().unwrap()).unwrap();
    for frame in frames {
        let browse = PlaybackBrowse::open(&mut catalog, directory, Some(&frame.name)).unwrap();
        read_frame(&browse, &mut catalog, &mut files, frame, false);
    }
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(args.len() >= 12 && (args.len() - 9) % 3 == 0);
    let mut image = regular_file(&args[1]);
    let layout = mounted_layout(&args[3..9], image.len());
    let frames: Vec<_> = args[9..].chunks_exact(3).map(|fields| {
        let name = EntryName::parse(Path::new(&fields[0]).file_name().unwrap().to_str().unwrap()).unwrap();
        let bytes = regular_file(&fields[0]);
        assert!(bytes.len() > usize::from(layout.cluster_sectors) * usize::from(layout.sector_bytes));
        Frame { name, dimensions: (number(&fields[1]), number(&fields[2])), bytes }
    }).collect();
    match args[0].as_str() {
        "protect" | "unprotect" => {
            assert_eq!(frames.len(), 3);
            let protect = args[0] == "protect";
            exercise(&mut image, layout, &frames, protect);
            println!("{}: selected frame read-only={}, three complete JPEG streams and catalog reopen checked", args[0], protect);
        }
        "save" => {
            assert!(frames.len() >= 2);
            save(&mut image, layout, &frames);
            println!("saved {} consecutive JPEGs with explicit flush, dirty close and retired write handles", frames.len());
        }
        "verify-saves" => {
            verify_saves(&mut image, layout, &frames);
            println!("reopened stored image and checked {} complete JPEG streams", frames.len());
            return;
        }
        _ => panic!("fixture operation"),
    }
    OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}
