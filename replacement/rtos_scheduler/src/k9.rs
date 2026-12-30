//! K9: insert, remove, prepare, requeue and rotate, and loader A's reset, run outside the loader behind a veneer at each
//! stock entry, and count into `xm1_trace_wire::scheduler_progress`: one counter increment and one store of `LAST` per call,
//! inline, with the lock held and IRQ masked.

use core::arch::global_asm;
use core::ptr::{read_volatile, write_volatile};

use crate::{InsertControl, Outcome, Task, DOMAIN};
#[cfg(feature = "domain-b")]
use xm1_trace_wire::domain_b_progress as pages;
use xm1_trace_wire::scheduler_progress as page;

xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::K9Scheduler);

#[cfg(feature = "domain-a")]
const PAGE: u32 = page::ALIAS | page::BASE;
#[cfg(feature = "domain-b")]
const PAGE: u32 = page::ALIAS | pages::SCHEDULER;
#[cfg(feature = "domain-a")]
const VALUE_SHIFT: u32 = page::LAST_VALUE_SHIFT;
#[cfg(feature = "domain-b")]
const VALUE_SHIFT: u32 = pages::LAST_VALUE_SHIFT;
const TASKS: u32 = DOMAIN.words().task_table.0;

const _: () = assert!(Outcome::RotateSelected as u32 + 1 == page::OTHER);

#[inline(always)]
pub(crate) fn note(outcome: Outcome, task: Task, value: u32) {
    let index = outcome as u32;
    let at = (PAGE + page::COUNTS + 4 * index) as *mut u32;
    #[cfg(feature = "domain-a")]
    let offset = task.0 .0.wrapping_sub(TASKS) << page::LAST_TASK_SHIFT;
    #[cfg(feature = "domain-b")]
    let offset = pages::last_task(task.0 .0, page::LAST_TASK_SHIFT);
    unsafe {
        write_volatile(at, read_volatile(at).wrapping_add(1));
        write_volatile((PAGE + page::LAST) as *mut u32, index | offset | value << VALUE_SHIFT);
    }
}

#[allow(dead_code)]
const fn slot(slot: u32) -> u32 {
    TASKS + (slot - 1) * Task::SIZE
}

/// The lost-insert control's tasks, the sleepers whose `+0x2c` wakes K7a's lost-wake control drops, and the insert of
/// theirs it drops.
#[cfg(feature = "lost-insert-control")]
const LOST: [u32; 2] = [slot(71), slot(72)];
#[cfg(feature = "lost-insert-control")]
const LOST_AT: u32 = 40;

/// The wrong-priority control's task, the gate receiver Task 59, and the insert of its that is demoted.
#[cfg(feature = "wrong-priority-control")]
const DEMOTED: u32 = slot(59);
#[cfg(feature = "wrong-priority-control")]
const DEMOTED_AT: u32 = 3;

/// Counts the control task's inserts in `CONTROL` and names the one the control changes.
#[allow(dead_code)]
#[inline(always)]
fn counted(at: u32) -> bool {
    let control = (PAGE + page::CONTROL) as *mut u32;
    let count = unsafe { read_volatile(control) }.wrapping_add(1);
    unsafe { write_volatile(control, count) };
    count == at
}

#[inline(always)]
pub(crate) fn insert_control(_task: Task) -> InsertControl {
    #[cfg(feature = "lost-insert-control")]
    if LOST.contains(&_task.0 .0) && counted(LOST_AT) {
        return InsertControl::Lose;
    }
    #[cfg(feature = "wrong-priority-control")]
    if _task.0 .0 == DEMOTED && counted(DEMOTED_AT) {
        return InsertControl::Demote;
    }
    InsertControl::Keep
}

// The scheduler and object locks' acquire. The word it stores is its return address, so a wait names the holder's call
// site; stock stores 1. A held word or a failed store branches to `xm1_spin_acquire`, which goes back to
// `xm1_k9_acquire_head` with r0 and lr as they were: domain A's is the witness's bounded wait. r0 returns 0.
global_asm!(
    ".arm",
    ".pushsection .text.acquire, \"ax\", %progbits",
    ".global xm1_rtos_scheduler_acquire",
    ".type xm1_rtos_scheduler_acquire, %function",
    "xm1_rtos_scheduler_acquire:",
    "ldr r0, [r0]",
    ".global xm1_k9_acquire_head",
    "xm1_k9_acquire_head:",
    "ldrex r1, [r0]",
    "cmp r1, #0",
    "strexeq r1, lr, [r0]",
    "cmp r1, #0",
    "bne xm1_spin_acquire",
    "mov r0, #0",
    "dmb sy",
    "bx lr",
    ".size xm1_rtos_scheduler_acquire, . - xm1_rtos_scheduler_acquire",
    ".popsection",
);

// The veneers at the stock entries. Prepare's is the crate's `.text.prepare` branch.
global_asm!(
    ".arm",
    ".pushsection .text.k9_veneer_insert, \"ax\", %progbits",
    ".global xm1_k9_veneer_insert",
    ".type xm1_k9_veneer_insert, %function",
    "xm1_k9_veneer_insert: b xm1_rtos_scheduler_insert",
    ".popsection",
    ".pushsection .text.k9_veneer_remove, \"ax\", %progbits",
    ".global xm1_k9_veneer_remove",
    ".type xm1_k9_veneer_remove, %function",
    "xm1_k9_veneer_remove: b xm1_rtos_scheduler_remove",
    ".popsection",
    ".pushsection .text.k9_veneer_reset, \"ax\", %progbits",
    ".global xm1_k9_veneer_reset",
    ".type xm1_k9_veneer_reset, %function",
    "xm1_k9_veneer_reset: b xm1_rtos_scheduler_reset",
    ".popsection",
    ".pushsection .text.k9_veneer_requeue, \"ax\", %progbits",
    ".global xm1_k9_veneer_requeue",
    ".type xm1_k9_veneer_requeue, %function",
    "xm1_k9_veneer_requeue: b xm1_rtos_scheduler_requeue",
    ".popsection",
    ".pushsection .text.k9_veneer_rotate, \"ax\", %progbits",
    ".global xm1_k9_veneer_rotate",
    ".type xm1_k9_veneer_rotate, %function",
    "xm1_k9_veneer_rotate: b xm1_rtos_scheduler_rotate",
    ".popsection",
);
