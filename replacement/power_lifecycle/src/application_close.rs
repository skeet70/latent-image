//! Portable ownership of the ordinary Close continuation. Task 3's
//! selector-zero acknowledgement (93e7) starts the nine-event barrier;
//! it implies neither final shutdown nor persistence success.
use crate::area2::{Area2Lifecycle, FirmwareVersion};
use crate::mirror::{HeaderBackupDriver, SharedBacking};
use crate::primitives::{QueueRtos, QueueStorage, ServiceStatus};
use crate::record_store::{BlockBuffer, Callbacks, Entry, RecordMedium, Service, Staging};
use crate::recording_continuation::{self, InvalidControllerState, Runtime};
use crate::shutdown::{AudioWaitPending, CompletionObservation, CompletionSource, KernelStatus, QueueId, ReleaseEffects, ReleaseObservation, ReleaseSession, ReleaseStep, ReleaseWait, RequestId, Shutdown, ShutdownPhase, TransitionToken};
use crate::shutdown_persistence::{close_and_publish, ClosePublication};
use crate::shutdown_completion::{CompletionEffect, FollowOnRequest};
use crate::shutdown_requests::{task8_post_status, Task8Readiness};
use crate::shutdown_task7_8::{consume_task8_transition, Task8Lifecycle, Task8Teardown, Task8Transition};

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

/// A queued follow-on carries its originating completion capability.
#[derive(Debug)]
pub struct BarrierRequest<'id> {
    kind: FollowOnRequest,
    completion: CompletionCapability<'id>,
}
impl<'id> BarrierRequest<'id> {
    pub const fn kind(&self) -> FollowOnRequest { self.kind }
    pub const fn token(&self) -> TransitionToken { self.completion.token() }
    pub fn into_external_completion(self) -> Result<CompletionCapability<'id>, Self> {
        if self.kind == FollowOnRequest::Task8 { Err(self) } else { Ok(self.completion) }
    }
}

/// The actual pending Task8 request belongs to its originating barrier and
/// the service that owns the logical lifecycle. Dispatch cannot substitute
/// another request or another service's lifecycle.
pub struct Task8Service<'id, T> {
    identity: &'id CloseIdentity,
    token: TransitionToken,
    task: T,
    pending: Option<BarrierRequest<'id>>,
}
impl<'id, T: Task8Lifecycle> Task8Service<'id, T> {
    pub fn task(&self) -> &T { &self.task }

    pub fn submit(&mut self, request: BarrierRequest<'id>) -> Result<(), Task8SubmitRefusal<'id>> {
        let reason = if request.kind != FollowOnRequest::Task8 { Task8SubmitReason::WrongKind }
        else if !core::ptr::eq(request.completion.identity, self.identity) { Task8SubmitReason::WrongOwner }
        else if request.token() != self.token { Task8SubmitReason::WrongTransition }
        else if self.pending.is_some() { Task8SubmitReason::Occupied }
        else {
            self.pending = Some(request);
            return Ok(());
        };
        Err(Task8SubmitRefusal { reason, request })
    }

    pub fn dispatch(&mut self, queues: &mut impl QueueRtos, storage: &mut impl QueueStorage,
        port: &mut impl BarrierCompletionPort<'id>) -> Task8RequestDispatch {
        let Some(request) = self.pending.take() else { return Task8RequestDispatch::Empty; };
        match consume_task8_transition(&mut self.task, queues, storage, |_| request.completion.publish(port)) {
            Task8Transition::NotAdmitted => {
                self.pending = Some(request);
                Task8RequestDispatch::NotAdmitted
            }
            Task8Transition::UnregisterFailed(status) => Task8RequestDispatch::UnregisterFailed(status),
            Task8Transition::AfterUnregister { completion, teardown } =>
                Task8RequestDispatch::AfterUnregister { publication: completion, teardown },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Task8SubmitReason { WrongKind, WrongOwner, WrongTransition, Occupied }
#[derive(Debug)]
pub struct Task8SubmitRefusal<'id> { pub reason: Task8SubmitReason, pub request: BarrierRequest<'id> }

#[derive(Debug)]
pub enum Task8RequestDispatch {
    Empty,
    /// The service retains its pending request for explicit later eligible dispatch.
    NotAdmitted,
    /// Operation/configuration were cleared; no callback was attempted.
    UnregisterFailed(ServiceStatus),
    AfterUnregister { publication: Result<(), KernelStatus>, teardown: Task8Teardown },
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
        Ok(ApplicationBarrier { identity: self.identity, token, shutdown: self.shutdown, release_delivery: ReleaseDelivery::NotAttempted, task8_service_issued: false })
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
pub trait ApplicationReleasePort<'id, W = Result<(), KernelStatus>>: ReleaseEffects<W> {
    fn post_release(&mut self, receipt: ReleaseReceipt<'id>) -> Result<(), KernelStatus>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseDelivery { NotAttempted, AwaitingAudio, NotPublished, Posted, Received }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseStartRefusal { BarrierIncomplete, AlreadyAttempted }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseReceiptRefusal { WrongOwner, WrongTransition, NotPublished, Duplicate }
#[derive(Debug)]
pub struct RejectedReleaseReceipt<'id> { pub reason: ReleaseReceiptRefusal, pub receipt: ReleaseReceipt<'id> }

pub enum ApplicationReleaseStep<'a, 'id, R, W> {
    Pending { reason: AudioWaitPending, session: ApplicationReleaseSession<'a, 'id, R, W> },
    Returned(ReleaseObservation),
}

pub struct ApplicationReleaseSession<'a, 'id, R, W> {
    identity: &'id CloseIdentity,
    delivery: &'a mut ReleaseDelivery,
    inner: ReleaseSession<'a, R, W>,
}

impl<'a, 'id, R: ApplicationReleasePort<'id, W>, W: Into<ReleaseWait>> ApplicationReleaseSession<'a, 'id, R, W> {
    fn wrap(identity: &'id CloseIdentity, delivery: &'a mut ReleaseDelivery, step: ReleaseStep<'a, R, W>) -> ApplicationReleaseStep<'a, 'id, R, W> {
        match step {
            ReleaseStep::Pending { reason, session } => {
                *delivery = ReleaseDelivery::AwaitingAudio;
                ApplicationReleaseStep::Pending { reason, session: Self { identity, delivery, inner: session } }
            }
            ReleaseStep::Returned(observation) => {
                *delivery = match observation.publication() {
                    Some(Ok(())) => ReleaseDelivery::Posted,
                    _ => ReleaseDelivery::NotPublished,
                };
                ApplicationReleaseStep::Returned(observation)
            }
        }
    }

    pub fn resume(self) -> ApplicationReleaseStep<'a, 'id, R, W> {
        let identity = self.identity;
        let step = self.inner.resume(|port, token| port.post_release(ReleaseReceipt { identity, token }));
        Self::wrap(identity, self.delivery, step)
    }
}

/// Owner-bound completion of the acknowledged Close. One Shutdown accounts
/// all nine sources, performs the release sequence and publishes the final
/// logical notification. Receipt delivery is tracked independently.
pub struct ApplicationBarrier<'id> {
    identity: &'id CloseIdentity,
    token: TransitionToken,
    shutdown: Shutdown,
    release_delivery: ReleaseDelivery,
    task8_service_issued: bool,
}
impl<'id> ApplicationBarrier<'id> {
    pub const fn phase(&self) -> ShutdownPhase { self.shutdown.phase() }
    pub const fn release_delivery(&self) -> ReleaseDelivery { self.release_delivery }

    /// One Task8 service endpoint per acknowledged Close; its owner identity
    /// is established before any Task8 request is submitted.
    pub fn task8_service<T: Task8Lifecycle>(&mut self, task: T) -> Option<Task8Service<'id, T>> {
        if self.task8_service_issued { return None; }
        self.task8_service_issued = true;
        Some(Task8Service { identity: self.identity, token: self.token, task, pending: None })
    }

    /// A partial or failed attempt is not replayable by this owner, even
    /// where the retained interface leaves the phase Releasing.
    pub fn release<'a, R: ApplicationReleasePort<'id, W>, W: Into<ReleaseWait>>(
        &'a mut self, port: &'a mut R,
    ) -> Result<ApplicationReleaseStep<'a, 'id, R, W>, ReleaseStartRefusal> {
        if self.release_delivery != ReleaseDelivery::NotAttempted {
            return Err(ReleaseStartRefusal::AlreadyAttempted);
        }
        let identity = self.identity;
        let step = self.shutdown.advance_release_with(port, |port, token|
            port.post_release(ReleaseReceipt { identity, token }))
            .map_err(|_| ReleaseStartRefusal::BarrierIncomplete)?;
        Ok(ApplicationReleaseSession::wrap(identity, &mut self.release_delivery, step))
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
