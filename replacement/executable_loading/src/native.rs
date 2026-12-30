use core::{mem::MaybeUninit, ptr, sync::atomic::{AtomicBool, AtomicU32, fence, Ordering}};
#[cfg(not(loading_resident))]
use core::ptr::NonNull;

use crate::{
    CallbackResult, Clock, Completion, Publication, ReceiverKernel, SenderKernel,
    QUEUE_ID, QUEUE_MESSAGE_BYTES, QUEUE_MESSAGES,
};
use crate::client::CompletionWords;
use crate::producer::NativeProducer;
#[cfg(loading_resident)]
use crate::producer::ResidentBoot as ProducerBacking;
#[cfg(not(loading_resident))]
use crate::producer::{PLAIN_FLASH_BYTES, ready_extent_mask};
use crate::protocol::{
    Callback, CallbackArgument, CommandKind, ProtocolError, Request, RequestId,
    COMMAND_COUNT, ENVELOPE_BYTES,
};
use crate::receiver::Receiver;
use crate::sender::Sender;
use crate::timeout::{self, Milliseconds};
use crate::nand::dma_native::{ClockBinding, ClockSource, CounterDirection};
#[cfg(not(loading_resident))]
use crate::nand::dma_native::DrainContract as ProducerBacking;
use crate::nand::dma_read::{Deadline, Instant};

const COMPLETION_LATCHES: u32 = 0x0094_4440;
const COMPLETION_SEMAPHORES: u32 = 0x0081_7700;
const PUBLIC_BUSY: u32 = 0x0095_7600;
const PUBLIC_LOADER_TASK: u32 = 0x0091_4830;

#[cfg(any(not(loading_resident), loading_resident_indexed))]
pub(super) struct NativeDestination { address: u32, bytes: usize }

#[cfg(any(not(loading_resident), loading_resident_indexed))]
impl NativeDestination {
    /// # Safety
    /// The destination range is exclusively writable until this lease is returned.
    pub(super) unsafe fn new(address: u32, bytes: usize) -> Self { Self { address, bytes } }
}

#[cfg(any(not(loading_resident), loading_resident_indexed))]
impl AsMut<[u8]> for NativeDestination {
    fn as_mut(&mut self) -> &mut [u8] {
        if self.bytes == 0 { return &mut []; }
        unsafe { core::slice::from_raw_parts_mut(self.address as *mut u8, self.bytes) }
    }
}

#[cfg(any(not(loading_resident), loading_resident_indexed))]
unsafe impl crate::nand::dma_read::DmaDestination for NativeDestination {}

/// Stock `dispatch_create_channel` order: message count, then per-message bytes
/// (8-byte header plus payload). Queue60 keeps its 0x30 x 16-byte geometry.
#[repr(C)]
struct ChannelConfiguration { messages: u32, message_bytes: u32 }

/// Stock queue60 payload limit: 16-byte message minus the 8-byte header.
const MESSAGE_PAYLOAD_BYTES: u32 = 8;

#[cfg(not(loading_resident))]
const OVERLAY_PROGRESS: u16 = 0x6f00;
#[cfg(not(loading_resident))]
const OVERLAY_CALLBACK: u16 = 0x6f01;
#[cfg(not(loading_resident))]
const IGNORE_MESSAGE: u16 = 0;
#[cfg(not(loading_resident))]
const INADMISSIBLE_MESSAGE: i32 = -30;

#[cfg(not(loading_resident))]
static FINAL_CYCLE_IN_FLIGHT: AtomicU32 = AtomicU32::new(0);

#[cfg(not(loading_resident))]
#[no_mangle]
pub static XM1_LOADING_PLAIN_FINAL_CYCLE: AtomicU32 = AtomicU32::new(0);

/// Owned per-command envelope records. The queue message carries only
/// `(request id, command kind)`; the Sender admits one outstanding request per
/// kind, so a record is not rewritten until its completion is published.
#[no_mangle]
pub static mut XM1_LOADING_ENVELOPES: [[u8; ENVELOPE_BYTES]; COMMAND_COUNT] = [[0; ENVELOPE_BYTES]; COMMAND_COUNT];

#[repr(C)]
struct TaskConfiguration {
    channel: u32,
    name: *const u8,
    priority: u32,
    stack_bytes: u32,
    entry: unsafe extern "C" fn(*const u32),
    argument: *const u32,
    attributes: u32,
}

#[repr(C)]
struct Message {
    operation: u16,
    sender: u8,
    destination: u8,
    length: u32,
    data: *mut u8,
}

impl Message {
    fn outgoing(operation: u16, sender: u8, destination: u8, data: *mut u8) -> Self {
        Self { operation, sender, destination, length: MESSAGE_PAYLOAD_BYTES, data }
    }
}

extern "C" {
    fn xm1_loading_create_channel(channel: u32, configuration: *const ChannelConfiguration) -> i32;
    fn xm1_loading_create_task(configuration: *const TaskConfiguration) -> i32;
    fn xm1_loading_send_message(channel: u32, message: *const Message) -> i32;
    fn xm1_loading_receive_message(channel: u32, message: *mut Message, timeout: u32) -> i32;
    fn xm1_loading_current_task() -> u32;
    fn xm1_loading_wait_reserved(semaphore: u32, timeout: u32) -> i32;
    fn xm1_loading_signal_reserved(semaphore: u32) -> i32;
    fn xm1_loading_delay(ticks: u32) -> i32;
    fn xm1_loading_configuration() -> *const LoadingConfiguration;
}

// A second receive means the previous stock dispatch arm returned to Task95.
#[cfg(not(loading_resident))]
#[no_mangle]
pub unsafe extern "C" fn xm1_loading_overlay_receive(channel: u32, output: *mut (), timeout: u32) -> i32 {
    if FINAL_CYCLE_IN_FLIGHT.load(Ordering::Relaxed) != 0 {
        let mask = unsafe { ready_extent_mask() };
        XM1_LOADING_PLAIN_FINAL_CYCLE.store((mask << 24) | PLAIN_FLASH_BYTES, Ordering::Release);
        FINAL_CYCLE_IN_FLIGHT.store(0, Ordering::Relaxed);
    }

    // The stock frame has eight payload bytes, the queue's configured maximum.
    let output = output.cast::<Message>();
    let status = unsafe { xm1_loading_receive_message(channel, output, timeout) };
    unsafe {
        let operation = ptr::addr_of_mut!((*output).operation);
        if status != 0 {
            operation.write(IGNORE_MESSAGE);
            return status;
        }
        let length = ptr::addr_of!((*output).length).read();
        match (operation.read(), length) {
            (OVERLAY_PROGRESS, 4) => {
                let bytes = ptr::addr_of!((*output).data).read().cast::<u32>().read();
                if bytes != 0 && bytes <= PLAIN_FLASH_BYTES {
                    FINAL_CYCLE_IN_FLIGHT.store(u32::from(bytes == PLAIN_FLASH_BYTES), Ordering::Relaxed);
                    return 0;
                }
            }
            (OVERLAY_CALLBACK, MESSAGE_PAYLOAD_BYTES) => return 0,
            _ => {}
        }
        operation.write(IGNORE_MESSAGE);
    }
    INADMISSIBLE_MESSAGE
}

pub type QuiescenceLeaf = unsafe extern "C" fn(*mut ()) -> u32;

/// Schema 2. The composition states the caller policy for the stock wrapper
/// callers (`0x73ac94`/`0x73aca4`, Root startup) as a time-unit timeout; the
/// loader converts it once per request through the timer contract.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LoadingConfiguration {
    pub version: u32,
    /// Required, nonzero: the stock-wrapper callers' timeout in milliseconds.
    pub legacy_timeout_milliseconds: u32,
    /// 0 is the SD-only resident link; 1 selects the pinned FujiMod drain;
    /// 2 requires `quiescence` and its caller-owned context.
    pub drain_kind: u32,
    pub quiescence_context: *mut (),
    pub quiescence: Option<QuiescenceLeaf>,
}

struct NativeClock;
impl Clock for NativeClock {
    fn now(&mut self) -> Instant { clock().now() }
}

type QueuePayload = [u8; MESSAGE_PAYLOAD_BYTES as usize];

trait PostQueue {
    fn submit(&self, queue: u32, operation: u16, payload: &mut QueuePayload) -> Result<(), ProtocolError>;
}

struct RetainedQueue;
struct NativeKernel<P = RetainedQueue>(P);

impl NativeKernel {
    fn retained() -> Self { Self(RetainedQueue) }
}

static mut CLOCK: MaybeUninit<ClockBinding> = MaybeUninit::uninit();
static TASK_NAME: &[u8; 15] = b"flashloader-rs\0";
static mut TASK_ARGUMENT: u32 = 0;
static mut CONFIGURATION: MaybeUninit<(Milliseconds, ProducerBacking)> = MaybeUninit::uninit();
/// Absolute deadlines formed, at most one per call.
#[no_mangle]
pub static XM1_LOADING_DEADLINE_CALLS: AtomicU32 = AtomicU32::new(0);
static CONFIGURED: AtomicBool = AtomicBool::new(false);
static mut SENDER: MaybeUninit<Sender> = MaybeUninit::uninit();
static mut RECEIVER: MaybeUninit<Receiver> = MaybeUninit::uninit();
static mut PRODUCER: MaybeUninit<NativeProducer> = MaybeUninit::uninit();
static SENDER_READY: AtomicBool = AtomicBool::new(false);
/// Word-sized: the guard needs LDREX/STREX, not the byte exclusives.
static SENDER_BORROWED: AtomicU32 = AtomicU32::new(0);

struct SenderGuard;
impl SenderGuard {
    fn acquire() -> Result<Self, i32> {
        SENDER_BORROWED.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .map(|_| Self).map_err(|_| -2)
    }

    /// Sleeps while another task holds the sender. A caller that slept gets the limit it formed before sleeping.
    fn wait() -> Result<(Self, Option<Deadline>), ProtocolError> {
        if let Ok(guard) = Self::acquire() { return Ok((guard, None)); }
        let limit = legacy_deadline()?;
        loop {
            if clock().now() >= limit.instant() { return Err(ProtocolError::Expired); }
            status(unsafe { xm1_loading_delay(timeout::POLL_KERNEL_UNITS) })?;
            if let Ok(guard) = Self::acquire() { return Ok((guard, Some(limit))); }
        }
    }

    fn sender(&mut self) -> Option<&mut Sender> {
        if !SENDER_READY.load(Ordering::Acquire) { return None; }
        Some(unsafe { &mut *ptr::addr_of_mut!(SENDER).cast::<Sender>() })
    }
}
impl Drop for SenderGuard {
    fn drop(&mut self) { SENDER_BORROWED.store(0, Ordering::Release); }
}

#[repr(u32)]
enum WaitOwner { Available, Waiting, Consumed }

static WAIT_OWNERS: [AtomicU32; COMMAND_COUNT] = [const { AtomicU32::new(WaitOwner::Available as u32) }; COMMAND_COUNT];

struct WaitTicket { request: Request, unpin: bool }

/// Stock callers waiting for each command. Any number may wait for one request; none consumes its receipt.
static STOCK_WAITERS: [AtomicU32; COMMAND_COUNT] = [const { AtomicU32::new(0) }; COMMAND_COUNT];

struct StockWaiter(Request);

impl StockWaiter {
    fn join(request: Request, _: &mut SenderGuard) -> Self {
        STOCK_WAITERS[request.kind.index()].fetch_add(1, Ordering::AcqRel);
        Self(request)
    }
}

impl Drop for StockWaiter {
    fn drop(&mut self) { STOCK_WAITERS[self.0.kind.index()].fetch_sub(1, Ordering::AcqRel); }
}

fn await_completion(request: Request, deadline: Deadline) -> Result<Completion, ProtocolError> {
    let mut kernel = NativeKernel::retained();
    loop {
        if clock().now() >= deadline.instant() { return Err(ProtocolError::Expired); }
        if let Some(completion) = kernel.peek_completion(request.id, request.kind) { return Ok(completion); }
        kernel.wait(request.id, request.kind, deadline)?;
    }
}

impl WaitTicket {
    fn reserve(request: Request, _: &mut SenderGuard) -> Result<Self, ProtocolError> {
        match WAIT_OWNERS[request.kind.index()].compare_exchange(
            WaitOwner::Available as u32, WaitOwner::Waiting as u32, Ordering::AcqRel, Ordering::Acquire,
        ) {
            Ok(_) => Ok(Self { request, unpin: true }),
            Err(word) if word == WaitOwner::Consumed as u32 => Err(ProtocolError::MissingCompletion),
            Err(_) => Err(ProtocolError::Outstanding),
        }
    }

    fn wait(mut self) -> Result<Completion, ProtocolError> {
        let request = self.request;
        let completion = await_completion(request, request.deadline)?;
        // The reaper owns slot retirement after the typed receipt is consumed.
        self.unpin = false;
        WAIT_OWNERS[request.kind.index()].store(WaitOwner::Consumed as u32, Ordering::Release);
        request.live(clock().now()).then_some(completion).ok_or(ProtocolError::Expired)
    }
}

impl Drop for WaitTicket {
    fn drop(&mut self) {
        if self.unpin {
            WAIT_OWNERS[self.request.kind.index()].store(WaitOwner::Available as u32, Ordering::Release);
        }
    }
}
static mut COMPLETION_OUTCOMES: [MaybeUninit<crate::CompletionOutcome>; COMMAND_COUNT] =
    [const { MaybeUninit::uninit() }; COMMAND_COUNT];
static COMPLETION_IDS: [AtomicU32; COMMAND_COUNT] = [const { AtomicU32::new(0) }; COMMAND_COUNT];

fn completion_slot(kind: CommandKind) -> *mut crate::CompletionOutcome {
    unsafe { ptr::addr_of_mut!(COMPLETION_OUTCOMES).cast::<MaybeUninit<crate::CompletionOutcome>>().add(kind.index()).cast() }
}

fn published_id(kind: CommandKind) -> Option<RequestId> {
    RequestId::new(COMPLETION_IDS[kind.index()].load(Ordering::Acquire))
}

fn read_completion(id: RequestId, kind: CommandKind) -> Completion {
    let outcome = unsafe { ptr::read_volatile(completion_slot(kind)) };
    Completion { id, kind, outcome }
}


fn configured() -> Option<(Milliseconds, ProducerBacking)> {
    if !CONFIGURED.load(Ordering::Acquire) { return None; }
    Some(unsafe { ptr::addr_of!(CONFIGURATION).cast::<(Milliseconds, ProducerBacking)>().read() })
}

fn clock() -> &'static ClockBinding {
    unsafe { &*ptr::addr_of!(CLOCK).cast::<ClockBinding>() }
}

fn producer_mut() -> &'static mut NativeProducer {
    unsafe { &mut *ptr::addr_of_mut!(PRODUCER).cast::<NativeProducer>() }
}

fn receiver_mut() -> &'static mut Receiver {
    unsafe { &mut *ptr::addr_of_mut!(RECEIVER).cast::<Receiver>() }
}



fn load(address: u32) -> u32 { unsafe { ptr::read_volatile(address as *const u32) } }
fn store(address: u32, value: u32) { unsafe { ptr::write_volatile(address as *mut u32, value) } }
fn status(code: i32) -> Result<(), ProtocolError> {
    if code == 0 { Ok(()) } else { Err(ProtocolError::Kernel(code)) }
}
fn external_status(error: ProtocolError) -> i32 {
    match error {
        ProtocolError::NotConfigured => -1,
        ProtocolError::Outstanding | ProtocolError::RetainedOperation => -2,
        ProtocolError::Expired => { #[cfg(xm1_c1)] xm1_trace::completion_timeout(0x0781, 0, 0, 0); -3 }
        ProtocolError::Kernel(code) | ProtocolError::Producer(code) if code != 0 => code,
        _ => -255,
    }
}

/// Forms one absolute deadline `timeout` from now on the configured clock.
fn deadline_after(timeout: Milliseconds) -> Result<Deadline, ProtocolError> {
    if !CONFIGURED.load(Ordering::Acquire) { return Err(ProtocolError::NotConfigured); }
    XM1_LOADING_DEADLINE_CALLS.fetch_add(1, Ordering::Relaxed);
    let deadline = timeout::deadline_after(clock().now(), timeout).ok_or(ProtocolError::NonFiniteDeadline)?;
    if clock().now() >= deadline.instant() { return Err(ProtocolError::Expired); }
    Ok(deadline)
}

fn legacy_deadline() -> Result<Deadline, ProtocolError> {
    let Some((timeout, _)) = configured() else { return Err(ProtocolError::NotConfigured); };
    deadline_after(timeout)
}

#[cfg(loading_startup_publication)]
#[no_mangle]
#[inline(never)]
extern "C" fn xm1_loading_sender_task() -> u8 {
    xm1_kernel::Kernel::new(xm1_kernel::SlotTable).task().map_or(0, |task| task.id().get())
}

impl PostQueue for RetainedQueue {
    fn submit(&self, queue: u32, operation: u16, payload: &mut QueuePayload) -> Result<(), ProtocolError> {
        #[cfg(loading_startup_publication)]
        let sender = xm1_loading_sender_task();
        #[cfg(not(loading_startup_publication))]
        let sender = unsafe { xm1_loading_current_task() } as u8;
        let message = Message::outgoing(operation, sender, queue as u8, payload.as_mut_ptr());
        status(unsafe { xm1_loading_send_message(queue, &message) })
    }
}

#[cfg(loading_resident)]
pub(super) fn post_loader_release(transaction: &mut crate::resident_transactions::Transaction<'_>, callback: unsafe extern "C" fn(i32)) -> i32 {
    use crate::resident_transactions::Boundary;

    #[repr(i32)]
    enum ReleaseMode { Default = crate::delegated::RELEASE_KIND }

    #[repr(C)]
    struct ReleasePayload { callback: unsafe extern "C" fn(i32), mode: ReleaseMode }

    const QUEUE: u8 = 100;
    const REGISTER_RELEASE: u16 = 0x7400;
    const _: () = assert!(core::mem::size_of::<ReleasePayload>() == MESSAGE_PAYLOAD_BYTES as usize);
    let sender = transaction.observe(Boundary::CurrentTask, [0; 3], || unsafe { xm1_loading_current_task() }) as u8;
    let mut payload = ReleasePayload { callback, mode: ReleaseMode::Default };
    let message = Message::outgoing(REGISTER_RELEASE, sender, QUEUE, ptr::addr_of_mut!(payload).cast());
    let header = u32::from(message.operation) | (u32::from(message.sender) << 16) | (u32::from(message.destination) << 24);
    let raw = transaction.observe(Boundary::ReleasePost, [header, payload.callback as usize as u32, ReleaseMode::Default as u32], || {
        unsafe { xm1_loading_send_message(u32::from(QUEUE), &message) as u32 }
    });
    if raw == 0 { 0 } else { -255 }
}

impl<P: PostQueue> SenderKernel for NativeKernel<P> {
    fn initialize_queue(&mut self, queue: u32, messages: u32, message_bytes: u32) -> Result<(), ProtocolError> {
        if queue != QUEUE_ID || messages != QUEUE_MESSAGES || message_bytes != QUEUE_MESSAGE_BYTES
            || message_bytes != 8 + MESSAGE_PAYLOAD_BYTES
        {
            return Err(ProtocolError::InvalidRequest);
        }
        let configuration = ChannelConfiguration { messages, message_bytes };
        status(unsafe { xm1_loading_create_channel(queue, &configuration) })
    }

    fn start_receiver(&mut self) -> Result<(), ProtocolError> {
        let configuration = TaskConfiguration {
            channel: QUEUE_ID,
            name: TASK_NAME.as_ptr(),
            priority: 4,
            stack_bytes: 0xc00,
            entry: xm1_loading_task,
            argument: ptr::addr_of!(TASK_ARGUMENT),
            attributes: 0,
        };
        status(unsafe { xm1_loading_create_task(&configuration) })
    }

    fn post(&mut self, queue: u32, operation: u16, envelope: &[u8; ENVELOPE_BYTES], deadline: Deadline) -> Result<(), ProtocolError> {
        if clock().now() >= deadline.instant() { return Err(ProtocolError::Expired); }
        let kind = CommandKind::from_operation(operation).ok_or(ProtocolError::InvalidCommand)?;
        let id = u32::from_le_bytes([envelope[4], envelope[5], envelope[6], envelope[7]]);
        COMPLETION_IDS[kind.index()].store(0, Ordering::Relaxed);
        WAIT_OWNERS[kind.index()].store(WaitOwner::Available as u32, Ordering::Relaxed);
        unsafe { ptr::addr_of_mut!(XM1_LOADING_ENVELOPES).cast::<[u8; ENVELOPE_BYTES]>().add(kind.index()).write_volatile(*envelope); }
        fence(Ordering::Release);
        let mut payload = [0u8; MESSAGE_PAYLOAD_BYTES as usize];
        payload[..4].copy_from_slice(&id.to_le_bytes());
        payload[4..].copy_from_slice(&(kind as u32).to_le_bytes());
        self.0.submit(queue, operation, &mut payload)
    }

    fn peek_completion(&mut self, id: RequestId, kind: CommandKind) -> Option<Completion> {
        (published_id(kind) == Some(id)).then(|| read_completion(id, kind))
    }

    fn completion_reserved(&self, kind: CommandKind) -> bool {
        WAIT_OWNERS[kind.index()].load(Ordering::Acquire) == WaitOwner::Waiting as u32
            || STOCK_WAITERS[kind.index()].load(Ordering::Acquire) != 0
    }

    fn take_completion(&mut self, id: RequestId, kind: CommandKind) -> Option<Completion> {
        let completion = self.peek_completion(id, kind)?;
        COMPLETION_IDS[kind.index()].store(0, Ordering::Release);
        Some(completion)
    }

    fn wait(&mut self, id: RequestId, kind: CommandKind, deadline: Deadline) -> Result<(), ProtocolError> {
        let remaining = deadline.instant().count().checked_sub(clock().now().count())
            .filter(|remaining| *remaining != 0).ok_or(ProtocolError::Expired)?;
        let semaphore = load(COMPLETION_SEMAPHORES + kind.index() as u32 * 4);
        if semaphore == 0 { return Err(ProtocolError::NotConfigured); }
        let timeout = if remaining >= timeout::COUNTS_PER_TICK { timeout::POLL_KERNEL_UNITS } else { 0 };
        match unsafe { xm1_loading_wait_reserved(semaphore, timeout) } {
            0 => {
                status(unsafe { xm1_loading_signal_reserved(semaphore) })?;
                // An earlier failure of this command leaves its semaphore available.
                if self.peek_completion(id, kind).is_some() { return Ok(()); }
                status(unsafe { xm1_loading_delay(timeout::POLL_KERNEL_UNITS) })
            }
            -50 => Ok(()),
            code => Err(ProtocolError::Kernel(code)),
        }
    }
}

impl ReceiverKernel for NativeKernel {
    fn publish(&mut self, request: Request, publication: Publication) -> Result<(), ProtocolError> {
        if publication.callback_result == CallbackResult::Succeeded
            && clock().now() >= request.deadline.instant()
        {
            return Err(ProtocolError::Expired);
        }
        unsafe { completion_slot(request.kind).write_volatile(publication.completion.outcome); }
        if publication.completed_latch {
            store(COMPLETION_LATCHES + request.kind.index() as u32 * 4, 1);
        }
        store(PUBLIC_BUSY, u32::from(publication.busy));
        COMPLETION_IDS[request.kind.index()].store(request.id.word(), Ordering::Release);
        Ok(())
    }

    fn notify(&mut self, request: Request, publication: Publication) -> Result<(), ProtocolError> {
        let semaphore = load(COMPLETION_SEMAPHORES + request.kind.index() as u32 * 4);
        let signaled = if semaphore != 0 { status(unsafe { xm1_loading_signal_reserved(semaphore) }) } else { Ok(()) };
        if let Callback::Address(address) = request.callback {
            let callback: unsafe extern "C" fn(u32, u32) =
                unsafe { core::mem::transmute(address.word() as usize) };
            unsafe { callback(request.argument.0, publication.callback_result.legacy_failed()); }
        }
        signaled
    }
}

fn ready() -> bool {
    CONFIGURED.load(Ordering::Acquire) && SENDER_READY.load(Ordering::Acquire)
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_ready() -> u32 { u32::from(ready()) }

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_startup(argument: u32) -> i32 {
    let configuration = unsafe { xm1_loading_configuration() };
    if configuration.is_null() { return -1; }
    let status = unsafe { xm1_loading_configure(configuration) };
    if status != 0 { return status; }
    unsafe { xm1_loading_initialize(argument) }
}

fn latched(kind: CommandKind) -> bool {
    load(COMPLETION_LATCHES + kind.index() as u32 * 4) == 1
}

/// Stock `flashloader_request`: a published command-completion latch answers
/// at once with success and posts nothing; otherwise one new envelope is formed
/// with one configured absolute deadline.
#[no_mangle]
pub unsafe extern "C" fn xm1_loading_legacy_request(kind: u32, callback: u32, argument: u32) -> i32 {
    if !ready() { return -1; }
    let Some(kind) = CommandKind::parse(kind) else { return -30; };
    let Some(callback) = Callback::parse(callback) else { return -30; };
    let answer = || {
        if let Callback::Address(address) = callback {
            let callback: unsafe extern "C" fn(u32, u32) = unsafe { core::mem::transmute(address.word() as usize) };
            unsafe { callback(argument, 0); }
        }
        0
    };
    // A latch is only ever set.
    if latched(kind) { return answer(); }
    let (mut guard, limit) = match SenderGuard::wait() { Ok(held) => held, Err(error) => return external_status(error) };
    if latched(kind) {
        drop(guard);
        return answer();
    }
    let deadline = match limit.map_or_else(legacy_deadline, Ok) {
        Ok(deadline) => deadline,
        Err(error) => return external_status(error),
    };
    let Some(sender) = guard.sender() else { return -1; };
    post(sender, kind, deadline, callback, CallbackArgument(argument)).map_or_else(external_status, |_| 0)
}

#[cfg(loading_startup_publication)]
#[path = "startup_publication.rs"]
mod startup_publication;

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_legacy_cancel(kind: u32) -> i32 {
    if !ready() { return -1; }
    let Some(kind) = CommandKind::parse(kind) else { return -30; };
    if latched(kind) { return 0; }
    let (mut guard, limit) = match SenderGuard::wait() { Ok(held) => held, Err(error) => return external_status(error) };
    if latched(kind) { return 0; }
    let Some(sender) = guard.sender() else { return -1; };
    let request = match sender.pending_for_kind(kind) {
        Some(request) => request,
        None => {
            let deadline = match limit.map_or_else(legacy_deadline, Ok) {
                Ok(deadline) => deadline,
                Err(error) => return external_status(error),
            };
            match post(sender, kind, deadline, Callback::None, CallbackArgument(0)) {
                Ok(request) => request,
                Err(_) => return -255,
            }
        }
    };
    let waiter = StockWaiter::join(request, &mut guard);
    drop(guard);
    let deadline = limit.filter(|limit| limit.instant() < waiter.0.deadline.instant()).unwrap_or(waiter.0.deadline);
    await_completion(waiter.0, deadline).map_or_else(external_status, |_| 0)
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_configure(configuration: *const LoadingConfiguration) -> i32 {
    if SENDER_READY.load(Ordering::Acquire) { return -2; }
    CONFIGURED.store(false, Ordering::Release);
    let Some(configuration) = (unsafe { configuration.as_ref() }) else { return -30; };
    if configuration.version != 2 { return -30; }
    let Some(legacy_timeout) = Milliseconds::new(configuration.legacy_timeout_milliseconds) else { return -30; };
    let Some(backing) = producer_backing(configuration) else { return -30; };
    unsafe {
        ptr::addr_of_mut!(CLOCK).cast::<ClockBinding>().write(ClockBinding::new(
            CounterDirection::Up,
            ClockSource::NativeCore0,
        ));
        ptr::addr_of_mut!(CONFIGURATION).cast::<(Milliseconds, ProducerBacking)>().write((legacy_timeout, backing));
    }
    CONFIGURED.store(true, Ordering::Release);
    0
}

#[cfg(not(loading_resident))]
fn producer_backing(configuration: &LoadingConfiguration) -> Option<ProducerBacking> {
    match configuration.drain_kind {
        1 => Some(ProducerBacking::FujiMod3d90035d),
        2 => Some(ProducerBacking::External {
            context: NonNull::new(configuration.quiescence_context)?,
            quiescent: configuration.quiescence?,
        }),
        _ => None,
    }
}

#[cfg(loading_resident)]
fn producer_backing(configuration: &LoadingConfiguration) -> Option<ProducerBacking> {
    if configuration.drain_kind != 0 || !configuration.quiescence_context.is_null() || configuration.quiescence.is_some() {
        return None;
    }
    ProducerBacking::from_preloaded_mode()
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_initialize(argument: u32) -> i32 {
    if SENDER_READY.load(Ordering::Acquire) { return 0; }
    let Some((_, backing)) = configured() else { return -1; };
    unsafe {
        TASK_ARGUMENT = argument;
        ptr::addr_of_mut!(RECEIVER).cast::<Receiver>().write(Receiver::new());
        for id in &COMPLETION_IDS {
            id.store(0, Ordering::Release);
        }
        for index in 0..COMMAND_COUNT {
            store(COMPLETION_LATCHES + index as u32 * 4, 0);
        }
        store(PUBLIC_BUSY, 0);
        ptr::addr_of_mut!(PRODUCER).cast::<NativeProducer>().write(NativeProducer::new(clock(), backing));
    }
    // Until SENDER_READY no other task reads the sender.
    let sender = unsafe {
        let sender = ptr::addr_of_mut!(SENDER).cast::<Sender>();
        sender.write(const { Sender::new() });
        &mut *sender
    };
    match sender.start(&mut NativeKernel::retained()) {
        Ok(()) => {
            SENDER_READY.store(true, Ordering::Release);
            0
        }
        Err(error) => external_status(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_request(
    kind: u32,
    deadline: u64,
    callback: u32,
    argument: u32,
) -> i32 {
    let Some(kind) = CommandKind::parse(kind) else { return -30; };
    let Some(deadline) = Deadline::new(Instant::new(deadline)) else { return -30; };
    let mut guard = match SenderGuard::acquire() { Ok(guard) => guard, Err(code) => return code };
    let Some(sender) = guard.sender() else { return -1; };
    let Some(callback) = Callback::parse(callback) else { return -30; };
    post(sender, kind, deadline, callback, CallbackArgument(argument)).map_or_else(external_status, |_| 0)
}

fn post(sender: &mut Sender, kind: CommandKind, deadline: Deadline, callback: Callback, argument: CallbackArgument) -> Result<Request, ProtocolError> {
    sender.send(kind, deadline, callback, argument, &mut NativeClock, &mut NativeKernel::retained())
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_request_sync(kind: u32, deadline: u64, result: *mut CompletionWords) -> i32 {
    let Some(kind) = CommandKind::parse(kind) else { return -30; };
    let Some(deadline) = Deadline::new(Instant::new(deadline)) else { return -30; };
    if result.is_null() || (result as usize) & (core::mem::align_of::<CompletionWords>() - 1) != 0 { return -30; }
    let mut guard = match SenderGuard::acquire() { Ok(guard) => guard, Err(code) => return code };
    let Some(sender) = guard.sender() else { return -1; };
    let request = match post(sender, kind, deadline, Callback::None, CallbackArgument(0)) {
        Ok(request) => request,
        Err(error) => return external_status(error),
    };
    let ticket = match WaitTicket::reserve(request, &mut guard) {
        Ok(ticket) => ticket,
        Err(error) => return external_status(error),
    };
    drop(guard);
    unsafe { write_receipt(ticket.wait(), result) }
}

unsafe fn write_receipt(outcome: Result<Completion, ProtocolError>, result: *mut CompletionWords) -> i32 {
    let completion = match outcome {
        Ok(completion) => completion,
        Err(error) => return external_status(error),
    };
    let words = match CompletionWords::from_completion(completion) {
        Ok(words) => words,
        Err(error) => return external_status(error),
    };
    unsafe { result.write(words); }
    0
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_cancel(kind: u32, deadline: u64) -> i32 {
    let mut result = MaybeUninit::<CompletionWords>::uninit();
    unsafe { xm1_loading_request_sync(kind, deadline, result.as_mut_ptr()) }
}

/// The caller's own timeout, converted once to an absolute deadline on the
/// configured clock; the caller passes the result unchanged to its request.
#[no_mangle]
pub unsafe extern "C" fn xm1_loading_deadline_after_ms(timeout_milliseconds: u32, result: *mut u64) -> i32 {
    let Some(timeout) = Milliseconds::new(timeout_milliseconds) else { return -30; };
    if result.is_null() || (result as usize) & (core::mem::align_of::<u64>() - 1) != 0 { return -30; }
    match deadline_after(timeout) {
        Ok(deadline) => { unsafe { result.write(deadline.instant().count()); } 0 }
        Err(error) => external_status(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_wait_channel(kind: u32, result: *mut CompletionWords) -> i32 {
    let Some(kind) = CommandKind::parse(kind) else { return -30; };
    if result.is_null() || (result as usize) & (core::mem::align_of::<CompletionWords>() - 1) != 0 { return -30; }
    let mut guard = match SenderGuard::acquire() { Ok(guard) => guard, Err(code) => return code };
    let Some(sender) = guard.sender() else { return -1; };
    let Some(request) = sender.pending_for_kind(kind) else { return -30; };
    let ticket = match WaitTicket::reserve(request, &mut guard) {
        Ok(ticket) => ticket,
        Err(error) => return external_status(error),
    };
    drop(guard);
    unsafe { write_receipt(ticket.wait(), result) }
}

fn receive_once() -> Result<(), ProtocolError> {
    let mut payload = [0u8; MESSAGE_PAYLOAD_BYTES as usize];
    let mut message = Message {
        operation: 0,
        sender: 0,
        destination: 0,
        length: MESSAGE_PAYLOAD_BYTES,
        data: payload.as_mut_ptr(),
    };
    status(unsafe { xm1_loading_receive_message(QUEUE_ID, &mut message, u32::MAX) })?;
    store(PUBLIC_BUSY, 1);
    let kind = CommandKind::from_operation(message.operation).ok_or(ProtocolError::InvalidCommand)?;
    if message.data != payload.as_mut_ptr() || message.length != MESSAGE_PAYLOAD_BYTES {
        return Err(ProtocolError::EnvelopeSize);
    }
    dispatch_received(kind, &payload)
}

#[inline]
fn dispatch_received(kind: CommandKind, payload: &QueuePayload) -> Result<(), ProtocolError> {
    if u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]) != kind as u32 {
        return Err(ProtocolError::EnvelopeSize);
    }
    fence(Ordering::Acquire);
    let envelope = unsafe { ptr::addr_of!(XM1_LOADING_ENVELOPES).cast::<[u8; ENVELOPE_BYTES]>().add(kind.index()).read_volatile() };
    if envelope[4..8] != payload[..4] { return Err(ProtocolError::InvalidRequest); }
    let bytes = &envelope[..];
    store(PUBLIC_BUSY, 1);
    let producer = producer_mut();
    let receiver = receiver_mut();
    let mut clock = NativeClock;
    let mut kernel = NativeKernel::retained();
    let result = receiver.receive(kind.operation(), bytes, &mut clock, producer, &mut kernel);
    if result.is_err() && COMPLETION_IDS[kind.index()].load(Ordering::Acquire).to_le_bytes() != payload[..4] {
        store(PUBLIC_BUSY, 1);
    }
    result.map(|_| ())
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_receive_once() -> i32 {
    if !ready() { return -1; }
    match receive_once() { Ok(()) => 0, Err(error) => external_status(error) }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_observe_completion(kind: u32, result: *mut CompletionWords) -> i32 {
    let Some(kind) = CommandKind::parse(kind) else { return -30; };
    if result.is_null() || (result as usize) & (core::mem::align_of::<CompletionWords>() - 1) != 0 { return -30; }
    let _guard = match SenderGuard::acquire() { Ok(guard) => guard, Err(code) => return code };
    if WAIT_OWNERS[kind.index()].load(Ordering::Acquire) == WaitOwner::Consumed as u32 { return -4; }
    let Some(id) = published_id(kind) else { return -4; };
    match CompletionWords::from_completion(read_completion(id, kind)) {
        Ok(words) => { unsafe { result.write(words); } 0 }
        Err(error) => external_status(error),
    }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_task(_: *const u32) {
    #[cfg(loading_startup_publication)]
    startup_publication::run_task60();
    #[cfg(not(loading_startup_publication))]
    {
        for index in 0..COMMAND_COUNT {
            let semaphore = load(COMPLETION_SEMAPHORES + index as u32 * 4);
            if semaphore != 0 {
                let _ = unsafe { xm1_loading_wait_reserved(semaphore, u32::MAX) };
            }
        }
        store(PUBLIC_BUSY, 0);
        store(PUBLIC_LOADER_TASK, unsafe { xm1_loading_current_task() });
        loop { let _ = receive_once(); }
    }
}

const _: () = {
    assert!(core::mem::size_of::<ChannelConfiguration>() == 8);
    assert!(core::mem::size_of::<TaskConfiguration>() == 28);
    assert!(core::mem::size_of::<Message>() == 12);
    assert!(core::mem::size_of::<CompletionWords>() == 32);
};
