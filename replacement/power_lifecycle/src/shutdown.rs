use crate::area2::{Area2Lifecycle, FirmwareVersion, SaveObservation, SaveSelector};
use crate::mirror::{HeaderBackupDriver, SharedBacking};
use crate::record_store::{BlockBuffer, Callbacks, Entry, RecordMedium, Service, Staging};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransitionToken(pub u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskId(pub u8);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueId(pub u8);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KernelStatus(pub i32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestId(pub u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerOffInput(());
impl PowerOffInput {
    pub const fn from_key_value(event: u32, value: u32) -> Option<Self> {
        if event == 6 && value == 0x80 { Some(Self(())) } else { None }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OuterState(u16);
impl OuterState {
    pub const fn from_abi(value: u16) -> Self { Self(value) }
    pub const fn abi(self) -> u16 { self.0 }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiRouting { Primary, Other }
impl UiRouting {
    pub const fn queue_for(self, event: u32) -> QueueId {
        match self {
            Self::Primary if event & 0x900 != 0 => QueueId(7),
            _ => QueueId(1),
        }
    }
}

pub struct UiEvents {
    routing: UiRouting,
    first_request_task: TaskId,
}
impl UiEvents {
    pub const fn new(routing: UiRouting) -> Self { Self { routing, first_request_task: TaskId(0) } }
    pub const fn from_runtime(routing: UiRouting, first_request_task: TaskId) -> Self { Self { routing, first_request_task } }
    pub const fn first_request_task(&self) -> Option<TaskId> {
        if self.first_request_task.0 == 0 { None } else { Some(self.first_request_task) }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionSource {
    Display,
    Calendar,
    Task7,
    Device,
    Task8,
    Auxiliary,
    Settings,
    Optional,
    Storage,
}
impl CompletionSource {
    pub const fn from_event(event: RequestId) -> Option<Self> {
        match event.0 {
            0x1200 => Some(Self::Display),
            0xac01 => Some(Self::Calendar),
            0x9701 => Some(Self::Task7),
            0x9a0c => Some(Self::Device),
            0x9801 => Some(Self::Task8),
            0xc901 => Some(Self::Auxiliary),
            0xe301 => Some(Self::Settings),
            0xf107 => Some(Self::Optional),
            0xf401 => Some(Self::Storage),
            _ => None,
        }
    }
    pub const fn bit(self) -> u16 {
        match self {
            Self::Display => 1,
            Self::Calendar => 2,
            Self::Task7 => 4,
            Self::Device => 8,
            Self::Task8 => 0x10,
            Self::Auxiliary => 0x20,
            Self::Settings => 0x40,
            Self::Optional => 0x80,
            Self::Storage => 0x100,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionDisposition { IgnoredToken, IgnoredDuplicate, Inactive, Accepted, Full, Late }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompletionObservation {
    pub disposition: CompletionDisposition,
    pub requests: crate::shutdown_completion::FollowOnObservation,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveArm { Close, Snapshot }
impl SaveArm {
    const fn selector(self) -> SaveSelector {
        match self { Self::Close => SaveSelector::Close, Self::Snapshot => SaveSelector::Snapshot }
    }
}

pub struct ServiceMessage<'a> {
    pub operation: RequestId,
    pub sender: TaskId,
    pub destination: QueueId,
    pub payload: &'a [u8],
}

// The service copies payload bytes before returning, as 0x72503c does.
pub trait ShutdownRtos {
    fn current_task(&mut self) -> TaskId;
    fn try_current_task(&mut self) -> Result<TaskId, KernelStatus> { Ok(self.current_task()) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus>;
    fn set_event_flag(&mut self, flag: u32, bits: u32) -> Result<(), KernelStatus>;
}

/// Services used by the release continuation after the completion barrier.
pub trait ShutdownRelease: ShutdownRtos {
    fn stop_charge(&mut self) -> i32;
    fn release_output(&mut self) -> i32;
    fn stop_timers(&mut self) -> i32;
    fn register_audio_completion(&mut self) -> Result<crate::callback_registry::CallbackWord, KernelStatus>;
    fn release_audio(&mut self, completion: crate::callback_registry::CallbackWord) -> i32;
    fn wait_current_task(&mut self, bits: u32, observed: &mut u32) -> Result<(), KernelStatus>;
    fn release_pins(&mut self);
}

/// Logical release services. The registration type belongs to the port:
/// portable callers need not construct a native callback word.
pub trait ReleaseEffects<W = Result<(), KernelStatus>> {
    type AudioRegistration;
    fn stop_charge(&mut self) -> i32;
    fn release_output(&mut self) -> i32;
    fn stop_timers(&mut self) -> i32;
    fn register_audio_completion(&mut self) -> Result<Self::AudioRegistration, KernelStatus>;
    fn release_audio(&mut self, completion: Self::AudioRegistration) -> i32;
    fn wait_audio_completion(&mut self, observed: &mut u32) -> W;
    fn release_pins(&mut self);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioWaitPending { Waiting, Retry, Corrupt }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseWait {
    Pending(AudioWaitPending),
    Returned(Result<(), KernelStatus>),
}
impl From<Result<(), KernelStatus>> for ReleaseWait {
    fn from(status: Result<(), KernelStatus>) -> Self { Self::Returned(status) }
}

pub enum ReleaseStep<'a, R, W> {
    Pending { reason: AudioWaitPending, session: ReleaseSession<'a, R, W> },
    Returned(ReleaseObservation),
}

/// The release prefix has executed; only this exclusive session can resume
/// its original port. Dropping it leaves Shutdown awaiting audio, not replayable.
pub struct ReleaseSession<'a, R, W> {
    shutdown: &'a mut Shutdown,
    services: &'a mut R,
    charge_status: i32,
    timer_status: i32,
    audio_status: i32,
    wait_type: core::marker::PhantomData<fn() -> W>,
}

impl<'a, R: ReleaseEffects<W>, W: Into<ReleaseWait>> ReleaseSession<'a, R, W> {
    pub fn resume(self, publish: impl FnOnce(&mut R, TransitionToken) -> Result<(), KernelStatus>) -> ReleaseStep<'a, R, W> {
        let mut observed = 0;
        match self.services.wait_audio_completion(&mut observed).into() {
            ReleaseWait::Pending(reason) => ReleaseStep::Pending { reason, session: self },
            ReleaseWait::Returned(wait_status) => {
                // A returned wait error does not suppress the remaining release services.
                self.services.release_pins();
                self.shutdown.phase = ShutdownPhase::CompletionPosted;
                let publication = publish(self.services, self.shutdown.token);
                ReleaseStep::Returned(ReleaseObservation { charge_status: self.charge_status,
                    continuation: ReleaseContinuation::NotificationAttempted {
                        timer_status: self.timer_status, audio_status: self.audio_status, wait_status, observed, publication,
                    },
                })
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReleaseObservation {
    pub charge_status: i32,
    pub continuation: ReleaseContinuation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseContinuation {
    OutputRefused(KernelStatus),
    AudioRegistrationRefused { timer_status: i32, error: KernelStatus },
    /// All later services, including the pin-release call, were attempted.
    /// Their statuses are not a guarantee of physical effects.
    NotificationAttempted {
        timer_status: i32,
        audio_status: i32,
        wait_status: Result<(), KernelStatus>,
        observed: u32,
        publication: Result<(), KernelStatus>,
    },
}
impl ReleaseObservation {
    pub const fn publication(self) -> Option<Result<(), KernelStatus>> {
        match self.continuation {
            ReleaseContinuation::NotificationAttempted { publication, .. } => Some(publication),
            _ => None,
        }
    }
    fn legacy_status(self) -> Result<(), KernelStatus> {
        match self.continuation {
            ReleaseContinuation::OutputRefused(error) |
            ReleaseContinuation::AudioRegistrationRefused { error, .. } => Err(error),
            ReleaseContinuation::NotificationAttempted { publication, .. } => publication,
        }
    }
}

// The retained adapter preserves the existing raw service contract; only
// the transport and registration representation differ from portable ports.
struct RetainedRelease<'a, R>(&'a mut R);
impl<R: ShutdownRelease> ReleaseEffects for RetainedRelease<'_, R> {
    type AudioRegistration = crate::callback_registry::CallbackWord;
    fn stop_charge(&mut self) -> i32 { self.0.stop_charge() }
    fn release_output(&mut self) -> i32 { self.0.release_output() }
    fn stop_timers(&mut self) -> i32 { self.0.stop_timers() }
    fn register_audio_completion(&mut self) -> Result<Self::AudioRegistration, KernelStatus> { self.0.register_audio_completion() }
    fn release_audio(&mut self, completion: Self::AudioRegistration) -> i32 { self.0.release_audio(completion) }
    fn wait_audio_completion(&mut self, observed: &mut u32) -> Result<(), KernelStatus> { self.0.wait_current_task(1, observed) }
    fn release_pins(&mut self) { self.0.release_pins(); }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleRequest { Save(TransitionToken), Terminal { argument: u32 } }

// 0xdb4b80 and 0xdb4bac preserve unwritten stack bytes in their payloads.
pub fn post_lifecycle(
    rtos: &mut impl ShutdownRtos,
    request: LifecycleRequest,
    caller_payload: &mut [u8; 16],
) -> Result<(), KernelStatus> {
    let sender = rtos.try_current_task()?;
    match request {
        LifecycleRequest::Save(token) => {
            caller_payload[..4].copy_from_slice(&token.0.to_le_bytes());
            rtos.post(ServiceMessage { operation: RequestId(2), sender, destination: QueueId(2), payload: &caller_payload[..4] })
        }
        LifecycleRequest::Terminal { argument } => {
            caller_payload[..4].copy_from_slice(&0x81u32.to_le_bytes());
            caller_payload[12..16].copy_from_slice(&argument.to_le_bytes());
            rtos.post(ServiceMessage { operation: RequestId(3), sender, destination: QueueId(2), payload: caller_payload })
        }
    }
}

pub fn post_transition(
    rtos: &mut impl ShutdownRtos,
    events: &mut UiEvents,
    request: RequestId,
    token: TransitionToken,
    caller_record: &mut [u8; 76],
) -> Result<(), KernelStatus> {
    caller_record[..4].copy_from_slice(&u32::from(request.0).to_le_bytes());
    caller_record[4..8].copy_from_slice(&token.0.to_le_bytes());
    post_application_record(rtos, events, caller_record)
}

pub fn post_application_record(
    rtos: &mut impl ShutdownRtos,
    events: &mut UiEvents,
    caller_record: &[u8; 76],
) -> Result<(), KernelStatus> {
    let request = u32::from_le_bytes(caller_record[..4].try_into().unwrap());
    let sender = rtos.try_current_task()?;
    let destination = events.routing.queue_for(request);
    let result = rtos.post(ServiceMessage { operation: RequestId(0), sender, destination, payload: caller_record });
    if request == 0x91b && events.first_request_task.0 == 0 {
        events.first_request_task = sender;
    }
    result
}


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownPhase { Idle, Saving, Waiting, Releasing, AwaitingAudio, ReleaseFailed, CompletionPosted }

pub struct Shutdown {
    phase: ShutdownPhase,
    token: TransitionToken,
    completed: u16,
}
impl Shutdown {
    pub const fn new() -> Self {
        Self { phase: ShutdownPhase::Idle, token: TransitionToken(0), completed: 0 }
    }

    pub const fn phase(&self) -> ShutdownPhase { self.phase }

    pub fn save<D: HeaderBackupDriver, C: Callbacks, M: RecordMedium, S: Staging, B: BlockBuffer<M>>(
        &mut self,
        token: TransitionToken,
        arm: SaveArm,
        area2: &mut Area2Lifecycle<'_>,
        backing: &mut SharedBacking<'_, D>,
        version: FirmwareVersion,
        service: &mut Service<C>,
        entry: &mut Entry<'_, M, S, B>,
    ) -> Option<SaveObservation> {
        if self.phase != ShutdownPhase::Idle { return None; }
        self.token = token;
        self.phase = ShutdownPhase::Saving;
        Some(area2.save(arm.selector(), backing, version, service, entry))
    }


    pub fn receive_barrier_start(&mut self, operation: RequestId, token: TransitionToken) -> bool {
        if operation != RequestId(0x93e7) || self.phase != ShutdownPhase::Saving || token != self.token {
            return false;
        }
        self.completed = 0;
        self.phase = ShutdownPhase::Waiting;
        true
    }

    pub fn completion(
        &mut self,
        token: TransitionToken,
        source: CompletionSource,
        rtos: &mut impl ShutdownRtos,
        events: &mut UiEvents,
        notification_record: &mut [u8; 76],
        requests: &mut crate::shutdown_completion::CompletionRequests<'_>,
    ) -> Result<CompletionObservation, KernelStatus> {
        self.completion_with(token, source, |effect| match effect {
            crate::shutdown_completion::CompletionEffect::FollowOn(request) => requests.submit_request(request, rtos),
            crate::shutdown_completion::CompletionEffect::Late =>
                post_transition(rtos, events, RequestId(0x91b), TransitionToken(0), notification_record),
        })
    }

    /// Shared completion accounting, independent of the delivery transport.
    /// In particular a follow-on submission status never supplies its
    /// completion bit; only a subsequent distinct completion can do that.
    pub fn completion_with(
        &mut self,
        token: TransitionToken,
        source: CompletionSource,
        mut deliver: impl FnMut(crate::shutdown_completion::CompletionEffect) -> Result<(), KernelStatus>,
    ) -> Result<CompletionObservation, KernelStatus> {
        use crate::shutdown_completion::{self, CompletionEffect};
        let without_requests = |disposition| CompletionObservation {
            disposition,
            requests: crate::shutdown_completion::FollowOnObservation::NONE,
        };
        if token != self.token { return Ok(without_requests(CompletionDisposition::IgnoredToken)); }
        if matches!(self.phase, ShutdownPhase::Releasing | ShutdownPhase::AwaitingAudio | ShutdownPhase::ReleaseFailed | ShutdownPhase::CompletionPosted) {
            deliver(CompletionEffect::Late)?;
            return Ok(without_requests(CompletionDisposition::Late));
        }
        if self.phase != ShutdownPhase::Waiting { return Ok(without_requests(CompletionDisposition::Inactive)); }
        let bit = source.bit();
        if self.completed & bit != 0 { return Ok(without_requests(CompletionDisposition::IgnoredDuplicate)); }
        self.completed |= bit;
        let requests = shutdown_completion::follow_on(source, |request| deliver(CompletionEffect::FollowOn(request)));
        if self.completed == 0x1ff {
            self.phase = ShutdownPhase::Releasing;
            Ok(CompletionObservation { disposition: CompletionDisposition::Full, requests })
        } else {
            Ok(CompletionObservation { disposition: CompletionDisposition::Accepted, requests })
        }
    }


    pub fn reject_startup_cell(
        &mut self,
        rtos: &mut impl ShutdownRtos,
        events: &mut UiEvents,
        notification_record: &mut [u8; 76],
    ) -> Result<(), KernelStatus> {
        post_transition(rtos, events, RequestId(0x91b), TransitionToken(0), notification_record)
    }

    pub fn finish(
        &mut self,
        services: &mut impl ShutdownRelease,
        events: &mut UiEvents,
        notification_record: &mut [u8; 76],
    ) -> Result<(), KernelStatus> {
        self.finish_with(&mut RetainedRelease(services), |effects, token|
            post_transition(effects.0, events, RequestId(0x816), token, notification_record))?.legacy_status()
    }

    /// The retained synchronous boundary and portable deferred boundary share
    /// the same release prefix and returned-wait continuation.
    pub fn finish_with<R: ReleaseEffects>(
        &mut self,
        services: &mut R,
        publish: impl FnOnce(&mut R, TransitionToken) -> Result<(), KernelStatus>,
    ) -> Result<ReleaseObservation, KernelStatus> {
        match self.advance_release_with(services, publish)? {
            ReleaseStep::Returned(observation) => Ok(observation),
            ReleaseStep::Pending { .. } => unreachable!("synchronous wait returned a pending state"),
        }
    }

    pub fn advance_release_with<'a, R: ReleaseEffects<W>, W: Into<ReleaseWait>>(
        &'a mut self,
        services: &'a mut R,
        publish: impl FnOnce(&mut R, TransitionToken) -> Result<(), KernelStatus>,
    ) -> Result<ReleaseStep<'a, R, W>, KernelStatus> {
        if self.phase != ShutdownPhase::Releasing { return Err(KernelStatus(-41)); }
        let charge_status = services.stop_charge();
        let output = services.release_output();
        if output != 0 {
            self.phase = ShutdownPhase::ReleaseFailed;
            return Ok(ReleaseStep::Returned(ReleaseObservation { charge_status, continuation: ReleaseContinuation::OutputRefused(KernelStatus(output)) }));
        }
        let timer_status = services.stop_timers();
        let _ = crate::shutdown_pins::transfer_pipeline_noop();
        let completion = match services.register_audio_completion() {
            Ok(completion) => completion,
            Err(error) => return Ok(ReleaseStep::Returned(ReleaseObservation {
                charge_status, continuation: ReleaseContinuation::AudioRegistrationRefused { timer_status, error },
            })),
        };
        let audio_status = services.release_audio(completion);
        self.phase = ShutdownPhase::AwaitingAudio;
        let session = ReleaseSession { shutdown: self, services, charge_status, timer_status, audio_status, wait_type: core::marker::PhantomData };
        Ok(session.resume(publish))
    }

    #[cfg(target_arch = "arm")]
    pub unsafe fn receive_barrier_start_native(
        &mut self,
        operation: RequestId,
        token: TransitionToken,
        storage_scratch: &mut [u8; 8],
    ) -> Option<Result<crate::shutdown_start::StartupObservation, KernelStatus>> {
        if !self.receive_barrier_start(operation, token) { return None; }
        unsafe { core::ptr::write_volatile(0x15c1e5c as *mut u32, 0) };
        Some(unsafe { crate::shutdown_start::start_native(storage_scratch) })
    }

    #[cfg(target_arch = "arm")]
    pub unsafe fn receive_completion_native(
        &mut self,
        operation: RequestId,
        task8_scratch: &mut [u8; 16],
        events: &mut UiEvents,
        notification_record: &mut [u8; 76],
    ) -> Result<Option<CompletionObservation>, KernelStatus> {
        let Some(source) = CompletionSource::from_event(operation) else { return Ok(None); };
        let mut requests = crate::shutdown_completion::CompletionRequests {
            task8_readiness: crate::shutdown_requests::Task8Readiness(unsafe {
                core::ptr::read_volatile(0x409c34c4 as *const u32)
            }),
            task8_completion: crate::shutdown_requests::OwnedCompletionAddress::task8_word(),
            calendar_completion: crate::shutdown_requests::OwnedCompletionAddress::calendar(),
            task8_payload: task8_scratch,
        };
        let observation = self.completion(
            self.token, source, &mut crate::shutdown_rtos::NativeShutdownRtos,
            events, notification_record, &mut requests,
        )?;
        unsafe { core::ptr::write_volatile(0x15c1e5c as *mut u32, u32::from(self.completed)) };
        if matches!(observation.disposition, CompletionDisposition::Full | CompletionDisposition::Late) {
            unsafe { core::ptr::write_volatile(0x15b8080 as *mut u16, 0) };
        }
        if observation.disposition == CompletionDisposition::Full {
            unsafe { self.finish_native(events, notification_record) }?;
        }
        Ok(Some(observation))
    }

    #[cfg(target_arch = "arm")]
    pub unsafe fn finish_native(
        &mut self,
        events: &mut UiEvents,
        notification_record: &mut [u8; 76],
    ) -> Result<(), KernelStatus> {
        self.finish(&mut crate::shutdown_rtos::NativeShutdownRtos, events, notification_record)
    }
}
impl Default for Shutdown { fn default() -> Self { Self::new() } }

#[cfg(target_arch = "arm")]
impl ShutdownRelease for crate::shutdown_rtos::NativeShutdownRtos {
    fn stop_charge(&mut self) -> i32 {
        extern "C" { fn xm1_power_charge_stop() -> i32; }
        unsafe { xm1_power_charge_stop() }
    }

    fn release_output(&mut self) -> i32 {
        extern "C" { fn power_vg_release_output() -> i32; }
        unsafe { power_vg_release_output() }
    }

    fn stop_timers(&mut self) -> i32 {
        extern "C" { fn xm1_power_timers_stop() -> i32; }
        unsafe { xm1_power_timers_stop() }
    }

    fn register_audio_completion(&mut self) -> Result<crate::callback_registry::CallbackWord, KernelStatus> {
        extern "C" { fn xm1_power_audio_shutdown_callback() -> i32; }
        crate::shutdown_requests::register_audio_completion(
            crate::callback_registry::registry(),
            xm1_power_audio_shutdown_callback,
        ).map_err(|error| KernelStatus(crate::callback_registry::refused(error)))
    }

    fn release_audio(&mut self, completion: crate::callback_registry::CallbackWord) -> i32 {
        extern "C" { fn xm1_power_audio_release(completion: u32) -> i32; }
        unsafe { xm1_power_audio_release(completion.0 as u32) }
    }

    fn wait_current_task(&mut self, bits: u32, observed: &mut u32) -> Result<(), KernelStatus> {
        unsafe { crate::shutdown_rtos::wait_current_task(bits, observed) }
    }

    fn release_pins(&mut self) {
        let mut pins = crate::shutdown_pins::PinLifecycle::from_abi(unsafe {
            core::ptr::read_volatile(0x9743e8 as *const u32)
        });
        pins.release(&mut crate::shutdown_pins::NativePins);
        unsafe { core::ptr::write_volatile(0x9743e8 as *mut u32, pins.abi()) };
    }
}

// 0xec6748 waits on the current task's flag, bit 1.
pub fn audio_release_completion(rtos: &mut impl ShutdownRtos) -> Result<(), KernelStatus> {
    rtos.set_event_flag(2, 1)
}

#[cfg(test)]
#[path = "shutdown_tests.rs"]
mod tests;
