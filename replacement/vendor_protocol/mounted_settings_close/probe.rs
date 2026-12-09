use std::{cell::{Cell, RefCell}, fs, io::Write, rc::Rc};
use xm1_power_lifecycle::{
    application_close::{ApplicationBarrier, ApplicationClose, BarrierCompletion, BarrierCompletionPort, BarrierDispatch, BarrierRequest, BarrierRequestPort,
        CloseIdentity, CloseRequest, CloseRequestPort, CloseReceipt, CloseReceiptPort, CompletionCapability, CompletionRefusal, LateCompletion,
        ReceiptRefusal, RecordingDispatch, ReleaseDelivery, ReleaseReceipt, ReleaseReceiptRefusal, ReleaseStartRefusal, Task8RequestDispatch, Task8Service, Task8SubmitReason},
    area2::{Area2Lifecycle, Area2Record, AppendObservation, FirmwareVersion, HeaderValidation, OrdinaryRead, OrdinaryStartup, SavedCounters, RECORD_BYTES},
    area2_codec::Area2Codec,
    primitives::{PoolBlock, QueueDiagnostic, QueueId as PrimitiveQueueId, QueueRtos, QueueStorage, ReceivePoll, ServiceStatus, StorageSlot},
    record_store::{self as store, *},
    recording_continuation::{AuxiliaryRequest, CallbackAddress, CaptureRequest, Controller, Field, FinalizeRequest, InvalidControllerState, OutputKind, Runtime, StepRequest},
    shutdown::{CompletionDisposition, CompletionObservation, CompletionSource, KernelStatus, QueueId,
        RequestId, ServiceMessage, Shutdown, ShutdownPhase, ShutdownRtos, TaskId, TransitionToken},
    shutdown_persistence::{close_and_request, ClosePublication},
    shutdown_completion::{FollowOnObservation, FollowOnRequest},
    shutdown_requests::{OwnedCompletionAddress, Task8Readiness},
    shutdown_task7_8::{RegistryHandle, Task8Lifecycle, Task8Teardown},
};
mod audio_worker;
mod audio_release_fixture;
mod ordinary_actor;
mod capture_fixture;
use ordinary_actor::CaptureCase;
use audio_release_fixture::{ReleaseRig, LogicalReleaseQueue, assert_release_not_ready, drive_release, exercise_release};
use xm1_sector_save::{FrameNumber, HeaderNumberProfile, NumberPair, NumberProfile};
use xm1_settings_storage_core::{BANK_WINDOW, PREVIOUS_WINDOW, custom::{CustomCodec, CUSTOM_RECORD_BYTES},
    mirror::{BackupKey, NumberField, NumberFieldOutcome, BACKING_BYTES, HEADER_BYTES, BODY_BYTES}};
use xm1_vendor_protocol::{
    backend::BackendError,
    extra_configuration::{self as extra, CommitOutcome, ConfigurationMedium, ExtraConfiguration, HostConfigurationMedium, PageOffset},
    filesystem_catalog::{Drive, MediaPath}, filesystem_format::SectorCount,
    filesystem_mount::mount_fat16, filesystem_runtime::HostVolume, filesystem_worker::SectorFileWorker,
};
#[path = "../mounted_session/settings.rs"]
mod settings;
#[path = "../save_fixture_support.rs"]
mod save_fixture_support;

const VERSION: FirmwareVersion = FirmwareVersion { major: 1, minor: 80 };

fn regular_file(path: &str) -> Vec<u8> {
    assert!(fs::metadata(path).unwrap().is_file());
    fs::read(path).unwrap()
}
fn write_new(path: &str, bytes: &[u8]) {
    fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap().write_all(bytes).unwrap();
}

#[derive(Clone, Copy, Debug)]
enum CloseObservation {
    Begin(BeginOutcome),
    Dispatch(DispatchOutcome),
    Delivery(DeliveryOutcome),
}
#[derive(Clone, Copy, Debug)]
enum BeginOutcome { Refused, Published, PublicationRefused }
#[derive(Clone, Copy, Debug)]
enum DispatchOutcome { Deferred, Rejected, Published, PublicationRefused }
#[derive(Clone, Copy, Debug)]
enum DeliveryOutcome { Consumed, Refused(ReceiptRefusal) }
#[derive(Clone, Copy)]
struct CloseEvent { observation: CloseObservation, phase: ShutdownPhase }

struct CloseDiagnostics {
    events: [Option<CloseEvent>; 4],
    capacity: usize,
    retained: usize,
    dropped: usize,
}
impl CloseDiagnostics {
    fn new(capacity: usize) -> Self {
        assert!((1..=4).contains(&capacity));
        Self { events: [None; 4], capacity, retained: 0, dropped: 0 }
    }
    fn record(&mut self, observation: CloseObservation, phase: ShutdownPhase) {
        if self.retained < self.capacity {
            self.events[self.retained] = Some(CloseEvent { observation, phase });
            self.retained += 1;
        } else {
            self.dropped += 1;
        }
    }
    fn begin<E>(&mut self, result: &Option<ClosePublication<E>>, phase: ShutdownPhase) {
        let outcome = match result {
            None => BeginOutcome::Refused,
            Some(publication) if publication.continuation.is_ok() => BeginOutcome::Published,
            Some(_) => BeginOutcome::PublicationRefused,
        };
        self.record(CloseObservation::Begin(outcome), phase);
    }
    fn dispatch(&mut self, result: &RecordingDispatch<'_>, phase: ShutdownPhase) {
        let outcome = match result {
            RecordingDispatch::Deferred(_) => DispatchOutcome::Deferred,
            RecordingDispatch::Rejected { .. } => DispatchOutcome::Rejected,
            RecordingDispatch::AcknowledgementPublished(Ok(())) => DispatchOutcome::Published,
            RecordingDispatch::AcknowledgementPublished(Err(_)) => DispatchOutcome::PublicationRefused,
        };
        self.record(CloseObservation::Dispatch(outcome), phase);
    }
    fn delivery(&mut self, result: &Result<(), xm1_power_lifecycle::application_close::RejectedReceipt<'_>>, phase: ShutdownPhase) {
        let outcome = match result {
            Ok(()) => DeliveryOutcome::Consumed,
            Err(refused) => DeliveryOutcome::Refused(refused.reason),
        };
        self.record(CloseObservation::Delivery(outcome), phase);
    }
    fn write(&self, path: &str) {
        let mut output = fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap();
        writeln!(output, "clock=none retained={} dropped={} complete={}", self.retained, self.dropped, self.dropped == 0).unwrap();
        for (index, event) in self.events[..self.retained].iter().enumerate() {
            let event = event.unwrap();
            write!(output, "owner=1 operation=1 seq={} ", index + 1).unwrap();
            match event.observation {
                CloseObservation::Begin(outcome) => write!(output, "begin {outcome:?}").unwrap(),
                CloseObservation::Dispatch(outcome) => write!(output, "dispatch {outcome:?}").unwrap(),
                CloseObservation::Delivery(DeliveryOutcome::Consumed) => write!(output, "delivery Consumed").unwrap(),
                CloseObservation::Delivery(DeliveryOutcome::Refused(reason)) => write!(output, "delivery Refused({reason:?})").unwrap(),
            }
            writeln!(output, " {:?}", event.phase).unwrap();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    SettingsRead,
    SettingsProgram,
    SettingsErase,
    ExtraCommit,
    ExtraRead,
    ExtraProgram(Bank, PageOffset),
    ExtraErase,
    Publish(RequestId, TaskId, QueueId, [u8; 12]),
    OwnedPublish(RequestId, QueueId, TransitionToken),
    ReceiptPublish(RequestId, QueueId, TransitionToken),
}
type Events = RefCell<Vec<Event>>;

struct ExtraMedium<'a, 'log> {
    medium: HostConfigurationMedium<'a>,
    events: &'log Events,
    refuse_program: bool,
}
impl ConfigurationMedium for ExtraMedium<'_, '_> {
    fn read(&mut self, bank: Bank, page: PageOffset, output: &mut [u8; extra::RECORD_BYTES]) -> Result<(), BackendError> {
        self.events.borrow_mut().push(Event::ExtraRead);
        self.medium.read(bank, page, output)
    }
    fn program(&mut self, bank: Bank, page: PageOffset, input: &[u8; extra::RECORD_BYTES]) -> Result<(), BackendError> {
        self.events.borrow_mut().push(Event::ExtraProgram(bank, page));
        if self.refuse_program { return Err(BackendError::Medium(-63)); }
        self.medium.program(bank, page, input)
    }
    fn erase(&mut self, bank: Bank) -> Result<(), BackendError> {
        self.events.borrow_mut().push(Event::ExtraErase);
        self.medium.erase(bank)
    }
}

struct PublicationPort<'a> { events: &'a Events, refuse: bool }
impl ShutdownRtos for PublicationPort<'_> {
    fn current_task(&mut self) -> TaskId { TaskId(42) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        self.events.borrow_mut().push(Event::Publish(message.operation, message.sender, message.destination, message.payload.try_into().unwrap()));
        if self.refuse { Err(KernelStatus(-41)) } else { Ok(()) }
    }
    fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { panic!("publication must not execute the continuation") }
}
extern "C" fn completion_address() -> i32 { panic!("completion is a publication identity only") }

struct OwnedQueue<'id, 'log> {
    events: &'log Events,
    refuse_request: bool,
    refuse_receipt: bool,
    request: Option<CloseRequest<'id>>,
    receipt: Option<CloseReceipt<'id>>,
}
impl<'id> CloseRequestPort<'id> for OwnedQueue<'id, '_> {
    fn post_request(&mut self, request: CloseRequest<'id>) -> Result<(), KernelStatus> {
        self.events.borrow_mut().push(Event::OwnedPublish(request.operation(), request.destination(), request.token()));
        if self.refuse_request { return Err(KernelStatus(-41)); }
        assert!(self.request.replace(request).is_none());
        Ok(())
    }
}
impl<'id> CloseReceiptPort<'id> for OwnedQueue<'id, '_> {
    fn post_receipt(&mut self, receipt: CloseReceipt<'id>) -> Result<(), KernelStatus> {
        self.events.borrow_mut().push(Event::ReceiptPublish(receipt.operation(), receipt.destination(), receipt.token()));
        if self.refuse_receipt { return Err(KernelStatus(-42)); }
        assert!(self.receipt.replace(receipt).is_none());
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Task8Effect {
    Ready, Pending, ClearOperation, ClearConfiguration, Registry, Unregister, ClearReadiness,
    Callback(Result<(), KernelStatus>), Poll, ReleaseBlock, DeletePool, ReleaseStorage(StorageSlot),
    ClearActive, DeleteQueue, Diagnostic(QueueDiagnostic, ServiceStatus), Error(ServiceStatus), Stop,
}
type Task8Trace = Rc<RefCell<Vec<Task8Effect>>>;

struct LogicalTask8 {
    readiness: Cell<Task8Readiness>,
    pending: Cell<bool>,
    configuration_live: bool,
    registered: bool,
    stopped: bool,
    unregister_status: ServiceStatus,
    stop_status: ServiceStatus,
    trace: Task8Trace,
}
impl Task8Lifecycle for LogicalTask8 {
    fn readiness(&mut self) -> Task8Readiness {
        self.trace.borrow_mut().push(Task8Effect::Ready);
        self.readiness.get()
    }
    fn shutdown_pending(&mut self) -> bool {
        self.trace.borrow_mut().push(Task8Effect::Pending);
        self.pending.get()
    }
    fn clear_operation(&mut self) {
        assert!(self.pending.replace(false));
        self.trace.borrow_mut().push(Task8Effect::ClearOperation);
    }
    fn clear_configuration_runtime(&mut self) {
        assert!(self.configuration_live);
        self.configuration_live = false;
        self.trace.borrow_mut().push(Task8Effect::ClearConfiguration);
    }
    fn registry_handle(&mut self) -> RegistryHandle {
        assert!(self.registered);
        self.trace.borrow_mut().push(Task8Effect::Registry);
        RegistryHandle(1)
    }
    fn unregister(&mut self, handle: RegistryHandle) -> ServiceStatus {
        assert_eq!(handle, RegistryHandle(1));
        assert!(self.registered);
        if self.unregister_status.0 == 0 { self.registered = false; }
        self.trace.borrow_mut().push(Task8Effect::Unregister);
        self.unregister_status
    }
    fn clear_readiness(&mut self) {
        assert!(!self.registered);
        self.readiness.set(Task8Readiness(0));
        self.trace.borrow_mut().push(Task8Effect::ClearReadiness);
    }
    fn stop_task8(&mut self) -> ServiceStatus {
        self.trace.borrow_mut().push(Task8Effect::Stop);
        self.stopped = self.stop_status.0 == 0;
        self.stop_status
    }
}

struct LogicalTask8Queues { trace: Task8Trace, delete_status: ServiceStatus, drained: bool }
impl QueueRtos for LogicalTask8Queues {
    fn receive_poll(&mut self, queue: PrimitiveQueueId) -> ReceivePoll {
        assert_eq!(queue.slot(), 8);
        self.trace.borrow_mut().push(Task8Effect::Poll);
        if self.drained { ReceivePoll::Stopped(ServiceStatus(0)) }
        else { self.drained = true; ReceivePoll::Message(PoolBlock(1)) }
    }
    fn release_block(&mut self, queue: PrimitiveQueueId, block: PoolBlock) -> ServiceStatus {
        assert_eq!((queue.slot(), block), (8, PoolBlock(1)));
        self.trace.borrow_mut().push(Task8Effect::ReleaseBlock);
        ServiceStatus(0)
    }
    fn delete_pool(&mut self, queue: PrimitiveQueueId) -> ServiceStatus {
        assert_eq!(queue.slot(), 8);
        self.trace.borrow_mut().push(Task8Effect::DeletePool);
        ServiceStatus(0)
    }
    fn delete_queue(&mut self, queue: PrimitiveQueueId) -> ServiceStatus {
        assert_eq!(queue.slot(), 8);
        self.trace.borrow_mut().push(Task8Effect::DeleteQueue);
        self.delete_status
    }
}
struct LogicalTask8Storage { trace: Task8Trace, active: bool }
impl QueueStorage for LogicalTask8Storage {
    fn release_storage(&mut self, slot: StorageSlot) -> ServiceStatus {
        self.trace.borrow_mut().push(Task8Effect::ReleaseStorage(slot));
        ServiceStatus(0)
    }
    fn clear_active(&mut self, queue: PrimitiveQueueId) {
        assert_eq!(queue.slot(), 8);
        assert!(self.active);
        self.active = false;
        self.trace.borrow_mut().push(Task8Effect::ClearActive);
    }
    fn diagnostic(&mut self, operation: QueueDiagnostic, channel: u32, status: ServiceStatus) {
        assert_eq!(channel, 8);
        self.trace.borrow_mut().push(Task8Effect::Diagnostic(operation, status));
    }
    fn record_error(&mut self, status: ServiceStatus) { self.trace.borrow_mut().push(Task8Effect::Error(status)); }
}

enum QueuedFollowOn<'id> { External(BarrierRequest<'id>), Task8 }
impl QueuedFollowOn<'_> {
    fn kind(&self) -> FollowOnRequest {
        match self { Self::External(request) => request.kind(), Self::Task8 => FollowOnRequest::Task8 }
    }
}

struct BarrierQueue<'id> {
    task8: Option<Task8Service<'id, LogicalTask8>>,
    task8_trace: Task8Trace,
    task8_callback: Result<(), KernelStatus>,
    refusal: Option<(FollowOnRequest, KernelStatus)>,
    attempts: Vec<FollowOnRequest>,
    requests: Vec<QueuedFollowOn<'id>>,
    completions: Vec<BarrierCompletion<'id>>,
    late: Vec<(CompletionSource, TransitionToken)>,
    late_status: Result<(), KernelStatus>,
}
impl<'id> BarrierQueue<'id> {
    fn new(scenario: &str) -> Self {
        let task8_trace = Rc::new(RefCell::new(Vec::new()));
        Self {
            task8: None,
            task8_trace,
            task8_callback: if scenario == "barrier-task8-callback-refused" { Err(KernelStatus(-74)) } else { Ok(()) },
            refusal: match scenario {
                "barrier-optional-refused" => Some((FollowOnRequest::Optional, KernelStatus(-61))),
                "barrier-task8-refused" => Some((FollowOnRequest::Task8, KernelStatus(-62))),
                "barrier-calendar-refused" => Some((FollowOnRequest::Calendar, KernelStatus(-63))),
                _ => None,
            },
            attempts: Vec::new(), requests: Vec::new(), completions: Vec::new(),
            late: Vec::new(), late_status: Ok(()),
        }
    }
    fn new_owned(barrier: &mut ApplicationBarrier<'id>, scenario: &str) -> Self {
        let mut queue = Self::new(scenario);
        let task = LogicalTask8 {
            readiness: Cell::new(Task8Readiness(u32::from(scenario != "barrier-task8-unready"))),
            pending: Cell::new(false), configuration_live: true, registered: true, stopped: false,
            unregister_status: ServiceStatus(if scenario == "barrier-task8-unregister-refused" { -71 } else { 0 }),
            stop_status: ServiceStatus(if scenario == "barrier-task8-stop-failed" { -73 } else { 0 }),
            trace: queue.task8_trace.clone(),
        };
        queue.task8 = Some(barrier.task8_service(task).unwrap());
        queue
    }
}
impl<'id> BarrierCompletionPort<'id> for BarrierQueue<'id> {
    fn post_completion(&mut self, completion: BarrierCompletion<'id>) -> Result<(), KernelStatus> {
        if completion.source() == CompletionSource::Task8 {
            self.task8_trace.borrow_mut().push(Task8Effect::Callback(self.task8_callback));
            self.task8_callback?;
        }
        self.completions.push(completion);
        Ok(())
    }
}
impl<'id> BarrierRequestPort<'id> for BarrierQueue<'id> {
    fn task8_readiness(&mut self) -> Task8Readiness { self.task8.as_ref().unwrap().task().readiness.get() }
    fn post_request(&mut self, request: BarrierRequest<'id>) -> Result<(), KernelStatus> {
        self.attempts.push(request.kind());
        if let Some((kind, status)) = self.refusal {
            if request.kind() == kind { return Err(status); }
        }
        if request.kind() == FollowOnRequest::Task8 {
            let service = self.task8.as_mut().unwrap();
            let request = request.into_external_completion().unwrap_err();
            service.submit(request).map_err(|_| KernelStatus(-255))?;
            assert!(!service.task().pending.replace(true));
            self.requests.push(QueuedFollowOn::Task8);
        } else {
            self.requests.push(QueuedFollowOn::External(request));
        }
        Ok(())
    }
    fn post_late(&mut self, notification: LateCompletion<'id>) -> Result<(), KernelStatus> {
        self.late.push((notification.source(), notification.token()));
        self.late_status
    }
}

fn consume_task8_request<'id>(queue: &mut BarrierQueue<'id>, scenario: &str, token: TransitionToken) -> Option<BarrierCompletion<'id>> {
    use Task8Effect::*;
    assert!(queue.completions.is_empty());
    let mut service = queue.task8.take().unwrap();
    let mut queues = LogicalTask8Queues { trace: queue.task8_trace.clone(), drained: false,
        delete_status: ServiceStatus(if scenario == "barrier-task8-queue-failed" { -72 } else { 0 }) };
    let mut storage = LogicalTask8Storage { trace: queue.task8_trace.clone(), active: true };
    if scenario == "barrier-task8-consumer-unready" {
        service.task().readiness.set(Task8Readiness(0));
        assert!(matches!(service.dispatch(&mut queues, &mut storage, queue), Task8RequestDispatch::NotAdmitted));
        assert_eq!(*queue.task8_trace.borrow(), [Ready]);
        assert!(service.task().pending.get() && service.task().configuration_live && service.task().registered && storage.active);
        assert!(queue.completions.is_empty());
        service.task().readiness.set(Task8Readiness(1));
        service.task().pending.set(false);
        assert!(matches!(service.dispatch(&mut queues, &mut storage, queue), Task8RequestDispatch::NotAdmitted));
        assert_eq!(*queue.task8_trace.borrow(), [Ready, Ready, Pending]);
        assert!(service.task().configuration_live && service.task().registered && storage.active);
        assert!(queue.completions.is_empty());
        queue.task8_trace.borrow_mut().clear();
        service.task().pending.set(true);
        println!("Task8 consumer readiness and pending-operation refusal retained the same issued request; no callback, teardown or implicit retry");
    }
    let dispatch = service.dispatch(&mut queues, &mut storage, queue);
    let mut expected = vec![Ready, Pending, ClearOperation, ClearConfiguration, Registry, Unregister];
    let task = service.task();
    assert!(!task.pending.get() && !task.configuration_live);
    let result = if scenario == "barrier-task8-unregister-refused" {
        assert!(matches!(dispatch, Task8RequestDispatch::UnregisterFailed(ServiceStatus(-71))));
        assert!(task.registered && storage.active && !task.stopped);
        println!("Task8 unregister refused: operation/configuration cleared; readiness, registration and queue retained, no callback or stop");
        assert_eq!(task.readiness.get(), Task8Readiness(1));
        assert!(queue.completions.is_empty());
        None
    } else {
        let Task8RequestDispatch::AfterUnregister { publication, teardown } = dispatch else { panic!("Task8 unregister not completed") };
        assert_eq!(publication, queue.task8_callback);
        expected.extend([ClearReadiness, Callback(publication), Poll, ReleaseBlock, Poll, DeletePool,
            ReleaseStorage(StorageSlot(7)), ReleaseStorage(StorageSlot(127)), ClearActive, DeleteQueue]);
        let expected_teardown = if scenario == "barrier-task8-queue-failed" {
            expected.extend([Diagnostic(QueueDiagnostic::Delete, ServiceStatus(-72)), Error(ServiceStatus(-72))]);
            Task8Teardown::QueueDestroyFailed(ServiceStatus(-72))
        } else {
            expected.push(Stop);
            if scenario == "barrier-task8-stop-failed" { Task8Teardown::StopFailed(ServiceStatus(-73)) }
            else { Task8Teardown::Stopped }
        };
        assert_eq!(teardown, expected_teardown);
        assert!(!task.registered && !storage.active);
        assert_eq!(task.readiness.get(), Task8Readiness(0));
        assert_eq!(task.stopped, teardown == Task8Teardown::Stopped);
        assert_eq!(queue.completions.len(), usize::from(publication.is_ok()));
        println!("Task8 callback publication={publication:?}, teardown={teardown:?}; publication is not barrier receipt");
        queue.completions.pop()
    };
    assert_eq!(*queue.task8_trace.borrow(), expected);
    println!("Task8 real logical lifecycle effects: {expected:?}");
    if let Some(completion) = &result { assert_eq!((completion.source(), completion.token()), (CompletionSource::Task8, token)); }
    assert!(matches!(service.dispatch(&mut queues, &mut storage, queue), Task8RequestDispatch::Empty));
    assert_eq!(*queue.task8_trace.borrow(), expected);
    queue.task8 = Some(service);
    result
}



fn published<'id>(capability: &CompletionCapability<'id>, queue: &mut BarrierQueue<'id>) -> BarrierCompletion<'id> {
    assert!(queue.completions.is_empty());
    assert_eq!(capability.publish(queue), Ok(()));
    let completion = queue.completions.pop().unwrap();
    assert_eq!((completion.source(), completion.token()), (capability.source(), capability.token()));
    completion
}

fn delivered<'id>(barrier: &mut ApplicationBarrier<'id>, completion: BarrierCompletion<'id>,
    queue: &mut BarrierQueue<'id>) -> CompletionObservation {
    let BarrierDispatch::Observed(Ok(observation)) = barrier.receive(completion, queue) else { panic!("owner completion refused") };
    observation
}

fn deliver_initial<'id>(barrier: &mut ApplicationBarrier<'id>, source: CompletionSource,
    queue: &mut BarrierQueue<'id>) -> CompletionObservation {
    let capability = barrier.initial_completion(source).unwrap();
    let phase = barrier.phase();
    let completion = published(&capability, queue);
    assert_eq!(barrier.phase(), phase, "publication is not delivery");
    delivered(barrier, completion, queue)
}

fn exercise_barrier<'id>(mut barrier: ApplicationBarrier<'id>, initial: BarrierCompletion<'id>, scenario: &str,
    seed_path: &str, medium_path: &str) {
    use CompletionSource::*;
    use CompletionDisposition::*;
    assert_eq!(barrier.phase(), ShutdownPhase::Waiting);
    let token = initial.token();
    for source in [Optional, Task8, Calendar] { assert!(barrier.initial_completion(source).is_none()); }
    let mut queue = BarrierQueue::new_owned(&mut barrier, scenario);
    let release_rig = ReleaseRig::new(scenario);
    let mut release = LogicalReleaseQueue::new(scenario, &release_rig);
    assert_release_not_ready(&mut barrier, &mut release);
    assert_eq!(initial.source(), Settings);
    let first = delivered(&mut barrier, initial, &mut queue);
    assert_eq!(first.disposition, Accepted);
    let expected_optional = if scenario == "barrier-optional-refused" { Err(KernelStatus(-61)) } else { Ok(()) };
    let expected_task8 = if matches!(scenario, "barrier-task8-unready" | "barrier-task8-refused") { Err(KernelStatus(-255)) } else { Ok(()) };
    assert_eq!(first.requests, FollowOnObservation { optional: Some(expected_optional), task8: Some(expected_task8), calendar: None });
    let mut expected_attempts = vec![FollowOnRequest::Optional];
    if scenario != "barrier-task8-unready" { expected_attempts.push(FollowOnRequest::Task8); }
    assert_eq!(queue.attempts, expected_attempts);
    let expected_requests: Vec<_> = [expected_optional.ok().map(|_| FollowOnRequest::Optional),
        expected_task8.ok().map(|_| FollowOnRequest::Task8)].into_iter().flatten().collect();
    assert_eq!(queue.requests.iter().map(QueuedFollowOn::kind).collect::<Vec<_>>(), expected_requests);
    assert_eq!(deliver_initial(&mut barrier, Settings, &mut queue),
        CompletionObservation { disposition: IgnoredDuplicate, requests: FollowOnObservation::NONE });
    assert_eq!(queue.attempts, expected_attempts);
    let mut accepted = 1;
    for source in [Display, Task7, Device, Auxiliary] {
        assert_eq!(deliver_initial(&mut barrier, source, &mut queue),
            CompletionObservation { disposition: Accepted, requests: FollowOnObservation::NONE });
        accepted += 1;
    }
    let mut calendar = None;
    let mut held_task8 = None;
    while !queue.requests.is_empty() {
        let request = queue.requests.remove(0);
        let kind = request.kind();
        let completion = if let QueuedFollowOn::Task8 = request {
            let result = consume_task8_request(&mut queue, scenario, token);
            assert_eq!(barrier.phase(), ShutdownPhase::Waiting);
            assert_release_not_ready(&mut barrier, &mut release);
            let Some(completion) = result else { continue; };
            if scenario == "barrier-task8-receipt-withheld" {
                held_task8 = Some(completion);
                continue;
            }
            completion
        } else {
            let QueuedFollowOn::External(request) = request else { unreachable!() };
            assert_eq!(request.token(), token);
            let capability = request.into_external_completion().unwrap();
            assert_eq!(capability.source(), kind.source());
            published(&capability, &mut queue)
        };
        assert_eq!(barrier.phase(), ShutdownPhase::Waiting);
        let observation = delivered(&mut barrier, completion, &mut queue);
        assert_eq!(observation.disposition, Accepted);
        accepted += 1;
        if kind == FollowOnRequest::Optional {
            let expected = if scenario == "barrier-calendar-refused" { Err(KernelStatus(-63)) } else { Ok(()) };
            assert_eq!(observation.requests, FollowOnObservation { optional: None, task8: None, calendar: Some(expected) });
            calendar = Some(expected);
            expected_attempts.push(FollowOnRequest::Calendar);
        } else {
            assert_eq!(observation.requests, FollowOnObservation::NONE);
        }
    }
    assert_eq!(queue.attempts, expected_attempts);
    assert!(queue.late.is_empty() && queue.completions.is_empty());
    if expected_task8.is_err() {
        assert!(queue.task8_trace.borrow().is_empty());
        assert!(!queue.task8.as_ref().unwrap().task().pending.get());
    }
    assert_eq!(barrier.phase(), ShutdownPhase::Waiting, "Storage is independently withheld");
    let missing = match scenario {
        "barrier-optional-refused" => 2,
        "barrier-task8-unready" | "barrier-task8-refused" | "barrier-calendar-refused" |
        "barrier-task8-unregister-refused" | "barrier-task8-callback-refused" => 1,
        _ => 0,
    };
    assert_eq!(accepted, 8 - missing - usize::from(held_task8.is_some()));
    println!("owned follow-ons: Settings optional={expected_optional:?} task8={expected_task8:?}; Optional calendar={calendar:?}; attempts={expected_attempts:?}; {accepted} distinct deliveries, Storage withheld, Waiting");
    assert_release_not_ready(&mut barrier, &mut release);
    println!("owned logical release refused before all-nine; no attempted release effects");
    if scenario == "barrier-task8-receipt-withheld" {
        reject_swapped_task8(token, seed_path, medium_path);
    }
    if scenario == "barrier-withheld" { return; }
    let storage_delivery = deliver_initial(&mut barrier, Storage, &mut queue);
    let (final_source, final_delivery) = if let Some(completion) = held_task8 {
        assert_eq!(storage_delivery.disposition, Accepted);
        assert_eq!(barrier.phase(), ShutdownPhase::Waiting);
        assert_release_not_ready(&mut barrier, &mut release);
        println!("Task8 callback published and service teardown completed; all other eight receipts delivered, logical release still refused until Task8 receipt");
        let completion = reject_foreign_task8(completion, seed_path, medium_path);
        (Task8, delivered(&mut barrier, completion, &mut queue))
    } else { (Storage, storage_delivery) };
    if missing != 0 {
        assert_eq!(final_delivery.disposition, Accepted);
        assert_eq!(barrier.phase(), ShutdownPhase::Waiting);
        println!("owned barrier remains Waiting after {} distinct deliveries; refused follow-on supplied no completion", accepted + 1);
        assert_release_not_ready(&mut barrier, &mut release);
        return;
    }
    assert_eq!(final_delivery, CompletionObservation { disposition: Full, requests: FollowOnObservation::NONE });
    assert_eq!(barrier.phase(), ShutdownPhase::Releasing);
    assert_eq!(deliver_initial(&mut barrier, Settings, &mut queue),
        CompletionObservation { disposition: Late, requests: FollowOnObservation::NONE });
    assert_eq!(queue.late, [(Settings, token)]);
    assert_eq!(queue.attempts, expected_attempts);
    queue.late_status = Err(KernelStatus(-64));
    let capability = barrier.initial_completion(Display).unwrap();
    let completion = published(&capability, &mut queue);
    assert!(matches!(barrier.receive(completion, &mut queue), BarrierDispatch::Observed(Err(KernelStatus(-64)))));
    assert_eq!(queue.late, [(Settings, token), (Display, token)]);
    assert_eq!(barrier.phase(), ShutdownPhase::Releasing);
    assert_eq!(queue.attempts, expected_attempts);
    println!("owned barrier: ninth distinct {final_source:?} delivery Full/Releasing; late Settings notification accepted, late Display notification refused, no follow-on replay or release");
    exercise_release(&mut barrier, &mut release, token, seed_path, medium_path);
}

struct Recording {
    words: [u32; 12],
    states: [u16; 2],
    events: Vec<(Controller, u16)>,
    channels: Vec<bool>,
}
fn field_index(field: Field) -> usize {
    match field {
        Field::Selector => 0, Field::SavedCallback => 1, Field::Request => 2,
        Field::ActiveSelector => 3, Field::Callback => 4, Field::OutputKind => 5,
        Field::Required => 6, Field::Started => 7, Field::Done => 8,
        Field::CaptureReady => 9, Field::OutputActive => 10,
    }
}
fn controller_index(controller: Controller) -> usize {
    match controller { Controller::Output => 0, Controller::Continuation => 1 }
}
impl Recording {
    fn new(output: u16, continuation: u16) -> Self {
        let mut words = [0x6c; 12];
        // Unrelated raw message has the same operation but Snapshot selector;
        // it must not become the typed close's request or callback owner.
        words[field_index(Field::Selector)] = 1;
        Self { words, states: [output, continuation], events: Vec::new(), channels: Vec::new() }
    }
}
impl Runtime for Recording {
    fn word(&self, field: Field) -> u32 { self.words[field_index(field)] }
    fn set_word(&mut self, field: Field, value: u32) { self.words[field_index(field)] = value; }
    fn state(&self, controller: Controller) -> u16 { self.states[controller_index(controller)] }
    fn set_state(&mut self, controller: Controller, state: u16) { self.states[controller_index(controller)] = state; }
    fn set_event(&mut self, controller: Controller, event: u16) { self.events.push((controller,event)); }
    fn current_operation(&self) -> u16 { 0x13e7 }
    fn defer_current(&mut self) { panic!("typed defer must return its own request, not notify for the unrelated raw message") }
    fn channel_enabled(&mut self, enabled: bool) { self.channels.push(enabled); }
    fn save_current_request(&mut self) { panic!("do not save unrelated raw Snapshot") }
    fn clear_saved_request(&mut self) { panic!("do not clear unrelated raw request") }
    fn step_request(&mut self, _: StepRequest) -> i32 { panic!("Close has no engine work") }
    fn capture_request(&mut self, _: CaptureRequest) -> i32 { panic!("Close has no engine work") }
    fn output_request(&mut self, _: OutputKind) -> i32 { panic!("Close has no engine work") }
    fn finalize_request(&mut self, _: FinalizeRequest) -> i32 { panic!("Close has no engine work") }
    fn auxiliary_request(&mut self, _: AuxiliaryRequest) -> i32 { panic!("Close has no engine work") }
    fn auxiliary_state(&mut self) -> u32 { panic!("Close has no engine work") }
    fn finish_auxiliary(&mut self) -> i32 { panic!("Close has no engine work") }
    fn request_service_stop(&mut self) { panic!("Close has no engine work") }
    fn callback(&mut self, _: CallbackAddress) { panic!("never dispatch a raw callback address") }
}

struct Medium<'a> {
    banks: Vec<u8>,
    refuse_program: bool,
    programs: usize,
    erases: usize,
    reads: usize,
    events: &'a Events,
}
impl<'a> Medium<'a> {
    fn open(path: &str, refuse_program: bool, events: &'a Events) -> Self {
        let banks = regular_file(path);
        assert_eq!(banks.len(), 2 * BLOCK_BYTES);
        Self { banks, refuse_program, programs: 0, erases: 0, reads: 0, events }
    }
    fn range(kind: RecordKind, bank: Bank, offset: BytePosition, length: usize) -> core::ops::Range<usize> {
        assert_eq!(kind, RecordKind::Kind2, "area3 registration close must not access its record medium");
        let offset = usize::try_from(offset.0).unwrap();
        assert!(offset + length <= BLOCK_BYTES);
        let start = bank as usize * BLOCK_BYTES + offset;
        start..start + length
    }
}
impl RecordMedium for Medium<'_> {
    fn read(&mut self, kind: RecordKind, bank: Bank, offset: BytePosition, output: &mut [u8]) -> Result<(), MediumError> {
        self.events.borrow_mut().push(Event::SettingsRead);
        self.reads += 1;
        output.copy_from_slice(&self.banks[Self::range(kind, bank, offset, output.len())]);
        Ok(())
    }
    fn program(&mut self, kind: RecordKind, bank: Bank, offset: BytePosition, bytes: &[u8]) -> Result<(), MediumError> {
        self.events.borrow_mut().push(Event::SettingsProgram);
        self.programs += 1;
        let range = Self::range(kind, bank, offset, bytes.len());
        if self.refuse_program { return Err(MediumError(-63)); }
        for (destination, byte) in self.banks[range].iter_mut().zip(bytes) { *destination &= byte; }
        Ok(())
    }
    fn erase(&mut self, kind: RecordKind, bank: Bank) -> Result<(), MediumError> {
        self.events.borrow_mut().push(Event::SettingsErase);
        self.erases += 1;
        self.banks[Self::range(kind, bank, BytePosition(0), BLOCK_BYTES)].fill(0xff);
        Ok(())
    }
}

struct Stage {
    zero: [u8; 0x60], one: [u8; 0x1000], two: [u8; RECORD_BYTES],
    three: [u8; 0x600], four: [u8; 0x600],
}
impl Stage {
    fn new() -> Self { Self { zero: [0;0x60], one: [0;0x1000], two: [0;RECORD_BYTES], three: [0;0x600], four: [0;0x600] } }
}
impl Staging for Stage {
    fn bytes(&mut self, kind: RecordKind) -> &mut [u8] {
        match kind { RecordKind::Kind0 => &mut self.zero, RecordKind::Kind1 => &mut self.one,
            RecordKind::Kind2 => &mut self.two, RecordKind::Kind3 => &mut self.three, RecordKind::Kind4 => &mut self.four }
    }
}
enum Codec { Area2(Area2Codec), Area3(CustomCodec) }
impl Callbacks for Codec {
    fn check(&mut self, bytes: &mut [u8]) -> CheckVerdict {
        match self { Self::Area2(codec) => codec.check(bytes), Self::Area3(codec) => codec.check(bytes) }
    }
    fn seal(&mut self, bytes: &mut [u8]) {
        match self { Self::Area2(codec) => codec.seal(bytes), Self::Area3(codec) => codec.seal(bytes) }
    }
}
fn register_area2(service: &mut Service<Codec>) -> Handle {
    service.register(RecordKind::Kind2, RecordBytes(RECORD_BYTES as u16), RecordCount(0x3e), SequenceOffset(0), Codec::Area2(Area2Codec)).unwrap()
}
fn register_area3(service: &mut Service<Codec>) -> Handle {
    service.register(RecordKind::Kind3, RecordBytes(CUSTOM_RECORD_BYTES as u16), RecordCount(0xfe), SequenceOffset(0), Codec::Area3(CustomCodec)).unwrap()
}
fn blocks() -> Box<[[u8; BLOCK_BYTES];2]> {
    vec![[0; BLOCK_BYTES]; 2].into_boxed_slice().try_into().ok().unwrap()
}
fn latest(entry: &mut store::Entry<'_, Medium<'_>, Stage>, service: &mut Service<Codec>, handle: Handle) -> (Candidate, Area2Record) {
    let registration = service.get_mut(handle).unwrap();
    match entry.read_latest(&mut registration.area, &mut registration.callbacks, None) {
        Latest::Found { candidate, record } => (candidate, Area2Record(record.try_into().unwrap())),
        result => panic!("expected valid area2 record, got {result:?}"),
    }
}

fn begin_equal<'id>(other: &mut ApplicationClose<'id>, token: TransitionToken,
    seed_path: &str, medium_path: &str) -> CloseRequest<'id> {
    let events = Events::default();
    let mut medium = Medium::open(medium_path, false, &events);
    let mut stage = Stage::new();
    let mut cache = CacheState::new();
    let mut blocks = blocks();
    let mut service = Service::new();
    service.open(&mut stage).unwrap();
    let area2 = register_area2(&mut service);
    let area3 = register_area3(&mut service);
    let mut entry = store::Entry::new(&mut medium, &mut stage, &mut blocks, &mut cache);
    let (_, prior) = latest(&mut entry, &mut service, area2);
    let mut working = prior;
    let mut snapshot = prior;
    let mut owner = Area2Lifecycle::adopt(&mut working, &mut snapshot, area2, area3);
    let mut live: [u8; BACKING_BYTES] = regular_file(seed_path).try_into().unwrap();
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut backing = settings::open_backing(&mut live, &mut shadow, &keys);
    let mut queue = OwnedQueue { events: &events, refuse_request: false, refuse_receipt: false, request: None, receipt: None };
    let publication = other.begin(token, &mut owner, &mut backing, VERSION, &mut service, &mut entry, || (), &mut queue).unwrap();
    assert_eq!(publication.settings.append, AppendObservation::Equal);
    assert_eq!(publication.continuation, Ok(()));
    let request = queue.request.take().unwrap();
    assert_eq!(request.token(), token);
    request
}

fn equal_task8_barrier<'id>(identity: &'id mut CloseIdentity, token: TransitionToken,
    seed_path: &str, medium_path: &str) -> ApplicationBarrier<'id> {
    let mut close = ApplicationClose::new(identity);
    let request = begin_equal(&mut close, token, seed_path, medium_path);
    let events = Events::default();
    let mut recording_queue = OwnedQueue { events: &events, refuse_request: false, refuse_receipt: false, request: None, receipt: None };
    assert!(matches!(request.receive(&mut Recording::new(0,0), &mut recording_queue), RecordingDispatch::AcknowledgementPublished(Ok(()))));
    close.receive(recording_queue.receipt.take().unwrap()).unwrap();
    let Ok(barrier) = close.into_barrier() else { panic!("other owner did not acknowledge") };
    barrier
}

#[derive(Default)]
struct CapturedTask8<'id>(Option<BarrierRequest<'id>>);
impl<'id> BarrierRequestPort<'id> for CapturedTask8<'id> {
    fn task8_readiness(&mut self) -> Task8Readiness { Task8Readiness(1) }
    fn post_request(&mut self, request: BarrierRequest<'id>) -> Result<(), KernelStatus> {
        if request.kind() != FollowOnRequest::Task8 { return Err(KernelStatus(-61)); }
        assert!(self.0.replace(request).is_none());
        Ok(())
    }
    fn post_late(&mut self, _: LateCompletion<'id>) -> Result<(), KernelStatus> { unreachable!() }
}

fn capture_task8<'id>(barrier: &mut ApplicationBarrier<'id>, queue: &mut BarrierQueue<'id>) -> BarrierRequest<'id> {
    let settings = barrier.initial_completion(CompletionSource::Settings).unwrap();
    let completion = published(&settings, queue);
    let mut capture = CapturedTask8::default();
    let BarrierDispatch::Observed(Ok(observation)) = barrier.receive(completion, &mut capture) else { panic!("Settings refused") };
    assert_eq!(observation.disposition, CompletionDisposition::Accepted);
    assert_eq!(observation.requests.task8, Some(Ok(())));
    capture.0.take().unwrap()
}

fn assert_task8_untouched(queue: &BarrierQueue<'_>, pending: bool) {
    let task = queue.task8.as_ref().unwrap().task();
    assert_eq!(task.pending.get(), pending);
    assert!(task.configuration_live && task.registered && !task.stopped);
    assert_eq!(task.readiness.get(), Task8Readiness(1));
    assert!(queue.task8_trace.borrow().is_empty() && queue.completions.is_empty());
}

fn reject_swapped_task8(token: TransitionToken, seed_path: &str, medium_path: &str) {
    let (mut a_identity, mut b_identity) = (CloseIdentity::new(), CloseIdentity::new());
    let mut a = equal_task8_barrier(&mut a_identity, token, seed_path, medium_path);
    let mut b = equal_task8_barrier(&mut b_identity, token, seed_path, medium_path);
    let mut a_queue = BarrierQueue::new_owned(&mut a, "changed");
    let mut b_queue = BarrierQueue::new_owned(&mut b, "changed");
    let a_request = capture_task8(&mut a, &mut a_queue);
    let b_request = capture_task8(&mut b, &mut b_queue);
    assert_eq!((a_request.token(), b_request.token()), (token, token));
    let rejected_a = b_queue.task8.as_mut().unwrap().submit(a_request).unwrap_err();
    let rejected_b = a_queue.task8.as_mut().unwrap().submit(b_request).unwrap_err();
    assert_eq!(rejected_a.reason, Task8SubmitReason::WrongOwner);
    assert_eq!(rejected_b.reason, Task8SubmitReason::WrongOwner);
    assert_task8_untouched(&a_queue, false);
    assert_task8_untouched(&b_queue, false);
    a_queue.post_request(rejected_a.request).unwrap();
    let rejected_b = a_queue.task8.as_mut().unwrap().submit(rejected_b.request).unwrap_err();
    assert_eq!(rejected_b.reason, Task8SubmitReason::WrongOwner);
    assert_task8_untouched(&a_queue, true);
    assert_task8_untouched(&b_queue, false);
    b_queue.post_request(rejected_b.request).unwrap();
    for (barrier, queue) in [(&mut a, &mut a_queue), (&mut b, &mut b_queue)] {
        assert_eq!(deliver_initial(barrier, CompletionSource::Settings, queue).disposition, CompletionDisposition::IgnoredDuplicate);
        assert_eq!(queue.attempts, [FollowOnRequest::Task8]);
        assert!(matches!(queue.requests.pop(), Some(QueuedFollowOn::Task8)));
        assert_task8_untouched(queue, true);
    }
    let a_completion = consume_task8_request(&mut a_queue, "changed", token).unwrap();
    let b_completion = consume_task8_request(&mut b_queue, "changed", token).unwrap();
    let BarrierDispatch::Rejected(rejected_a) = b.receive(a_completion, &mut b_queue) else { panic!("A completed B") };
    let BarrierDispatch::Rejected(rejected_b) = a.receive(b_completion, &mut a_queue) else { panic!("B completed A") };
    assert_eq!(rejected_a.reason, CompletionRefusal::WrongOwner);
    assert_eq!(rejected_b.reason, CompletionRefusal::WrongOwner);
    assert_eq!(delivered(&mut a, rejected_a.completion, &mut a_queue).disposition, CompletionDisposition::Accepted);
    assert_eq!(delivered(&mut b, rejected_b.completion, &mut b_queue).disposition, CompletionDisposition::Accepted);
    assert_eq!((a.phase(), b.phase()), (ShutdownPhase::Waiting, ShutdownPhase::Waiting));
    println!("two live equal-token Task8 service endpoints: swapped requests refused at empty and occupied contexts without effects; duplicate Settings did not submit, rightful consumers published and accepted only their own receipts");
}

fn reject_foreign_task8<'id>(completion: BarrierCompletion<'id>, seed_path: &str, medium_path: &str) -> BarrierCompletion<'id> {
    let mut identity = CloseIdentity::new();
    let mut close = ApplicationClose::new(&mut identity);
    let token = completion.token();
    let request = begin_equal(&mut close, token, seed_path, medium_path);
    let events = Events::default();
    let mut recording_queue = OwnedQueue { events: &events, refuse_request: false, refuse_receipt: false, request: None, receipt: None };
    assert!(matches!(request.receive(&mut Recording::new(0,0), &mut recording_queue), RecordingDispatch::AcknowledgementPublished(Ok(()))));
    close.receive(recording_queue.receipt.take().unwrap()).unwrap();
    let Ok(mut other) = close.into_barrier() else { panic!("other owner did not acknowledge") };
    let mut queue = BarrierQueue::new_owned(&mut other, "barrier-task8-refused");
    let first = deliver_initial(&mut other, CompletionSource::Settings, &mut queue);
    assert_eq!(first.requests.task8, Some(Err(KernelStatus(-255))));
    let mut accepted = 1;
    for source in [CompletionSource::Display, CompletionSource::Task7, CompletionSource::Device, CompletionSource::Auxiliary, CompletionSource::Storage] {
        assert_eq!(deliver_initial(&mut other, source, &mut queue).disposition, CompletionDisposition::Accepted);
        accepted += 1;
    }
    while !queue.requests.is_empty() {
        let QueuedFollowOn::External(request) = queue.requests.remove(0) else { panic!("refused task8 queued") };
        let request = if request.kind() == FollowOnRequest::Optional {
            let service = queue.task8.as_mut().unwrap();
            let rejection = service.submit(request).unwrap_err();
            assert_eq!(rejection.reason, Task8SubmitReason::WrongKind);
            assert!(queue.task8_trace.borrow().is_empty() && queue.completions.is_empty());
            assert!(service.task().configuration_live && service.task().registered);
            rejection.request
        } else { request };
        let capability = request.into_external_completion().unwrap();
        let delivered_completion = published(&capability, &mut queue);
        assert_eq!(delivered(&mut other, delivered_completion, &mut queue).disposition, CompletionDisposition::Accepted);
        accepted += 1;
    }
    assert_eq!(accepted, 8);
    let release_rig = ReleaseRig::new("changed");
    let mut release = LogicalReleaseQueue::new("changed", &release_rig);
    let attempts = queue.attempts.clone();
    assert_eq!(deliver_initial(&mut other, CompletionSource::Settings, &mut queue).disposition, CompletionDisposition::IgnoredDuplicate);
    assert_eq!(queue.attempts, attempts);
    let BarrierDispatch::Rejected(rejection) = other.receive(completion, &mut queue) else { panic!("foreign Task8 receipt accepted") };
    assert_eq!(rejection.reason, CompletionRefusal::WrongOwner);
    assert_eq!((rejection.completion.source(), rejection.completion.token()), (CompletionSource::Task8, token));
    assert_eq!(other.phase(), ShutdownPhase::Waiting);
    assert!(queue.requests.is_empty() && queue.completions.is_empty() && queue.late.is_empty());
    assert_eq!(queue.attempts, attempts);
    assert_release_not_ready(&mut other, &mut release);
    println!("equal-token foreign owner with eight receipts cannot count duplicate Settings or genuine foreign Task8 receipt; wrong-kind request returned, no Task8 effects or logical release");
    rejection.completion
}

fn reject_foreign_receipt<'id>(receipt: CloseReceipt<'id>, completion: BarrierCompletion<'id>,
    seed_path: &str, medium_path: &str) -> (CloseReceipt<'id>, BarrierCompletion<'id>) {
    let mut identity = CloseIdentity::new();
    let mut other = ApplicationClose::new(&mut identity);
    let rejected = other.receive(receipt).unwrap_err();
    assert_eq!(rejected.reason, ReceiptRefusal::Inactive);
    assert_eq!(other.phase(), ShutdownPhase::Idle);
    let request = begin_equal(&mut other, rejected.receipt.token(), seed_path, medium_path);
    let rejected = other.receive(rejected.receipt).unwrap_err();
    assert_eq!(rejected.reason, ReceiptRefusal::WrongOwner);
    assert_eq!(other.phase(), ShutdownPhase::Saving);
    let Err(mut other) = other.into_barrier() else { panic!("foreign receipt armed another barrier") };
    println!("genuine receipt rejected by inactive and distinct pending equal-token owner; same returned receipt remains deliverable to origin");
    let events = Events::default();
    let mut queue = OwnedQueue { events: &events, refuse_request: false, refuse_receipt: false, request: None, receipt: None };
    assert!(matches!(request.receive(&mut Recording::new(0,0), &mut queue), RecordingDispatch::AcknowledgementPublished(Ok(()))));
    other.receive(queue.receipt.take().unwrap()).unwrap();
    let Ok(mut other) = other.into_barrier() else { panic!("other owner did not acknowledge") };
    let mut barrier_queue = BarrierQueue::new_owned(&mut other, "changed");
    let BarrierDispatch::Rejected(rejection) = other.receive(completion, &mut barrier_queue) else { panic!("foreign completion accepted") };
    assert_eq!(rejection.reason, CompletionRefusal::WrongOwner);
    assert_eq!(rejection.completion.token(), rejected.receipt.token());
    assert_eq!(other.phase(), ShutdownPhase::Waiting);
    assert!(barrier_queue.attempts.is_empty() && barrier_queue.late.is_empty());
    assert_eq!(deliver_initial(&mut other, CompletionSource::Settings, &mut barrier_queue).disposition, CompletionDisposition::Accepted);
    println!("genuine Settings completion rejected by distinct acknowledged equal-token barrier; origin ownership returned, other owner's own Settings accepted");
    (rejected.receipt, rejection.completion)
}

fn reject_foreign_release<'id>(receipt: ReleaseReceipt<'id>, seed_path: &str, medium_path: &str) -> ReleaseReceipt<'id> {
    let mut identity = CloseIdentity::new();
    let token = receipt.token();
    let mut close = ApplicationClose::new(&mut identity);
    let request = begin_equal(&mut close, token, seed_path, medium_path);
    let events = Events::default();
    let mut queue = OwnedQueue { events: &events, refuse_request: false, refuse_receipt: false, request: None, receipt: None };
    assert!(matches!(request.receive(&mut Recording::new(0,0), &mut queue), RecordingDispatch::AcknowledgementPublished(Ok(()))));
    close.receive(queue.receipt.take().unwrap()).unwrap();
    let Ok(mut other) = close.into_barrier() else { panic!("equal-token owner not acknowledged") };
    let rejected = other.receive_release(receipt).unwrap_err();
    assert_eq!(rejected.reason, ReleaseReceiptRefusal::WrongOwner);
    assert_eq!(other.phase(), ShutdownPhase::Waiting);
    assert_eq!(other.release_delivery(), ReleaseDelivery::NotAttempted);

    let mut queue = BarrierQueue::new_owned(&mut other, "changed");
    use CompletionSource::*;
    for source in [Settings, Display, Task7, Device, Auxiliary] {
        assert_eq!(deliver_initial(&mut other, source, &mut queue).disposition, CompletionDisposition::Accepted);
    }
    while !queue.requests.is_empty() {
        let request = queue.requests.remove(0);
        let completion = match request {
            QueuedFollowOn::Task8 => consume_task8_request(&mut queue, "changed", rejected.receipt.token()).unwrap(),
            QueuedFollowOn::External(request) => published(&request.into_external_completion().unwrap(), &mut queue),
        };
        assert_eq!(delivered(&mut other, completion, &mut queue).disposition, CompletionDisposition::Accepted);
    }
    assert_eq!(deliver_initial(&mut other, Storage, &mut queue).disposition, CompletionDisposition::Full);
    let release_rig = ReleaseRig::new("changed");
    let mut other_release = LogicalReleaseQueue::new("changed", &release_rig);
    assert_eq!(drive_release(&mut other, &mut other_release).publication(), Some(Ok(())));
    assert_eq!(other.release_delivery(), ReleaseDelivery::Posted);
    // Not merely an inactive/waiting target: a genuine equal-token final
    // receipt cannot discharge an independently posted receipt.
    let rejected = other.receive_release(rejected.receipt).unwrap_err();
    assert_eq!(rejected.reason, ReleaseReceiptRefusal::WrongOwner);
    assert_eq!(other.release_delivery(), ReleaseDelivery::Posted);
    other.receive_release(other_release.receipt.take().unwrap()).unwrap();
    assert_eq!(other.release_delivery(), ReleaseDelivery::Received);
    assert!(matches!(other.release(&mut other_release), Err(ReleaseStartRefusal::AlreadyAttempted)));
    println!("genuine final receipt returned by distinct equal-token Waiting and Posted owners; other owner consumed only its own receipt");
    rejected.receipt
}


fn receive_close<'id>(application: &mut ApplicationClose<'id>, queue: &mut OwnedQueue<'id, '_>, scenario: &str, args: &[String],
    diagnostics: &mut Option<CloseDiagnostics>) -> Option<BarrierCompletion<'id>> {
    assert_eq!(application.phase(), ShutdownPhase::Saving);
    assert!(queue.receipt.is_none());
    if scenario == "post-refused" {
        assert!(queue.request.is_none());
        assert!(application.initial_completion(CompletionSource::Settings).is_none());
        println!("typed initial request publication refused; no recording receipt or barrier");
        return None;
    }
    let request = queue.request.take().unwrap();
    let token = request.token();
    assert_eq!(request.operation(), RequestId(0x13e7));
    // Issue the actual source capability from this admitted owner, then
    // enqueue and deliver it prematurely while the Close is still Saving.
    let capability = application.initial_completion(CompletionSource::Settings).unwrap();
    assert_eq!(capability.token(), token);
    for source in [CompletionSource::Optional, CompletionSource::Task8, CompletionSource::Calendar] {
        assert!(application.initial_completion(source).is_none());
    }
    let mut barrier_queue = BarrierQueue::new(scenario);
    let completion = published(&capability, &mut barrier_queue);
    let early = application.receive_completion(completion);
    assert_eq!(early.reason, CompletionRefusal::Inactive);
    assert_eq!(application.phase(), ShutdownPhase::Saving);
    assert!(barrier_queue.attempts.is_empty() && barrier_queue.late.is_empty());
    println!("early genuine Settings completion refused before acknowledgement; same owned delivery returned uncounted");
    let mut recording = match scenario {
        "output-deferred" => Recording::new(1,0),
        "continuation-deferred" => Recording::new(0,1),
        "recording-rejected" => Recording::new(7,0),
        _ => Recording::new(0,0),
    };
    let mut result = request.receive(&mut recording, queue);
    if let Some(sink) = diagnostics { sink.dispatch(&result, application.phase()); }
    if matches!(scenario, "output-deferred" | "continuation-deferred") {
        let RecordingDispatch::Deferred(request) = result else { panic!("busy continuation did not defer") };
        assert_eq!(request.token(), token);
        assert!(queue.receipt.is_none() && queue.request.is_none());
        assert!(recording.channels.is_empty());
        assert_eq!(application.phase(), ShutdownPhase::Saving);
        println!("owned request deferred; no acknowledgement or barrier; explicit later eligible dispatch of same request");
        // Synthetic later eligibility supplied by the fixture, not automatic stock replay.
        recording.set_state(Controller::Output, 0);
        recording.set_state(Controller::Continuation, 0);
        result = request.receive(&mut recording, queue);
        if let Some(sink) = diagnostics { sink.dispatch(&result, application.phase()); }
    }
    if scenario == "recording-rejected" {
        let RecordingDispatch::Rejected { request, error } = result else { panic!("invalid controller not rejected") };
        assert_eq!(request.token(), token);
        assert_eq!(error, InvalidControllerState { controller: Controller::Output, state: 7 });
        assert!(queue.receipt.is_none() && recording.channels.is_empty());
        assert_eq!(application.phase(), ShutdownPhase::Saving);
        println!("invalid recording controller rejected same owned request; barrier unadvanced");
        return None;
    }
    assert!(matches!(result, RecordingDispatch::AcknowledgementPublished(_)));
    assert_eq!(recording.channels, [false,true]);
    assert_eq!(recording.state(Controller::Continuation), 0);
    assert_eq!(recording.state(Controller::Output), 5);
    for field in [Field::Required, Field::Started, Field::Done, Field::ActiveSelector, Field::OutputActive] {
        assert_eq!(recording.word(field), 0);
    }
    assert_eq!(recording.word(Field::Selector), 1);
    assert_eq!(recording.word(Field::SavedCallback), 0x6c);
    assert_eq!(recording.word(Field::Callback), 0x6c);
    assert_eq!(application.phase(), ShutdownPhase::Saving);
    if scenario == "ack-refused" {
        assert!(matches!(result, RecordingDispatch::AcknowledgementPublished(Err(KernelStatus(-42)))));
        assert!(queue.receipt.is_none() && queue.request.is_none());
        println!("recording coverage completed but typed 93e7 post refused; no receipt, barrier unadvanced and no work replay");
        return None;
    }
    assert!(matches!(result, RecordingDispatch::AcknowledgementPublished(Ok(()))));
    let receipt = queue.receipt.take().unwrap();
    assert_eq!((receipt.operation(), receipt.token()), (RequestId(0x93e7), token));
    let (receipt, early) = if scenario == "changed" {
        reject_foreign_receipt(receipt, early.completion, &args[4], &args[5])
    } else { (receipt, early.completion) };
    assert_eq!(application.phase(), ShutdownPhase::Saving);
    let delivered = application.receive(receipt);
    if let Some(sink) = diagnostics { sink.delivery(&delivered, application.phase()); }
    delivered.unwrap();
    assert_eq!(application.phase(), ShutdownPhase::Waiting);
    assert!(queue.receipt.is_none() && queue.request.is_none());
    println!("typed selector-zero coverage ignores unrelated same-opcode Snapshot; 93e7 publication remained Saving until one consuming delivery, now Waiting; not final shutdown/durability");
    Some(early)
}

fn change_settings_and_card<'a>(mut settings: settings::Prepared<'a>, image: &mut [u8], capture: capture_fixture::Input<'_>, case: CaptureCase,
    check_retirement_controls: bool) -> Option<(settings::Storage<'a>, Vec<(NumberField,NumberFieldOutcome)>)> {
    let drive = Drive::parse(b'A').unwrap();
    let accessible = SectorCount(u32::try_from(image.len() / 512).unwrap());
    let volume = HostVolume::adopt(image, 512).unwrap();
    if case == CaptureCase::Unresolved {
        let bytes = capture.expected();
        let mut volume = save_fixture_support::FailingVolume {
            medium: volume, first_data: &bytes[..512], fail_write: Some(&bytes[512..1024]),
            seen_first: false, fail_flush: false, refused: false,
        };
        let catalog = mount_fat16(&mut volume, accessible, drive).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        assert!(ordinary_actor::apply(&mut settings, &mut worker, capture, case, false).is_none());
        assert!(worker.has_outstanding_numbered_save());
        assert!(worker.catalog().io().refused);
        return None;
    }
    let mut volume = volume;
    let catalog = mount_fat16(&mut volume, accessible, drive).unwrap();
    let mut worker = SectorFileWorker::new(catalog).unwrap();
    let (_, mut saved, mut reports) = ordinary_actor::apply(&mut settings, &mut worker, capture, case, check_retirement_controls).unwrap();
    let mut settings = settings.into_storage();
    if case == CaptureCase::PreparedClose {
        assert!(saved.is_none() && reports.is_empty());
        let mut frames = settings::frame_application(&mut worker, &settings);
        let mut profile = HeaderNumberProfile::new(settings.backend(), |field, outcome| reports.push((field, outcome)));
        let prepared = save_fixture_support::save_one(&mut frames.numbering_owner(&mut profile), capture.expected(), false);
        assert_eq!(prepared.pair(), NumberPair { directory: 100, file: 8 });
        assert_eq!(prepared.as_str(), "A:/DCIM/100_FUJI/DSCF0008.JPG");
        println!("Close-only compact prepared-file setup: actual numbered close {}, not configured root capture", prepared.as_str());
        saved = Some(prepared);
    }
    if let Some(saved) = saved {
        let stored = worker.catalog().resolve(&MediaPath::parse(saved.as_str()).unwrap()).unwrap();
        assert_eq!(stored.size.0, capture.expected_len() as u64);
        println!("card JPEG close/completion: positive saved path {}; independent of subsequent record program", saved.as_str());
    }
    if matches!(case, CaptureCase::Configured | CaptureCase::PreparedClose) {
        let fields: Vec<_> = reports.iter().map(|&(field, _)| field).collect();
        assert_eq!(fields, [NumberField::Directory(100), NumberField::File(8)]);
        assert!(reports.iter().all(|&(_, outcome)| outcome.accepted()));
    } else { assert!(reports.is_empty()); }
    Some((settings, reports))
}

fn close(args: &[String]) {
    assert!(matches!(args.len(), 13 | 16));
    let mut diagnostics = if args.len() == 16 {
        assert_eq!(args[13], "--diagnostics");
        Some(CloseDiagnostics::new(args[14].parse().unwrap()))
    } else { None };
    let scenario = args[1].as_str();
    let changed = match scenario {
        "changed" | "refused" | "extra-refused" | "post-refused" | "wire-publication" | "wire-post-refused" | "retirement-unresolved" |
        "output-deferred" | "continuation-deferred" | "recording-rejected" | "ack-refused" => true,
        "equal" | "geometry-back" | "barrier-withheld" | "barrier-optional-refused" | "barrier-task8-unready" |
        "barrier-task8-refused" | "barrier-calendar-refused" | "barrier-task8-consumer-unready" |
        "barrier-task8-unregister-refused" | "barrier-task8-callback-refused" |
        "barrier-task8-queue-failed" | "barrier-task8-stop-failed" | "barrier-task8-receipt-withheld" |
        "release-output-refused" | "release-registration-refused" | "release-post-refused" | "release-ignored-statuses" | "release-audio-destroy-refused" => false,
        _ => panic!("scenario"),
    };
    let case = if scenario == "changed" { CaptureCase::Configured } else if scenario == "retirement-unresolved" { CaptureCase::Unresolved } else if changed { CaptureCase::PreparedClose }
        else if scenario == "geometry-back" { CaptureCase::BackRestore } else { CaptureCase::Equal };
    let refused = scenario == "refused";
    let extra_refused = scenario == "extra-refused";
    let post_refused = matches!(scenario, "post-refused" | "wire-post-refused");
    let wire = scenario.starts_with("wire-");
    assert!(diagnostics.is_none() || matches!(scenario, "output-deferred" | "ack-refused"));
    let mut image = regular_file(&args[2]);
    assert_eq!(image.len(), 16 * 1024 * 1024);
    let jpeg = regular_file(&args[3]);
    assert!(jpeg.len() > 512);
    let rgb = regular_file(&args[12]);
    let capture = capture_fixture::Input::new(&args[11], &rgb, &jpeg);
    let mut live: [u8; BACKING_BYTES] = regular_file(&args[4]).try_into().unwrap();
    let retained: [u8; HEADER_BYTES] = live[..HEADER_BYTES].try_into().unwrap();
    let mut shadow = retained;
    live[..HEADER_BYTES + BODY_BYTES].fill(0x6b);
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let backing = settings::open_backing(&mut live, &mut shadow, &keys);
    let events = Events::default();
    let mut medium = Medium::open(&args[5], refused, &events);
    let mut stage = Stage::new();
    let mut cache = CacheState::new();
    let mut blocks = blocks();
    let mut service = Service::new();
    service.open(&mut stage).unwrap();
    let area2 = register_area2(&mut service);
    let area3 = register_area3(&mut service);
    let mut entry = store::Entry::new(&mut medium, &mut stage, &mut blocks, &mut cache);
    let mut working = Area2Record([0x4c; RECORD_BYTES]);
    let mut snapshot = Area2Record([0x5b; RECORD_BYTES]);
    let settings = settings::Prepared::restore_ordinary(settings::adopt_storage(backing, &mut banks, &mut previous),
        &settings::Configuration, &mut working, &mut snapshot, area2, &mut service, &mut entry).unwrap();
    let xm1_sector_save::mounted_application::StartupSource::Area2(OrdinaryStartup::Restored(prior_candidate)) = settings.report().source
        else { panic!("ordinary mounted startup did not restore area 2"); };
    assert_eq!((prior_candidate.bank, prior_candidate.position, prior_candidate.sequence), (Bank::Zero, Position(0), Sequence(0x31)));
    assert_eq!(snapshot.saved_counters(), SavedCounters { limit: 100, count: 7 });
    assert_eq!(working, snapshot);
    let prior = snapshot;
    settings::assert_retained_unwritten(settings.backend_ref(), &retained);
    assert_eq!(settings.report().load.unwrap().requests, [xm1_settings_storage_core::RequestOutcome::success();9]);
    if scenario == "equal" { settings::startup_controls(); }

    let mut extra_banks: Box<[[u8; extra::BLOCK_BYTES]; 2]> =
        vec![[0; extra::BLOCK_BYTES]; 2].into_boxed_slice().try_into().ok().unwrap();
    extra_banks.as_flattened_mut().copy_from_slice(&regular_file(&args[9]));
    let mut extra_medium = ExtraMedium { medium: HostConfigurationMedium::adopt(&mut extra_banks), events: &events, refuse_program: extra_refused };
    let mut extra_record = [0; extra::RECORD_BYTES];
    let mut extra_scratch = [0; extra::RECORD_BYTES];
    let mut extra_owner = ExtraConfiguration::load(&mut extra_record, &mut extra_scratch, &mut extra_medium).unwrap();
    assert_eq!(&extra_owner.record()[..4], &0x29u32.to_le_bytes());
    assert_eq!(extra_owner.record()[0x14], 0x4d);
    if changed { extra_owner.edit()[0x14] = 0x93; }

    let Some((mut settings, reports)) = change_settings_and_card(settings, &mut image, capture, case, scenario == "equal") else {
        assert_eq!(case, CaptureCase::Unresolved);
        assert_eq!(medium.programs, 0);
        assert!(!events.borrow().iter().any(|event| matches!(event, Event::SettingsProgram | Event::ExtraProgram(_, _) | Event::OwnedPublish(..) | Event::Publish(..))));
        println!("independent Close not admitted: no returned mounted settings, no settings/extra program or publication");
        return;
    };
    let mut shutdown = Shutdown::new();
    let mut identity = CloseIdentity::new();
    let mut application = ApplicationClose::new(&mut identity);
    let mut area2_owner = Area2Lifecycle::adopt(&mut working, &mut snapshot, area2, area3);
    let completion = OwnedCompletionAddress::from_entry(completion_address);
    let mut port = PublicationPort { events: &events, refuse: post_refused };
    let mut queue = OwnedQueue { events: &events, refuse_request: post_refused, refuse_receipt: scenario == "ack-refused",
        request: None, receipt: None };
    events.borrow_mut().clear();
    let commit_extra = || {
        events.borrow_mut().push(Event::ExtraCommit);
        extra_owner.commit(&mut extra_medium)
    };
    let ClosePublication { settings: observation, extra: extra_result, continuation } = if wire {
        close_and_request(&mut shutdown, TransitionToken(1), &mut area2_owner, settings.backend(), VERSION,
            &mut service, &mut entry, commit_extra, &mut port, completion)
    } else {
        let result = application.begin(TransitionToken(1), &mut area2_owner, settings.backend(), VERSION,
            &mut service, &mut entry, commit_extra, &mut queue);
        if let Some(sink) = &mut diagnostics { sink.begin(&result, application.phase()); }
        result
    }.unwrap();
    let event_count = events.borrow().len();
    let duplicate = || -> CommitOutcome { panic!("duplicate close reached extra commit") };
    assert!(if wire {
        close_and_request(&mut shutdown, TransitionToken(2), &mut area2_owner, settings.backend(), VERSION,
            &mut service, &mut entry, duplicate, &mut port, completion)
    } else {
        application.begin(TransitionToken(2), &mut area2_owner, settings.backend(), VERSION,
            &mut service, &mut entry, duplicate, &mut queue)
    }.is_none());
    assert_eq!(events.borrow().len(), event_count);
    let page = PageOffset::new(extra::RECORD_BYTES as u32).unwrap();
    assert_eq!(extra_result, if !changed { CommitOutcome::Clean }
        else if extra_refused { CommitOutcome::Failed(BackendError::Medium(-63)) }
        else { CommitOutcome::Written { bank: Bank::One, page } });
    assert_eq!(continuation, if post_refused { Err(KernelStatus(-41)) } else { Ok(()) });
    let mut payload = [0; 12];
    payload[8..].copy_from_slice(&completion.word().to_le_bytes());
    let mut expected_tail = vec![Event::ExtraCommit];
    if changed { expected_tail.push(Event::ExtraProgram(Bank::One, page)); }
    expected_tail.push(if wire { Event::Publish(RequestId(0x13e7), TaskId(42), QueueId(3), payload) }
        else { Event::OwnedPublish(RequestId(0x13e7), QueueId(3), TransitionToken(1)) });
    {
        let trace = events.borrow();
        let (settings_io, tail) = trace.split_at(trace.len() - expected_tail.len());
        assert!(settings_io.iter().all(|event| matches!(event, Event::SettingsRead | Event::SettingsProgram)));
        assert_eq!(settings_io.iter().filter(|event| **event == Event::SettingsProgram).count(), usize::from(changed));
        assert_eq!(tail, expected_tail.as_slice());
        println!("ordered close: settings I/O {settings_io:?}; then {tail:?}; extra={extra_result:?}, publication={continuation:?}; duplicate close refused");
    }
    if wire {
        assert_eq!(shutdown.phase(), ShutdownPhase::Saving);
    } else {
        let accepted = receive_close(&mut application, &mut queue, scenario, args, &mut diagnostics);
        let receipt_attempts = events.borrow().iter().filter(|event| matches!(event, Event::ReceiptPublish(..))).count();
        assert_eq!(receipt_attempts, usize::from(!matches!(scenario,"post-refused" | "recording-rejected")));
        match application.into_barrier() {
            Ok(owner) => {
                let early = accepted.expect("acknowledged owner with returned early completion");
                assert_eq!(owner.phase(), ShutdownPhase::Waiting);
                if scenario == "changed" || scenario.starts_with("barrier-") || scenario.starts_with("release-") {
                    exercise_barrier(owner, early, scenario, &args[4], &args[5]);
                }
            }
            Err(owner) => { assert!(accepted.is_none()); assert_eq!(owner.phase(), ShutdownPhase::Saving); }
        }
    }
    assert_eq!(observation.completion.abi(), 0);
    assert!(service.get_mut(area2).is_none() && service.get_mut(area3).is_none());
    assert_eq!(observation.append, if changed {
        AppendObservation::Appended(Appended { bank: Bank::Zero, position: Position(1), sequence: Sequence(0x32),
            placement: Placement::InBank, persisted: if refused { Persisted::ProgramFailed(MediumError(-63)) } else { Persisted::Confirmed } })
    } else { AppendObservation::Equal });
    assert_eq!(snapshot, prior);
    assert_eq!(working.saved_counters(), SavedCounters { limit: 100, count: if changed {8} else {7} });
    assert_eq!(medium.programs, usize::from(changed));
    assert_eq!(medium.erases, 0);
    settings::assert_capture(&settings, if changed {2} else {1});
    settings::report_header(&mut settings, &reports, if changed {8} else {7});
    println!("settings Close: append={:?}, program requests={}, erase requests={}, legacy completion={}, registrations area2=false area3=false; independent of recording acknowledgement",
        observation.append, medium.programs, medium.erases, observation.completion.abi());
    write_new(&args[6], &image);
    write_new(&args[7], &medium.banks);
    write_new(&args[8], settings::retained_header(&mut settings));
    write_new(&args[10], extra_banks.as_flattened());
    if let Some(sink) = diagnostics { sink.write(&args[15]); }
}

fn readback(args: &[String]) {
    assert_eq!(args.len(), 8);
    let events = Events::default();
    let mut medium = Medium::open(&args[1], false, &events);
    let mut stage = Stage::new();
    let mut cache = CacheState::new();
    let mut blocks = blocks();
    let mut service = Service::new();
    service.open(&mut stage).unwrap();
    let area2 = register_area2(&mut service);
    let retained: [u8; HEADER_BYTES] = regular_file(&args[2]).try_into().unwrap();
    let mut shadow = retained;
    // Recognizable competing LIVE header and body, independent of both retained
    // sources. Even a valid live checksum must not rescue a rejected shadow.
    let mut live = [0x6b; BACKING_BYTES];
    live[..2].copy_from_slice(&41u16.to_le_bytes());
    live[2..4].copy_from_slice(&321u16.to_le_bytes());
    live[14] = 0xaa;
    live[15] = live[..15].iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)).wrapping_neg();
    let initial = live;
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let backing = settings::open_backing(&mut live, &mut shadow, &keys);
    let mut working = Area2Record([0x4c; RECORD_BYTES]);
    let mut snapshot = Area2Record([0x5b; RECORD_BYTES]);
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let prepared = settings::Prepared::restore_ordinary(settings::adopt_storage(backing, &mut banks, &mut previous),
        &settings::Configuration, &mut working, &mut snapshot, area2, &mut service,
        &mut store::Entry::new(&mut medium, &mut stage, &mut blocks, &mut cache));
    assert!(medium.reads > 0);
    assert_eq!((medium.programs, medium.erases), (0,0));
    match args[5].as_str() {
        "accepted" => {
            let prepared = prepared.unwrap();
            let xm1_sector_save::mounted_application::StartupSource::Area2(OrdinaryStartup::Restored(candidate)) = prepared.report().source
                else { panic!("accepted ordinary restore source"); };
            assert_eq!(working, snapshot);
            assert_eq!(prepared.report().load.unwrap().requests, [xm1_settings_storage_core::RequestOutcome::success();9]);
            let mut settings = prepared.into_storage();
            settings::assert_capture(&settings, args[6].parse().unwrap());
            settings::frame_mode(&settings, FrameNumber::Continuous);
            let expected = NumberPair { directory: 100, file: args[7].parse().unwrap() };
            {
                let mut profile = HeaderNumberProfile::new(settings.backend(), |_, _| panic!("startup header read is not a write"));
                assert_eq!(profile.read(Drive::parse(b'A').unwrap()), expected);
            }
            settings::assert_retained_unwritten(settings.backend(), &retained);
            write_new(&args[4], settings.backend().live());
            println!("fresh startup accepted: {candidate:?}, ordinary body restored into actual settings reader; independent retained header numbers={expected:?}, record numbers={:?}; no backup writes", snapshot.saved_counters());
        }
        rejected => {
            let refusal = match prepared { Err(refusal) => refusal, Ok(_) => panic!("invalid startup accepted") };
            let xm1_sector_save::mounted_application::StartupSource::Area2(OrdinaryStartup::Rejected { read, header }) = refusal.report.source
                else { panic!("expected rejected area-2 restoration"); };
            assert_eq!((refusal.report.load, refusal.report.resave), (None, None));
            let backing = refusal.storage.backend_ref();
            assert_eq!(settings::retained_requests(&refusal.storage), 0);
            settings::assert_retained_unwritten(backing, &retained);
            match rejected {
                "bad-marker" => {
                    assert_eq!(header, HeaderValidation { marker_valid: false, checksum_valid: true });
                    assert!(matches!(read, OrdinaryRead::Found(_)));
                    assert_eq!(working, snapshot);
                }
                "bad-checksum" => {
                    assert_eq!(header, HeaderValidation { marker_valid: true, checksum_valid: false });
                    assert!(matches!(read, OrdinaryRead::Found(_)));
                    assert_eq!(working, snapshot);
                }
                "empty" => {
                    assert_eq!(header, HeaderValidation { marker_valid: true, checksum_valid: true });
                    assert_eq!(read, OrdinaryRead::Empty);
                    assert_eq!(working.0, [0x4c; RECORD_BYTES]);
                    assert_eq!(snapshot.0, [0x5b; RECORD_BYTES]);
                }
                _ => panic!("startup rejection case"),
            }
            assert_eq!(backing.live(), &initial);
            write_new(&args[4], backing.live());
            println!("fresh startup rejected: {read:?}, header={header:?}; retained reset/default/custom route required, no fabricated fallback/body or backup writes");
        }
    }
    write_new(&args[3], &snapshot.0);
}

fn prepared_quality(args: &[String]) {
    let unresolved = args[0] == "prepared-quality-unresolved";
    assert_eq!(args.len(), if unresolved { 5 } else { 7 });
    let mut image = regular_file(&args[1]);
    let jpeg = regular_file(&args[2]);
    let raf = regular_file(&args[3]);
    let mut live: [u8; BACKING_BYTES] = regular_file(&args[4]).try_into().unwrap();
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut settings = settings::prepare(&mut live, &mut shadow, &keys, &mut banks, &mut previous);
    if unresolved {
        let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
        let mut volume = save_fixture_support::FailingVolume {
            medium: HostVolume::adopt(&mut image, 512).unwrap(), first_data: &raf[..512], fail_write: Some(&raf[512..1024]),
            seen_first: false, fail_flush: false, refused: false,
        };
        let catalog = mount_fat16(&mut volume, sectors, Drive::parse(b'A').unwrap()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        ordinary_actor::quality_prepared_fixture::unresolved(&mut settings, &mut worker, &jpeg, &raf);
        assert!(worker.has_outstanding_numbered_save());
        assert!(worker.catalog().io().refused);
        return;
    }
    {
        let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, sectors, Drive::parse(b'A').unwrap()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        ordinary_actor::quality_prepared_fixture::run(&mut settings, &mut worker, &jpeg, &raf);
    }
    let mut settings = settings.into_storage();
    write_new(&args[5], &image);
    write_new(&args[6], settings::retained_header(&mut settings));
}

fn cpu_jpeg(args: &[String]) {
    assert_eq!(args.len(), 8);
    let mut image = regular_file(&args[1]);
    let rgb = regular_file(&args[2]);
    let mut live: [u8; BACKING_BYTES] = regular_file(&args[3]).try_into().unwrap();
    let mut shadow = live[..HEADER_BYTES].try_into().unwrap();
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut settings = settings::prepare(&mut live, &mut shadow, &keys, &mut banks, &mut previous);
    let [normal, fine] = {
        let sectors = SectorCount(u32::try_from(image.len() / 512).unwrap());
        let mut volume = HostVolume::adopt(&mut image, 512).unwrap();
        let catalog = mount_fat16(&mut volume, sectors, Drive::parse(b'A').unwrap()).unwrap();
        let mut worker = SectorFileWorker::new(catalog).unwrap();
        ordinary_actor::cpu_jpeg(&mut settings, &mut worker, &rgb)
    };
    let mut settings = settings.into_storage();
    write_new(&args[4], &image);
    write_new(&args[5], settings::retained_header(&mut settings));
    write_new(&args[6], &normal);
    write_new(&args[7], &fine);
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args[0].as_str() { "close" => close(&args), "readback" => readback(&args),
        "movie-frame" => ordinary_actor::movie_frame_fixture::run(&args[1..]),
        "prepared-quality" | "prepared-quality-unresolved" => prepared_quality(&args),
        "cpu-jpeg" => cpu_jpeg(&args), _ => panic!("operation") }
}
