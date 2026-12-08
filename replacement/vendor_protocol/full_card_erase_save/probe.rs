use std::{fs, io::Write};
use xm1_develop_save::SaveRequest;
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::SessionError};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, NumberPair, NumberProfile, NumberedSaveOwner, NumberingError, SectorSaveError};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, NumberField, HEADER_BYTES}};
use xm1_vendor_protocol::{
    filesystem_catalog::{CatalogError, Drive, EntryName, MediaPath},
    filesystem_format::SectorCount,
    filesystem_mount::mount_fat16,
    filesystem_runtime::{HostVolume, SectorIo},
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

fn run<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, settings: &mut settings::Storage<'_>, bytes: &[u8], confirm: bool) {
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
    assert_eq!(args.len(), 6);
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
    {
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, accessible, drive()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        run(&mut worker, &mut settings, &jpeg, confirm);
    }
    // Snapshot the medium after the terminal operation without close/delete/retry.
    write_new(&args[4], &image);
    write_new(&args[5], settings::retained_header(&mut settings));
}
