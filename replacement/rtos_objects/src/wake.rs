use crate::create::{Machine, SavedInterrupts};
use crate::id::{FlagId, MailboxId};
use crate::layout::{
    Domain, FlagConfig, FlagWait, GuestAddress, KernelContext, MailboxControl, MailboxWait, Message,
    Task, TaskFlags, TaskState, WaitQueue,
};
use crate::locked::ObjectLock;
use crate::matching::{check, MatchMode, Pattern};
use crate::order::QueueOrder;
use crate::message::MessagePriority;
use crate::wait::{self, WaitMachine};

pub use crate::wait::Readied as Selection;

/// `Local` is this kernel; `Remote` rang the peer's IRQ 120.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DispatchTarget {
    Local,
    Remote,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WakeMode {
    Task,
    Handler,
}

/// The release's primitives, keyed by the owner record the ABI supplies.
pub trait Release: Machine {
    fn context(&self, domain: Domain) -> KernelContext;
    fn reset_task(&self, task: Task);
    fn prepare(&self, owner: KernelContext, task: Task) -> Selection;
    fn insert(&self, owner: KernelContext, task: Task) -> Selection;
    fn remove_timer(&self, owner: KernelContext, entry: GuestAddress);
    fn release(&self, owner: KernelContext, task: Task) -> Selection;
}

/// Releases and restores any saved mask on drop.
pub struct SchedulerGuard<'a, M: Wake + ?Sized> {
    machine: &'a M,
    domain: Domain,
    saved: Option<SavedInterrupts>,
    released: bool,
}

impl<'a, M: Wake + ?Sized> SchedulerGuard<'a, M> {
    pub(crate) fn new(machine: &'a M, domain: Domain, saved: Option<SavedInterrupts>) -> Self {
        Self { machine, domain, saved, released: false }
    }

    /// Idempotent.
    pub fn release(&mut self) {
        if !self.released {
            self.machine.release_scheduler(self.domain);
            self.released = true;
        }
    }
}

impl<M: Wake + ?Sized> Drop for SchedulerGuard<'_, M> {
    fn drop(&mut self) {
        self.release();
        if let Some(saved) = self.saved {
            self.machine.restore_interrupts(saved);
        }
    }
}

pub trait Wake: ObjectLock + Release {
    fn lock_scheduler(&self, domain: Domain) -> SchedulerGuard<'_, Self>
    where
        Self: Sized;
    fn release_scheduler(&self, domain: Domain);
    /// T+0x20.
    fn waiter_domain(&self, task: Task) -> Domain;
    /// The owner record's `+0x00` id word.
    fn record_id(&self, owner: KernelContext) -> u32;
    /// A `0x44018` / B `0xd3fd4`.
    fn notify(&self, id: u32) -> DispatchTarget;
    /// A `0x43640` / B `0xd3640`; entry overwrites r0 before selecting a task.
    fn dispatch(&self, code: i32);
    /// The entry domain's reschedule word, consumed at the outermost IRQ exit.
    fn request_delayed_dispatch(&self);

    /// A set of `id` was admitted and applied; `released` is the waiter's domain when it released a waiter.
    /// Called under the object lock.
    #[inline(always)]
    fn note_set(&self, _id: FlagId, _wake: WakeMode, _released: Option<Domain>) {}
    /// A delete of `id` found a waiter; called under the object lock.
    #[inline(always)]
    fn note_delete_waiter(&self, _id: FlagId) {}
    /// The lost-set control drops this set of `id`; called under the object lock.
    #[inline(always)]
    fn control_drop_set(&self, _id: FlagId) -> bool {
        false
    }
}

pub(crate) fn unlink<M: Machine>(m: &M, task: Task) {
    let prev = m.load_word(task.prev());
    let next = m.load_word(task.next());
    m.store_word(GuestAddress(prev), next);
    m.store_word(GuestAddress(next).offset(0x04), prev);
}

/// The wait-block completion the release stores. The discriminant is the word the release writes.
#[repr(i32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitCompletion {
    Satisfied = 0,
    /// A forced release or delete; the raw ABI code is -49 and carries no further cause.
    Released = -49,
}

impl WaitCompletion {
    pub const fn code(self) -> i32 {
        self as i32
    }
}

/// [`Release`] as the shared release's machine.
struct Waits<'a, M>(&'a M);

impl<M: Release> WaitMachine for Waits<'_, M> {
    #[inline(always)]
    fn complete(&self, owner: KernelContext, task: Task) -> Selection {
        release_ready(self.0, owner, task)
    }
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

/// [`wait::complete`], out of line in the family carriers.
#[cfg_attr(feature = "family", inline(never))]
fn release_ready<M: Release>(m: &M, owner: KernelContext, task: Task) -> Selection {
    wait::complete(&Waits(m), owner, task)
}

/// The stock wait release, A `0x44568` / B `0xd4528`, over the S1 primitives.
pub fn release<M: Release>(m: &M, owner: KernelContext, task: Task) -> Selection {
    release_with(m, owner, task, WaitCompletion::Satisfied)
}

/// [`wait::release`] or [`wait::forced_release`] by `completion`, as their detach step then [`wait::finish`].
#[cfg_attr(feature = "family", inline(never))]
pub fn release_with<M: Release>(
    m: &M,
    owner: KernelContext,
    task: Task,
    completion: WaitCompletion,
) -> Selection {
    let waits = &Waits(m);
    let wait = wait::detach_timer(waits, owner, task);
    let result = match completion {
        WaitCompletion::Satisfied => wait::WaitResult::Satisfied,
        WaitCompletion::Released => {
            // The seeded mutant forces the release without the object-queue unlink.
            if !cfg!(rtos_objects_no_unlink) {
                wait::unlink_queued(waits, task);
            }
            wait::WaitResult::Released
        }
    };
    wait::finish(waits, owner, task, wait, result)
}

/// Inserts the waiter at the tail (FIFO) or before the first strictly greater priority, so equal
/// priorities keep arrival order.
#[cfg_attr(feature = "family", inline(never))]
pub fn queue_insert<M: Machine>(m: &M, task: Task, queue: WaitQueue, order: QueueOrder) {
    let head = queue.0;
    let (mut at, mut next) = (GuestAddress(m.load_word(queue.prev())), head);
    if order == QueueOrder::Priority {
        at = head;
        next = GuestAddress(m.load_word(head));
        let candidate = m.load_byte(task.priority());
        while next.0 != head.0 {
            let existing = Task(next);
            if m.load_byte(existing.priority()) > candidate {
                break;
            }
            at = next;
            next = GuestAddress(m.load_word(existing.next()));
        }
    }
    m.store_word(task.next(), next.0);
    m.store_word(task.prev(), at.0);
    m.store_word(GuestAddress(at.0), task.0 .0);
    m.store_word(GuestAddress(next.0).offset(0x04), task.0 .0);
}

fn dispatch_after<M: Wake>(m: &M, owner: KernelContext, released: Selection) -> bool {
    match released {
        Selection::Unchanged => false,
        Selection::Changed => m.notify(m.record_id(owner)) == DispatchTarget::Local,
    }
}

/// Slot `+0x88`.
pub fn set_flag<M: Wake>(m: &M, id: FlagId, bits: Pattern) {
    set_flag_mode(m, id, bits, WakeMode::Task);
}

/// Slot `+0x8c`.
pub fn set_flag_handler<M: Wake>(m: &M, id: FlagId, bits: Pattern) {
    set_flag_mode(m, id, bits, WakeMode::Handler);
}

#[cfg_attr(feature = "family", inline(never))]
fn set_flag_mode<M: Wake>(m: &M, id: FlagId, bits: Pattern, wake: WakeMode) {
    let words = id.domain.words();
    let control = words.flag_control(id.slot);
    let config = words.flag_config(id.slot);
    let lock = words.context(id.domain).object_lock();
    let mut object = m.lock_object(lock);
    let dispatch = (|| {
        if m.control_drop_set(id) {
            return false;
        }
        let waiter = m.load_word(control.queue().next());
        if waiter == control.0 .0 {
            let pattern = m.load_word(control.pattern()) | bits.0;
            m.store_word(control.pattern(), pattern);
            m.note_set(id, wake, None);
            return false;
        }
        let task = Task(GuestAddress(waiter));
        let owner_domain = m.waiter_domain(task);
        let owner = m.context(owner_domain);
        // Stock `+0x8c` releases through the flag's domain record (`handler-set-waiter-domain`).
        let release_owner = match wake {
            WakeMode::Handler if cfg!(feature = "handler-flag-domain") => m.context(id.domain),
            _ => owner,
        };
        let mut scheduler = m.lock_scheduler(owner_domain);
        let result = (|| {
            let pattern = m.load_word(control.pattern()) | bits.0;
            m.store_word(control.pattern(), pattern);
            let wait = FlagWait(GuestAddress(m.load_word(task.wait())));
            let want = Pattern(m.load_word(wait.pattern()));
            let mode = MatchMode::from_stored(m.load_word(wait.mode()));
            let mut current = Pattern(pattern);
            match check(&mut current, want, mode, false) {
                Some(reported) => {
                    let clear_on_match =
                        m.load_word(config.attributes()) & FlagConfig::CLEAR_ON_MATCH != 0;
                    m.store_word(wait.result(), reported.0);
                    if clear_on_match {
                        m.store_word(control.pattern(), 0);
                    }
                    unlink(m, task);
                    m.note_set(id, wake, Some(owner_domain));
                    dispatch_after(m, owner, m.release(release_owner, task))
                }
                None => {
                    m.note_set(id, wake, None);
                    false
                }
            }
        })();
        scheduler.release();
        result
    })();
    object.release();
    if dispatch {
        match wake {
            WakeMode::Task => m.dispatch(-43),
            WakeMode::Handler => m.request_delayed_dispatch(),
        }
    }
}

fn append_fifo<M: Machine>(m: &M, control: MailboxControl, message: Message) {
    m.store_word(message.next(), 0);
    let head = m.load_word(control.head());
    if head != 0 {
        let tail = m.load_word(control.tail());
        m.store_word(Message(GuestAddress(tail)).next(), message.0 .0);
    } else {
        m.store_word(control.head(), message.0 .0);
    }
    m.store_word(control.tail(), message.0 .0);
}

fn insert_by_priority<M: Machine>(
    m: &M,
    control: MailboxControl,
    message: Message,
    priority: MessagePriority,
) {
    let mut link = control.head();
    let mut next = m.load_word(control.head());
    while next != 0 {
        let entry = Message(GuestAddress(next));
        if priority.get() < m.load_word(entry.priority()) {
            break;
        }
        link = entry.next();
        next = m.load_word(entry.next());
    }
    m.store_word(message.next(), next);
    m.store_word(link, message.0 .0);
}

/// Slot `+0xd4`.
#[cfg_attr(feature = "family", inline(never))]
pub fn send<M: Wake>(m: &M, id: MailboxId, message: Message, priority: Option<MessagePriority>) {
    let words = id.domain.words();
    let control = words.mailbox_control(id.slot);
    let lock = words.context(id.domain).object_lock();
    let mut object = m.lock_object(lock);
    let dispatch = (|| {
        let waiter = m.load_word(control.queue().next());
        if waiter == control.0 .0 {
            match priority {
                Some(priority) => insert_by_priority(m, control, message, priority),
                None => append_fifo(m, control, message),
            }
            return false;
        }
        let task = Task(GuestAddress(waiter));
        let owner_domain = m.waiter_domain(task);
        let owner = m.context(owner_domain);
        let wait = MailboxWait(GuestAddress(m.load_word(task.wait())));
        m.store_word(wait.message(), message.0 .0);
        let mut scheduler = m.lock_scheduler(owner_domain);
        let result = (|| {
            unlink(m, task);
            dispatch_after(m, owner, m.release(owner, task))
        })();
        scheduler.release();
        result
    })();
    object.release();
    if dispatch {
        m.dispatch(-63);
    }
}
