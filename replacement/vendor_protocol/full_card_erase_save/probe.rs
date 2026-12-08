use std::{fs, io::Write};
use std::num::NonZeroU16;
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::SessionError};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, NumberPair, NumberProfile, NumberedSaveOwner, NumberingError, SectorSaveError};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, NumberField, HEADER_BYTES}};
use xm1_vendor_protocol::{
    filesystem_catalog::{CatalogError, Drive, EntryName, MediaPath},
    filesystem_format::{Cluster, FormatClass, FormatError, Geometry, MetadataStatus, Sector, SectorCount, VolumeDescriptor, WriteState},
    filesystem_mount::mount_fat16,
    filesystem_runtime::{FilesystemRuntime, HostVolume, SectorIo},
    filesystem_service::{FilesystemService, QueryError, SnapshotSelector, SnapshotStatus, VolumeIdentifier},
    filesystem_worker::{SectorFileWorker, completion::{MediaReport, RawStatus as FileStatus, translate}},
    playback_browse::PlaybackBrowse,
};
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
#[path = "../mounted_session/settings.rs"]
mod settings;
use save_fixture_support::PreparedFrame;

const TARGET: &str = "A:/DCIM/100_FUJI/DSCF0002.JPG";
const NEXT: &str = "A:/DCIM/100_FUJI/DSCF0003.JPG";
const PRIOR_PAIR: NumberPair = NumberPair { directory: 100, file: 2 };
const NEXT_PAIR: NumberPair = NumberPair { directory: 100, file: 3 };

fn drive() -> Drive { Drive::parse(b'A').unwrap() }
fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file());
    fs::read(path).unwrap()
}
fn write_new(path: &str, bytes: &[u8]) {
    fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap().write_all(bytes).unwrap();
}

// The only injected fault is armed after the real erase and save have both
// completed. All earlier reads, writes and flushes reach the same live medium.
struct SnapshotVolume<'a> {
    medium: HostVolume<'a>,
    refuse_refresh_flush: bool,
    reads: usize,
    writes: usize,
    refused_flushes: usize,
}
impl SectorIo for SnapshotVolume<'_> {
    fn sector_bytes(&self) -> u16 { self.medium.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.reads += 1;
        self.medium.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.writes += 1;
        self.medium.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        if self.refuse_refresh_flush {
            self.refused_flushes += 1;
            return Err(FormatError::Device(3));
        }
        self.medium.flush()
    }
}

fn selector(value: u32) -> SnapshotSelector { SnapshotSelector::parse(value).unwrap() }

fn capacity_before_count() {
    let mut service = FilesystemService::new();
    let mut output = [0xa5; 4];
    assert_eq!(service.query(selector(36), &mut output), Err(QueryError::Uninitialized));
    assert_eq!(output, [0xa5; 4]);
    service.initialize();
    assert_eq!(service.query(selector(36), &mut output), Err(QueryError::CountPending));
    assert_eq!(output, [0xa5; 4]);
    println!("selector 36: fresh service Uninitialized; initialized before count CountPending; neither wrote output");
}

// Preserve the exact selector bytes for the independent host FAT oracle, not
// values reconstructed from the runtime descriptor. The trailing sentinels
// also establish that each selector's output extent is exactly four bytes.
fn capacity_words(service: &FilesystemService, status: SnapshotStatus) -> [u8; 24] {
    let mut words = [0; 24];
    for (index, kind) in (5..=9).enumerate() {
        let mut short = [0xa5; 3];
        assert_eq!(service.query(selector(kind), &mut short), Err(QueryError::ShortOutput { required: 4 }));
        assert_eq!(short, [0xa5; 3]);
        let mut output = [0xa5; 8];
        assert_eq!(service.query(selector(kind), &mut output), Ok(status));
        assert_eq!(&output[4..], &[0xa5; 4]);
        words[index*4..index*4+4].copy_from_slice(&output[..4]);
    }
    let mut remaining = [0xa5; 4];
    let mut full = [0xa5; 0x90];
    assert_eq!(service.query(selector(28), &mut remaining), Ok(SnapshotStatus::Unavailable));
    assert_eq!(service.query(selector(40), &mut full), Ok(SnapshotStatus::Unavailable));
    let mut cached = [0xa5; 8];
    assert_eq!(service.query(selector(36), &mut cached), Ok(SnapshotStatus::Unavailable));
    assert_eq!(&cached[4..], &[0xa5; 4]);
    if status == SnapshotStatus::Ready {
        assert_eq!(&cached[..4], &words[8..12]); // cached saturated free bytes, not image count
    } else {
        assert_eq!(cached, [0xa5; 8]); // failed refresh leaves output untouched
    }
    words[20..].copy_from_slice(&cached[..4]);
    words
}

fn refresh_capacity(runtime: &mut FilesystemRuntime, worker: &mut SectorFileWorker<'_, SnapshotVolume<'_>>, label: &str,
    snapshots: &mut Vec<u8>) -> [u8; 24] {
    let io = worker.catalog().io();
    let (reads, writes) = (io.reads, io.writes);
    assert_eq!(runtime.refresh_after_file_change(io), Ok(()));
    assert!(io.reads > reads);
    assert_eq!(io.writes, writes);
    let words = capacity_words(runtime.service(), SnapshotStatus::Ready);
    snapshots.extend_from_slice(&words);
    let count = |index: usize| u32::from_le_bytes(words[index*4..index*4+4].try_into().unwrap());
    println!("explicit capacity {label}: selectors 5..9 Ready = [{},{},{},{},{}]; 28/40 Unavailable, 36 cached={} Unavailable",
        count(0), count(1), count(2), count(3), count(4), count(5));
    words
}

fn refuse_refresh(runtime: &mut FilesystemRuntime, worker: &mut SectorFileWorker<'_, SnapshotVolume<'_>>,
    prior: [u8; 24], snapshots: &mut Vec<u8>) {
    let mut prior_record = [0; 0x90];
    assert_eq!(runtime.service().query(selector(40), &mut prior_record), Ok(SnapshotStatus::Unavailable));
    let io = worker.catalog().io();
    let activity = (io.reads, io.writes);
    io.refuse_refresh_flush = true;
    assert_eq!(runtime.refresh_after_file_change(io), Err(FormatError::Flush));
    assert_eq!((io.reads, io.writes), activity);
    assert_eq!(io.refused_flushes, 1);
    let words = capacity_words(runtime.service(), SnapshotStatus::Unavailable);
    assert_eq!(&words[..20], &prior[..20]);
    assert_eq!(&words[20..], &[0xa5; 4]);
    let mut stale_record = [0xa5; 0x90];
    assert_eq!(runtime.service().query(selector(40), &mut stale_record), Ok(SnapshotStatus::Unavailable));
    assert_eq!(stale_record, prior_record);
    snapshots.extend_from_slice(&words);
    println!("separate post-close refresh Flush refusal: selectors 5..9 copy prior stale words Unavailable; 36 leaves sentinel Unavailable; 28/40 remain Unavailable; no read/write or rollback");
}

fn run(worker: &mut SectorFileWorker<'_, SnapshotVolume<'_>>, settings: &mut settings::Storage<'_>, bytes: &[u8],
    confirm: bool, snapshots: &mut Vec<u8>, erased_fats_path: &str) {
    // Mounted layout comes from the actual catalog. Only descriptor class,
    // CHS and identifier are synthetic fixture inputs. Poisoned starting
    // count is deliberately not a scan result and is never queried as one.
    let layout = worker.catalog().layout();
    let descriptor = VolumeDescriptor {
        sectors: layout.volume_sectors,
        geometry: Geometry { cylinders: 256, heads: NonZeroU16::new(4).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Other(4), write_state: WriteState(0), metadata_status: MetadataStatus(0),
        sector_bytes: layout.sector_bytes, layout: Some(layout), next_free: Cluster(0), free_count: u32::MAX,
    };
    let mut runtime = FilesystemRuntime::new(descriptor, VolumeIdentifier(*b"full-card-fixtur"));
    refresh_capacity(&mut runtime, worker, "initial", snapshots);
    let mode = settings::frame_mode(settings, FrameNumber::Continuous);
    let target_path = MediaPath::parse(TARGET).unwrap();
    let next_path = MediaPath::parse(NEXT).unwrap();
    let target = worker.catalog().resolve(&target_path).unwrap();
    assert!(!target.attributes.protected());
    assert!(target.size.0 > bytes.len() as u64);
    let mut browse = PlaybackBrowse::open(worker.catalog(), MediaPath::parse("A:/DCIM/100_FUJI").unwrap(), Some(&EntryName::parse("DSCF0002.JPG").unwrap())).unwrap();
    assert_eq!(worker.catalog().resolve(&next_path), Err(CatalogError::NotFound));
    let mut reports = Vec::new();
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    assert_eq!(profile.read(drive()), PRIOR_PAIR);
    {
        let mut erase = browse.enter_frame_erase(worker);
        assert_eq!(erase.current().unwrap(), Some(target));
        if confirm {
            let removed = erase.confirm().unwrap();
            assert_eq!(removed.status, Ok(translate(FileStatus(0))));
            assert_eq!(removed.value, 0);
            assert_eq!(erase.current().unwrap(), None);
        }
        erase.leave();
    }
    assert_eq!(worker.catalog().resolve(&target_path), if confirm { Err(CatalogError::NotFound) } else { Ok(target) });
    assert_eq!(profile.read(drive()), PRIOR_PAIR);
    println!("FRAME selected {TARGET}; confirmed={confirm}; header remains 100/2 before save");
    if confirm {
        refresh_capacity(&mut runtime, worker, "after confirmed erase", snapshots);
        // Export the actual intermediate FAT mirror pair for independent
        // counting without another mount or changing the worker's medium.
        let first = layout.fat_start.0 as usize * 512;
        let length = 2 * layout.fat_sectors.0 as usize * 512;
        write_new(erased_fats_path, &worker.catalog().io().medium.bytes()[first..first+length]);
    }

    let buffers = [bytes]; // one preflight for the complete unchanged prepared JPEG
    let mut media_reports = Vec::new();
    let mut context = PreparedFrame::new(false);
    let (selected, outstanding) = {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, mode);
        let selected = owner.select().unwrap();
        assert_eq!(selected.pair(), NEXT_PAIR);
        let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
            |report| media_reports.push(report), SaveRequest::Primary, DescriptorBank::BANK0,
            StorageVariant::Direct, RawStatus(2)).unwrap();
        if confirm {
            assert_eq!(result, Ok(0));
            assert_eq!(session.result(), Some(0));
            assert_eq!(session.saved_path(), Some(NEXT));
            assert!(!session.registered() && session.handle().is_none());
            assert!(matches!(session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
            assert_eq!(context.completed, Some(true));
            assert!(context.one.is_none() && context.two.is_none());
            assert!(!session.cancel_finished());
            println!("whole-buffer JPEG save closed with status=0; completed=true; saved_path={NEXT}");
            (selected, None)
        } else {
            assert_eq!(result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
            assert!(matches!(session.last_completion(), Some(WorkerCompletion::Written(reply)) if reply.status == 3 && reply.value == 0));
            assert!(session.registered() && session.result().is_none() && session.saved_path().is_none());
            assert!(!session.cancel_finished());
            assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none() && !context.advanced);
            let handle = session.handle().unwrap();
            drop(session);
            assert_eq!(owner.select(), Err(NumberingError::OutstandingSave));
            println!("whole-buffer preflight NoSpace: transferred 0, client=3, ReleaseUnavailable; registered handle retained, saved_path=None");
            (selected, Some(handle))
        }
    };
    if confirm {
        assert!(media_reports.is_empty());
        assert_eq!(worker.catalog().resolve(&next_path).unwrap().size.0, bytes.len() as u64);
        assert_eq!(profile.read(drive()), NEXT_PAIR);
        let prior = refresh_capacity(&mut runtime, worker, "after successful close", snapshots);
        refuse_refresh(&mut runtime, worker, prior, snapshots);
        assert_eq!(worker.catalog().resolve(&target_path), Err(CatalogError::NotFound));
        assert_eq!(worker.catalog().resolve(&next_path).unwrap().size.0, bytes.len() as u64);
        assert_eq!(profile.read(drive()), NEXT_PAIR);
    } else {
        assert_eq!(media_reports, [MediaReport(0x5f)]);
        assert_eq!(translate(FileStatus(32)).report, Some(MediaReport(0x5f)));
        let handle = outstanding.unwrap();
        let stat = worker.stat(handle).unwrap();
        let partial = worker.catalog().resolve(&next_path).unwrap();
        assert_eq!(stat.position, 0);
        assert_eq!(partial.size.0, 0);
        // A fresh facade over the same worker is still blocked, not a retry.
        assert_eq!(NumberedSaveOwner::new(worker, &mut profile, mode).select(), Err(NumberingError::OutstandingSave));
        assert_eq!(worker.stat(handle).unwrap(), stat);
        assert_eq!(worker.catalog().resolve(&next_path).unwrap(), partial);
        assert_eq!(worker.catalog().resolve(&target_path).unwrap(), target);
        assert_eq!(profile.read(drive()), PRIOR_PAIR);
        println!("NoSpace raw=32 translation: client=3/media=0x5f; zero-length allocated catalog slot, no data transfer; fresh facade stays blocked (no recovery attempt)");
    }
    assert_eq!(selected.pair(), NEXT_PAIR);
    drop(profile);
    if confirm {
        assert_eq!(reports.iter().map(|&(field, _)| field).collect::<Vec<_>>(), [NumberField::Directory(100), NumberField::File(3)]);
        assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    } else { assert!(reports.is_empty()); }
    settings::report_header(settings, &reports, if confirm {3} else {2});
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 8);
    capacity_before_count();
    let confirm = match args[0].as_str() { "leave" => false, "confirm" => true, _ => panic!("operation") };
    let mut image = regular_file(&args[1]);
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let jpeg = regular_file(&args[2]);
    assert!(jpeg.len() > 512);
    let mut live = settings::backing_bytes(Some(&args[3]));
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut settings = settings::open(&mut live, &mut shadow, &keys, &mut banks, &mut previous);
    let accessible = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut snapshots = Vec::new();
    {
        let mut volume = SnapshotVolume { medium: HostVolume::adopt(&mut image, 512).unwrap(),
            refuse_refresh_flush: false, reads: 0, writes: 0, refused_flushes: 0 };
        let catalog = mount_fat16(&mut volume, accessible, drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        run(&mut worker, &mut settings, &jpeg, confirm, &mut snapshots, &args[7]);
    }
    // Snapshot the medium after the terminal operation without close/delete/retry.
    write_new(&args[4], &image);
    write_new(&args[5], settings::retained_header(&mut settings));
    write_new(&args[6], &snapshots);
}
