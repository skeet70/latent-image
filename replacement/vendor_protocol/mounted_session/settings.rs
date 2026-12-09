use std::{fs, io::Write};
use menu_value as value;
use ordinary_picker::{self as controller, picker::{self, PickerAction}};
use xm1_power_lifecycle::capture_output_settings as capture;
use xm1_property_service::{self as property, PersistedPropertyWriteResult, PropertyWriteOutcome, ReadMode, ValueBits};
use xm1_sector_save::{FrameNumber, frame_number_delivery::{FrameNumberApplication, PickerEffect, PickerOpen, PickerPolicy, PickerResult, SelectionOutcome}};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::SectorFileWorker};
use xm1_settings_storage_core::{self as storage, PreviousValues, ProfileSelection, SettingsBank, SettingsStorage, WriteValue,
    ConfiguredDefault, DefaultProfile, NetworkNameDefaultByte, SettingsConfiguration, StartupResavePolicy,
    BANK_WINDOW, PREVIOUS_WINDOW};
use storage::mirror::{BackupDiagnostic, BackupDriver, BackupKey, BackupSemaphore, BackupValue, BackupWriteMode,
    BackingStatus, DeviceStatus, HeaderBackupDriver, NumberField, NumberFieldOutcome, RequestDirection, RequestStatus,
    SharedBacking, BACKING_BYTES, BODY_BYTES, CUSTOM_BYTES, HEADER_BYTES};

pub(crate) struct RetainedDriver {
    retained: [u8; HEADER_BYTES],
    held: bool,
    writes: Vec<(BackupKey, BackupValue, DeviceStatus)>,
    refuse_next_write: bool,
    failures: usize,
    requests: usize,
    refuse_request_at: Option<usize>,
}
impl HeaderBackupDriver for RetainedDriver {
    type Task = ();
    fn task(&mut self) -> Option<()> { Some(()) }
    fn acquire(&mut self, _: &(), semaphore: BackupSemaphore) {
        assert_eq!(semaphore, BackupSemaphore::Settings);
        assert!(!self.held);
        self.held = true;
    }
    fn release(&mut self, _: &(), semaphore: BackupSemaphore) {
        assert_eq!(semaphore, BackupSemaphore::Settings);
        assert!(self.held);
        self.held = false;
    }
    fn diagnostic(&mut self, _: BackupDiagnostic) { panic!("ordinary task outside settings semaphore") }
    fn admit(&mut self, direction: RequestDirection) -> Result<(), DeviceStatus> {
        assert!(self.held);
        self.requests += 1;
        if self.refuse_request_at == Some(self.requests) { return Err(DeviceStatus(-30)); }
        if direction == RequestDirection::Write && std::mem::take(&mut self.refuse_next_write) {
            Err(DeviceStatus(-30))
        } else { Ok(()) }
    }
    fn write_backup(&mut self, key: BackupKey, byte: BackupValue, mode: BackupWriteMode) -> DeviceStatus {
        assert!(self.held);
        assert_eq!(mode, BackupWriteMode::Immediate);
        self.retained[usize::from(key.0)] = byte.0;
        self.writes.push((key, byte, DeviceStatus(0)));
        DeviceStatus(0)
    }
    fn store_request_status(&mut self, _: RequestStatus) { assert!(!self.held); }
    fn report_failure(&mut self, status: RequestStatus) {
        assert!(!self.held);
        assert_eq!(status, RequestStatus::Failed);
        self.failures += 1;
    }
}
impl BackupDriver for RetainedDriver {
    fn refresh_custom(&mut self, _: &[u8; CUSTOM_BYTES]) { panic!("ordinary body setting touched custom record") }
}

pub(crate) type Storage<'a> = SettingsStorage<'a, SharedBacking<'a, RetainedDriver>>;
pub(crate) type Prepared<'a> = xm1_sector_save::mounted_application::PreparedMountedSettings<'a, RetainedDriver>;
pub(crate) struct Configuration;
impl SettingsConfiguration for Configuration {
    fn network_name_default(&self) -> NetworkNameDefaultByte { unreachable!() }
    fn startup_resave_policy(&self) -> StartupResavePolicy { StartupResavePolicy::Preserve }
    fn default_61df44(&self) -> ConfiguredDefault { unreachable!() }
    fn default_61d8a4(&self) -> ConfiguredDefault { unreachable!() }
    fn default_61d59c(&self) -> ConfiguredDefault { unreachable!() }
    fn default_61d618(&self) -> ConfiguredDefault { unreachable!() }
    fn default_61d5f0(&self) -> ConfiguredDefault { unreachable!() }
    fn default_61d65c(&self, _: DefaultProfile) -> ConfiguredDefault { unreachable!() }
}
fn sum(bytes: &[u8]) -> u8 { bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) }

pub(crate) fn backing_bytes(retained: Option<&str>) -> [u8; BACKING_BYTES] {
    let mut live = [0; BACKING_BYTES];
    if let Some(path) = retained {
        assert!(fs::metadata(path).unwrap().is_file());
        let bytes = fs::read(path).unwrap();
        assert_eq!(bytes.len(), HEADER_BYTES + BODY_BYTES);
        live[..bytes.len()].copy_from_slice(&bytes);
        assert_eq!(sum(&live[..HEADER_BYTES]), 0);
    } else {
        live[2..4].copy_from_slice(&100u16.to_le_bytes());
        live[4..15].fill(0x35);
        live[15] = sum(&live[..15]).wrapping_neg();
    }
    live
}
pub(crate) fn open<'a>(live: &'a mut [u8; BACKING_BYTES], shadow: &'a mut [u8; HEADER_BYTES], keys: &'a [BackupKey; HEADER_BYTES],
    banks: &'a mut [u8; BANK_WINDOW], previous: &'a mut [u8; PREVIOUS_WINDOW]) -> Storage<'a> {
    assert_eq!(&live[..HEADER_BYTES], shadow);
    open_storage(open_backing(live, shadow, keys), banks, previous)
}

pub(crate) fn open_backing<'a>(live: &'a mut [u8; BACKING_BYTES], shadow: &'a mut [u8; HEADER_BYTES],
    keys: &'a [BackupKey; HEADER_BYTES]) -> SharedBacking<'a, RetainedDriver> {
    let driver = RetainedDriver { retained: *shadow, held: false, writes: Vec::new(), refuse_next_write: false, failures: 0,
        requests: 0, refuse_request_at: None };
    SharedBacking::without_export_residue(live, shadow, keys, driver)
}

pub(crate) fn assert_retained_unwritten(backing: &SharedBacking<'_, RetainedDriver>, expected: &[u8; HEADER_BYTES]) {
    assert_eq!(backing.shadow(), expected);
    assert_eq!(&backing.driver().retained, expected);
    assert!(backing.driver().writes.is_empty());
    assert!(!backing.driver().held);
}
pub(crate) fn retained_requests(settings: &Storage<'_>) -> usize { settings.backend_ref().driver().requests }

pub(crate) fn adopt_storage<'a>(backing: SharedBacking<'a, RetainedDriver>, banks: &'a mut [u8; BANK_WINDOW],
    previous: &'a mut [u8; PREVIOUS_WINDOW]) -> Storage<'a> {
    SettingsStorage::adopt(banks, PreviousValues::adopt(previous), backing)
}
pub(crate) fn prepare<'a>(live: &'a mut [u8; BACKING_BYTES], shadow: &'a mut [u8; HEADER_BYTES], keys: &'a [BackupKey; HEADER_BYTES],
    banks: &'a mut [u8; BANK_WINDOW], previous: &'a mut [u8; PREVIOUS_WINDOW]) -> Prepared<'a> {
    assert_eq!(&live[..HEADER_BYTES], shadow);
    let settings = adopt_storage(open_backing(live, shadow, keys), banks, previous);
    Prepared::from_supplied(settings, &Configuration).unwrap()
}

pub(crate) fn open_storage<'a>(backing: SharedBacking<'a, RetainedDriver>, banks: &'a mut [u8; BANK_WINDOW],
    previous: &'a mut [u8; PREVIOUS_WINDOW]) -> Storage<'a> {
    let mut settings = adopt_storage(backing, banks, previous);
    let loaded = settings.initialize(&Configuration, |_| panic!("unexpected startup resave"));
    assert_eq!(loaded.requests, [storage::RequestOutcome::success(); 9]);
    assert!(!loaded.startup_resaved);
    settings
}

pub(crate) fn startup_controls() {
    use xm1_sector_save::mounted_application::StartupSource;
    struct Policy(StartupResavePolicy);
    impl SettingsConfiguration for Policy {
        fn network_name_default(&self) -> NetworkNameDefaultByte { Configuration.network_name_default() }
        fn startup_resave_policy(&self) -> StartupResavePolicy { self.0 }
        fn default_61df44(&self) -> ConfiguredDefault { Configuration.default_61df44() }
        fn default_61d8a4(&self) -> ConfiguredDefault { Configuration.default_61d8a4() }
        fn default_61d59c(&self) -> ConfiguredDefault { Configuration.default_61d59c() }
        fn default_61d618(&self) -> ConfiguredDefault { Configuration.default_61d618() }
        fn default_61d5f0(&self) -> ConfiguredDefault { Configuration.default_61d5f0() }
        fn default_61d65c(&self, profile: DefaultProfile) -> ConfiguredDefault { Configuration.default_61d65c(profile) }
    }
    let success = storage::RequestOutcome::success();
    let failed = storage::RequestOutcome { underlying: BackingStatus::Refused(DeviceStatus(-30)),
        mapped: RequestStatus::Failed, reported: true };
    for (policy, refuse_at) in core::iter::once((StartupResavePolicy::Preserve, None))
        .chain((1..=9).map(|index| (StartupResavePolicy::Preserve, Some(index))))
        .chain([None, Some(4), Some(10), Some(11)].map(|index| (StartupResavePolicy::Resave, index))) {
        let mut live = backing_bytes(None);
        let initial = live;
        let retained = live[..HEADER_BYTES].try_into().unwrap();
        let mut shadow = retained;
        let keys = core::array::from_fn(|index| BackupKey(index as u16));
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut backing = open_backing(&mut live, &mut shadow, &keys);
        backing.driver_mut().refuse_request_at = refuse_at;
        let outcome = Prepared::from_supplied(adopt_storage(backing, &mut banks, &mut previous), &Policy(policy));
        let (mut settings, report) = match outcome {
            Ok(prepared) => {
                assert_eq!(refuse_at, None);
                let report = prepared.report();
                (prepared.into_storage(), report)
            }
            Err(refused) => {
                assert!(refuse_at.is_some());
                (refused.storage, refused.report)
            }
        };
        assert_eq!(report.source, StartupSource::SuppliedBacking);
        let load = report.load.unwrap();
        for (index, request) in load.requests.into_iter().enumerate() {
            assert_eq!(request, if refuse_at == Some(index + 1) { failed } else { success });
        }
        assert_eq!(settings.backend_ref().driver().failures, usize::from(refuse_at.is_some()));
        assert_retained_unwritten(settings.backend_ref(), &retained);
        if policy == StartupResavePolicy::Preserve {
            assert!(!load.startup_resaved && report.resave.is_none());
            assert_eq!(retained_requests(&settings), 9);
            assert_eq!(settings.backend_ref().live(), &initial);
        } else {
            assert!(load.startup_resaved);
            let resave = report.resave.unwrap();
            assert_eq!(resave.property.assignment, PropertyWriteOutcome::Assigned);
            assert_eq!(resave.body_refreshed, Some(if refuse_at == Some(10) { failed } else { success }));
            assert_eq!(resave.body_written.unwrap().request, if refuse_at == Some(11) { failed } else { success });
            assert_eq!(retained_requests(&settings), 11);
            assert_eq!(read(&settings, value::PropertyId::new(0x49)), 3);
            assert_eq!(settings.backend_ref().live() == &initial, refuse_at == Some(11));
            assert_eq!(settings.refresh_active_body(), success);
            assert_eq!(read(&settings, value::PropertyId::new(0x49)), if refuse_at == Some(11) { 0 } else { 3 });
        }
    }
    println!("ordinary startup admission: nine independently refused reads, Preserve unchanged, Resave real refresh/assignment/write and partial effects");
}

pub(crate) const SIZE: value::PropertyId = value::PropertyId::new(0xf6);
pub(crate) const ASPECT: value::PropertyId = value::PropertyId::new(0xf9);
pub(crate) const QUALITY: value::PropertyId = value::PropertyId::new(0xfa);
pub(crate) const FILE_TYPE: value::PropertyId = value::PropertyId::new(0x1d);
const fn row(stored: u32, column1: u32, effective: u32) -> value::ConversionRow {
    value::ConversionRow { stored: value::ChoiceCode::new(stored), column1: value::ChoiceCode::new(column1), effective: value::ChoiceCode::new(effective) }
}
// Source-bound subset matching property_service's IMAGE SIZE, IMAGE QUALITY
// and capture output scenarios; all five ordinary quality rows.
static CONVERSIONS: &[(value::PropertyId, &[value::ConversionRow])] = &[
    // FRAME NO ordinals: token 0 / RENEW stores 1; token 1 / CONT stores 0.
    (FrameNumber::PROPERTY, &[row(1,0,0x7fff_fffe), row(0,1,0x7fff_fffe)]),
    (FILE_TYPE, &[row(0,0,0), row(1,1,1), row(2,2,2)]), (SIZE, &[row(0,0,0), row(2,2,2)]),
    (ASPECT, &[row(1,1,1), row(2,2,2), row(3,3,3)]),
    (QUALITY, &[row(0,0x7fff_fffe,1), row(1,0x7fff_fffe,0), row(2,0x7fff_fffe,1), row(3,0x7fff_fffe,0), row(4,0x7fff_fffe,1)]),
];
static PAIRS: &[(value::RowToken, value::ImageSizePair)] = &[
    (value::RowToken::new(1), value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(1) }),
    (value::RowToken::new(2), value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(2) }),
    (value::RowToken::new(11), value::ImageSizePair { size: value::SizeCode::new(2), aspect: value::AspectCode::new(3) }),
];
pub(crate) static TABLES: value::ValueTables = value::ValueTables::new(CONVERSIONS, PAIRS, Some(value::ImageSizeRule { size_property: SIZE, aspect_property: ASPECT }));
fn write(settings: &mut Storage<'_>, id: value::PropertyId, stored: u32) -> PersistedPropertyWriteResult {
    let report = property::write_persisted_property(settings, &Configuration, property::PropertyId::decode(u32::from(id.get())).unwrap(),
        WriteValue::Value(ValueBits::new(stored)), SettingsBank::Active, ProfileSelection::Current);
    assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
    assert_eq!(report.property.mirror, None);
    assert_eq!(report.body_refreshed, Some(storage::RequestOutcome::success()));
    report
}
pub(crate) fn read(settings: &Storage<'_>, id: value::PropertyId) -> u32 {
    property::read_property(settings, &Configuration, property::PropertyId::decode(u32::from(id.get())).unwrap(),
        SettingsBank::Active, ReadMode::Live, ProfileSelection::Current).get()
}
struct Menu<'a, 'b> {
    settings: &'a mut Storage<'b>,
    writes: Vec<(value::PropertyId, u32, PersistedPropertyWriteResult)>,
    commit: Option<value::Commit>,
}
impl value::Settings for Menu<'_, '_> {
    fn write(&mut self, id: value::PropertyId, choice: value::ChoiceCode) {
        self.writes.push((id, choice.get(), write(self.settings, id, choice.get())));
    }
}
impl controller::ImageConfigurationPort for Menu<'_, '_> {
    fn value_effects(&mut self, commit: &value::Commit) { assert!(self.commit.replace(*commit).is_none()); }
}

pub(crate) fn frame_mode(settings: &Storage<'_>, expected: FrameNumber) -> FrameNumber {
    let mode = FrameNumber::from_settings(settings, &Configuration, &TABLES).unwrap();
    assert_eq!(mode, expected);
    assert_eq!(read(settings, FrameNumber::PROPERTY), match expected {
        FrameNumber::Continuous => 0, FrameNumber::Renew => 1,
    });
    mode
}
pub(crate) fn frame_application<'w, 'a, I: SectorIo>(worker: &'w mut SectorFileWorker<'a, I>, settings: &Storage<'_>) -> FrameNumberApplication<'w, 'a, I> {
    FrameNumberApplication::open(worker, settings, &Configuration, &TABLES).unwrap()
}
pub(crate) fn frame_open<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, settings: &mut Storage<'_>, policy: PickerPolicy) -> PickerOpen {
    let before = settings.backend().driver().requests;
    let mut effects = Vec::new();
    let result = application.open_picker(settings, &Configuration, &TABLES, policy, |effect| effects.push(effect)).unwrap();
    assert_eq!(settings.backend().driver().requests, before);
    if result == PickerOpen::Busy { assert!(effects.is_empty()); }
    result
}
pub(crate) fn frame_key<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, settings: &mut Storage<'_>, action: PickerAction, policy: PickerPolicy) -> PickerResult {
    let before = settings.backend().driver().requests;
    let mut effects = Vec::new();
    let result = application.picker_key(action, settings, &Configuration, &TABLES, policy, |effect| effects.push(effect)).unwrap();
    if !matches!(result.selection, Some(SelectionOutcome::Property { .. })) {
        assert_eq!(settings.backend().driver().requests, before);
    }
    if result.selection.is_some() {
        assert!(matches!(result.route, picker::Outcome::Result(picker::ActionResult(2))));
        assert!(effects.iter().any(|effect| matches!(effect, PickerEffect::Notification(_))));
        assert_eq!(result.highlighted, None);
    }
    if policy.busy { assert!(effects.is_empty()); }
    result
}
fn move_to<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, settings: &mut Storage<'_>, desired: FrameNumber) {
    let action = if desired == FrameNumber::Continuous { PickerAction::Up } else { PickerAction::Down };
    let result = frame_key(application, settings, action, PickerPolicy::READY);
    assert_eq!(result.selection, None);
    assert_eq!(result.highlighted, Some(desired));
}
pub(crate) fn cancel_frame_value<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, settings: &mut Storage<'_>) {
    let PickerOpen::Opened(initial) = frame_open(application, settings, PickerPolicy::READY) else { panic!("FRAME NO open") };
    move_to(application, settings, if initial == FrameNumber::Continuous { FrameNumber::Renew } else { FrameNumber::Continuous });
    assert_eq!(frame_key(application, settings, PickerAction::Back, PickerPolicy::READY).selection, Some(SelectionOutcome::Back));
    frame_mode(settings, initial);
}
pub(crate) fn assign_frame_value<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, settings: &mut Storage<'_>,
    token: u32, refused: bool, expected_queue: Option<FrameNumber>) {
    let expected = if token == 1 { FrameNumber::Continuous } else { FrameNumber::Renew };
    let PickerOpen::Opened(initial) = frame_open(application, settings, PickerPolicy::READY) else { panic!("FRAME NO open") };
    if initial != expected { move_to(application, settings, expected); }
    let before = settings.backend().driver().failures;
    settings.backend().driver_mut().refuse_next_write = refused;
    let Some(SelectionOutcome::Property { persistence: report, queued }) =
        frame_key(application, settings, PickerAction::Ok, PickerPolicy::READY).selection else { panic!("ordinary FRAME NO confirmation") };
    assert_eq!(queued, expected_queue);
    assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
    assert_eq!(report.property.mirror, None);
    assert_eq!(report.body_refreshed, Some(storage::RequestOutcome::success()));
    assert_eq!(report.body_written, Some(if refused {
        storage::BodyOutcome { request: storage::RequestOutcome {
            underlying: BackingStatus::Refused(DeviceStatus(-30)), mapped: RequestStatus::Failed, reported: true,
        }, synchronized: [None; HEADER_BYTES] }
    } else { storage::BodyOutcome::unchanged() }));
    assert_eq!(settings.backend().driver().failures, before + usize::from(refused));
    let mode = frame_mode(settings, expected);
    println!("FRAME NO ordinary token={token}, stored={}, projected={mode:?}; body refusal={refused}; queued={queued:?}", 1 - token);
}
pub(crate) fn change_one_setting(settings: &mut Storage<'_>) {
    for (id, stored) in [(SIZE, 0), (ASPECT, 1), (QUALITY, 1), (FILE_TYPE, 0)] {
        assert_eq!(write(settings, id, stored).body_written, Some(storage::BodyOutcome::unchanged()));
    }
    assert_capture(settings, 1);
    apply_image_size(settings, 2);
}

pub(crate) fn apply_image_size(settings: &mut Storage<'_>, token: u32) {
    assert!(matches!(token, 1 | 2));
    let mut menu = Menu { settings, writes: Vec::new(), commit: None };
    controller::consume_value(&TABLES, controller::ValuePost { property: SIZE, token: value::RowToken::new(token) }, &mut menu).unwrap();
    let observed: Vec<_> = menu.writes.iter().map(|&(id, stored, _)| (id, stored)).collect();
    assert!(menu.writes.iter().all(|(_, _, report)| report.body_written == Some(storage::BodyOutcome::unchanged())));
    assert_eq!(observed, [(SIZE, 0), (ASPECT, token)]);
    assert_eq!(menu.commit.unwrap().image_size, Some(value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(token) }));
    println!("ordinary IMAGE SIZE token={token}: two actual property assignments, body reload/admission success separately; retained image-configuration commit observed");
    assert_capture(settings, token);
}

struct Effective<'a, 'b>(&'a Storage<'b>);
impl capture::EffectiveSettings for Effective<'_, '_> {
    fn effective(&mut self, property: capture::OutputProperty) -> Option<capture::EffectiveCode> {
        let id = value::PropertyId::new(property.property_id());
        let stored = read(self.0, id);
        value::convert(TABLES.conversion(id)?, stored, value::ConversionMode::Stored, value::Column::Effective)
            .map(|code| capture::EffectiveCode(code.get()))
    }
}
#[derive(Default)]
struct OrdinaryMode(Vec<(capture::OutputProperty, capture::EffectiveCode)>);
impl capture::ModeAvailability for OrdinaryMode {
    fn available(&mut self, property: capture::OutputProperty, candidate: capture::EffectiveCode) -> bool {
        self.0.push((property, candidate)); true
    }
    fn preferred(&mut self, _: capture::OutputProperty) -> Option<capture::EffectiveCode> { unreachable!() }
}
fn tuple(size: u32, quality: u32, aspect: u32) -> capture::OutputTuple {
    capture::OutputTuple { size: capture::EffectiveCode(size), quality: capture::EffectiveCode(quality), aspect: capture::EffectiveCode(aspect) }
}
pub(crate) fn assert_capture(settings: &Storage<'_>, aspect: u32) {
    use capture::{EffectiveCode as Code, OutputProperty as Property};
    assert_eq!([read(settings,SIZE), read(settings,QUALITY), read(settings,ASPECT), read(settings,FILE_TYPE)], [0,1,aspect,0]);
    let mut input = capture::OutputInput { output: tuple(8,9,10), file_type: Code(11) };
    let mut mode = OrdinaryMode::default();
    capture::refresh_ordinary(&mut input, tuple(2,1,3), &mut Effective(settings), &mut mode).unwrap();
    assert_eq!(input, capture::OutputInput { output: tuple(0,0,aspect), file_type: Code(0) });
    assert_eq!(mode.0, [(Property::Aspect, Code(aspect)), (Property::Quality, Code(0)), (Property::FileType, Code(0)), (Property::Size, Code(0))]);
    let mut snapshot = tuple(20,21,22);
    capture::snapshot_output(|field| input.output.read(field), |field, code| snapshot.write(field, code));
    assert_eq!(snapshot, input.output);
    println!("committed settings consumer: stored aspect={aspect}, effective output={:?}, file-type={:?}", snapshot, input.file_type);
}

pub(crate) fn report_header(settings: &mut Storage<'_>, fields: &[(NumberField, NumberFieldOutcome)], expected: u16) {
    let backing = settings.backend();
    let mut attempts = Vec::new();
    for &(field, outcome) in fields {
        match outcome {
            NumberFieldOutcome::Accepted { synchronized } => {
                for observation in synchronized.into_iter().flatten() {
                    assert_eq!(observation.status, DeviceStatus(0));
                    attempts.push((observation.key, observation.value, observation.status));
                }
                println!("header field {field:?}: accepted; backup writes={}", synchronized.iter().flatten().count());
            }
            NumberFieldOutcome::Refused => {
                assert_eq!(field, NumberField::Directory(0));
                println!("header field {field:?}: refused without backup writes");
            }
        }
    }
    assert_eq!(backing.driver().writes, attempts);
    assert_eq!(backing.read_numbers(), storage::mirror::HeaderNumbers { directory: 100, file: expected });
    assert_eq!(&backing.live()[..HEADER_BYTES], backing.shadow());
    assert_eq!(backing.driver().retained, *backing.shadow());
    assert_eq!(sum(backing.shadow()), 0);
    assert!(!backing.driver().held);
    println!("accepted driver-retained header: directory=100 file={expected}; independent backup attempts={}", attempts.len());
}
pub(crate) fn retained_header<'s>(settings: &'s mut Storage<'_>) -> &'s [u8; HEADER_BYTES] {
    &settings.backend().driver().retained
}
pub(crate) fn retain(settings: &mut Storage<'_>, path: &str) {
    let backing = settings.backend();
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(&backing.driver().retained).unwrap();
    // SharedBacking's admitted body bytes are retained as a synthetic fixture
    // backing image, not a body-driver write or a copied settings bank.
    file.write_all(&backing.live()[HEADER_BYTES..HEADER_BYTES+BODY_BYTES]).unwrap();
}
