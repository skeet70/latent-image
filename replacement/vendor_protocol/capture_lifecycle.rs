//! Ordinary Develop submission and received-output boundary. The codec and
//! finalizer are external producers; only their matched results advance the
//! existing capture transaction.
use super::{CaptureAdmission, CaptureError, CaptureOutputLease, CapturePhase, CaptureSaveObservation,
    CaptureTransaction, LeaseDisposition, ProducerCompletion, ProducerTicket};
use crate::{NumberProfile, frame_number_delivery::FrameNumberApplication};
use core::ptr;
use xm1_develop_save::{Services, still_output::{FinalizedJpeg, OutputExtent}};
use xm1_save_portable::{contract::RawStatus, session::SessionContext};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::completion::MediaReport};

pub(super) struct StageOutputs<'data> {
    pub(super) pending: bool,
    primary_slot: &'data [u8],
    header_slot: &'data [u8],
    primary: Option<&'data [u8]>,
    header: Option<&'data [u8]>,
}

pub struct ReturnedOutput<'data> {
    pub primary_slot: &'data [u8],
    pub header_slot: &'data [u8],
    pub primary: Option<&'data [u8]>,
    pub header: Option<&'data [u8]>,
    pub finalized: Option<FinalizedJpeg<'data>>,
}

impl<'owner, K: Clone> CaptureAdmission<'owner, K> {
    pub fn reserve_output<'data>(&self, primary_slot: &'data [u8], header_slot: &'data [u8]) -> CaptureOutputLease<'owner, 'data, K> {
        CaptureOutputLease { ticket: self.ticket, identity: self.identity.clone(), output: None,
            disposition: LeaseDisposition::Offered, ordinary: Some(StageOutputs {
                pending: false, primary_slot, header_slot, primary: None, header: None,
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
        Ok(ReturnedOutput { primary_slot: outputs.primary_slot, header_slot: outputs.header_slot,
            primary: outputs.primary, header: outputs.header, finalized: self.output.take() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission { Accepted, Refused, Uncertain }

pub enum CodecResult<'data> {
    Produced(OutputExtent<'data>),
    Failed,
    Partial,
}

#[derive(Clone, Copy)]
struct ReplyKey<'owner> {
    ticket: ProducerTicket<'owner>,
    slot: *const (),
}

// Distinct capabilities bind replies to the actual admitted submission and
// its held lease slot. A transport can deliver a duplicate, but cannot mint
// a capability for another stage or admission.
#[derive(Clone, Copy)]
pub struct PrimaryCapability<'owner>(ReplyKey<'owner>);
#[derive(Clone, Copy)]
pub struct HeaderCapability<'owner>(ReplyKey<'owner>);

pub struct PrimaryReply<'owner, 'data>(ReplyKey<'owner>, CodecResult<'data>);
pub struct HeaderReply<'owner, 'data>(ReplyKey<'owner>, CodecResult<'data>);
pub enum DevelopReply<'owner, 'data> {
    Primary(PrimaryReply<'owner, 'data>),
    Header(HeaderReply<'owner, 'data>),
}
impl<'owner> PrimaryCapability<'owner> {
    pub fn reply<'data>(self, result: CodecResult<'data>) -> DevelopReply<'owner, 'data> {
        DevelopReply::Primary(PrimaryReply(self.0, result))
    }
}
impl<'owner> HeaderCapability<'owner> {
    pub fn reply<'data>(self, result: CodecResult<'data>) -> DevelopReply<'owner, 'data> {
        DevelopReply::Header(HeaderReply(self.0, result))
    }
}

pub enum Finalization<'data> {
    Complete { header: OutputExtent<'data>, scan: OutputExtent<'data>, final_part: OutputExtent<'data> },
    Failed,
    Uncertain,
}

/// The producer retains backing until the same capture lease is handed back.
/// `Failed` is a retired result; partial or uncertain delivery does not
/// establish producer retirement. Finalization supplies its actual scatter
/// descriptor, rather than assuming that compression outputs concatenate.
pub trait OrdinaryDevelopPort<'owner, 'data, K> {
    fn submit_primary(&mut self, identity: &K, slot: &'data [u8], reply: PrimaryCapability<'owner>) -> Submission;
    fn submit_header(&mut self, identity: &K, primary: &'data [u8], slot: &'data [u8], reply: HeaderCapability<'owner>) -> Submission;
    fn receive(&mut self) -> Option<DevelopReply<'owner, 'data>>;
    fn finalize(&mut self, identity: &K, primary: &'data [u8], header: &'data [u8]) -> Finalization<'data>;
}

pub struct OrdinaryCapture<'app, 'w, 'a, 'owner, 'lease, 'data, I: SectorIo, K, B> {
    application: &'app mut FrameNumberApplication<'w, 'a, I>,
    backend: &'app mut B,
    transaction: CaptureTransaction<'owner, 'lease, 'data, K>,
}

impl<'w, 'a, I: SectorIo> FrameNumberApplication<'w, 'a, I> {
    pub fn begin_capture<'app, 'owner, 'lease, 'data, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>>(
        &'app mut self, admission: CaptureAdmission<'owner, K>,
        lease: &'lease mut CaptureOutputLease<'owner, 'data, K>, backend: &'app mut B,
    ) -> Result<OrdinaryCapture<'app, 'w, 'a, 'owner, 'lease, 'data, I, K, B>, CaptureError> {
        let mut transaction = CaptureTransaction::from_admitted(admission);
        transaction.check(lease.ticket, &lease.identity, CapturePhase::Primary)?;
        if lease.disposition != LeaseDisposition::Offered || lease.ordinary.is_none() {
            return Err(CaptureError::LeaseUnavailable);
        }
        lease.disposition = LeaseDisposition::Held;
        transaction.lease = Some(lease);
        let mut capture = OrdinaryCapture { application: self, backend, transaction };
        let reply = PrimaryCapability(capture.pending());
        let slot = capture.outputs().primary_slot;
        let submission = capture.backend.submit_primary(&capture.transaction.identity, slot, reply);
        capture.submitted(submission)?;
        Ok(capture)
    }
}

impl<'owner, 'data, I: SectorIo, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>>
    OrdinaryCapture<'_, '_, '_, 'owner, '_, 'data, I, K, B> {
    pub fn phase(&self) -> CapturePhase { self.transaction.phase() }

    fn outputs(&mut self) -> &mut StageOutputs<'data> {
        self.transaction.lease.as_deref_mut().unwrap().ordinary.as_mut().unwrap()
    }

    fn pending(&mut self) -> ReplyKey<'owner> {
        let lease = self.transaction.lease.as_deref_mut().unwrap();
        lease.ordinary.as_mut().unwrap().pending = true;
        ReplyKey { ticket: self.transaction.ticket, slot: ptr::from_ref(&*lease).cast() }
    }

    fn submitted(&mut self, submission: Submission) -> Result<(), CaptureError> {
        match submission {
            Submission::Accepted => Ok(()),
            Submission::Refused => {
                self.outputs().pending = false;
                self.transaction.complete_stage(ProducerCompletion::Failed);
                Err(CaptureError::SubmissionRefused)
            }
            Submission::Uncertain => {
                self.transaction.phase = CapturePhase::Unresolved;
                Err(CaptureError::SubmissionUncertain)
            }
        }
    }

    fn accept(&mut self, key: ReplyKey<'_>, phase: CapturePhase, result: CodecResult<'data>) -> Result<&'data [u8], CaptureError> {
        self.transaction.check_ticket(key.ticket, phase)?;
        let lease = self.transaction.lease.as_deref().unwrap();
        if !ptr::eq(key.slot, ptr::from_ref(lease).cast()) { return Err(CaptureError::WrongIdentity); }
        let outputs = self.outputs();
        if !outputs.pending { return Err(CaptureError::WrongPhase); }
        let bytes = match result {
            CodecResult::Partial => return Err(CaptureError::IncompleteOutput),
            CodecResult::Failed => {
                outputs.pending = false;
                self.transaction.complete_stage(ProducerCompletion::Failed);
                return Err(CaptureError::ProducerFailed);
            }
            CodecResult::Produced(extent) => {
                let slot = match phase {
                    CapturePhase::Primary => outputs.primary_slot,
                    CapturePhase::Header => outputs.header_slot,
                    _ => unreachable!(),
                };
                let bytes = extent.bounded().map_err(|_| CaptureError::IncompleteOutput)?;
                if !ptr::eq(extent.storage.unwrap(), slot) { return Err(CaptureError::WrongIdentity); }
                bytes
            }
        };
        outputs.pending = false;
        match phase {
            CapturePhase::Primary => outputs.primary = Some(bytes),
            CapturePhase::Header => outputs.header = Some(bytes),
            _ => unreachable!(),
        }
        self.transaction.complete_stage(ProducerCompletion::Succeeded);
        Ok(bytes)
    }

    pub fn poll(&mut self) -> Result<bool, CaptureError> {
        let Some(reply) = self.backend.receive() else { return Ok(false); };
        match reply {
            DevelopReply::Primary(PrimaryReply(key, result)) => {
                let primary = self.accept(key, CapturePhase::Primary, result)?;
                let capability = HeaderCapability(self.pending());
                let slot = self.outputs().header_slot;
                let submission = self.backend.submit_header(&self.transaction.identity, primary, slot, capability);
                self.submitted(submission)?;
            }
            DevelopReply::Header(HeaderReply(key, result)) => {
                let header = self.accept(key, CapturePhase::Header, result)?;
                let primary = self.outputs().primary.unwrap();
                self.outputs().pending = true;
                match self.backend.finalize(&self.transaction.identity, primary, header) {
                    Finalization::Complete { header, scan, final_part } => {
                        let output = match FinalizedJpeg::checked(header, scan, final_part) {
                            Ok(output) => output,
                            Err(error) => {
                                self.transaction.phase = CapturePhase::Unresolved;
                                return Err(CaptureError::Finalization(error));
                            }
                        };
                        self.outputs().pending = false;
                        self.transaction.lease.as_deref_mut().unwrap().output = Some(output);
                        self.transaction.phase = CapturePhase::Ready;
                    }
                    Finalization::Failed => {
                        self.outputs().pending = false;
                        self.transaction.phase = CapturePhase::Failed;
                        return Err(CaptureError::ProducerFailed);
                    }
                    Finalization::Uncertain => {
                        self.transaction.phase = CapturePhase::Unresolved;
                        return Err(CaptureError::SubmissionUncertain);
                    }
                }
            }
        }
        Ok(true)
    }

    pub fn cancel(&mut self) -> Result<(), CaptureError> { self.transaction.cancel() }

    pub fn save<P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, profile: &mut P, context: &mut C, report: R, cached_status: RawStatus,
    ) -> Result<CaptureSaveObservation, CaptureError> {
        self.transaction.save(&mut self.application.numbering_owner(profile), context, report, cached_status)
    }

    pub fn save_and_consume<P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport),
        A: FnMut(xm1_vendor_protocol::playback_browse::PhotoReadOperation) -> bool, F: FnMut(&[u8])>(
        &mut self, profile: &mut P, context: &mut C, report: R, cached_status: RawStatus,
        inspection: crate::frame_number_delivery::CaptureInspection<'_, A, F>,
    ) -> Result<crate::frame_number_delivery::CapturePlaybackObservation, CaptureError> {
        self.application.save_and_consume_capture(&mut self.transaction, profile, context, report, cached_status, inspection)
    }
}
