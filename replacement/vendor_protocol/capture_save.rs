//! Application side of the ordinary still producer boundary. Device delivery
//! must provide an admitted operation identity, matched completions and final
//! immutable extents; media-permit events alone are not output completion.
use super::{NumberProfile, NumberedSaveOwner, NumberingError, SectorSaveError, SelectedPath};
use xm1_develop_save::{SaveRequest, Services, still_output::FinalizedJpeg};
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::{contract::{DescriptorBank, RawStatus, StorageVariant}, session::{SessionContext, SessionError}};
use xm1_vendor_protocol::{filesystem_file_cpu::FileHandle, filesystem_runtime::SectorIo, filesystem_worker::completion::MediaReport};

/// Independent identities supplied by the real admission/producer owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureIdentity<F, P, O> { pub frame: F, pub permission: P, pub operation: O }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProducerCompletion { Succeeded, Failed }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturePhase { Primary, Header, Finalization, Ready, Failed, Cancelled, Finished, Unresolved }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseDisposition { Offered, Held, Returnable, Unresolved, Returned }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError { WrongIdentity, WrongPhase, LeaseUnavailable, Numbering(NumberingError) }

/// The producer keeps this slot across facade and transaction lifetimes. It
/// must not reclaim its backing except through `handback`: ending a Rust
/// borrow does not acknowledge release of a physical producer buffer.
#[must_use]
pub struct CaptureOutputLease<'data, K> {
    identity: K,
    output: Option<FinalizedJpeg<'data>>,
    disposition: LeaseDisposition,
}
impl<'data, K> CaptureOutputLease<'data, K> {
    pub fn offer(identity: K, output: FinalizedJpeg<'data>) -> Self {
        Self { identity, output: Some(output), disposition: LeaseDisposition::Offered }
    }
    pub fn disposition(&self) -> LeaseDisposition { self.disposition }
    /// An unaccepted offer is still the producer's; a held or unresolved lease
    /// cannot be taken back, even after the capture facade has gone away.
    pub fn handback(&mut self) -> Result<FinalizedJpeg<'data>, CaptureError> {
        if !matches!(self.disposition, LeaseDisposition::Offered | LeaseDisposition::Returnable) {
            return Err(CaptureError::LeaseUnavailable);
        }
        self.disposition = LeaseDisposition::Returned;
        Ok(self.output.take().unwrap())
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

/// One admitted ordinary mode-zero, bank-zero JPEG operation. Rejection or
/// late completion never advances the state of another operation.
pub struct CaptureTransaction<'lease, 'data, K> {
    identity: K,
    phase: CapturePhase,
    lease: Option<&'lease mut CaptureOutputLease<'data, K>>,
}
impl<'lease, 'data, K: PartialEq> CaptureTransaction<'lease, 'data, K> {
    pub fn from_admitted(identity: K) -> Self {
        Self { identity, phase: CapturePhase::Primary, lease: None }
    }
    pub fn phase(&self) -> CapturePhase { self.phase }
    fn check(&self, identity: &K, phase: CapturePhase) -> Result<(), CaptureError> {
        if &self.identity != identity { return Err(CaptureError::WrongIdentity); }
        if self.phase != phase { return Err(CaptureError::WrongPhase); }
        Ok(())
    }
    pub fn primary_completed(&mut self, identity: &K, completion: ProducerCompletion) -> Result<(), CaptureError> {
        self.check(identity, CapturePhase::Primary)?;
        self.phase = match completion { ProducerCompletion::Succeeded => CapturePhase::Header, ProducerCompletion::Failed => CapturePhase::Failed };
        Ok(())
    }
    pub fn header_completed(&mut self, identity: &K, completion: ProducerCompletion) -> Result<(), CaptureError> {
        self.check(identity, CapturePhase::Header)?;
        self.phase = match completion { ProducerCompletion::Succeeded => CapturePhase::Finalization, ProducerCompletion::Failed => CapturePhase::Failed };
        Ok(())
    }
    pub fn finalization_failed(&mut self, identity: &K) -> Result<(), CaptureError> {
        self.check(identity, CapturePhase::Finalization)?;
        self.phase = CapturePhase::Failed;
        Ok(())
    }
    pub fn finalized(&mut self, lease: &'lease mut CaptureOutputLease<'data, K>) -> Result<(), CaptureError> {
        self.check(&lease.identity, CapturePhase::Finalization)?;
        if lease.disposition != LeaseDisposition::Offered { return Err(CaptureError::LeaseUnavailable); }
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
        if let Some(lease) = self.lease.take() { lease.disposition = LeaseDisposition::Returnable; }
        self.phase = CapturePhase::Cancelled;
        Ok(())
    }

    pub fn save<I: SectorIo, P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, owner: &mut NumberedSaveOwner<'_, '_, I, P>, context: &mut C, report: R,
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
        let (session, result) = match owner.save_prepared(&selected, lease.output.as_ref().unwrap().buffers(), context,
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
