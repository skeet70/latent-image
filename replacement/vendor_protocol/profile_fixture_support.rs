use std::{fs, io::Write};
use xm1_sector_save::NumberPair;
use xm1_settings_storage_core::mirror::{BackupDiagnostic, BackupKey, BackupSemaphore, BackupValue, BackupWriteMode,
    DeviceStatus, HeaderBackupDriver, RequestDirection, RequestStatus, SharedBacking, BACKING_BYTES, HEADER_BYTES};

pub(crate) struct RetainedDriver {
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

pub(crate) fn with_retained_header<R>(input: &str, fail_file_low_byte: bool,
    operation: impl FnOnce(&mut SharedBacking<'_, RetainedDriver>, [u8; HEADER_BYTES]) -> R) -> R {
    let initial = if input == "-" { initial_header() } else {
        assert!(fs::metadata(input).unwrap().is_file());
        let header: [u8; HEADER_BYTES] = fs::read(input).unwrap().try_into().unwrap();
        assert_eq!(checksum(&header), 0);
        header
    };
    let mut live = [0u8; BACKING_BYTES];
    live[..HEADER_BYTES].copy_from_slice(&initial);
    let mut shadow = initial;
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let driver = RetainedDriver { bytes: initial, fail: fail_file_low_byte.then_some(BackupKey(0)), held: false };
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &keys, driver);
    operation(&mut backing, initial)
}

/// Return the actual driver-retained bytes, not the shadow or the expected pair.
pub(crate) fn checked_header(backing: &SharedBacking<'_, RetainedDriver>, initial: &[u8; HEADER_BYTES],
    expected: NumberPair, failed_file_low_byte: bool) -> [u8; HEADER_BYTES] {
    assert_eq!(&backing.live()[..2], &expected.file.to_le_bytes());
    assert_eq!(&backing.live()[2..4], &expected.directory.to_le_bytes());
    assert_eq!(&backing.live()[4..HEADER_BYTES - 1], &initial[4..HEADER_BYTES - 1]);
    assert_eq!(checksum(backing.live()[..HEADER_BYTES].try_into().unwrap()), 0);
    assert_eq!(backing.shadow(), &backing.live()[..HEADER_BYTES]);
    assert!(!backing.driver().held);
    let retained = backing.driver().bytes;
    if failed_file_low_byte {
        assert_eq!(&retained[..2], &initial[..2]);
        assert_ne!(&retained, backing.shadow());
    } else {
        assert_eq!(&retained, backing.shadow());
    }
    retained
}

pub(crate) fn write_header(output: &str, retained: &[u8; HEADER_BYTES]) {
    fs::OpenOptions::new().write(true).create_new(true).open(output).unwrap().write_all(retained).unwrap();
}
