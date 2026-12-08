//! Host-only consumer of a separately formatted FAT16 image and its parsed geometry.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::num::NonZeroU16;
use xm1_vendor_protocol::filesystem_catalog::{Catalog, CatalogError, CreateKind, Drive, EntryName, MediaPath};
use xm1_vendor_protocol::filesystem_file_cpu::{CloseCompletion, FileCpu, FileError, OpenMode, WriteOutcome};
use xm1_vendor_protocol::filesystem_format::{Cluster, FatKind, FormatClass, FormatError, Geometry, Layout, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState};
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::playback_browse::{Direction, PhotoSource, PlaybackBrowse};
use xm1_develop_save::{SaveRequest, Services as DevelopServices};
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::*, ports::*, session::{SessionContext, SessionError}};
use xm1_sector_save::{FrameNumber, NumberPair, NumberProfile, NumberedSaveOwner, NumberingError, SectorSaveError};
use xm1_vendor_protocol::filesystem_runtime::SectorIo;
use xm1_vendor_protocol::filesystem_worker::SectorFileWorker;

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

#[derive(Default)]
struct PreparedFrame {
    interrupted: bool,
    started: bool,
    initialized: bool,
    advanced: bool,
    traced: bool,
    metadata: Option<MetadataPass>,
    mode: Option<SaveMode>,
    stages: Vec<StagePoint>,
    one: Option<TaskId>,
    two: Option<TaskId>,
    completed: Option<bool>,
}

impl DevelopServices for PreparedFrame {
    fn admitted(&mut self, kind: SaveRequest) -> bool { kind == SaveRequest::Primary }
    fn advance(&mut self) { self.advanced = true; }
    fn initialize_status(&mut self) { self.initialized = true; }
    fn begin(&mut self) -> i32 { assert!(self.initialized); self.started = true; 0 }
    fn bypass_storage(&mut self) -> bool { false }
    fn storage_ready(&mut self) -> bool { true }
    fn trace_end(&mut self, _: SaveRequest) { self.traced = true; }
    fn complete(&mut self, completed: bool) -> i32 {
        assert!(self.one.is_none() && self.two.is_none());
        self.completed = Some(completed);
        0
    }
}
impl FrameAccess for PreparedFrame {
    fn frame_state(&mut self) -> FrameState { FrameState::ONE }
    fn subframe_command(&mut self) -> SubframeCommand { SubframeCommand::ZERO }
    fn extent_preset(&mut self) -> ExtentPreset { ExtentPreset::Zero }
    fn extent_layout(&mut self) -> ExtentLayout { ExtentLayout::from_word(0) }
    fn write_save_mode(&mut self, bank: DescriptorBank, mode: SaveMode) {
        assert_eq!(bank, DescriptorBank::BANK0);
        self.mode = Some(mode);
    }
    fn clear_descriptor_word(&mut self, bank: DescriptorBank) { assert_eq!(bank, DescriptorBank::BANK0); }
}
impl SelectorService for PreparedFrame {
    fn present(&mut self) -> bool { false }
    fn save_dispatch(&mut self) -> SaveDispatch { unreachable!() }
    fn profile(&mut self) -> ServiceProfile { unreachable!() }
}
impl MetadataService for PreparedFrame {
    fn prepare_metadata(&mut self, pass: MetadataPass) {
        assert!(self.started);
        assert!(self.metadata.replace(pass).is_none());
    }
}
impl ExtentService for PreparedFrame {
    fn set_extent_preset(&mut self, preset: ExtentPreset) { assert_eq!(preset, ExtentPreset::Zero); }
    fn name_extent(&mut self, _: DescriptorBank) { unreachable!() }
    fn copy_extent_name(&mut self, _: DescriptorBank) { unreachable!() }
}
impl SessionContext for PreparedFrame {
    fn sample_cached_state(&mut self) {
        assert_eq!(self.metadata, Some(MetadataPass::Selected));
        assert_eq!(self.mode, Some(SaveMode::Zero));
    }
    fn stage(&mut self, point: StagePoint) { self.stages.push(point); }
    fn current_task(&mut self) -> Option<TaskId> { TaskId::from_word(17) }
    fn set_save_task(&mut self, slot: SaveTaskSlot, task: Option<TaskId>) {
        let previous = match slot { SaveTaskSlot::PhaseOne => &mut self.one, SaveTaskSlot::PhaseTwo => &mut self.two };
        assert_ne!(previous.is_some(), task.is_some());
        *previous = task;
    }
    fn interrupted(&mut self) -> bool { self.interrupted }
}

struct Profile {
    pair: NumberPair,
    writes: Vec<NumberPair>,
    reads: usize,
    resets: usize,
}
impl Profile {
    fn new(pair: NumberPair) -> Self { Self { pair, writes: Vec::new(), reads: 0, resets: 0 } }
}
impl NumberProfile for Profile {
    fn read(&mut self, drive: Drive) -> NumberPair {
        assert_eq!(drive.byte(), b'A');
        self.reads += 1;
        self.pair
    }
    fn write(&mut self, drive: Drive, pair: NumberPair) {
        assert_eq!(drive.byte(), b'A');
        self.writes.push(pair);
        self.pair = pair;
    }
    fn reset(&mut self) {
        self.resets += 1;
        self.pair = NumberPair { directory: 0, file: 0 };
    }
}

fn save_sessions(image: &mut [u8], layout: Layout, frames: &[Frame], operation: &str) {
    let drive = Drive::parse(b'A').unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let interrupted = operation == "save-interrupted";
    let mode = if operation == "save-renew" { FrameNumber::Renew } else { FrameNumber::Continuous };
    let persisted = if matches!(operation, "save-ahead" | "save-renew") {
        NumberPair { directory: 100, file: 7 }
    } else {
        NumberPair { directory: 0, file: 0 }
    };
    let mut profile = Profile::new(persisted);
    let mut selected_paths = Vec::new();
    {
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, mode);
        for frame in frames {
            let selected = owner.select().unwrap();
            let buffers: Vec<_> = frame.bytes.chunks(1536).collect();
            let mut context = PreparedFrame { interrupted, ..Default::default() };
            let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
                |report| panic!("unexpected media report: {report:?}"),
                SaveRequest::Primary, DescriptorBank::BANK0, StorageVariant::Direct, RawStatus(2)).unwrap();
            assert_eq!(result, Ok(0));
            assert_eq!(session.result(), Some(0));
            assert!(session.handle().is_none() && !session.registered());
            assert_eq!(session.saved_path(), (!interrupted).then_some(selected.as_str()));
            assert_eq!(context.completed, Some(!interrupted));
            assert_eq!(context.stages, [StagePoint::Start, StagePoint::End]);
            assert!(context.traced && !context.advanced);
            assert!(context.one.is_none() && context.two.is_none());
            assert_eq!(session.cancel_finished(), interrupted);
            if !interrupted {
                assert!(matches!(session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
            }
            println!("selected {}", selected.as_str());
            selected_paths.push(selected);
        }
    }
    assert_eq!(profile.reads, if mode == FrameNumber::Continuous { frames.len() } else { 0 });
    assert_eq!(profile.resets, 0);
    let expected_pairs: Vec<_> = selected_paths.iter().map(|selected| selected.pair()).collect();
    assert_eq!(profile.writes, expected_pairs);
    assert_eq!(profile.pair, *expected_pairs.last().unwrap());
    let first = match operation {
        "save-ahead" => NumberPair { directory: 100, file: 8 },
        "save-rollover" => NumberPair { directory: 104, file: 4001 },
        _ => NumberPair { directory: 100, file: 4 },
    };
    assert_eq!(expected_pairs, [first, NumberPair { directory: first.directory, file: first.file + 1 }]);
    for (frame, selected) in frames.iter().zip(&selected_paths) {
        let path = MediaPath::parse(selected.as_str()).unwrap();
        if interrupted {
            assert_eq!(worker.catalog().resolve(&path), Err(CatalogError::NotFound));
        } else {
            let stored = worker.catalog().resolve(&path).unwrap();
            assert_eq!(stored.size.0, frame.bytes.len() as u64);
        }
    }
}

fn numbering_controls(image: &mut [u8], layout: Layout, operation: &str) {
    let drive = Drive::parse(b'A').unwrap();
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut profile = Profile::new(NumberPair { directory: 100, file: 7 });
    match operation {
        "numbering-ambiguous" | "numbering-limit" => {
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
            let error = if operation == "numbering-ambiguous" { NumberingError::AmbiguousInventory }
                else { NumberingError::Decision(xm1_dcf_numbering::numbering::Status::FolderLimit) };
            assert_eq!(owner.select(), Err(error));
            assert!(profile.writes.is_empty());
        }
        "numbering-mode" => {
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Renew);
            owner.apply_mode(FrameNumber::Continuous).unwrap();
            owner.apply_mode(FrameNumber::Renew).unwrap();
            assert_eq!(owner.select().unwrap().pair(), NumberPair { directory: 100, file: 4 });
            assert_eq!(profile.writes, [NumberPair { directory: 100, file: 3 }]);
            assert_eq!(profile.resets, 1);
            assert_eq!(profile.reads, 0);
        }
        "numbering-occupied" => {
            let path = MediaPath::parse("A:/DCIM/100_FUJI/DSCF0003.JPG").unwrap();
            let original = worker.catalog().resolve(&path).unwrap();
            let reply = worker.create_exclusive(&path);
            assert_eq!(reply.status, Err(CatalogError::AlreadyExists));
            assert!(reply.value.is_none());
            assert_eq!(worker.catalog().resolve(&path).unwrap(), original);
        }
        _ => unreachable!(),
    }
}

struct FailingVolume<'a> {
    medium: HostVolume<'a>,
    first_data: &'a [u8],
    fail_write: Option<&'a [u8]>,
    seen_first: bool,
    fail_flush: bool,
    refused: bool,
}
impl SectorIo for FailingVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.medium.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> { self.medium.read(sector, output) }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.seen_first && self.fail_write == Some(bytes) {
            self.refused = true;
            return Err(FormatError::Write);
        }
        if bytes == self.first_data { self.seen_first = true; }
        self.medium.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        if self.fail_flush && self.seen_first { self.refused = true; return Err(FormatError::Flush); }
        self.medium.flush()
    }
}

fn save_failure(image: &mut [u8], layout: Layout, frame: &Frame, fail_flush: bool) {
    let drive = Drive::parse(b'A').unwrap();
    let persisted = NumberPair { directory: 100, file: 3 };
    let bytes = usize::from(layout.sector_bytes);
    let mut volume = FailingVolume {
        medium: HostVolume::adopt(image, layout.sector_bytes).unwrap(),
        first_data: &frame.bytes[..bytes],
        fail_write: (!fail_flush).then_some(&frame.bytes[bytes..2 * bytes]),
        seen_first: false, fail_flush, refused: false,
    };
    let catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let buffers: Vec<_> = frame.bytes.chunks(1536).collect();
    let mut profile = Profile::new(persisted);
    let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
    let selected = owner.select().unwrap();
    assert_eq!(selected.pair(), NumberPair { directory: 100, file: 4 });
    let mut context = PreparedFrame { interrupted: true, ..Default::default() };
    let mut reports = Vec::new();
    let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
        |report| reports.push(report), SaveRequest::Primary, DescriptorBank::BANK0,
        StorageVariant::Direct, RawStatus(2)).unwrap();
    assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none());
    assert!(session.saved_path().is_none() && !session.cancel_finished());
    assert!(reports.is_empty());
    if fail_flush {
        assert_eq!(result, Ok(2));
        assert_eq!(session.result(), Some(-3));
        assert!(session.handle().is_none() && !session.registered() && context.advanced);
    } else {
        assert_eq!(result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
        assert!(matches!(session.last_completion(), Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == bytes as u32));
        assert!(session.result().is_none() && session.registered() && !context.advanced);
        assert_eq!(owner.select(), Err(NumberingError::OutstandingSave));
    }
    drop(owner);
    assert_eq!(profile.pair, persisted);
    assert!(profile.writes.is_empty());
    if !fail_flush {
        assert_eq!(worker.stat(session.handle().unwrap()).unwrap().position, bytes as u64);
    }
    let (mut catalog, _) = worker.into_parts();
    assert!(catalog.io().refused);
    assert!(catalog.resolve(&MediaPath::parse(selected.as_str()).unwrap()).is_ok());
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
        "save-session" | "save-interrupted" | "save-ahead" | "save-renew" | "save-rollover" => {
            assert_eq!(frames.len(), 2);
            save_sessions(&mut image, layout, &frames, &args[0]);
            println!("{}: {} numbered JPEG develop/save-facade sessions, actual worker completions", args[0], frames.len());
        }
        "save-refused" | "save-close-failed" => {
            save_failure(&mut image, layout, &frames[0], args[0] == "save-close-failed");
            println!("{}: no successful save, no deletion, task slots clear", args[0]);
            return;
        }
        "numbering-ambiguous" | "numbering-limit" | "numbering-mode" | "numbering-occupied" => {
            let before = image.clone();
            numbering_controls(&mut image, layout, &args[0]);
            assert_eq!(image, before);
            println!("{}: numbering control leaves the FAT image unchanged", args[0]);
            return;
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
