use std::{cell::RefCell, fs, io::Write};
use xm1_power_lifecycle::{
    area2::{Area2Lifecycle, Area2Record, AppendObservation, FirmwareVersion, SavedCounters, RECORD_BYTES},
    area2_codec::Area2Codec,
    record_store::{self as store, *},
    shutdown::{KernelStatus, QueueId, RequestId, ServiceMessage, Shutdown, ShutdownPhase, ShutdownRtos, TaskId, TransitionToken},
    shutdown_persistence::{close_and_request, ClosePublication},
    shutdown_requests::OwnedCompletionAddress,
};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, NumberPair, NumberProfile, NumberedSaveOwner};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, custom::{CustomCodec, CUSTOM_RECORD_BYTES},
    mirror::{BackupKey, NumberField, NumberFieldOutcome, BACKING_BYTES, HEADER_BYTES}};
use xm1_vendor_protocol::{
    backend::BackendError,
    extra_configuration::{self as extra, CommitOutcome, ConfigurationMedium, ExtraConfiguration, HostConfigurationMedium, PageOffset},
    filesystem_catalog::{Drive, MediaPath}, filesystem_format::SectorCount,
    filesystem_mount::mount_fat16, filesystem_runtime::HostVolume, filesystem_worker::SectorFileWorker,
};
#[path = "../mounted_session/settings.rs"]
mod settings;
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;
use save_fixture_support::save_one;

const VERSION: FirmwareVersion = FirmwareVersion { major: 1, minor: 80 };

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file());
    fs::read(path).unwrap()
}
fn write_new(path: &str, bytes: &[u8]) {
    fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap().write_all(bytes).unwrap();
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    SettingsRead,
    SettingsProgram,
    SettingsErase,
    ExtraCommit,
    ExtraRead,
    ExtraProgram(Bank, PageOffset),
    ExtraErase,
    Publish(RequestId, TaskId, QueueId, [u8; 12]),
}
type Events = RefCell<Vec<Event>>;

struct ExtraMedium<'a, 'log> {
    medium: HostConfigurationMedium<'a>,
    events: &'log Events,
    refuse_program: bool,
}
impl ConfigurationMedium for ExtraMedium<'_, '_> {
    fn read(&mut self, bank: Bank, page: PageOffset, output: &mut [u8; extra::RECORD_BYTES]) -> Result<(), BackendError> {
        self.events.borrow_mut().push(Event::ExtraRead);
        self.medium.read(bank, page, output)
    }
    fn program(&mut self, bank: Bank, page: PageOffset, input: &[u8; extra::RECORD_BYTES]) -> Result<(), BackendError> {
        self.events.borrow_mut().push(Event::ExtraProgram(bank, page));
        if self.refuse_program { return Err(BackendError::Medium(-63)); }
        self.medium.program(bank, page, input)
    }
    fn erase(&mut self, bank: Bank) -> Result<(), BackendError> {
        self.events.borrow_mut().push(Event::ExtraErase);
        self.medium.erase(bank)
    }
}

struct PublicationPort<'a> { events: &'a Events, refuse: bool }
impl ShutdownRtos for PublicationPort<'_> {
    fn current_task(&mut self) -> TaskId { TaskId(42) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        self.events.borrow_mut().push(Event::Publish(message.operation, message.sender, message.destination, message.payload.try_into().unwrap()));
        if self.refuse { Err(KernelStatus(-41)) } else { Ok(()) }
    }
    fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { panic!("publication must not execute the continuation") }
}
extern "C" fn completion_address() -> i32 { panic!("completion is a publication identity only") }

struct Medium<'a> {
    banks: Vec<u8>,
    refuse_program: bool,
    programs: usize,
    erases: usize,
    reads: usize,
    events: &'a Events,
}
impl<'a> Medium<'a> {
    fn open(path: &str, refuse_program: bool, events: &'a Events) -> Self {
        let banks = regular_file(path);
        assert_eq!(banks.len(), 2 * BLOCK_BYTES);
        Self { banks, refuse_program, programs: 0, erases: 0, reads: 0, events }
    }
    fn range(kind: RecordKind, bank: Bank, offset: BytePosition, length: usize) -> core::ops::Range<usize> {
        assert_eq!(kind, RecordKind::Kind2, "area3 registration close must not access its record medium");
        let offset = usize::try_from(offset.0).unwrap();
        assert!(offset + length <= BLOCK_BYTES);
        let start = bank as usize * BLOCK_BYTES + offset;
        start..start + length
    }
}
impl RecordMedium for Medium<'_> {
    fn read(&mut self, kind: RecordKind, bank: Bank, offset: BytePosition, output: &mut [u8]) -> Result<(), MediumError> {
        self.events.borrow_mut().push(Event::SettingsRead);
        self.reads += 1;
        output.copy_from_slice(&self.banks[Self::range(kind, bank, offset, output.len())]);
        Ok(())
    }
    fn program(&mut self, kind: RecordKind, bank: Bank, offset: BytePosition, bytes: &[u8]) -> Result<(), MediumError> {
        self.events.borrow_mut().push(Event::SettingsProgram);
        self.programs += 1;
        let range = Self::range(kind, bank, offset, bytes.len());
        if self.refuse_program { return Err(MediumError(-63)); }
        for (destination, byte) in self.banks[range].iter_mut().zip(bytes) { *destination &= byte; }
        Ok(())
    }
    fn erase(&mut self, kind: RecordKind, bank: Bank) -> Result<(), MediumError> {
        self.events.borrow_mut().push(Event::SettingsErase);
        self.erases += 1;
        self.banks[Self::range(kind, bank, BytePosition(0), BLOCK_BYTES)].fill(0xff);
        Ok(())
    }
}

struct Stage {
    zero: [u8; 0x60], one: [u8; 0x1000], two: [u8; RECORD_BYTES],
    three: [u8; 0x600], four: [u8; 0x600],
}
impl Stage {
    fn new() -> Self { Self { zero: [0;0x60], one: [0;0x1000], two: [0;RECORD_BYTES], three: [0;0x600], four: [0;0x600] } }
}
impl Staging for Stage {
    fn bytes(&mut self, kind: RecordKind) -> &mut [u8] {
        match kind { RecordKind::Kind0 => &mut self.zero, RecordKind::Kind1 => &mut self.one,
            RecordKind::Kind2 => &mut self.two, RecordKind::Kind3 => &mut self.three, RecordKind::Kind4 => &mut self.four }
    }
}
enum Codec { Area2(Area2Codec), Area3(CustomCodec) }
impl Callbacks for Codec {
    fn check(&mut self, bytes: &mut [u8]) -> CheckVerdict {
        match self { Self::Area2(codec) => codec.check(bytes), Self::Area3(codec) => codec.check(bytes) }
    }
    fn seal(&mut self, bytes: &mut [u8]) {
        match self { Self::Area2(codec) => codec.seal(bytes), Self::Area3(codec) => codec.seal(bytes) }
    }
}
fn register_area2(service: &mut Service<Codec>) -> Handle {
    service.register(RecordKind::Kind2, RecordBytes(RECORD_BYTES as u16), RecordCount(0x3e), SequenceOffset(0), Codec::Area2(Area2Codec)).unwrap()
}
fn register_area3(service: &mut Service<Codec>) -> Handle {
    service.register(RecordKind::Kind3, RecordBytes(CUSTOM_RECORD_BYTES as u16), RecordCount(0xfe), SequenceOffset(0), Codec::Area3(CustomCodec)).unwrap()
}
fn blocks() -> Box<[[u8; BLOCK_BYTES];2]> {
    vec![[0; BLOCK_BYTES]; 2].into_boxed_slice().try_into().ok().unwrap()
}
fn latest(entry: &mut store::Entry<'_, Medium<'_>, Stage>, service: &mut Service<Codec>, handle: Handle) -> (Candidate, Area2Record) {
    let registration = service.get_mut(handle).unwrap();
    match entry.read_latest(&mut registration.area, &mut registration.callbacks, None) {
        Latest::Found { candidate, record } => (candidate, Area2Record(record.try_into().unwrap())),
        result => panic!("expected valid area2 record, got {result:?}"),
    }
}

fn change_settings_and_card(settings: &mut settings::Storage<'_>, image: &mut [u8], jpeg: &[u8], changed: bool) -> Vec<(NumberField,NumberFieldOutcome)> {
    settings::assert_capture(settings, 1);
    settings::apply_image_size(settings, if changed { 2 } else { 1 });
    let mode = settings::frame_mode(settings, FrameNumber::Continuous);
    let drive = Drive::parse(b'A').unwrap();
    let accessible = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(image, 512).unwrap();
    let catalog = mount_fat16(&mut volume, accessible, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let mut reports = Vec::new();
    {
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        assert_eq!(profile.read(drive), NumberPair { directory: 100, file: 7 });
        if changed {
            let saved = {
                let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, mode);
                save_one(&mut owner, jpeg, false)
            };
            assert_eq!(saved.pair(), NumberPair { directory: 100, file: 8 });
            assert_eq!(saved.as_str(), "A:/DCIM/100_FUJI/DSCF0008.JPG");
            let stored = worker.catalog().resolve(&MediaPath::parse(saved.as_str()).unwrap()).unwrap();
            assert_eq!(stored.size.0, jpeg.len() as u64);
            assert_eq!(profile.read(drive), saved.pair());
            println!("card JPEG close/completion: positive saved path {}; independent of subsequent record program", saved.as_str());
        }
    }
    if changed {
        let fields: Vec<_> = reports.iter().map(|&(field, _)| field).collect();
        assert_eq!(fields, [NumberField::Directory(100), NumberField::File(8)]);
        assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    } else { assert!(reports.is_empty()); }
    reports
}

fn close(args: &[String]) {
    assert_eq!(args.len(), 11);
    let changed = match args[1].as_str() {
        "changed" | "refused" | "extra-refused" | "post-refused" => true,
        "equal" => false,
        _ => panic!("scenario"),
    };
    let refused = args[1] == "refused";
    let extra_refused = args[1] == "extra-refused";
    let post_refused = args[1] == "post-refused";
    let mut image = regular_file(&args[2]);
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let jpeg = regular_file(&args[3]);
    assert!(jpeg.len() > 512);
    let mut live: [u8; BACKING_BYTES] = regular_file(&args[4]).try_into().unwrap();
    let mut shadow: [u8; HEADER_BYTES] = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut settings = settings::open(&mut live, &mut shadow, &keys, &mut banks, &mut previous);
    let events = Events::default();
    let mut medium = Medium::open(&args[5], refused, &events);
    let mut stage = Stage::new();
    let mut cache = CacheState::new();
    let mut blocks = blocks();
    let mut service = Service::new();
    service.open(&mut stage).unwrap();
    let area2 = register_area2(&mut service);
    let area3 = register_area3(&mut service);
    let mut entry = store::Entry::new(&mut medium, &mut stage, &mut blocks, &mut cache);
    let (prior_candidate, prior) = latest(&mut entry, &mut service, area2);
    assert_eq!((prior_candidate.bank, prior_candidate.position, prior_candidate.sequence), (Bank::Zero, Position(0), Sequence(0x31)));
    assert_eq!(prior.saved_counters(), SavedCounters { limit: 100, count: 7 });
    let mut working = prior;
    let mut snapshot = prior;

    let mut extra_banks: Box<[[u8; extra::BLOCK_BYTES]; 2]> =
        vec![[0; extra::BLOCK_BYTES]; 2].into_boxed_slice().try_into().ok().unwrap();
    extra_banks.as_flattened_mut().copy_from_slice(&regular_file(&args[9]));
    let mut extra_medium = ExtraMedium { medium: HostConfigurationMedium::adopt(&mut extra_banks), events: &events, refuse_program: extra_refused };
    let mut extra_record = [0; extra::RECORD_BYTES];
    let mut extra_scratch = [0; extra::RECORD_BYTES];
    let mut extra_owner = ExtraConfiguration::load(&mut extra_record, &mut extra_scratch, &mut extra_medium).unwrap();
    assert_eq!(&extra_owner.record()[..4], &0x29u32.to_le_bytes());
    assert_eq!(extra_owner.record()[0x14], 0x4d);
    if changed { extra_owner.edit()[0x14] = 0x93; }

    let reports = change_settings_and_card(&mut settings, &mut image, &jpeg, changed);
    let mut shutdown = Shutdown::new();
    let mut area2_owner = Area2Lifecycle::adopt(&mut working, &mut snapshot, area2, area3);
    let completion = OwnedCompletionAddress::from_entry(completion_address);
    let mut port = PublicationPort { events: &events, refuse: post_refused };
    events.borrow_mut().clear();
    let ClosePublication { settings: observation, extra: extra_result, continuation } = close_and_request(
        &mut shutdown, TransitionToken(1), &mut area2_owner, settings.backend(), VERSION, &mut service, &mut entry,
        || {
            events.borrow_mut().push(Event::ExtraCommit);
            extra_owner.commit(&mut extra_medium)
        }, &mut port, completion).unwrap();
    let event_count = events.borrow().len();
    // A second close cannot save, commit or republish even after a post refusal.
    assert!(close_and_request(&mut shutdown, TransitionToken(2), &mut area2_owner, settings.backend(), VERSION, &mut service, &mut entry,
        || -> CommitOutcome { panic!("duplicate close reached extra commit") }, &mut port, completion).is_none());
    assert_eq!(events.borrow().len(), event_count);
    let page = PageOffset::new(extra::RECORD_BYTES as u32).unwrap();
    assert_eq!(extra_result, if !changed { CommitOutcome::Clean }
        else if extra_refused { CommitOutcome::Failed(BackendError::Medium(-63)) }
        else { CommitOutcome::Written { bank: Bank::One, page } });
    assert_eq!(continuation, if post_refused { Err(KernelStatus(-41)) } else { Ok(()) });
    let mut payload = [0; 12];
    payload[8..].copy_from_slice(&completion.word().to_le_bytes());
    let mut expected_tail = vec![Event::ExtraCommit];
    if changed { expected_tail.push(Event::ExtraProgram(Bank::One, page)); }
    expected_tail.push(Event::Publish(RequestId(0x13e7), TaskId(42), QueueId(3), payload));
    {
        let trace = events.borrow();
        let (settings_io, tail) = trace.split_at(trace.len() - expected_tail.len());
        assert!(settings_io.iter().all(|event| matches!(event, Event::SettingsRead | Event::SettingsProgram)));
        assert_eq!(settings_io.iter().filter(|event| **event == Event::SettingsProgram).count(), usize::from(changed));
        assert_eq!(tail, expected_tail.as_slice());
        println!("ordered close: settings I/O {settings_io:?}; then {tail:?}; extra={extra_result:?}, publication={continuation:?}; duplicate close refused");
    }
    assert_eq!(shutdown.phase(), ShutdownPhase::Saving);
    assert_eq!(observation.completion.abi(), 0);
    assert!(service.get_mut(area2).is_none() && service.get_mut(area3).is_none());
    assert_eq!(observation.append, if changed {
        AppendObservation::Appended(Appended { bank: Bank::Zero, position: Position(1), sequence: Sequence(0x32),
            placement: Placement::InBank, persisted: if refused { Persisted::ProgramFailed(MediumError(-63)) } else { Persisted::Confirmed } })
    } else { AppendObservation::Equal });
    assert_eq!(snapshot, prior);
    assert_eq!(working.saved_counters(), SavedCounters { limit: 100, count: if changed {8} else {7} });
    assert_eq!(medium.programs, usize::from(changed));
    assert_eq!(medium.erases, 0);
    settings::assert_capture(&settings, if changed {2} else {1});
    settings::report_header(&mut settings, &reports, if changed {8} else {7});
    println!("settings Close: append={:?}, program requests={}, erase requests={}, legacy completion={}, registrations area2=false area3=false; shutdown phase=Saving (publication only, no callback)",
        observation.append, medium.programs, medium.erases, observation.completion.abi());
    write_new(&args[6], &image);
    write_new(&args[7], &medium.banks);
    write_new(&args[8], settings::retained_header(&mut settings));
    write_new(&args[10], extra_banks.as_flattened());
}

fn readback(args: &[String]) {
    assert_eq!(args.len(), 3);
    let events = Events::default();
    let mut medium = Medium::open(&args[1], false, &events);
    let mut stage = Stage::new();
    let mut cache = CacheState::new();
    let mut blocks = blocks();
    let mut service = Service::new();
    service.open(&mut stage).unwrap();
    let area2 = register_area2(&mut service);
    let (candidate, record) = latest(&mut store::Entry::new(&mut medium, &mut stage, &mut blocks, &mut cache), &mut service, area2);
    assert!(medium.reads > 0);
    assert_eq!((medium.programs, medium.erases), (0,0));
    println!("fresh record service/cache read_latest: {:?}, counters={:?}, medium reads={}", candidate, record.saved_counters(), medium.reads);
    write_new(&args[2], &record.0);
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args[0].as_str() { "close" => close(&args), "readback" => readback(&args), _ => panic!("operation") }
}
