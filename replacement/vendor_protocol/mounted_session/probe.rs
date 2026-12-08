use std::{fs, io::Write};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::SessionError};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, ModeChange, NumberPair, NumberProfile, NumberedSaveOwner, NumberingError, SectorSaveError};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, NumberField, NumberFieldOutcome, HEADER_BYTES}};
use xm1_vendor_protocol::{
    filesystem_catalog::{CatalogError, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileError, FileHandle, OpenMode},
    filesystem_format::{FormatError, Sector, SectorCount},
    filesystem_mount::mount_fat16,
    filesystem_runtime::{HostVolume, SectorIo},
    filesystem_worker::{SectorFileWorker, completion::{ClientStatus, RawStatus as FileStatus, translate}},
    playback_browse::{Direction, PhotoSource, PlaybackBrowse},
};
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
mod settings;
use save_fixture_support::{PreparedFrame, Profile};
use settings::Storage;

struct Frame { bytes: Vec<u8>, dimensions: (u32, u32) }
impl Frame {
    fn read(path: &str, width: u32, height: u32) -> Self {
        Self { bytes: regular_file(path), dimensions: (width, height) }
    }
}
fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file());
    fs::read(path).unwrap()
}
fn write_new(path: &str, bytes: &[u8]) {
    fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap().write_all(bytes).unwrap();
}

// Only SaveSession::saved_path supplies a warm save's completed selection.
struct SavedIdentity { full: String, directory: MediaPath, name: EntryName }
impl SavedIdentity {
    fn from_path(path: &str) -> Self {
        let (directory, name) = path.rsplit_once('/').unwrap();
        let directory = MediaPath::parse(directory).unwrap();
        let name = EntryName::parse(name).unwrap();
        assert_eq!(MediaPath::parse(path).unwrap(), directory.join(&name).unwrap());
        Self { full: path.to_owned(), directory, name }
    }
}
fn drive() -> Drive { Drive::parse(b'A').unwrap() }
fn save<I: SectorIo, P: NumberProfile>(owner: &mut NumberedSaveOwner<'_, '_, I, P>, frame: &Frame,
    number: u16, interrupted: bool) -> Option<SavedIdentity> {
    let selected = owner.select().unwrap();
    assert_eq!(selected.pair(), NumberPair { directory: 100, file: number });
    let buffers: Vec<_> = frame.bytes.chunks(1536).collect();
    let mut context = PreparedFrame::new(interrupted);
    let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
        |report| panic!("unexpected media report: {report:?}"), SaveRequest::Primary,
        DescriptorBank::BANK0, StorageVariant::Direct, RawStatus(2)).unwrap();
    assert_eq!(result, Ok(0));
    assert_eq!(session.result(), Some(0));
    assert!(!session.registered() && session.handle().is_none());
    assert_eq!(context.completed, Some(!interrupted));
    assert!(context.one.is_none() && context.two.is_none());
    assert_eq!(session.cancel_finished(), interrupted);
    let identity = session.saved_path().map(SavedIdentity::from_path);
    if interrupted {
        assert!(identity.is_none());
        assert!(matches!(session.last_completion(), Some(WorkerCompletion::Deleted(reply)) if reply.status == 0));
        println!("interrupted success: callback 0, delete completion 0, saved_path=None; no selection published");
    } else {
        assert!(matches!(session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
        let identity = identity.as_ref().unwrap();
        assert_eq!(identity.full, format!("A:/DCIM/100_FUJI/DSCF{number:04}.JPG"));
        println!("close status=0, uninterrupted completion=true, saved_path={}", identity.full);
    }
    identity
}

fn read_selected<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, browse: &PlaybackBrowse,
    identity: &SavedIdentity, frame: &Frame, active: Option<FileHandle>) {
    let close = {
        let (catalog, files) = worker.file_context();
        if let Some(handle) = active { assert!(files.stat(handle).is_ok()); }
        let mut photo = browse.inspect_current(catalog, files, &mut [0; 64]).unwrap();
        assert_eq!(photo.entry().name, identity.name);
        assert_eq!(photo.entry().size.0, frame.bytes.len() as u64);
        let info = photo.information();
        assert_eq!((info.image_width, info.image_height), frame.dimensions);
        let mut reader = photo.open_source(PhotoSource::Full).unwrap();
        let mut at = 0;
        while at < frame.bytes.len() {
            let mut buffer = [0xa5; 777];
            let count = reader.read(&mut buffer).unwrap();
            assert_eq!(count, (frame.bytes.len() - at).min(buffer.len()));
            assert_eq!(&buffer[..count], &frame.bytes[at..at+count]);
            assert!(buffer[count..].iter().all(|&byte| byte == 0xa5));
            at += count;
        }
        assert_eq!(reader.read(&mut [0]), Err(FileError::EndOfFile));
        reader.close().unwrap()
    };
    assert_eq!(close.status, 0);
    assert_eq!(worker.stat(close.handle), Err(FileError::InvalidHandle));
    if let Some(handle) = active { assert!(worker.stat(handle).is_ok()); }
}
fn assert_absent<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, path: &str) {
    assert_eq!(worker.catalog().resolve(&MediaPath::parse(path).unwrap()), Err(CatalogError::NotFound));
}
fn fields(reports: &[(NumberField, NumberFieldOutcome)]) -> Vec<NumberField> {
    reports.iter().map(|&(field, _)| field).collect()
}

fn warm<I: SectorIo>(settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, I>, first: &Frame, second: &Frame) {
    settings::change_one_setting(settings);
    let mut reports = Vec::new();
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    let (survivor, target) = {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Renew);
        owner.apply_mode(FrameNumber::Continuous).unwrap();
        let first_path = save(&mut owner, first, 1, false).unwrap();
        let second_path = save(&mut owner, second, 2, false).unwrap();
        (first_path, second_path)
    };
    assert_eq!(survivor.directory, target.directory);
    let mut browse = PlaybackBrowse::open(worker.catalog(), survivor.directory, Some(&survivor.name)).unwrap();
    read_selected(worker, &browse, &survivor, first, None);
    let interrupted = {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
        save(&mut owner, first, 3, true)
    };
    assert!(interrupted.is_none());
    assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().name, survivor.name);
    assert_absent(worker, "A:/DCIM/100_FUJI/DSCF0003.JPG");
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 3 });
    // A retired interrupted save permits a new facade; an unused selection
    // reserves no worker-lifetime state.
    {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
        assert_eq!(owner.select().unwrap().pair(), NumberPair { directory: 100, file: 4 });
    }

    let active = worker.open(&survivor.full, OpenMode::Read);
    assert_eq!(active.status.unwrap().status, ClientStatus::OK);
    let active = active.value.unwrap();
    // An unrelated open read handle is not an outstanding numbered save.
    {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
        assert_eq!(owner.select().unwrap().pair(), NumberPair { directory: 100, file: 4 });
    }
    assert!(worker.stat(active).is_ok());
    println!("fresh numbered facades after normal and retired interrupted saves admit the later number; abandoned selection and unrelated read handle do not interlock");
    assert_eq!(browse.select(worker.catalog(), &target.name).unwrap().name, target.name);
    read_selected(worker, &browse, &target, second, Some(active));
    let protected = browse.protect_current(worker.catalog(), true).unwrap();
    assert_eq!(protected.name, target.name);
    assert!(protected.attributes.protected());
    {
        let mut erase = browse.enter_frame_erase(worker);
        let refusal = erase.confirm().unwrap();
        assert_eq!(refusal.value, 0);
        assert_eq!(refusal.status, Ok(translate(FileStatus(17))));
        assert_eq!(erase.current().unwrap(), Some(protected));
        erase.leave();
    }
    assert_eq!(worker.catalog().resolve(&MediaPath::parse(&target.full).unwrap()).unwrap(), protected);
    assert!(!browse.protect_current(worker.catalog(), false).unwrap().attributes.protected());
    {
        let mut erase = browse.enter_frame_erase(worker);
        let removed = erase.confirm().unwrap();
        assert_eq!(removed.value, 0);
        assert_eq!(removed.status, Ok(translate(FileStatus(0))));
        assert_eq!(erase.current().unwrap(), None);
        assert_eq!(erase.confirm(), Err(CatalogError::NotFound));
        assert_eq!(erase.step(Direction::Previous).unwrap(), None);
        assert_eq!(erase.step(Direction::Next).unwrap(), None);
        assert_eq!(erase.select(&target.name), Err(CatalogError::NotFound));
        assert_eq!(erase.current().unwrap(), None);
        assert_eq!(erase.select(&survivor.name).unwrap().name, survivor.name);
        erase.leave();
    }
    assert_absent(worker, &target.full);
    read_selected(worker, &browse, &survivor, first, Some(active));
    assert_eq!(worker.close(active).status.unwrap().status, ClientStatus::OK);
    assert_eq!(worker.stat(active), Err(FileError::InvalidHandle));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 3 });
    drop(profile);
    assert_eq!(fields(&reports), [NumberField::Directory(0), NumberField::File(0),
        NumberField::Directory(100), NumberField::File(1), NumberField::Directory(100), NumberField::File(2),
        NumberField::Directory(100), NumberField::File(3)]);
    assert_eq!(reports[0].1, NumberFieldOutcome::Refused);
    assert!(reports[1..].iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, 3);
    println!("FRAME protected refusal raw=17 retained target; unprotect, confirmed raw=0 removal cleared cursor; explicit survivor exact bytes using the same active handle table");
    println!("survivor path {}", survivor.full);
}

fn cold<I: SectorIo>(settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, I>, first: &Frame, second: &Frame, survivor_path: &str) {
    settings::assert_capture(settings, 2);
    let survivor = SavedIdentity::from_path(survivor_path);
    let mut browse = PlaybackBrowse::open(worker.catalog(), survivor.directory, Some(&survivor.name)).unwrap();
    read_selected(worker, &browse, &survivor, first, None);
    assert_absent(worker, "A:/DCIM/100_FUJI/DSCF0002.JPG");
    assert_absent(worker, "A:/DCIM/100_FUJI/DSCF0003.JPG");
    let mut reports = Vec::new();
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 3 });
    let next = {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
        save(&mut owner, second, 4, false).unwrap()
    };
    assert_eq!(next.directory, survivor.directory);
    assert_eq!(browse.select(worker.catalog(), &next.name).unwrap().name, next.name);
    read_selected(worker, &browse, &next, second, None);
    drop(profile);
    assert_eq!(fields(&reports), [NumberField::Directory(100), NumberField::File(4)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, 4);
    println!("cold reopen: survivor exact; retained header ahead of erased inventory; CONT allocated later full saved path {}", next.full);
}

struct FailingVolume<'a, 'b> {
    medium: HostVolume<'a>,
    first: &'b [u8],
    second: &'b [u8],
    seen_first: bool,
    refused: bool,
    activity: [u32; 3],
}
impl SectorIo for FailingVolume<'_, '_> {
    fn sector_bytes(&self) -> u16 { self.medium.sector_bytes() }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.activity[0] += 1;
        self.medium.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.activity[1] += 1;
        if self.seen_first && bytes == self.second {
            self.refused = true;
            return Err(FormatError::Write);
        }
        if bytes == self.first { self.seen_first = true; }
        self.medium.write(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        self.activity[2] += 1;
        self.medium.flush()
    }
}
fn blocked(settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, FailingVolume<'_, '_>>, first: &Frame, second: &Frame, survivor_path: &str) {
    settings::assert_capture(settings, 2);
    let survivor = SavedIdentity::from_path(survivor_path);
    let browse = PlaybackBrowse::open(worker.catalog(), survivor.directory, Some(&survivor.name)).unwrap();
    let mut reports = Vec::new();
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 3 });
    let buffers: Vec<_> = second.bytes.chunks(1536).collect();
    let (selected, outstanding) = {
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
        let selected = owner.select().unwrap();
        assert_eq!(selected.pair(), NumberPair { directory: 100, file: 4 });
        let mut context = PreparedFrame::new(true);
        let (session, result) = owner.save_prepared(&selected, &buffers, &mut context,
            |report| panic!("unexpected media report {report:?}"), SaveRequest::Primary, DescriptorBank::BANK0,
            StorageVariant::Direct, RawStatus(2)).unwrap();
        assert_eq!(result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
        assert!(matches!(session.last_completion(), Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == 512));
        assert!(session.saved_path().is_none() && !session.cancel_finished());
        assert!(session.registered() && session.result().is_none());
        let outstanding = session.handle().unwrap();
        assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none() && !context.advanced);
        assert_eq!(owner.select(), Err(NumberingError::OutstandingSave));
        assert_eq!(owner.apply_mode(FrameNumber::Continuous), Err(NumberingError::OutstandingSave));
        drop(session);
        (selected, outstanding)
    };
    let partial_path = MediaPath::parse("A:/DCIM/100_FUJI/DSCF0004.JPG").unwrap();
    let partial = worker.catalog().resolve(&partial_path).unwrap();
    let status = worker.stat(outstanding).unwrap();
    assert_eq!(status.position, 512);
    assert!(worker.catalog().io().refused);
    let activity = worker.catalog().io().activity;
    let initial = NumberPair { directory: 100, file: 42 };
    let mut other_profile = Profile::new(initial);
    // The original facade and its returned session are gone, but the same
    // mounted worker must still refuse before scans, profile access or effects.
    {
        let mut fresh = NumberedSaveOwner::new(worker, &mut other_profile, FrameNumber::Renew);
        assert_eq!(fresh.select(), Err(NumberingError::OutstandingSave));
        assert_eq!(fresh.apply_mode(FrameNumber::Continuous), Err(NumberingError::OutstandingSave));
        assert_eq!(fresh.apply_configuration(FrameNumber::Renew), Err(NumberingError::OutstandingSave));
        assert_eq!(fresh.apply_configuration(FrameNumber::Continuous), Err(NumberingError::OutstandingSave));
        let mut context = PreparedFrame::new(false);
        assert!(matches!(fresh.save_prepared(&selected, &buffers, &mut context,
            |report| panic!("unexpected media report {report:?}"), SaveRequest::Primary, DescriptorBank::BANK0,
            StorageVariant::Direct, RawStatus(2)), Err(NumberingError::OutstandingSave)));
        assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none() && !context.advanced);
    }
    assert_eq!(worker.catalog().io().activity, activity);
    assert_eq!(other_profile.pair, initial);
    assert!(other_profile.writes.is_empty());
    assert_eq!((other_profile.reads, other_profile.resets), (0, 0));
    assert_eq!(worker.stat(outstanding).unwrap(), status);
    assert_eq!(worker.catalog().resolve(&partial_path).unwrap(), partial);
    assert_eq!(browse.current(worker.catalog()).unwrap().unwrap().name, survivor.name);
    read_selected(worker, &browse, &survivor, first, Some(outstanding));
    assert_eq!(worker.stat(outstanding).unwrap(), status);
    drop(profile);
    assert!(reports.is_empty());
    settings::report_header(settings, &reports, 3);
    println!("terminal ReleaseUnavailable: partial write 512, registration and live worker handle retained; fresh facade denies select/mode/changed-or-unchanged configuration/stale save with zero I/O/profile effects; prior browse reads exact");
}

fn frame_number<I: SectorIo>(op: &str, settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, I>) {
    use FrameNumber::{Continuous, Renew};
    // The lower card contains only DSCF0001; the initial header retains (100,3).
    // Each operation is an independent process-level reopen of the same real
    // SettingsStorage/SharedBacking and mounted FAT16 machinery.
    let (applied, request, next, header, expected_fields):
        (FrameNumber, Option<FrameNumber>, u16, u16, &[NumberField]) = match op {
        "number-seed-cont" => (settings::assign_frame_value(settings, 1, false), None, 4, 3, &[][..]),
        "number-cont-cold" => (settings::frame_mode(settings, Continuous), None, 4, 3, &[][..]),
        "number-cont-after-change" => (settings::frame_mode(settings, Continuous), None, 2, 1, &[][..]),
        "number-renew-assign" | "number-refused" | "number-change-renew" | "number-ambiguous" => {
            let applied = settings::frame_mode(settings, Continuous);
            let incoming = settings::assign_frame_value(settings, 0, op == "number-refused");
            if op == "number-change-renew" {
                (applied, Some(incoming), 2, 0, &[NumberField::Directory(100), NumberField::File(0)])
            } else if op == "number-ambiguous" {
                (applied, Some(incoming), 0, 3, &[][..])
            } else {
                (applied, None, 4, 3, &[][..])
            }
        }
        "number-renew-cold" => (settings::frame_mode(settings, Renew), None, 2, 3, &[][..]),
        "number-renew-after-reset" => (settings::frame_mode(settings, Renew), None, 2, 0, &[][..]),
        "number-change-cont" => {
            let applied = settings::frame_mode(settings, Renew);
            let incoming = settings::assign_frame_value(settings, 1, false);
            (applied, Some(incoming), 2, 1, &[NumberField::Directory(100), NumberField::File(1)])
        }
        _ => panic!("number configuration operation"),
    };
    if matches!(op, "number-cont-cold" | "number-renew-cold") {
        settings::abandon_frame_value(settings, if applied == Continuous { 0 } else { 1 });
        settings::frame_mode(settings, applied);
    }
    let mut reports = Vec::new();
    {
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let mut owner = NumberedSaveOwner::new(worker, &mut profile, applied);
        assert_eq!(owner.apply_configuration(applied), Ok(ModeChange::Unchanged));
        if let Some(incoming) = request {
            // This is a separately admitted configuration request fixture;
            // no menu assignment, success status or OK fabricated delivery.
            if op == "number-ambiguous" {
                assert_eq!(owner.apply_configuration(incoming), Err(NumberingError::AmbiguousInventory));
                assert_eq!(owner.apply_configuration(applied), Ok(ModeChange::Unchanged));
                assert_eq!(owner.select(), Err(NumberingError::AmbiguousInventory));
            } else {
                assert_eq!(owner.apply_configuration(incoming), Ok(ModeChange::Applied));
                assert_eq!(owner.apply_configuration(incoming), Ok(ModeChange::Unchanged));
            }
        }
        if next != 0 {
            let mode = request.unwrap_or(applied);
            assert_eq!(owner.select().unwrap().pair(), NumberPair { directory: 100, file: next });
            assert_eq!(owner.apply_configuration(mode), Err(NumberingError::OutstandingSave));
            assert_eq!(owner.apply_configuration(if mode == Continuous { Renew } else { Continuous }), Err(NumberingError::OutstandingSave));
            // End the run before create; no number profile write on reservation.
        }
    }
    assert_eq!(fields(&reports), expected_fields);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, header);
    println!("{op}: applied={applied:?}, independent request={request:?}, next={next}, retained header={header}, exact group-zero effects={expected_fields:?}");
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 8);
    let op = args[0].as_str();
    let mut image = regular_file(&args[1]);
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let first = Frame::read(&args[6], 320, 240);
    let second = Frame::read(&args[7], 416, 304);
    assert_ne!(first.bytes, second.bytes);
    assert!(first.bytes.len() > 1024 && second.bytes.len() > 1024);
    let mut live = settings::backing_bytes((args[3] != "-").then_some(args[3].as_str()));
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut settings = settings::open(&mut live, &mut shadow, &keys, &mut banks, &mut previous);
    let accessible = SectorCount(u32::try_from(image.len() / 512).unwrap());
    if op == "blocked" {
        let mut volume = FailingVolume { medium: HostVolume::adopt(&mut image, 512).unwrap(),
            first: &second.bytes[..512], second: &second.bytes[512..1024], seen_first: false, refused: false, activity: [0; 3] };
        let catalog = mount_fat16(&mut volume, accessible, drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        blocked(&mut settings, &mut worker, &first, &second, &args[5]);
        return;
    }
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, accessible, drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        match op {
            "warm" => warm(&mut settings, &mut worker, &first, &second),
            "cold" => cold(&mut settings, &mut worker, &first, &second, &args[5]),
            _ if op.starts_with("number-") => frame_number(op, &mut settings, &mut worker),
            _ => panic!("session operation"),
        }
    }
    settings::retain(&mut settings, &args[4]);
    write_new(&args[2], &image);
}
