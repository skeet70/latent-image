use xm1_sector_save::{FrameNumber, HeaderNumberProfile, NumberPair, NumberedSaveOwner};
use xm1_settings_storage_core::mirror::{DeviceStatus, NumberField, NumberFieldOutcome};
use xm1_vendor_protocol::filesystem_catalog::{Drive, MediaPath};
use xm1_vendor_protocol::filesystem_format::SectorCount;
use xm1_vendor_protocol::filesystem_mount::mount_fat16;
use xm1_vendor_protocol::filesystem_runtime::HostVolume;
use xm1_vendor_protocol::filesystem_worker::SectorFileWorker;
use crate::profile_fixture_support::{checked_header, with_retained_header, write_header};
use crate::save_fixture_support::save_one;

pub(crate) fn exercise(mode: &str, image: &mut [u8], retained_input: &str, retained_output: &str, jpeg: &[u8]) {
    with_retained_header(retained_input, mode == "profile-failure", |backing, initial| {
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
            let mut profile = HeaderNumberProfile::new(backing, |field, outcome| observations.push((field, outcome)));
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
        assert_eq!(failures, usize::from(mode == "profile-failure"));
        let retained = checked_header(backing, &initial, NumberPair { directory: 100, file: expected }, mode == "profile-failure");
        write_header(retained_output, &retained);
        println!("{mode}: selected {} after {} observed field operations; failed backup bytes={failures}, retained equals shadow={}", selected.as_str(), fields.len(), &retained == backing.shadow());
    });
}
