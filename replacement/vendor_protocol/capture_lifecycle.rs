//! External ordinary Develop producer boundary.
use super::{CaptureAdmission, CaptureError, CaptureOutputLease, CapturePhase, CaptureSaveObservation,
    CaptureTransaction, LeaseDisposition, ProducerCompletion, ProducerTicket};
use crate::{NumberProfile, frame_number_delivery::FrameNumberApplication};
use core::ptr;
use xm1_develop_save::{Services, still_output::{FinalizedJpeg, JpegPart, OutputError, OutputExtent}};
use xm1_power_lifecycle::capture_output_settings::OrdinaryJpegOutput;
use xm1_save_portable::{contract::RawStatus, session::SessionContext};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::completion::MediaReport};

#[path = "capture_cpu_jpeg.rs"]
pub mod cpu_jpeg;

struct Slot<'data> {
    storage: &'data mut [u8],
    bytes: u32,
}
impl<'data> Slot<'data> {
    fn new(storage: &'data mut [u8]) -> Self { Self { storage, bytes: 0 } }
    fn id(&self) -> *const [u8] { ptr::from_ref(&*self.storage) }
    fn data(&self) -> &[u8] { &self.storage[..self.bytes as usize] }
    fn valid(&self, bytes: u32) -> bool {
        bytes != 0 && usize::try_from(bytes).is_ok_and(|length| length <= self.storage.len())
    }
}

pub(super) struct StageOutputs<'data> {
    pub(super) pending: bool,
    primary_id: *const [u8],
    header_id: *const [u8],
    primary: Option<Slot<'data>>,
    header: Option<Slot<'data>>,
    scatter: Option<Scatter>,
}
impl StageOutputs<'_> {
    pub(super) fn descriptor(&self) -> FinalizedJpeg<'_> {
        self.scatter.unwrap().checked(self.primary.as_ref().unwrap().data(), self.header.as_ref().unwrap().data()).unwrap()
    }
}

pub struct ReturnedOutput<'data>(StageOutputs<'data>);
impl<'data> ReturnedOutput<'data> {
    pub fn primary(&self) -> Option<&[u8]> { self.0.primary.as_ref().filter(|slot| slot.bytes != 0).map(Slot::data) }
    pub fn header(&self) -> Option<&[u8]> { self.0.header.as_ref().filter(|slot| slot.bytes != 0).map(Slot::data) }
    pub fn finalized(&self) -> Option<FinalizedJpeg<'_>> { self.0.scatter.map(|_| self.0.descriptor()) }
    pub fn into_slots(self) -> (&'data mut [u8], &'data mut [u8]) {
        (self.0.primary.unwrap().storage, self.0.header.unwrap().storage)
    }
}

impl<'owner, K: Clone> CaptureAdmission<'owner, K> {
    pub fn reserve_output<'data>(&self, primary: &'data mut [u8], header: &'data mut [u8]) -> CaptureOutputLease<'owner, 'data, K> {
        let (primary, header) = (Slot::new(primary), Slot::new(header));
        CaptureOutputLease { ticket: self.ticket, identity: self.identity.clone(), output: None,
            disposition: LeaseDisposition::Offered, ordinary: Some(StageOutputs {
                pending: false, primary_id: primary.id(), header_id: header.id(),
                primary: Some(primary), header: Some(header), scatter: None,
            }) }
    }
}

impl<'data, K> CaptureOutputLease<'_, 'data, K> {
    pub fn handback_ordinary(&mut self) -> Result<ReturnedOutput<'data>, CaptureError> {
        if !matches!(self.disposition, LeaseDisposition::Offered | LeaseDisposition::Returnable) {
            return Err(CaptureError::LeaseUnavailable);
        }
        let outputs = self.ordinary.take().ok_or(CaptureError::LeaseUnavailable)?;
        self.disposition = LeaseDisposition::Returned;
        Ok(ReturnedOutput(outputs))
    }
}

pub enum Submission<R> { Accepted, Refused(R), Uncertain }
#[derive(Clone, Copy)]
pub enum CodecResult { Produced(u32), Failed }

#[derive(Clone, Copy)]
pub struct PrimaryNotice<'owner>(ProducerTicket<'owner>);
#[derive(Clone, Copy)]
pub struct HeaderNotice<'owner>(ProducerTicket<'owner>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputRequest {
    External,
    Configured(OrdinaryJpegOutput),
}

/// A producer may retain a request across polls, but cannot clone the writable
/// backing or return a completed result without surrendering the request.
pub struct PrimaryRequest<'owner, 'data> {
    ticket: ProducerTicket<'owner>,
    slot: Slot<'data>,
    output: OutputRequest,
}
impl<'owner, 'data> PrimaryRequest<'owner, 'data> {
    pub fn output(&self) -> OutputRequest { self.output }
    pub fn storage(&mut self) -> &mut [u8] { self.slot.storage }
    pub fn notice(&self) -> PrimaryNotice<'owner> { PrimaryNotice(self.ticket) }
    pub fn complete(self, result: CodecResult) -> DevelopReply<'owner, 'data> { DevelopReply::Primary(self, result) }
}

pub struct HeaderRequest<'owner, 'data> {
    ticket: ProducerTicket<'owner>,
    primary: Slot<'data>,
    header: Slot<'data>,
}
impl<'owner, 'data> HeaderRequest<'owner, 'data> {
    pub fn buffers(&mut self) -> (&[u8], &mut [u8]) { (self.primary.data(), self.header.storage) }
    pub fn notice(&self) -> HeaderNotice<'owner> { HeaderNotice(self.ticket) }
    pub fn complete(self, result: CodecResult) -> DevelopReply<'owner, 'data> { DevelopReply::Header(self, result) }
}

pub enum DevelopReply<'owner, 'data> {
    Primary(PrimaryRequest<'owner, 'data>, CodecResult),
    Header(HeaderRequest<'owner, 'data>, CodecResult),
    PrimaryPartial(PrimaryNotice<'owner>),
    HeaderPartial(HeaderNotice<'owner>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage { Primary, Header }
#[derive(Clone, Copy)]
pub struct PartRange { pub stage: Stage, pub offset: u32, pub bytes: u32 }
#[derive(Clone, Copy)]
pub struct Scatter { pub header: PartRange, pub scan: PartRange, pub final_part: PartRange }
impl Scatter {
    fn checked<'a>(self, primary: &'a [u8], header: &'a [u8]) -> Result<FinalizedJpeg<'a>, OutputError> {
        let extent = |range: PartRange, part| {
            let bytes = match range.stage { Stage::Primary => primary, Stage::Header => header };
            let offset = usize::try_from(range.offset).map_err(|_| OutputError::OutsideBacking(part))?;
            let storage = bytes.get(offset..).ok_or(OutputError::OutsideBacking(part))?;
            Ok(OutputExtent { storage: Some(storage), bytes: range.bytes })
        };
        FinalizedJpeg::checked(extent(self.header, JpegPart::Header)?, extent(self.scan, JpegPart::Scan)?, extent(self.final_part, JpegPart::Final)?)
    }
}

pub enum Finalization { Complete(Scatter), Failed, Uncertain }

/// Refusal must return the original request; acceptance or uncertainty may
/// retain it. `reject` returns a nonmatching or malformed delivery to its
/// producer, never to the current capture's backing owner.
pub trait OrdinaryDevelopPort<'owner, 'data, K> {
    fn submit_primary(&mut self, identity: &K, request: PrimaryRequest<'owner, 'data>) -> Submission<PrimaryRequest<'owner, 'data>>;
    fn submit_header(&mut self, identity: &K, request: HeaderRequest<'owner, 'data>) -> Submission<HeaderRequest<'owner, 'data>>;
    fn receive(&mut self) -> Option<DevelopReply<'owner, 'data>>;
    fn reject(&mut self, reply: DevelopReply<'owner, 'data>);
    fn finalize(&mut self, identity: &K, primary: &[u8], header: &[u8]) -> Finalization;
}

pub struct OrdinaryCapture<'app, 'w, 'a, 'owner, 'lease, 'data, I: SectorIo, K, B> {
    application: &'app mut FrameNumberApplication<'w, 'a, I>,
    backend: &'app mut B,
    transaction: CaptureTransaction<'owner, 'lease, 'data, K>,
}

impl<'w, 'a, I: SectorIo> FrameNumberApplication<'w, 'a, I> {
    pub fn begin_capture<'app, 'owner, 'lease, 'data, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>>(
        &'app mut self, admission: CaptureAdmission<'owner, K>,
        lease: &'lease mut CaptureOutputLease<'owner, 'data, K>, backend: &'app mut B, output: OutputRequest,
    ) -> Result<OrdinaryCapture<'app, 'w, 'a, 'owner, 'lease, 'data, I, K, B>, CaptureError> {
        let mut transaction = CaptureTransaction::from_admitted(admission);
        transaction.check(lease.ticket, &lease.identity, CapturePhase::Primary)?;
        if lease.disposition != LeaseDisposition::Offered || lease.ordinary.is_none() {
            return Err(CaptureError::LeaseUnavailable);
        }
        lease.disposition = LeaseDisposition::Held;
        transaction.lease = Some(lease);
        let mut capture = OrdinaryCapture { application: self, backend, transaction };
        let ticket = capture.transaction.ticket;
        let outputs = capture.outputs();
        outputs.pending = true;
        let request = PrimaryRequest { ticket, slot: outputs.primary.take().unwrap(), output };
        match capture.backend.submit_primary(&capture.transaction.identity, request) {
            Submission::Accepted => Ok(capture),
            Submission::Uncertain => Err(capture.uncertain()),
            Submission::Refused(request) => {
                capture.receive_primary(request, CodecResult::Failed, CaptureError::SubmissionRefused)?;
                unreachable!()
            }
        }
    }
}

impl<'owner, 'data, I: SectorIo, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>>
    OrdinaryCapture<'_, '_, '_, 'owner, '_, 'data, I, K, B> {
    pub fn phase(&self) -> CapturePhase { self.transaction.phase() }

    fn outputs(&mut self) -> &mut StageOutputs<'data> {
        self.transaction.lease.as_deref_mut().unwrap().ordinary.as_mut().unwrap()
    }

    fn uncertain(&mut self) -> CaptureError {
        self.transaction.phase = CapturePhase::Unresolved;
        CaptureError::SubmissionUncertain
    }

    fn check_primary(&mut self, request: &PrimaryRequest<'_, '_>, result: CodecResult) -> Result<(), CaptureError> {
        self.transaction.check_ticket(request.ticket, CapturePhase::Primary)?;
        let outputs = self.outputs();
        if !ptr::eq(outputs.primary_id, request.slot.id()) { return Err(CaptureError::WrongIdentity); }
        if let CodecResult::Produced(bytes) = result {
            if !request.slot.valid(bytes) { return Err(CaptureError::IncompleteOutput); }
        }
        Ok(())
    }

    fn check_header(&mut self, request: &HeaderRequest<'_, '_>, result: CodecResult) -> Result<(), CaptureError> {
        self.transaction.check_ticket(request.ticket, CapturePhase::Header)?;
        let outputs = self.outputs();
        if !ptr::eq(outputs.primary_id, request.primary.id()) || !ptr::eq(outputs.header_id, request.header.id()) {
            return Err(CaptureError::WrongIdentity);
        }
        if let CodecResult::Produced(bytes) = result {
            if !request.header.valid(bytes) { return Err(CaptureError::IncompleteOutput); }
        }
        Ok(())
    }

    fn receive_primary(&mut self, mut request: PrimaryRequest<'owner, 'data>, result: CodecResult, failure: CaptureError) -> Result<(), CaptureError> {
        if let Err(error) = self.check_primary(&request, result) {
            self.backend.reject(request.complete(result));
            return Err(error);
        }
        let outputs = self.outputs();
        outputs.pending = false;
        match result {
            CodecResult::Failed => {
                outputs.primary = Some(request.slot);
                self.transaction.complete_stage(ProducerCompletion::Failed);
                Err(failure)
            }
            CodecResult::Produced(bytes) => {
                request.slot.bytes = bytes;
                outputs.pending = true;
                let header = HeaderRequest { ticket: request.ticket, primary: request.slot, header: outputs.header.take().unwrap() };
                self.transaction.complete_stage(ProducerCompletion::Succeeded);
                match self.backend.submit_header(&self.transaction.identity, header) {
                    Submission::Accepted => Ok(()),
                    Submission::Refused(request) => self.receive_header(request, CodecResult::Failed, CaptureError::SubmissionRefused),
                    Submission::Uncertain => Err(self.uncertain()),
                }
            }
        }
    }

    fn receive_header(&mut self, mut request: HeaderRequest<'owner, 'data>, result: CodecResult, failure: CaptureError) -> Result<(), CaptureError> {
        if let Err(error) = self.check_header(&request, result) {
            self.backend.reject(request.complete(result));
            return Err(error);
        }
        let outputs = self.outputs();
        outputs.pending = false;
        match result {
            CodecResult::Failed => {
                outputs.primary = Some(request.primary);
                outputs.header = Some(request.header);
                self.transaction.complete_stage(ProducerCompletion::Failed);
                Err(failure)
            }
            CodecResult::Produced(bytes) => {
                request.header.bytes = bytes;
                self.transaction.complete_stage(ProducerCompletion::Succeeded);
                let outputs = self.outputs();
                outputs.primary = Some(request.primary);
                outputs.header = Some(request.header);
                outputs.pending = true;
                let outputs = self.transaction.lease.as_deref_mut().unwrap().ordinary.as_mut().unwrap();
                let primary = outputs.primary.as_ref().unwrap().data();
                let header = outputs.header.as_ref().unwrap().data();
                match self.backend.finalize(&self.transaction.identity, primary, header) {
                    Finalization::Complete(scatter) => {
                        if let Err(error) = scatter.checked(primary, header) {
                            self.transaction.phase = CapturePhase::Unresolved;
                            return Err(CaptureError::Finalization(error));
                        }
                        outputs.scatter = Some(scatter);
                        outputs.pending = false;
                        self.transaction.phase = CapturePhase::Ready;
                        Ok(())
                    }
                    Finalization::Failed => {
                        outputs.pending = false;
                        self.transaction.phase = CapturePhase::Failed;
                        Err(CaptureError::ProducerFailed)
                    }
                    Finalization::Uncertain => Err(self.uncertain()),
                }
            }
        }
    }

    pub fn poll(&mut self) -> Result<bool, CaptureError> {
        let Some(reply) = self.backend.receive() else { return Ok(false); };
        match reply {
            DevelopReply::Primary(request, result) => self.receive_primary(request, result, CaptureError::ProducerFailed)?,
            DevelopReply::Header(request, result) => self.receive_header(request, result, CaptureError::ProducerFailed)?,
            DevelopReply::PrimaryPartial(notice) => {
                self.transaction.check_ticket(notice.0, CapturePhase::Primary)?;
                return Err(CaptureError::IncompleteOutput);
            }
            DevelopReply::HeaderPartial(notice) => {
                self.transaction.check_ticket(notice.0, CapturePhase::Header)?;
                return Err(CaptureError::IncompleteOutput);
            }
        }
        Ok(true)
    }

    pub fn cancel(&mut self) -> Result<(), CaptureError> { self.transaction.cancel() }

    pub fn save<P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, profile: &mut P, context: &mut C, report: R, cached_status: RawStatus,
    ) -> Result<CaptureSaveObservation, CaptureError> {
        self.application.save_capture(&mut self.transaction, profile, context, report, cached_status)
    }

    pub fn save_and_consume<P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport),
        A: FnMut(xm1_vendor_protocol::playback_browse::PhotoReadOperation) -> bool, F: FnMut(&[u8])>(
        &mut self, profile: &mut P, context: &mut C, report: R, cached_status: RawStatus,
        inspection: crate::frame_number_delivery::CaptureInspection<'_, A, F>,
    ) -> Result<crate::frame_number_delivery::CapturePlaybackObservation, CaptureError> {
        self.application.save_and_consume_capture(&mut self.transaction, profile, context, report, cached_status, inspection)
    }
}
