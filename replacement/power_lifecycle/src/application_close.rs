//! Portable ownership of the ordinary Close continuation. Task 3's
//! selector-zero acknowledgement (93e7) starts the nine-event barrier;
//! it implies neither final shutdown nor persistence success.
use crate::area2::{Area2Lifecycle, FirmwareVersion};
use crate::mirror::{HeaderBackupDriver, SharedBacking};
use crate::record_store::{BlockBuffer, Callbacks, Entry, RecordMedium, Service, Staging};
use crate::recording_continuation::{self, InvalidControllerState, Runtime};
use crate::shutdown::{KernelStatus, QueueId, RequestId, Shutdown, ShutdownPhase, TransitionToken};
use crate::shutdown_persistence::{close_and_publish, ClosePublication};

/// An exclusive caller scope, not a serialized callback address. Its
/// nonzero extent distinguishes even simultaneous equal-token owners;
/// borrowing it exclusively prevents epoch reuse while messages survive.
#[derive(Debug, Default)]
pub struct CloseIdentity { _storage: u8 }
impl CloseIdentity { pub const fn new() -> Self { Self { _storage: 0 } } }

#[derive(Debug)]
pub struct CloseRequest<'id> { identity: &'id CloseIdentity, token: TransitionToken }
impl<'id> CloseRequest<'id> {
    pub const fn operation(&self) -> RequestId { RequestId(0x13e7) }
    pub const fn destination(&self) -> QueueId { QueueId(3) }
    pub const fn token(&self) -> TransitionToken { self.token }

    /// The dequeued owned object identifies selector zero; the native
    /// runtime's current-message words do not identify this portable request.
    /// Deferral returns ownership without claiming a stock queue replay.
    pub fn receive(self, runtime: &mut impl Runtime, receipts: &mut impl CloseReceiptPort<'id>) -> RecordingDispatch<'id> {
        let (identity, token) = (self.identity, self.token);
        match recording_continuation::receive_owned_close(runtime, || receipts.post_receipt(CloseReceipt { identity, token })) {
            Err(error) => RecordingDispatch::Rejected { request: self, error },
            Ok(None) => RecordingDispatch::Deferred(self),
            Ok(Some(publication)) => RecordingDispatch::AcknowledgementPublished(publication),
        }
    }
}

#[derive(Debug)]
pub struct CloseReceipt<'id> { identity: &'id CloseIdentity, token: TransitionToken }
impl CloseReceipt<'_> {
    pub const fn operation(&self) -> RequestId { RequestId(0x93e7) }
    pub const fn destination(&self) -> QueueId { QueueId(2) }
    pub const fn token(&self) -> TransitionToken { self.token }
}

/// Successful posting transfers ownership into a queue; refused posting
/// does not deliver the message. Neither port invokes its consumer in place.
pub trait CloseRequestPort<'id> {
    fn post_request(&mut self, request: CloseRequest<'id>) -> Result<(), KernelStatus>;
}
pub trait CloseReceiptPort<'id> {
    fn post_receipt(&mut self, receipt: CloseReceipt<'id>) -> Result<(), KernelStatus>;
}

#[derive(Debug)]
pub enum RecordingDispatch<'id> {
    Deferred(CloseRequest<'id>),
    Rejected { request: CloseRequest<'id>, error: InvalidControllerState },
    AcknowledgementPublished(Result<(), KernelStatus>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiptRefusal { Inactive, WrongOwner, WrongTransition, RequestRefused, Duplicate }
#[derive(Debug)]
pub struct RejectedReceipt<'id> { pub reason: ReceiptRefusal, pub receipt: CloseReceipt<'id> }

pub struct ApplicationClose<'id> {
    identity: &'id CloseIdentity,
    shutdown: Shutdown,
    published: Option<(TransitionToken, Result<(), KernelStatus>)>,
}
impl<'id> ApplicationClose<'id> {
    pub fn new(identity: &'id mut CloseIdentity) -> Self {
        Self { identity, shutdown: Shutdown::new(), published: None }
    }
    pub const fn phase(&self) -> ShutdownPhase { self.shutdown.phase() }

    pub fn begin<D: HeaderBackupDriver, C: Callbacks, M: RecordMedium, S: Staging, B: BlockBuffer<M>, E>(
        &mut self,
        token: TransitionToken,
        area2: &mut Area2Lifecycle<'_>,
        backing: &mut SharedBacking<'_, D>,
        version: FirmwareVersion,
        service: &mut Service<C>,
        entry: &mut Entry<'_, M, S, B>,
        commit_extra: impl FnOnce() -> E,
        port: &mut impl CloseRequestPort<'id>,
    ) -> Option<ClosePublication<E>> {
        let result = close_and_publish(&mut self.shutdown, token, area2, backing, version, service, entry, commit_extra,
            || port.post_request(CloseRequest { identity: self.identity, token }))?;
        self.published = Some((token, result.continuation));
        Some(result)
    }

    pub fn receive<'receipt>(&mut self, receipt: CloseReceipt<'receipt>) -> Result<(), RejectedReceipt<'receipt>> {
        let reason = match self.published {
            None => ReceiptRefusal::Inactive,
            Some(_) if !core::ptr::eq(receipt.identity, self.identity) => ReceiptRefusal::WrongOwner,
            Some((token, _)) if receipt.token() != token => ReceiptRefusal::WrongTransition,
            Some((_, Err(_))) => ReceiptRefusal::RequestRefused,
            Some((token, Ok(()))) => {
                if self.shutdown.receive_barrier_start(receipt.operation(), token) { return Ok(()); }
                ReceiptRefusal::Duplicate
            }
        };
        Err(RejectedReceipt { reason, receipt })
    }

    pub fn into_barrier(self) -> Result<Shutdown, Self> {
        if self.phase() == ShutdownPhase::Waiting { Ok(self.shutdown) } else { Err(self) }
    }
}
