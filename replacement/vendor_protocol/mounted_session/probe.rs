use std::{borrow::BorrowMut, fs, io::Write};
use menu_engine::state::RowState;
use ordinary_picker::picker::{self, PickerAction};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::SessionError};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, ModeChange, NumberPair, NumberProfile, NumberedSaveOwner, NumberedSaveState, NumberingError, SectorSaveError, SelectedPath,
    PreparedMember, PreparedMemberOutcome, PreparedPairState,
    capture_save::{CaptureAdmissionOwner, CaptureError, CaptureIdentity, CaptureOutputLease, CapturePhase, CaptureTransaction, LeaseDisposition, ProducerCompletion},
    frame_number_delivery::{Admission, CaptureInspection, CaptureInspectionOutcome, DeliveryOutcome, FrameNumberApplication, PickerOpen, PickerPolicy, SelectionOutcome}};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, NumberField, NumberFieldOutcome, HEADER_BYTES}};
use xm1_vendor_protocol::{
    filesystem_catalog::{CatalogError, Drive, EntryName, MediaPath},
    filesystem_file_cpu::{FileError, FileHandle, OpenMode},
    filesystem_format::{FormatError, Sector, SectorCount},
    filesystem_mount::mount_fat16,
    filesystem_runtime::{HostVolume, SectorIo},
    filesystem_worker::{FileCompletion, PlaybackDispatchOwner, SectorFileWorker, WorkerReply, completion::{ClientStatus, RawStatus as FileStatus, translate}},
    media_parser::{MediaError, PlaybackReadError},
    playback_browse::{BrowseError, DcfError, DcfObjectKey, Direction, ObjectProtection, PhotoReadOperation, PhotoSource, PlaybackBrowse, ProtectionOutcome},
};
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
mod settings;
use save_fixture_support::{Guarded, PreparedFrame, Profile};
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
fn save<I: SectorIo, P: NumberProfile, S: BorrowMut<NumberedSaveState>>(owner: &mut NumberedSaveOwner<'_, '_, I, P, S>, frame: &Frame,
    number: u16, interrupted: bool) -> Option<SavedIdentity> {
    let selected = owner.select().unwrap();
    save_reserved(owner, &selected, frame, number, interrupted)
}
fn save_reserved<I: SectorIo, P: NumberProfile, S: BorrowMut<NumberedSaveState>>(owner: &mut NumberedSaveOwner<'_, '_, I, P, S>,
    selected: &SelectedPath, frame: &Frame, number: u16, interrupted: bool) -> Option<SavedIdentity> {
    assert_eq!(selected.pair(), NumberPair { directory: 100, file: number });
    let buffers: Vec<_> = frame.bytes.chunks(1536).collect();
    let mut context = PreparedFrame::new(interrupted);
    let (session, result) = owner.save_prepared(selected, &buffers, &mut context,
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
    let protected = browse.protect_current(worker, true).unwrap();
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
    assert!(!browse.protect_current(worker, false).unwrap().attributes.protected());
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
    let mut application = settings::frame_application(worker, settings);
    settings::assign_frame_value(&mut application, settings, 0, false, Some(FrameNumber::Renew));
    let mut reports = Vec::new();
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 3 });
    let guarded = Guarded::new(&second.bytes);
    let admissions = CaptureAdmissionOwner::new();
    let admission = admissions.admit(1u32).unwrap();
    let ticket = admission.producer_ticket();
    let mut lease = CaptureOutputLease::offer(ticket, 1, guarded.descriptor());
    let (selected, outstanding) = {
        let mut transaction = CaptureTransaction::from_admitted(admission);
        transaction.primary_completed(ticket, &1, ProducerCompletion::Succeeded).unwrap();
        transaction.header_completed(ticket, &1, ProducerCompletion::Succeeded).unwrap();
        transaction.finalized(&mut lease).unwrap();
        let mut context = PreparedFrame::new(true);
        let observation = application.save_and_consume_capture(&mut transaction, &mut profile, &mut context,
            |report| panic!("unexpected media report {report:?}"), RawStatus(2), CaptureInspection {
                issuer: &PlaybackDispatchOwner::new(), source: PhotoSource::Full, scratch: &mut [0; 64],
                admit: |_| panic!("unresolved save cannot post a reader operation"),
                consume: |_: &[u8]| panic!("unresolved save cannot stream"),
            }).unwrap();
        assert_eq!(observation.inspection, CaptureInspectionOutcome::NotAttempted);
        let capture = observation.capture;
        assert_eq!(capture.selected.pair(), NumberPair { directory: 100, file: 4 });
        assert_eq!(capture.result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
        assert!(matches!(capture.last_completion, Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == 512));
        assert!(capture.saved_path.is_none() && !capture.cancel_finished);
        assert!(capture.registered && capture.completion.is_none());
        assert_eq!(transaction.phase(), CapturePhase::Unresolved);
        assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none() && !context.advanced);
        assert_eq!(application.numbering_owner(&mut profile).select(), Err(NumberingError::OutstandingSave));
        (capture.selected, capture.handle.unwrap())
    };
    assert_eq!(lease.disposition(), LeaseDisposition::Unresolved);
    let buffers: Vec<_> = second.bytes.chunks(1536).collect();
    assert_eq!(application.deliver(Admission::Accepted, &mut profile), DeliveryOutcome::Accepted {
        mode: FrameNumber::Renew, change: Err(NumberingError::OutstandingSave),
    });
    assert_eq!(application.deliver(Admission::Accepted, &mut profile), DeliveryOutcome::NoPending);
    drop(application);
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
    println!("terminal ReleaseUnavailable: partial write 512, registration and live worker handle retained; application delivery refused, fresh facade denies select/mode/changed-or-unchanged configuration/stale save with zero I/O/profile effects; prior browse reads exact");
}

fn deliver_frame<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, settings: &mut Storage<'_>,
    admission: Admission, reports: &mut Vec<(NumberField, NumberFieldOutcome)>) -> DeliveryOutcome {
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    application.deliver(admission, &mut profile)
}

fn play_selected<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, issuer: &PlaybackDispatchOwner, frame: &Frame, protect: bool) {
    let mut play = application.photo_playback().unwrap();
    let landing = play.current().unwrap().unwrap();
    let selected = if protect {
        let entry = play.step(Direction::Previous).unwrap().unwrap();
        assert_ne!(entry.key, landing.key);
        entry
    } else {
        assert_eq!(landing.key, DcfObjectKey::new(100, 1).unwrap(), "PLAY re-entry retained actual previous key");
        landing
    };
    assert_eq!(selected.key, DcfObjectKey::new(100, 1).unwrap());
    assert_eq!(play.step(Direction::Previous).unwrap(), None);
    assert_eq!(play.current().unwrap(), Some(selected));
    let mut member = None;
    play.visit_members(|path, entry, format| {
        assert!(format.is_some() && member.replace((path, *entry)).is_none(), "singleton selected object");
    }).unwrap();
    let (selected_path, entry) = member.unwrap();
    assert_eq!(entry.size.0, frame.bytes.len() as u64);
    let success = Ok(translate(FileStatus(0)));
    let mut at = 0;
    let mut buffer = [0xa5; 777];
    let ptr = buffer.as_ptr();
    let consumed = play.consume_member(&selected_path, issuer, PhotoSource::Full, &mut buffer, |_| true, |bytes| {
        assert_eq!(bytes.as_ptr(), ptr);
        assert_eq!(bytes, &frame.bytes[at..at + bytes.len()]);
        at += bytes.len();
    }).unwrap();
    assert_eq!((consumed.entry, consumed.bytes as usize, at), (entry, frame.bytes.len(), frame.bytes.len()));
    assert_eq!((consumed.information.image_width, consumed.information.image_height), frame.dimensions);
    let mut selection = None;
    {
        let file = play.selected_file(&selected_path, |completion| selection = Some(completion)).unwrap();
        assert_eq!(selection, Some(FileCompletion::Selected(WorkerReply { value: Some(entry), status: success })));
        let selected = file.selected_path().unwrap();
        assert_eq!(*selected, selected_path);
        println!("PLAY selected path {}:/{}", selected.drive().byte() as char, String::from_utf16(selected.units()).unwrap());
    }
    if protect {
        assert_eq!(play.protect_current(true, true), Ok(ProtectionOutcome::Cancelled));
        assert_eq!(play.current().unwrap(), Some(selected));
        assert_eq!(play.protect_current(true, false), Ok(ProtectionOutcome::Complete { confirmed: 1, protection: ObjectProtection::ReadOnly }));
        assert_eq!(play.current().unwrap().unwrap().protection, ObjectProtection::ReadOnly);
        assert_eq!(play.protect_current(false, false), Ok(ProtectionOutcome::Complete { confirmed: 1, protection: ObjectProtection::Writable }));
    }
    assert_eq!(play.current().unwrap(), Some(selected));
    println!("PLAY selected parser and stream exact bytes={at}, one received close OK; protection restored={protect}");
}

fn play_reconcile<I: SectorIo>(settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, I>, first: &Frame, second: &Frame,
    captured_backing: &str) {
    use FrameNumber::{Continuous, Renew};
    settings::frame_mode(settings, Continuous);
    let mut application = settings::frame_application(worker, settings);
    let mut reports = Vec::new();
    settings::assign_frame_value(&mut application, settings, 0, false, Some(Renew));
    assert_eq!(deliver_frame(&mut application, settings, Admission::Rejected, &mut reports), DeliveryOutcome::Rejected(Renew));
    assert_eq!(deliver_frame(&mut application, settings, Admission::Accepted, &mut reports), DeliveryOutcome::NoPending);
    let issuer = PlaybackDispatchOwner::new();
    play_selected(&mut application, &issuer, first, true);
    assert!(reports.is_empty());
    settings::report_header(settings, &reports, 3);
    let selected = {
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let selected = application.numbering_owner(&mut profile).select().unwrap();
        assert_eq!(selected.pair(), NumberPair { directory: 100, file: 4 });
        selected
    };
    // A second PLAY borrows the same mount while that reservation is live.
    play_selected(&mut application, &issuer, first, false);
    assert!(reports.is_empty());
    settings::report_header(settings, &reports, 3);
    {
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let mut owner = application.numbering_owner(&mut profile);
        assert_eq!(owner.select(), Err(NumberingError::OutstandingSave));
        let saved = save_reserved(&mut owner, &selected, second, 4, false).unwrap();
        println!("PLAY-return capture path {}", saved.full);
        drop(owner);
        assert_eq!(profile.read(drive()), selected.pair());
    }
    assert_eq!(fields(&reports), [NumberField::Directory(100), NumberField::File(4)]);
    settings::report_header(settings, &reports, 4);
    settings::retain(settings, captured_backing);

    // The earlier save consumed the reservation that survived PLAY. This new
    // two-stage producer admission has no preselected filename; its actual
    // capture submission must select through the same enduring application.
    let admissions = CaptureAdmissionOwner::new();
    let identity = CaptureIdentity { frame: 21u32, permission: 37u32, operation: 51u32 };
    let admission = admissions.admit(identity).unwrap();
    let ticket = admission.producer_ticket();
    let guarded = Guarded::new(&first.bytes);
    let mut lease;
    {
        let mut transaction = CaptureTransaction::from_admitted(admission);
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let mut owner = application.numbering_owner(&mut profile);
        let mut context = PreparedFrame::new(false);
        let no_report = |_| panic!("unexpected capture media report");
        transaction.primary_completed(ticket, &identity, ProducerCompletion::Succeeded).unwrap();
        assert!(matches!(transaction.save(&mut owner, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.header_completed(ticket, &identity, ProducerCompletion::Succeeded).unwrap();
        assert!(matches!(transaction.save(&mut owner, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        assert!(context.completed.is_none() && context.one.is_none() && context.two.is_none());
        // Externally supplied immutable extents, not inferred from the permission
        // or compression callbacks. The original producer ticket accompanies them.
        lease = CaptureOutputLease::offer(ticket, identity, guarded.descriptor());
        transaction.finalized(&mut lease).unwrap();
        let observation = transaction.save(&mut owner, &mut context, no_report, RawStatus(2)).unwrap();
        assert_eq!(observation.selected.pair(), NumberPair { directory: 100, file: 5 });
        assert_eq!(observation.result, Ok(0));
        assert_eq!(observation.completion, Some(0));
        assert!(matches!(observation.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
        assert!(!observation.registered && observation.handle.is_none() && !observation.cancel_finished);
        assert_eq!(context.completed, Some(true));
        assert!(context.one.is_none() && context.two.is_none());
        assert_eq!(transaction.phase(), CapturePhase::Finished);
        let saved = observation.saved_path.unwrap();
        assert_eq!(saved.as_str(), "A:/DCIM/100_FUJI/DSCF0005.JPG");
        assert!(matches!(transaction.save(&mut owner, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        drop(owner);
        assert_eq!(profile.read(drive()), observation.selected.pair());
        println!("PLAY-return leased capture path {}", saved.as_str());
    }
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    guarded.verify_returned(lease.handback().unwrap());
    assert!(matches!(lease.handback(), Err(CaptureError::LeaseUnavailable)));
    println!("PLAY-return two-stage lease: same admission ticket, withheld header/finalization refused, retired close, same three bounded extents returned once");
    assert_eq!(fields(&reports), [NumberField::Directory(100), NumberField::File(4), NumberField::Directory(100), NumberField::File(5)]);
    settings::report_header(settings, &reports, 5);
    settings::retain(settings, &format!("{captured_backing}.lease"));
    settings::frame_mode(settings, Renew);
    settings::assign_frame_value(&mut application, settings, 0, false, Some(Renew));
    assert_eq!(deliver_frame(&mut application, settings, Admission::Accepted, &mut reports),
        DeliveryOutcome::Accepted { mode: Renew, change: Ok(ModeChange::Applied) });
    assert_eq!(deliver_frame(&mut application, settings, Admission::Accepted, &mut reports), DeliveryOutcome::NoPending);
    settings::assign_frame_value(&mut application, settings, 0, false, None);
    {
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        assert_eq!(application.numbering_owner(&mut profile).select().unwrap().pair(), NumberPair { directory: 100, file: 6 });
    }
    assert_eq!(fields(&reports), [NumberField::Directory(100), NumberField::File(4), NumberField::Directory(100), NumberField::File(5), NumberField::Directory(100), NumberField::File(0)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, 0);
}

fn capture_inspection<I: SectorIo>(settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, I>, frame: &Frame) {
    // Start with a reusable earlier directory record and retain a prior
    // object across actual successful, refused-reader and interrupted saves.
    let removed = worker.delete("A:/DCIM/100_FUJI/DSCF0001.JPG");
    assert_eq!(removed.status, Ok(translate(FileStatus(0))));
    settings::frame_mode(settings, FrameNumber::Continuous);
    let mut application = settings::frame_application(worker, settings);
    let issuer = PlaybackDispatchOwner::new();
    let admissions = CaptureAdmissionOwner::new();
    let guarded = Guarded::new(&frame.bytes);
    let mut reports = Vec::new();
    for (number, interrupted, cancel_read) in [(4u16, false, false), (5, false, true), (6, true, false)] {
        let admission = admissions.admit(number).unwrap();
        let ticket = admission.producer_ticket();
        let mut lease = CaptureOutputLease::offer(ticket, number, guarded.descriptor());
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let mut transaction = CaptureTransaction::from_admitted(admission);
        let mut context = PreparedFrame::new(interrupted);
        transaction.primary_completed(ticket, &number, ProducerCompletion::Succeeded).unwrap();
        transaction.header_completed(ticket, &number, ProducerCompletion::Succeeded).unwrap();
        transaction.finalized(&mut lease).unwrap();
        let mut scratch = [0xa5; 777];
        let ptr = scratch.as_ptr();
        let mut at = 0;
        let mut read_ops = 0;
        let observation = application.save_and_consume_capture(&mut transaction, &mut profile, &mut context,
            |report| panic!("unexpected media report {report:?}"), RawStatus(2), CaptureInspection {
                issuer: &issuer, source: PhotoSource::Full, scratch: &mut scratch,
                admit: |op| {
                    assert!(!interrupted);
                    read_ops += 1;
                    !cancel_read || op != PhotoReadOperation::Read
                },
                consume: |bytes: &[u8]| {
                    assert!(!interrupted && !cancel_read);
                    assert_eq!(bytes.as_ptr(), ptr);
                    assert_eq!(bytes, &frame.bytes[at..at + bytes.len()]);
                    at += bytes.len();
                },
            }).unwrap();
        let capture = observation.capture;
        assert_eq!(capture.selected.pair(), NumberPair { directory: 100, file: number });
        assert_eq!(capture.result, Ok(0));
        assert_eq!(capture.completion, Some(0));
        assert!(!capture.registered && capture.handle.is_none());
        assert_eq!(capture.cancel_finished, interrupted);
        assert_eq!(context.completed, Some(!interrupted));
        assert_eq!(transaction.phase(), CapturePhase::Finished);
        assert_eq!(profile.read(drive()), capture.selected.pair());
        if interrupted {
            assert!(capture.saved_path.is_none());
            assert!(matches!(capture.last_completion, Some(WorkerCompletion::Deleted(reply)) if reply.status == 0));
            assert_eq!(observation.inspection, CaptureInspectionOutcome::NotAttempted);
            assert_eq!((read_ops, at), (0, 0));
            println!("capture inspection skipped: interrupted written-close/delete, no saved path");
        } else {
            let path = capture.saved_path.unwrap();
            assert_eq!(path.as_str(), format!("A:/DCIM/100_FUJI/DSCF{number:04}.JPG"));
            assert!(matches!(capture.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
            if cancel_read {
                assert_eq!(observation.inspection, CaptureInspectionOutcome::Inspected(Err(
                    BrowseError::Media(MediaError::Playback(PlaybackReadError::Cancelled)))));
                assert_eq!(at, 0);
                assert!(read_ops > 0);
                println!("capture inspection refused after save {}", path.as_str());
            } else {
                let CaptureInspectionOutcome::Inspected(Ok(photo)) = observation.inspection else {
                    panic!("written capture must be inspected");
                };
                let identity = SavedIdentity::from_path(path.as_str());
                assert_eq!(photo.entry.name, identity.name);
                assert_eq!((photo.bytes as usize, at), (frame.bytes.len(), frame.bytes.len()));
                assert_eq!((photo.information.image_width, photo.information.image_height), frame.dimensions);
                println!("capture inspection exact path {} bytes={at}; numeric PLAY seed comes from closed path", path.as_str());
            }
        }
        let mut play = application.photo_playback().unwrap();
        let expected = if interrupted { 5 } else { number };
        assert_eq!(play.current().unwrap().unwrap().key, DcfObjectKey::new(100, expected).unwrap());
        if number == 4 {
            assert_eq!(play.step(Direction::Previous).unwrap().unwrap().key, DcfObjectKey::new(100, 3).unwrap());
            drop(play);
            let mut reentered = application.photo_playback().unwrap();
            assert_eq!(reentered.current().unwrap().unwrap().key, DcfObjectKey::new(100, 3).unwrap());
            println!("capture PLAY seed: saved 100-0004, navigated 100-0003, retained on no-shot re-entry");
        } else {
            println!("capture PLAY seed: {} retains 100-{expected:04}", if interrupted {"interrupted save"} else {"successful save despite reader cancellation"});
        }
        drop(transaction);
        assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
        guarded.verify_returned(lease.handback().unwrap());
    }
    drop(application);
    assert_absent(worker, "A:/DCIM/100_FUJI/DSCF0006.JPG");
    let (catalog, files) = worker.file_context();
    let saved = catalog.resolve(&MediaPath::parse("A:/DCIM/100_FUJI/DSCF0005.JPG").unwrap()).unwrap();
    let readers: Vec<_> = (0..16).map(|_| files.open(catalog.io(), saved, OpenMode::Read).unwrap()).collect();
    for handle in readers { files.close(catalog.io(), handle).unwrap(); }
    assert_eq!(fields(&reports), [NumberField::Directory(100), NumberField::File(4),
        NumberField::Directory(100), NumberField::File(5), NumberField::Directory(100), NumberField::File(6)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, 6);
}

fn assert_pair_member_written(member: &PreparedMemberOutcome<'_>, expected: &str) {
    assert_eq!(member.result, Ok(0));
    assert_eq!(member.session.saved_path(), Some(expected));
    assert_eq!(member.session.result(), Some(0));
    assert!(matches!(member.session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
    assert!(!member.session.registered() && member.session.handle().is_none());
}

fn read_completed_pair<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, issuer: &PlaybackDispatchOwner,
    primary: &Frame, raw: &[u8], preview: &Frame) {
    let mut play = application.photo_playback().unwrap();
    let selected = play.current().unwrap().unwrap();
    assert_eq!(selected.key, DcfObjectKey::new(100, 4).unwrap());
    assert_eq!((selected.members, selected.readable_members), (2, 2));
    let jpg = MediaPath::parse("A:/DCIM/100_FUJI/DSCF0004.JPG").unwrap();
    let raf = MediaPath::parse("A:/DCIM/100_FUJI/DSCF0004.RAF").unwrap();
    let mut members = Vec::new();
    play.visit_members(|path, _, format| {
        assert!(format.is_some());
        members.push(path);
    }).unwrap();
    assert_eq!(members.len(), 2);
    assert!(members.contains(&jpg) && members.contains(&raf));
    for (path, name, source, expected, dimensions) in [
        (&jpg, "DSCF0004.JPG", PhotoSource::Full, primary.bytes.as_slice(), primary.dimensions),
        (&raf, "DSCF0004.RAF", PhotoSource::Full, raw, preview.dimensions),
        (&raf, "DSCF0004.RAF", PhotoSource::Embedded, preview.bytes.as_slice(), preview.dimensions),
    ] {
        let mut at = 0;
        let mut scratch = [0xa5; 777];
        let received = play.consume_member(path, issuer, source, &mut scratch, |_| true, |bytes| {
            assert_eq!(bytes, &expected[at..at + bytes.len()]);
            at += bytes.len();
        }).unwrap();
        assert_eq!(received.entry.name, EntryName::parse(name).unwrap());
        assert_eq!((received.bytes as usize, at), (expected.len(), expected.len()));
        assert_eq!((received.information.image_width, received.information.image_height), dimensions);
    }
    let newer = MediaPath::parse("A:/DCIM/100_FUJI/DSCF0005.JPG").unwrap();
    assert_eq!(play.consume_member(&newer, issuer, PhotoSource::Full, &mut [0; 64],
        |_| panic!("unselected newer member must not post a reader operation"),
        |_| panic!("unselected newer member must not stream")), Err(BrowseError::Dcf(DcfError::NotPhotoMember)));
    assert_eq!(play.current().unwrap(), Some(selected));
}

fn prepared_member<'s, 'c>(buffers: &'s [&'s [u8]], context: &'c mut PreparedFrame) -> PreparedMember<'s, 'c, PreparedFrame> {
    PreparedMember { buffers, context, variant: StorageVariant::Direct, cached_status: RawStatus(2) }
}

fn pair_playback(settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, FailingVolume<'_, '_>>,
    preview: &Frame, primary: &Frame, raw: &[u8], failure_raw: &[u8]) {
    let mut application = settings::frame_application(worker, settings);
    let issuer = PlaybackDispatchOwner::new();
    {
        let mut play = application.photo_playback().unwrap();
        assert_eq!(play.current().unwrap().unwrap().key, DcfObjectKey::new(100, 3).unwrap());
        assert_eq!(play.step(Direction::Previous).unwrap().unwrap().key, DcfObjectKey::new(100, 2).unwrap());
        assert_eq!(play.step(Direction::Previous).unwrap().unwrap().key, DcfObjectKey::new(100, 1).unwrap());
    }
    let mut reports = Vec::new();
    let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 3 });
    let primary_buffers: Vec<_> = primary.bytes.chunks(4096).collect();
    let newer_buffers: Vec<_> = preview.bytes.chunks(4096).collect();
    let raw_buffers: Vec<_> = raw.chunks(4096).collect();
    let failure_buffers: Vec<_> = failure_raw.chunks(4096).collect();
    let no_report = |report| panic!("unexpected media report {report:?}");
    // No PLAY entry between B and C: a successful first close is not a complete group.
    for number in [4, 5] {
        let selected = application.numbering_owner(&mut profile).select().unwrap();
        assert_eq!(selected.pair(), NumberPair { directory: 100, file: number });
        let mut jpg_context = PreparedFrame::new(false);
        let mut raf_context = PreparedFrame::raw(true, number == 5);
        let jpg_buffers = if number == 4 { &primary_buffers } else { &newer_buffers };
        let outcome = application.save_prepared_pair(&mut profile, &selected, prepared_member(jpg_buffers, &mut jpg_context),
            prepared_member(&raw_buffers, &mut raf_context), no_report).unwrap();
        assert_eq!(outcome.pair, selected.pair());
        assert_pair_member_written(&outcome.primary, &format!("A:/DCIM/100_FUJI/DSCF{number:04}.JPG"));
        let raw_member = outcome.raw.as_ref().unwrap();
        assert_eq!((jpg_context.admission_attempts, raf_context.admission_attempts), (1, 1));
        if number == 4 {
            assert_eq!(outcome.state, PreparedPairState::Complete);
            assert_pair_member_written(raw_member, "A:/DCIM/100_FUJI/DSCF0004.RAF");
        } else {
            assert_eq!(outcome.state, PreparedPairState::Incomplete);
            assert_eq!(raw_member.result, Ok(0));
            assert!(raw_member.session.saved_path().is_none() && raw_member.session.resolved_path().is_none());
            assert!(!raw_member.session.registered() && raw_member.session.handle().is_none());
        }
    }
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 5 });
    read_completed_pair(&mut application, &issuer, primary, raw, preview);
    read_completed_pair(&mut application, &issuer, primary, raw, preview);
    println!("PLAY retained complete pair 100-0004 rather than old cursor 100-0001 or newer incomplete 100-0005; both full members and RAF embedded preview exact");
    // Preflight refusal has no prepared-member admission and cannot reseed.
    let selected = application.numbering_owner(&mut profile).select().unwrap();
    assert_eq!(selected.pair(), NumberPair { directory: 100, file: 6 });
    let invalid: &[&[u8]] = &[&[]];
    let mut jpg_context = PreparedFrame::new(false);
    let mut raf_context = PreparedFrame::raw(true, false);
    assert!(matches!(application.save_prepared_pair(&mut profile, &selected, prepared_member(&primary_buffers, &mut jpg_context),
        prepared_member(invalid, &mut raf_context), no_report), Err(NumberingError::InvalidScatter)));
    assert_eq!((jpg_context.admission_attempts, raf_context.admission_attempts), (0, 0));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 5 });
    read_completed_pair(&mut application, &issuer, primary, raw, preview);
    let selected = application.numbering_owner(&mut profile).select().unwrap();
    assert_eq!(selected.pair(), NumberPair { directory: 100, file: 6 });
    let mut jpg_context = PreparedFrame::new(false);
    let mut raf_context = PreparedFrame::raw(true, false);
    let outcome = application.save_prepared_pair(&mut profile, &selected, prepared_member(&newer_buffers, &mut jpg_context),
        prepared_member(&failure_buffers, &mut raf_context), no_report).unwrap();
    assert_eq!(outcome.state, PreparedPairState::Outstanding);
    assert_eq!((jpg_context.admission_attempts, raf_context.admission_attempts), (1, 1));
    assert_pair_member_written(&outcome.primary, "A:/DCIM/100_FUJI/DSCF0006.JPG");
    let member = outcome.raw.as_ref().unwrap();
    assert_eq!(member.result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
    assert_eq!(member.session.saved_path(), None);
    assert_eq!(member.session.resolved_path(), Some("A:/DCIM/100_FUJI/DSCF0006.RAF"));
    assert!(matches!(member.session.last_completion(), Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == 512));
    assert!(member.session.registered());
    let handle = member.session.handle().unwrap();
    assert_eq!(application.numbering_owner(&mut profile).select(), Err(NumberingError::OutstandingSave));
    assert_eq!(profile.read(drive()), NumberPair { directory: 100, file: 6 });
    read_completed_pair(&mut application, &issuer, primary, raw, preview);
    drop(application);
    assert_eq!(worker.stat(handle).unwrap().position, 512);
    assert!(worker.catalog().io().refused);
    drop(profile);
    assert_eq!(fields(&reports), [NumberField::Directory(100), NumberField::File(4),
        NumberField::Directory(100), NumberField::File(5), NumberField::Directory(100), NumberField::File(6)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, 6);
    println!("PLAY retained 100-0004 across invalid preflight and newer 100-0006 RAW short write; 512-byte live handle, registration, allocation refusal");
}

fn frame_number<I: SectorIo>(op: &str, settings: &mut Storage<'_>, worker: &mut SectorFileWorker<'_, I>, frame: &Frame) {
    use FrameNumber::{Continuous, Renew};
    use Admission::{Accepted, Rejected};
    let (prior, next, header, expected_fields): (FrameNumber, u16, u16, &[NumberField]) = match op {
        "number-seed-cont" | "number-cont-cold" | "number-renew-assign" | "number-refused" |
        "number-rejected" | "number-return" | "number-pending-delivery" | "number-picker-controls" => (Continuous, 4, 3, &[]),
        "number-cont-after-change" => (Continuous, 2, 1, &[]),
        "number-renew-cold" => (Renew, 2, 3, &[]),
        "number-renew-after-reset" => (Renew, 2, 0, &[]),
        "number-change-renew" | "number-retry" => (Continuous, 2, 0, &[NumberField::Directory(100), NumberField::File(0)]),
        "number-change-cont" => (Renew, 2, 1, &[NumberField::Directory(100), NumberField::File(1)]),
        "number-ambiguous" => (Continuous, 0, 3, &[]),
        "number-lifetime" => (Continuous, 5, 0, &[NumberField::Directory(100), NumberField::File(4),
            NumberField::Directory(100), NumberField::File(0)]),
        _ => panic!("number configuration operation"),
    };
    settings::frame_mode(settings, prior);
    let mut application = settings::frame_application(worker, settings);
    let mut reports = Vec::new();
    let accepted = |mode, change| DeliveryOutcome::Accepted { mode, change };
    match op {
        "number-seed-cont" | "number-cont-cold" | "number-renew-cold" | "number-cont-after-change" | "number-renew-after-reset" => {
            settings::cancel_frame_value(&mut application, settings);
            settings::frame_mode(settings, prior);
            settings::assign_frame_value(&mut application, settings, u32::from(prior == Continuous), false, None);
            assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
        }
        "number-picker-controls" => {
            let ready = PickerPolicy::READY;
            let busy = PickerPolicy { busy: true, ..ready };
            let unavailable = PickerPolicy { parent: RowState::DISABLED, ..ready };
            let renew_disabled = PickerPolicy { renew: RowState::DISABLED, ..ready };
            let no_choices = PickerPolicy { continuous: RowState::DISABLED, ..renew_disabled };
            assert_eq!(settings::frame_open(&mut application, settings, busy), PickerOpen::Busy);
            assert_eq!(settings::frame_open(&mut application, settings, unavailable), PickerOpen::Unavailable);
            assert_eq!(settings::frame_open(&mut application, settings, no_choices), PickerOpen::Unavailable);
            assert_eq!(settings::frame_open(&mut application, settings, renew_disabled), PickerOpen::Opened(Continuous));
            for policy in [renew_disabled, ready] {
                let down = settings::frame_key(&mut application, settings, PickerAction::Down, policy);
                assert_eq!((down.selection, down.highlighted), (None, Some(Continuous)));
            }
            assert_eq!(settings::frame_key(&mut application, settings, PickerAction::Back, ready).selection, Some(SelectionOutcome::Back));

            assert_eq!(settings::frame_open(&mut application, settings, ready), PickerOpen::Opened(Continuous));
            for (action, desired, policy) in [(PickerAction::Down, Renew, renew_disabled),
                (PickerAction::Up, Continuous, ready), (PickerAction::Down, Renew, renew_disabled)] {
                let result = settings::frame_key(&mut application, settings, action, policy);
                assert_eq!((result.selection, result.highlighted), (None, Some(desired)));
            }
            let ignored = picker::Outcome::Result(picker::ActionResult(0));
            for policy in [busy, renew_disabled, unavailable] {
                let result = settings::frame_key(&mut application, settings, PickerAction::Ok, policy);
                assert_eq!((result.route, result.selection, result.highlighted), (ignored, None, Some(Renew)));
            }
            assert_eq!(settings::frame_open(&mut application, settings, ready), PickerOpen::AlreadyOpen(Renew));
            settings::frame_mode(settings, Continuous);
            assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
            assert_eq!(settings::frame_key(&mut application, settings, PickerAction::Back, ready).selection, Some(SelectionOutcome::Back));
            settings::frame_mode(settings, Continuous);
            assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
            println!("FRAME NO movement used open-time eligibility; current disabled OK rejected; fresh open refreshed available rows");
        }
        "number-change-cont" => {
            settings::assign_frame_value(&mut application, settings, 1, false, Some(Continuous));
            assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), accepted(Continuous, Ok(ModeChange::Applied)));
            settings::assign_frame_value(&mut application, settings, 1, false, None);
            assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
        }
        _ => {
            if op == "number-lifetime" {
                let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
                assert!(save(&mut application.numbering_owner(&mut profile), frame, 4, true).is_none());
            }
            settings::assign_frame_value(&mut application, settings, 0, op == "number-refused", Some(Renew));
            if matches!(op, "number-rejected" | "number-retry" | "number-return") {
                assert_eq!(deliver_frame(&mut application, settings, Rejected, &mut reports), DeliveryOutcome::Rejected(Renew));
                assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
                assert!(reports.is_empty());
                if op == "number-retry" {
                    // Reconfirm the same desired property; the refused delivery did not change applied mode.
                    settings::assign_frame_value(&mut application, settings, 0, false, Some(Renew));
                } else if op == "number-return" {
                    settings::assign_frame_value(&mut application, settings, 1, false, None);
                    assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
                }
            }
            if matches!(op, "number-change-renew" | "number-retry" | "number-lifetime") {
                assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), accepted(Renew, Ok(ModeChange::Applied)));
                settings::assign_frame_value(&mut application, settings, 0, false, None);
                assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
            } else if op == "number-ambiguous" {
                assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), accepted(Renew, Err(NumberingError::AmbiguousInventory)));
                assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
            } else if op == "number-pending-delivery" {
                assert_eq!(settings::frame_open(&mut application, settings, PickerPolicy::READY), PickerOpen::Busy);
                for action in [PickerAction::Ok, PickerAction::Back] {
                    let result = settings::frame_key(&mut application, settings, action, PickerPolicy::READY);
                    assert_eq!((result.route, result.selection, result.highlighted),
                        (picker::Outcome::Result(picker::ActionResult(0)), None, None));
                }
                settings::frame_mode(settings, Renew);
            }
        }
    }
    {
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let selected = application.numbering_owner(&mut profile).select();
        if next == 0 {
            assert_eq!(selected, Err(NumberingError::AmbiguousInventory));
        } else {
            assert_eq!(selected.unwrap().pair(), NumberPair { directory: 100, file: next });
            assert_eq!(application.numbering_owner(&mut profile).select(), Err(NumberingError::OutstandingSave));
        }
    }
    if op == "number-pending-delivery" {
        assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), accepted(Renew, Err(NumberingError::OutstandingSave)));
        assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), DeliveryOutcome::NoPending);
        settings::assign_frame_value(&mut application, settings, 0, false, Some(Renew));
        assert_eq!(deliver_frame(&mut application, settings, Accepted, &mut reports), accepted(Renew, Err(NumberingError::OutstandingSave)));
    }
    assert_eq!(fields(&reports), expected_fields);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    settings::report_header(settings, &reports, header);
    println!("{op}: loaded={prior:?}, next={next}, retained header={header}, exact group-zero effects={expected_fields:?}");
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let op = args[0].as_str();
    assert_eq!(args.len(), if op == "pair-playback" { 10 } else { 8 });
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
    if op == "pair-playback" {
        let raw = regular_file(&args[8]);
        let failure_raw = regular_file(&args[9]);
        assert!(raw.len() > 1024 && failure_raw.len() > 1024);
        assert_ne!(&raw[..512], &failure_raw[..512]);
        assert_ne!(&raw[512..1024], &failure_raw[512..1024]);
        let mut volume = FailingVolume { medium: HostVolume::adopt(&mut image, 512).unwrap(),
            first: &failure_raw[..512], second: &failure_raw[512..1024], seen_first: false, refused: false, activity: [0; 3] };
        let catalog = mount_fat16(&mut volume, accessible, drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        pair_playback(&mut settings, &mut worker, &first, &second, &raw, &failure_raw);
        settings::retain(&mut settings, &args[4]);
        write_new(&args[2], &image);
        return;
    }
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, accessible, drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        match op {
            "warm" => warm(&mut settings, &mut worker, &first, &second),
            "cold" => cold(&mut settings, &mut worker, &first, &second, &args[5]),
            "play-reconcile" => play_reconcile(&mut settings, &mut worker, &first, &second, &args[5]),
            "capture-inspection" => capture_inspection(&mut settings, &mut worker, &first),
            _ if op.starts_with("number-") => frame_number(op, &mut settings, &mut worker, &second),
            _ => panic!("session operation"),
        }
    }
    settings::retain(&mut settings, &args[4]);
    write_new(&args[2], &image);
}
