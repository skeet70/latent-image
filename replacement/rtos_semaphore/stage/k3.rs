//! K3: the entry domain's semaphore entries, each one flat body over the stock helpers, with the K3 counters.

use super::semaphore::layout::*;
use super::semaphore::*;
use super::semaphore_progress::{self as progress, Page};
use super::{admitted, created, load, resumed, Cpu, ENTRY, PLAIN};
use xm1_trace_wire::semaphore_progress as page;

#[inline(always)]
fn block_of(id: SemaphoreId) -> Page {
    Page(id.domain.id().word() - 1)
}

/// The entry domain's running task slot, read from its definition.
#[inline(always)]
fn running_slot() -> u32 {
    let scheduler = ENTRY.words().context(ENTRY);
    let task = Task(GuestAddress(load(GuestAddress(load(scheduler.running())))));
    load(TaskDefinition(GuestAddress(load(task.definition()))).slot())
}

/// Records `id` as the semaphore the running task last waited on or polled. The table is domain A's.
#[inline(always)]
fn note_waited(id: SemaphoreId) {
    if matches!(ENTRY, Domain::A) {
        progress::waited(running_slot(), id.slot.get());
    }
}

#[inline(always)]
pub fn note_signal(id: SemaphoreId, mode: WakeMode, woke: bool) {
    match mode {
        WakeMode::Handler => progress::wake(block_of(id), true),
        WakeMode::Task if woke => progress::wake(block_of(id), false),
        WakeMode::Task => {}
    }
}

#[inline(always)]
pub fn note_overflow(id: SemaphoreId) {
    progress::count(block_of(id), id.slot.get(), page::OVERFLOW_SHIFT, 0xff, page::OVERFLOWS);
}

#[inline(always)]
pub fn note_delete_waiters(id: SemaphoreId) {
    progress::tally(block_of(id), page::DELETES_WITH_WAITERS, id.slot.get());
}

#[inline(always)]
pub fn note_blocked(id: SemaphoreId, queue: WaitQueue) {
    let block = block_of(id);
    progress::count(block, id.slot.get(), 0, page::BLOCKED_MASK, page::BLOCKED);
    let mut length = 0;
    let mut at = load(queue.next());
    while at != queue.0 .0 && length < TaskSlot::COUNT {
        length += 1;
        at = load(Task(GuestAddress(at)).next());
    }
    progress::deepest(block, id.slot.get(), length);
}

/// A timed wait on `id` ended with -50.
#[inline(always)]
fn note_timeout(id: SemaphoreId) {
    let lock = id.domain.words().context(id.domain).object_lock();
    let cpu = Cpu;
    cpu.disable_irq();
    cpu.lock(lock);
    let block = block_of(id);
    progress::count(block, id.slot.get(), page::TIMEOUT_SHIFT, 0xff, page::TIMEOUTS);
    progress::last_timeout(block, running_slot(), id.slot.get());
    cpu.unlock(lock);
    cpu.enable_irq();
}

/// Semaphore 53's signals that take effect before the signal-loss control drops every later one.
#[cfg(feature = "signal-loss-control")]
const LOSS_KEPT: u32 = 1;

#[cfg(feature = "signal-loss-control")]
#[inline(always)]
pub fn control_lose(id: SemaphoreId) -> bool {
    id.domain == Domain::A
        && id.slot.get() == xm1_trace_wire::journal::state::NAMED_SEMAPHORES[0]
        && progress::control(block_of(id)) >= LOSS_KEPT
}

/// The bus lock's timed wait, counted from 0, that the bus-lock timeout control ends with -50.
#[cfg(feature = "bus-lock-timeout-control")]
const TIMEOUT_AT: u32 = 63;

#[cfg(feature = "bus-lock-timeout-control")]
#[inline(always)]
pub fn control_timeout(id: SemaphoreId) -> bool {
    id.domain == Domain::A
        && id.slot.get() == xm1_trace_wire::journal::state::NAMED_SEMAPHORES[1]
        && progress::control(block_of(id)) == TIMEOUT_AT
}

macro_rules! entry {
    ($section:literal, $name:literal) => {
        core::arch::global_asm!(concat!(
            ".pushsection .text.", $section, ", \"ax\", %progbits\n",
            ".arm\n",
            ".global xm1_rtos_semaphore_", $name, "\n",
            ".type xm1_rtos_semaphore_", $name, ", %function\n",
            "xm1_rtos_semaphore_", $name, ":\n",
            "b xm1_rtos_semaphore_", $name, "_body\n",
            ".size xm1_rtos_semaphore_", $name, ", . - xm1_rtos_semaphore_", $name, "\n",
            ".popsection\n",
        ));
    };
}

entry!("sem_signal", "signal");
entry!("sem_isignal", "interrupt_signal");
entry!("sem_wait", "wait");
entry!("sem_poll", "poll");
entry!("sem_timed_wait", "timed_wait");
entry!("sem_create", "create");
entry!("sem_delete", "delete");

#[inline(always)]
fn admit_created(id: i32, service: Service) -> Result<SemaphoreId, SemaphoreStatus> {
    let semaphore = admitted(id, service)?;
    if !service.owns_its_table() {
        created(semaphore)?;
    }
    Ok(semaphore)
}

#[inline(always)]
fn blocking(semaphore: SemaphoreId, timeout: i32) -> i32 {
    note_waited(semaphore);
    let plain = timeout == PLAIN;
    let code = match block(&Cpu, EntryDomain::new(ENTRY), semaphore, timeout, !plain) {
        Ok(SemaphoreBlocking::Ready(outcome)) => outcome.code(),
        Ok(SemaphoreBlocking::Pending(pending)) => resumed(pending),
        Err(status) => status.code(),
    };
    if !plain && code == WaitOutcome::TimedOut.code() {
        note_timeout(semaphore);
    }
    code
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_signal_body(id: i32) -> i32 {
    match admit_created(id, Service::Signal) {
        Ok(semaphore) => match signal(&Cpu, semaphore, WakeMode::Task) {
            Ok(()) => 0,
            Err(status) => status.code(),
        },
        Err(status) => status.code(),
    }
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_interrupt_signal_body(id: i32) -> i32 {
    #[cfg(feature = "handler-signal-control")]
    if progress::control_first(Page(0)) {
        return match admit_created(id, Service::Signal) {
            Ok(_) => 0,
            Err(status) => status.code(),
        };
    }
    match admit_created(id, Service::InterruptSignal) {
        Ok(semaphore) => match signal(&Cpu, semaphore, WakeMode::Handler) {
            Ok(()) => 0,
            Err(status) => status.code(),
        },
        Err(status) => status.code(),
    }
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_wait_body(id: i32) -> i32 {
    match admit_created(id, Service::Wait) {
        Ok(semaphore) => blocking(semaphore, PLAIN),
        Err(status) => status.code(),
    }
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_timed_wait_body(id: i32, timeout: i32) -> i32 {
    match admit_created(id, Service::TimedWait) {
        Ok(semaphore) => blocking(semaphore, timeout),
        Err(status) => status.code(),
    }
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_poll_body(id: i32) -> i32 {
    match admit_created(id, Service::Poll) {
        Ok(semaphore) => {
            note_waited(semaphore);
            match poll(&Cpu, semaphore) {
                Ok(outcome) => outcome.code(),
                Err(status) => status.code(),
            }
        }
        Err(status) => status.code(),
    }
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_create_body(id: u32, request: u32) -> i32 {
    let semaphore = match admit_created(id as i32, Service::Create) {
        Ok(semaphore) => semaphore,
        Err(status) => return status.code(),
    };
    let create = || SemaphoreCreate {
        attributes: SemaphoreAttributes(load(GuestAddress(request))),
        initial: Count::from_word(load(GuestAddress(request + 4))),
        maximum: Maximum::from_word(load(GuestAddress(request + 8))),
    };
    match create_semaphore(&Cpu, semaphore, create) {
        Ok(()) => 0,
        Err(status) => status.code(),
    }
}

#[no_mangle]
#[inline(never)]
pub extern "C" fn xm1_rtos_semaphore_delete_body(id: u32) -> i32 {
    match admit_created(id as i32, Service::Delete) {
        Ok(semaphore) => match delete_semaphore(&Cpu, semaphore) {
            Ok(()) => 0,
            Err(status) => status.code(),
        },
        Err(status) => status.code(),
    }
}
