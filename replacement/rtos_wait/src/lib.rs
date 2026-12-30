//! The wait release A `0x44568` / B `0xd4528`, the forced release A `0x44744` / B `0xd4704` and its detach core
//! A `0x446fc` / B `0xd46bc`: the one source of every owned body that ends a task's wait. A crate includes this file
//! with `#[path]` beside its `layout` module.
//!
//! Field audit (byte-read of loader A, `loader-40000.dis`), in write order:
//! - detach: a nonzero `T+0x14 -> +0x00` (the armed timer entry) goes to `0x44ca8` with the owner record in r0; then,
//!   only for the forced release, `T+0x0c` bit 4 (`OBJECT_QUEUED`) unlinks `T+0x00`/`T+0x04` from the object queue.
//! - `T+0x14 -> +0x00` takes the result: 0 for `0x44568`, -49 for `0x44744`, -50 for the timeout callback. Stock
//!   rereads `T+0x14` here; these functions use the pointer the detach read, which nothing between writes.
//! - `T+0x24` set: `0x43dd0` resets the task, `T+0x30 := 1`, and `T+0x0e` bit 0 (queued activation) is cleared and
//!   `0x43f70` prepares the task when it was set. Nothing below runs.
//! - `T+0x28` set: `T+0x0d := T+0x34`, `T+0x28 := 0`. Then `T+0x2c := 0`.
//! - `T+0x0c` bit 2 (`SUSPENDED`): `T+0x0c := 4`. Otherwise `0x43ca4` inserts the task into the owner's ready list.
//! - The return is nonzero when `0x43f70` or `0x43ca4` changed the owner's selection.

use super::layout::{GuestAddress, KernelContext, Task, TaskFlags, TaskState, WaitBlock};

/// Whether the release changed the owner's selected task (the S1 prepare or insert result).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Readied {
    Unchanged,
    Changed,
}

/// The word a release stores in the wait block's result.
#[repr(i32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitResult {
    Satisfied = 0,
    /// A forced release, a terminate or an object delete.
    Released = -49,
    TimedOut = -50,
}

impl WaitResult {
    #[inline(always)]
    pub const fn word(self) -> u32 {
        self as i32 as u32
    }
}

/// What the release did after storing the result, for a body's counters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// The wait block named an armed timer entry, which went to the timer remove.
    TimerRemoved,
    /// `T+0x24` was set: the task was reset.
    Terminated,
    /// `T+0x28` was set: the pending priority was applied.
    PriorityApplied,
    /// The task stays suspended.
    Suspended,
    /// The prepare or insert changed the owner's selection.
    Changed,
}

/// The S1 and timer seams of a release, and the memory it reads and writes.
pub trait WaitMachine {
    fn load_word(&self, at: GuestAddress) -> u32;
    fn store_word(&self, at: GuestAddress, value: u32);
    fn load_byte(&self, at: GuestAddress) -> u8;
    fn store_byte(&self, at: GuestAddress, value: u8);
    /// A `0x44ca8` / B `0xd4c68` on the entry the wait block names.
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress);
    /// A `0x43dd0` / B `0xd3d8c`.
    fn reset_task(&self, task: Task);
    /// A `0x43f70` / B `0xd3f2c`.
    fn prepare(&self, owner: KernelContext, task: Task) -> Readied;
    /// A `0x43ca4` / B `0xd3c60`.
    fn insert(&self, owner: KernelContext, task: Task) -> Readied;

    /// [`complete`]; a crate overrides it to place the completion out of line.
    #[inline(always)]
    fn complete(&self, owner: KernelContext, task: Task) -> Readied
    where
        Self: Sized,
    {
        complete(self, owner, task)
    }
    #[inline(always)]
    fn note(&self, _step: Step) {}
    /// Called after the result is stored; `true` ends the release there, unchanged. Controls only.
    #[inline(always)]
    fn withhold(&self, _task: Task, _result: WaitResult) -> bool {
        false
    }
}

/// `T+0x14`, the task's wait block.
#[inline(always)]
pub fn wait_block<M: WaitMachine>(m: &M, task: Task) -> WaitBlock {
    WaitBlock(GuestAddress(m.load_word(task.wait())))
}

/// The timer half of [`detach`], which [`release`] runs alone. Returns the wait block it read.
#[inline(always)]
pub fn detach_timer<M: WaitMachine>(m: &M, owner: KernelContext, task: Task) -> WaitBlock {
    let wait = wait_block(m, task);
    let entry = m.load_word(wait.result());
    if entry != 0 {
        m.remove_timer(owner, GuestAddress(entry));
        m.note(Step::TimerRemoved);
    }
    wait
}

/// Unlinks `task` from the queue its `T+0x00`/`T+0x04` links name. A second unlink of the same task rewrites the
/// same neighbour words.
#[inline(always)]
pub fn unlink<M: WaitMachine>(m: &M, task: Task) {
    let next = m.load_word(task.next());
    let previous = m.load_word(task.prev());
    m.store_word(GuestAddress(previous), next);
    m.store_word(GuestAddress(next).offset(0x04), previous);
}

/// The queue half of [`detach`]: unlinks `task` when `T+0x0c` marks it object-queued.
#[inline(always)]
pub fn unlink_queued<M: WaitMachine>(m: &M, task: Task) {
    if m.load_byte(task.state()) & TaskState::OBJECT_QUEUED.bits() != 0 {
        unlink(m, task);
    }
}

/// `0x446fc`: removes the armed timer entry, then unlinks an object-queued task. Returns the wait block.
#[inline(always)]
pub fn detach<M: WaitMachine>(m: &M, owner: KernelContext, task: Task) -> WaitBlock {
    let wait = detach_timer(m, owner, task);
    unlink_queued(m, task);
    wait
}

/// The handshakes after the result is stored: terminate pending, priority pending, suspended, ready insert.
#[inline(always)]
pub fn complete<M: WaitMachine>(m: &M, owner: KernelContext, task: Task) -> Readied {
    if m.load_word(task.terminate_pending()) != 0 {
        m.reset_task(task);
        m.store_word(task.context_discarded(), 1);
        m.note(Step::Terminated);
        let flags = m.load_byte(task.flags());
        if flags & TaskFlags::QUEUED_ACTIVATION.0 == 0 {
            return Readied::Unchanged;
        }
        m.store_byte(task.flags(), flags & !TaskFlags::QUEUED_ACTIVATION.0);
        return noted(m, m.prepare(owner, task));
    }
    if m.load_word(task.priority_change_pending()) != 0 {
        m.store_byte(task.priority(), m.load_word(task.pending_priority()) as u8);
        m.store_word(task.priority_change_pending(), 0);
        m.note(Step::PriorityApplied);
    }
    m.store_word(task.cancel_pending(), 0);
    if m.load_byte(task.state()) & TaskState::SUSPENDED.bits() != 0 {
        m.store_byte(task.state(), TaskState::SUSPENDED.bits());
        m.note(Step::Suspended);
        return Readied::Unchanged;
    }
    noted(m, m.insert(owner, task))
}

#[inline(always)]
fn noted<M: WaitMachine>(m: &M, readied: Readied) -> Readied {
    if readied == Readied::Changed {
        m.note(Step::Changed);
    }
    readied
}

/// Stores `result` in `wait`, then completes the release unless the machine withholds it.
#[inline(always)]
pub fn finish<M: WaitMachine>(m: &M, owner: KernelContext, task: Task, wait: WaitBlock, result: WaitResult) -> Readied {
    m.store_word(wait.result(), result.word());
    if m.withhold(task, result) {
        return Readied::Unchanged;
    }
    m.complete(owner, task)
}

/// `0x44568`: the satisfied release of a waiter its object already dequeued.
#[inline(always)]
pub fn release<M: WaitMachine>(m: &M, owner: KernelContext, task: Task) -> Readied {
    let wait = detach_timer(m, owner, task);
    finish(m, owner, task, wait, WaitResult::Satisfied)
}

/// `0x44744`: the forced release with -49, through [`detach`].
#[inline(always)]
pub fn forced_release<M: WaitMachine>(m: &M, owner: KernelContext, task: Task) -> Readied {
    let wait = detach(m, owner, task);
    finish(m, owner, task, wait, WaitResult::Released)
}
