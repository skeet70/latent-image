//! K5: the entry domain's five wait helpers, each a body over the stock S1 primitives and K1's timer entries, with the K5
//! counters. The release and forced release are `rtos_wait`'s. No body reads or writes CPSR.
#![no_std]

#[path = "../../rtos_layout/src/lib.rs"]
#[allow(dead_code)]
mod layout;

#[path = "../../rtos_wait/src/lib.rs"]
mod wait;

#[path = "helper_progress.rs"]
mod helper_progress;

use core::ptr::{read_volatile, write_volatile};
use helper_progress as progress;
use layout::{Domain, DomainId, GuestAddress, KernelContext, Task, TaskDefinition, TaskFlags, TaskState, WaitBlock, WaitQueue};
use xm1_trace_wire::helper_progress as page;

#[cfg(all(target_arch = "arm", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[cfg(feature = "domain-a")]
const ENTRY: Domain = Domain::A;
#[cfg(feature = "domain-b")]
const ENTRY: Domain = Domain::B;

// The entry domain's stock bodies, bound in `k5-a-seams.ld` and `k5-b-seams.ld`.
extern "C" {
    fn xm1_helper_stock_ready_remove(context: KernelContext, task: Task) -> u32;
    fn xm1_helper_stock_insert(owner: KernelContext, task: Task) -> u32;
    fn xm1_helper_stock_reset(task: Task) -> u32;
    fn xm1_helper_stock_prepare(owner: KernelContext, task: Task) -> u32;
    fn xm1_helper_stock_timer_insert(context: KernelContext, entry: GuestAddress, deadline: u32) -> u32;
    fn xm1_helper_stock_timer_remove(owner: KernelContext, entry: GuestAddress) -> u32;
}

/// The entry domain's timeout callback, which an armed entry carries.
const TIMEOUT_CALLBACK: u32 = match ENTRY {
    Domain::A => 0x44318,
    Domain::B => 0xd42d8,
};

/// T+0x0c while a task waits on an object queue: WAIT | OBJECT_QUEUED | OWNER_LOCK_QUEUED (stock's 0x32).
const OBJECT_WAIT: u8 = TaskState::WAIT.bits() | TaskState::OBJECT_QUEUED.bits() | TaskState::OWNER_LOCK_QUEUED.bits();
const _: () = assert!(OBJECT_WAIT == 0x32);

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

#[inline(always)]
fn current_context() -> KernelContext {
    KernelContext(GuestAddress(load(ENTRY.words().current_context)))
}

#[inline(always)]
fn running() -> Task {
    Task(GuestAddress(load(ENTRY.words().running)))
}

#[inline(always)]
fn tick() -> u32 {
    load(ENTRY.words().tick_now)
}

/// Records `task`'s helper operation in its gate-task row.
#[inline(always)]
fn note_gate(task: Task, helper: u32, site: u32) {
    if progress::ROWS {
        progress::gate(a_slot(task), helper, site, tick());
    }
}

/// `task`'s slot when it is a domain A task, else 0.
#[inline(always)]
fn a_slot(task: Task) -> u32 {
    if load(task.domain()) != DomainId::A.word() {
        return 0;
    }
    load(TaskDefinition(GuestAddress(load(task.definition()))).slot())
}

/// The semaphore control queue of domain A semaphore `slot`.
#[cfg(feature = "release-without-insert-control")]
#[inline(always)]
const fn semaphore_queue(slot: u32) -> u32 {
    Domain::A.words().semaphore_controls.0 + (slot - 1) * layout::SemaphoreControl::SIZE
}

/// The release control's semaphore, and how many of its releases take effect before the one whose ready insert is
/// skipped.
#[cfg(feature = "release-without-insert-control")]
const SKIPPED_SEMAPHORE: u32 = 53;
#[cfg(feature = "release-without-insert-control")]
const SKIPPED_AT: u32 = 1;

/// Task 28's SD completion flag, whose early expiry stops the machine (K4's spurious-timeout control).
#[cfg(feature = "short-arm-control")]
const UNARMED_FLAG: u32 = 28;

/// The slot of the domain A event flag whose control queue is `queue`, else 0.
#[cfg(feature = "short-arm-control")]
#[inline(always)]
fn flag_slot_of_a(queue: WaitQueue) -> u32 {
    let offset = queue.0 .0.wrapping_sub(Domain::A.words().flag_controls.0);
    let slot = offset / layout::FlagControl::SIZE + 1;
    let count = load(Domain::A.words().context(Domain::A).event_flag_count());
    if offset % layout::FlagControl::SIZE == 0 && slot <= count {
        slot
    } else {
        0
    }
}

/// Counts the release's entry: the gate-task row and the anomalies stock does not check.
#[inline(always)]
fn note_release(task: Task, helper: u32, site: u32) {
    if load(task.wait()) == 0 {
        progress::half(page::ANOMALIES, false);
    }
    if load_byte(task.state()) & TaskState::WAIT.bits() == 0 {
        progress::half(page::ANOMALIES, true);
    }
    note_gate(task, helper, site);
}

/// The release seams over the entry domain's S1 and timer remove, counting into the helper page. `forced` is the
/// `0x44744` body, whose timer removals `RELEASE_TIMERS` does not count.
struct Helpers {
    forced: bool,
}

#[inline(always)]
fn readied(word: u32) -> wait::Readied {
    if word == 0 { wait::Readied::Unchanged } else { wait::Readied::Changed }
}

impl wait::WaitMachine for Helpers {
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
        load_byte(at)
    }
    #[inline(always)]
    fn store_byte(&self, at: GuestAddress, value: u8) {
        store_byte(at, value)
    }
    #[inline(always)]
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress) {
        unsafe { xm1_helper_stock_timer_remove(owner, entry) };
    }
    #[inline(always)]
    fn reset_task(&self, task: Task) {
        unsafe { xm1_helper_stock_reset(task) };
    }
    #[inline(always)]
    fn prepare(&self, owner: KernelContext, task: Task) -> wait::Readied {
        readied(unsafe { xm1_helper_stock_prepare(owner, task) })
    }
    #[inline(always)]
    fn insert(&self, owner: KernelContext, task: Task) -> wait::Readied {
        if cfg!(feature = "mutant-skip-insert") {
            return wait::Readied::Unchanged;
        }
        readied(unsafe { xm1_helper_stock_insert(owner, task) })
    }
    #[inline(always)]
    fn note(&self, step: wait::Step) {
        match step {
            wait::Step::TimerRemoved if !self.forced => progress::add(page::RELEASE_TIMERS),
            wait::Step::TimerRemoved => {}
            wait::Step::Terminated => progress::add(page::RELEASE_TERMINATES),
            wait::Step::PriorityApplied => progress::add(page::RELEASE_PRIORITIES),
            wait::Step::Suspended => progress::add(page::RELEASE_SUSPENDED),
            wait::Step::Changed => progress::add(page::RELEASE_CHANGED),
        }
    }
    #[cfg(feature = "release-without-insert-control")]
    #[inline(always)]
    fn withhold(&self, task: Task, result: wait::WaitResult) -> bool {
        result == wait::WaitResult::Satisfied
            && load(WaitBlock(GuestAddress(load(task.wait()))).queue()) == semaphore_queue(SKIPPED_SEMAPHORE)
            && progress::control() == SKIPPED_AT
    }
}

#[inline(always)]
fn word(readied: wait::Readied) -> u32 {
    (readied == wait::Readied::Changed) as u32
}

/// `0x444e4` with `running` already marked waiting: ready removal, `T+0x14 := wait`, and for a positive timeout
/// the entry armed into K1's heap with the stock timeout callback.
#[inline(always)]
fn arm(wait: WaitBlock, timer: GuestAddress, timeout: i32, #[allow(unused)] short: bool) {
    unsafe { xm1_helper_stock_ready_remove(current_context(), running()) };
    store(running().wait(), wait.0 .0);
    if timeout <= 0 {
        store(wait.result(), 0);
        return;
    }
    store(wait.result(), timer.0);
    let context = current_context();
    let task = running();
    store(timer.offset(0x04), TIMEOUT_CALLBACK);
    store(timer.offset(0x08), task.0 .0);
    let now = load(GuestAddress(load(context.tick_now())));
    #[allow(unused_mut)]
    let mut deadline = (timeout as u32).wrapping_add(now);
    #[cfg(feature = "short-arm-control")]
    if short {
        deadline = now;
    }
    if cfg!(feature = "mutant-zero-deadline") {
        deadline = now;
    }
    unsafe { xm1_helper_stock_timer_insert(context, timer, deadline) };
    progress::add(page::ARMS);
    progress::set(page::LAST_ARM, deadline.wrapping_sub(now));
}

/// The running task linked into `queue` before the first waiter of strictly greater priority when the queue's
/// configuration bit 0 is set, else at the tail.
#[inline(always)]
fn link(queue: WaitQueue) {
    let task = running();
    let head = queue.0;
    let ordered = load(GuestAddress(load(queue.config()))) & 1 != 0 && !cfg!(feature = "fifo-only-control");
    if load(queue.next()) != head.0 {
        progress::half(page::NONEMPTY, ordered);
    }
    let mut before = head;
    if ordered {
        let priority = load_byte(task.priority());
        before = GuestAddress(load(queue.next()));
        while before.0 != head.0 && load_byte(Task(before).priority()) <= priority {
            before = GuestAddress(load(before));
        }
    }
    let after = GuestAddress(load(before.offset(0x04)));
    store(task.prev(), after.0);
    store(task.next(), before.0);
    store(after, task.0 .0);
    store(before.offset(0x04), task.0 .0);
}

/// `0x44800` and `0x448e4` (`timed`): the running task marked waiting, removed from the ready queue, its wait block
/// armed or cleared, and linked into `queue`.
#[inline(always)]
fn enqueue(owner: u32, queue: WaitQueue, wait: WaitBlock, timed: Option<(GuestAddress, i32)>, helper: u32) {
    let site = progress::caller();
    progress::site(site);
    progress::half(page::ENQUEUES, timed.is_some());
    store_byte(running().state(), OBJECT_WAIT);
    match timed {
        Some((timer, timeout)) => {
            #[cfg(feature = "short-arm-control")]
            let short = timeout > 0
                && !matches!(flag_slot_of_a(queue), 0 | UNARMED_FLAG)
                && progress::control() == 0;
            #[cfg(not(feature = "short-arm-control"))]
            let short = false;
            arm(wait, timer, timeout, short);
        }
        None => {
            unsafe { xm1_helper_stock_ready_remove(current_context(), running()) };
            store(running().wait(), wait.0 .0);
            store(wait.result(), 0);
        }
    }
    link(queue);
    store(wait.owner(), owner);
    store(wait.queue(), queue.0 .0);
    note_gate(running(), helper, site);
}

const CALLER: u32 = progress::PAGE + page::CALLER;

macro_rules! entry {
    ($section:literal, $name:literal) => {
        core::arch::global_asm!(concat!(
            ".pushsection .text.", $section, ", \"ax\", %progbits\n",
            ".arm\n",
            ".global xm1_helper_", $name, "\n",
            ".type xm1_helper_", $name, ", %function\n",
            "xm1_helper_", $name, ":\n",
            "movw r12, #{low}\n",
            "movt r12, #{high}\n",
            "str lr, [r12]\n",
            "b xm1_helper_", $name, "_body\n",
            ".size xm1_helper_", $name, ", . - xm1_helper_", $name, "\n",
            ".popsection\n",
        ), low = const CALLER & 0xffff, high = const CALLER >> 16);
    };
}

entry!("helper_arm", "arm");
entry!("helper_release", "release");
entry!("helper_forced", "forced");
entry!("helper_enqueue", "enqueue");
entry!("helper_timed_enqueue", "timed_enqueue");

/// `0x444e4`, called by stock `+0x28` with the task already marked sleeping.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_helper_arm_body(wait: WaitBlock, timer: GuestAddress, timeout: i32) {
    let site = progress::caller();
    progress::site(site);
    arm(wait, timer, timeout, false);
    note_gate(running(), page::HELPER_ARM, site);
}

/// `0x44568`: the satisfied release of `task`, whose wait block names any armed timer.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_helper_release_body(owner: KernelContext, task: Task) -> u32 {
    let site = progress::caller();
    progress::site(site);
    progress::add(page::RELEASES);
    note_release(task, page::HELPER_RELEASE, site);
    word(wait::release(&Helpers { forced: false }, owner, task))
}

/// `0x44744`: the forced release of `task` with -49.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_helper_forced_body(owner: KernelContext, task: Task) -> u32 {
    let site = progress::caller();
    progress::site(site);
    progress::add(page::FORCED);
    note_release(task, page::HELPER_FORCED, site);
    word(wait::forced_release(&Helpers { forced: true }, owner, task))
}

/// `0x44800`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_helper_enqueue_body(owner: u32, queue: WaitQueue, wait: WaitBlock) {
    enqueue(owner, queue, wait, None, page::HELPER_ENQUEUE);
}

/// `0x448e4`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_helper_timed_enqueue_body(owner: u32, queue: WaitQueue, wait: WaitBlock, timer: GuestAddress, timeout: i32) {
    enqueue(owner, queue, wait, Some((timer, timeout)), page::HELPER_TIMED_ENQUEUE);
}
