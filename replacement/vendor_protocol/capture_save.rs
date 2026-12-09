//! Application side of the ordinary still producer boundary. Device delivery
//! must provide an admitted operation identity, matched completions and final
//! immutable extents; media-permit events alone are not output completion.
use core::{cell::Cell, ptr};
use super::{NumberProfile, NumberedSaveOwner, NumberingError, SectorSaveError, SelectedPath};
use xm1_develop_save::{SaveRequest, Services, still_output::{FinalizedJpeg, OutputError}};
use xm1_power_lifecycle::capture_output_settings::{MissingProjection, UnsupportedOutput};
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::{SessionContext, SessionError}};
use xm1_vendor_protocol::{filesystem_file_cpu::FileHandle, filesystem_runtime::SectorIo, filesystem_worker::completion::MediaReport};

#[path = "capture_lifecycle.rs"]
pub mod ordinary;

/// Independent identities supplied by the real admission/producer owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureIdentity<F, P, O> { pub frame: F, pub permission: P, pub operation: O }

/// Mounted application owner of admission generations. The real permission
/// consumer calls `admit` only after accepting the external admission; a
/// matching frame/permit/operation label alone is not a fresh admission.
pub struct CaptureAdmissionOwner {
    generation: Cell<u64>,
}
impl CaptureAdmissionOwner {
    pub const fn new() -> Self { Self { generation: Cell::new(0) } }

    pub fn admit<K>(&self, identity: K) -> Result<CaptureAdmission<'_, K>, AdmissionError> {
        let generation = self.generation.get().checked_add(1).ok_or(AdmissionError::Exhausted)?;
        self.generation.set(generation);
        Ok(CaptureAdmission { ticket: ProducerTicket { owner: self, generation }, identity })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError { Exhausted }

/// A producer delivery ticket can accompany several completion stages, but
/// only the original, non-cloneable admission can start a transaction.
#[derive(Clone, Copy)]
pub struct ProducerTicket<'owner> {
    owner: &'owner CaptureAdmissionOwner,
    generation: u64,
}
impl ProducerTicket<'_> {
    fn matches(self, other: ProducerTicket<'_>) -> bool {
        ptr::eq(self.owner, other.owner) && self.generation == other.generation
    }
}

#[must_use]
pub struct CaptureAdmission<'owner, K> {
    ticket: ProducerTicket<'owner>,
    identity: K,
}
impl<'owner, K> CaptureAdmission<'owner, K> {
    pub fn producer_ticket(&self) -> ProducerTicket<'owner> { self.ticket }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProducerCompletion { Succeeded, Failed }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturePhase { Primary, Header, Finalization, Ready, Failed, Cancelled, Finished, Unresolved }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseDisposition { Offered, Held, Returnable, Unresolved, Returned }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    WrongIdentity, WrongPhase, LeaseUnavailable, Numbering(NumberingError),
    SubmissionRefused, SubmissionUncertain, ProducerFailed, IncompleteOutput, Finalization(OutputError),
    MissingAppliedOutput, OutputProjection(MissingProjection), UnsupportedOutput(UnsupportedOutput),
}

/// The producer keeps this slot across facade and transaction lifetimes. It
/// must not reclaim its backing except through `handback`: ending a Rust
/// borrow does not acknowledge release of a physical producer buffer.
#[must_use]
pub struct CaptureOutputLease<'owner, 'data, K> {
    ticket: ProducerTicket<'owner>,
    identity: K,
    output: Option<FinalizedJpeg<'data>>,
    disposition: LeaseDisposition,
    ordinary: Option<ordinary::StageOutputs<'data>>,
}
impl<'owner, 'data, K> CaptureOutputLease<'owner, 'data, K> {
    pub fn offer(ticket: ProducerTicket<'owner>, identity: K, output: FinalizedJpeg<'data>) -> Self {
        Self { ticket, identity, output: Some(output), disposition: LeaseDisposition::Offered, ordinary: None }
    }
    pub fn disposition(&self) -> LeaseDisposition { self.disposition }
    /// An unaccepted offer is still the producer's; a held or unresolved lease
    /// cannot be taken back, even after the capture facade has gone away.
    pub fn handback(&mut self) -> Result<FinalizedJpeg<'data>, CaptureError> {
        if self.ordinary.is_some() || !matches!(self.disposition, LeaseDisposition::Offered | LeaseDisposition::Returnable) {
            return Err(CaptureError::LeaseUnavailable);
        }
        self.disposition = LeaseDisposition::Returned;
        Ok(self.output.take().unwrap())
    }

    fn retire(&mut self) {
        self.disposition = if self.ordinary.as_ref().is_some_and(|output| output.pending) {
            LeaseDisposition::Unresolved
        } else {
            LeaseDisposition::Returnable
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedPath([u8; 29]);
impl SavedPath {
    fn from_session(path: &str) -> Self {
        let mut text = [0; 29];
        text.copy_from_slice(path.as_bytes());
        Self(text)
    }
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.0).unwrap() }
}

/// Actual save-session observations, distinct from producer completion and lease return.
#[derive(Debug)]
pub struct CaptureSaveObservation {
    pub selected: SelectedPath,
    pub result: Result<i32, SessionError<SectorSaveError>>,
    pub completion: Option<i32>,
    pub saved_path: Option<SavedPath>,
    pub last_completion: Option<WorkerCompletion<FileHandle>>,
    pub registered: bool,
    pub handle: Option<FileHandle>,
    pub cancel_finished: bool,
}

/// One admitted ordinary two-stage mode-zero, bank-zero JPEG operation.
/// Primary compression precedes header compression; skip-primary, compact
/// and secondary lanes require a separate producer contract.
pub struct CaptureTransaction<'owner, 'lease, 'data, K> {
    ticket: ProducerTicket<'owner>,
    identity: K,
    phase: CapturePhase,
    lease: Option<&'lease mut CaptureOutputLease<'owner, 'data, K>>,
}
impl<'owner, 'lease, 'data, K: PartialEq> CaptureTransaction<'owner, 'lease, 'data, K> {
    pub fn from_admitted(admission: CaptureAdmission<'owner, K>) -> Self {
        Self { ticket: admission.ticket, identity: admission.identity, phase: CapturePhase::Primary, lease: None }
    }
    pub fn phase(&self) -> CapturePhase { self.phase }
    fn check(&self, ticket: ProducerTicket<'_>, identity: &K, phase: CapturePhase) -> Result<(), CaptureError> {
        if &self.identity != identity { return Err(CaptureError::WrongIdentity); }
        self.check_ticket(ticket, phase)
    }
    fn check_ticket(&self, ticket: ProducerTicket<'_>, phase: CapturePhase) -> Result<(), CaptureError> {
        if !self.ticket.matches(ticket) { return Err(CaptureError::WrongIdentity); }
        if self.phase != phase { return Err(CaptureError::WrongPhase); }
        Ok(())
    }
    fn complete_stage(&mut self, completion: ProducerCompletion) {
        self.phase = match (self.phase, completion) {
            (CapturePhase::Primary, ProducerCompletion::Succeeded) => CapturePhase::Header,
            (CapturePhase::Header, ProducerCompletion::Succeeded) => CapturePhase::Finalization,
            (_, ProducerCompletion::Failed) => CapturePhase::Failed,
            _ => unreachable!(),
        };
    }
    pub fn primary_completed(&mut self, ticket: ProducerTicket<'_>, identity: &K, completion: ProducerCompletion) -> Result<(), CaptureError> {
        self.check(ticket, identity, CapturePhase::Primary)?;
        self.complete_stage(completion);
        Ok(())
    }
    pub fn header_completed(&mut self, ticket: ProducerTicket<'_>, identity: &K, completion: ProducerCompletion) -> Result<(), CaptureError> {
        self.check(ticket, identity, CapturePhase::Header)?;
        self.complete_stage(completion);
        Ok(())
    }
    pub fn finalization_failed(&mut self, ticket: ProducerTicket<'_>, identity: &K) -> Result<(), CaptureError> {
        self.check(ticket, identity, CapturePhase::Finalization)?;
        self.phase = CapturePhase::Failed;
        Ok(())
    }
    pub fn finalized(&mut self, lease: &'lease mut CaptureOutputLease<'owner, 'data, K>) -> Result<(), CaptureError> {
        self.check(lease.ticket, &lease.identity, CapturePhase::Finalization)?;
        if lease.ordinary.is_some() || lease.disposition != LeaseDisposition::Offered { return Err(CaptureError::LeaseUnavailable); }
        lease.disposition = LeaseDisposition::Held;
        self.lease = Some(lease);
        self.phase = CapturePhase::Ready;
        Ok(())
    }
    pub fn cancel(&mut self) -> Result<(), CaptureError> {
        match self.phase {
            CapturePhase::Primary | CapturePhase::Header | CapturePhase::Finalization | CapturePhase::Ready => (),
            _ => return Err(CaptureError::WrongPhase),
        }
        if let Some(lease) = self.lease.take() { lease.retire(); }
        self.phase = CapturePhase::Cancelled;
        Ok(())
    }

    pub fn save<I: SectorIo, P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport), S: core::borrow::BorrowMut<super::NumberedSaveState>>(
        &mut self, owner: &mut NumberedSaveOwner<'_, '_, I, P, S>, context: &mut C, report: R,
        cached_status: RawStatus,
    ) -> Result<CaptureSaveObservation, CaptureError> {
        if self.phase != CapturePhase::Ready { return Err(CaptureError::WrongPhase); }
        let lease = self.lease.take().unwrap();
        let selected = match owner.select() {
            Ok(selected) => selected,
            Err(error) => {
                lease.disposition = LeaseDisposition::Returnable;
                self.phase = CapturePhase::Failed;
                return Err(CaptureError::Numbering(error));
            }
        };
        let ordinary_output;
        let output = if let Some(stages) = &lease.ordinary {
            ordinary_output = stages.descriptor();
            &ordinary_output
        } else {
            lease.output.as_ref().unwrap()
        };
        let (session, result) = match owner.save_prepared(&selected, output.buffers(), context,
            report, SaveRequest::Primary, DescriptorBank::BANK0, StorageVariant::Direct, cached_status) {
            Ok(value) => value,
            Err(error) => {
                lease.disposition = LeaseDisposition::Returnable;
                self.phase = CapturePhase::Failed;
                return Err(CaptureError::Numbering(error));
            }
        };
        let observation = CaptureSaveObservation {
            selected, result, completion: session.result(), saved_path: session.saved_path().map(SavedPath::from_session),
            last_completion: session.last_completion(), registered: session.registered(), handle: session.handle(),
            cancel_finished: session.cancel_finished(),
        };
        drop(session);
        if observation.registered || observation.handle.is_some() {
            lease.disposition = LeaseDisposition::Unresolved;
            self.phase = CapturePhase::Unresolved;
        } else {
            lease.disposition = LeaseDisposition::Returnable;
            self.phase = CapturePhase::Finished;
        }
        Ok(observation)
    }
}

impl<K> Drop for CaptureTransaction<'_, '_, '_, K> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() { lease.retire(); }
    }
}
