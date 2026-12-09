extern crate std;

use super::*;
use self::std::{vec, vec::Vec};
use core::num::NonZeroU16;
use xm1_settings_storage_core::mirror::*;
use xm1_vendor_protocol::{filesystem_catalog::CreateKind, filesystem_format::{Cluster, FormatClass, Geometry, Layout, MetadataStatus, SectorCount, VolumeDescriptor, WriteState}, filesystem_runtime::HostVolume};
use xm1_save_portable::{contract::*, ports::*};
use xm1_vendor_protocol::filesystem_file_cpu::OpenMode as FileOpenMode;

#[test]
fn ordinary_jpeg_dimensions_follow_effective_size_aspect_codes() {
    use xm1_power_lifecycle::capture_output_settings::{EffectiveCode as Code, OutputInput, OutputTuple};
    for (size, aspect, dimensions) in [
        (0, 1, (4896, 3264)), (0, 2, (4896, 2760)), (0, 3, (3264, 3264)),
        (1, 1, (3456, 2304)), (1, 2, (3456, 1944)), (1, 3, (2304, 2304)),
        (2, 1, (2496, 1664)), (2, 2, (2496, 1408)), (2, 3, (1664, 1664)),
    ] {
        for quality in [0, 1] {
            let input = OutputInput { output: OutputTuple { size: Code(size), quality: Code(quality), aspect: Code(aspect) }, file_type: Code(0) };
            let output = input.ordinary_jpeg().unwrap();
            assert_eq!(output.dimensions(), dimensions);
            assert_eq!(output.input(), input);
        }
    }
}

#[test]
fn ordinary_jpeg_refuses_non_jpeg_and_unknown_effective_values() {
    use xm1_power_lifecycle::capture_output_settings::{EffectiveCode as Code, OutputInput, OutputTuple, UnsupportedOutput};
    let base = OutputInput { output: OutputTuple { size: Code(0), quality: Code(0), aspect: Code(1) }, file_type: Code(0) };
    for file_type in [1, 2, 99, u32::MAX] {
        assert_eq!(OutputInput { file_type: Code(file_type), ..base }.ordinary_jpeg(), Err(UnsupportedOutput::FileType(Code(file_type))));
    }
    for size in [3, u32::MAX] {
        assert_eq!(OutputInput { output: OutputTuple { size: Code(size), ..base.output }, ..base }.ordinary_jpeg(), Err(UnsupportedOutput::Size(Code(size))));
    }
    for aspect in [0, 4, u32::MAX] {
        assert_eq!(OutputInput { output: OutputTuple { aspect: Code(aspect), ..base.output }, ..base }.ordinary_jpeg(), Err(UnsupportedOutput::Aspect(Code(aspect))));
    }
    for quality in [2, u32::MAX] {
        assert_eq!(OutputInput { output: OutputTuple { quality: Code(quality), ..base.output }, ..base }.ordinary_jpeg(), Err(UnsupportedOutput::Quality(Code(quality))));
    }
}

const KEYS: [BackupKey; HEADER_BYTES] = [BackupKey(41), BackupKey(23), BackupKey(52), BackupKey(11), BackupKey(30), BackupKey(9), BackupKey(28), BackupKey(18), BackupKey(62), BackupKey(29), BackupKey(14), BackupKey(19), BackupKey(42), BackupKey(22), BackupKey(81), BackupKey(4)];

#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Acquire,
    Release,
    Diagnostic(BackupDiagnostic),
    Write(BackupKey, BackupValue, DeviceStatus),
}

struct Driver {
    retained: [u8; HEADER_BYTES],
    effects: Vec<Effect>,
    fail: Option<BackupKey>,
    outside_task: bool,
}
impl Driver {
    fn new(retained: [u8; HEADER_BYTES]) -> Self {
        Self { retained, effects: Vec::new(), fail: None, outside_task: false }
    }
}
impl HeaderBackupDriver for Driver {
    type Task = ();
    fn task(&mut self) -> Option<()> { (!self.outside_task).then_some(()) }
    fn acquire(&mut self, _: &(), _: BackupSemaphore) { self.effects.push(Effect::Acquire); }
    fn release(&mut self, _: &(), _: BackupSemaphore) { self.effects.push(Effect::Release); }
    fn diagnostic(&mut self, diagnostic: BackupDiagnostic) { self.effects.push(Effect::Diagnostic(diagnostic)); }
    fn admit(&mut self, _: RequestDirection) -> Result<(), DeviceStatus> { panic!("not a backing request") }
    fn write_backup(&mut self, key: BackupKey, value: BackupValue, _: BackupWriteMode) -> DeviceStatus {
        let status = if self.fail == Some(key) { DeviceStatus(-63) } else {
            let index = KEYS.iter().position(|&candidate| candidate == key).unwrap();
            self.retained[index] = value.0;
            DeviceStatus(0)
        };
        self.effects.push(Effect::Write(key, value, status));
        status
    }
    fn store_request_status(&mut self, _: RequestStatus) { panic!("not a backing request") }
    fn report_failure(&mut self, _: RequestStatus) { panic!("not a backing request") }
}

fn header(directory: u16, file: u16) -> [u8; HEADER_BYTES] {
    let mut bytes = [0x37; HEADER_BYTES];
    bytes[..2].copy_from_slice(&file.to_le_bytes());
    bytes[2..4].copy_from_slice(&directory.to_le_bytes());
    bytes[15] = bytes[..15].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)).wrapping_neg();
    bytes
}
fn live_from(header: [u8; HEADER_BYTES]) -> [u8; BACKING_BYTES] {
    let mut live = [0xa5; BACKING_BYTES];
    live[..HEADER_BYTES].copy_from_slice(&header);
    live
}
fn drive(byte: u8) -> Drive { Drive::parse(byte).unwrap() }
fn accepted(outcome: NumberFieldOutcome) -> [Option<DriverObservation>; HEADER_BYTES] {
    let NumberFieldOutcome::Accepted { synchronized } = outcome else { panic!("refused") };
    synchronized
}
fn observe(index: usize, value: u8, status: i32) -> Option<DriverObservation> {
    Some(DriverObservation { position: HeaderPosition::new(index as u8).unwrap(), key: KEYS[index], value: BackupValue(value), status: DeviceStatus(status) })
}

#[test]
fn reads_normalized_live_halfwords_without_writing_shadow() {
    for (directory, file, expected) in [
        (100, 0, Pair { directory: 100, file: 0 }),
        (999, 9999, Pair { directory: 999, file: 9999 }),
        (384, 3847, Pair { directory: 384, file: 3847 }),
        (99, 5, Pair { directory: 100, file: 5 }),
        (1000, 10000, Pair { directory: 100, file: 0 }),
        (0, u16::MAX, Pair { directory: 100, file: 0 }),
        (u16::MAX, 10, Pair { directory: 100, file: 10 }),
    ] {
        let raw = header(directory, file);
        let mut live = live_from(raw);
        let mut shadow = header(702, 7241);
        let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, Driver::new(header(702, 7241)));
        let mut profile = HeaderNumberProfile::new(&mut backing, |_, _| panic!("read changed the profile"));
        assert_eq!(profile.read(drive(b'A')), expected);
        assert_eq!(profile.read(drive(b'B')), expected);
        assert_eq!(backing.live()[..HEADER_BYTES], raw);
        assert_eq!(*backing.shadow(), header(702, 7241));
        assert!(backing.driver().effects.is_empty());
    }
}

#[test]
fn ordinary_write_and_renew_reset_have_independent_field_lock_and_sync_order() {
    let first = header(100, 17);
    let middle = header(357, 17);
    let last = header(357, 3142);
    let mut live = live_from(first);
    let mut shadow = first;
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, Driver::new(first));
    let mut observations = Vec::new();
    {
        let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| observations.push((field, outcome)));
        profile.write(drive(b'A'), Pair { directory: 357, file: 3142 });
        assert_eq!(profile.read(drive(b'B')), Pair { directory: 357, file: 3142 });
    }
    assert_eq!(backing.driver().effects, [
        Effect::Acquire,
        Effect::Write(KEYS[2], BackupValue(middle[2]), DeviceStatus(0)),
        Effect::Write(KEYS[3], BackupValue(middle[3]), DeviceStatus(0)),
        Effect::Write(KEYS[15], BackupValue(middle[15]), DeviceStatus(0)),
        Effect::Release,
        Effect::Acquire,
        Effect::Write(KEYS[0], BackupValue(last[0]), DeviceStatus(0)),
        Effect::Write(KEYS[1], BackupValue(last[1]), DeviceStatus(0)),
        Effect::Write(KEYS[15], BackupValue(last[15]), DeviceStatus(0)),
        Effect::Release,
    ]);
    assert_eq!(observations.len(), 2);
    for (entry, field, changed, bytes) in [
        (observations[0], NumberField::Directory(357), [2, 3, 15], middle),
        (observations[1], NumberField::File(3142), [0, 1, 15], last),
    ] {
        assert_eq!(entry.0, field);
        let synchronized = accepted(entry.1);
        for index in 0..HEADER_BYTES {
            assert_eq!(synchronized[index], if changed.contains(&index) { observe(index, bytes[index], 0) } else { None });
        }
    }
    assert_eq!(*backing.live(), live_from(last));
    assert_eq!(*backing.shadow(), last);
    assert_eq!(backing.driver().retained, last);

    backing.driver_mut().effects.clear(); observations.clear();
    {
        let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| observations.push((field, outcome)));
        profile.reset();
        assert_eq!(profile.read(drive(b'A')), Pair { directory: 100, file: 0 });
    }
    let middle = header(100, 3142);
    let last = header(100, 0);
    assert_eq!(backing.driver().effects, [
        Effect::Acquire,
        Effect::Write(KEYS[2], BackupValue(middle[2]), DeviceStatus(0)),
        Effect::Write(KEYS[3], BackupValue(middle[3]), DeviceStatus(0)),
        Effect::Write(KEYS[15], BackupValue(middle[15]), DeviceStatus(0)),
        Effect::Release,
        Effect::Acquire,
        Effect::Write(KEYS[0], BackupValue(0), DeviceStatus(0)),
        Effect::Write(KEYS[1], BackupValue(0), DeviceStatus(0)),
        Effect::Write(KEYS[15], BackupValue(last[15]), DeviceStatus(0)),
        Effect::Release,
    ]);
    assert_eq!(observations[0].0, NumberField::Directory(100));
    assert_eq!(observations[1].0, NumberField::File(0));
    assert!(observations.iter().all(|(_, outcome)| outcome.accepted()));
    assert_eq!(*backing.live(), live_from(last));
    assert_eq!(backing.driver().retained, last);
}

#[test]
fn continuous_setting_on_empty_inventory_refuses_zero_directory_but_clears_file() {
    let layout = Layout::select(&VolumeDescriptor {
        sectors: SectorCount(32768), geometry: Geometry { cylinders: 32, heads: NonZeroU16::new(16).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Tables, write_state: WriteState(0), metadata_status: MetadataStatus(0), sector_bytes: 512, layout: None, next_free: Cluster(2), free_count: 0,
    }).unwrap();
    let mut image = vec![0; 32768 * 512];
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let drive = drive(b'A');
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    catalog.create(&MediaPath::root(drive), EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();

    let original = header(103, 3012);
    let mut live = live_from(original);
    let mut shadow = original;
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, Driver::new(original));
    let mut reports = Vec::new();
    {
        let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| reports.push((field, outcome)));
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Renew);
        owner.apply_mode(FrameNumber::Continuous).unwrap();
        assert_eq!(owner.select().unwrap().base(), "A:/DCIM/103_FUJI/DSCF3001");
    }
    assert_eq!(reports[0], (NumberField::Directory(0), NumberFieldOutcome::Refused));
    assert_eq!(reports[1].0, NumberField::File(0));
    assert!(reports[1].1.accepted());
    let last = header(103, 0);
    assert_eq!(backing.driver().effects, [Effect::Acquire,
        Effect::Write(KEYS[0], BackupValue(0), DeviceStatus(0)),
        Effect::Write(KEYS[1], BackupValue(0), DeviceStatus(0)),
        Effect::Write(KEYS[15], BackupValue(last[15]), DeviceStatus(0)), Effect::Release]);
    assert_eq!(*backing.live(), live_from(last));
    assert_eq!(backing.driver().retained, last);
}

#[test]
fn outside_task_reports_each_setter_and_failed_byte_is_not_durable() {
    let original = header(100, 17);
    for fail in [None, Some(KEYS[0])] {
        let mut live = live_from(original);
        let mut shadow = original;
        let mut driver = Driver::new(original);
        driver.outside_task = true;
        driver.fail = fail;
        let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, driver);
        let mut reports = Vec::new();
        {
            let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| reports.push((field, outcome)));
            profile.write(drive(b'A'), Pair { directory: 101, file: 1010 });
            assert_eq!(profile.read(drive(b'B')), Pair { directory: 101, file: 1010 });
        }
        let expected = header(101, 1010);
        let status = if fail.is_some() { -63 } else { 0 };
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].0, NumberField::Directory(101));
        assert_eq!(accepted(reports[0].1)[2], observe(2, expected[2], 0));
        assert_eq!(reports[1].0, NumberField::File(1010));
        assert_eq!(accepted(reports[1].1)[0], observe(0, expected[0], status));
        assert_eq!(backing.driver().effects, [
            Effect::Diagnostic(BackupDiagnostic::OutsideTask),
            Effect::Write(KEYS[2], BackupValue(101), DeviceStatus(0)),
            Effect::Write(KEYS[15], BackupValue(header(101, 17)[15]), DeviceStatus(0)),
            Effect::Diagnostic(BackupDiagnostic::OutsideTask),
            Effect::Write(KEYS[0], BackupValue(expected[0]), DeviceStatus(status)),
            Effect::Write(KEYS[1], BackupValue(expected[1]), DeviceStatus(0)),
            Effect::Write(KEYS[15], BackupValue(expected[15]), DeviceStatus(0)),
        ]);
        assert_eq!(*backing.shadow(), expected);
        let retained = backing.driver().retained;
        let mut expected_retained = expected;
        if fail.is_some() { expected_retained[0] = original[0]; }
        assert_eq!(retained, expected_retained);

        let mut fresh_live = live_from(retained);
        let mut fresh_shadow = retained;
        let mut fresh = SharedBacking::without_export_residue(&mut fresh_live, &mut fresh_shadow, &KEYS, Driver::new(retained));
        let mut reopened = HeaderNumberProfile::new(&mut fresh, |_, _| panic!("read wrote header"));
        let expected_file = if fail.is_some() { u16::from_le_bytes([original[0], expected[1]]) } else { 1010 };
        assert_eq!(reopened.read(drive(b'B')), Pair { directory: 101, file: expected_file });
    }
}

#[test]
fn renew_clears_file_even_when_accepted_directory_backup_write_fails() {
    let original = header(101, 1021);
    let mut live = live_from(original);
    let mut shadow = original;
    let mut driver = Driver::new(original);
    driver.fail = Some(KEYS[2]);
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, driver);
    let mut reports = Vec::new();
    HeaderNumberProfile::new(&mut backing, |field, outcome| reports.push((field, outcome))).reset();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].0, NumberField::Directory(100));
    assert_eq!(accepted(reports[0].1)[2], observe(2, 100, -63));
    assert_eq!(reports[1].0, NumberField::File(0));
    assert_eq!(accepted(reports[1].1)[0], observe(0, 0, 0));
    assert_eq!(accepted(reports[1].1)[1], observe(1, 0, 0));
    assert_eq!(*backing.shadow(), header(100, 0));
    let mut expected = header(100, 0);
    expected[2] = 101;
    assert_eq!(backing.driver().retained, expected);
}

#[derive(Default)]
struct AdmissionProbe { bypass: bool, attempts: usize }
impl Services for AdmissionProbe {
    fn admitted(&mut self, kind: SaveRequest) -> bool {
        assert!(self.bypass && kind == SaveRequest::Primary, "preflight must refuse before member admission");
        self.attempts += 1;
        true
    }
    fn advance(&mut self) { unreachable!() }
    fn initialize_status(&mut self) { assert!(self.bypass); }
    fn begin(&mut self) -> i32 { assert!(self.bypass); 0 }
    fn bypass_storage(&mut self) -> bool { self.bypass }
    fn storage_ready(&mut self) -> bool { unreachable!() }
    fn trace_end(&mut self, _: SaveRequest) { unreachable!() }
    fn complete(&mut self, completed: bool) -> i32 { assert!(self.bypass && completed); 0 }
}
impl FrameAccess for AdmissionProbe {
    fn frame_state(&mut self) -> FrameState { unreachable!() }
    fn subframe_command(&mut self) -> SubframeCommand { unreachable!() }
    fn extent_preset(&mut self) -> ExtentPreset { unreachable!() }
    fn extent_layout(&mut self) -> ExtentLayout { unreachable!() }
    fn write_save_mode(&mut self, _: DescriptorBank, _: SaveMode) { unreachable!() }
    fn clear_descriptor_word(&mut self, _: DescriptorBank) { unreachable!() }
}
impl SelectorService for AdmissionProbe {
    fn present(&mut self) -> bool { unreachable!() }
    fn save_dispatch(&mut self) -> SaveDispatch { unreachable!() }
    fn profile(&mut self) -> ServiceProfile { unreachable!() }
}
impl MetadataService for AdmissionProbe {
    fn prepare_metadata(&mut self, _: MetadataPass) { unreachable!() }
}
impl ExtentService for AdmissionProbe {
    fn set_extent_preset(&mut self, _: ExtentPreset) { unreachable!() }
    fn name_extent(&mut self, _: DescriptorBank) { unreachable!() }
    fn copy_extent_name(&mut self, _: DescriptorBank) { unreachable!() }
}
impl SessionContext for AdmissionProbe {
    fn sample_cached_state(&mut self) { unreachable!() }
    fn stage(&mut self, _: StagePoint) { unreachable!() }
    fn current_task(&mut self) -> Option<TaskId> { unreachable!() }
    fn set_save_task(&mut self, _: SaveTaskSlot, _: Option<TaskId>) { unreachable!() }
    fn interrupted(&mut self) -> bool { unreachable!() }
}

fn pair_layout() -> Layout {
    Layout::select(&VolumeDescriptor {
        sectors: SectorCount(32768), geometry: Geometry { cylinders: 32, heads: NonZeroU16::new(16).unwrap(), sectors_per_track: NonZeroU16::new(32).unwrap() },
        format: FormatClass::Tables, write_state: WriteState(0), metadata_status: MetadataStatus(0), sector_bytes: 512, layout: None, next_free: Cluster(2), free_count: 0,
    }).unwrap()
}

#[test]
fn prepared_pair_member_scatter_respects_file_cpu_total_byte_limit() {
    let max = u32::MAX as usize;
    assert!(valid_member_scatter([max].into_iter()));
    assert!(valid_member_scatter([max - 1, 1].into_iter()));
    assert!(!valid_member_scatter([max, 1].into_iter()));
    assert!(!valid_member_scatter([max / 2 + 1, max / 2 + 1].into_iter()));
    if let Ok(too_large) = usize::try_from(u64::from(u32::MAX) + 1) {
        assert!(!valid_member_scatter([too_large].into_iter()));
    }
}

#[test]
fn prepared_pair_invalid_second_member_refuses_before_primary_admission() {
    let layout = pair_layout();
    let mut image = vec![0; 32768 * 512];
    let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
    let drive = drive(b'A');
    let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
    catalog.create(&MediaPath::root(drive), EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let original = header(100, 0);
    let mut live = live_from(original);
    let mut shadow = original;
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, Driver::new(original));
    let mut reports = Vec::new();
    let valid: &[&[u8]] = &[b"new primary"];
    let excessive = [b"x".as_slice(); MAX_SCATTER_SEGMENTS + 1];
    let empty_tail: &[&[u8]] = &[b"valid first segment", b""];
    {
        let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| reports.push((field, outcome)));
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
        let before = owner.worker.catalog().io().bytes().to_vec();
        for (buffers, variant, error) in [
            (&[][..], StorageVariant::Direct, NumberingError::InvalidScatter),
            (excessive.as_slice(), StorageVariant::Direct, NumberingError::InvalidScatter),
            (empty_tail, StorageVariant::Direct, NumberingError::InvalidScatter),
            (valid, StorageVariant::KindThree, NumberingError::UnsupportedVariant),
        ] {
            let selected = owner.select().unwrap();
            assert_eq!(selected.base(), "A:/DCIM/100_FUJI/DSCF0001");
            let mut primary = AdmissionProbe::default();
            let mut raw = AdmissionProbe::default();
            let result = owner.save_prepared_pair(&selected,
                PreparedMember { buffers: valid, context: &mut primary, variant: StorageVariant::Direct, cached_status: RawStatus(2) },
                PreparedMember { buffers, context: &mut raw, variant, cached_status: RawStatus(2) },
                |_| panic!("static preflight did not submit"));
            assert!(matches!(result, Err(actual) if actual == error));
            assert_eq!((primary.attempts, raw.attempts), (0, 0));
            assert!(!owner.worker.has_outstanding_numbered_save());
            assert!(owner.worker.catalog().io().bytes() == before.as_slice(), "invalid member mutated the medium");
        }
        assert_eq!(owner.select().unwrap().base(), "A:/DCIM/100_FUJI/DSCF0001");
    }
    assert!(reports.is_empty());
    assert_eq!(backing.driver().retained, original);
    assert_eq!(*backing.live(), live_from(original));
    std::println!("paired static preflight: zero/excessive/empty-tail second scatter and unsupported variant refused with both admissions=0, full medium/header unchanged");
}

#[test]
fn prepared_pair_rechecks_late_numbered_group_and_folder_collisions() {
    for (occupied_path, alias_folder, expected, next_file) in [
        ("A:/DCIM/100_FUJI/DSCF0001.RAF", false, Some(NumberingError::Catalog(CatalogError::AlreadyExists)), Some(2)),
        ("A:/DCIM/100_FUJI/ALT_0001.JPG", false, Some(NumberingError::Catalog(CatalogError::AlreadyExists)), None),
        ("A:/DCIM/100_FUJI/SND_0001.WAV", false, Some(NumberingError::Catalog(CatalogError::AlreadyExists)), None),
        ("A:/DCIM/100ABCDE/ALT_0001.JPG", true, Some(NumberingError::AmbiguousInventory), None),
        ("A:/DCIM/100_FUJI/ALT_0002.JPG", false, None, None),
        ("A:/DCIM/100_FUJI/DSCF0002.RAF", false, None, Some(3)),
    ] {
        let layout = pair_layout();
        let mut image = vec![0; 32768 * 512];
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let drive = drive(b'A');
        let mut catalog = Catalog::new(&mut volume, layout, drive).unwrap();
        catalog.create(&MediaPath::root(drive), EntryName::parse("DCIM").unwrap(), CreateKind::Directory).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let original = header(100, 0);
        let mut live = live_from(original);
        let mut shadow = original;
        let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &KEYS, Driver::new(original));
        let mut reports = Vec::new();
        let occupied = MediaPath::parse(occupied_path).unwrap();
        let retained = b"independently created occupied member";
        {
            let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| reports.push((field, outcome)));
            let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
            let selected = owner.select().unwrap();
            assert_eq!(selected.base(), "A:/DCIM/100_FUJI/DSCF0001");
            if alias_folder {
                owner.worker.catalog().create(&MediaPath::dcim(drive), EntryName::parse("100ABCDE").unwrap(), CreateKind::Directory).unwrap();
            }
            let opened = owner.worker.create_exclusive(&occupied);
            assert_eq!(opened.status.unwrap().status.0, 0);
            let written = owner.worker.write(opened.value.unwrap(), retained);
            assert_eq!((written.status.unwrap().status.0, written.value), (0, retained.len() as u32));
            assert_eq!(owner.worker.close(opened.value.unwrap()).status.unwrap().status.0, 0);
            let before = owner.worker.catalog().io().bytes().to_vec();
            let mut primary = AdmissionProbe { bypass: expected.is_none(), ..Default::default() };
            let mut raw = AdmissionProbe::default();
            let result = owner.save_prepared_pair(&selected,
                PreparedMember { buffers: &[b"new primary"], context: &mut primary, variant: StorageVariant::Direct, cached_status: RawStatus(2) },
                PreparedMember { buffers: &[b"new raw"], context: &mut raw, variant: StorageVariant::Direct, cached_status: RawStatus(2) },
                |_| panic!("preflight or bypass did not submit"));
            if let Some(error) = expected {
                assert!(matches!(result, Err(actual) if actual == error));
                assert_eq!(primary.attempts, 0);
            } else {
                let outcome = result.unwrap();
                assert_eq!(outcome.state, PreparedPairState::Incomplete);
                assert!(outcome.primary.session.saved_path().is_none() && outcome.raw.is_none());
                assert_eq!(primary.attempts, 1);
            }
            assert_eq!(raw.attempts, 0);
            assert!(!owner.worker.has_outstanding_numbered_save());
            assert!(owner.worker.catalog().io().bytes() == before.as_slice(), "preflight or bypass mutated the medium");
            match next_file {
                Some(file) => assert_eq!(owner.select().unwrap().pair(), NumberPair { directory: 100, file }),
                None => assert_eq!(owner.select(), Err(NumberingError::AmbiguousInventory)),
            }
        }
        assert!(reports.is_empty());
        assert_eq!(backing.driver().retained, original);
        assert_eq!(*backing.live(), live_from(original));
        let (catalog, files) = worker.file_context();
        assert_eq!(catalog.resolve(&MediaPath::parse("A:/DCIM/100_FUJI/DSCF0001.JPG").unwrap()), Err(CatalogError::NotFound));
        let entry = catalog.resolve(&occupied).unwrap();
        let handle = files.open(catalog.io(), entry, FileOpenMode::Read).unwrap();
        let mut bytes = [0; 64];
        assert_eq!(files.read(catalog.io(), handle, &mut bytes), Ok(retained.len()));
        assert_eq!(&bytes[..retained.len()], retained);
        assert_eq!(files.close(catalog.io(), handle).unwrap().status, 0);
    }
    std::println!("paired stale group preflight: canonical RAF, alternate JPG/WAV and same-number folder refused; different number reaches actual Primary bypass; original bytes/header unchanged");
}
