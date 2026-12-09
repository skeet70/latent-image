use super::{Guarded, Identity, KEY, PRIOR, PreparedFrame, Profile};
use std::collections::VecDeque;
use xm1_develop_save::still_output::{JpegPart, OutputError, OutputExtent};
use xm1_save_portable::contract::RawStatus;
use xm1_sector_save::{capture_save::{CaptureAdmission, CaptureAdmissionOwner, CaptureError, CaptureOutputLease, CapturePhase, LeaseDisposition,
    ordinary::{CodecResult, DevelopReply, Finalization, HeaderCapability, OrdinaryDevelopPort, PrimaryCapability, ReturnedOutput, Submission}},
    frame_number_delivery::FrameNumberApplication};
use xm1_vendor_protocol::filesystem_runtime::SectorIo;

#[derive(Clone, Copy)]
pub(super) enum Delivery<'owner, 'data> {
    Wait, Primary, Header, PartialPrimary, InvalidPrimary, PrimaryFailure, HeaderFailure,
    WrongPrimary(OutputExtent<'data>),
    OtherPrimary(PrimaryCapability<'owner>, OutputExtent<'data>), OtherHeader(HeaderCapability<'owner>, OutputExtent<'data>),
}

#[derive(Clone, Copy)]
enum Finish { Complete, Missing, Failed, Uncertain }

// Explicit synthetic codec results and prepared scatter descriptor from an
// independently encoded fixture. The stage slices do not establish physical
// compression or relocation boundaries; finalization supplies all three extents.
pub(super) struct Port<'owner, 'data> {
    identity: Identity,
    extents: [OutputExtent<'data>; 3],
    events: VecDeque<Delivery<'owner, 'data>>,
    primary: Option<PrimaryCapability<'owner>>,
    header: Option<HeaderCapability<'owner>>,
    primary_submission: Submission,
    header_submission: Submission,
    finish: Finish,
    finalizations: usize,
}
impl<'owner, 'data> Port<'owner, 'data> {
    pub(super) fn new(guarded: &'data Guarded<'_>, identity: Identity, events: impl IntoIterator<Item = Delivery<'owner, 'data>>) -> Self {
        Self { identity, extents: [guarded.extent(0), guarded.extent(1), guarded.extent(2)], events: events.into_iter().collect(),
            primary: None, header: None, primary_submission: Submission::Accepted, header_submission: Submission::Accepted,
            finish: Finish::Complete, finalizations: 0 }
    }
    pub(super) fn ready(guarded: &'data Guarded<'_>, identity: Identity) -> Self {
        Self::new(guarded, identity, [Delivery::Primary, Delivery::Header])
    }
    pub(super) fn verify_finalized(&self) {
        assert!(self.primary.is_some() && self.header.is_some() && self.events.is_empty());
        assert_eq!(self.finalizations, 1);
    }
}
impl<'owner, 'data> OrdinaryDevelopPort<'owner, 'data, Identity> for Port<'owner, 'data> {
    fn submit_primary(&mut self, identity: &Identity, slot: &'data [u8], reply: PrimaryCapability<'owner>) -> Submission {
        assert_eq!(*identity, self.identity);
        assert!(core::ptr::eq(slot, self.extents[1].storage.unwrap()));
        assert!(self.primary.replace(reply).is_none());
        self.primary_submission
    }
    fn submit_header(&mut self, identity: &Identity, primary: &'data [u8], slot: &'data [u8], reply: HeaderCapability<'owner>) -> Submission {
        assert_eq!(*identity, self.identity);
        assert!(core::ptr::eq(slot, self.extents[2].storage.unwrap()));
        assert!(self.primary.is_some());
        assert!(core::ptr::eq(primary, self.extents[1].bounded().unwrap()));
        assert!(self.header.replace(reply).is_none());
        self.header_submission
    }
    fn receive(&mut self) -> Option<DevelopReply<'owner, 'data>> {
        Some(match self.events.pop_front()? {
            Delivery::Wait => return None,
            Delivery::Primary => self.primary.unwrap().reply(CodecResult::Produced(self.extents[1])),
            Delivery::Header => self.header.unwrap().reply(CodecResult::Produced(self.extents[2])),
            Delivery::PartialPrimary => self.primary.unwrap().reply(CodecResult::Partial),
            Delivery::InvalidPrimary => self.primary.unwrap().reply(CodecResult::Produced(OutputExtent { bytes: u32::MAX, ..self.extents[1] })),
            Delivery::WrongPrimary(extent) => self.primary.unwrap().reply(CodecResult::Produced(extent)),
            Delivery::PrimaryFailure => self.primary.unwrap().reply(CodecResult::Failed),
            Delivery::HeaderFailure => self.header.unwrap().reply(CodecResult::Failed),
            Delivery::OtherPrimary(capability, extent) => capability.reply(CodecResult::Produced(extent)),
            Delivery::OtherHeader(capability, extent) => capability.reply(CodecResult::Produced(extent)),
        })
    }
    fn finalize(&mut self, identity: &Identity, primary: &'data [u8], header: &'data [u8]) -> Finalization<'data> {
        assert_eq!(*identity, self.identity);
        assert!(self.header.is_some());
        assert!(core::ptr::eq(primary, self.extents[1].bounded().unwrap()));
        assert!(core::ptr::eq(header, self.extents[2].bounded().unwrap()));
        self.finalizations += 1;
        match self.finish {
            Finish::Complete => Finalization::Complete { header: self.extents[0], scan: self.extents[1], final_part: self.extents[2] },
            Finish::Missing => Finalization::Complete { header: self.extents[0], scan: self.extents[1], final_part: OutputExtent { storage: None, bytes: 0 } },
            Finish::Failed => Finalization::Failed,
            Finish::Uncertain => Finalization::Uncertain,
        }
    }
}

pub(super) fn reserve<'owner, 'data>(admission: &CaptureAdmission<'owner, Identity>, guarded: &'data Guarded<'_>)
    -> CaptureOutputLease<'owner, 'data, Identity> {
    admission.reserve_output(guarded.extent(1).storage.unwrap(), guarded.extent(2).storage.unwrap())
}

pub(super) fn verify_returned(guarded: &Guarded<'_>, output: ReturnedOutput<'_>) {
    assert!(core::ptr::eq(output.primary_slot, guarded.extent(1).storage.unwrap()));
    assert!(core::ptr::eq(output.header_slot, guarded.extent(2).storage.unwrap()));
    assert!(core::ptr::eq(output.primary.unwrap(), guarded.extent(1).bounded().unwrap()));
    assert!(core::ptr::eq(output.header.unwrap(), guarded.extent(2).bounded().unwrap()));
    guarded.verify_returned(output.finalized.unwrap());
}

pub(super) fn controls<I: SectorIo>(application: &mut FrameNumberApplication<'_, '_, I>, source: &[u8]) {
    let admissions = CaptureAdmissionOwner::new();
    let foreign = CaptureAdmissionOwner::new();
    let mut profile = Profile::new(PRIOR);
    let mut context = PreparedFrame::new(false);
    let no_report = |_| panic!("ordinary codec controls must not submit media work");
    let backings: [Guarded<'_>; 12] = core::array::from_fn(|_| Guarded::new(source));
    let mut backings = backings.iter();
    let mut unresolved = Vec::new();

    let admission = admissions.admit(KEY).unwrap();
    let old_guarded = backings.next().unwrap();
    let mut old_lease = reserve(&admission, old_guarded);
    let mut old = Port::new(old_guarded, KEY, [Delivery::Primary, Delivery::Wait, Delivery::Header]);
    {
        let mut capture = application.begin_capture(admission, &mut old_lease, &mut old).unwrap();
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
    let foreign_guarded = backings.next().unwrap();
    let mut foreign_lease = reserve(&admission, foreign_guarded);
    let mut foreign_port = Port::new(foreign_guarded, KEY, []);
    {
        let mut capture = application.begin_capture(admission, &mut foreign_lease, &mut foreign_port).unwrap();
        assert!(!capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Primary);
    }
    assert_eq!(foreign_lease.disposition(), LeaseDisposition::Unresolved);
    assert!(matches!(foreign_lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));

    let admission = admissions.admit(KEY).unwrap();
    let guarded = backings.next().unwrap();
    let mut lease = reserve(&admission, guarded);
    let mut port = Port::new(guarded, KEY, [Delivery::OtherPrimary(foreign_port.primary.unwrap(), foreign_guarded.extent(1)),
        Delivery::OtherPrimary(old.primary.unwrap(), old_guarded.extent(1)), Delivery::WrongPrimary(old_guarded.extent(1)),
        Delivery::PartialPrimary, Delivery::InvalidPrimary,
        Delivery::Primary, Delivery::Primary, Delivery::OtherHeader(old.header.unwrap(), old_guarded.extent(2)), Delivery::Wait, Delivery::HeaderFailure]);
    {
        let mut capture = application.begin_capture(admission, &mut lease, &mut port).unwrap();
        for error in [CaptureError::WrongIdentity, CaptureError::WrongIdentity, CaptureError::WrongIdentity, CaptureError::IncompleteOutput, CaptureError::IncompleteOutput] {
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
    assert_eq!(lease.disposition(), LeaseDisposition::Returnable);
    let output = lease.handback_ordinary().unwrap();
    assert!(core::ptr::eq(output.primary.unwrap(), guarded.extent(1).bounded().unwrap()));
    assert!(output.header.is_none() && output.finalized.is_none());
    assert!(matches!(lease.handback_ordinary(), Err(CaptureError::LeaseUnavailable)));

    for (submission, error, disposition) in [
        (Submission::Refused, CaptureError::SubmissionRefused, LeaseDisposition::Returnable),
        (Submission::Uncertain, CaptureError::SubmissionUncertain, LeaseDisposition::Unresolved),
    ] {
        let admission = admissions.admit(KEY).unwrap();
        let guarded = backings.next().unwrap();
        let mut lease = reserve(&admission, guarded);
        let mut port = Port::new(guarded, KEY, []);
        port.primary_submission = submission;
        assert!(matches!(application.begin_capture(admission, &mut lease, &mut port), Err(e) if e == error));
        assert!(port.header.is_none() && port.finalizations == 0);
        assert_eq!(lease.disposition(), disposition);
        if disposition == LeaseDisposition::Returnable {
            let output = lease.handback_ordinary().unwrap();
            assert!(output.primary.is_none() && output.header.is_none() && output.finalized.is_none());
        } else { unresolved.push(lease); }

        let admission = admissions.admit(KEY).unwrap();
        let guarded = backings.next().unwrap();
        let mut lease = reserve(&admission, guarded);
        let mut port = Port::new(guarded, KEY, [Delivery::Primary]);
        port.header_submission = submission;
        {
            let mut capture = application.begin_capture(admission, &mut lease, &mut port).unwrap();
            assert_eq!(capture.poll(), Err(error));
            assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        assert_eq!(port.finalizations, 0);
        assert_eq!(lease.disposition(), disposition);
        if disposition == LeaseDisposition::Returnable {
            let output = lease.handback_ordinary().unwrap();
            assert!(output.primary.is_some() && output.header.is_none() && output.finalized.is_none());
        } else { unresolved.push(lease); }
    }
    let admission = admissions.admit(KEY).unwrap();
    let guarded = backings.next().unwrap();
    let mut lease = reserve(&admission, guarded);
    let mut port = Port::new(guarded, KEY, [Delivery::PrimaryFailure]);
    {
        let mut capture = application.begin_capture(admission, &mut lease, &mut port).unwrap();
        assert_eq!(capture.poll(), Err(CaptureError::ProducerFailed));
        assert_eq!(capture.phase(), CapturePhase::Failed);
    }
    assert!(port.header.is_none() && port.finalizations == 0);
    assert!(lease.handback_ordinary().unwrap().primary.is_none());

    for (finish, error, disposition) in [
        (Finish::Missing, CaptureError::Finalization(OutputError::Missing(JpegPart::Final)), LeaseDisposition::Unresolved),
        (Finish::Failed, CaptureError::ProducerFailed, LeaseDisposition::Returnable),
        (Finish::Uncertain, CaptureError::SubmissionUncertain, LeaseDisposition::Unresolved),
    ] {
        let admission = admissions.admit(KEY).unwrap();
        let guarded = backings.next().unwrap();
        let mut lease = reserve(&admission, guarded);
        let mut port = Port::ready(guarded, KEY);
        port.finish = finish;
        {
            let mut capture = application.begin_capture(admission, &mut lease, &mut port).unwrap();
            assert!(capture.poll().unwrap());
            assert_eq!(capture.poll(), Err(error));
            assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
        }
        assert_eq!(port.finalizations, 1);
        assert_eq!(lease.disposition(), disposition);
        if disposition == LeaseDisposition::Returnable {
            let output = lease.handback_ordinary().unwrap();
            assert!(output.primary.is_some() && output.header.is_some() && output.finalized.is_none());
        } else { unresolved.push(lease); }
    }
    let admission = admissions.admit(KEY).unwrap();
    let guarded = backings.next().unwrap();
    let mut lease = reserve(&admission, guarded);
    let mut port = Port::new(guarded, KEY, [Delivery::Primary, Delivery::Header, Delivery::Header]);
    {
        let mut capture = application.begin_capture(admission, &mut lease, &mut port).unwrap();
        assert!(capture.poll().unwrap() && capture.poll().unwrap());
        assert_eq!(capture.phase(), CapturePhase::Ready);
        assert_eq!(capture.poll(), Err(CaptureError::WrongPhase));
        capture.cancel().unwrap();
        assert!(matches!(capture.save(&mut profile, &mut context, no_report, RawStatus(2)), Err(CaptureError::WrongPhase)));
    }
    port.verify_finalized();
    verify_returned(guarded, lease.handback_ordinary().unwrap());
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
    println!("ordinary producer controls: old/foreign/duplicate capabilities, missing/partial/invalid output, submission refusal/uncertainty, header failure and cancellation; no save, no in-flight handback");
}
