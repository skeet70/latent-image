use std::{fs, io::Write, num::NonZeroU16, path::Path};
use xm1_vendor_protocol::{
    filesystem_catalog::{Catalog, CatalogError, CreateKind, Drive, EntryFilter, EntryName, MediaPath, Pattern},
    filesystem_file_cpu::{FileCpu, FileError},
    filesystem_format::{Cluster, FatKind, FormatClass, FormatControl, FormatError, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState},
    filesystem_mount::{mount_fat16, mount_primary, PrimaryPartition},
    filesystem_runtime::{scan_free, FilesystemRuntime, HostVolume, SectorIo},
    filesystem_service::{SnapshotSelector, SnapshotStatus, VolumeIdentifier},
    filesystem_worker::SectorFileWorker,
    playback_browse::{Direction, PhotoSource, PlaybackBrowse},
};
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner};
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
use save_fixture_support::{Profile, save_one};

const BACKING: SectorCount = SectorCount(640 * 8 * 32);
const DIRECTORY: &str = "A:/DCIM/100_FUJI";
const OLD_PHOTO: &str = "A:/DCIM/100_FUJI/DSCF0999.JPG";
const OLD_MARKER: &str = "A:/OLD.TXT";

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file(), "fixture must be a regular file");
    fs::read(path).unwrap()
}
fn drive() -> Drive { Drive::parse(b'A').unwrap() }
fn geometry_fields(layout: Layout) -> [u32; 11] {
    assert_eq!(layout.kind, FatKind::Fat16);
    [layout.partition.0, layout.volume_sectors.0, layout.fat_start.0, layout.fat_sectors.0,
        layout.data_start.0, layout.root.0, u32::from(layout.cluster_sectors), layout.clusters,
        u32::from(layout.reserved_sectors), u32::from(layout.root_entries), u32::from(layout.sector_bytes)]
}
fn print_geometry(layout: Layout) {
    print!("geometry Fat16");
    for field in geometry_fields(layout) { print!(" {field}"); }
    println!();
}
fn descriptor(io: &mut impl SectorIo, layout: Layout, state: WriteState) -> VolumeDescriptor {
    let mut descriptor = VolumeDescriptor {
        sectors: BACKING, geometry: Geometry { cylinders: 640, heads: NonZeroU16::new(8).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Capacity, write_state: state, metadata_status: MetadataStatus(0), sector_bytes: 512,
        layout: Some(layout), next_free: Cluster(0), free_count: 0,
    };
    scan_free(io, &mut descriptor, &FormatControl::new()).unwrap();
    descriptor
}
fn runtime(descriptor: VolumeDescriptor) -> FilesystemRuntime {
    FilesystemRuntime::new(descriptor, VolumeIdentifier([0; 16]))
}
fn query(runtime: &FilesystemRuntime, selector: u32) -> u32 {
    let mut output = [0; 4];
    assert_eq!(runtime.service().query(SnapshotSelector::parse(selector).unwrap(), &mut output), Ok(SnapshotStatus::Ready));
    u32::from_le_bytes(output)
}
fn publication(runtime: &FilesystemRuntime) {
    let volume = runtime.volume();
    let layout = volume.layout.unwrap();
    let cluster_bytes = u32::from(layout.sector_bytes) * u32::from(layout.cluster_sectors);
    let free_bytes = u64::from(volume.free_count) * u64::from(cluster_bytes);
    let mut write_state = u32::MAX;
    assert_eq!(runtime.service().media_status(&mut write_state), SnapshotStatus::Ready);
    assert_eq!(write_state, u32::from(volume.write_state.0));
    assert_eq!(query(runtime, 8), volume.free_count);
    assert_eq!(query(runtime, 9), cluster_bytes);
    assert_eq!(u64::from(query(runtime, 5)) | (u64::from(query(runtime, 6)) << 32), free_bytes);
    assert_eq!(query(runtime, 35), BACKING.0);
    println!("publication {} {} {} {} {}", volume.free_count, volume.next_free.0, cluster_bytes, free_bytes, write_state);
}

struct FormatVolume<'a> { inner: HostVolume<'a>, writes: u32, flushes: u32 }
impl SectorIo for FormatVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.inner.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> { self.inner.read(sector, output) }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.writes += 1;
        self.inner.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> { self.flushes += 1; self.inner.flush() }
}
fn empty_root<I: SectorIo>(catalog: &mut Catalog<'_, I>) {
    let root = MediaPath::root(drive());
    assert_eq!(catalog.scan(&root, Pattern::all(), EntryFilter::All).unwrap().next().unwrap(), None);
    for path in [OLD_PHOTO, OLD_MARKER] {
        assert_eq!(catalog.resolve(&MediaPath::parse(path).unwrap()), Err(CatalogError::NotFound));
    }
}
fn format_image(image: &mut [u8], operation: &str) {
    let mut io = FormatVolume { inner: HostVolume::adopt(image, 512).unwrap(), writes: 0, flushes: 0 };
    let old = {
        let mut catalog = mount_fat16(&mut io, BACKING, drive()).unwrap();
        for path in [OLD_PHOTO, OLD_MARKER] {
            assert!(catalog.resolve(&MediaPath::parse(path).unwrap()).unwrap().size.0 > 0);
        }
        catalog.layout()
    };
    let state = if operation == "write-protected" { WriteState(0x10) } else { WriteState(0) };
    let prior = descriptor(&mut io, old, state);
    assert!(prior.free_count < old.clusters);
    let mut runtime = runtime(prior);
    if operation == "cancelled" || operation == "write-protected" {
        let result = if operation == "cancelled" {
            let control = FormatControl::new();
            control.cancel();
            runtime.format_with_control(&mut io, &control, None)
        } else { runtime.format(&mut io, None) };
        let expected = if operation == "cancelled" { FormatError::Cancelled } else { FormatError::WriteProtected };
        assert_eq!(result, Err(expected));
        assert_eq!(*runtime.volume(), prior);
        assert_eq!((io.writes, io.flushes), (0, 0));
        publication(&runtime);
        println!("{operation}: {expected:?}, no successful format, zero writes and flushes; prior descriptor retained");
        return;
    }
    assert_eq!(operation, "format");
    runtime.format(&mut io, None).unwrap();
    let formatted = runtime.volume();
    let layout = formatted.layout.unwrap();
    assert_eq!(layout.kind, FatKind::Fat16);
    assert_eq!(formatted.free_count, layout.clusters);
    assert_eq!(formatted.next_free, Cluster(2));
    assert_eq!(formatted.write_state, WriteState(0));
    assert_eq!(formatted.metadata_status, MetadataStatus(0));
    assert!(io.writes > 0 && io.flushes > 0);
    publication(&runtime);
    let mut mounted = mount_primary(&mut io, BACKING, PrimaryPartition::First, drive()).unwrap();
    assert_eq!(geometry_fields(mounted.layout()), geometry_fields(layout));
    empty_root(&mut mounted);
    print_geometry(layout);
    println!("format succeeded; freshly mounted primary agrees with publication and has no old catalog entries");
}

struct Frame { path: String, name: EntryName, bytes: Vec<u8>, dimensions: (u32, u32) }
fn frame(fields: &[String]) -> Frame {
    let filename = Path::new(&fields[0]).file_name().unwrap().to_str().unwrap();
    Frame { path: format!("{DIRECTORY}/{filename}"), name: EntryName::parse(filename).unwrap(),
        bytes: regular_file(&fields[0]), dimensions: (fields[1].parse().unwrap(), fields[2].parse().unwrap()) }
}
fn save(image: &mut [u8], frames: &[Frame]) {
    let mut io = HostVolume::adopt(image, 512).unwrap();
    let mut catalog = mount_primary(&mut io, BACKING, PrimaryPartition::First, drive()).unwrap();
    let layout = catalog.layout();
    print_geometry(layout);
    empty_root(&mut catalog);
    let mut runtime = runtime(descriptor(catalog.io(), layout, WriteState(0)));
    assert_eq!(runtime.volume().free_count, layout.clusters);
    catalog.create(&MediaPath::root(drive()), EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut profile = Profile::new(NumberPair { directory: 0, file: 0 });
    let mut pairs = Vec::new();
    let cluster_bytes = usize::from(layout.cluster_sectors) * usize::from(layout.sector_bytes);
    {
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
        for frame in frames {
            assert!(frame.bytes.len() > cluster_bytes);
            let selection = save_one(&mut owner, &frame.bytes, false);
            assert_eq!(selection.as_str(), frame.path);
            pairs.push(selection.pair());
        }
    }
    assert_eq!(profile.writes, pairs);
    assert_eq!(profile.pair, *pairs.last().unwrap());
    assert_eq!(profile.reads, frames.len());
    assert_eq!(profile.resets, 0);
    runtime.refresh_after_file_change(worker.catalog().io()).unwrap();
    let used = 2 + frames.iter().map(|frame| frame.bytes.len().div_ceil(cluster_bytes) as u32).sum::<u32>();
    assert_eq!(runtime.volume().free_count, layout.clusters - used);
    publication(&runtime);
    println!("saved {} numbered prepared JPEGs and refreshed real free publication", frames.len());
}
fn verify(image: &mut [u8], frames: &[Frame]) {
    let mut io = HostVolume::adopt(image, 512).unwrap();
    let mut catalog = mount_primary(&mut io, BACKING, PrimaryPartition::First, drive()).unwrap();
    print_geometry(catalog.layout());
    for path in [OLD_PHOTO, OLD_MARKER] {
        assert_eq!(catalog.resolve(&MediaPath::parse(path).unwrap()), Err(CatalogError::NotFound));
    }
    let mut files = FileCpu::new(catalog.layout(), catalog.allocation_bitmap().unwrap()).unwrap();
    let mut browse = PlaybackBrowse::open(&mut catalog, MediaPath::parse(DIRECTORY).unwrap(), None).unwrap();
    for (index, frame) in frames.iter().enumerate().rev() {
        let mut photo = browse.inspect_current(&mut catalog, &mut files, &mut [0; 64]).unwrap();
        assert_eq!(photo.entry().name, frame.name);
        assert_eq!(photo.entry().size.0, frame.bytes.len() as u64);
        assert_eq!(photo.entry().attributes.raw(), 0x20);
        assert_eq!((photo.information().image_width, photo.information().image_height), frame.dimensions);
        let mut reader = photo.open_source(PhotoSource::Full).unwrap();
        let mut at = 0;
        while at < frame.bytes.len() {
            let mut output = [0xa5; 777];
            let n = reader.read(&mut output).unwrap();
            assert_eq!(n, (frame.bytes.len() - at).min(output.len()));
            assert_eq!(&output[..n], &frame.bytes[at..at+n]);
            assert!(output[n..].iter().all(|&byte| byte == 0xa5));
            at += n;
        }
        assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
        let closed = reader.close().unwrap();
        assert_eq!(closed.status, 0);
        drop(photo);
        assert_eq!(files.stat(closed.handle), Err(FileError::InvalidHandle));
        if index != 0 { browse.step(&mut catalog, Direction::Previous).unwrap().unwrap(); }
    }
    assert_eq!(browse.step(&mut catalog, Direction::Previous).unwrap(), None);
    println!("reopened mounted primary with {} exact JPEG streams and retired handles", frames.len());
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(args.len() >= 3);
    let mut image = regular_file(&args[1]);
    assert_eq!(image.len(), BACKING.0 as usize * 512);
    match args[0].as_str() {
        "cancelled" | "write-protected" | "format" => {
            assert_eq!(args.len(), 3);
            format_image(&mut image, &args[0]);
        }
        "save" | "verify" => {
            assert_eq!(args.len(), 9);
            let frames: Vec<_> = args[3..].chunks_exact(3).map(frame).collect();
            if args[0] == "verify" { verify(&mut image, &frames); return; }
            save(&mut image, &frames);
        }
        _ => panic!("fixture operation"),
    }
    fs::OpenOptions::new().write(true).create_new(true).open(&args[2]).unwrap().write_all(&image).unwrap();
}
