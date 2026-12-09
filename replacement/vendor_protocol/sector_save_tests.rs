extern crate std;

use super::*;
use self::std::{vec, vec::Vec};
use core::num::NonZeroU16;
use xm1_settings_storage_core::mirror::*;
use xm1_vendor_protocol::{filesystem_catalog::CreateKind, filesystem_format::{Cluster, FormatClass, Geometry, Layout, MetadataStatus, SectorCount, VolumeDescriptor, WriteState}, filesystem_runtime::HostVolume};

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
