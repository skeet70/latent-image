use crate::save_fixture_support::{PreparedFrame, Profile};
use std::{collections::VecDeque, io::{Read, Write}, process::{Command, Stdio}};
use xm1_develop_save::still_output::{JpegPart, OutputError};
use xm1_save_portable::contract::RawStatus;
use xm1_sector_save::{NumberPair, capture_save::{CaptureAdmission, CaptureAdmissionOwner, CaptureError, CaptureIdentity, CaptureOutputLease, CapturePhase, LeaseDisposition,
    ordinary::{CodecResult, DevelopReply, Finalization, HeaderRequest, OrdinaryDevelopPort, OutputRequest, PartRange, PrimaryNotice, PrimaryRequest,
        ReturnedOutput, Scatter, Stage, Submission}}, frame_number_delivery::FrameNumberApplication};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, media_parser::{self, MediaFormat}};

pub(super) type Identity = CaptureIdentity<u32, u32, u32>;
pub(super) const KEY: Identity = CaptureIdentity { frame: 11, permission: 23, operation: 29 };
pub(super) const PRIOR: NumberPair = NumberPair { directory: 100, file: 3 };

#[derive(Clone, Copy)]
pub(super) struct Source<'a> { pub ffmpeg: &'a str, pub rgb: &'a [u8], pub dimensions: (u32, u32) }

impl Source<'_> {
    fn encode(self, storage: &mut [u8], dimensions: (u32, u32)) -> Option<u32> {
        let (width, height) = self.dimensions;
        assert_eq!(self.rgb.len(), width as usize * height as usize * 3);
        let resized;
        let filter = if dimensions == self.dimensions { "setsar=1" } else {
            resized = format!("scale={}:{},setsar=1", dimensions.0, dimensions.1);
            &resized
        };
        let mut child = Command::new(self.ffmpeg).args(["-hide_banner", "-loglevel", "error", "-f", "rawvideo",
            "-pixel_format", "rgb24", "-video_size", &format!("{width}x{height}"), "-framerate", "1", "-i", "pipe:0",
            "-vf", filter, "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-threads", "1", "-f", "image2pipe", "pipe:1"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().ok()?;
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (written, bytes, status) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || input.write_all(self.rgb));
            let bytes = (|| {
                let mut filled = 0;
                while filled < storage.len() {
                    let count = output.read(&mut storage[filled..]).ok()?;
                    if count == 0 { return u32::try_from(filled).ok(); }
                    filled += count;
                }
                if output.read(&mut [0]).ok()? == 0 { return u32::try_from(filled).ok(); }
                std::io::copy(&mut output, &mut std::io::sink()).ok()?;
                None
            })();
            drop(output);
            let status = child.wait().unwrap();
            (writer.join().unwrap(), bytes, status)
        });
        if written.is_err() || !status.success() { return None; }
        bytes.filter(|&bytes| bytes != 0)
    }
}

// FFmpeg emits a baseline JPEG. Walk length-bearing marker segments to the
// end of its actual SOS header; never infer the header by fixed offsets.
pub(super) fn scan_start(jpeg: &[u8]) -> Option<usize> {
    if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) { return None; }
    let mut cursor = 2;
    loop {
        if *jpeg.get(cursor)? != 0xff { return None; }
        while *jpeg.get(cursor)? == 0xff { cursor += 1; }
        let marker = *jpeg.get(cursor)?;
        if matches!(marker, 0 | 1 | 0xd0..=0xd9) { return None; }
        cursor += 1;
        let size = usize::from(u16::from_be_bytes(jpeg.get(cursor..cursor + 2)?.try_into().ok()?));
        if size < 2 { return None; }
        cursor = cursor.checked_add(size)?;
        if cursor >= jpeg.len() - 2 { return None; }
        if marker == 0xda { return Some(cursor); }
    }
}

fn scatter(primary: &[u8], header: &[u8]) -> Scatter {
    let scan = scan_start(primary).unwrap();
    assert_eq!(header, &primary[..scan]);
    let eoi = primary.len() - 2;
    Scatter { header: PartRange { stage: Stage::Header, offset: 0, bytes: header.len().try_into().unwrap() },
        scan: PartRange { stage: Stage::Primary, offset: scan.try_into().unwrap(), bytes: (eoi - scan).try_into().unwrap() },
        final_part: PartRange { stage: Stage::Primary, offset: eoi.try_into().unwrap(), bytes: 2 } }
}

pub(super) enum Delivery<'owner, 'data> {
    Wait, Primary, Header, PartialPrimary, InvalidPrimary, PrimaryFailure, HeaderFailure, DuplicatePrimary, DuplicateHeader,
    Foreign(DevelopReply<'owner, 'data>),
}
#[derive(Clone, Copy)]
enum Decision { Accept, Refuse, Uncertain }
#[derive(Clone, Copy)]
enum Finish { Complete, OutsideBacking, Failed, Uncertain }

pub(super) struct Port<'owner, 'data, 'source> {
    identity: Identity,
    source: Source<'source>,
    events: VecDeque<Delivery<'owner, 'data>>,
    primary: Option<PrimaryRequest<'owner, 'data>>,
    header: Option<HeaderRequest<'owner, 'data>>,
    primary_result: CodecResult,
    header_result: CodecResult,
    primary_notice: Option<PrimaryNotice<'owner>>,
    header_notice: Option<xm1_sector_save::capture_save::ordinary::HeaderNotice<'owner>>,
    rejected: Vec<DevelopReply<'owner, 'data>>,
    primary_submission: Decision,
    requested_output: Option<OutputRequest>,
    defer_primary: bool,
    header_submission: Decision,
    finish: Finish,
    encodes: usize,
    headers: usize,
    finalizations: usize,
}
impl<'owner, 'data, 'source> Port<'owner, 'data, 'source> {
    fn new(source: Source<'source>, identity: Identity, events: impl IntoIterator<Item = Delivery<'owner, 'data>>) -> Self {
        Self { identity, source, events: events.into_iter().collect(), primary: None, header: None,
            primary_result: CodecResult::Failed, header_result: CodecResult::Failed, primary_notice: None, header_notice: None, rejected: Vec::new(),
            primary_submission: Decision::Accept, requested_output: None, defer_primary: false,
            header_submission: Decision::Accept, finish: Finish::Complete, encodes: 0, headers: 0, finalizations: 0 }
    }
    pub(super) fn ready(source: Source<'source>, identity: Identity) -> Self { Self::new(source, identity, [Delivery::Primary, Delivery::Header]) }
    pub(super) fn waiting(source: Source<'source>, identity: Identity) -> Self { Self::new(source, identity, []) }
    pub(super) fn withheld(source: Source<'source>, identity: Identity) -> Self {
        let mut port = Self::waiting(source, identity);
        port.defer_primary = true;
        port
    }
    pub(super) fn verify_configured_output(&self, dimensions: (u32, u32)) {
        let Some(OutputRequest::Configured(output)) = self.requested_output else { panic!("mounted primary requires configured output") };
        assert_eq!(output.dimensions(), dimensions);
        assert_eq!(output.input().file_type.0, 0);
        assert_eq!(output.input().output.quality.0, 0);
    }
    pub(super) fn rejected_submission(source: Source<'source>, identity: Identity, uncertain: bool) -> Self {
        let mut port = Self::waiting(source, identity);
        port.primary_submission = if uncertain { Decision::Uncertain } else { Decision::Refuse };
        port
    }
    pub(super) fn verify_pending_primary(&self, encoded: bool, held: bool) {
        assert_eq!((self.encodes, self.headers, self.finalizations), (usize::from(encoded), 0, 0));
        assert_eq!(self.primary.is_some(), held);
        assert!(self.header.is_none() && self.events.is_empty());
    }
    pub(super) fn verify_finalized(&self) {
        assert_eq!((self.encodes, self.headers, self.finalizations), (1, 1, 1));
        assert!(self.primary.is_none() && self.header.is_none() && self.events.is_empty());
    }
}
impl<'owner, 'data> OrdinaryDevelopPort<'owner, 'data, Identity> for Port<'owner, 'data, '_> {
    fn submit_primary(&mut self, identity: &Identity, mut request: PrimaryRequest<'owner, 'data>) -> Submission<PrimaryRequest<'owner, 'data>> {
        assert_eq!(*identity, self.identity);
        assert!(self.primary_notice.replace(request.notice()).is_none());
        let output = request.output();
        assert!(self.requested_output.replace(output).is_none());
        if matches!(self.primary_submission, Decision::Refuse) { return Submission::Refused(request); }
        if matches!(self.primary_submission, Decision::Uncertain) {
            self.primary = Some(request);
            return Submission::Uncertain;
        }
        if self.defer_primary {
            self.primary = Some(request);
            return Submission::Accepted;
        }
        let dimensions = match output {
            OutputRequest::External => self.source.dimensions,
            OutputRequest::Configured(output) => output.dimensions(),
        };
        self.encodes += 1;
        let storage = request.storage();
        self.primary_result = self.source.encode(storage, dimensions).filter(|&bytes| {
            match media_parser::parse(&storage[..bytes as usize], MediaFormat::Jpeg) {
                Ok(metadata) => (metadata.image_width, metadata.image_height) == dimensions,
                Err(_) => false,
            }
        }).map_or(CodecResult::Failed, CodecResult::Produced);
        self.primary = Some(request);
        Submission::Accepted
    }
    fn submit_header(&mut self, identity: &Identity, mut request: HeaderRequest<'owner, 'data>) -> Submission<HeaderRequest<'owner, 'data>> {
        assert_eq!(*identity, self.identity);
        assert!(self.primary.is_none());
        assert!(self.header_notice.replace(request.notice()).is_none());
        if matches!(self.header_submission, Decision::Refuse) { return Submission::Refused(request); }
        if matches!(self.header_submission, Decision::Uncertain) {
            self.header = Some(request);
            return Submission::Uncertain;
        }
        self.headers += 1;
        let (primary, storage) = request.buffers();
        self.header_result = match scan_start(primary) {
            Some(scan) if scan <= storage.len() => {
                storage[..scan].copy_from_slice(&primary[..scan]);
                CodecResult::Produced(scan.try_into().unwrap())
            }
            _ => CodecResult::Failed,
        };
        self.header = Some(request);
        Submission::Accepted
    }
    fn receive(&mut self) -> Option<DevelopReply<'owner, 'data>> {
        Some(match self.events.pop_front()? {
            Delivery::Wait => return None,
            Delivery::Primary => self.primary.take().unwrap().complete(self.primary_result),
            Delivery::Header => self.header.take().unwrap().complete(self.header_result),
            Delivery::PartialPrimary | Delivery::DuplicatePrimary => DevelopReply::PrimaryPartial(self.primary_notice.unwrap()),
            Delivery::DuplicateHeader => DevelopReply::HeaderPartial(self.header_notice.unwrap()),
            Delivery::InvalidPrimary => self.primary.take().unwrap().complete(CodecResult::Produced(u32::MAX)),
            Delivery::PrimaryFailure => self.primary.take().unwrap().complete(CodecResult::Failed),
            Delivery::HeaderFailure => self.header.take().unwrap().complete(CodecResult::Failed),
            Delivery::Foreign(reply) => reply,
        })
    }
    fn reject(&mut self, reply: DevelopReply<'owner, 'data>) {
        match reply {
            DevelopReply::Primary(request, _) if self.primary.is_none() => self.primary = Some(request),
            DevelopReply::Header(request, _) if self.header.is_none() => self.header = Some(request),
            reply => self.rejected.push(reply),
        }
    }
    fn finalize(&mut self, identity: &Identity, primary: &[u8], header: &[u8]) -> Finalization {
        assert_eq!(*identity, self.identity);
        self.finalizations += 1;
        match self.finish {
            Finish::Complete => Finalization::Complete(scatter(primary, header)),
            Finish::OutsideBacking => {
                let mut bad = scatter(primary, header);
                bad.final_part.offset = primary.len().try_into().unwrap();
                Finalization::Complete(bad)
            }
            Finish::Failed => Finalization::Failed,
            Finish::Uncertain => Finalization::Uncertain,
        }
    }
}

pub(super) struct Storage { primary: Vec<u8>, header: Vec<u8> }
#[derive(Clone, Copy)]
pub(super) struct SlotIds([(*const u8, usize); 2]);
impl SlotIds {
    pub(super) fn verify_unproduced(self, output: ReturnedOutput<'_>) {
        assert!(output.primary().is_none() && output.header().is_none() && output.finalized().is_none());
        let (primary, header) = output.into_slots();
        assert_eq!([(primary.as_ptr(), primary.len()), (header.as_ptr(), header.len())], self.0);
        assert!(primary.iter().chain(header.iter()).all(|&byte| byte == 0xa5));
    }
}
impl Storage {
    pub(super) fn new(source: Source<'_>) -> Self {
        // Fixture capacity, not a codec maximum. The producer reports failure on overflow.
        Self::sized(source.rgb.len())
    }
    pub(super) fn sized(size: usize) -> Self {
        Self { primary: vec![0xa5; size + 20], header: vec![0xa5; size + 20] }
    }
    pub(super) fn reserve<'owner, 'data>(&'data mut self, admission: &CaptureAdmission<'owner, Identity>)
        -> (CaptureOutputLease<'owner, 'data, Identity>, SlotIds) {
        let p = self.primary.len() - 13;
        let h = self.header.len() - 13;
        let primary = &mut self.primary[7..p];
        let header = &mut self.header[7..h];
        let ids = SlotIds([(primary.as_ptr(), primary.len()), (header.as_ptr(), header.len())]);
        (admission.reserve_output(primary, header), ids)
    }
    pub(super) fn verify_guards(&self) {
        for storage in [&self.primary, &self.header] {
            assert_eq!(&storage[..7], &[0xa5; 7]);
            assert_eq!(&storage[storage.len()-13..], &[0xa5; 13]);
        }
    }
}

pub(super) fn verify_returned(expected: &[u8], ids: SlotIds, output: ReturnedOutput<'_>) {
    let primary = output.primary().unwrap();
    let header = output.header().unwrap();
    assert_eq!(primary, expected);
    assert_eq!(header, &expected[..scan_start(expected).unwrap()]);
    assert_eq!(primary.as_ptr(), ids.0[0].0);
    assert_eq!(header.as_ptr(), ids.0[1].0);
    let finalized = output.finalized().unwrap();
    let mut offset = 0;
    for bytes in finalized.buffers() {
        assert_eq!(*bytes, &expected[offset..offset + bytes.len()]);
        offset += bytes.len();
    }
    assert_eq!(offset, expected.len());
    let lengths = [primary.len(), header.len()];
    let (primary, header) = output.into_slots();
    for (i, slot) in [primary, header].into_iter().enumerate() {
        assert_eq!((slot.as_ptr(), slot.len()), ids.0[i]);
        assert!(slot[lengths[i]..].iter().all(|&byte| byte == 0xa5));
        slot[0] = 0; // Writable only after handback.
    }
}

pub(super) fn controls<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, source: Source<'_>, expected: &[u8]) {
    let admissions = CaptureAdmissionOwner::new();
    let foreign = CaptureAdmissionOwner::new();
    let mut profile = Profile::new(PRIOR);
    let mut context = PreparedFrame::new(false);
    let no_report = |_| panic!("ordinary codec controls must not submit media work");
    let mut backings: [Storage; 12] = core::array::from_fn(|_| Storage::new(source));
    let mut backings = backings.iter_mut();
    let mut unresolved = Vec::new();
    let mut pending_ports = Vec::new();

    let admission = admissions.admit(KEY).unwrap();
    let (mut old_lease, _) = backings.next().unwrap().reserve(&admission);
    let mut old = Port::new(source, KEY, [Delivery::Primary, Delivery::Wait, Delivery::Header]);
    {
        let mut capture = application.begin_capture(admission, &mut old_lease, &mut old, OutputRequest::External).unwrap();
        assert!(capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Header);
        assert!(!capture.poll().unwrap());
        assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        capture.cancel().unwrap();
        assert_eq!(capture.phase(), CapturePhase::Cancelled);
        assert_eq!(capture.poll(), Err(CaptureError::WrongPhase));
        assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    assert_eq!(old_lease.disposition(), LeaseDisposition::Unresolved);
    assert!(matches!(old_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    let admission = foreign.admit(KEY).unwrap();
    let (mut foreign_lease, _) = backings.next().unwrap().reserve(&admission);
    let mut foreign_port = Port::waiting(source, KEY);
    {
        let mut capture = application.begin_capture(admission, &mut foreign_lease, &mut foreign_port, OutputRequest::External).unwrap();
        assert!(!capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Primary);
    }
    foreign_port.verify_pending_primary(true, true);
    assert_eq!(foreign_lease.disposition(), LeaseDisposition::Unresolved);
    assert!(matches!(foreign_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));

    let admission = admissions.admit(KEY).unwrap();
    let (mut lease, ids) = backings.next().unwrap().reserve(&admission);
    let foreign_reply = foreign_port.primary.take().unwrap().complete(foreign_port.primary_result);
    let old_reply = old.header.take().unwrap().complete(old.header_result);
    let mut port = Port::new(source, KEY, [Delivery::Foreign(foreign_reply), Delivery::Foreign(DevelopReply::PrimaryPartial(old.primary_notice.unwrap())),
        Delivery::PartialPrimary, Delivery::InvalidPrimary, Delivery::Primary, Delivery::DuplicatePrimary,
        Delivery::Foreign(old_reply), Delivery::Wait, Delivery::HeaderFailure]);
    {
        let mut capture = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
        for error in [CaptureError::WrongIdentity, CaptureError::WrongIdentity, CaptureError::IncompleteOutput, CaptureError::IncompleteOutput] {
            assert_eq!(capture.poll(), Err(error));
            assert_eq!(capture.phase(), CapturePhase::Primary);
            assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        assert!(capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Header);
        assert_eq!(capture.poll(), Err(CaptureError::WrongPhase));
        assert_eq!(capture.poll(), Err(CaptureError::WrongIdentity));
        assert!(!capture.poll().unwrap());
        assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        assert_eq!(capture.poll(), Err(CaptureError::ProducerFailed));
        assert_eq!(capture.phase(), CapturePhase::Failed);
        assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    assert_eq!(port.finalizations, 0);
    assert_eq!(port.rejected.len(), 2);
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    let output = lease.handback_ordinary().unwrap();
    assert_eq!(output.primary().unwrap(), expected);
    assert!(output.header().is_none() && output.finalized().is_none());
    let (primary, header) = output.into_slots();
    assert_eq!([(primary.as_ptr(), primary.len()), (header.as_ptr(), header.len())], ids.0);
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    pending_ports.push(port);

    for (submission, error, disposition) in [
        (Decision::Refuse, CaptureError::SubmissionRefused, LeaseDisposition::Returnable),
        (Decision::Uncertain, CaptureError::SubmissionUncertain, LeaseDisposition::Unresolved),
    ] {
        let admission = admissions.admit(KEY).unwrap();
        let (mut lease, ids) = backings.next().unwrap().reserve(&admission);
        let uncertain = matches!(submission, Decision::Uncertain);
        let mut port = Port::rejected_submission(source, KEY, uncertain);
        assert!(matches!(application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External), Err(e) if e == error));
        port.verify_pending_primary(false, uncertain);
        assert_eq!(lease.disposition(), disposition);
        if disposition == LeaseDisposition::Returnable {
            ids.verify_unproduced(lease.handback_ordinary().unwrap());
        } else { unresolved.push(lease); pending_ports.push(port); }

        let admission = admissions.admit(KEY).unwrap();
        let (mut lease, ids) = backings.next().unwrap().reserve(&admission);
        let mut port = Port::new(source, KEY, [Delivery::Primary]);
        port.header_submission = submission;
        {
            let mut capture = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
            assert_eq!(capture.poll(), Err(error));
            assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        assert_eq!((port.encodes, port.headers, port.finalizations), (1, 0, 0));
        assert_eq!(lease.disposition(), disposition);
        if disposition == LeaseDisposition::Returnable {
            let output = lease.handback_ordinary().unwrap();
            assert_eq!(output.primary().unwrap(), expected);
            assert!(output.header().is_none() && output.finalized().is_none());
            let (primary, header) = output.into_slots();
            assert_eq!([(primary.as_ptr(), primary.len()), (header.as_ptr(), header.len())], ids.0);
        } else { unresolved.push(lease); pending_ports.push(port); }
    }
    let admission = admissions.admit(KEY).unwrap();
    let (mut lease, _) = backings.next().unwrap().reserve(&admission);
    let mut port = Port::new(source, KEY, [Delivery::PrimaryFailure]);
    {
        let mut capture = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
        assert_eq!(capture.poll(), Err(CaptureError::ProducerFailed));
        assert_eq!(capture.phase(), CapturePhase::Failed);
    }
    assert_eq!((port.encodes, port.headers, port.finalizations), (1, 0, 0));
    assert!(lease.handback_ordinary().unwrap().primary().is_none());

    for fail_primary in [true, false] {
        let admission = admissions.admit(KEY).unwrap();
        let mut storage = Storage::new(source);
        if fail_primary { storage.primary.truncate(28); } else { storage.header.truncate(28); }
        let (mut lease, ids) = storage.reserve(&admission);
        let mut port = Port::new(source, KEY, if fail_primary { vec![Delivery::Primary] } else { vec![Delivery::Primary, Delivery::Header] });
        {
            let mut capture = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
            if !fail_primary {
                assert!(capture.poll().unwrap());
                assert_eq!(capture.phase(), CapturePhase::Header);
            }
            assert_eq!(capture.poll(), Err(CaptureError::ProducerFailed));
            assert_eq!(capture.phase(), CapturePhase::Failed);
            assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        assert_eq!((port.encodes, port.headers, port.finalizations), (1, usize::from(!fail_primary), 0));
        assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
        let output = lease.handback_ordinary().unwrap();
        assert_eq!(output.primary(), (!fail_primary).then_some(expected));
        assert!(output.header().is_none() && output.finalized().is_none());
        let (primary, header) = output.into_slots();
        assert_eq!([(primary.as_ptr(), primary.len()), (header.as_ptr(), header.len())], ids.0);
        drop((lease, port));
        storage.verify_guards();
    }

    for (finish, error, disposition) in [
        (Finish::OutsideBacking, CaptureError::Finalization(OutputError::OutsideBacking(JpegPart::Final)), LeaseDisposition::Unresolved),
        (Finish::Failed, CaptureError::ProducerFailed, LeaseDisposition::Returnable),
        (Finish::Uncertain, CaptureError::SubmissionUncertain, LeaseDisposition::Unresolved),
    ] {
        let admission = admissions.admit(KEY).unwrap();
        let (mut lease, _) = backings.next().unwrap().reserve(&admission);
        let mut port = Port::ready(source, KEY);
        port.finish = finish;
        {
            let mut capture = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
            assert!(capture.poll().unwrap());
            assert_eq!(capture.poll(), Err(error));
            assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        port.verify_finalized();
        assert_eq!(lease.disposition(), disposition);
        if disposition == LeaseDisposition::Returnable {
            let output = lease.handback_ordinary().unwrap();
            assert!(output.primary().is_some() && output.header().is_some() && output.finalized().is_none());
        } else { unresolved.push(lease); }
    }
    let admission = admissions.admit(KEY).unwrap();
    let (mut lease, ids) = backings.next().unwrap().reserve(&admission);
    let mut port = Port::new(source, KEY, [Delivery::Primary, Delivery::Header, Delivery::DuplicateHeader]);
    {
        let mut capture = application.begin_capture(admission, &mut lease, &mut port, OutputRequest::External).unwrap();
        assert!(capture.poll().unwrap() && capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Ready);
        assert_eq!(capture.poll(), Err(CaptureError::WrongPhase));
        capture.cancel().unwrap();
        assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    port.verify_finalized();
    verify_returned(expected, ids, lease.handback_ordinary().unwrap());
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    assert!(matches!(old_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    assert!(matches!(foreign_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    for lease in &mut unresolved {
        assert_eq!(lease.disposition(), LeaseDisposition::Unresolved);
        assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));
    }
    assert_eq!(profile.pair, PRIOR);
    assert!(profile.writes.is_empty());
    assert_eq!((profile.reads, profile.resets), (0, 0));
    assert!(context.completed.is_none() && !context.advanced && context.one.is_none() && context.two.is_none());
    println!("ordinary producer controls: actual writable requests, old/foreign returns, duplicate notices, malformed results, refusal/uncertainty and cancelled in-flight output; no save or in-flight handback");
}
