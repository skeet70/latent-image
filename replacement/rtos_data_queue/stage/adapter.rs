//! Data-queue A32 stage adapter: the eleven stock entries over the owned queue core.
#![cfg_attr(not(test), no_std)]

#[path = "../src/lib.rs"]
mod data_queue;

#[cfg(feature = "k2")]
#[path = "queue_progress.rs"]
mod queue_progress;

use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};
use data_queue::*;
use data_queue::admission::{admit_precheck, Entry, Facts, Params, Records, Service};
use data_queue::create::{create_data_queue, DataQueueCreate, QueueAttributes};
#[cfg(not(feature = "no-delete"))]
use data_queue::create::delete_data_queue;
use data_queue::env::{
    retry_masked, Attempt, Deadline, DispatchTarget, Env, QueueOrder, SavedInterrupts, SavedMask,
    Selection, Tick, TimeoutCallback, TimerEntryAddress,
};
use data_queue::id::{own_data_queue_slot, resolve_data_queue, DataQueueId, EncodedId, EntryDomain};
use data_queue::layout::{
    DataQueueConfig, Domain, DomainId, GuestAddress, KernelContext, LockRecord, Task,
};
use data_queue::ops::{
    force_send, receive, resume_receive, resume_send, send, send_poll, send_timeout, ReceiveBlocking,
    ReceiveResume, SendBlocking, SendResume,
};
use data_queue::ring::{Capacity, OutWord, Payload, RingBase};
use data_queue::status::ObjectStatus;
use data_queue::timeout::Timeout;

#[cfg(feature = "domain-a")]
const ENTRY: Domain = Domain::A;
#[cfg(feature = "domain-b")]
const ENTRY: Domain = Domain::B;

#[cfg(all(target_arch = "arm", not(test), not(feature = "component")))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[derive(Clone, Copy)]
#[repr(transparent)]
struct Reschedule(pub u32);

#[derive(Clone, Copy)]
#[repr(transparent)]
struct RecordId(pub u32);

#[repr(transparent)]
struct ServiceOperand(u32);

#[repr(transparent)]
struct TimeoutWord(i32);

impl TimeoutWord {
    const FOREVER: Self = Self(-1);
}

#[derive(Clone, Copy)]
enum SendInvocation {
    Plain,
    Timed(Timeout),
}

#[repr(u32)]
enum Notified {
    Remote = 0,
    Local = 1,
}

extern "C" {
    fn xm1_rtos_scheduler_acquire(lock: LockRecord) -> u32;
    fn xm1_rtos_scheduler_release(lock: LockRecord) -> LockRecord;
    fn xm1_rtos_scheduler_insert(record: KernelContext, task: Task) -> Reschedule;
    fn xm1_rtos_scheduler_remove(record: KernelContext, task: Task) -> Reschedule;
    fn xm1_rtos_scheduler_reset(task: Task) -> Task;
    fn xm1_rtos_scheduler_prepare(record: KernelContext, task: Task) -> Reschedule;
    fn xm1_rtos_scheduler_notify(id: RecordId) -> Notified;
    fn xm1_rtos_scheduler_save(code: i32);
    fn xm1_rtos_data_queue_stock_insert_timer(
        record: KernelContext,
        entry: GuestAddress,
        expiry: u32,
    );
    fn xm1_rtos_data_queue_stock_remove_timer(record: KernelContext, entry: GuestAddress);
}

/// Stock's CPSR mask pairs: each mask returns the old I/F bits it set, each restore puts back only those.
#[cfg(feature = "k2")]
extern "C" {
    fn xm1_rtos_data_queue_stock_mask_if() -> u32;
    fn xm1_rtos_data_queue_stock_restore_if(saved: u32);
    fn xm1_rtos_data_queue_stock_mask_i() -> u32;
    fn xm1_rtos_data_queue_stock_restore_i(saved: u32);
}

struct Cpu;

#[inline(always)]
fn load(address: GuestAddress) -> u32 {
    unsafe { read_volatile(address.0 as *const u32) }
}

#[inline(always)]
fn store(address: GuestAddress, value: u32) {
    unsafe { write_volatile(address.0 as *mut u32, value) }
}

#[inline(always)]
fn load_byte(address: GuestAddress) -> u8 {
    unsafe { read_volatile(address.0 as *const u8) }
}

#[inline(always)]
fn store_byte(address: GuestAddress, value: u8) {
    unsafe { write_volatile(address.0 as *mut u8, value) }
}

impl Env for Cpu {
    fn load_word(&self, at: GuestAddress) -> u32 {
        load(at)
    }

    fn store_word(&self, at: GuestAddress, value: u32) {
        store(at, value)
    }

    fn load_byte(&self, at: GuestAddress) -> u8 {
        load_byte(at)
    }

    fn store_byte(&self, at: GuestAddress, value: u8) {
        store_byte(at, value)
    }

    fn dmb(&self) {
        unsafe { asm!("dmb sy", options(nostack, preserves_flags)) };
    }

    fn dsb(&self) {
        unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
    }

    #[cfg(not(feature = "k2"))]
    fn mask_if(&self) -> SavedInterrupts {
        let saved: u32;
        unsafe {
            asm!("mrs {saved}, cpsr", "cpsid if", saved = out(reg) saved, options(nostack))
        };
        SavedInterrupts(saved)
    }

    #[cfg(not(feature = "k2"))]
    fn restore_if(&self, saved: SavedInterrupts) {
        unsafe { asm!("msr cpsr_fc, {saved}", saved = in(reg) saved.0, options(nostack)) };
    }

    #[cfg(not(feature = "k2"))]
    fn mask_i(&self) -> SavedMask {
        let saved: u32;
        unsafe {
            asm!("mrs {saved}, cpsr", "cpsid i", saved = out(reg) saved, options(nostack))
        };
        SavedMask(saved)
    }

    #[cfg(not(feature = "k2"))]
    fn restore_i(&self, saved: SavedMask) {
        unsafe { asm!("msr cpsr_fc, {saved}", saved = in(reg) saved.0, options(nostack)) };
    }

    #[cfg(feature = "k2")]
    #[inline(always)]
    fn mask_if(&self) -> SavedInterrupts {
        SavedInterrupts(unsafe { xm1_rtos_data_queue_stock_mask_if() })
    }

    #[cfg(feature = "k2")]
    #[inline(always)]
    fn restore_if(&self, saved: SavedInterrupts) {
        unsafe { xm1_rtos_data_queue_stock_restore_if(saved.0) };
    }

    #[cfg(feature = "k2")]
    #[inline(always)]
    fn mask_i(&self) -> SavedMask {
        SavedMask(unsafe { xm1_rtos_data_queue_stock_mask_i() })
    }

    #[cfg(feature = "k2")]
    #[inline(always)]
    fn restore_i(&self, saved: SavedMask) {
        unsafe { xm1_rtos_data_queue_stock_restore_i(saved.0) };
    }

    #[inline(always)]
    fn with_object_lock_after<R>(
        &self,
        lock: LockRecord,
        body: impl FnOnce() -> R,
        after: impl FnOnce(&R),
    ) -> R {
        let saved = self.mask_i();
        unsafe { xm1_rtos_scheduler_acquire(lock) };
        let result = body();
        unsafe { xm1_rtos_scheduler_release(lock) };
        after(&result);
        self.restore_i(saved);
        result
    }

    #[inline(always)]
    fn with_object_lock<R>(&self, lock: LockRecord, body: impl FnOnce() -> R) -> R {
        self.with_object_lock_after(lock, body, |_| {})
    }

    #[inline(always)]
    fn with_scheduler_lock<R>(&self, owner: Domain, body: impl FnOnce() -> R) -> R {
        let saved = self.mask_i();
        let lock = ENTRY.words().context(owner).scheduler_lock();
        unsafe { xm1_rtos_scheduler_acquire(lock) };
        let result = body();
        unsafe { xm1_rtos_scheduler_release(lock) };
        self.restore_i(saved);
        result
    }

    fn context(&self, owner: Domain) -> KernelContext {
        ENTRY.words().context(owner)
    }

    fn current(&self, entry: Domain) -> Task {
        Task(GuestAddress(load(entry.words().running)))
    }

    fn remove_ready(&self, owner: KernelContext, task: Task) {
        unsafe { xm1_rtos_scheduler_remove(owner, task) };
    }

    #[inline(never)]
    fn queue_wait(&self, _owner: KernelContext, task: Task, queue: data_queue::layout::WaitQueue, order: QueueOrder) {
        let head = queue.0;
        let (mut at, mut next) = (GuestAddress(load(queue.prev())), head);
        if order == QueueOrder::Priority {
            at = head;
            next = GuestAddress(load(head));
            let candidate = load_byte(task.priority());
            while next.0 != head.0 {
                let existing = Task(next);
                if load_byte(existing.priority()) > candidate {
                    break;
                }
                at = next;
                next = GuestAddress(load(existing.next()));
            }
        }
        store(task.next(), next.0);
        store(task.prev(), at.0);
        store(GuestAddress(at.0), task.0 .0);
        store(GuestAddress(next.0).offset(0x04), task.0 .0);
    }

    fn arm_timer(&self, owner: KernelContext, entry: TimerEntryAddress, deadline: Deadline) {
        unsafe { xm1_rtos_data_queue_stock_insert_timer(owner, entry.0, deadline.0) };
    }

    fn tick(&self, owner: KernelContext) -> Tick {
        Tick(load(GuestAddress(load(owner.tick_now()))))
    }

    fn timeout_callback(&self) -> TimeoutCallback {
        TimeoutCallback(match ENTRY {
            Domain::A => 0x44318,
            Domain::B => 0xd42d8,
        })
    }

    fn reset_task(&self, task: Task) {
        unsafe { xm1_rtos_scheduler_reset(task) };
    }

    fn prepare(&self, owner: KernelContext, task: Task) -> Selection {
        match unsafe { xm1_rtos_scheduler_prepare(owner, task) } {
            Reschedule(0) => Selection::Unchanged,
            _ => Selection::Changed,
        }
    }

    fn insert(&self, owner: KernelContext, task: Task) -> Selection {
        match unsafe { xm1_rtos_scheduler_insert(owner, task) } {
            Reschedule(0) => Selection::Unchanged,
            _ => Selection::Changed,
        }
    }

    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress) {
        unsafe { xm1_rtos_data_queue_stock_remove_timer(owner, entry) };
    }

    fn waiter_domain(&self, task: Task) -> Domain {
        match DomainId::from_word(load(task.domain())) {
            Some(DomainId::A) => Domain::A,
            Some(DomainId::B) => Domain::B,
            #[cfg(not(feature = "k2"))]
            _ => panic!("waiting task has no domain tag"),
            #[cfg(feature = "k2")]
            _ => loop {},
        }
    }

    fn record_id(&self, owner: KernelContext) -> u32 {
        load(owner.id())
    }

    fn notify(&self, id: u32) -> DispatchTarget {
        match unsafe { xm1_rtos_scheduler_notify(RecordId(id)) } {
            Notified::Local => DispatchTarget::Local,
            Notified::Remote => DispatchTarget::Remote,
        }
    }

    fn dispatch(&self, code: i32) {
        unsafe { xm1_rtos_scheduler_save(code) };
    }

    fn request_delayed_dispatch(&self) {
        store(ENTRY.words().reschedule, 1);
    }

    #[cfg(feature = "k2")]
    fn note_depth(&self, id: DataQueueId, count: u32) {
        queue_progress::raise(block(id), id.slot.get(), count);
    }

    #[cfg(feature = "k2")]
    fn note_full(&self, id: DataQueueId) {
        use xm1_trace_wire::queue_progress as page;
        let slot = id.slot.get();
        if queue_progress::count(block(id), page::CHANNELS + 4 * (slot - 1), page::DROP_SHIFT, 0xffff, page::DROPS, slot) {
            queue_progress::first_drop(block(id), slot);
        }
    }

    #[cfg(feature = "queue-full-control")]
    fn control_full(&self, id: DataQueueId) -> bool {
        id.domain == Domain::A
            && id.slot.get() == CONTROL_CHANNEL
            && queue_progress::control(block(id)) >= CONTROL_ACCEPTED
    }
}

#[cfg(feature = "k2")]
#[inline(always)]
fn block(id: DataQueueId) -> queue_progress::Block {
    queue_progress::Block(id.domain.id().word() - 1)
}

/// The queue-full control's channel: Task 59's, domain A.
#[cfg(feature = "queue-full-control")]
const CONTROL_CHANNEL: u32 = 0x3b;
/// Poll sends to `CONTROL_CHANNEL` accepted before every later one is refused as full.
#[cfg(feature = "queue-full-control")]
const CONTROL_ACCEPTED: u32 = 4;

#[inline(always)]
fn entry() -> Entry {
    let cpsr: u32;
    unsafe { asm!("mrs {cpsr}, cpsr", cpsr = out(reg) cpsr, options(nostack)) };
    Entry {
        handler_context: load(ENTRY.words().handler_context),
        irq_masked: cpsr & 0x80 != 0,
        dispatch_enabled: load(ENTRY.words().dispatch_enabled),
    }
}

#[inline(always)]
fn count() -> u32 {
    load(ENTRY.words().context(ENTRY).data_queue_count())
}

#[inline(always)]
fn facts(config: DataQueueConfig) -> Facts {
    Facts {
        exists: load(config.exists()) != 0,
        attributes: load(config.attributes()),
        capacity: load(config.capacity()),
    }
}

#[cfg_attr(not(feature = "compact"), inline(always))]
fn service(service: Service, id: EncodedId, timeout: TimeoutWord, operand: ServiceOperand) -> i32 {
    let timeout = match service {
        Service::SendTimeout | Service::ReceiveTimeout => Some(timeout.0),
        _ => None,
    };
    let cpu = Cpu;
    let entry = entry();
    let records = Records {
        data_queues: count(),
    };
    let resolved = match admit_precheck(
        service,
        ENTRY,
        entry,
        id,
        records,
        Params { timeout },
    ) {
        Ok(prechecked) => prechecked,
        Err(status) => return status.code(),
    };
    let object = resolved.object();
    let config = object.domain.words().data_queue_config(object.slot);
    let admitted = match resolved.finish(facts(config)) {
        Ok(admitted) => admitted,
        Err(status) => return status.code(),
    };
    let payload = Payload(operand.0);
    let out = OutWord(GuestAddress(operand.0));
    let blocking = matches!(
        service,
        Service::Send | Service::SendTimeout | Service::Receive | Service::ReceiveTimeout
    );
    let mut attempt = || -> Result<Attempt<i32>, ObjectStatus> {
        match service {
            Service::Send => attempt_send(&cpu, admitted.object, payload, SendInvocation::Plain),
            Service::SendPoll => attempt_send_poll(&cpu, admitted.object, payload, false),
            Service::SendPollHandler => attempt_send_poll(&cpu, admitted.object, payload, true),
            Service::SendTimeout => attempt_send(&cpu, admitted.object, payload, SendInvocation::Timed(admitted.timeout)),
            Service::ForceSend => attempt_force_send(&cpu, admitted.object, payload, false),
            Service::ForceSendHandler => attempt_force_send(&cpu, admitted.object, payload, true),
            Service::Receive => attempt_receive(&cpu, admitted.object, out, admitted.timeout),
            Service::ReceivePoll => attempt_receive_poll(&cpu, admitted.object, out),
            Service::ReceiveTimeout => attempt_receive_timeout(&cpu, admitted.object, out, admitted.timeout),
        }
    };
    let result = if blocking {
        retry_masked(&cpu, &mut attempt)
    } else {
        attempt().map(|attempt| match attempt {
            Attempt::Done(code) => code,
            Attempt::Retry => -49,
        })
    };
    match result {
        Ok(code) => code,
        Err(status) => status.code(),
    }
}


#[inline(never)]
fn attempt_send(cpu: &Cpu, object: DataQueueId, payload: Payload, invocation: SendInvocation) -> Result<Attempt<i32>, ObjectStatus> {
    let result = match invocation {
        SendInvocation::Plain => send(cpu, EntryDomain::new(ENTRY), object, payload),
        SendInvocation::Timed(timeout) => send_timeout(cpu, EntryDomain::new(ENTRY), object, payload, timeout),
    };
    match result {
        Ok(SendBlocking::Ready(outcome)) => Ok(Attempt::Done(outcome.code())),
        Ok(SendBlocking::Pending(pending)) => {
            cpu.dispatch(match invocation {
                SendInvocation::Plain => -53,
                SendInvocation::Timed(_) => -55,
            });
            Ok(Attempt::Done(match resume_send(cpu, pending) {
                SendResume::Completed(outcome) => outcome.code(),
                SendResume::Pending(_) | SendResume::Corrupt(_) => -49,
            }))
        }
        Ok(SendBlocking::Retry) => Ok(Attempt::Retry),
        Err(status) => Err(status),
    }
}

#[inline(never)]
fn attempt_send_poll(cpu: &Cpu, object: DataQueueId, payload: Payload, handler: bool) -> Result<Attempt<i32>, ObjectStatus> {
    match send_poll(cpu, object, payload, handler) {
        Ok(outcome) => Ok(Attempt::Done(outcome.code())),
        Err(status) => Err(status),
    }
}


#[inline(never)]
fn attempt_force_send(cpu: &Cpu, object: DataQueueId, payload: Payload, handler: bool) -> Result<Attempt<i32>, ObjectStatus> {
    match force_send(cpu, object, payload, handler) {
        Ok(()) => Ok(Attempt::Done(0)),
        Err(status) => Err(status),
    }
}

#[inline(never)]
fn attempt_receive(cpu: &Cpu, object: DataQueueId, out: OutWord, timeout: Timeout) -> Result<Attempt<i32>, ObjectStatus> {
    match receive(cpu, EntryDomain::new(ENTRY), object, out, timeout) {
        Ok(ReceiveBlocking::Ready(outcome)) => Ok(Attempt::Done(outcome.code())),
        Ok(ReceiveBlocking::Pending(pending)) => {
            cpu.dispatch(-57);
            Ok(Attempt::Done(match resume_receive(cpu, pending) {
                ReceiveResume::Completed(outcome) => outcome.code(),
                ReceiveResume::Pending(_) | ReceiveResume::Corrupt(_) => -49,
            }))
        }
        Ok(ReceiveBlocking::Retry) => Ok(Attempt::Retry),
        Err(status) => Err(status),
    }
}

#[inline(never)]
fn attempt_receive_poll(cpu: &Cpu, object: DataQueueId, out: OutWord) -> Result<Attempt<i32>, ObjectStatus> {
    match receive(cpu, EntryDomain::new(ENTRY), object, out, Timeout::Poll) {
        Ok(ReceiveBlocking::Ready(outcome)) => Ok(Attempt::Done(outcome.code())),
        Ok(ReceiveBlocking::Pending(_)) => Ok(Attempt::Done(-50)),
        Ok(ReceiveBlocking::Retry) => Ok(Attempt::Done(-50)),
        Err(status) => Err(status),
    }
}

#[inline(never)]
fn attempt_receive_timeout(cpu: &Cpu, object: DataQueueId, out: OutWord, timeout: Timeout) -> Result<Attempt<i32>, ObjectStatus> {
    match receive(cpu, EntryDomain::new(ENTRY), object, out, timeout) {
        Ok(ReceiveBlocking::Ready(outcome)) => Ok(Attempt::Done(outcome.code())),
        Ok(ReceiveBlocking::Pending(pending)) => {
            cpu.dispatch(-59);
            Ok(Attempt::Done(match resume_receive(cpu, pending) {
                ReceiveResume::Completed(outcome) => outcome.code(),
                ReceiveResume::Pending(_) | ReceiveResume::Corrupt(_) => -49,
            }))
        }
        Ok(ReceiveBlocking::Retry) => Ok(Attempt::Retry),
        Err(status) => Err(status),
    }
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.dq_body_create"]
pub extern "C" fn xm1_rtos_data_queue_create_body(id: i32, packet: u32) -> i32 {
    let cpu = Cpu;
    let slot = match own_data_queue_slot(EncodedId(id), count()) {
        Ok(slot) => slot,
        Err(status) => return status.code(),
    };
    let config = ENTRY.words().data_queue_config(slot);
    if load(config.exists()) != 0 {
        return ObjectStatus::AlreadyExists.code();
    }
    let create = DataQueueCreate {
        attributes: QueueAttributes(load(GuestAddress(packet))),
        capacity: Capacity(load(GuestAddress(packet + 4))),
        ring: RingBase(GuestAddress(load(GuestAddress(packet + 8)))),
    };
    match create_data_queue(&cpu, DataQueueId { domain: ENTRY, slot }, create) {
        Ok(_) => 0,
        Err(status) => status.code(),
    }
}

#[cfg(not(feature = "no-delete"))]
#[no_mangle]
#[inline(never)]
#[link_section = ".text.dq_body_delete"]
pub extern "C" fn xm1_rtos_data_queue_delete_body(id: i32) -> i32 {
    let cpu = Cpu;
    let slot = match own_data_queue_slot(EncodedId(id), count()) {
        Ok(slot) => slot,
        Err(status) => return status.code(),
    };
    let caller = if entry().handler_context == 0 {
        HandlerContext::Task
    } else {
        HandlerContext::Handler
    };
    match delete_data_queue(&cpu, DataQueueId { domain: ENTRY, slot }, caller) {
        Ok(()) => 0,
        Err(status) => status.code(),
    }
}

macro_rules! entry {
    ($section:literal, $name:literal, $body:literal) => {
        global_asm!(concat!(
            ".pushsection .text.", $section, ", \"ax\", %progbits\n",
            ".arm\n",
            ".global xm1_rtos_data_queue_", $name, "\n",
            ".type xm1_rtos_data_queue_", $name, ", %function\n",
            "xm1_rtos_data_queue_", $name, ":\n",
            "b xm1_rtos_data_queue_", $body, "_body\n",
            ".size xm1_rtos_data_queue_", $name, ", . - xm1_rtos_data_queue_", $name, "\n",
            ".popsection\n",
        ));
    };
}

entry!("dq_create", "create", "create");
#[cfg(not(feature = "no-delete"))]
entry!("dq_delete", "delete", "delete");
#[cfg(not(feature = "compact"))]
entry!("dq_send_poll", "send_poll", "send_poll");
#[cfg(not(feature = "compact"))]
entry!("dq_receive_timeout", "receive_timeout", "receive_timeout");
#[cfg(not(feature = "compact"))]
entry!("dq_send", "send", "send");
#[cfg(not(feature = "compact"))]
entry!("dq_send_poll_handler", "send_poll_handler", "send_poll_handler");
#[cfg(not(feature = "compact"))]
entry!("dq_send_timeout", "send_timeout", "send_timeout");
#[cfg(not(feature = "compact"))]
entry!("dq_force_send", "force_send", "force_send");
#[cfg(not(feature = "compact"))]
entry!("dq_force_send_handler", "force_send_handler", "force_send_handler");
#[cfg(not(feature = "compact"))]
entry!("dq_receive", "receive", "receive");
#[cfg(not(feature = "compact"))]
entry!("dq_receive_poll", "receive_poll", "receive_poll");

/// Each shared entry passes its `Service` discriminant in r3 and branches to one body, leaving the
/// caller's id, operand and timeout in r0..r2.
#[cfg(feature = "compact")]
macro_rules! service_entry {
    ($section:literal, $name:literal, $code:literal) => {
        global_asm!(concat!(
            ".pushsection .text.", $section, ", \"ax\", %progbits\n",
            ".arm\n",
            ".global xm1_rtos_data_queue_", $name, "\n",
            ".type xm1_rtos_data_queue_", $name, ", %function\n",
            "xm1_rtos_data_queue_", $name, ":\n",
            "mov r3, #", $code, "\n",
            "b xm1_rtos_data_queue_service\n",
            ".size xm1_rtos_data_queue_", $name, ", . - xm1_rtos_data_queue_", $name, "\n",
            ".popsection\n",
        ));
    };
}

#[cfg(feature = "compact")]
service_entry!("dq_send_poll", "send_poll", "1");
#[cfg(feature = "compact")]
service_entry!("dq_receive_timeout", "receive_timeout", "8");
#[cfg(feature = "compact")]
service_entry!("dq_send", "send", "0");
#[cfg(feature = "compact")]
service_entry!("dq_send_poll_handler", "send_poll_handler", "2");
#[cfg(feature = "compact")]
service_entry!("dq_send_timeout", "send_timeout", "3");
#[cfg(feature = "compact")]
service_entry!("dq_force_send", "force_send", "4");
#[cfg(feature = "compact")]
service_entry!("dq_force_send_handler", "force_send_handler", "5");
#[cfg(feature = "compact")]
service_entry!("dq_receive", "receive", "6");
#[cfg(feature = "compact")]
service_entry!("dq_receive_poll", "receive_poll", "7");

#[cfg(feature = "compact")]
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_service(id: i32, operand: u32, timeout: i32, code: u32) -> i32 {
    let selected = match code {
        0 => Service::Send,
        1 => Service::SendPoll,
        2 => Service::SendPollHandler,
        3 => Service::SendTimeout,
        4 => Service::ForceSend,
        5 => Service::ForceSendHandler,
        6 => Service::Receive,
        7 => Service::ReceivePoll,
        _ => Service::ReceiveTimeout,
    };
    service(selected, EncodedId(id), TimeoutWord(timeout), ServiceOperand(operand))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_send_body(id: i32, data: u32) -> i32 {
    service(Service::Send, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(data))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_send_poll_body(id: i32, data: u32) -> i32 {
    service(Service::SendPoll, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(data))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_send_poll_handler_body(id: i32, data: u32) -> i32 {
    service(Service::SendPollHandler, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(data))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_send_timeout_body(id: i32, data: u32, timeout: i32) -> i32 {
    service(Service::SendTimeout, EncodedId(id), TimeoutWord(timeout), ServiceOperand(data))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_force_send_body(id: i32, data: u32) -> i32 {
    service(Service::ForceSend, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(data))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_force_send_handler_body(id: i32, data: u32) -> i32 {
    service(Service::ForceSendHandler, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(data))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_receive_body(id: i32, out: u32) -> i32 {
    service(Service::Receive, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(out))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_receive_poll_body(id: i32, out: u32) -> i32 {
    service(Service::ReceivePoll, EncodedId(id), TimeoutWord::FOREVER, ServiceOperand(out))
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_data_queue_receive_timeout_body(id: i32, out: u32, timeout: i32) -> i32 {
    service(Service::ReceiveTimeout, EncodedId(id), TimeoutWord(timeout), ServiceOperand(out))
}
