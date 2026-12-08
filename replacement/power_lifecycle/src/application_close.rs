//! Portable ownership of the ordinary Close continuation. Task 3's
//! selector-zero acknowledgement (93e7) starts the nine-event barrier;
//! it implies neither final shutdown nor persistence success.
use crate::area2::{Area2Lifecycle, FirmwareVersion};
use crate::mirror::{HeaderBackupDriver, SharedBacking};
use crate::record_store::{BlockBuffer, Callbacks, Entry, RecordMedium, Service, Staging};
use crate::recording_continuation::{self, InvalidControllerState, Runtime};
use crate::shutdown::{CompletionObservation, CompletionSource, KernelStatus, QueueId, ReleaseEffects, ReleaseObservation, RequestId, Shutdown, ShutdownPhase, TransitionToken};
use crate::shutdown_persistence::{close_and_publish, ClosePublication};
use crate::shutdown_completion::{CompletionEffect, FollowOnRequest};
use crate::shutdown_requests::{task8_post_status, Task8Readiness};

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

/// A source-specific producer capability issued by the originating owner,
/// never from a caller-supplied token. A producer may submit again (including
/// after an early delivery); the barrier decides duplicate/late accounting.
#[derive(Debug)]
pub struct CompletionCapability<'id> {
    identity: &'id CloseIdentity,
    token: TransitionToken,
    source: CompletionSource,
}
impl<'id> CompletionCapability<'id> {
    pub const fn token(&self) -> TransitionToken { self.token }
    pub const fn source(&self) -> CompletionSource { self.source }
    pub fn publish(&self, port: &mut impl BarrierCompletionPort<'id>) -> Result<(), KernelStatus> {
        port.post_completion(BarrierCompletion { identity: self.identity, token: self.token, source: self.source })
    }
}

#[derive(Debug)]
pub struct BarrierCompletion<'id> {
    identity: &'id CloseIdentity,
    token: TransitionToken,
    source: CompletionSource,
}
impl BarrierCompletion<'_> {
    pub const fn token(&self) -> TransitionToken { self.token }
    pub const fn source(&self) -> CompletionSource { self.source }
}
pub trait BarrierCompletionPort<'id> {
    fn post_completion(&mut self, completion: BarrierCompletion<'id>) -> Result<(), KernelStatus>;
}

/// Dequeue the requested logical follow-on to obtain its own producer
/// capability. No callback address, native task or execution is implied.
#[derive(Debug)]
pub struct BarrierRequest<'id> {
    kind: FollowOnRequest,
    completion: CompletionCapability<'id>,
}
impl<'id> BarrierRequest<'id> {
    pub const fn kind(&self) -> FollowOnRequest { self.kind }
    pub const fn token(&self) -> TransitionToken { self.completion.token() }
    pub fn into_completion_source(self) -> CompletionCapability<'id> { self.completion }
}
#[derive(Debug)]
pub struct LateCompletion<'id>(CompletionCapability<'id>);
impl LateCompletion<'_> {
    pub const fn source(&self) -> CompletionSource { self.0.source() }
    pub const fn token(&self) -> TransitionToken { self.0.token() }
}
pub trait BarrierRequestPort<'id> {
    fn task8_readiness(&mut self) -> Task8Readiness;
    /// Success transfers ownership to the logical queue; refusal delivers no
    /// request and therefore no completion capability to a producer.
    fn post_request(&mut self, request: BarrierRequest<'id>) -> Result<(), KernelStatus>;
    fn post_late(&mut self, notification: LateCompletion<'id>) -> Result<(), KernelStatus>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionRefusal { Inactive, WrongOwner, WrongTransition }
#[derive(Debug)]
pub struct RejectedCompletion<'id> { pub reason: CompletionRefusal, pub completion: BarrierCompletion<'id> }
#[derive(Debug)]
pub enum BarrierDispatch<'id> {
    Rejected(RejectedCompletion<'id>),
    Observed(Result<CompletionObservation, KernelStatus>),
}

fn initial_source<'id>(identity: &'id CloseIdentity, token: TransitionToken, source: CompletionSource) -> Option<CompletionCapability<'id>> {
    match source {
        CompletionSource::Display | CompletionSource::Task7 | CompletionSource::Device |
        CompletionSource::Auxiliary | CompletionSource::Settings | CompletionSource::Storage =>
            Some(CompletionCapability { identity, token, source }),
        // Issued only when the shared completion law posts a follow-on request.
        CompletionSource::Optional | CompletionSource::Task8 | CompletionSource::Calendar => None,
    }
}

fn completion_refusal(identity: &CloseIdentity, token: TransitionToken, completion: &BarrierCompletion<'_>) -> Option<CompletionRefusal> {
    if !core::ptr::eq(identity, completion.identity) { Some(CompletionRefusal::WrongOwner) }
    else if token != completion.token { Some(CompletionRefusal::WrongTransition) }
    else { None }
}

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

    /// Initial source capabilities are bound to a successfully published
    /// Close. Their early completions remain unaccepted until barrier handoff.
    pub fn initial_completion(&self, source: CompletionSource) -> Option<CompletionCapability<'id>> {
        let (token, Ok(())) = self.published? else { return None; };
        initial_source(self.identity, token, source)
    }

    /// A completion received before handing over the acknowledged barrier
    /// is returned intact. No bit or follow-on can be admitted here.
    pub fn receive_completion<'message>(&self, completion: BarrierCompletion<'message>) -> RejectedCompletion<'message> {
        let reason = self.published
            .and_then(|(token, _)| completion_refusal(self.identity, token, &completion))
            .unwrap_or(CompletionRefusal::Inactive);
        RejectedCompletion { reason, completion }
    }

    pub fn into_barrier(self) -> Result<ApplicationBarrier<'id>, Self> {
        if self.phase() != ShutdownPhase::Waiting { return Err(self); }
        let (token, Ok(())) = self.published.expect("acknowledged Close has a publication") else { unreachable!() };
        Ok(ApplicationBarrier { identity: self.identity, token, shutdown: self.shutdown, release_delivery: ReleaseDelivery::NotAttempted })
    }
}

/// The final logical notification, distinct from recording acknowledgement,
/// barrier delivery, and actual power completion.
#[derive(Debug)]
pub struct ReleaseReceipt<'id> { identity: &'id CloseIdentity, token: TransitionToken }
impl ReleaseReceipt<'_> {
    pub const fn operation(&self) -> RequestId { RequestId(0x816) }
    pub const fn token(&self) -> TransitionToken { self.token }
}

/// Successful posting transfers the one notification into the logical
/// queue. Err means not enqueued; no in-place consumer or implicit replay.
pub trait ApplicationReleasePort<'id>: ReleaseEffects {
    fn post_release(&mut self, receipt: ReleaseReceipt<'id>) -> Result<(), KernelStatus>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseDelivery { NotAttempted, NotPublished, Posted, Received }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseStartRefusal { BarrierIncomplete, AlreadyAttempted }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseReceiptRefusal { WrongOwner, WrongTransition, NotPublished, Duplicate }
#[derive(Debug)]
pub struct RejectedReleaseReceipt<'id> { pub reason: ReleaseReceiptRefusal, pub receipt: ReleaseReceipt<'id> }

/// Owner-bound completion of the acknowledged Close. One Shutdown accounts
/// all nine sources, performs the release sequence and publishes the final
/// logical notification. Receipt delivery is tracked independently.
pub struct ApplicationBarrier<'id> {
    identity: &'id CloseIdentity,
    token: TransitionToken,
    shutdown: Shutdown,
    release_delivery: ReleaseDelivery,
}
impl<'id> ApplicationBarrier<'id> {
    pub const fn phase(&self) -> ShutdownPhase { self.shutdown.phase() }
    pub const fn release_delivery(&self) -> ReleaseDelivery { self.release_delivery }

    /// A partial or failed attempt is not replayable by this owner, even
    /// where the retained interface leaves the phase Releasing.
    pub fn release(&mut self, port: &mut impl ApplicationReleasePort<'id>) -> Result<ReleaseObservation, ReleaseStartRefusal> {
        if self.release_delivery != ReleaseDelivery::NotAttempted {
            return Err(ReleaseStartRefusal::AlreadyAttempted);
        }
        let identity = self.identity;
        let observation = self.shutdown.finish_with(port, |port, token|
            port.post_release(ReleaseReceipt { identity, token }))
            .map_err(|_| ReleaseStartRefusal::BarrierIncomplete)?;
        self.release_delivery = match observation.publication() {
            Some(Ok(())) => ReleaseDelivery::Posted,
            _ => ReleaseDelivery::NotPublished,
        };
        Ok(observation)
    }

    pub fn receive_release<'message>(&mut self, receipt: ReleaseReceipt<'message>) -> Result<(), RejectedReleaseReceipt<'message>> {
        let reason = if !core::ptr::eq(self.identity, receipt.identity) { ReleaseReceiptRefusal::WrongOwner }
        else if self.token != receipt.token { ReleaseReceiptRefusal::WrongTransition }
        else { match self.release_delivery {
            ReleaseDelivery::Posted => {
                self.release_delivery = ReleaseDelivery::Received;
                return Ok(());
            }
            ReleaseDelivery::Received => ReleaseReceiptRefusal::Duplicate,
            _ => ReleaseReceiptRefusal::NotPublished,
        }};
        Err(RejectedReleaseReceipt { reason, receipt })
    }

    pub fn initial_completion(&self, source: CompletionSource) -> Option<CompletionCapability<'id>> {
        initial_source(self.identity, self.token, source)
    }

    pub fn receive<'message>(&mut self, completion: BarrierCompletion<'message>, port: &mut impl BarrierRequestPort<'id>) -> BarrierDispatch<'message> {
        if let Some(reason) = completion_refusal(self.identity, self.token, &completion) {
            return BarrierDispatch::Rejected(RejectedCompletion { reason, completion });
        }
        let identity = self.identity;
        let token = self.token;
        let source = completion.source;
        let observed = self.shutdown.completion_with(token, source, |effect| match effect {
            CompletionEffect::FollowOn(kind) => {
                if kind == FollowOnRequest::Task8 { port.task8_readiness().admit()?; }
                let request = BarrierRequest { kind, completion: CompletionCapability { identity, token, source: kind.source() } };
                let result = port.post_request(request);
                if kind == FollowOnRequest::Task8 { task8_post_status(result) } else { result }
            }
            CompletionEffect::Late =>
                port.post_late(LateCompletion(CompletionCapability { identity, token, source })),
        });
        BarrierDispatch::Observed(observed)
    }
}
