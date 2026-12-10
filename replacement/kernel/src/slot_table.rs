//! Every guest address the kernel crate uses is here.

use crate::{Error, Form, IrqState, SemaphoreId, Status, TaskId, Timeout};
#[cfg(target_arch = "arm")]
use crate::{Backend, Kernel};
#[cfg(target_arch = "arm")]
mod messages;
#[cfg(target_arch = "arm")]
mod task;

/// The stock kernel's interface root: one word per core, each the core's slot block.
pub(crate) const ROOT_TABLE: u32 = 0x96bd20;
pub(crate) const CORE_SLOT: u32 = 0x1618;
pub(crate) const TASK_SLOT: u32 = 0x16c;
pub(crate) const HANDLER_SLOT: u32 = 0x148;
pub(crate) const IRQ_MASK_SLOT: u32 = 0x164;
pub(crate) const IRQ_RESTORE_SLOT: u32 = 0x168;
pub(crate) const WAIT_SLOT: u32 = 0x7c;
pub(crate) const SIGNAL_SLOT: u32 = 0x6c;
pub(crate) const HANDLER_SIGNAL_SLOT: u32 = 0x70;
/// Task sleep, `slp_tsk`: both loaders' `s3c_sleep` (`rtos_scheduler/src/s3c.rs`), entered at 0x45cd4 / 0xd5c94.
pub(crate) const SLEEP_SLOT: u32 = 0x24;
/// Dispatch-prohibited sense, `sns_dpn`: both loaders' `slot_154` (`rtos_own_first/src/lib.rs`).
pub(crate) const DISPATCH_PROHIBITED_SLOT: u32 = 0x154;
pub(crate) const SEMAPHORE_CLASSES: u32 = 0x93e6f4;
pub(crate) const SEMAPHORE_CLASS_LIMIT: u32 = 169;
pub(crate) const ERROR_STATUS: u32 = 0x40a0f82c;
pub(crate) const ERROR_CALLBACK: u32 = 0x4089ea8c;
/// The image's critical section, which masks IRQ, takes the shared word and returns the prior state.
pub(crate) const CRITICAL_ENTER: u32 = 0x7235d8;
/// Its release, which counts down, releases the word and restores the prior state.
pub(crate) const CRITICAL_EXIT: u32 = 0x7236b0;

pub(crate) trait Guest {
    /// # Safety
    /// `address` must name a mapped, aligned word.
    unsafe fn read32(&self, address: u32) -> u32;
    /// # Safety
    /// `address` must name a mapped, aligned word.
    unsafe fn write32(&self, address: u32, value: u32);
    /// # Safety
    /// `address` must name an A32 code word that returns to its caller.
    unsafe fn enter(&self, address: u32, arguments: [u32; 3]) -> u32;
    /// # Safety
    /// The console store must be mapped and the caller must hold the critical section.
    unsafe fn console(&self, kind: u32, semaphore: u32, status: i32);
    /// # Safety
    /// The stock critical section must be mapped.
    unsafe fn critical_enter(&self) -> u32;
    /// # Safety
    /// `saved` must be a word `critical_enter` returned.
    unsafe fn critical_exit(&self, saved: u32);
    /// # Safety
    /// As `enter`.
    #[cfg(all(xm1_c1, target_arch = "arm"))]
    unsafe fn enter_counted(&self, address: u32, arguments: [u32; 3], counter: u16) -> u32 {
        let _ = counter;
        unsafe { self.enter(address, arguments) }
    }
}

/// A slot that only reports state (core, task, handler, interrupt mask): C1 counts these entries
/// instead of recording each one.
#[cfg(not(all(xm1_c1, target_arch = "arm")))]
macro_rules! enter_state {
    ($guest:expr, $address:expr, $arguments:expr, $counter:expr) => { $guest.enter($address, $arguments) };
}
#[cfg(all(xm1_c1, target_arch = "arm"))]
macro_rules! enter_state {
    ($guest:expr, $address:expr, $arguments:expr, $counter:expr) => { $guest.enter_counted($address, $arguments, $counter) };
}

/// C1 telemetry of the kernel crate; the site table is `replacement/saclac/c1-sites.json`.
#[cfg(all(xm1_c1, target_arch = "arm"))]
pub mod c1 {
    pub const ENTER_SLOT: u16 = 0x0101;
    pub const MESSAGE_WORD: u16 = 0x0181;
    pub const TASK_ENTRY: u16 = 0x0182;
    pub const KERNEL_POST: u16 = 0x0202;
    /// Owned counters of the state slots.
    pub const CORE_INDEX: u16 = 0;
    pub const CURRENT_TASK: u16 = 1;
    pub const IN_HANDLER: u16 = 2;
    pub const IRQ_MASK: u16 = 3;
    pub const IRQ_RESTORE: u16 = 4;

    pub(crate) fn count(counter: u16) {
        if let Some(index) = xm1_trace::owned_counter(counter) { xm1_trace::count(index) }
    }

    /// `address` entered as a retained function: an enter record before, a return record with
    /// r0 after.
    #[inline(always)]
    pub(crate) fn traced(site: u16, address: u32, call: impl FnOnce() -> u32) -> u32 {
        let (_, caller) = xm1_trace::registers();
        xm1_trace::retained_enter(site, 0, address, caller);
        let result = call();
        xm1_trace::retained_return(site, 0, address, result);
        result
    }

    pub(crate) unsafe fn raw(address: u32, arguments: [u32; 3]) -> u32 {
        unsafe { xm1_kernel_enter_slot_untraced(address, arguments[0], arguments[1], arguments[2]) }
    }

    /// `xm1_kernel_enter_slot` without its records, for the counted state slots and the trace's
    /// own task context: one named function holds this indirect call, so C1's stack declarations
    /// can give it `xm1_kernel_enter_slot`'s targets (`replacement/saclac/c1-transfer-adjustments.json`).
    #[no_mangle]
    #[inline(never)]
    pub unsafe extern "C" fn xm1_kernel_enter_slot_untraced(address: u32, first: u32, second: u32, third: u32) -> u32 {
        let entry: unsafe extern "C" fn(u32, u32, u32) -> u32 = unsafe { core::mem::transmute(address as usize) };
        unsafe { entry(first, second, third) }
    }

    /// The running task through the core and task slots, without telemetry: 1..=0x7f, else 0
    /// (no published root yet, or no task).
    pub fn task_context() -> u8 {
        use super::{ROOT_TABLE, CORE_SLOT, TASK_SLOT};
        let read = |address: u32| unsafe { core::ptr::read_volatile(address as *const u32) };
        let root = read(ROOT_TABLE);
        if root == 0 { return 0; }
        let core = unsafe { raw(read(root + CORE_SLOT), [0; 3]) };
        if core > 1 { return 0; }
        let block = read(ROOT_TABLE + 4 * core);
        match unsafe { raw(read(block + TASK_SLOT), [0; 3]) } { task @ 1..=0x7f => task as u8, _ => 0 }
    }

    /// The post result word of `xm1_trace::kernel_post`.
    pub fn post_result(result: &Result<(), crate::PostError>) -> u32 {
        match result {
            Ok(()) => 0,
            Err(crate::PostError::TooLong) => 1,
            Err(crate::PostError::NoBlock) => 2,
            Err(crate::PostError::Kernel(error)) => 3 | (error_index(*error) << 8),
        }
    }

    /// The error's index in `xm1_kernel::Error`'s declaration order.
    fn error_index(error: crate::Error) -> u32 {
        use crate::Error::*;
        match error { Parameter => 0, InvalidId => 1, Context => 2, Busy => 3, State => 4, NotCreated => 5, Overflow => 6, Released => 7, TimedOut => 8, Other(_) => 9 }
    }
}

pub struct SlotTable;

pub(crate) fn core_index<G: Guest>(guest: &G) -> u32 {
    unsafe {
        let block = guest.read32(ROOT_TABLE);
        enter_state!(guest, guest.read32(block + CORE_SLOT), [0, 0, 0], c1::CORE_INDEX)
    }
}

pub(crate) fn block<G: Guest>(guest: &G) -> u32 {
    let core = core_index(guest);
    unsafe { guest.read32(ROOT_TABLE + 4 * core) }
}

pub(crate) fn current_task<G: Guest>(guest: &G) -> Option<TaskId> {
    let block = block(guest);
    let word = unsafe { enter_state!(guest, guest.read32(block + TASK_SLOT), [0, 0, 0], c1::CURRENT_TASK) };
    u8::try_from(word).ok().and_then(TaskId::new)
}

pub(crate) fn in_handler<G: Guest>(guest: &G) -> bool {
    let block = block(guest);
    unsafe { enter_state!(guest, guest.read32(block + HANDLER_SLOT), [0, 0, 0], c1::IN_HANDLER) == 1 }
}

pub(crate) fn irq_mask<G: Guest>(guest: &G) -> IrqState {
    let block = block(guest);
    IrqState::new(unsafe { enter_state!(guest, guest.read32(block + IRQ_MASK_SLOT), [0, 0, 0], c1::IRQ_MASK) })
}

pub(crate) fn irq_restore<G: Guest>(guest: &G, saved: IrqState) {
    let block = block(guest);
    unsafe { enter_state!(guest, guest.read32(block + IRQ_RESTORE_SLOT), [saved.word(), 0, 0], c1::IRQ_RESTORE) };
}

pub(crate) fn dispatch_prohibited<G: Guest>(guest: &G) -> bool {
    let block = block(guest);
    unsafe { guest.enter(guest.read32(block + DISPATCH_PROHIBITED_SLOT), [0, 0, 0]) != 0 }
}

/// The sleep's status, unreported: stock's wrapper `0x7240c8` reports a failure, a halted unit does not.
pub(crate) fn task_sleep<G: Guest>(guest: &G) -> Result<(), Error> {
    let block = block(guest);
    Status(unsafe { guest.enter(guest.read32(block + SLEEP_SLOT), [0, 0, 0]) } as i32).check()
}

pub(crate) fn cores_lock<G: Guest>(guest: &G) -> IrqState {
    IrqState::new(unsafe { guest.critical_enter() })
}

pub(crate) fn cores_unlock<G: Guest>(guest: &G, saved: IrqState) {
    unsafe { guest.critical_exit(saved.word()) };
}

fn id_word<G: Guest>(guest: &G, id: SemaphoreId) -> u32 {
    let number = u32::from(id.get());
    let class = if number <= SEMAPHORE_CLASS_LIMIT {
        unsafe { guest.read32(SEMAPHORE_CLASSES + 4 * (number - 1)) }
    } else {
        1
    };
    (class << 16) | number
}

/// The report stock's wrappers make for a status other than success: the console record, the status
/// word, and the installed error callback.
unsafe fn report<G: Guest>(guest: &G, kind: u32, id: SemaphoreId, status: Status) {
    unsafe {
        guest.console(kind, u32::from(id.get()), status.0);
        guest.write32(ERROR_STATUS, status.0 as u32);
        let callback = guest.read32(ERROR_CALLBACK);
        guest.enter(callback, [status.0 as u32, 0, 0]);
    }
}

pub(crate) fn semaphore_wait<G: Guest>(guest: &G, id: SemaphoreId, timeout: Timeout) -> Result<(), Error> {
    let block = block(guest);
    let word = unsafe {
        guest.enter(guest.read32(block + WAIT_SLOT), [id_word(guest, id), timeout.word(), 0])
    };
    let status = Status(word as i32);
    match status.check() {
        Ok(()) => Ok(()),
        Err(Error::TimedOut) => Err(Error::TimedOut),
        Err(error) => {
            unsafe { report(guest, 24, id, status) };
            Err(error)
        }
    }
}

pub(crate) fn semaphore_signal<G: Guest>(guest: &G, id: SemaphoreId, form: Form) -> Result<(), Error> {
    let block = block(guest);
    let slot = match form {
        Form::Task => SIGNAL_SLOT,
        Form::Handler => HANDLER_SIGNAL_SLOT,
    };
    let word = unsafe { guest.enter(guest.read32(block + slot), [id_word(guest, id), 0, 0]) };
    let status = Status(word as i32);
    match status.check() {
        Ok(()) => Ok(()),
        Err(error) => {
            unsafe { report(guest, 25, id, status) };
            Err(error)
        }
    }
}

#[cfg(target_arch = "arm")]
pub(crate) struct StockGuest;

#[cfg(target_arch = "arm")]
impl Guest for StockGuest {
    unsafe fn read32(&self, address: u32) -> u32 {
        unsafe { core::ptr::read_volatile(address as *const u32) }
    }
    unsafe fn write32(&self, address: u32, value: u32) {
        unsafe { core::ptr::write_volatile(address as *mut u32, value) }
    }
    unsafe fn enter(&self, address: u32, arguments: [u32; 3]) -> u32 {
        unsafe { xm1_kernel_enter_slot(address, arguments[0], arguments[1], arguments[2]) }
    }
    unsafe fn console(&self, kind: u32, semaphore: u32, status: i32) {
        unsafe { xm1_kernel_console9(kind, semaphore, status) }
    }
    unsafe fn critical_enter(&self) -> u32 {
        unsafe { xm1_kernel_critical_enter() }
    }
    unsafe fn critical_exit(&self, saved: u32) {
        unsafe { xm1_kernel_critical_exit(saved) }
    }
    #[cfg(xm1_c1)]
    unsafe fn enter_counted(&self, address: u32, arguments: [u32; 3], counter: u16) -> u32 {
        c1::count(counter); c1_refresh_marks(counter);
        unsafe { c1::raw(address, arguments) }
    }
}

#[cfg(target_arch = "arm")]
extern "C" {
    fn xm1_kernel_console9(kind: u32, semaphore: u32, status: i32);
    fn xm1_kernel_critical_enter() -> u32;
    fn xm1_kernel_critical_exit(saved: u32);
}

/// Enters a slot block's stock function word.
#[cfg(target_arch = "arm")]
#[no_mangle]
#[inline(never)]
pub unsafe extern "C" fn xm1_kernel_enter_slot(address: u32, first: u32, second: u32, third: u32) -> u32 {
    let entry: unsafe extern "C" fn(u32, u32, u32) -> u32 = unsafe { core::mem::transmute(address as usize) };
    #[cfg(xm1_c1)]
    return c1::traced(c1::ENTER_SLOT, address, || unsafe { entry(first, second, third) });
    unsafe { entry(first, second, third) }
}

impl crate::sealed::Sealed for SlotTable {}

#[cfg(target_arch = "arm")]
impl Backend for SlotTable {
    type Message = messages::ReceivedBlock;
    fn current_task(&self) -> Option<TaskId> { current_task(&StockGuest) }
    fn in_handler(&self) -> bool { in_handler(&StockGuest) }
    fn irq_mask(&self) -> IrqState { irq_mask(&StockGuest) }
    fn irq_restore(&self, saved: IrqState) { irq_restore(&StockGuest, saved) }
    fn cores_lock(&self) -> IrqState { cores_lock(&StockGuest) }
    fn cores_unlock(&self, saved: IrqState) { cores_unlock(&StockGuest, saved) }
    fn semaphore_wait(&self, id: SemaphoreId, timeout: Timeout) -> Result<(), Error> { semaphore_wait(&StockGuest, id, timeout) }
    fn semaphore_signal(&self, id: SemaphoreId, form: Form) -> Result<(), Error> { semaphore_signal(&StockGuest, id, form) }
    fn semaphore_wait_word(&self, word: crate::SemaphoreWord, timeout: Timeout) -> Result<(), Error> {
        match word.id() {
            Ok(id) => semaphore_wait(&StockGuest, id, timeout),
            Err(_) => messages::semaphore_wait_word(word, timeout),
        }
    }
    fn semaphore_signal_word(&self, word: crate::SemaphoreWord, form: Form) -> Result<(), Error> {
        match word.id() {
            Ok(id) => semaphore_signal(&StockGuest, id, form),
            Err(_) => messages::semaphore_signal_word(word),
        }
    }
    // The Root census observer traces this function's entry in the fixed bank.
    #[cfg(not(xm1_c1))]
    #[inline(never)]
    fn message_post(&self, id: crate::QueueId, form: Form, header: crate::Header, payload: &[u8]) -> Result<(), crate::PostError> { messages::post(id, form, header, payload) }
    #[cfg(xm1_c1)]
    #[inline(never)]
    fn message_post(&self, id: crate::QueueId, form: Form, header: crate::Header, payload: &[u8]) -> Result<(), crate::PostError> {
        let result = messages::post(id, form, header, payload);
        let context = if xm1_trace::mode_context() == 0 { c1::task_context() } else { 0 };
        xm1_trace::kernel_post(c1::KERNEL_POST, context, id.get(), header.operation, c1::post_result(&result));
        result
    }
    fn message_receive(&self, id: crate::QueueId, timeout: Timeout) -> Result<Self::Message, Error> { messages::receive(id, timeout) }
    fn queue_create(&self, id: crate::QueueId, config: crate::QueueConfig) -> Result<(), Error> { messages::create(id, config) }
    fn queue_delete(&self, id: crate::QueueId) -> Result<(), Error> { messages::delete(id) }
    fn semaphore_create_binary(&self) -> crate::SemaphoreWord { messages::semaphore_create_binary() }
    fn semaphore_delete(&self, id: SemaphoreId) -> Result<(), Error> { messages::semaphore_delete(id) }
    fn semaphore_try_take(&self, word: crate::SemaphoreWord) -> Result<(), Error> { messages::semaphore_try_take(word) }
    fn flags_wait_any(&self, id: TaskId, bits: crate::FlagBits, timeout: Timeout) -> Result<crate::FlagBits, Error> { messages::flags_wait(id, bits, timeout) }
    fn flags_clear(&self, id: TaskId) -> Result<(), Error> { messages::flags_clear(id) }
    fn flags_set(&self, id: TaskId, bits: crate::FlagBits, form: Form) -> Result<(), Error> { messages::flags_set(id, bits, form) }
    fn dispatch_disable(&self) -> Result<(), Error> { messages::dispatch_disable() }
    fn dispatch_enable(&self) -> Result<(), Error> { messages::dispatch_enable() }
    fn dispatch_prohibited(&self) -> bool { dispatch_prohibited(&StockGuest) }
    fn task_sleep(&self) -> Result<(), Error> { task_sleep(&StockGuest) }
}

#[cfg(target_arch = "arm")]
impl Kernel<SlotTable> {
    /// # Safety
    /// The words at 0x96bd20 and 0x96bd24 hold the two kernels' root blocks.
    pub const unsafe fn stock() -> Self { Kernel::new(SlotTable) }
}

/// Admission metadata emitted by a consuming image as `XM1_KERNEL_BOUNDARY`.
///
/// Property and bank roots use [`BASIC_BOUNDARY`]; the time-services root uses
/// [`FULL_BOUNDARY`]. Libraries do not emit the wire symbol.
/// The wire layout is three header words, window pairs, then entry addresses.
#[cfg(target_arch = "arm")]
#[repr(C)]
pub struct Boundary<const W: usize, const E: usize> {
    magic: u32,
    window_count: u32,
    entry_count: u32,
    windows: [(u32, u32); W],
    entries: [*const (); E],
}

#[cfg(target_arch = "arm")]
unsafe impl<const W: usize, const E: usize> Sync for Boundary<W, E> {}

/// The class window includes the folded base for `id - 1`.
#[cfg(target_arch = "arm")]
pub const BASIC_BOUNDARY: Boundary<4, 12> = Boundary {
    magic: 0x314e524b,
    window_count: 4,
    entry_count: 12,
    windows: [
        (ROOT_TABLE, ROOT_TABLE + 8),
        (SEMAPHORE_CLASSES - 4, SEMAPHORE_CLASSES + 4 * (SEMAPHORE_CLASS_LIMIT + 1)),
        (ERROR_STATUS, ERROR_STATUS + 4),
        (ERROR_CALLBACK, ERROR_CALLBACK + 4),
    ],
    entries: [
        core_index::<StockGuest> as *const (),
        block::<StockGuest> as *const (),
        report::<StockGuest> as *const (),
        <SlotTable as Backend>::current_task as *const (),
        <SlotTable as Backend>::in_handler as *const (),
        <SlotTable as Backend>::irq_mask as *const (),
        <SlotTable as Backend>::irq_restore as *const (),
        <SlotTable as Backend>::cores_lock as *const (),
        <SlotTable as Backend>::cores_unlock as *const (),
        <SlotTable as Backend>::semaphore_wait as *const (),
        <SlotTable as Backend>::semaphore_signal as *const (),
        xm1_kernel_enter_slot as *const (),
    ],
};

/// Time-services capabilities, including retained creation-word wait and signal.
#[cfg(target_arch = "arm")]
pub const FULL_BOUNDARY: Boundary<7, 26> = Boundary {
    magic: 0x314e524b,
    window_count: 7,
    entry_count: 26,
    windows: [
        BASIC_BOUNDARY.windows[0],
        BASIC_BOUNDARY.windows[1],
        BASIC_BOUNDARY.windows[2],
        BASIC_BOUNDARY.windows[3],
        (messages::CLASSES, messages::CLASSES + 4 * 120),
        (messages::CAPACITIES, messages::CAPACITIES + 4 * 120),
        (messages::POST_HOOK, messages::POST_HOOK + 4),
    ],
    entries: [
        BASIC_BOUNDARY.entries[0],
        BASIC_BOUNDARY.entries[1],
        BASIC_BOUNDARY.entries[2],
        BASIC_BOUNDARY.entries[3],
        BASIC_BOUNDARY.entries[4],
        BASIC_BOUNDARY.entries[5],
        BASIC_BOUNDARY.entries[6],
        BASIC_BOUNDARY.entries[7],
        BASIC_BOUNDARY.entries[8],
        <SlotTable as Backend>::semaphore_wait_word as *const (),
        <SlotTable as Backend>::semaphore_signal_word as *const (),
        BASIC_BOUNDARY.entries[11],
        <SlotTable as Backend>::message_post as *const (),
        <SlotTable as Backend>::message_receive as *const (),
        <SlotTable as Backend>::queue_create as *const (),
        <SlotTable as Backend>::queue_delete as *const (),
        <SlotTable as Backend>::semaphore_create_binary as *const (),
        <SlotTable as Backend>::semaphore_delete as *const (),
        <SlotTable as Backend>::semaphore_try_take as *const (),
        <SlotTable as Backend>::flags_wait_any as *const (),
        <SlotTable as Backend>::flags_clear as *const (),
        <SlotTable as Backend>::flags_set as *const (),
        <SlotTable as Backend>::dispatch_disable as *const (),
        <SlotTable as Backend>::dispatch_enable as *const (),
        <SlotTable as crate::TaskBackend>::task_create as *const (),
        <SlotTable as crate::TaskBackend>::task_delete as *const (),
    ],
};

/// Body-B candidate C1: core 1's stack marks. No milestone runs on core 1, and its tasks barely use
/// the owned object family (one domain-B wait per session); the owned code they do run often is
/// this current-task slot (hundreds of queries per route). So every 16th task-context query on
/// core 1 paints (once) and reads its handler stack; the cost is the scan's reads and
/// `refresh_stack_marks`'s frames on the querying task's stack. Core 0 refreshes once per Root
/// cycle in the bank's driver.
#[cfg(all(xm1_c1, target_arch = "arm"))]
fn c1_refresh_marks(counter: u16) {
    use core::sync::atomic::{AtomicU32, Ordering};
    static QUERIES: AtomicU32 = AtomicU32::new(0);
    if counter == c1::CURRENT_TASK
        && xm1_trace::current_core() == 1
        && xm1_trace::mode_context() == 0
        && QUERIES.fetch_add(1, Ordering::Relaxed) % 16 == 0
    {
        xm1_trace::refresh_stack_marks();
    }
}

/// The core-1 task-panic control (`-c1-panic-core1-task`, never shipped): the first task-context
/// `Kernel::context` on core 1 at or after the terminal-event kernel tick (`saclac`
/// `c1::TERMINAL_EVENT_TICK`, the core-0 tick word read through its uncached alias) panics, through the
/// bank's panic handler. On the scenario-v3 idle route core 1 runs owned code in task context only and
/// none in its handlers; its owned kernel queries come through `Kernel::context` (TerminalEvents run
/// 20261210T052602Z-te-c1-core1-callers). The halt park takes `Kernel::task`, never `context`, so the
/// panic path does not reach this trigger again.
#[cfg(all(xm1_c1_panic_core1_task, target_arch = "arm"))]
pub(crate) fn c1_terminal_event() {
    if xm1_trace::current_core() == 1
        && xm1_trace::mode_context() == 0
        && unsafe { core::ptr::read_volatile(0x400c_0800 as *const u32) } >= 880
    {
        panic!("C1 terminal-event control: core-1 task panic");
    }
}
