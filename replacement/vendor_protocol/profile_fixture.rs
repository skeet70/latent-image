use std::{fs, io::Write};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, NumberPair, NumberedSaveOwner};
use xm1_settings_storage_core::mirror::{BackupDiagnostic, BackupKey, BackupSemaphore, BackupValue, BackupWriteMode,
    DeviceStatus, HeaderBackupDriver, NumberField, NumberFieldOutcome, RequestDirection, RequestStatus,
    SharedBacking, BACKING_BYTES, HEADER_BYTES};
use xm1_vendor_protocol::filesystem_catalog::{Drive, MediaPath};
use xm1_vendor_protocol::filesystem_format::SectorCount;
use xm1_vendor_protocol::filesystem_mount::mount_fat16;
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::filesystem_worker::SectorFileWorker;
use crate::save_fixture_support::save_one;

struct RetainedDriver {
    bytes: [u8; HEADER_BYTES],
    fail: Option<BackupKey>,
    held: bool,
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
    fn diagnostic(&mut self, _: BackupDiagnostic) { unreachable!() }
    fn admit(&mut self, _: RequestDirection) -> Result<(), DeviceStatus> { Ok(()) }
    fn write_backup(&mut self, key: BackupKey, value: BackupValue, mode: BackupWriteMode) -> DeviceStatus {
        assert!(self.held);
        assert_eq!(mode, BackupWriteMode::Immediate);
        if self.fail == Some(key) { return DeviceStatus(-17); }
        self.bytes[usize::from(key.0)] = value.0;
        DeviceStatus(0)
    }
    fn store_request_status(&mut self, _: RequestStatus) {}
    fn report_failure(&mut self, _: RequestStatus) {}
}

fn checksum(header: &[u8; HEADER_BYTES]) -> u8 { header.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) }
fn initial_header() -> [u8; HEADER_BYTES] {
    let mut header = [0x5a; HEADER_BYTES];
    header[..2].copy_from_slice(&0u16.to_le_bytes());
    header[2..4].copy_from_slice(&100u16.to_le_bytes());
    header[HEADER_BYTES - 1] = 0;
    header[HEADER_BYTES - 1] = checksum(&header).wrapping_neg();
    header
}

pub(crate) fn exercise(mode: &str, image: &mut [u8], retained_input: &str, retained_output: &str, jpeg: &[u8]) {
    let initial = if retained_input == "-" {
        initial_header()
    } else {
        assert!(fs::metadata(retained_input).unwrap().is_file());
        let header: [u8; HEADER_BYTES] = fs::read(retained_input).unwrap().try_into().unwrap();
        assert_eq!(checksum(&header), 0);
        header
    };
    let mut live = [0u8; BACKING_BYTES];
    live[..HEADER_BYTES].copy_from_slice(&initial);
    let mut shadow = initial;
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let driver = RetainedDriver { bytes: initial, fail: (mode == "profile-failure").then_some(BackupKey(0)), held: false };
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &keys, driver);
    let mut observations = Vec::new();
    let expected = match mode {
        "profile-save" | "profile-failure" => 4,
        "profile-continue" => 5,
        "profile-renew" | "profile-empty-cont" => 1,
        _ => panic!("profile fixture mode"),
    };
    let drive = Drive::parse(if matches!(mode, "profile-save" | "profile-failure") { b'A' } else { b'B' }).unwrap();
    let accessible = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let mut volume = HostVolume::adopt(image, 512).unwrap();
    let catalog = mount_fat16(&mut volume, accessible, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let selected = {
        let mut profile = HeaderNumberProfile::new(&mut backing, |field, outcome| observations.push((field, outcome)));
        let mut owner = NumberedSaveOwner::new(&mut worker, &mut profile, FrameNumber::Continuous);
        match mode {
            "profile-renew" => owner.apply_mode(FrameNumber::Renew).unwrap(),
            "profile-empty-cont" => owner.apply_mode(FrameNumber::Continuous).unwrap(),
            _ => {}
        }
        let selected = save_one(&mut owner, jpeg, false);
        assert_eq!(selected.pair(), NumberPair { directory: 100, file: expected });
        selected
    };
    assert_eq!(worker.catalog().resolve(&MediaPath::parse(selected.as_str()).unwrap()).unwrap().size.0, jpeg.len() as u64);
    let fields: Vec<_> = observations.iter().map(|(field, _)| *field).collect();
    let mut expected_fields = match mode {
        "profile-renew" => vec![NumberField::Directory(100), NumberField::File(0)],
        "profile-empty-cont" => vec![NumberField::Directory(0), NumberField::File(0)],
        _ => Vec::new(),
    };
    expected_fields.extend([NumberField::Directory(100), NumberField::File(expected)]);
    assert_eq!(fields, expected_fields);
    let mut failures = 0;
    for (field, outcome) in &observations {
        match outcome {
            NumberFieldOutcome::Refused => assert!(mode == "profile-empty-cont" && *field == NumberField::Directory(0)),
            NumberFieldOutcome::Accepted { synchronized } => failures += synchronized.iter().flatten().filter(|entry| entry.status != DeviceStatus(0)).count(),
        }
    }
    if mode == "profile-empty-cont" { assert!(matches!(observations[0].1, NumberFieldOutcome::Refused)); }
    assert_eq!(&backing.live()[..2], &expected.to_le_bytes());
    assert_eq!(&backing.live()[2..4], &100u16.to_le_bytes());
    assert_eq!(&backing.live()[4..HEADER_BYTES - 1], &initial[4..HEADER_BYTES - 1]);
    assert_eq!(checksum(backing.live()[..HEADER_BYTES].try_into().unwrap()), 0);
    assert_eq!(backing.shadow(), &backing.live()[..HEADER_BYTES]);
    assert!(!backing.driver().held);
    let retained = &backing.driver().bytes;
    if mode == "profile-failure" {
        assert_eq!(failures, 1);
        assert_eq!(&retained[..2], &initial[..2]);
        assert_ne!(retained, backing.shadow());
    } else {
        assert_eq!(failures, 0);
        assert_eq!(retained, backing.shadow());
    }
    fs::OpenOptions::new().write(true).create_new(true).open(retained_output).unwrap().write_all(retained).unwrap();
    println!("{mode}: selected {} after {} observed field operations; failed backup bytes={failures}, retained equals shadow={}", selected.as_str(), fields.len(), retained == backing.shadow());
}
