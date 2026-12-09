//! Ordinary mounted prepared-member selection; external admission and bytes.
use super::*;
use super::super::save_fixture_support::PreparedFrame;
use ordinary_picker::quality::{self, FileType, ModeCode, QualityRow};
use xm1_power_lifecycle::capture_output_settings::UnsupportedOutput;
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::contract::{RawStatus, StorageVariant};
use xm1_sector_save::{NumberingError, PreparedMember, PreparedMemberOutcome, PreparedPairState,
    mounted_application::{PreparedOutputError, PreparedOutputOutcome}};
use xm1_sector_save::mounted_application::{BoundPhoto, PhotoRenderError, SurfaceAttachment};
use xm1_selected_jpeg::{decode_admitted_jpeg, decode_admitted_raf_embedded, decode_selected_jpeg, decode_selected_raf_embedded, DecodedJpeg, Limits};
use xm1_vendor_protocol::{filesystem_catalog::MediaPath, filesystem_worker::PlaybackDispatchOwner,
    playback_browse::{BrowseError, DcfError, PhotoSource}};
use render_commands::context::{ContextError, RenderOutputError, SurfaceFrame};
use render_commands::raster::{Orientation, OrientationPolicy, RasterError};
use xm1_vendor_protocol::playback_navigation::Direction;

struct OrdinaryAdmission;
impl quality::Availability for OrdinaryAdmission {
    fn file_type_available(&mut self, _: ModeCode, file_type: FileType) -> bool {
        matches!(file_type, FileType::Raw | FileType::Both)
    }
    fn parent_status(&mut self) -> RowState { RowState::OFFERED }
}

type App<'s, 'a, 'w, 'm, 't, I> = MountedOrdinaryApplication<'s, 'a, 'w, 'm, 't,
    Transport, I, settings::RetainedDriver, Configuration, Menu>;

pub(super) fn store<I: SectorIo>(app: &mut App<'_, '_, '_, '_, '_, I>, row: QualityRow, stored_quality: u32, stored_type: u32) {
    let old = app.retained_port().quality.applied;
    let before = app.retained_port().writes.len();
    let admitted = quality::admit(ModeCode(0x21), RowState::OFFERED,
        row.token(), &mut OrdinaryAdmission).unwrap();
    app.store_quality(admitted).unwrap();
    assert_eq!(settings::read(app.settings(), QUALITY), stored_quality);
    assert_eq!(settings::read(app.settings(), FILE_TYPE), stored_type);
    assert_eq!(app.retained_port().writes[before..].iter().map(|&(id, code, _)| (id, code.get())).collect::<Vec<_>>(),
        [(QUALITY, stored_quality), (FILE_TYPE, stored_type)]);
    assert_eq!(app.retained_port().quality.applied, old);
    assert!(app.retained_port().quality.pending.is_some());
}
pub(super) fn release<I: SectorIo>(app: &mut App<'_, '_, '_, '_, '_, I>, ports: &mut Ports, expected_quality: u32, expected_type: u32) {
    ports.release_due = true;
    assert!(matches!(app.step(ports), Iteration::Pumped { work: Work::Pending, .. }));
    assert_eq!(app.retained_port().quality.applied,
        Some(AppliedQuality { quality: EffectiveCode(expected_quality), file_type: EffectiveCode(expected_type) }));
    assert!(app.retained_port().quality.pending.is_none());
}
fn member<'d, 'c>(buffers: &'d [&'d [u8]], context: &'c mut PreparedFrame, variant: StorageVariant) -> PreparedMember<'d, 'c, PreparedFrame> {
    PreparedMember { buffers, context, variant, cached_status: RawStatus(2) }
}
pub(super) fn selected<I: SectorIo>(app: &mut App<'_, '_, '_, '_, '_, I>, file: u16, members: u32) {
    app.with_photo_playback(|play| {
        let current = play.current().unwrap().unwrap();
        assert_eq!((current.key.directory(), current.key.file(), current.members, current.readable_members), (100, file, members, members));
    }).unwrap();
}

pub(super) fn photo_path(number: u16, extension: &str) -> MediaPath {
    MediaPath::parse(&format!("A:/DCIM/100_FUJI/DSCF{number:04}.{extension}")).unwrap()
}
pub(super) fn present<I: SectorIo>(app: &mut App<'_, '_, '_, '_, '_, I>, photo: &BoundPhoto,
    mut check_pixels: impl FnMut(SurfaceFrame, &[u8])) -> [SurfaceAttachment; 2] {
    let ready = app.ready();
    let request = app.render_request();
    let [Some(panel), Some(wide)] = photo.batch().frames() else { panic!("missing photo surface") };
    assert_eq!(app.submit_render_member::<()>(panel, |_, _| panic!("menu accepted a raster member")), Err(JoinError::WrongKind));
    let mut attachments = [None; 2];
    for (index, member) in [panel, wide].into_iter().enumerate() {
        app.submit_photo_member(photo, member, |attachment, pixels| {
            assert_eq!(attachment.member(), member);
            assert_eq!(pixels.len(), member.surface.byte_len());
            assert!(pixels.chunks_exact(4).all(|pixel| pixel[3] == 255));
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[..3] != [0,0,0]));
            check_pixels(member, pixels);
            attachments[index] = Some(attachment);
            Ok::<_, SubmissionError<()>>(())
        }).unwrap().unwrap();
    }
    let [Some(panel), Some(wide)] = attachments else { panic!("photo surface not submitted") };
    assert_eq!(app.acknowledge_render_member(wide), Err(JoinError::WrongKind));
    assert_eq!(app.acknowledge_photo_member(photo, wide), Ok(None));
    let presented = app.acknowledge_photo_member(photo, panel).unwrap().unwrap();
    assert_eq!((presented.batch(), presented.identity()), (photo.batch(), photo.identity()));
    assert_eq!((presented.orientation(), presented.rendered_dimensions()), (photo.orientation(), photo.rendered_dimensions()));
    assert_eq!(app.acknowledge_photo_member(photo, panel), Err(JoinError::NoPending));
    assert_eq!((app.ready(), app.render_request()), (ready, request));
    [panel, wide]
}

fn rotated_rgb(encoded: &[u8], width: usize, height: usize, clockwise: bool) -> Vec<u8> {
    // Build reference output by reading encoded columns independently of the raster view.
    let mut expected = Vec::with_capacity(encoded.len());
    for column in 0..width {
        for row in 0..height {
            let index = if clockwise { (height-1-row)*width + column }
                else { row*width + width-1-column };
            expected.extend_from_slice(&encoded[index*3..index*3+3]);
        }
    }
    expected
}

fn verify_containment(expected: &[u8], width: usize, height: usize, member: SurfaceFrame, pixels: &[u8]) {
    let (dw,dh) = member.surface.dimensions();
    let fit = width*dh/height;
    let left = (dw-fit)/2;
    for (i,pixel) in pixels.chunks_exact(4).enumerate() {
        let (x,y) = (i%dw,i/dw);
        if x < left || x >= left+fit { assert_eq!(pixel,[0,0,0,255]); }
        else {
            let offset = (y*height/dh*width+(x-left)*width/fit)*3;
            assert_eq!(&pixel[..3],&expected[offset..offset+3]);
        }
    }
}

pub(super) fn retire_photo<'s, 'a, I: SectorIo>(app: App<'s, 'a, '_, '_, '_, I>, attachments: [SurfaceAttachment; 2])
    -> &'s mut settings::Prepared<'a> {
    let mut retiring = match app.begin_retirement().try_finish() {
        Err((retiring, RetirementBlocker::GraphicsPending)) => retiring,
        _ => panic!("retirement returned settings with the photo attached"),
    };
    assert_eq!(retiring.acknowledge_detached(SurfaceId::Stage3, attachments[1]), Ok(CloseState::Pending));
    assert_eq!(retiring.acknowledge_detached(SurfaceId::Osd, attachments[0]), Ok(CloseState::Released));
    assert!(retiring.reclaim(SurfaceId::Osd).is_ok());
    assert!(retiring.reclaim(SurfaceId::Stage3).is_ok());
    retiring.try_finish().unwrap_or_else(|_| panic!("detached photo still blocks handback"))
}
fn written(member: &PreparedMemberOutcome<'_>, file: u16, extension: &str) {
    assert_eq!(member.result, Ok(0));
    assert_eq!(member.session.result(), Some(0));
    let path = format!("A:/DCIM/100_FUJI/DSCF{file:04}.{extension}");
    assert_eq!(member.session.saved_path(), Some(path.as_str()));
    assert!(matches!(member.session.last_completion(), Some(WorkerCompletion::Closed(reply)) if reply.status == 0));
    assert!(!member.session.registered() && member.session.handle().is_none());
    assert!(member.session.fault().is_none() && !member.session.cancel_finished());
}
fn save<I: SectorIo>(app: &mut App<'_, '_, '_, '_, '_, I>, jpeg: &[&[u8]], raw: &[&[u8]], file: u16,
    expected_jpeg: bool, expected_raw: bool, raw_bypass: bool) {
    let mut jpg_context = PreparedFrame::new(false);
    let mut raw_context = PreparedFrame::raw(true, raw_bypass);
    let mut reports = Vec::new();
    app.save_prepared_output(Some(member(jpeg, &mut jpg_context, StorageVariant::Direct)),
        Some(member(raw, &mut raw_context, StorageVariant::Direct)), |field, outcome| reports.push((field, outcome)),
        |_| panic!("unexpected media report"), |outcome| match outcome {
            PreparedOutputOutcome::Single(member) => {
                assert_ne!(expected_jpeg, expected_raw);
                written(&member, file, if expected_jpeg { "JPG" } else { "RAF" });
            }
            PreparedOutputOutcome::Pair(pair) => {
                assert!(expected_jpeg && expected_raw);
                assert_eq!(pair.pair, NumberPair { directory: 100, file });
                written(&pair.primary, file, "JPG");
                let raw = pair.raw.as_ref().expect("actual second member");
                if raw_bypass {
                    assert_eq!(pair.state, PreparedPairState::Incomplete);
                    assert_eq!(raw.result, Ok(0));
                    assert!(raw.session.saved_path().is_none() && raw.session.resolved_path().is_none());
                    assert!(!raw.session.registered() && raw.session.handle().is_none());
                } else {
                    assert_eq!(pair.state, PreparedPairState::Complete);
                    written(raw, file, "RAF");
                }
            }
        }).unwrap();
    assert_eq!(jpg_context.admission_attempts, usize::from(expected_jpeg));
    assert_eq!(raw_context.admission_attempts, usize::from(expected_raw));
    assert_eq!(app.profile_pair(), NumberPair { directory: 100, file });
    assert_eq!(reports.iter().map(|&(field, _)| field).collect::<Vec<_>>(), [NumberField::Directory(100), NumberField::File(file)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
}
fn refuse<I: SectorIo>(app: &mut App<'_, '_, '_, '_, '_, I>, jpg: Option<&[&[u8]]>, raw: Option<&[&[u8]]>,
    variant: StorageVariant, expected: PreparedOutputError, current: (u16, u32)) {
    let before = *app.settings().backend_ref().live();
    let retained = *app.settings().backend_ref().shadow();
    let requests = settings::retained_requests(app.settings());
    let mut jpg_context = PreparedFrame::new(false);
    let mut raw_context = PreparedFrame::raw(true, false);
    assert_eq!(app.save_prepared_output(jpg.map(|buffers| member(buffers, &mut jpg_context, StorageVariant::Direct)),
        raw.map(|buffers| member(buffers, &mut raw_context, variant)), |_, _| panic!("refusal published profile"),
        |_| panic!("refusal touched media"), |_| panic!("refusal returned member result")), Err(expected));
    assert_eq!((jpg_context.admission_attempts, raw_context.admission_attempts), (0, 0));
    assert_eq!(app.settings().backend_ref().live(), &before);
    assert_eq!(app.settings().backend_ref().shadow(), &retained);
    assert_eq!(settings::retained_requests(app.settings()), requests);
    selected(app, current.0, current.1);
}

pub(crate) fn run<I: SectorIo>(storage: &mut settings::Prepared<'_>, worker: &mut SectorFileWorker<'_, I>, jpeg: &[u8], raf: &[u8]) {
    use PreparedOutputError as Error;
    let original = storage as *mut _;
    settings::assert_capture(storage, 1);
    settings::frame_mode(storage, FrameNumber::Continuous);
    let jpg: Vec<_> = jpeg.chunks(4096).collect();
    let raw: Vec<_> = raf.chunks(4096).collect();
    let mut history = [[0; 76]; 64];
    let mut count = BufferedCount(0);
    let mut ports = Ports::default();
    // No inferred cold applied state; externally released invalid snapshot
    // first exercises refusal before the separately admitted NORMAL post.
    let menu = Menu { quality: QualityLane { applied: None,
        pending: Some(AppliedQuality { quality: EffectiveCode(0), file_type: EffectiveCode(7) }), quality_write: None }, ..Menu::default() };
    let (_, renderer) = RenderFixture::new();
    let issuer = PlaybackDispatchOwner::new();
    let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER), menu,
        EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
        renderer, &mut ports).unwrap();
    app.install_default();
    selected(&mut app, 7, 1);
    assert_eq!(app.render_selected_photo(&photo_path(7, "JPG"), PhotoSource::Full, OutputMode::PanelAndWide, OrientationPolicy::Metadata,
        |member| decode_admitted_jpeg(member, &issuer, Limits::default(), |_| true)).unwrap_err(),
        PhotoRenderError::Raster(RasterError::OrientationUnavailable));
    refuse(&mut app, Some(&jpg), Some(&raw), StorageVariant::Direct, Error::MissingAppliedQuality, (7, 1));
    release(&mut app, &mut ports, 0, 7);
    refuse(&mut app, Some(&jpg), Some(&raw), StorageVariant::Direct, Error::UnsupportedOutput(UnsupportedOutput::FileType(EffectiveCode(7))), (7, 1));
    store(&mut app, QualityRow::Normal, 1, 0);
    release(&mut app, &mut ports, 0, 0);
    assert_eq!(app.configured_output().unwrap().input().output.quality, EffectiveCode(0));
    refuse(&mut app, None, Some(&raw), StorageVariant::Direct, Error::MissingJpeg, (7, 1));
    save(&mut app, &jpg, &raw, 8, true, false, false);
    selected(&mut app, 8, 1);
    store(&mut app, QualityRow::Raw, 4, 1);
    assert_eq!(app.configured_output().unwrap().input().file_type, EffectiveCode(0));
    save(&mut app, &jpg, &raw, 9, true, false, false);
    selected(&mut app, 9, 1);
    let prior = app.with_photo_playback(|play| decode_selected_jpeg(play, &photo_path(9, "JPG"), &issuer,
        Limits::default(), |_| true)).unwrap().unwrap();
    release(&mut app, &mut ports, 1, 1);
    assert!(app.configured_output().is_err());
    refuse(&mut app, Some(&jpg), None, StorageVariant::Direct, Error::MissingRaw, (9, 1));
    save(&mut app, &jpg, &raw, 10, false, true, false);
    selected(&mut app, 10, 1);
    println!("prepared quality: actual stored RAW before release still JPEG 100-0009; matched release same inputs RAF 100-0010");
    store(&mut app, QualityRow::FineRaw, 2, 2);
    release(&mut app, &mut ports, 1, 2);
    app.with_photo_playback(|play| assert_eq!(play.step(Direction::Previous).unwrap().unwrap().key.file(), 9)).unwrap();
    refuse(&mut app, Some(&jpg), None, StorageVariant::Direct, Error::MissingRaw, (9, 1));
    refuse(&mut app, None, Some(&raw), StorageVariant::Direct, Error::MissingJpeg, (9, 1));
    refuse(&mut app, Some(&jpg), Some(&[&[]]), StorageVariant::Direct, Error::Numbering(NumberingError::InvalidScatter), (9, 1));
    refuse(&mut app, Some(&jpg), Some(&raw), StorageVariant::KindThree, Error::Numbering(NumberingError::UnsupportedVariant), (9, 1));
    save(&mut app, &jpg, &raw, 11, true, true, false);
    selected(&mut app, 11, 2);
    save(&mut app, &jpg, &raw, 12, true, true, true);
    selected(&mut app, 11, 2);
    let selected_jpg = photo_path(11, "JPG");
    let selected_raf = photo_path(11, "RAF");
    let mode = OutputMode::PanelAndWide;
    assert_eq!(app.render_selected_photo::<DecodedJpeg, xm1_selected_jpeg::Error>(&photo_path(12, "JPG"), PhotoSource::Full, mode, OrientationPolicy::Encoded,
        |_| panic!("incomplete newer object was presented")).unwrap_err(), PhotoRenderError::Selection(BrowseError::Dcf(DcfError::NotPhotoMember)));
    assert_eq!(app.render_selected_photo::<DecodedJpeg, xm1_selected_jpeg::Error>(&selected_raf, PhotoSource::Full, mode, OrientationPolicy::Encoded,
        |_| panic!("wrong source was decoded")).unwrap_err(), PhotoRenderError::UnsupportedSource);
    assert_eq!(app.render_selected_photo::<DecodedJpeg, xm1_selected_jpeg::Error>(&selected_jpg, PhotoSource::Full, mode, OrientationPolicy::Encoded,
        |_| Ok(prior)).unwrap_err(), PhotoRenderError::Identity);
    let jpg_encoded = app.with_photo_playback(|play| decode_selected_jpeg(play, &selected_jpg, &issuer,
        Limits::default(), |_| true)).unwrap().unwrap();
    let jpg_expected = rotated_rgb(jpg_encoded.rgb8(),416,304,true);
    assert_eq!(app.render_selected_photo(&selected_jpg, PhotoSource::Full, mode, OrientationPolicy::Metadata,
        |member| decode_admitted_jpeg(member, &issuer, Limits { rgb_bytes: 416*304*3-1, ..Limits::default() }, |_| true)).unwrap_err(),
        PhotoRenderError::Decode(xm1_selected_jpeg::Error::Limit));
    let encoded_photo = app.render_selected_photo(&selected_jpg, PhotoSource::Full, mode, OrientationPolicy::Encoded, |member|
        decode_admitted_jpeg(member, &issuer, Limits::default(), |_| true)).unwrap();
    assert_eq!((encoded_photo.orientation(), encoded_photo.rendered_dimensions()), (Orientation::Normal,(416,304)));
    present(&mut app, &encoded_photo, |member,pixels| verify_containment(jpg_encoded.rgb8(),416,304,member,pixels));
    let displayed_jpg = app.render_selected_photo(&selected_jpg, PhotoSource::Full, mode, OrientationPolicy::Metadata, |member|
        decode_admitted_jpeg(member, &issuer, Limits::default(), |_| true)).unwrap();
    let identity = displayed_jpg.identity();
    assert_eq!((identity.path, identity.object.file(), identity.dimensions, identity.source, identity.embedded),
        (selected_jpg, 11, (416,304), PhotoSource::Full, None));
    assert_eq!((identity.metadata_orientation,displayed_jpg.orientation(),displayed_jpg.rendered_dimensions()),
        (Some(6),Orientation::Rotate90,(304,416)));
    assert_eq!(identity, encoded_photo.identity());
    assert_eq!(app.render_selected_photo::<DecodedJpeg, xm1_selected_jpeg::Error>(&selected_jpg, PhotoSource::Full, mode, OrientationPolicy::Encoded,
        |_| panic!("pending raster acquired another decode")).unwrap_err(),
        PhotoRenderError::Render(RenderOutputError::Context(ContextError::Busy)));
    let previous_attachments = present(&mut app, &displayed_jpg, |member,pixels| verify_containment(&jpg_expected,304,416,member,pixels));
    let raf_encoded = app.with_photo_playback(|play| decode_selected_raf_embedded(play, &selected_raf, &issuer,
        Limits::default(), |_| true)).unwrap().unwrap();
    let raf_expected = rotated_rgb(raf_encoded.frame().rgb8(),320,240,false);
    let displayed_raf = app.render_selected_photo(&selected_raf, PhotoSource::Embedded, mode, OrientationPolicy::Metadata, |member|
        decode_admitted_raf_embedded(member, &issuer, Limits::default(), |_| true)).unwrap();
    let identity = displayed_raf.identity();
    assert_eq!((identity.path, identity.object.file(), identity.dimensions, identity.source),
        (selected_raf, 11, (320,240), PhotoSource::Embedded));
    assert!(identity.embedded.is_some());
    assert_eq!(app.acknowledge_photo_member(&displayed_jpg, previous_attachments[0]), Err(JoinError::BatchMismatch));
    assert_eq!((identity.metadata_orientation,displayed_raf.orientation(),displayed_raf.rendered_dimensions()),
        (Some(8),Orientation::Rotate270,(240,320)));
    let attachments = present(&mut app, &displayed_raf, |member,pixels| verify_containment(&raf_expected,240,320,member,pixels));
    println!("mounted quality PLAY raster owner: selected JPG EXIF 6 and RAF embedded EXIF 8, exact dual-surface pixels and orientation receipts; stale/wrong/modal ack refuses");
    store(&mut app, QualityRow::Fine, 0, 0);
    release(&mut app, &mut ports, 1, 0);
    assert_eq!(app.configured_output().unwrap().input().output.quality, EffectiveCode(1));
    // Malformed optional RAW is irrelevant when the applied policy is JPEG-only.
    save(&mut app, &jpg, &[&[]], 13, true, false, false);
    selected(&mut app, 13, 1);
    store(&mut app, QualityRow::NormalRaw, 3, 2);
    release(&mut app, &mut ports, 0, 2);
    save(&mut app, &jpg, &raw, 14, true, true, false);
    selected(&mut app, 14, 2);
    app.with_photo_playback(|play| {
        for (file, members) in [(13, 1), (12, 1), (11, 2), (10, 1), (9, 1), (8, 1), (7, 1)] {
            let object = play.step(Direction::Previous).unwrap().unwrap();
            assert_eq!((object.key.file(), object.members), (file, members));
        }
        assert!(play.step(Direction::Previous).unwrap().is_none());
    }).unwrap();
    let returned = retire_photo(app, attachments);
    assert_eq!(returned as *mut _, original);
    println!("prepared quality host: all five rows; missing snapshot/invalid type/missing inputs/invalid required scatter and variant refused before save; partial pair 100-0012 preserves 100-0011 PLAY; 8 objects (including original), 10 files");
}

pub(crate) fn unresolved<I: SectorIo>(storage: &mut settings::Prepared<'_>, worker: &mut SectorFileWorker<'_, I>, jpeg: &[u8], raf: &[u8]) {
    let jpg: Vec<_> = jpeg.chunks(4096).collect();
    let raw: Vec<_> = raf.chunks(4096).collect();
    let mut history = [[0; 76]; 64];
    let mut count = BufferedCount(0);
    let mut ports = Ports::default();
    let menu = Menu { quality: QualityLane { applied: Some(AppliedQuality { quality: EffectiveCode(7), file_type: EffectiveCode(0) }),
        ..QualityLane::default() }, ..Menu::default() };
    let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER), menu,
        EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
        OrdinaryRenderer::new(GraphicsContext::new()), &mut ports).unwrap();
    app.install_default();
    selected(&mut app, 7, 1);
    refuse(&mut app, Some(&jpg), Some(&raw), StorageVariant::Direct,
        PreparedOutputError::UnsupportedOutput(UnsupportedOutput::Quality(EffectiveCode(7))), (7, 1));
    store(&mut app, QualityRow::FineRaw, 2, 2);
    release(&mut app, &mut ports, 1, 2);
    let mut jpg_context = PreparedFrame::new(false);
    let mut raw_context = PreparedFrame::raw(true, false);
    let mut reports = Vec::new();
    app.save_prepared_output(Some(member(&jpg, &mut jpg_context, StorageVariant::Direct)),
        Some(member(&raw, &mut raw_context, StorageVariant::Direct)), |field, outcome| reports.push((field, outcome)),
        |_| {}, |outcome| {
            let PreparedOutputOutcome::Pair(pair) = outcome else { panic!("paired output"); };
            assert_eq!(pair.state, PreparedPairState::Outstanding);
            written(&pair.primary, 8, "JPG");
            let raw = pair.raw.expect("actual failed second member");
            assert_eq!(raw.session.saved_path(), None);
            assert!(raw.session.registered() || raw.session.handle().is_some());
        }).unwrap();
    assert_eq!(reports.iter().map(|&(field, _)| field).collect::<Vec<_>>(), [NumberField::Directory(100), NumberField::File(8)]);
    assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    assert_eq!(app.profile_pair(), NumberPair { directory: 100, file: 8 });
    selected(&mut app, 7, 1);
    refuse(&mut app, Some(&jpg), Some(&raw), StorageVariant::Direct,
        PreparedOutputError::Numbering(NumberingError::OutstandingSave), (7, 1));
    let Err((_owner, blocker)) = app.begin_retirement().try_finish() else { panic!("unresolved numbered save must prevent storage handback"); };
    assert_eq!(blocker, RetirementBlocker::NumberedSaveOutstanding);
    println!("prepared quality unresolved RAW member: actual primary closed, RAW short write remains outstanding, prior PLAY retained, subsequent save and storage handback refused");
}
