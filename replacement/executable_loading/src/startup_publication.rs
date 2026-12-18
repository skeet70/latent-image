use super::{
    NativeClock, NativeKernel, PostQueue, QueuePayload, SenderGuard, clock, completion_slot,
    dispatch_received, latched, legacy_deadline, load, published_id, ready, sender_mut, status, store,
    xm1_loading_receive_message, COMMAND_COUNT, COMPLETION_SEMAPHORES, PUBLIC_BUSY, PUBLIC_LOADER_TASK,
    QUEUE_ID, XM1_LOADING_PLAIN_FINAL_CYCLE,
};
use crate::nand::dma_read::Deadline;
use crate::producer::{PLAIN_FLASH_BYTES, final_notice_status};
use crate::protocol::{Callback, CallbackArgument, CommandKind, ProtocolError, RequestId};
use crate::timeout;
use core::sync::atomic::{AtomicU32, Ordering};
use xm1_kernel::{Context, Error, Header, Kernel, MessageQueue, PostError, QueueId, Semaphore, SemaphoreId, SlotTable, TaskContext, Timeout};

extern "C" {
    fn xm1_loading_delay(time: u32) -> i32;
    fn xm1_loading_sleep() -> i32;
    fn xm1_loading_retained_resume();
}

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartupPublication {
    Pending = 0,
    Ready = 1,
    RequestRefused = 2,
    Expired = 3,
    NoticeRefused = 4,
    IncompleteCycle = 5,
    NotFresh = 6,
    WaitRefused = 7,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission { Pending, Ready, Refused }

impl Admission {
    fn from_publication(word: u32) -> Self {
        match word {
            0 => Self::Pending,
            1 => Self::Ready,
            _ => Self::Refused,
        }
    }
}

#[repr(C)]
struct StartupWait {
    outcome: AtomicU32,
    request: AtomicU32,
    deadline_low: AtomicU32,
    deadline_high: AtomicU32,
}

#[no_mangle]
static XM1_LOADING_STARTUP_PLAIN: StartupWait = StartupWait {
    outcome: AtomicU32::new(StartupPublication::Pending as u32),
    request: AtomicU32::new(0),
    deadline_low: AtomicU32::new(0),
    deadline_high: AtomicU32::new(0),
};

fn startup_publish(outcome: StartupPublication) -> Admission {
    let state = &XM1_LOADING_STARTUP_PLAIN;
    let word = match state.outcome.compare_exchange(
        StartupPublication::Pending as u32, outcome as u32, Ordering::AcqRel, Ordering::Acquire,
    ) {
        Ok(_) => outcome as u32,
        Err(previous) => previous,
    };
    Admission::from_publication(word)
}

fn park_startup() -> ! {
    loop { unsafe { xm1_loading_sleep(); } }
}

struct StartupTaskQueue<'k>(TaskContext<'k, SlotTable>);

impl PostQueue for StartupTaskQueue<'_> {
    fn submit(&self, queue: u32, operation: u16, payload: &mut QueuePayload) -> Result<(), ProtocolError> {
        status(xm1_loading_post_task59(&self.0, queue, operation, payload))
    }
}

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_loading_post_task59(task: &TaskContext<'_, SlotTable>, queue: u32, operation: u16, payload: &QueuePayload) -> i32 {
    let Some(queue) = u8::try_from(queue).ok().and_then(QueueId::new) else {
        return Error::InvalidId.status().0;
    };
    let header = Header { operation, sender: task.id().get(), destination: queue.get() };
    match MessageQueue::stock(queue).post(task, header, payload) {
        Ok(()) => 0,
        Err(PostError::TooLong) => -60,
        Err(PostError::NoBlock) => -62,
        Err(PostError::Kernel(error)) => error.status().0,
    }
}

#[no_mangle]
#[inline(never)]
fn xm1_loading_take_task60(
    queue: MessageQueue, task: &TaskContext<'_, SlotTable>,
) -> Result<(CommandKind, QueuePayload), ProtocolError> {
    let message = queue.receive(task, Timeout::Forever).map_err(|error| ProtocolError::Kernel(error.status().0))?;
    let result = CommandKind::from_operation(message.header().operation).ok_or(ProtocolError::InvalidCommand)
        .and_then(|kind| QueuePayload::try_from(message.payload()).map(|payload| (kind, payload))
            .map_err(|_| ProtocolError::EnvelopeSize));
    drop(message);
    store(PUBLIC_BUSY, 1);
    result
}

pub(super) fn run_task60() -> ! {
    const QUEUE: QueueId = QueueId::new(QUEUE_ID as u8).unwrap();
    let kernel = Kernel::new(SlotTable);
    let Context::Task(task) = kernel.context() else { park_startup(); };
    if task.id().get() != QUEUE.get() { park_startup(); }
    for index in 0..COMMAND_COUNT {
        let word = load(COMPLETION_SEMAPHORES + index as u32 * 4);
        if word == 0 { continue; }
        let Some(id) = u8::try_from(word).ok().and_then(SemaphoreId::new) else { park_startup(); };
        // Task60 proceeds after a returned wait error.
        let _ = Semaphore::stock(id).wait(&task, Timeout::Forever);
    }
    store(PUBLIC_BUSY, 0);
    store(PUBLIC_LOADER_TASK, u32::from(task.id().get()));
    loop {
        if let Ok((kind, payload)) = xm1_loading_take_task60(MessageQueue::stock(QUEUE), &task) {
            let _ = dispatch_received(kind, &payload);
        }
    }
}

fn startup_issue() -> Result<(RequestId, Deadline), ProtocolError> {
    if !ready() { return Err(ProtocolError::NotConfigured); }
    let kind = CommandKind::Plain;
    if latched(kind) || published_id(kind).is_some() || XM1_LOADING_STARTUP_PLAIN.request.load(Ordering::Acquire) != 0 {
        return Err(ProtocolError::Outstanding);
    }
    let deadline = timeout::deadline_after(clock().now(), timeout::STARTUP_CLASS_HANG_BOUND)
        .ok_or(ProtocolError::NonFiniteDeadline)?;
    let load_deadline = legacy_deadline()?;
    let kernel = Kernel::new(SlotTable);
    let Context::Task(task) = kernel.context() else { return Err(ProtocolError::Kernel(Error::Context.status().0)); };
    if task.id().get() != 59 { return Err(ProtocolError::Kernel(Error::Context.status().0)); }
    let _guard = SenderGuard::acquire().map_err(ProtocolError::Kernel)?;
    let sender = sender_mut().ok_or(ProtocolError::NotConfigured)?;
    let mut port = NativeKernel(StartupTaskQueue(task));
    let request = sender.send(kind, load_deadline, Callback::None, CallbackArgument(0), &mut NativeClock, &mut port)?;
    Ok((request.id, deadline))
}

#[no_mangle]
pub extern "C" fn xm1_loading_startup_plain_issue() -> i32 {
    let Ok((request, deadline)) = startup_issue() else {
        startup_publish(StartupPublication::RequestRefused);
        park_startup();
    };
    let state = &XM1_LOADING_STARTUP_PLAIN;
    let counts = deadline.instant().count();
    state.deadline_low.store(counts as u32, Ordering::Relaxed);
    state.deadline_high.store((counts >> 32) as u32, Ordering::Relaxed);
    state.request.store(request.word(), Ordering::Release);
    0
}

fn startup_decision() -> Admission {
    let state = &XM1_LOADING_STARTUP_PLAIN;
    let outcome = Admission::from_publication(state.outcome.load(Ordering::Acquire));
    if outcome != Admission::Pending { return outcome; }
    let Some(request) = RequestId::new(state.request.load(Ordering::Acquire)) else { return outcome; };
    let low = state.deadline_low.load(Ordering::Relaxed);
    let high = state.deadline_high.load(Ordering::Relaxed);
    let expired = || clock().now().count() >= (u64::from(high) << 32 | u64::from(low));
    if expired() { return startup_publish(StartupPublication::Expired); }
    let cycle = XM1_LOADING_PLAIN_FINAL_CYCLE.load(Ordering::Acquire);
    if cycle != 0 && cycle != (7 << 24 | PLAIN_FLASH_BYTES) {
        return startup_publish(StartupPublication::IncompleteCycle);
    }
    let notice = final_notice_status();
    if notice.is_some_and(|status| status != 0) { return startup_publish(StartupPublication::NoticeRefused); }
    let kind = CommandKind::Plain;
    if Some(request) != published_id(kind) { return outcome; }
    // This request is the sole writer of the plain completion slot on the admitted route.
    if !matches!(unsafe { &*completion_slot(kind) }, crate::CompletionOutcome::Loaded(_)) {
        return startup_publish(StartupPublication::NotFresh);
    }
    if cycle == 0 || notice.is_none() { return outcome; }
    startup_publish(if expired() { StartupPublication::Expired } else { StartupPublication::Ready })
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_startup_plain_receive(channel: u32, output: *mut (), stock_timeout: u32) -> i32 {
    loop {
        let outcome = startup_decision();
        let pending = outcome == Admission::Pending;
        if outcome == Admission::Refused { park_startup(); }
        let armed = pending && XM1_LOADING_STARTUP_PLAIN.request.load(Ordering::Acquire) != 0;
        let timeout = if armed { timeout::POLL_KERNEL_UNITS } else { stock_timeout };
        match unsafe { xm1_loading_receive_message(channel, output.cast(), timeout) } {
            -50 if armed => continue,
            0 => {
                if startup_decision() != Admission::Refused { return 0; }
                park_startup();
            }
            _ => {
                startup_publish(StartupPublication::WaitRefused);
                park_startup();
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_startup_plain_resume() {
    loop {
        match startup_decision() {
            Admission::Ready => {
                unsafe { xm1_loading_retained_resume(); }
                return;
            }
            Admission::Pending if XM1_LOADING_STARTUP_PLAIN.request.load(Ordering::Acquire) != 0 => {
                if unsafe { xm1_loading_delay(timeout::POLL_KERNEL_UNITS) } == 0 { continue; }
                startup_publish(StartupPublication::WaitRefused);
                park_startup();
            }
            _ => park_startup(),
        }
    }
}
