use super::*;
use xm1_sector_save::{NumberPair, capture_save::ordinary::{OutputRequest, cpu_jpeg::{CaptureMetadata, RecordedMetadata, CpuJpegProducer, Rgb8}},
    frame_number_delivery::FrameNumberApplication};
use xm1_vendor_protocol::media_parser::{ExifExposure, ExifRational};

fn recorded(file: u16) -> (&'static str, ExifExposure) {
    match file {
        8 => ("2024:02:29 12:34:56", ExifExposure {
            exposure_time: Some(ExifRational { numerator: 2, denominator: 250 }),
            f_number: Some(ExifRational { numerator: 28, denominator: 10 }), iso: Some(200),
        }),
        9 => ("2025:03:01 01:02:03", ExifExposure {
            exposure_time: Some(ExifRational { numerator: 1, denominator: 500 }),
            f_number: Some(ExifRational { numerator: 56, denominator: 10 }), iso: Some(800),
        }),
        _ => panic!("CPU record"),
    }
}

fn metadata(file: u16) -> CaptureMetadata {
    let (date, exposure) = recorded(file);
    CaptureMetadata::Recorded(RecordedMetadata::checked(date, 1, exposure).unwrap())
}

const PRIMARY_BYTES: usize = 512 * 1024;
const HEADER_BYTES: usize = 4096;

pub(crate) fn refuse_external<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, source: Rgb8<'_>) {
    let owner = CaptureAdmissionOwner::new();
    let admission = owner.admit(producer::KEY).unwrap();
    let mut storage = producer::Storage::capacities(PRIMARY_BYTES, HEADER_BYTES);
    let (mut lease, ids) = storage.reserve(&admission);
    let mut port = CpuJpegProducer::new(producer::KEY, source, CaptureMetadata::NoMetadata);
    assert!(matches!(application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External),
        Err(CaptureError::SubmissionRefused)));
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    ids.verify_unproduced(lease.handback_ordinary().unwrap());
    drop((lease, port));
    storage.verify_guards();
}

pub(crate) fn controls<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>(
    app: &mut MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P>, source: Rgb8<'_>,
) {
    let owner = CaptureAdmissionOwner::new();
    let before = *app.settings().backend_ref().live();
    let retained = *app.settings().backend_ref().shadow();
    let mut foreign = producer::KEY;
    foreign.operation += 1;
    let tiny = Rgb8::checked(&[21, 42, 63], 1, 1).unwrap();
    for (identity, source) in [(foreign, source), (producer::KEY, tiny)] {
        let admission = owner.admit(producer::KEY).unwrap();
        let mut storage = producer::Storage::capacities(PRIMARY_BYTES, HEADER_BYTES);
        let (mut lease, ids) = storage.reserve(&admission);
        let mut port = CpuJpegProducer::new(identity, source, CaptureMetadata::NoMetadata);
        assert!(matches!(app.with_capture(admission, &mut lease, &mut port,
            |_, _| panic!("refusal must not publish profile"), |_| -> () { panic!("refused CPU producer") }),
            Err(CaptureError::SubmissionRefused)));
        assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
        ids.verify_unproduced(lease.handback_ordinary().unwrap());
        drop((lease, port));
        storage.verify_guards();
    }
    let issuer = PlaybackDispatchOwner::new();
    for (primary_bytes, header_bytes, primary_succeeds) in [(32, HEADER_BYTES, false), (PRIMARY_BYTES, 32, true)] {
        let admission = owner.admit(producer::KEY).unwrap();
        let mut storage = producer::Storage::capacities(primary_bytes, header_bytes);
        let (mut lease, ids) = storage.reserve(&admission);
        let mut port = CpuJpegProducer::new(producer::KEY, source, metadata(8));
        let mut context = PreparedFrame::new(false);
        app.with_capture(admission, &mut lease, &mut port, |_, _| panic!("failed codec must not update profile"), |capture| {
            assert_eq!(capture.phase(), CapturePhase::Primary);
            if primary_succeeds {
                assert!(capture.poll().unwrap());
                assert_eq!(capture.phase(), CapturePhase::Header);
            }
            assert_eq!(capture.poll(), Err(CaptureError::ProducerFailed));
            assert_eq!(capture.phase(), CapturePhase::Failed);
            assert!(matches!(capture.save_and_consume(&mut context, |_| panic!("no media"), RawStatus(2),
                forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
        }).unwrap();
        assert_eq!(context.admission_attempts, 0);
        assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
        let returned = lease.handback_ordinary().unwrap();
        let produced = returned.primary().map(<[u8]>::len);
        assert_eq!(produced.is_some(), primary_succeeds);
        assert!(returned.header().is_none() && returned.finalized().is_none());
        let (primary, header) = ids.slots(returned);
        assert!(header.iter().all(|&byte| byte == 0xa5));
        assert!(primary.starts_with(&[0xff, 0xd8]));
        if let Some(length) = produced {
            assert!(primary[length..].iter().all(|&byte| byte == 0xa5));
        }
        drop((lease, port));
        storage.verify_guards();
        assert_eq!(app.settings().backend_ref().live(), &before);
        assert_eq!(app.settings().backend_ref().shadow(), &retained);
    }
    for pending in [false, true] {
        let admission = owner.admit(producer::KEY).unwrap();
        let mut storage = producer::Storage::capacities(PRIMARY_BYTES, HEADER_BYTES);
        let (mut lease, ids) = storage.reserve(&admission);
        let mut port = CpuJpegProducer::new(producer::KEY, source, CaptureMetadata::NoMetadata);
        let mut context = PreparedFrame::new(false);
        app.with_capture(admission, &mut lease, &mut port, |_, _| panic!("cancelled codec must not update profile"), |capture| {
            if !pending {
                assert!(capture.poll().unwrap() && capture.poll().unwrap());
                assert_eq!(capture.phase(), CapturePhase::Ready);
            }
            capture.cancel().unwrap();
            assert_eq!(capture.phase(), CapturePhase::Cancelled);
            if pending {
                assert_eq!(capture.poll(), Err(CaptureError::WrongPhase));
                assert_eq!(capture.poll(), Ok(false));
            }
            assert!(matches!(capture.save_and_consume(&mut context, |_| panic!("no media"), RawStatus(2),
                forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
        }).unwrap();
        assert_eq!(context.admission_attempts, 0);
        if pending {
            assert_eq!(lease.disposition(), LeaseDisposition::Unresolved);
            assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
            // No handback claim after cancellation before the receipt. This
            // fixture abandons the unresolved producer and its original slots.
            drop((lease, port));
        } else {
            assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
            let returned = lease.handback_ordinary().unwrap();
            let primary = returned.primary().unwrap();
            let header = returned.header().unwrap();
            let finalized = returned.finalized().unwrap();
            assert_eq!(finalized.byte_len() as usize, primary.len());
            assert_eq!(header, &primary[..producer::scan_start(primary).unwrap()]);
            let lengths = (primary.len(), header.len());
            let (primary, header) = ids.slots(returned);
            assert!(primary[lengths.0..].iter().chain(&header[lengths.1..]).all(|&byte| byte == 0xa5));
            drop((lease, port));
            storage.verify_guards();
        }
        assert_eq!(app.settings().backend_ref().live(), &before);
        assert_eq!(app.settings().backend_ref().shadow(), &retained);
    }
    println!("CPU JPEG refused external/mismatched identity or extent, bounded primary/header exhaustion, and ready/pending cancellation controls: no numbered save/profile mutation; guards and required logical handback checked");
}

pub(crate) fn save<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>(
    app: &mut MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P>, source: Rgb8<'_>, file: u16,
) -> Vec<u8> {
    let owner = CaptureAdmissionOwner::new();
    let admission = owner.admit(producer::KEY).unwrap();
    let mut storage = producer::Storage::capacities(PRIMARY_BYTES, HEADER_BYTES);
    let (mut lease, ids) = storage.reserve(&admission);
    let mut port = CpuJpegProducer::new(producer::KEY, source, metadata(file));
    let mut context = PreparedFrame::new(false);
    let mut reports = Vec::new();
    let mut streamed = Vec::new();
    let issuer = PlaybackDispatchOwner::new();
    let mut scratch = [0xa5; 4116];
    let reader = &mut scratch[7..4103];
    let ptr = reader.as_ptr();
    let joined = app.with_capture(admission, &mut lease, &mut port, |field, outcome| reports.push((field, outcome)), |capture| {
        assert_eq!(capture.phase(), CapturePhase::Primary);
        assert!(capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Header);
        assert!(capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Ready);
        let joined = capture.save_and_consume(&mut context, |_| panic!("unexpected media"), RawStatus(2), CaptureInspection {
            issuer: &issuer, source: PhotoSource::Full, scratch: reader, admit: |_| true,
            consume: |bytes: &[u8]| { assert_eq!(bytes.as_ptr(), ptr); streamed.extend_from_slice(bytes); },
        }).unwrap();
        assert_eq!(capture.phase(), CapturePhase::Finished);
        joined
    }).unwrap();
    let capture = joined.capture;
    let expected = format!("A:/DCIM/100_FUJI/DSCF{file:04}.JPG");
    assert_eq!(capture.selected.pair(), NumberPair { directory: 100, file });
    assert_eq!(capture.saved_path.as_ref().unwrap().as_str(), expected);
    assert_eq!(capture.result, Ok(0));
    assert_eq!(capture.completion, Some(0));
    assert!(matches!(capture.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
    assert!(!capture.registered && capture.handle.is_none() && !capture.cancel_finished);
    let CaptureInspectionOutcome::Inspected(Ok(photo)) = joined.inspection else { panic!("actual closed CPU JPEG read"); };
    let name = expected.rsplit_once('/').unwrap().1;
    assert_eq!(photo.entry.name, EntryName::parse(name).unwrap());
    assert_eq!((photo.information.image_width, photo.information.image_height), (1664, 1664));
    let (date, exposure) = recorded(file);
    assert_eq!(photo.information.orientation, 1);
    assert_eq!(photo.information.exif_dates.original.unwrap().as_str(), date);
    assert_eq!(photo.information.exif_dates.modified, None);
    assert_eq!(photo.information.exif_dates.digitized, None);
    assert_eq!(photo.information.exif_exposure, exposure);
    assert_eq!(photo.bytes as usize, streamed.len());
    assert!(streamed.len() > 512);
    assert_eq!(context.completed, Some(true));
    assert_eq!(&scratch[..7], &[0xa5; 7]);
    assert_eq!(&scratch[4103..], &[0xa5; 13]);
    assert_eq!(reports.iter().map(|&(field, _)| field).collect::<Vec<_>>(), [NumberField::Directory(100), NumberField::File(file)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    assert_eq!(app.profile_pair(), NumberPair { directory: 100, file });
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    producer::verify_returned(&streamed, ids, lease.handback_ordinary().unwrap());
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    drop((lease, port));
    storage.verify_guards();
    println!("mounted CPU JPEG exact closed path {expected}: {} bytes, actual selected reader SOF 1664x1664 and original bounded finalized extents match", streamed.len());
    streamed
}
