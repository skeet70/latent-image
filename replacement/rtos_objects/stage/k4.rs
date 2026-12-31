//! K4: the entry domain's event-flag entries, each one flat body over the stock S1 locks, notify, dispatcher and wait
//! helpers, with the K4 counters.
#![no_std]

#[path = "../src/lib.rs"]
mod objects;

// The object modules name each other through the crate root.
#[allow(unused_imports)]
use objects::{admission, block, create, id, layout, locked, matching, message, order, status, teardown, timeout, wait, wake};

#[path = "flag_progress.rs"]
mod flag_progress;

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use flag_progress::{self as progress, Block};
use objects::admission::{admit_flag, Entry, Facts, FlagService, Object, Params, Records, Request};
use objects::create::{create_flag, FlagAttributes, FlagCreate, Machine, SavedInterrupts};
use objects::id::{own_flag_slot, EncodedId, EntryDomain, FlagId};
use objects::layout::*;
use objects::locked::{check_control, clear_flag, poll_flag, ObjectGuard, ObjectLock, OutWord};
use objects::matching::{KeepMask, MatchMode, Pattern, WantedMask};
use objects::status::{ObjectStatus, WaitOutcome};
use objects::teardown::{delete_flag, DispatchDecision};
use objects::timeout::Timeout;
use objects::wake::{set_flag, set_flag_handler, DispatchTarget, Release, SchedulerGuard, Selection, Wake, WakeMode};
use xm1_trace_wire::flag_progress as page;

#[cfg(all(target_arch = "arm", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[cfg(feature = "domain-a")]
const ENTRY: Domain = Domain::A;
#[cfg(feature = "domain-b")]
const ENTRY: Domain = Domain::B;

// The entry domain's stock bodies, bound in `k4-a-seams.ld` and `k4-b-seams.ld`. The I+F mask returns the old I and F bits; the restore puts
// back the bits it is given.
extern "C" {
    fn xm1_flag_stock_acquire(lock: LockRecord) -> u32;
    fn xm1_flag_stock_release(lock: LockRecord) -> LockRecord;
    fn xm1_flag_stock_notify(id: u32) -> u32;
    fn xm1_flag_stock_dispatch(code: i32);
    fn xm1_flag_stock_mask() -> u32;
    fn xm1_flag_stock_restore(saved: u32);
    fn xm1_flag_stock_reset(task: Task) -> Task;
    fn xm1_flag_stock_prepare(owner: KernelContext, task: Task) -> u32;
    fn xm1_flag_stock_insert(owner: KernelContext, task: Task) -> u32;
    fn xm1_flag_stock_remove_timer(owner: KernelContext, entry: GuestAddress);
    fn xm1_flag_stock_wait_release(owner: KernelContext, task: Task) -> u32;
    fn xm1_flag_stock_wait_enqueue(owner: u32, queue: WaitQueue, wait: WaitBlock);
    fn xm1_flag_stock_wait_enqueue_timed(owner: u32, queue: WaitQueue, wait: WaitBlock, timer: GuestAddress, timeout: i32);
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
fn record(domain: Domain) -> KernelContext {
    ENTRY.words().context(domain)
}

impl Machine for Cpu {
    #[inline(always)]
    fn load_word(&self, at: GuestAddress) -> u32 {
        load(at)
    }

    #[inline(always)]
    fn store_word(&self, at: GuestAddress, value: u32) {
        store(at, value)
    }

    #[inline(always)]
    fn load_byte(&self, at: GuestAddress) -> u8 {
        unsafe { read_volatile(at.0 as *const u8) }
    }

    #[inline(always)]
    fn store_byte(&self, at: GuestAddress, value: u8) {
        unsafe { write_volatile(at.0 as *mut u8, value) }
    }

    /// Sets I; the CPSR before it is returned.
    #[inline(always)]
    fn mask_interrupts(&self) -> SavedInterrupts {
        let saved: u32;
        unsafe { asm!("mrs {saved}, cpsr", "cpsid i", saved = out(reg) saved, options(nostack)) };
        SavedInterrupts(saved)
    }

    /// Clears I when `saved` had it clear; F is never changed.
    #[inline(always)]
    fn restore_interrupts(&self, saved: SavedInterrupts) {
        if saved.0 & 0x80 == 0 {
            unsafe { asm!("cpsie i", options(nostack)) };
        }
    }

    #[inline(always)]
    fn dmb(&self) {
        unsafe { asm!("dmb sy", options(nostack, preserves_flags)) };
    }
}

impl ObjectLock for Cpu {
    #[inline(always)]
    fn lock_object(&self, lock: LockRecord) -> ObjectGuard<'_, Self> {
        let saved = self.mask_interrupts();
        unsafe { xm1_flag_stock_acquire(lock) };
        ObjectGuard::new(self, lock, saved)
    }

    #[inline(always)]
    fn release_object(&self, lock: LockRecord) {
        unsafe { xm1_flag_stock_release(lock) };
    }
}

impl Release for Cpu {
    #[inline(always)]
    fn context(&self, domain: Domain) -> KernelContext {
        record(domain)
    }

    #[inline(always)]
    fn reset_task(&self, task: Task) {
        unsafe { xm1_flag_stock_reset(task) };
    }

    #[inline(always)]
    fn prepare(&self, owner: KernelContext, task: Task) -> Selection {
        selection(unsafe { xm1_flag_stock_prepare(owner, task) })
    }

    #[inline(always)]
    fn insert(&self, owner: KernelContext, task: Task) -> Selection {
        selection(unsafe { xm1_flag_stock_insert(owner, task) })
    }

    #[inline(always)]
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress) {
        unsafe { xm1_flag_stock_remove_timer(owner, entry) };
    }

    #[inline(always)]
    fn release(&self, owner: KernelContext, task: Task) -> Selection {
        selection(unsafe { xm1_flag_stock_wait_release(owner, task) })
    }
}

#[inline(always)]
fn selection(word: u32) -> Selection {
    if word == 0 { Selection::Unchanged } else { Selection::Changed }
}

impl Wake for Cpu {
    #[inline(always)]
    fn lock_scheduler(&self, domain: Domain) -> SchedulerGuard<'_, Self> {
        unsafe { xm1_flag_stock_acquire(record(domain).scheduler_lock()) };
        SchedulerGuard::new(self, domain, None)
    }

    #[inline(always)]
    fn release_scheduler(&self, domain: Domain) {
        unsafe { xm1_flag_stock_release(record(domain).scheduler_lock()) };
    }

    #[inline(always)]
    fn waiter_domain(&self, task: Task) -> Domain {
        match DomainId::from_word(load(task.domain())) {
            Some(DomainId::A) => Domain::A,
            Some(DomainId::B) => Domain::B,
            _ => loop {},
        }
    }

    #[inline(always)]
    fn record_id(&self, owner: KernelContext) -> u32 {
        load(owner.id())
    }

    #[inline(always)]
    fn notify(&self, id: u32) -> DispatchTarget {
        if unsafe { xm1_flag_stock_notify(id) } != 0 { DispatchTarget::Local } else { DispatchTarget::Remote }
    }

    #[inline(always)]
    fn dispatch(&self, code: i32) {
        unsafe { xm1_flag_stock_dispatch(code) };
    }

    #[inline(always)]
    fn request_delayed_dispatch(&self) {
        store(ENTRY.words().reschedule, 1);
    }

    #[inline(always)]
    fn note_set(&self, id: FlagId, wake: WakeMode, released: Option<Domain>) {
        let block = block_of(id);
        let handler = wake == WakeMode::Handler;
        let slot = id.slot.get();
        progress::halves(block, page::SETS, handler);
        progress::count(block, slot, 0, page::SETS_SHIFT, 0xffff);
        if let Some(waiter) = released {
            progress::halves(block, page::WAKES, handler);
            if handler {
                progress::count(block, slot, 1, page::HANDLER_WAKE_SHIFT, 0xff);
                if waiter != id.domain {
                    progress::tally(block, page::HANDLER_DOMAIN, slot);
                }
            }
        }
        progress::state(block, slot, load(id.domain.words().flag_control(id.slot).pattern()), released.map(|_| 0));
    }

    #[inline(always)]
    fn note_delete_waiter(&self, id: FlagId) {
        progress::tally(block_of(id), page::DELETES_WITH_WAITER, id.slot.get());
    }

    #[cfg(feature = "lost-set-control")]
    #[inline(always)]
    fn control_drop_set(&self, id: FlagId) -> bool {
        id.domain == Domain::A && id.slot.get() == LOST_FLAG && progress::control(progress::A) >= LOST_KEPT
    }
}

/// The lost-set control's flag, and how many of its sets take effect before every later one is dropped.
#[cfg(feature = "lost-set-control")]
const LOST_FLAG: u32 = page::NAMED_FLAGS[1];
#[cfg(feature = "lost-set-control")]
const LOST_KEPT: u32 = 1;

/// The spurious-timeout control's flag (Task 28's) and its timed wait, counted from 0, that returns -50 unblocked.
#[cfg(feature = "spurious-timeout-control")]
const TIMEOUT_FLAG: u32 = page::NAMED_FLAGS[0];
#[cfg(feature = "spurious-timeout-control")]
const TIMEOUT_AT: u32 = 63;

#[inline(always)]
fn block_of(id: FlagId) -> Block {
    Block(id.domain.id().word() - 1)
}

#[inline(always)]
fn running() -> Task {
    Task(GuestAddress(load(GuestAddress(load(record(ENTRY).running())))))
}

/// The running task's slot, read from its definition as the stock bodies do.
#[inline(always)]
fn running_slot() -> u32 {
    load(TaskDefinition(GuestAddress(load(running().definition()))).slot())
}

struct Tables;

impl Records for Tables {
    #[inline(always)]
    fn flags(&self, domain: Domain) -> u32 {
        load(record(domain).event_flag_count())
    }

    #[inline(always)]
    fn mailboxes(&self, domain: Domain) -> u32 {
        load(record(domain).mailbox_count())
    }
}

impl Facts for Tables {
    #[inline(always)]
    fn exists(&self, object: Object) -> bool {
        match object {
            Object::Flag(id) => load(id.domain.words().flag_config(id.slot).exists()) != 0,
            Object::Mailbox(id) => load(id.domain.words().mailbox_config(id.slot).exists()) != 0,
        }
    }

    #[inline(always)]
    fn attributes(&self, object: Object) -> u32 {
        match object {
            Object::Flag(id) => load(id.domain.words().flag_config(id.slot).attributes()),
            Object::Mailbox(id) => load(id.domain.words().mailbox_config(id.slot).attributes()),
        }
    }

    #[inline(always)]
    fn priority_limit(&self, object: Object) -> u32 {
        match object {
            Object::Mailbox(id) => load(id.domain.words().mailbox_config(id.slot).priority_limit()),
            Object::Flag(_) => 0,
        }
    }

    #[inline(always)]
    fn message_priority(&self, message: Message) -> u32 {
        load(message.priority())
    }
}

#[inline(always)]
fn cpsr_masked() -> bool {
    let cpsr: u32;
    unsafe { asm!("mrs {cpsr}, cpsr", cpsr = out(reg) cpsr, options(nomem, nostack)) };
    cpsr & 0x80 != 0
}

/// Stock admission for `service`: no call runs before the first lock.
#[inline(always)]
fn admitted(service: FlagService, id: i32, params: Params) -> Result<objects::admission::AdmittedFlag, ObjectStatus> {
    let words = ENTRY.words();
    let handler_context = load(words.handler_context);
    let irq_masked = cpsr_masked();
    let refused = if service.handler() { handler_context == 0 } else { handler_context != 0 } || irq_masked;
    let request = Request {
        service: service.service(),
        entry: Entry {
            handler_context,
            irq_masked,
            dispatch_enabled: if service.blocks() && !refused { load(words.dispatch_enabled) } else { 0 },
        },
        entry_domain: EntryDomain::new(ENTRY),
        id: EncodedId(id),
        params,
    };
    admit_flag(&request, service, &Tables, &Tables)
}

/// A wait or poll on `id` was admitted; `blocked` carries the wanted mask when it left the task queued.
/// Called under the object lock.
#[inline(always)]
fn note_wait(id: FlagId, blocked: Option<Pattern>, finite: bool) {
    let block = block_of(id);
    let slot = id.slot.get();
    progress::count(block, slot, 0, 0, 0xffff);
    if finite {
        progress::tally(block, page::FINITE_WAITS, slot);
    }
    if blocked.is_some() {
        progress::tally(block, page::BLOCKED, slot);
        progress::count(block, slot, 1, 0, 0xffff);
    }
    progress::state(block, slot, load(id.domain.words().flag_control(id.slot).pattern()), Some(blocked.map_or(0, |w| w.0)));
}

/// A wait on `id` that blocked returned `code` other than 0; a timed wait's -50 is counted.
#[inline(always)]
fn note_unsatisfied(id: FlagId, code: i32, timed: bool) {
    let cpu = Cpu;
    let _guard = cpu.lock_object(id.domain.words().context(id.domain).object_lock());
    let block = block_of(id);
    let slot = id.slot.get();
    if timed && code == WaitOutcome::<Pattern>::TimedOut.code() {
        progress::tally(block, page::TIMEOUTS, slot);
        progress::count(block, slot, 1, page::TIMEOUT_SHIFT, 0xff);
        progress::last_timeout(block, running_slot(), slot);
    }
    progress::state(block, slot, load(id.domain.words().flag_control(id.slot).pattern()), Some(0));
}

/// Slots `+0x94` and `+0x9c` (`timed`): the stock sequence over the stock enqueue `0x44800` / `0x448e4`.
#[inline(always)]
fn wait(id: FlagId, want: WantedMask, mode: MatchMode, out: OutWord, timeout: Timeout, timed: bool) -> i32 {
    let words = id.domain.words();
    let control = words.flag_control(id.slot);
    let config = words.flag_config(id.slot);
    let lock = words.context(id.domain).object_lock();
    let task = running();
    let slot = match TaskSlot::new(running_slot()) {
        Some(slot) => slot,
        None => return ObjectStatus::Param.code(),
    };
    let wait = ENTRY.words().flag_wait(slot);
    let block = block_of(id);
    loop {
        let mut object = Cpu.lock_object(lock);
        if load(control.queue().next()) != control.0 .0 {
            progress::tally(block, page::SECOND_WAITERS, id.slot.get());
            return ObjectStatus::QueueOverflow.code();
        }
        #[cfg(feature = "spurious-timeout-control")]
        if timed && id.domain == Domain::A && id.slot.get() == TIMEOUT_FLAG && progress::control(progress::A) == TIMEOUT_AT {
            note_wait(id, None, false);
            drop(object);
            note_unsatisfied(id, WaitOutcome::<Pattern>::TimedOut.code(), true);
            return WaitOutcome::<Pattern>::TimedOut.code();
        }
        if check_control(&Cpu, control, config, want.pattern(), mode, out).is_some() {
            note_wait(id, None, matches!(timeout, Timeout::Units(_)));
            return 0;
        }
        let units = match timeout {
            Timeout::Poll => {
                note_wait(id, None, false);
                drop(object);
                note_unsatisfied(id, WaitOutcome::<Pattern>::TimedOut.code(), timed);
                return WaitOutcome::<Pattern>::TimedOut.code();
            }
            Timeout::Forever => -1,
            Timeout::Units(units) => units as i32,
        };
        store(wait.pattern(), want.pattern().0);
        store(wait.mode(), if mode == MatchMode::Any { 1 } else { 0 });
        let mut scheduler = Cpu.lock_scheduler(ENTRY);
        if Cpu.load_byte(task.state()) & TaskState::READY.bits() == 0 {
            scheduler.release();
            drop(scheduler);
            drop(object);
            continue;
        }
        let owner = load(record(id.domain).owner());
        if timed {
            unsafe { xm1_flag_stock_wait_enqueue_timed(owner, control.queue(), wait.base(), ENTRY.words().flag_timer(slot), units) };
        } else {
            unsafe { xm1_flag_stock_wait_enqueue(owner, control.queue(), wait.base()) };
        }
        note_wait(id, Some(want.pattern()), units > 0);
        scheduler.release();
        drop(scheduler);
        object.release();
        Cpu.dispatch(if timed { -47 } else { -45 });
        let code = load(wait.base().result()) as i32;
        if code == 0 {
            store(out.0, load(wait.result()));
        }
        drop(object);
        if code != 0 {
            note_unsatisfied(id, code, timed);
        }
        return code;
    }
}

macro_rules! entry {
    ($section:literal, $name:literal) => {
        core::arch::global_asm!(concat!(
            ".pushsection .text.", $section, ", \"ax\", %progbits\n",
            ".arm\n",
            ".global xm1_rtos_flag_", $name, "\n",
            ".type xm1_rtos_flag_", $name, ", %function\n",
            "xm1_rtos_flag_", $name, ":\n",
            "b xm1_rtos_flag_", $name, "_body\n",
            ".size xm1_rtos_flag_", $name, ", . - xm1_rtos_flag_", $name, "\n",
            ".popsection\n",
        ));
    };
}

entry!("flag_create", "create");
entry!("flag_delete", "delete");
entry!("flag_set", "set");
entry!("flag_iset", "interrupt_set");
entry!("flag_clear", "clear");
entry!("flag_wait", "wait");
entry!("flag_poll", "poll");
entry!("flag_timed_wait", "timed_wait");

/// Slot `+0x80`, inside stock's I+F mask; the slot is range-checked (`object-id-out-of-range`).
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_create_body(id: i32, request: u32) -> i32 {
    let saved = unsafe { xm1_flag_stock_mask() };
    let code = match own_flag_slot(EncodedId(id), load(record(ENTRY).event_flag_count())) {
        Ok(slot) => {
            let create = FlagCreate {
                attributes: FlagAttributes(load(GuestAddress(request))),
                initial: Pattern(load(GuestAddress(request + 4))),
            };
            match create_flag(&Cpu, FlagId { domain: ENTRY, slot }, create) {
                Ok(_) => 0,
                Err(status) => status.code(),
            }
        }
        Err(status) => status.code(),
    };
    unsafe { xm1_flag_stock_restore(saved) };
    code
}

/// Slot `+0x84`, inside stock's I+F mask.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_delete_body(id: i32) -> i32 {
    let saved = unsafe { xm1_flag_stock_mask() };
    let code = match own_flag_slot(EncodedId(id), load(record(ENTRY).event_flag_count())) {
        Ok(slot) => match delete_flag(&Cpu, FlagId { domain: ENTRY, slot }) {
            DispatchDecision::NotRequired => 0,
            DispatchDecision::Required => {
                if load(ENTRY.words().handler_context) != 0 {
                    Cpu.request_delayed_dispatch();
                } else {
                    unsafe { xm1_flag_stock_restore(saved | 0x80) };
                    Cpu.dispatch(0);
                }
                0
            }
        },
        Err(status) => status.code(),
    };
    unsafe { xm1_flag_stock_restore(saved) };
    code
}

/// Slot `+0x88`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_set_body(id: i32, bits: u32) -> i32 {
    match admitted(FlagService::Set, id, Params::NONE) {
        Ok(flag) => {
            set_flag(&Cpu, flag.id, Pattern(bits));
            0
        }
        Err(status) => status.code(),
    }
}

/// Slot `+0x8c`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_interrupt_set_body(id: i32, bits: u32) -> i32 {
    match admitted(FlagService::SetHandler, id, Params::NONE) {
        Ok(flag) => {
            set_flag_handler(&Cpu, flag.id, Pattern(bits));
            0
        }
        Err(status) => status.code(),
    }
}

/// Slot `+0x90`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_clear_body(id: i32, keep: u32) -> i32 {
    match admitted(FlagService::Clear, id, Params::NONE) {
        Ok(flag) => match clear_flag(&Cpu, flag.id, KeepMask(keep)) {
            Ok(()) => 0,
            Err(status) => status.code(),
        },
        Err(status) => status.code(),
    }
}

#[inline(always)]
fn waiting(service: FlagService, id: i32, pattern: u32, mode: u32, result: u32, timeout: Option<i32>) -> i32 {
    let params = Params { pattern: Pattern(pattern), mode, timeout, message: None };
    let flag = match admitted(service, id, params) {
        Ok(flag) => flag,
        Err(status) => return status.code(),
    };
    let want = match WantedMask::new(flag.want) {
        Ok(want) => want,
        Err(status) => return status.code(),
    };
    let out = OutWord(GuestAddress(result));
    match service {
        FlagService::Poll => {
            let code = match poll_flag(&Cpu, flag.id, want, flag.mode, out) {
                Ok(outcome) => outcome.code(),
                Err(status) => status.code(),
            };
            let block = block_of(flag.id);
            let cpu = Cpu;
            let _guard = cpu.lock_object(flag.id.domain.words().context(flag.id.domain).object_lock());
            if code == ObjectStatus::QueueOverflow.code() {
                progress::tally(block, page::SECOND_WAITERS, flag.id.slot.get());
            } else {
                note_wait(flag.id, None, false);
            }
            code
        }
        _ => wait(flag.id, want, flag.mode, out, flag.timeout.unwrap_or(Timeout::Forever), service.timed()),
    }
}

/// Slot `+0x94`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_wait_body(id: i32, pattern: u32, mode: u32, result: u32) -> i32 {
    waiting(FlagService::Wait, id, pattern, mode, result, None)
}

/// Slot `+0x98`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_poll_body(id: i32, pattern: u32, mode: u32, result: u32) -> i32 {
    waiting(FlagService::Poll, id, pattern, mode, result, None)
}

/// Slot `+0x9c`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_flag_timed_wait_body(id: i32, pattern: u32, mode: u32, result: u32, timeout: i32) -> i32 {
    waiting(FlagService::TimedWait, id, pattern, mode, result, Some(timeout))
}
