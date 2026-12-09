use super::{Frame, FailingVolume, Layout, PreparedFrame, Profile};
use super::save_fixture_support::Guarded;
use xm1_develop_save::still_output::{FinalizedJpeg, JpegPart, OutputError, OutputExtent};
use xm1_save_file_machine::machine::{SaveSessionError, WorkerCompletion};
use xm1_save_portable::{contract::RawStatus, session::SessionError};
use xm1_sector_save::{FrameNumber, NumberPair, NumberedSaveOwner, NumberingError, SectorSaveError,
    capture_save::{CaptureAdmission, CaptureAdmissionOwner, CaptureError, CaptureOutputLease, CapturePhase, CaptureTransaction, LeaseDisposition, ProducerCompletion, ProducerTicket, ordinary::OutputRequest},
    frame_number_delivery::{CaptureInspection, CaptureInspectionOutcome}};
use xm1_vendor_protocol::{filesystem_catalog::{Drive, MediaPath}, filesystem_format::SectorCount,
    filesystem_file_cpu::OpenMode,
    filesystem_mount::mount_fat16, filesystem_runtime::{HostVolume, SectorIo},
    filesystem_worker::{PlaybackDispatchOwner, SectorFileWorker}, media_parser::{MediaError, PlaybackReadError},
    playback_browse::{BrowseError, DcfObjectKey, Direction, PhotoReadOperation, PhotoSource}};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, mirror::{BackupKey, HEADER_BYTES}};
#[path = "capture_producer_fixture.rs"]
mod producer;
#[path = "mounted_session/settings.rs"]
pub(super) mod settings;

use producer::{Identity, KEY, PRIOR};

fn external_completion_control<'owner, 'lease, 'data>(admission: CaptureAdmission<'owner, Identity>, key: Identity)
    -> CaptureTransaction<'owner, 'lease, 'data, Identity> {
    let ticket = admission.producer_ticket();
    let mut transaction = CaptureTransaction::from_admitted(admission);
    transaction.primary_completed(ticket, &key, ProducerCompletion::Succeeded).unwrap();
    transaction.header_completed(ticket, &key, ProducerCompletion::Succeeded).unwrap();
    transaction
}

fn cancelled_admission<'a>(owner: &'a CaptureAdmissionOwner, key: Identity) -> ProducerTicket<'a> {
    let admission = owner.admit(key).unwrap();
    let ticket = admission.producer_ticket();
    let mut transaction = CaptureTransaction::from_admitted(admission);
    transaction.cancel().unwrap();
    ticket
}

fn controls<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, guarded: &Guarded<'_>) {
    let missing = OutputExtent { storage: None, bytes: 0 };
    let zero = OutputExtent { storage: Some(&[]), bytes: 0 };
    let too_long = OutputExtent { storage: guarded.extent(1).storage, bytes: u32::MAX };
    assert!(matches!(FinalizedJpeg::checked(missing, guarded.extent(1), guarded.extent(2)), Err(OutputError::Missing(JpegPart::Header))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), missing, guarded.extent(2)), Err(OutputError::Missing(JpegPart::Scan))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), guarded.extent(1), missing), Err(OutputError::Missing(JpegPart::Final))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), zero, guarded.extent(2)), Err(OutputError::Empty(JpegPart::Scan))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), guarded.extent(1), zero), Err(OutputError::Empty(JpegPart::Final))));
    assert!(matches!(FinalizedJpeg::checked(guarded.extent(0), too_long, guarded.extent(2)), Err(OutputError::OutsideBacking(JpegPart::Scan))));
    let mut profile = Profile::new(PRIOR);
    let mut owner = NumberedSaveOwner::new(worker, &mut profile, FrameNumber::Continuous);
    let mut context = PreparedFrame::new(false);
    let mut never_report = |_| panic!("unexpected control media report");
    let admissions = CaptureAdmissionOwner::new();
    let foreign_owner = CaptureAdmissionOwner::new();
    let foreign_admission = foreign_owner.admit(KEY).unwrap();
    let admission = admissions.admit(KEY).unwrap();
    let ticket = admission.producer_ticket();
    let mut offered = CaptureOutputLease::offer(ticket, KEY, guarded.descriptor());
    {
        let mut transaction = CaptureTransaction::from_admitted(admission);
        assert_eq!(transaction.primary_completed(foreign_admission.producer_ticket(), &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        assert_eq!(transaction.header_completed(ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
        for different in [Identity { frame: 12, ..KEY }, Identity { permission: 24, ..KEY }, Identity { operation: 30, ..KEY }] {
            assert_eq!(transaction.primary_completed(ticket, &different, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        }
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.primary_completed(ticket, &KEY, ProducerCompletion::Succeeded).unwrap();
        assert_eq!(transaction.primary_completed(ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
        assert_eq!(transaction.finalized(&mut offered), Err(CaptureError::WrongPhase));
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        assert_eq!(transaction.header_completed(ticket, &Identity { operation: 30, ..KEY }, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        transaction.header_completed(ticket, &KEY, ProducerCompletion::Succeeded).unwrap();
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.finalization_failed(ticket, &KEY).unwrap();
        assert_eq!(transaction.phase(), CapturePhase::Failed);
        assert_eq!(transaction.header_completed(ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
    }
    assert_eq!(offered.disposition(), LeaseDisposition::Offered);
    guarded.verify_returned(offered.handback().unwrap());
    assert!(matches!(offered.handback(), Err(CaptureError::LeaseUnavailable)));
    for primary_failure in [true, false] {
        let admission = admissions.admit(KEY).unwrap();
        let ticket = admission.producer_ticket();
        let mut transaction = CaptureTransaction::from_admitted(admission);
        transaction.primary_completed(ticket, &KEY, if primary_failure { ProducerCompletion::Failed } else { ProducerCompletion::Succeeded }).unwrap();
        if !primary_failure { transaction.header_completed(ticket, &KEY, ProducerCompletion::Failed).unwrap(); }
        assert_eq!(transaction.phase(), CapturePhase::Failed);
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        assert_eq!(transaction.header_completed(ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
    }
    let admission = admissions.admit(KEY).unwrap();
    let ticket = admission.producer_ticket();
    let mut wrong = CaptureOutputLease::offer(ticket, Identity { permission: 24, ..KEY }, guarded.descriptor());
    let mut late = CaptureOutputLease::offer(ticket, KEY, guarded.descriptor());
    {
        let mut transaction = external_completion_control(admission, KEY);
        assert_eq!(transaction.finalized(&mut wrong), Err(CaptureError::WrongIdentity));
        transaction.cancel().unwrap();
        assert_eq!(transaction.header_completed(ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongPhase));
        assert_eq!(transaction.finalized(&mut late), Err(CaptureError::WrongPhase));
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    guarded.verify_returned(wrong.handback().unwrap());
    guarded.verify_returned(late.handback().unwrap());
    let admission = admissions.admit(KEY).unwrap();
    let mut cancelled = CaptureOutputLease::offer(admission.producer_ticket(), KEY, guarded.descriptor());
    {
        let mut transaction = external_completion_control(admission, KEY);
        transaction.finalized(&mut cancelled).unwrap();
        transaction.cancel().unwrap();
        assert_eq!(transaction.cancel(), Err(CaptureError::WrongPhase));
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    assert_eq!(cancelled.disposition(), LeaseDisposition::Returnable);
    guarded.verify_returned(cancelled.handback().unwrap());
    assert!(matches!(cancelled.handback(), Err(CaptureError::LeaseUnavailable)));
    let old_ticket = cancelled_admission(&admissions, KEY);
    let admission = admissions.admit(KEY).unwrap();
    let ticket = admission.producer_ticket();
    let mut stale = CaptureOutputLease::offer(old_ticket, KEY, guarded.descriptor());
    let mut unused = CaptureOutputLease::offer(ticket, KEY, guarded.descriptor());
    {
        let mut transaction = CaptureTransaction::from_admitted(admission);
        assert_eq!(transaction.primary_completed(old_ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        assert_eq!(transaction.phase(), CapturePhase::Primary);
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.primary_completed(ticket, &KEY, ProducerCompletion::Succeeded).unwrap();
        assert_eq!(transaction.header_completed(old_ticket, &KEY, ProducerCompletion::Succeeded), Err(CaptureError::WrongIdentity));
        assert_eq!(transaction.phase(), CapturePhase::Header);
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.header_completed(ticket, &KEY, ProducerCompletion::Succeeded).unwrap();
        assert_eq!(transaction.finalization_failed(old_ticket, &KEY), Err(CaptureError::WrongIdentity));
        assert_eq!(transaction.finalized(&mut stale), Err(CaptureError::WrongIdentity));
        assert_eq!(transaction.phase(), CapturePhase::Finalization);
        assert!(matches!(transaction.save(&mut owner, &mut context, &mut never_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        transaction.finalized(&mut unused).unwrap();
        assert_eq!(transaction.phase(), CapturePhase::Ready);
    }
    assert_eq!(stale.disposition(), LeaseDisposition::Offered);
    guarded.verify_returned(stale.handback().unwrap());
    assert_eq!(unused.disposition(), LeaseDisposition::Returnable);
    guarded.verify_returned(unused.handback().unwrap());
    assert!(matches!(unused.handback(), Err(CaptureError::LeaseUnavailable)));
    println!("two-stage capture admission: cancelled prior generation with identical labels and foreign owner events denied; new generation finalizes, dropped unsubmitted Ready lease returned once");
    assert!(context.completed.is_none() && !context.advanced && context.one.is_none() && context.two.is_none());
    drop(owner);
    assert_eq!(profile.pair, PRIOR);
    assert!(profile.writes.is_empty());
    assert_eq!((profile.reads, profile.resets), (0, 0));
    println!("capture controls: mismatched operation/frame/permission, withheld header/finalization, failed primary/header/finalization, omitted/empty/oversized extents, late and cancelled completion; no number reservation or save, exact once return");
}

fn source<'a>(frame: &'a Frame, ffmpeg: &'a str) -> producer::Source<'a> {
    producer::Source { ffmpeg, rgb: frame.capture_rgb.as_ref().unwrap(), dimensions: frame.dimensions }
}

pub(super) fn run(image: &mut [u8], layout: Layout, frames: &[Frame], operation: &str, ffmpeg: &str) {
    let backing = SectorCount(u32::try_from(image.len()/512).unwrap());
    let drive = Drive::parse(b'A').unwrap();
    let admissions = CaptureAdmissionOwner::new();
    let issuer = PlaybackDispatchOwner::new();
    let mut live = settings::backing_bytes(None);
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let settings = settings::open(&mut live, &mut shadow, &keys, &mut banks, &mut previous);
    settings::frame_mode(&settings, FrameNumber::Continuous);
    if matches!(operation, "capture-short-write" | "capture-close-failed") {
        let fail_flush = operation == "capture-close-failed";
        let source_first = source(&frames[0], ffmpeg);
        let mut storage = producer::Storage::new(source_first);
        let sector = usize::from(layout.sector_bytes);
        let scan_start = producer::scan_start(&frames[0].bytes).unwrap();
        assert!(scan_start < sector && frames[0].bytes.len() > 2 * sector);
        let mut volume = FailingVolume { medium: HostVolume::adopt(image, layout.sector_bytes).unwrap(),
            first_data: &frames[0].bytes[..sector], fail_write: (!fail_flush).then_some(&frames[0].bytes[sector..2*sector]),
            seen_first: false, fail_flush, refused: false };
        let catalog = mount_fat16(&mut volume, backing, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        let mut application = settings::frame_application(&mut worker, &settings);
        let mut profile = Profile::new(PRIOR);
        let admission = admissions.admit(KEY).unwrap();
        let (mut lease, ids) = storage.reserve(&admission);
        let mut port = producer::Port::ready(source_first, KEY);
        let handle = {
            let mut transaction = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
            assert!(transaction.poll().unwrap() && transaction.poll().unwrap());
            assert_eq!(transaction.phase(), CapturePhase::Ready);
            let mut context = PreparedFrame::new(false);
            let joined = transaction.save_and_consume(&mut profile, &mut context, |_| panic!("unexpected media report"), RawStatus(2),
                CaptureInspection { issuer: &issuer, source: PhotoSource::Full, scratch: &mut [0; 64],
                    admit: |_| panic!("failed write or close must not start a reader"),
                    consume: |_: &[u8]| panic!("failed write or close must not stream") }).unwrap();
            assert_eq!(joined.inspection, CaptureInspectionOutcome::NotAttempted);
            let observation = joined.capture;
            assert!(observation.saved_path.is_none() && context.completed.is_none());
            assert_eq!(transaction.cancel(), Err(CaptureError::WrongPhase));
            if fail_flush {
                assert_eq!(observation.result, Ok(2));
                assert_eq!(observation.completion, Some(-3));
                assert!(!observation.registered && context.advanced);
                assert_eq!(observation.handle, None);
                assert_eq!(transaction.phase(), CapturePhase::Finished);
                None
            } else {
                assert_eq!(observation.result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
                assert!(matches!(observation.last_completion, Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == (sector - scan_start) as u32));
                assert!(observation.registered && observation.completion.is_none() && !context.advanced);
                assert_eq!(transaction.phase(), CapturePhase::Unresolved);
                Some(observation.handle.unwrap())
            }
        };
        port.verify_finalized();
        if handle.is_some() {
            assert_eq!(lease.disposition(), LeaseDisposition::Unresolved);
            assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
            assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
            assert_eq!(application.numbering_owner(&mut profile).select(), Err(NumberingError::OutstandingSave));
            let source_other = source(&frames[1], ffmpeg);
            let mut other_storage = producer::Storage::new(source_other);
            let other_key = Identity { operation: KEY.operation + 1, ..KEY };
            let admission = admissions.admit(other_key).unwrap();
            let (mut other, other_ids) = other_storage.reserve(&admission);
            let mut other_port = producer::Port::ready(source_other, other_key);
            {
                let mut transaction = application.begin_capture(admission, &mut other, &mut other_port, OutputRequest::External).unwrap();
                assert!(transaction.poll().unwrap() && transaction.poll().unwrap());
                assert_eq!(transaction.phase(), CapturePhase::Ready);
                let mut context = PreparedFrame::new(false);
                assert!(matches!(transaction.save_and_consume(&mut profile, &mut context, |_| panic!("unexpected media report"), RawStatus(2),
                    CaptureInspection { issuer: &issuer, source: PhotoSource::Full, scratch: &mut [0; 64],
                        admit: |_| panic!("outstanding save must not start a reader"),
                        consume: |_: &[u8]| panic!("outstanding save must not stream") }),
                    Err(CaptureError::Numbering(NumberingError::OutstandingSave))));
                assert!(context.completed.is_none() && !context.advanced);
            }
            other_port.verify_finalized();
            assert_eq!(other.disposition(), LeaseDisposition::Returnable);
            producer::verify_returned(&frames[1].bytes, other_ids, other.handback_ordinary().unwrap());
            drop((other, other_port));
            other_storage.verify_guards();
            assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
            println!("capture short write: {sector} bytes transferred, no reader attempted, unavailable Release keeps producer lease unresolved after transaction/facade destruction; repeated reclaim denied and handle still live; new unsubmitted lease returned separately");
        } else {
            assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
            producer::verify_returned(&frames[0].bytes, ids, lease.handback_ordinary().unwrap());
            assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
            drop((lease, port));
            storage.verify_guards();
            println!("capture close refusal: actual retired failed completion, no saved path or reader attempt, producer lease returned exactly once");
        }
        drop(application);
        assert!(worker.catalog().io().refused);
        if let Some(handle) = handle { assert_eq!(worker.stat(handle).unwrap().position, sector as u64); }
        assert_eq!(profile.pair, PRIOR);
        assert!(profile.writes.is_empty());
        return;
    }
    let mut volume = HostVolume::adopt(image, layout.sector_bytes).unwrap();
    let catalog = mount_fat16(&mut volume, backing, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    if operation == "capture-controls" {
        controls(&mut worker, &Guarded::new(&frames[0].bytes));
        let mut application = settings::frame_application(&mut worker, &settings);
        producer::controls(&mut application, source(&frames[0], ffmpeg), &frames[0].bytes);
        return;
    }
    let interrupted = operation == "capture-interrupted";
    let save_only = operation == "capture-save-only";
    let mut profile = Profile::new(PRIOR);
    let mut application = settings::frame_application(&mut worker, &settings);
    for (index, frame) in frames.iter().enumerate() {
        let input = source(frame, ffmpeg);
        let mut storage = producer::Storage::new(input);
        let key = Identity { operation: KEY.operation + index as u32, ..KEY };
        let admission = admissions.admit(key).unwrap();
        let (mut lease, ids) = storage.reserve(&admission);
        let mut port = producer::Port::ready(input, key);
        let expected = NumberPair { directory: 100, file: 4 + index as u16 };
        {
            let mut transaction = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
            assert_eq!(transaction.phase(), CapturePhase::Primary);
            let mut context = PreparedFrame::new(interrupted);
            let no_report = |_| panic!("unexpected media report");
            assert!(matches!(transaction.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
            assert!(transaction.poll().unwrap());
            assert_eq!(transaction.phase(), CapturePhase::Header);
            assert!(matches!(transaction.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
            assert!(transaction.poll().unwrap());
            assert_eq!(transaction.phase(), CapturePhase::Ready);
            assert_eq!(profile.pair.file, expected.file - 1);
            assert_eq!((profile.writes.len(), profile.reads), (index, index));
            let cancel_read = !interrupted && !save_only && index == 1;
            let mut scratch = [0xa5; 97];
            let reader = &mut scratch[7..84];
            let ptr = reader.as_ptr();
            let (mut at, mut read_ops) = (0, 0);
            let (observation, inspection) = if save_only {
                (transaction.save(&mut profile, &mut context, no_report, RawStatus(2)).unwrap(), None)
            } else {
                let joined = transaction.save_and_consume(&mut profile, &mut context, no_report, RawStatus(2),
                    CaptureInspection { issuer: &issuer, source: PhotoSource::Full, scratch: reader,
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
                (joined.capture, Some(joined.inspection))
            };
            assert_eq!(&scratch[..7], &[0xa5; 7]);
            assert_eq!(&scratch[84..], &[0xa5; 13]);
            assert_eq!(observation.selected.pair(), expected);
            assert_eq!(observation.result, Ok(0));
            assert_eq!(observation.completion, Some(0));
            assert!(!observation.registered && observation.handle.is_none());
            assert_eq!(observation.cancel_finished, interrupted);
            assert_eq!(context.completed, Some(!interrupted));
            if interrupted {
                assert!(observation.saved_path.is_none());
                assert!(matches!(observation.last_completion, Some(WorkerCompletion::Deleted(reply)) if reply.status == 0));
                assert_eq!(inspection, Some(CaptureInspectionOutcome::NotAttempted));
                assert_eq!((read_ops, at), (0, 0));
            } else {
                let path = observation.saved_path.unwrap();
                assert_eq!(path.as_str(), format!("A:/DCIM/100_FUJI/DSCF{:04}.JPG", expected.file));
                assert!(matches!(observation.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
                if save_only {
                    assert_eq!((inspection, read_ops, at), (None, 0, 0));
                    println!("ordinary capture save-only closed path {} without inspection", path.as_str());
                } else if cancel_read {
                    assert_eq!(inspection, Some(CaptureInspectionOutcome::Inspected(Err(
                        BrowseError::Media(MediaError::Playback(PlaybackReadError::Cancelled))))));
                    assert!(read_ops > 0);
                    assert_eq!(at, 0);
                    println!("ordinary capture saved path {} preserved after reader cancellation", path.as_str());
                } else {
                    let Some(CaptureInspectionOutcome::Inspected(Ok(photo))) = inspection else {
                        panic!("closed ordinary capture must be inspected");
                    };
                    assert_eq!(photo.entry.name, frame.name);
                    assert_eq!((photo.information.image_width, photo.information.image_height), frame.dimensions);
                    assert_eq!((photo.bytes as usize, at), (frame.bytes.len(), frame.bytes.len()));
                    assert!(read_ops > 0);
                    println!("ordinary capture same-mount exact path {} bytes={at} dimensions={:?}", path.as_str(), frame.dimensions);
                }
            }
            assert_eq!(transaction.phase(), CapturePhase::Finished);
            assert!(matches!(transaction.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        // The ordinary producer's actual closed path, not the reader outcome,
        // seeds the same application's next PLAY visit.
        let mut play = application.photo_playback().unwrap();
        let landed = if interrupted { 3 } else { expected.file };
        assert_eq!(play.current().unwrap().unwrap().key, DcfObjectKey::new(100, landed).unwrap());
        if index == 0 && !interrupted {
            assert_eq!(play.step(Direction::Previous).unwrap().unwrap().key, DcfObjectKey::new(100, 3).unwrap());
            drop(play);
            let mut reentered = application.photo_playback().unwrap();
            assert_eq!(reentered.current().unwrap().unwrap().key, DcfObjectKey::new(100, 3).unwrap());
            println!("ordinary DCF PLAY: real close seeded 100-0004, no-shot re-entry preserved prior navigation to 100-0003");
        } else {
            println!("ordinary DCF PLAY: {} retained 100-{landed:04}", if interrupted {"interrupted save"} else if save_only {"save-only close"} else {"successful close with reader cancellation"});
        }
        port.verify_finalized();
        assert_eq!(profile.pair, expected);
        assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
        producer::verify_returned(&frame.bytes, ids, lease.handback_ordinary().unwrap());
        assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
        drop((lease, port));
        storage.verify_guards();
        println!("ordinary capture operation {}: matched primary and header output, explicit finalized scatter, retired {} and once-only producer handback", key.operation, if interrupted { "interrupted delete" } else { "numbered close" });
    }
    drop(application);
    assert_eq!(profile.writes.len(), frames.len());
    assert_eq!(profile.reads, frames.len());
    assert_eq!(profile.pair.file, 3 + frames.len() as u16);
    for index in 0..frames.len() {
        let path = MediaPath::parse(&format!("A:/DCIM/100_FUJI/DSCF{:04}.JPG", 4 + index)).unwrap();
        assert_eq!(worker.catalog().resolve(&path).is_ok(), !interrupted);
    }
    if !interrupted {
        let path = MediaPath::parse(&format!("A:/DCIM/100_FUJI/DSCF{:04}.JPG", 3 + frames.len())).unwrap();
        let (catalog, files) = worker.file_context();
        let entry = catalog.resolve(&path).unwrap();
        let readers: Vec<_> = (0..16).map(|_| files.open(catalog.io(), entry, OpenMode::Read).unwrap()).collect();
        for reader in readers { files.close(catalog.io(), reader).unwrap(); }
    }
}
