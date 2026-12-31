use crate::{area::{Area, Arena}, cyclic::{Callbacks, Slot}, Status};
use core::{cell::Cell, mem::transmute, ptr::{read_volatile, write_volatile}};

/// The kernel interface tables of loaders A and B, by core.
const ROOTS: u32 = 0x96bd20;
const CURRENT_CORE: u32 = 0x1618;
/// The class of each task's and queue's object: the core that holds it, from 1.
const CLASSES: u32 = 0x7cad9c;
const SEMAPHORE_CLASSES: u32 = 0x93e6f4;
/// Stock numbers semaphores of core 0 above this one without a class entry.
const LAST_CLASSED_SEMAPHORE: i32 = 169;
/// The highest number not yet given to a semaphore created without one.
const NEXT_SEMAPHORE: u32 = 0x40a0_f86c;
const LAST_FIXED_SEMAPHORE: i32 = 168;

const ERROR_WORD: u32 = 0x40a0_f82c;
const SLEEP_ERROR_WORD: u32 = 0x9121b8;
const ERROR_CALLBACK: u32 = 0x4089_ea8c;
const MESSAGE_HOOK: u32 = 0x4089_ea94;

const CALLBACKS: u32 = 0x409c_3500;
const QUEUE_AREAS: u32 = 0x409c_3904;
const QUEUE_NEXT: u32 = 0x4089_ea90;
const QUEUE_END: u32 = 0x409c_4460 + 0x4b000;
/// The areas of the queues' own words follow those of 120 queues' messages, both by the number less one.
const QUEUE_HEADS: u32 = 119;
const QUEUE_HEAD_ADDRESSES: u32 = 0x40a0_f870;
const QUEUE_MESSAGE_BYTES: u32 = 0x40a0_fa50;
/// Address and size of each queue's messages.
const QUEUE_MESSAGES: u32 = 0x40a0_f464;
const STACK_AREAS: u32 = 0x40a0_fc44;
const STACK_NEXT: u32 = 0x4089_ea98;
const STACK_END: u32 = 0x40a1_0200 + 0x4a000;
const ALIAS: u32 = 0x4000_0000;
const AREA_LOCK: u32 = 0x409c_280c;

const TASK_RECORDS: u32 = 0x184;
const TASK_RECORD_BYTES: u32 = 44;

const STREAM: u32 = 0x40a5_b5e0;
const STREAM_BUFFER: u32 = 0x41ac_9800;
const STREAM_BYTES: u32 = 0x2000;
const STREAM_HEADER: u32 = 8;

extern "C" {
    fn xm1_stock_error(status: Status);
    fn xm1_stock_log(service: Service, number: u32, status: Status);
    fn xm1_stock_note(kind: u32, number: u32, detail: u32);
    fn xm1_stock_copy(to: u32, from: u32, bytes: u32);
    fn xm1_stock_fill(to: u32, value: u32, bytes: u32);
    fn xm1_stock_lock(lock: u32, owner: u32);
    fn xm1_stock_unlock(lock: u32);
    fn xm1_stock_mask() -> u32;
    fn xm1_stock_restore(mask: u32);
    fn xm1_stock_release_stack(index: u32);
}

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
unsafe fn store(address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
unsafe fn cell<'a>(address: u32) -> &'a Cell<u32> { unsafe { &*(address as *const Cell<u32>) } }
fn callbacks() -> &'static Callbacks { unsafe { &*(CALLBACKS as *const Callbacks) } }

/// The numbers under which loader A's log files a refused service.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Service {
    DeleteTask = 4,
    DisableDispatch = 11,
    EnableDispatch = 12,
    WaitFlags = 18,
    CreateSemaphore = 21,
    DeleteSemaphore = 22,
    PollSemaphore = 23,
    CreateMessages = 34,
    TakeArea = 37,
    PollMessage = 30,
    RegisterCallback = 32,
    CreateQueue = 48,
    Sleep = 55,
    WakeTask = 56,
    SleepFor = 58,
    GetPriority = 60,
}

/// The offsets of the services in a kernel's interface table.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Entry {
    DeleteTask = 0x04,
    CancelStarts = 0x10,
    ExitTask = 0x14,
    TerminateTask = 0x18,
    GetPriority = 0x20,
    Sleep = 0x24,
    SleepFor = 0x28,
    WakeTask = 0x2c,
    WakeTaskFromHandler = 0x30,
    CreateSemaphore = 0x64,
    DeleteSemaphore = 0x68,
    PollSemaphore = 0x78,
    DeleteFlags = 0x84,
    WaitFlags = 0x9c,
    CreateQueue = 0xa0,
    DeleteQueue = 0xa4,
    PollMessage = 0xc4,
    CreateMessages = 0xe4,
    ReleaseBlock = 0xf8,
    CreateCyclic = 0x108,
    DeleteCyclic = 0x10c,
    StartCyclic = 0x110,
    StopCyclic = 0x114,
    DisableDispatch = 0x140,
    EnableDispatch = 0x144,
    InHandler = 0x148,
    Mask = 0x164,
    Restore = 0x168,
    RunningTask = 0x16c,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct Core(u32);

impl Core {
    #[inline(always)]
    fn current() -> Self { unsafe { Self(transmute::<usize, unsafe extern "C" fn() -> u32>(load(load(ROOTS) + CURRENT_CORE) as usize)()) } }
    #[inline(always)]
    fn kernel(self) -> Kernel { Kernel(unsafe { load(ROOTS + 4 * self.0) }) }
    #[inline(always)]
    fn class(self) -> u32 { self.0 + 1 }
}

/// The interface table of one core's kernel.
#[derive(Clone, Copy)]
#[repr(transparent)]
struct Kernel(u32);

/// A kernel object: its class in the upper half, its number in the lower.
#[derive(Clone, Copy)]
#[repr(transparent)]
struct Object(u32);

impl Object {
    #[inline(always)]
    fn of(class: u32, number: u32) -> Self { Self(class << 16 | number & 0xffff) }
    #[inline(always)]
    fn class(self) -> u32 { self.0 >> 16 }
}

/// The object of task or queue `number`.
#[inline(never)]
fn object(number: u32) -> Object { Object::of(unsafe { load(CLASSES.wrapping_add(4 * (number & 0xffff)).wrapping_sub(4)) }, number) }

#[inline(never)]
fn semaphore(number: u32) -> Object {
    if number as i32 > LAST_CLASSED_SEMAPHORE { return Object::of(1, number); }
    Object::of(unsafe { load(SEMAPHORE_CLASSES.wrapping_add(4 * (number & 0xffff)).wrapping_sub(4)) }, number)
}

impl Kernel {
    #[inline(always)]
    fn current() -> Self { Core::current().kernel() }
    #[inline(always)]
    fn entry(self, entry: Entry) -> usize { unsafe { load(self.0 + entry as u32) as usize } }
    #[inline(always)]
    fn ask(self, entry: Entry) -> u32 { unsafe { transmute::<usize, unsafe extern "C" fn() -> u32>(self.entry(entry))() } }
    #[inline(always)]
    fn call(self, entry: Entry, first: u32, second: u32) -> Status { unsafe { transmute::<usize, unsafe extern "C" fn(u32, u32) -> Status>(self.entry(entry))(first, second) } }
    #[inline(always)]
    fn on(self, entry: Entry, object: Object) -> Status { self.call(entry, object.0, 0) }
    #[inline(always)]
    fn running(self) -> u32 { self.ask(Entry::RunningTask) }
    #[inline(always)]
    fn masked<T>(self, work: impl FnOnce() -> T) -> T {
        let mask = self.ask(Entry::Mask);
        let result = work();
        self.call(Entry::Restore, mask, 0);
        result
    }
}

#[inline(never)]
fn refuse(service: Service, number: u32, status: Status) -> Status {
    unsafe {
        xm1_stock_log(service, number, status);
        report(status)
    }
}

unsafe fn report(status: Status) -> Status {
    unsafe {
        store(ERROR_WORD, status.0 as u32);
        xm1_stock_error(status);
    }
    status
}

#[inline(always)]
fn answer(service: Service, number: u32, status: Status) -> Status {
    if status == Status::DONE { status } else { refuse(service, number, status) }
}

#[inline(always)]
fn waited(service: Service, number: u32, status: Status) -> Status {
    if status == Status::TIMED_OUT { status } else { answer(service, number, status) }
}

/// The handler of every cyclic object: calls the slot's own.
#[no_mangle]
pub extern "C" fn xm1_cyclic_dispatch(slot: u32) { called(slot) }

#[inline(never)]
extern "C" fn called(slot: u32) {
    unsafe { transmute::<usize, unsafe extern "C" fn(u32)>((CALLBACKS as *const u32).wrapping_add(slot as usize).read_volatile() as usize)(slot) }
}

#[inline(never)]
fn take_area(areas: u32, index: u32, bytes: u32, address: *mut u32) -> Status {
    let stacks = areas == STACK_AREAS;
    let core = Core::current();
    core.kernel().masked(|| unsafe {
        xm1_stock_lock(AREA_LOCK, if core.0 == 0 { 1 } else { 2 });
        let area = &*((areas + 12 * index) as *const Area);
        let arena = if stacks { Arena { next: cell(STACK_NEXT), end: STACK_END } } else { Arena { next: cell(QUEUE_NEXT), end: QUEUE_END } };
        let taken = area.take(arena, bytes, if stacks { ALIAS } else { 0 });
        xm1_stock_unlock(AREA_LOCK);
        match taken {
            Ok(start) => { address.write_volatile(start); Status::DONE }
            Err(status) => status,
        }
    })
}

/// # Safety
/// `address` is writable.
#[no_mangle]
pub unsafe extern "C" fn xm1_queue_area(index: u32, bytes: u32, address: *mut u32) -> Status { take_area(QUEUE_AREAS, index, bytes, address) }

/// # Safety
/// `address` is writable.
#[no_mangle]
pub unsafe extern "C" fn xm1_task_stack(index: u32, bytes: u32, address: *mut u32) -> Status { take_area(STACK_AREAS, index, bytes, address) }

/// Task 0 is the caller.
///
/// # Safety
/// `priority` is writable.
#[no_mangle]
pub unsafe extern "C" fn xm1_task_priority(task: u32, priority: *mut u32) -> Status {
    let kernel = Kernel::current();
    let task = if task == 0 { kernel.running() } else { task };
    answer(Service::GetPriority, task, kernel.call(Entry::GetPriority, object(task).0, priority as u32))
}

#[inline(never)]
fn dispatch(entry: Entry, service: Service) -> Status {
    let kernel = Kernel::current();
    let status = kernel.call(entry, 0, 0);
    if status == Status::DONE { return status; }
    refuse(service, kernel.running(), status)
}

#[no_mangle]
pub extern "C" fn xm1_dispatch_disable() -> Status { dispatch(Entry::DisableDispatch, Service::DisableDispatch) }

#[no_mangle]
pub extern "C" fn xm1_dispatch_enable() -> Status { dispatch(Entry::EnableDispatch, Service::EnableDispatch) }

#[no_mangle]
pub extern "C" fn xm1_task_wake(task: u32) -> Status {
    let kernel = Kernel::current();
    let entry = if kernel.ask(Entry::InHandler) == 1 { Entry::WakeTaskFromHandler } else { Entry::WakeTask };
    answer(Service::WakeTask, task, kernel.on(entry, object(task)))
}

/// Waits until all of the caller's flags in `flags` are set.
///
/// # Safety
/// `found` is writable.
#[no_mangle]
pub unsafe extern "C" fn xm1_flags_wait(flags: u32, found: *mut u32, timeout: u32) -> Status {
    const ALL: u32 = 0;
    let kernel = Kernel::current();
    let task = kernel.running();
    let wait: unsafe extern "C" fn(Object, u32, u32, *mut u32, u32) -> Status = unsafe { transmute(kernel.entry(Entry::WaitFlags)) };
    waited(Service::WaitFlags, task, unsafe { wait(object(task), flags, ALL, found, timeout) })
}

#[repr(C)]
struct SemaphoreForm { attributes: u32, count: u32, most: u32 }

/// Semaphore 0 takes a free number. The answer is that number, 0 for a given one, or the error.
#[no_mangle]
pub extern "C" fn xm1_semaphore_create(number: u32, count: u32) -> Status {
    let core = Core::current();
    if core.0 > 1 { return refuse(Service::CreateSemaphore, number, Status::NOT_ALLOWED); }
    let (kernel, form) = (core.kernel(), SemaphoreForm { attributes: 0, count, most: count });
    let create = |number| kernel.call(Entry::CreateSemaphore, Object::of(core.class(), number).0, &raw const form as u32);
    let own = |number: u32| unsafe { store(SEMAPHORE_CLASSES + 4 * (number - 1), core.class()) };
    if number != 0 {
        let status = create(number);
        if status == Status::DONE { own(number); }
        return answer(Service::CreateSemaphore, number, status);
    }
    let mut candidate = unsafe { load(NEXT_SEMAPHORE) } as i32;
    let mut status = Status::NO_ID;
    while candidate > LAST_FIXED_SEMAPHORE {
        status = create(candidate as u32);
        if status == Status::DONE {
            kernel.masked(|| {
                own(candidate as u32);
                unsafe { store(NEXT_SEMAPHORE, candidate as u32 - 1) };
            });
            return Status(candidate);
        }
        candidate -= 1;
    }
    refuse(Service::CreateSemaphore, candidate as u32, status)
}

#[no_mangle]
pub extern "C" fn xm1_semaphore_delete(number: u32) -> Status {
    let core = Core::current();
    let class = SEMAPHORE_CLASSES.wrapping_add(4 * number).wrapping_sub(4);
    if core.0 > 1 || unsafe { load(class) } != core.class() { return refuse(Service::CreateSemaphore, number, Status::NOT_ALLOWED); }
    let kernel = core.kernel();
    let status = kernel.on(Entry::DeleteSemaphore, semaphore(number));
    if status != Status::DONE { return refuse(Service::DeleteSemaphore, number, status); }
    kernel.masked(|| unsafe {
        store(class, 0);
        if number as i32 > load(NEXT_SEMAPHORE) as i32 { store(NEXT_SEMAPHORE, number); }
    });
    status
}

#[no_mangle]
pub extern "C" fn xm1_semaphore_poll(number: u32) -> Status {
    waited(Service::PollSemaphore, number, Kernel::current().on(Entry::PollSemaphore, semaphore(number)))
}

#[no_mangle]
pub extern "C" fn xm1_set_message_hook(hook: u32) { unsafe { store(MESSAGE_HOOK, hook) } }

#[no_mangle]
pub extern "C" fn xm1_set_error_callback(callback: u32) { unsafe { store(ERROR_CALLBACK, callback) } }

#[repr(C)]
pub struct QueueSize { messages: u32, bytes: u32 }
#[repr(C)]
struct QueueForm { attributes: u32, messages: u32, address: u32 }
#[repr(C)]
struct MessagesForm { attributes: u32, count: u32, bytes: u32, address: u32 }

/// Creates a queue on the core its class names, with room for its messages.
///
/// # Safety
/// `size` is valid.
#[no_mangle]
pub unsafe extern "C" fn xm1_queue_create(queue: u32, size: *const QueueSize) -> Status {
    let object = object(queue);
    let at = |table: u32, entry: u32| table.wrapping_add(entry * queue.wrapping_sub(1));
    let on_owner = |entry, form: u32| {
        let mask = unsafe { xm1_stock_mask() };
        let status = Core(object.class().wrapping_sub(1)).kernel().call(entry, object.0, form);
        unsafe { xm1_stock_restore(mask) };
        status
    };
    unsafe {
        let mut head = QueueForm { attributes: 0, messages: (*size).messages, address: 0 };
        let status = xm1_queue_area(queue + QUEUE_HEADS, 4 * head.messages, &mut head.address);
        if status != Status::DONE { return refuse(Service::TakeArea, queue, status); }
        store(at(QUEUE_HEAD_ADDRESSES, 4), head.address);
        let status = on_owner(Entry::CreateQueue, &raw const head as u32);
        if status != Status::DONE { return refuse(Service::CreateQueue, queue, status); }

        let bytes = (*size).bytes;
        let block = bytes.wrapping_add(4);
        let messages = at(QUEUE_MESSAGES, 8);
        store(at(QUEUE_MESSAGE_BYTES, 4), bytes);
        store(messages + 4, head.messages.wrapping_mul(block));
        let status = xm1_queue_area(queue - 1, load(messages + 4), messages as *mut u32);
        if status != Status::DONE { return refuse(Service::TakeArea, queue, status); }
        let form = MessagesForm { attributes: 0, count: head.messages, bytes: block, address: load(messages) };
        let status = on_owner(Entry::CreateMessages, &raw const form as u32);
        if status == Status::DONE { return status; }
        xm1_stock_log(Service::CreateMessages, queue, status);
        Core(object.class().wrapping_sub(1)).kernel().on(Entry::DeleteQueue, object);
        report(status)
    }
}

/// A message to a caller: header, length, and where its payload goes.
#[repr(C)]
pub struct Message { header: u32, bytes: u32, payload: u32 }

/// # Safety
/// `message` is valid, with room for the queue's longest payload at `payload`.
#[no_mangle]
pub unsafe extern "C" fn xm1_message_poll(queue: u32, message: *mut Message) -> Status {
    let (kernel, object) = (Kernel::current(), object(queue));
    let mut block = 0;
    let status = kernel.call(Entry::PollMessage, object.0, &raw mut block as u32);
    if status != Status::DONE { return waited(Service::PollMessage, queue, status); }
    unsafe {
        let block = (&raw const block).read_volatile();
        (*message).header = load(block + 4);
        let bytes = load(block + 8);
        (*message).bytes = bytes;
        if bytes != 0 { xm1_stock_copy((*message).payload, block + 12, bytes); }
        kernel.call(Entry::ReleaseBlock, object.0, block);
    }
    status
}

#[repr(C)]
struct CyclicForm { attributes: u32, argument: u32, handler: extern "C" fn(u32), period: u32, phase: u32 }

/// Calls `handler` every `period`. `kind` is 0; stock had no other.
///
/// # Safety
/// `token` is null or writable.
#[no_mangle]
pub unsafe extern "C" fn xm1_cyclic_register(period: u32, kind: u32, handler: u32, token: *mut u32) -> Status {
    let kernel = Kernel::current();
    let refused = |status| refuse(Service::RegisterCallback, kind, status);
    if token.is_null() { return refused(Status::BAD_ARGUMENT); }
    unsafe { token.write_volatile(u32::MAX) };
    if kind != 0 || handler == 0 { return refused(Status::BAD_ARGUMENT); }
    let created = kernel.masked(|| {
        let slot = callbacks().free().ok_or(Status::NO_ID)?;
        let form = CyclicForm { attributes: 0, argument: slot.0, handler: xm1_cyclic_dispatch, period, phase: period };
        let object = Object::of(1, slot.0);
        let status = kernel.call(Entry::CreateCyclic, object.0, &raw const form as u32);
        if status != Status::DONE { return Err(status); }
        let given = callbacks().claim(slot, handler, period).ok_or(Status::NO_ID)?;
        unsafe { token.write_volatile(given) };
        Ok(object)
    });
    match created {
        Ok(object) => answer(Service::RegisterCallback, kind, kernel.on(Entry::StartCyclic, object)),
        Err(status) => refused(status),
    }
}

#[no_mangle]
pub extern "C" fn xm1_cyclic_unregister(token: u32) -> Status {
    let kernel = Kernel::current();
    if let Some(slot) = callbacks().find(token) {
        let object = Object::of(1, slot.0);
        kernel.on(Entry::StopCyclic, object);
        kernel.on(Entry::DeleteCyclic, object);
        kernel.masked(|| callbacks().release(slot));
    }
    Status::DONE
}

/// Whether the four words at the end of `task`'s stack still hold its number in every byte.
#[no_mangle]
pub extern "C" fn xm1_stack_check(task: u32) -> Status {
    let kernel = Kernel::current();
    unsafe {
        let record = kernel.0 + TASK_RECORDS + TASK_RECORD_BYTES * (task - 1);
        if load(load(record)) == 0 { return Status::DONE; }
        let end = load(load(record + 12));
        if (0..4).all(|word| load(end + 4 * word) == task.wrapping_mul(0x0101_0101)) { return Status::DONE; }
        kernel.masked(|| xm1_stock_note(2, task & 0xffff, end));
        report(Status::STACK_OVERRUN)
    }
}

/// Ends `task`, whose flags go with it. Task 0 is the caller.
#[no_mangle]
pub extern "C" fn xm1_task_terminate(task: u32) -> Status {
    let kernel = Kernel::current();
    let running = kernel.running();
    if task == 0 || task == running {
        let object = object(running);
        kernel.on(Entry::DeleteFlags, object);
        kernel.ask(Entry::Mask);
        kernel.call(Entry::DeleteTask, object.0, 0);
        kernel.ask(Entry::ExitTask);
        return Status::NOT_ALLOWED;
    }
    let object = object(task);
    kernel.on(Entry::DeleteFlags, object);
    kernel.on(Entry::CancelStarts, object);
    kernel.on(Entry::TerminateTask, object);
    let status = kernel.call(Entry::DeleteTask, object.0, 1);
    unsafe { xm1_stock_release_stack(task - 1) };
    answer(Service::DeleteTask, task, status)
}

/// Empties the text stream that stock's diagnostics fill.
#[no_mangle]
pub extern "C" fn xm1_stream_start() {
    unsafe {
        xm1_stock_fill(STREAM_BUFFER, 0, STREAM_BYTES);
        store(STREAM, load(STREAM) & 0xff00_0000 | 0x01_0100);
        store(STREAM + 4, STREAM_HEADER);
        store(STREAM + 8, 0);
        store(STREAM + 12, STREAM_BUFFER);
    }
}

/// A wait of `u32::MAX` ends only with a wake-up.
#[no_mangle]
pub extern "C" fn xm1_task_sleep(timeout: u32) -> Status {
    let kernel = Kernel::current();
    let (service, number, status) = match timeout {
        u32::MAX => (Service::Sleep, 0, kernel.call(Entry::Sleep, 0, 0)),
        _ => (Service::SleepFor, timeout, kernel.call(Entry::SleepFor, timeout, 0)),
    };
    if status == Status::DONE || (timeout != u32::MAX && status == Status::TIMED_OUT) { return Status::DONE; }
    unsafe {
        xm1_stock_log(service, number, status);
        store(SLEEP_ERROR_WORD, status.0 as u32);
    }
    status
}
