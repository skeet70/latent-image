use super::save_fixture_support::{PreparedFrame, SavedSelection};
use ordinary_application::ApplicationTransport;
use xm1_save_file_machine::machine::{WorkerCompletion, SaveSessionError};
use xm1_save_portable::{contract::RawStatus, session::SessionError};
use xm1_sector_save::{capture_save::{CaptureAdmissionOwner, CaptureError, CapturePhase, LeaseDisposition},
    frame_number_delivery::{CaptureInspection, CaptureInspectionOutcome}, mounted_application::{MountedOrdinaryApplication, MountedPickerPort}};
use xm1_settings_storage_core::{SettingsConfiguration, mirror::{BackupDriver, NumberField, NumberFieldOutcome}};
use xm1_vendor_protocol::{filesystem_catalog::EntryName, filesystem_runtime::SectorIo,
    filesystem_worker::PlaybackDispatchOwner, playback_browse::{PhotoReadOperation, PhotoSource}};
use xm1_sector_save::SectorSaveError;
#[path = "../capture_producer_fixture.rs"]
mod producer;
#[path = "cpu_jpeg_fixture.rs"]
pub(super) mod cpu;

#[derive(Clone, Copy)]
pub(super) struct Input<'a> { source: producer::Source<'a>, expected: &'a [u8] }
impl<'a> Input<'a> {
    pub(super) fn new(ffmpeg: &'a str, rgb: &'a [u8], expected: &'a [u8]) -> Self {
        Self { source: producer::Source { ffmpeg, rgb, dimensions: (416, 304) }, expected }
    }
    pub(super) fn expected_len(self) -> usize { self.expected.len() }
    pub(super) fn expected(self) -> &'a [u8] { self.expected }
}

fn forbid_read<'a>(issuer: &'a PlaybackDispatchOwner, scratch: &'a mut [u8])
    -> CaptureInspection<'a, impl FnMut(PhotoReadOperation) -> bool, impl FnMut(&[u8])> {
    CaptureInspection { issuer, source: PhotoSource::Full, scratch,
        admit: |_| panic!("incomplete capture must not start a reader"), consume: |_: &[u8]| panic!("incomplete capture must not stream") }
}

pub(super) fn refused_projection<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>(
    app: &mut MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P>, input: Input<'_>, dimensions: (u32, u32),
) {
    let admissions = CaptureAdmissionOwner::new();
    assert_eq!(app.configured_output().unwrap().dimensions(), dimensions);
    let mut refused = producer::Storage::new(input.source);
    let admission = admissions.admit(producer::KEY).unwrap();
    let (mut lease, ids) = refused.reserve(&admission);
    let mut port = producer::Port::rejected_submission(input.source, producer::KEY, false);
    let no_header = |_, _| panic!("unsubmitted capture must not write retained counter");
    let before = *app.settings().backend_ref().live();
    assert!(matches!(app.with_capture(admission, &mut lease, &mut port, no_header, |_| -> () { panic!("refused producer must not enter operation") }),
        Err(CaptureError::SubmissionRefused)));
    port.verify_pending_primary(false, false);
    port.verify_configured_output(dimensions);
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    ids.verify_unproduced(lease.handback_ordinary().unwrap());
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    drop((lease, port));
    refused.verify_guards();
    assert_eq!(app.settings().backend_ref().live(), &before);
}

pub(super) fn controls<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>(
    app: &mut MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P>, input: Input<'_>,
) {
    refused_projection(app, input, (4896, 3264));
    let admissions = CaptureAdmissionOwner::new();
    let no_header = |_, _| panic!("unsubmitted capture must not write retained counter");
    let before = *app.settings().backend_ref().live();

    let mut unknown = producer::Storage::new(input.source);
    let admission = admissions.admit(producer::KEY).unwrap();
    let (mut unknown_lease, _) = unknown.reserve(&admission);
    let mut unknown_port = producer::Port::rejected_submission(input.source, producer::KEY, true);
    assert!(matches!(app.with_capture(admission, &mut unknown_lease, &mut unknown_port, no_header, |_| -> () { panic!("unknown producer must not enter operation") }),
        Err(CaptureError::SubmissionUncertain)));
    unknown_port.verify_pending_primary(false, true);
    unknown_port.verify_configured_output((4896, 3264));
    assert_eq!(unknown_lease.disposition(), LeaseDisposition::Unresolved);
    assert!(matches!(unknown_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));

    let mut waiting = producer::Storage::new(input.source);
    let admission = admissions.admit(producer::KEY).unwrap();
    let (mut waiting_lease, _) = waiting.reserve(&admission);
    let mut waiting_port = producer::Port::withheld(input.source, producer::KEY);
    let issuer = PlaybackDispatchOwner::new();
    let mut context = PreparedFrame::new(false);
    let no_media = |_| panic!("incomplete capture must not enter save");
    app.with_capture(admission, &mut waiting_lease, &mut waiting_port, no_header, |capture| {
        assert_eq!(capture.phase(), CapturePhase::Primary);
        assert!(!capture.poll().unwrap());
        assert!(matches!(capture.save_and_consume(&mut context, no_media, RawStatus(2), forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
        capture.cancel().unwrap();
        assert_eq!(capture.phase(), CapturePhase::Cancelled);
        assert!(matches!(capture.save_and_consume(&mut context, no_media, RawStatus(2), forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
    }).unwrap();
    waiting_port.verify_pending_primary(false, true);
    waiting_port.verify_configured_output((4896, 3264));
    assert_eq!(waiting_lease.disposition(), LeaseDisposition::Unresolved);
    assert!(matches!(waiting_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    assert!(matches!(unknown_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    unknown_port.verify_pending_primary(false, true);
    assert!(context.completed.is_none() && !context.advanced && context.one.is_none() && context.two.is_none());
    assert_eq!(app.settings().backend_ref().live(), &before);
    println!("mounted capture controls: refused original slot returned; uncertain and cancelled pending requests remain held, no reader, media submission or header update");
}

pub(super) fn save<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>(
    app: &mut MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P>, input: Input<'_>, report: impl FnMut(NumberField, NumberFieldOutcome),
) -> SavedSelection {
    let owner = CaptureAdmissionOwner::new();
    let admission = owner.admit(producer::KEY).unwrap();
    let mut storage = producer::Storage::sized(input.expected.len() + 64);
    let (mut lease, ids) = storage.reserve(&admission);
    let mut port = producer::Port::ready(input.source, producer::KEY);
    let issuer = PlaybackDispatchOwner::new();
    let mut context = PreparedFrame::new(false);
    let no_media = |_| panic!("unexpected media report");
    let mut scratch = [0xa5; 4116];
    let reader = &mut scratch[7..4103];
    let ptr = reader.as_ptr();
    let mut at = 0;
    let mut read_ops = 0;
    let joined = app.with_capture(admission, &mut lease, &mut port, report, |capture| {
        assert_eq!(capture.phase(), CapturePhase::Primary);
        assert!(matches!(capture.save_and_consume(&mut context, no_media, RawStatus(2), forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
        assert!(capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Header);
        assert!(matches!(capture.save_and_consume(&mut context, no_media, RawStatus(2), forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
        assert!(capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Ready);
        let joined = capture.save_and_consume(&mut context, no_media, RawStatus(2), CaptureInspection {
            issuer: &issuer, source: PhotoSource::Full, scratch: reader,
            admit: |_| { read_ops += 1; true },
            consume: |bytes: &[u8]| {
                assert_eq!(bytes.as_ptr(), ptr);
                assert_eq!(bytes, &input.expected[at..at+bytes.len()]);
                at += bytes.len();
            },
        }).unwrap();
        assert_eq!(capture.phase(), CapturePhase::Finished);
        assert!(matches!(capture.save_and_consume(&mut context, no_media, RawStatus(2), forbid_read(&issuer, &mut [0; 64])), Err(CaptureError::WrongPhase)));
        joined
    }).unwrap();
    let observation = joined.capture;
    assert_eq!(observation.result, Ok(0));
    assert_eq!(observation.completion, Some(0));
    assert!(!observation.registered && observation.handle.is_none() && !observation.cancel_finished);
    assert!(matches!(observation.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
    assert_eq!(context.completed, Some(true));
    assert!(context.one.is_none() && context.two.is_none());
    assert_eq!(&scratch[..7], &[0xa5; 7]);
    assert_eq!(&scratch[4103..], &[0xa5; 13]);
    let CaptureInspectionOutcome::Inspected(Ok(photo)) = joined.inspection else { panic!("actual closed capture must be consumed"); };
    let path = observation.saved_path.as_ref().unwrap().as_str();
    let name = path.rsplit_once('/').unwrap().1;
    assert_eq!(photo.entry.name, EntryName::parse(name).unwrap());
    assert_eq!((photo.information.image_width, photo.information.image_height), (4896, 2760));
    assert_eq!((photo.bytes as usize, at), (input.expected.len(), input.expected.len()));
    assert!(read_ops > 0);
    port.verify_finalized();
    port.verify_configured_output((4896, 2760));
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    producer::verify_returned(input.expected, ids, lease.handback_ordinary().unwrap());
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    drop((lease, port));
    storage.verify_guards();
    println!("mounted configured capture: admitted L16:9 4896x2760; external FFmpeg resampled supplied RGB and encoded into writable slots; actual same-mount saved path {path}, {at} exact bytes and parsed SOF 4896x2760, guards and one handback");
    SavedSelection::from_capture(&observation)
}

pub(super) fn unresolved<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>(
    app: &mut MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P>, input: Input<'_>,
) {
    let owner = CaptureAdmissionOwner::new();
    let admission = owner.admit(producer::KEY).unwrap();
    let mut storage = producer::Storage::sized(input.expected.len() + 64);
    let (mut lease, _) = storage.reserve(&admission);
    let mut port = producer::Port::ready(input.source, producer::KEY);
    let issuer = PlaybackDispatchOwner::new();
    let mut context = PreparedFrame::new(false);
    let scan_start = producer::scan_start(input.expected).unwrap();
    assert!(scan_start < 512 && input.expected.len() > 1024);
    let before = *app.settings().backend_ref().live();
    app.with_capture(admission, &mut lease, &mut port, |_, _| panic!("unresolved write must not update header"), |capture| {
        assert!(capture.poll().unwrap() && capture.poll().unwrap());
        let joined = capture.save_and_consume(&mut context, |_| panic!("unexpected media report"), RawStatus(2),
            forbid_read(&issuer, &mut [0; 64])).unwrap();
        assert_eq!(joined.inspection, CaptureInspectionOutcome::NotAttempted);
        let observation = joined.capture;
        assert_eq!(observation.result, Err(SessionError::Machine(SaveSessionError::Worker(SectorSaveError::ReleaseUnavailable))));
        assert!(matches!(observation.last_completion, Some(WorkerCompletion::Written(reply)) if reply.status != 0 && reply.value == (512 - scan_start) as u32));
        assert!(observation.registered && observation.handle.is_some() && observation.saved_path.is_none() && observation.completion.is_none());
        assert_eq!(capture.phase(), CapturePhase::Unresolved);
        assert_eq!(capture.cancel(), Err(CaptureError::WrongPhase));
    }).unwrap();
    assert!(context.completed.is_none() && !context.advanced);
    port.verify_configured_output((4896, 2760));
    port.verify_finalized();
    assert_eq!(app.settings().backend_ref().live(), &before);
    assert_eq!(lease.disposition(), LeaseDisposition::Unresolved);
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    println!("mounted retirement unresolved control: actual configured JPEG short write after 512 transferred bytes; no save completion, reader, header update or producer handback");
}
