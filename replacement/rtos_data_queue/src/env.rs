use crate::id::DataQueueId;
use crate::layout::{
    Domain, GuestAddress, KernelContext, LockRecord, Task, TaskFlags, TaskState, WaitQueue,
};

/// The I/F bits the stock mask pair returned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct SavedInterrupts(pub u32);

/// The I-only mask the resume tail saves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct SavedMask(pub u32);

/// An absolute expiry in kernel clock units.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Deadline(pub u32);

/// The executing context's clock, `*context->tick`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Tick(pub u32);

/// The stock timeout callback stored into the entry, `kernel_timeout_task`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct TimeoutCallback(pub u32);

/// The per-task timer entry (`g_dtq_receive_timers`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TimerEntryAddress(pub GuestAddress);

pub use crate::wait::Readied as Selection;

/// `Remote` rang the peer's IRQ 120.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DispatchTarget {
    Local,
    Remote,
}

/// The context a body that may dispatch was entered from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HandlerContext {
    Task,
    Handler,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QueueOrder {
    Fifo,
    Priority,
}

impl QueueOrder {
    pub const fn from_attribute(attributes: u32) -> Self {
        if attributes & 1 != 0 {
            Self::Priority
        } else {
            Self::Fifo
        }
    }
}

/// The wait-block completion the release stores.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitCompletion {
    Satisfied,
    /// A forced release or delete; the raw ABI code is -49 and carries no further cause.
    Released,
}

impl WaitCompletion {
    pub const fn code(self) -> i32 {
        match self {
            Self::Satisfied => 0,
            Self::Released => -49,
        }
    }
}

pub trait Env {
    fn load_word(&self, at: GuestAddress) -> u32;
    fn store_word(&self, at: GuestAddress, value: u32);
    fn load_byte(&self, at: GuestAddress) -> u8;
    fn store_byte(&self, at: GuestAddress, value: u8);
    fn dmb(&self);
    fn dsb(&self);

    fn mask_if(&self) -> SavedInterrupts;
    fn restore_if(&self, saved: SavedInterrupts);
    fn mask_i(&self) -> SavedMask;
    fn restore_i(&self, saved: SavedMask);

    fn with_object_lock<R>(&self, lock: LockRecord, body: impl FnOnce() -> R) -> R;
    fn with_object_lock_after<R>(
        &self,
        lock: LockRecord,
        body: impl FnOnce() -> R,
        after: impl FnOnce(&R),
    ) -> R;
    fn with_scheduler_lock<R>(&self, domain: Domain, body: impl FnOnce() -> R) -> R;

    fn context(&self, domain: Domain) -> KernelContext;
    fn current(&self, entry: Domain) -> Task;
    fn remove_ready(&self, owner: KernelContext, task: Task);
    fn queue_wait(&self, owner: KernelContext, task: Task, queue: WaitQueue, order: QueueOrder);
    fn arm_timer(&self, owner: KernelContext, entry: TimerEntryAddress, deadline: Deadline);
    fn tick(&self, owner: KernelContext) -> Tick;
    fn timeout_callback(&self) -> TimeoutCallback;
    fn reset_task(&self, task: Task);
    fn prepare(&self, owner: KernelContext, task: Task) -> Selection;
    fn insert(&self, owner: KernelContext, task: Task) -> Selection;
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress);
    fn waiter_domain(&self, task: Task) -> Domain;
    fn record_id(&self, owner: KernelContext) -> u32;
    fn notify(&self, id: u32) -> DispatchTarget;
    fn dispatch(&self, code: i32);
    fn request_delayed_dispatch(&self);

    /// A send left `count` words in the ring of `id`; called under its object lock.
    fn note_depth(&self, _id: DataQueueId, _count: u32) {}
    /// A poll send to `id` was refused as a full ring; called under its object lock.
    fn note_full(&self, _id: DataQueueId) {}
    /// The queue-full control refuses this poll send to `id` as if its ring were full.
    fn control_full(&self, _id: DataQueueId) -> bool {
        false
    }
    /// Releases `task` with `WaitCompletion::Satisfied` through the stock wait release, when the image calls it.
    fn stock_release(&self, _owner: KernelContext, _task: Task) -> Option<Selection> {
        None
    }
}

/// One masked blocking attempt: retry after reopening the caller's I mask, or finish.
pub enum Attempt<T> {
    Retry,
    Done(T),
}

/// Runs a blocking attempt with the caller's I mask held across enqueue and save. A retry
/// reopens the caller's mask after the attempt released its locks, then masks again.
#[cfg_attr(feature = "k2", inline(always))]
pub fn retry_masked<M: Env, T>(
    m: &M,
    mut attempt: impl FnMut() -> Result<Attempt<T>, crate::status::ObjectStatus>,
) -> Result<T, crate::status::ObjectStatus> {
    let mut saved = m.mask_i();
    loop {
        match attempt() {
            Ok(Attempt::Retry) => {
                m.restore_i(saved);
                saved = m.mask_i();
            }
            Ok(Attempt::Done(value)) => {
                m.restore_i(saved);
                return Ok(value);
            }
            Err(status) => {
                m.restore_i(saved);
                return Err(status);
            }
        }
    }
}

#[cfg_attr(not(feature = "k2"), inline(never))]
#[cfg_attr(feature = "k2", inline(always))]
pub(crate) fn unlink<M: Env>(m: &M, task: Task) {
    let prev = m.load_word(task.prev());
    let next = m.load_word(task.next());
    m.store_word(GuestAddress(prev), next);
    m.store_word(GuestAddress(next).offset(0x04), prev);
}

/// [`Env`] as the shared release's machine.
struct Waits<'a, M>(&'a M);

impl<M: Env> crate::wait::WaitMachine for Waits<'_, M> {
    #[inline(always)]
    fn load_word(&self, at: GuestAddress) -> u32 {
        self.0.load_word(at)
    }
    #[inline(always)]
    fn store_word(&self, at: GuestAddress, value: u32) {
        self.0.store_word(at, value)
    }
    #[inline(always)]
    fn load_byte(&self, at: GuestAddress) -> u8 {
        self.0.load_byte(at)
    }
    #[inline(always)]
    fn store_byte(&self, at: GuestAddress, value: u8) {
        self.0.store_byte(at, value)
    }
    #[inline(always)]
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress) {
        self.0.remove_timer(owner, entry)
    }
    #[inline(always)]
    fn reset_task(&self, task: Task) {
        self.0.reset_task(task)
    }
    #[inline(always)]
    fn prepare(&self, owner: KernelContext, task: Task) -> Selection {
        self.0.prepare(owner, task)
    }
    #[inline(always)]
    fn insert(&self, owner: KernelContext, task: Task) -> Selection {
        self.0.insert(owner, task)
    }
}

/// The stock wait release A `0x44568` / B `0xd4528` ([`crate::wait::release`]). `WaitCompletion::Released` is the
/// forced release of a waiter the delete already unlinked: [`crate::wait::forced_release`] without its queue half.
#[cfg_attr(not(feature = "k2"), inline(never))]
#[cfg_attr(feature = "k2", inline(always))]
pub fn release<M: Env>(m: &M, owner: KernelContext, task: Task, completion: WaitCompletion) -> Selection {
    match completion {
        WaitCompletion::Satisfied => match m.stock_release(owner, task) {
            Some(selection) => selection,
            None => crate::wait::release(&Waits(m), owner, task),
        },
        WaitCompletion::Released => {
            let wait = crate::wait::detach_timer(&Waits(m), owner, task);
            crate::wait::finish(&Waits(m), owner, task, wait, crate::wait::WaitResult::Released)
        }
    }
}

#[cfg_attr(not(feature = "k2"), inline(never))]
#[cfg_attr(feature = "k2", inline(always))]
pub(crate) fn dispatch_after<M: Env>(m: &M, owner: KernelContext, released: Selection) -> bool {
    match released {
        Selection::Unchanged => false,
        Selection::Changed => m.notify(m.record_id(owner)) == DispatchTarget::Local,
    }
}
