use crate::create::Machine;
use crate::id::SemaphoreId;
use crate::layout::{
    Domain, GuestAddress, KernelContext, Task, TaskFlags, TaskState,
};
use crate::locks::Locks;
use crate::wait::{self, WaitMachine};

pub use crate::wait::Readied as Selection;

/// `Local` is this kernel; `Remote` rang the peer's IRQ 120.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DispatchTarget {
    Local,
    Remote,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum WakeMode {
    Task,
    Handler,
}

/// The wait-block completion the release stores.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitCompletion {
    Satisfied,
    /// A delete or a terminate; the raw ABI code is -49.
    Cancelled,
}

impl WaitCompletion {
    #[inline(always)]
    pub const fn code(self) -> i32 {
        match self {
            Self::Satisfied => 0,
            Self::Cancelled => -49,
        }
    }
}

/// The S1 helpers the stock wait release A `0x44568` / B `0xd4528` composes.
pub trait Primitives: Machine {
    fn reset_task(&self, task: Task);
    fn prepare(&self, owner: KernelContext, task: Task) -> Selection;
    fn insert(&self, owner: KernelContext, task: Task) -> Selection;
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress);
}

/// [`Primitives`] as the shared release's machine.
struct Waits<'a, P: ?Sized>(&'a P);

impl<P: Primitives + ?Sized> WaitMachine for Waits<'_, P> {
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

/// [`wait::release`] or [`wait::forced_release`] by `completion`.
#[inline(always)]
pub fn release_with<P: Primitives>(
    m: &P,
    owner: KernelContext,
    task: Task,
    completion: WaitCompletion,
) -> Selection {
    match completion {
        WaitCompletion::Satisfied => wait::release(&Waits(m), owner, task),
        WaitCompletion::Cancelled => wait::forced_release(&Waits(m), owner, task),
    }
}

/// The retained wait-release entries: `0x44568` (result 0) and `0x44744` (result -49).
pub trait Release: Machine {
    fn context(&self, domain: Domain) -> KernelContext;
    fn release(&self, owner: KernelContext, task: Task) -> Selection;
    fn cancel(&self, owner: KernelContext, task: Task) -> Selection;
}

pub trait Wake: Release + Locks {
    /// The entry domain's handler-context word.
    fn in_handler(&self) -> bool;
    /// T+0x20.
    fn waiter_domain(&self, task: Task) -> Domain;
    /// The owner record's `+0x00` word.
    fn record_id(&self, owner: KernelContext) -> u32;
    /// A `0x44018` / B `0xd3fd4`.
    fn notify(&self, id: u32) -> DispatchTarget;
    /// A `0x43640` / B `0xd3640`; entry overwrites r0 before selecting a task.
    fn dispatch(&self, code: i32);
    /// The entry domain's reschedule word, consumed at the outermost IRQ exit.
    fn request_delayed_dispatch(&self);
    /// Dispatch from task context, or defer through the reschedule word in a handler.
    #[inline(always)]
    fn finish_dispatch(&self, code: i32) {
        if self.in_handler() {
            self.request_delayed_dispatch();
        } else {
            self.dispatch(code);
        }
    }

    /// A signal of `id` was admitted; `woke` when it readied a waiter. Called under its object lock.
    #[inline(always)]
    fn note_signal(&self, _id: SemaphoreId, _mode: WakeMode, _woke: bool) {}
    /// `id` refused a signal at its maximum; called under its object lock.
    #[inline(always)]
    fn note_overflow(&self, _id: SemaphoreId) {}
    /// A delete of `id` found waiters; called under its object lock.
    #[inline(always)]
    fn note_delete_waiters(&self, _id: SemaphoreId) {}
    /// The signal-loss control drops this signal of `id`; called under its object lock.
    #[inline(always)]
    fn control_lose(&self, _id: SemaphoreId) -> bool {
        false
    }
}

#[inline(always)]
pub fn unlink<M: Machine>(m: &M, task: Task) {
    let prev = m.load_word(task.prev());
    let next = m.load_word(task.next());
    m.store_word(GuestAddress(prev), next);
    m.store_word(GuestAddress(next).offset(0x04), prev);
}
