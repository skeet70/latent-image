//! K7b: the entry domain's S3d services and tick callbacks count into its `xm1_trace_wire::lifecycle_progress` page. Each call that
//! takes the scheduler lock makes one counter increment and one store of `LAST`, inline, with the lock held and IRQ
//! masked.

use core::ptr::{read_volatile, write_volatile};

use crate::s3d::layout::{Domain, Task};
use crate::s3d::{Entry, Outcome};
use crate::EXECUTING;
use xm1_trace_wire::{domain_b_progress, lifecycle_progress as page};

const PAGE: u32 = page::ALIAS
    | match EXECUTING {
        Domain::A => page::BASE,
        Domain::B => domain_b_progress::LIFECYCLE,
    };
#[cfg(feature = "domain-a")]
const TASKS: u32 = EXECUTING.words().task_table.0;

/// The `COUNTS` index of an (entry, outcome) pair, `page::OTHER` for a pair no entry reports.
const fn counter(entry: Entry, outcome: Outcome) -> u32 {
    use Entry::*;
    use Outcome::*;
    match (entry, outcome) {
        (Terminate, Refused) => 0,
        (Terminate, Terminated) => 1,
        (Terminate, Abandoned) => 2,
        (ChangePriority, Refused) => 3,
        (ChangePriority, PriorityLost) => 4,
        (ChangePriority, PriorityRunning) => 5,
        (ChangePriority, PriorityReady) => 6,
        (ChangePriority, PriorityWaiting) => 7,
        (ChangePriority, PriorityFifo) => 8,
        (ChangePriority, PriorityOrdered) => 9,
        (ChangePriority, PriorityDeferred) => 10,
        (TimedSleep, Consumed) => 11,
        (TimedSleep, Expired) => 12,
        (TimedSleep, Armed) => 13,
        (ReleaseWait, Refused) => 14,
        (ReleaseWait, Released) => 15,
        (ReleaseWait, Abandoned) => 16,
        (HandlerRelease, Refused) => 17,
        (HandlerRelease, Released) => 18,
        (HandlerRelease, Abandoned) => 19,
        (Delay, Armed) => 20,
        (Timeout, TimeoutObject) => 21,
        (Timeout, TimeoutSleep) => 22,
        (Timeout, TimeoutAbandoned) => 23,
        (DelayCallback, DelayElapsed) => 24,
        _ => page::OTHER,
    }
}

/// `LAST`'s task and value.
#[cfg(feature = "domain-a")]
#[inline(always)]
fn last(task: Task, value: u32) -> u32 {
    task.0 .0.wrapping_sub(TASKS) << page::LAST_TASK_SHIFT | value << page::LAST_VALUE_SHIFT
}

/// `LAST`'s task and the value's low bits.
#[cfg(feature = "domain-b")]
#[inline(always)]
fn last(task: Task, value: u32) -> u32 {
    domain_b_progress::last_task(task.0 .0, page::LAST_TASK_SHIFT) | value << domain_b_progress::LAST_VALUE_SHIFT
}

#[inline(always)]
pub(crate) fn note(entry: Entry, outcome: Outcome, task: Task, value: u32) {
    let index = counter(entry, outcome);
    let at = (PAGE + page::COUNTS + 4 * index) as *mut u32;
    unsafe {
        write_volatile(at, read_volatile(at).wrapping_add(1));
        write_volatile(
            (PAGE + page::LAST) as *mut u32,
            index | last(task, value),
        );
    }
}

/// The lost-boost control's caller, Task 34, and how many of its boosts take effect before the one it drops.
#[cfg(feature = "lost-boost-control")]
const BOOSTER: u32 = TASKS + 33 * Task::SIZE;
#[cfg(feature = "lost-boost-control")]
const LOST_BOOST_AT: u32 = 50;

/// Whether this priority change, made by the running task, is Task 34's `LOST_BOOST_AT`-th boost: a new priority
/// more urgent than the target's current one. Counts each boost in `CONTROL`.
#[cfg(feature = "lost-boost-control")]
#[inline(always)]
pub(crate) fn lose_boost(task: Task, priority: u8) -> bool {
    if unsafe { read_volatile(Domain::A.words().running.0 as *const u32) } != BOOSTER
        || priority >= unsafe { read_volatile(task.priority().0 as *const u8) }
    {
        return false;
    }
    let at = (PAGE + page::CONTROL) as *mut u32;
    let count = unsafe { read_volatile(at) }.wrapping_add(1);
    unsafe { write_volatile(at, count) };
    count == LOST_BOOST_AT
}
