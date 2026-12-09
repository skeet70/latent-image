use super::*;
use crate::area2::{Area2Record, RECORD_BYTES};
use crate::area2_codec::Area2Codec;
use crate::callback_registry::{CallbackRegistry, CallbackWord};
use crate::charge_timers::{self, CallbackToken, ChargeShutdown, InterfaceHandle, TimerShutdown, TimerSlot};
use crate::mirror::*;
use crate::record_store::*;
use crate::primitives::ServiceStatus;
use crate::shutdown_pins::{PinDevice, PinLifecycle, PinRegister};
use crate::standby::SavedIrq;
use crate::shutdown_completion::CompletionRequests;
use crate::shutdown_requests::{OwnedCompletionAddress, Task8Readiness};
use std::{boxed::Box, vec, vec::Vec};

#[derive(Default)]
struct Queue { messages: Vec<(RequestId, TaskId, QueueId, Vec<u8>)>, flags: Vec<(u32, u32)> }
impl ShutdownRtos for Queue {
    fn current_task(&mut self) -> TaskId { TaskId(2) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        self.messages.push((message.operation, message.sender, message.destination, message.payload.to_vec()));
        Ok(())
    }
    fn set_event_flag(&mut self, flag: u32, bits: u32) -> Result<(), KernelStatus> { self.flags.push((flag, bits)); Ok(()) }
}
struct Medium;
impl RecordMedium for Medium {
    fn read(&mut self, _: RecordKind, _: Bank, _: BytePosition, output: &mut [u8]) -> Result<(), MediumError> { output.fill(0xff); Ok(()) }
    fn program(&mut self, _: RecordKind, _: Bank, _: BytePosition, _: &[u8]) -> Result<(), MediumError> { panic!("equal records must not program"); }
    fn erase(&mut self, _: RecordKind, _: Bank) -> Result<(), MediumError> { panic!("equal records must not erase"); }
}
struct Stage([u8; RECORD_BYTES]);
impl Staging for Stage { fn bytes(&mut self, _: RecordKind) -> &mut [u8] { &mut self.0 } }
struct Driver;
impl HeaderBackupDriver for Driver {
    type Task = ();
    fn task(&mut self) -> Option<()> { Some(()) }
    fn acquire(&mut self, _: &(), _: BackupSemaphore) {}
    fn release(&mut self, _: &(), _: BackupSemaphore) {}
    fn diagnostic(&mut self, _: BackupDiagnostic) {}
    fn admit(&mut self, _: RequestDirection) -> Result<(), DeviceStatus> { Ok(()) }
    fn write_backup(&mut self, _: BackupKey, _: BackupValue, _: BackupWriteMode) -> DeviceStatus { DeviceStatus(0) }
    fn store_request_status(&mut self, _: RequestStatus) {}
    fn report_failure(&mut self, _: RequestStatus) {}
}
const LIVE_TRANSITION: TransitionToken = TransitionToken(0x1234);
const RELEASE_SOURCES: [CompletionSource; 9] = [
    CompletionSource::Display, CompletionSource::Calendar, CompletionSource::Task7,
    CompletionSource::Device, CompletionSource::Task8, CompletionSource::Auxiliary,
    CompletionSource::Settings, CompletionSource::Optional, CompletionSource::Storage,
];
fn saved_shutdown() -> Shutdown {
    let mut medium = Medium;
    let mut stage = Stage([0; RECORD_BYTES]);
    let mut blocks: Box<[[u8; BLOCK_BYTES]; 2]> = vec![[0; BLOCK_BYTES]; 2].into_boxed_slice().try_into().ok().unwrap();
    let mut cache = CacheState::new();
    let mut service = Service::new();
    service.open(&mut stage).unwrap();
    let a2 = service.register(RecordKind::Kind2, RecordBytes(512), RecordCount(62), SequenceOffset(0), Area2Codec).unwrap();
    let a3 = service.register(RecordKind::Kind3, RecordBytes(512), RecordCount(62), SequenceOffset(0), Area2Codec).unwrap();
    let mut live = [0; BACKING_BYTES];
    let mut shadow = [0; HEADER_BYTES];
    let keys = core::array::from_fn(|index| BackupKey(index as u16));
    let mut backing = SharedBacking::without_export_residue(&mut live, &mut shadow, &keys, Driver);
    let mut working = Area2Record([0; RECORD_BYTES]);
    let mut snapshot = Area2Record([0; RECORD_BYTES]);
    let mut area2 = Area2Lifecycle::adopt(&mut working, &mut snapshot, a2, a3);
    let mut shutdown = Shutdown::new();
    let observation = shutdown.save(LIVE_TRANSITION, SaveArm::Close, &mut area2, &mut backing, FirmwareVersion { major: 0, minor: 0 }, &mut service, &mut Entry::new(&mut medium, &mut stage, &mut blocks, &mut cache));
    assert!(observation.is_some());
    assert!(service.get_mut(a2).is_none());
    assert!(service.get_mut(a3).is_none());
    shutdown
}
extern "C" fn completion_address() -> i32 { 0 }
fn requests(payload: &mut [u8; 16]) -> CompletionRequests<'_> {
    CompletionRequests {
        task8_readiness: Task8Readiness(1),
        task8_completion: OwnedCompletionAddress::from_entry(completion_address),
        calendar_completion: OwnedCompletionAddress::from_entry(completion_address),
        task8_payload: payload,
    }
}

#[test]
fn only_actual_persistence_completion_with_the_saved_token_arms_shutdown() {
    let mut shutdown = saved_shutdown();
    assert!(!shutdown.receive_barrier_start(RequestId(0x93e7), TransitionToken(3)));
    assert!(!shutdown.receive_barrier_start(RequestId(0x93e8), LIVE_TRANSITION));
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    assert!(!shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
}

#[test]
fn duplicates_and_foreign_tokens_do_not_submit_follow_on_work() {
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    let mut queue = Queue::default();
    let mut events = UiEvents::new(UiRouting::Primary);
    let mut record = [0x6a; 76];
    let mut payload = [0x9d; 16];
    let mut requests = requests(&mut payload);
    let foreign = shutdown.completion(TransitionToken(4), CompletionSource::Settings, &mut queue, &mut events, &mut record, &mut requests).unwrap();
    assert_eq!(foreign.disposition, CompletionDisposition::IgnoredToken);
    assert!(queue.messages.is_empty());
    let first = shutdown.completion(LIVE_TRANSITION, CompletionSource::Settings, &mut queue, &mut events, &mut record, &mut requests).unwrap();
    assert_eq!(first.disposition, CompletionDisposition::Accepted);
    assert_eq!(queue.messages.iter().map(|message| (message.0, message.2)).collect::<Vec<_>>(), [(RequestId(0xf107), QueueId(2)), (RequestId(0x1801), QueueId(8))]);
    let duplicate = shutdown.completion(LIVE_TRANSITION, CompletionSource::Settings, &mut queue, &mut events, &mut record, &mut requests).unwrap();
    assert_eq!(duplicate.disposition, CompletionDisposition::IgnoredDuplicate);
    assert_eq!(queue.messages.len(), 2);
}

#[test]
fn nine_distinct_completions_gate_release_and_late_completions_post_only_91b() {
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    let mut queue = Queue::default();
    let mut events = UiEvents::new(UiRouting::Primary);
    let mut record = [0x6a; 76];
    let mut payload = [0x9d; 16];
    let mut requests = requests(&mut payload);
    let sources = RELEASE_SOURCES;
    for (index, source) in sources.into_iter().enumerate() {
        let observation = shutdown.completion(LIVE_TRANSITION, source, &mut queue, &mut events, &mut record, &mut requests).unwrap();
        assert_eq!(observation.disposition, if index == 8 { CompletionDisposition::Full } else { CompletionDisposition::Accepted });
    }
    assert_eq!(shutdown.phase(), ShutdownPhase::Releasing);
    assert!(queue.messages.iter().all(|message| message.3.get(..4) != Some(0x816u32.to_le_bytes().as_slice())));
    for source in sources {
        let observation = shutdown.completion(LIVE_TRANSITION, source, &mut queue, &mut events, &mut record, &mut requests).unwrap();
        assert_eq!(observation.disposition, CompletionDisposition::Late);
    }
    let late = queue.messages.iter().filter(|message| message.0 == RequestId(0)).collect::<Vec<_>>();
    assert_eq!(late.len(), 9);
    for message in late {
        assert_eq!(message.2, QueueId(7));
        assert_eq!(&message.3[..8], &[0x1b, 9, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&message.3[8..], &[0x6a; 68]);
    }
    assert_eq!(events.first_request_task(), Some(TaskId(2)));
}

#[derive(Debug, Eq, PartialEq)]
enum ReleaseEffect {
    Charge, Output, Timers, RegisterAudio, Audio(CallbackWord), Wait(u32), Pins, Post(RequestId),
}

struct ReleaseServices {
    queue: Queue,
    effects: Vec<ReleaseEffect>,
    charge_active: bool,
    charge_callback: Option<CallbackToken>,
    charge_packet: Option<[u8; 2]>,
    charge_status: i32,
    locked: bool,
    output_owned: bool,
    output_status: i32,
    timers_registered: bool,
    timer_handles: [Option<InterfaceHandle>; 5],
    retired_handles: Vec<InterfaceHandle>,
    timer_status: i32,
    callbacks: CallbackRegistry,
    registration_error: Option<KernelStatus>,
    audio_requests: Vec<CallbackWord>,
    audio_status: i32,
    wait_status: Result<(), KernelStatus>,
    pins: PinLifecycle,
    pin_writes: Vec<(PinRegister, u32)>,
    post_status: Result<(), KernelStatus>,
}
impl ReleaseServices {
    fn new() -> Self {
        Self {
            queue: Queue::default(), effects: Vec::new(),
            charge_active: true, charge_callback: Some(CallbackToken(47)), charge_packet: None,
            charge_status: 0, locked: false, output_owned: true, output_status: 0,
            timers_registered: true, timer_handles: [Some(InterfaceHandle(7)), None, Some(InterfaceHandle(9)), None, None],
            retired_handles: Vec::new(), timer_status: 0,
            callbacks: CallbackRegistry::new(), registration_error: None,
            audio_requests: Vec::new(), audio_status: 0, wait_status: Ok(()),
            pins: PinLifecycle::from_abi(1), pin_writes: Vec::new(), post_status: Ok(()),
        }
    }
}
impl ShutdownRtos for ReleaseServices {
    fn current_task(&mut self) -> TaskId { self.queue.current_task() }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        if message.operation == RequestId(0) {
            let request = u32::from_le_bytes(message.payload[..4].try_into().unwrap());
            self.effects.push(ReleaseEffect::Post(RequestId(request as u16)));
            self.post_status?;
        }
        self.queue.post(message)
    }
    fn set_event_flag(&mut self, flag: u32, bits: u32) -> Result<(), KernelStatus> { self.queue.set_event_flag(flag, bits) }
}
impl ChargeShutdown for ReleaseServices {
    fn callback_token(&mut self) -> CallbackToken { self.charge_callback.unwrap() }
    fn unregister_callback(&mut self, token: CallbackToken) { assert_eq!(self.charge_callback.take(), Some(token)); }
    fn lock_charge(&mut self) { assert!(!self.locked); self.locked = true; }
    fn clear_charge_active(&mut self) { assert!(self.locked); self.charge_active = false; }
    fn unlock_charge(&mut self) { self.locked = false; }
    fn send_charge_packet(&mut self, packet: [u8; 2]) -> ServiceStatus {
        assert!(!self.locked);
        self.charge_packet = Some(packet);
        ServiceStatus(self.charge_status)
    }
}
impl TimerShutdown for ReleaseServices {
    fn registered(&mut self) -> bool { self.timers_registered }
    fn send_unregister(&mut self) -> ServiceStatus { ServiceStatus(self.timer_status) }
    fn clear_registered(&mut self) { self.timers_registered = false; }
    fn lock_interrupts(&mut self) -> SavedIrq { assert!(!self.locked); self.locked = true; SavedIrq(0x80) }
    fn slot_handle(&mut self, slot: TimerSlot) -> Option<InterfaceHandle> { self.timer_handles[slot.index()] }
    fn release_handle(&mut self, handle: InterfaceHandle) -> ServiceStatus {
        assert!(self.locked);
        self.retired_handles.push(handle);
        ServiceStatus(0)
    }
    fn clear_slot(&mut self, slot: TimerSlot) { self.timer_handles[slot.index()] = None; }
    fn restore_interrupts(&mut self, saved: SavedIrq) { assert_eq!(saved.0, 0x80); self.locked = false; }
}
impl PinDevice for ReleaseServices {
    fn write(&mut self, register: PinRegister, value: u32) { self.pin_writes.push((register, value)); }
}
impl ShutdownRelease for ReleaseServices {
    fn stop_charge(&mut self) -> i32 {
        self.effects.push(ReleaseEffect::Charge);
        charge_timers::stop_charge(self).0
    }
    fn release_output(&mut self) -> i32 {
        self.effects.push(ReleaseEffect::Output);
        if self.output_status == 0 { self.output_owned = false; }
        self.output_status
    }
    fn stop_timers(&mut self) -> i32 {
        self.effects.push(ReleaseEffect::Timers);
        charge_timers::stop_timers(self).abi()
    }
    fn register_audio_completion(&mut self) -> Result<CallbackWord, KernelStatus> {
        self.effects.push(ReleaseEffect::RegisterAudio);
        if let Some(status) = self.registration_error { return Err(status); }
        crate::shutdown_requests::register_audio_completion(&self.callbacks, completion_address)
            .map_err(|error| KernelStatus(error.status()))
    }
    fn release_audio(&mut self, completion: CallbackWord) -> i32 {
        self.effects.push(ReleaseEffect::Audio(completion));
        assert!(self.callbacks.resolve::<unsafe extern "C" fn() -> i32>(completion).is_ok());
        if self.audio_status == 0 { self.audio_requests.push(completion); }
        self.audio_status
    }
    fn wait_current_task(&mut self, bits: u32, observed: &mut u32) -> Result<(), KernelStatus> {
        self.effects.push(ReleaseEffect::Wait(bits));
        self.wait_status?;
        assert_eq!(*observed, 0);
        // Synthetic task completion, independent of the request submission.
        audio_release_completion(self)?;
        *observed = 1;
        Ok(())
    }
    fn release_pins(&mut self) {
        self.effects.push(ReleaseEffect::Pins);
        let mut pins = self.pins;
        pins.release(self);
        self.pins = pins;
    }
}

struct ReleaseTest {
    shutdown: Shutdown,
    services: ReleaseServices,
    events: UiEvents,
    record: [u8; 76],
    payload: [u8; 16],
}
impl ReleaseTest {
    fn new() -> Self {
        let mut shutdown = saved_shutdown();
        assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
        Self {
            shutdown, services: ReleaseServices::new(), events: UiEvents::new(UiRouting::Primary),
            record: [0x6a; 76], payload: [0x9d; 16],
        }
    }
    fn complete(&mut self, token: TransitionToken, source: CompletionSource) -> CompletionDisposition {
        self.shutdown.completion(token, source, &mut self.services, &mut self.events, &mut self.record, &mut requests(&mut self.payload)).unwrap().disposition
    }
    fn complete_all(&mut self) {
        for (index, source) in RELEASE_SOURCES.into_iter().enumerate() {
            assert_eq!(self.complete(LIVE_TRANSITION, source), if index == 8 { CompletionDisposition::Full } else { CompletionDisposition::Accepted });
        }
    }
    fn notifications(&self) -> impl Iterator<Item = &(RequestId, TaskId, QueueId, Vec<u8>)> {
        self.services.queue.messages.iter().filter(|message| message.0 == RequestId(0))
    }
}

#[test]
fn dropping_pending_release_quarantines_prefix_and_never_replays_follow_on() {
    struct Port<'a> { wait: &'a core::cell::Cell<AudioWaitPending>, effects: Vec<&'static str> }
    impl ReleaseEffects<ReleaseWait> for Port<'_> {
        type AudioRegistration = ();
        fn stop_charge(&mut self) -> i32 { self.effects.push("charge"); -7 }
        fn release_output(&mut self) -> i32 { self.effects.push("output"); 0 }
        fn stop_timers(&mut self) -> i32 { self.effects.push("timers"); -20 }
        fn register_audio_completion(&mut self) -> Result<(), KernelStatus> { self.effects.push("register"); Ok(()) }
        fn release_audio(&mut self, _: ()) -> i32 { self.effects.push("audio"); -255 }
        fn wait_audio_completion(&mut self, observed: &mut u32) -> ReleaseWait {
            self.effects.push("wait");
            assert_eq!(*observed, 0);
            ReleaseWait::Pending(self.wait.get())
        }
        fn release_pins(&mut self) { panic!("pending wait released pins") }
    }
    let mut test = ReleaseTest::new();
    test.complete_all();
    let pending = core::cell::Cell::new(AudioWaitPending::Retry);
    let mut port = Port { wait: &pending, effects: Vec::new() };
    let publish = |_: &mut Port<'_>, _| panic!("pending wait published a receipt");
    let ReleaseStep::Pending { reason: AudioWaitPending::Retry, session } =
        test.shutdown.advance_release_with(&mut port, publish).unwrap() else { panic!("wait retry returned") };
    pending.set(AudioWaitPending::Waiting);
    let ReleaseStep::Pending { reason: AudioWaitPending::Waiting, session } = session.resume(publish) else {
        panic!("blocked wait returned")
    };
    pending.set(AudioWaitPending::Corrupt);
    let ReleaseStep::Pending { reason: AudioWaitPending::Corrupt, session } = session.resume(publish) else {
        panic!("corrupt wait returned")
    };
    drop(session);
    assert_eq!(test.shutdown.phase(), ShutdownPhase::AwaitingAudio);
    assert_eq!(port.effects, ["charge", "output", "timers", "register", "audio", "wait", "wait", "wait"]);
    assert!(test.shutdown.advance_release_with(&mut port, publish).is_err());
    assert_eq!(port.effects.len(), 8);
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Settings), CompletionDisposition::Late);
    assert_eq!(test.notifications().map(|message| message.3[..4].try_into().unwrap()).collect::<Vec<[u8; 4]>>(),
        [0x91bu32.to_le_bytes()]);
}

#[test]
fn release_continuation_requires_the_full_matching_barrier_then_posts_after_services() {
    let mut test = ReleaseTest::new();
    for source in RELEASE_SOURCES[..8].iter().copied() {
        assert_eq!(test.complete(LIVE_TRANSITION, source), CompletionDisposition::Accepted);
    }
    assert_eq!(test.complete(TransitionToken(0x4321), CompletionSource::Storage), CompletionDisposition::IgnoredToken);
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Settings), CompletionDisposition::IgnoredDuplicate);
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-41)));
    assert_eq!(test.shutdown.phase(), ShutdownPhase::Waiting);
    assert!(test.services.effects.is_empty());
    assert!(test.services.charge_active && test.services.output_owned && test.services.timers_registered);
    assert_eq!(test.services.pins.abi(), 1);
    assert_eq!(test.notifications().count(), 0);

    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Storage), CompletionDisposition::Full);
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Ok(()));
    let services = &test.services;
    let completion = services.audio_requests[0];
    assert_eq!(services.effects, [
        ReleaseEffect::Charge, ReleaseEffect::Output, ReleaseEffect::Timers,
        ReleaseEffect::RegisterAudio, ReleaseEffect::Audio(completion), ReleaseEffect::Wait(1),
        ReleaseEffect::Pins, ReleaseEffect::Post(RequestId(0x816)),
    ]);
    assert!(!services.charge_active && !services.output_owned && !services.timers_registered);
    assert_eq!(services.charge_callback, None);
    assert_eq!(services.charge_packet, Some([1, 2]));
    assert_eq!(services.timer_handles, [None; 5]);
    assert_eq!(services.retired_handles, [InterfaceHandle(7), InterfaceHandle(9)]);
    assert!(!services.locked);
    assert_eq!(services.queue.flags, [(2, 1)]);
    assert_eq!(services.pin_writes, [(PinRegister::Data, 0), (PinRegister::Control, 0)]);
    assert_eq!(services.pins.abi(), 2);
    assert_eq!(test.shutdown.phase(), ShutdownPhase::CompletionPosted);
    let notification = test.notifications().next().unwrap();
    assert_eq!((notification.0, notification.1, notification.2), (RequestId(0), TaskId(2), QueueId(7)));
    assert_eq!(&notification.3[..8], &[0x16, 8, 0, 0, 0x34, 0x12, 0, 0]);
    assert_eq!(&notification.3[8..], &[0x6a; 68]);
    assert_eq!(test.events.first_request_task(), None);
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-41)));
    assert_eq!(test.complete(TransitionToken(0x4321), CompletionSource::Storage), CompletionDisposition::IgnoredToken);
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Storage), CompletionDisposition::Late);
    assert_eq!(test.services.effects.len(), 9);
    let late = test.notifications().nth(1).unwrap();
    assert_eq!(&late.3[..8], &[0x1b, 9, 0, 0, 0, 0, 0, 0]);
    assert_eq!(test.notifications().count(), 2);
    assert_eq!(test.events.first_request_task(), Some(TaskId(2)));
}

#[test]
fn nonprimary_shutdown_posts_completion_and_late_notification_to_queue_one() {
    let mut test = ReleaseTest::new();
    test.events = UiEvents::new(UiRouting::Other);
    test.complete_all();
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Ok(()));
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Storage), CompletionDisposition::Late);
    let notifications = test.notifications().map(|message| (message.2, u32::from_le_bytes(message.3[..4].try_into().unwrap()))).collect::<Vec<_>>();
    assert_eq!(notifications, [(QueueId(1), 0x816), (QueueId(1), 0x91b)]);
}

#[test]
fn failed_shutdown_notification_records_the_sender_captured_before_post() {
    struct FailingQueue(TaskId);
    impl ShutdownRtos for FailingQueue {
        fn current_task(&mut self) -> TaskId { self.0 }
        fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
            assert_eq!(message.sender, self.0);
            self.0 = TaskId(3);
            Err(KernelStatus(-50))
        }
        fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { unreachable!() }
    }
    let mut queue = FailingQueue(TaskId(2));
    let mut events = UiEvents::new(UiRouting::Other);
    let mut record = [0; 76];
    assert_eq!(post_transition(&mut queue, &mut events, RequestId(0x91b), TransitionToken(0), &mut record), Err(KernelStatus(-50)));
    assert_eq!(events.first_request_task(), Some(TaskId(2)));
}

#[test]
fn output_release_failure_stops_the_continuation_without_releasing_later_owners() {
    let mut test = ReleaseTest::new();
    test.complete_all();
    test.services.output_status = -255;
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-255)));
    assert_eq!(test.shutdown.phase(), ShutdownPhase::ReleaseFailed);
    assert_eq!(test.services.effects, [ReleaseEffect::Charge, ReleaseEffect::Output]);
    assert!(!test.services.charge_active);
    assert_eq!(test.services.charge_callback, None);
    assert!(test.services.output_owned && test.services.timers_registered);
    assert_eq!(test.services.timer_handles[0], Some(InterfaceHandle(7)));
    assert!(test.services.retired_handles.is_empty() && test.services.audio_requests.is_empty());
    assert!(test.services.pin_writes.is_empty());
    assert_eq!(test.services.pins.abi(), 1);
    assert_eq!(test.notifications().count(), 0);
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-41)));
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Storage), CompletionDisposition::Late);
    assert_eq!(test.services.effects, [ReleaseEffect::Charge, ReleaseEffect::Output, ReleaseEffect::Post(RequestId(0x91b))]);
    assert_eq!(test.shutdown.phase(), ShutdownPhase::ReleaseFailed);
}

#[test]
fn audio_registration_error_is_returned_before_request_wait_pins_or_notification() {
    let mut test = ReleaseTest::new();
    test.complete_all();
    test.services.registration_error = Some(KernelStatus(-30));
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-30)));
    assert_eq!(test.shutdown.phase(), ShutdownPhase::Releasing);
    assert_eq!(test.services.effects, [
        ReleaseEffect::Charge, ReleaseEffect::Output, ReleaseEffect::Timers, ReleaseEffect::RegisterAudio,
    ]);
    assert!(!test.services.charge_active && !test.services.output_owned && !test.services.timers_registered);
    assert!(test.services.audio_requests.is_empty() && test.services.queue.flags.is_empty());
    assert_eq!(test.services.pins.abi(), 1);
    assert_eq!(test.notifications().count(), 0);
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Storage), CompletionDisposition::Late);
    assert_eq!(test.services.effects.last(), Some(&ReleaseEffect::Post(RequestId(0x91b))));
}

#[test]
fn ignored_service_statuses_do_not_turn_the_completion_post_into_a_release_guarantee() {
    let mut test = ReleaseTest::new();
    test.complete_all();
    test.services.charge_status = -7;
    test.services.timer_status = -20;
    test.services.audio_status = -255;
    test.services.wait_status = Err(KernelStatus(-50));
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Ok(()));
    assert_eq!(test.shutdown.phase(), ShutdownPhase::CompletionPosted);
    assert!(!test.services.charge_active && !test.services.output_owned);
    assert!(test.services.timers_registered);
    assert_eq!(test.services.timer_handles, [None; 5]);
    assert!(test.services.audio_requests.is_empty() && test.services.queue.flags.is_empty());
    assert_eq!(test.services.pins.abi(), 2);
    assert_eq!(test.services.effects[5..], [
        ReleaseEffect::Wait(1), ReleaseEffect::Pins, ReleaseEffect::Post(RequestId(0x816)),
    ]);
    assert_eq!(test.notifications().count(), 1);
}

#[test]
fn completion_post_failure_is_returned_after_release_without_reopening_the_barrier() {
    let mut test = ReleaseTest::new();
    test.complete_all();
    test.services.post_status = Err(KernelStatus(-20));
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-20)));
    assert_eq!(test.shutdown.phase(), ShutdownPhase::CompletionPosted);
    assert_eq!(test.services.pins.abi(), 2);
    assert!(!test.services.charge_active && !test.services.output_owned && !test.services.timers_registered);
    assert_eq!(test.services.effects.last(), Some(&ReleaseEffect::Post(RequestId(0x816))));
    assert_eq!(&test.record[..8], &[0x16, 8, 0, 0, 0x34, 0x12, 0, 0]);
    assert_eq!(test.notifications().count(), 0);
    assert_eq!(test.shutdown.finish(&mut test.services, &mut test.events, &mut test.record), Err(KernelStatus(-41)));
    test.services.post_status = Ok(());
    assert_eq!(test.complete(LIVE_TRANSITION, CompletionSource::Storage), CompletionDisposition::Late);
    assert_eq!(test.services.effects.len(), 9);
    assert_eq!(&test.notifications().next().unwrap().3[..8], &[0x1b, 9, 0, 0, 0, 0, 0, 0]);
    assert_eq!(test.notifications().count(), 1);
}

#[test]
fn terminal_envelope_writes_only_the_two_stock_words() {
    let mut queue = Queue::default();
    let mut payload = [0x9d; 16];
    post_lifecycle(&mut queue, LifecycleRequest::Terminal { argument: 0x3456 }, &mut payload).unwrap();
    assert_eq!(queue.messages[0].0, RequestId(3));
    assert_eq!(queue.messages[0].2, QueueId(2));
    assert_eq!(&queue.messages[0].3[..4], &[0x81, 0, 0, 0]);
    assert_eq!(&queue.messages[0].3[4..12], &[0x9d; 8]);
    assert_eq!(&queue.messages[0].3[12..], &0x3456u32.to_le_bytes());
}

fn finish_with_produced_completion(shutdown: &mut Shutdown, produced: CompletionSource) {
    let mut queue = Queue::default();
    let mut events = UiEvents::new(UiRouting::Primary);
    let mut record = [0x6a; 76];
    let mut payload = [0x9d; 16];
    let mut requests = requests(&mut payload);
    let sources = RELEASE_SOURCES;
    for source in sources.into_iter().filter(|source| *source != produced) {
        let observation = shutdown.completion(LIVE_TRANSITION, source, &mut queue, &mut events, &mut record, &mut requests).unwrap();
        assert_eq!(observation.disposition, CompletionDisposition::Accepted);
    }
    let observation = shutdown.completion(LIVE_TRANSITION, produced, &mut queue, &mut events, &mut record, &mut requests).unwrap();
    assert_eq!(observation.disposition, CompletionDisposition::Full);
    assert_eq!(shutdown.phase(), ShutdownPhase::Releasing);
}

#[test]
fn task7_producer_word_reaches_the_release_gate() {
    static EVENTS: std::sync::Mutex<Vec<RequestId>> = std::sync::Mutex::new(Vec::new());
    struct Rtos;
    impl ShutdownRtos for Rtos {
        fn current_task(&mut self) -> TaskId { TaskId(2) }
        fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
            EVENTS.lock().unwrap().push(message.operation);
            Ok(())
        }
        fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { Ok(()) }
    }
    extern "C" fn entry() -> i32 { crate::shutdown_requests::task7_completion(&mut Rtos) }
    let registry = crate::callback_registry::CallbackRegistry::new();
    let address = OwnedCompletionAddress::register(&registry, entry).unwrap();
    crate::shutdown_requests::invoke_status_completion(&registry, address.callback()).unwrap();
    let source = CompletionSource::from_event(EVENTS.lock().unwrap().pop().unwrap()).unwrap();
    assert_eq!(source, CompletionSource::Task7);
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    finish_with_produced_completion(&mut shutdown, source);
}

#[test]
fn task8_producer_word_reaches_the_release_gate() {
    static EVENTS: std::sync::Mutex<Vec<RequestId>> = std::sync::Mutex::new(Vec::new());
    struct Rtos;
    impl ShutdownRtos for Rtos {
        fn current_task(&mut self) -> TaskId { TaskId(2) }
        fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
            EVENTS.lock().unwrap().push(message.operation);
            Ok(())
        }
        fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { Ok(()) }
    }
    extern "C" fn entry() -> i32 { crate::shutdown_requests::task8_completion(&mut Rtos) }
    let registry = crate::callback_registry::CallbackRegistry::new();
    let address = OwnedCompletionAddress::register(&registry, entry).unwrap();
    crate::shutdown_requests::invoke_status_completion(&registry, address.callback()).unwrap();
    let source = CompletionSource::from_event(EVENTS.lock().unwrap().pop().unwrap()).unwrap();
    assert_eq!(source, CompletionSource::Task8);
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    finish_with_produced_completion(&mut shutdown, source);
}

#[test]
fn settings_producer_word_reaches_the_release_gate() {
    static EVENTS: std::sync::Mutex<Vec<RequestId>> = std::sync::Mutex::new(Vec::new());
    struct Rtos;
    impl ShutdownRtos for Rtos {
        fn current_task(&mut self) -> TaskId { TaskId(2) }
        fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
            EVENTS.lock().unwrap().push(message.operation);
            Ok(())
        }
        fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { Ok(()) }
    }
    extern "C" fn entry() -> i32 { crate::shutdown_requests::settings_completion(&mut Rtos) }
    let registry = crate::callback_registry::CallbackRegistry::new();
    let address = OwnedCompletionAddress::register(&registry, entry).unwrap();
    crate::shutdown_requests::invoke_status_completion(&registry, address.callback()).unwrap();
    let source = CompletionSource::from_event(EVENTS.lock().unwrap().pop().unwrap()).unwrap();
    assert_eq!(source, CompletionSource::Settings);
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    finish_with_produced_completion(&mut shutdown, source);
}

#[test]
fn device_producer_word_reaches_the_shutdown_mask() {
    static EVENTS: std::sync::Mutex<Vec<RequestId>> = std::sync::Mutex::new(Vec::new());
    struct Rtos;
    impl ShutdownRtos for Rtos {
        fn current_task(&mut self) -> TaskId { TaskId(2) }
        fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
            EVENTS.lock().unwrap().push(message.operation);
            Ok(())
        }
        fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { Ok(()) }
    }
    extern "C" fn entry() -> i32 { crate::shutdown_requests::device_completion(&mut Rtos) }
    let registry = crate::callback_registry::CallbackRegistry::new();
    let address = OwnedCompletionAddress::device(&registry, entry).unwrap();
    crate::shutdown_requests::invoke_status_completion(&registry, address.callback()).unwrap();
    let source = CompletionSource::from_event(EVENTS.lock().unwrap().pop().unwrap()).unwrap();
    assert_eq!(source, CompletionSource::Device);
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    finish_with_produced_completion(&mut shutdown, source);
    assert_eq!(shutdown.completed, 0x1ff);
}

#[test]
fn audio_shutdown_producer_word_sets_the_release_flag_and_the_mask_completes() {
    static FLAGS: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
    struct Rtos;
    impl ShutdownRtos for Rtos {
        fn current_task(&mut self) -> TaskId { TaskId(41) }
        fn post(&mut self, _: ServiceMessage<'_>) -> Result<(), KernelStatus> { Ok(()) }
        fn set_event_flag(&mut self, flag: u32, bits: u32) -> Result<(), KernelStatus> {
            FLAGS.lock().unwrap().push((flag, bits));
            Ok(())
        }
    }
    extern "C" fn entry() -> i32 { crate::shutdown::audio_release_completion(&mut Rtos).map_or(-1, |()| 0) }
    let registry = crate::callback_registry::CallbackRegistry::new();
    let word = crate::shutdown_requests::register_audio_completion(&registry, entry as unsafe extern "C" fn() -> i32).unwrap();
    crate::shutdown_requests::invoke_status_completion(&registry, word).unwrap();
    assert_eq!(FLAGS.lock().unwrap().as_slice(), &[(2, 1)]);
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    finish_with_produced_completion(&mut shutdown, CompletionSource::Device);
    assert_eq!(shutdown.completed, 0x1ff);
}

#[test]
fn storage_dma_producer_word_reaches_the_release_gate() {
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    extern "C" fn entry() { CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
    let registry = crate::callback_registry::CallbackRegistry::new();
    let word = crate::storage_shutdown_dma::register(&registry, entry).unwrap();
    crate::software_timer_service::invoke_detection_callback(&registry, word).unwrap();
    assert_eq!(CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
    let mut shutdown = saved_shutdown();
    assert!(shutdown.receive_barrier_start(RequestId(0x93e7), LIVE_TRANSITION));
    finish_with_produced_completion(&mut shutdown, CompletionSource::Storage);
}
