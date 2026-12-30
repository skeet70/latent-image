use crate::{delay, failure, handles, Status, Step};
use core::{cell::Cell, mem::{transmute, MaybeUninit}, ptr::{read_volatile, write_volatile}};
use xm1_witness_panic::{halt, Unit};

/// The kernel interface tables of loaders A and B, by core.
const ROOTS: u32 = 0x96bd20;
const LOADERS: [u32; 2] = [0x40010, 0xd0010];
const TELEMETRY: u32 = 0x4095_5180;
const ERROR_WORD: u32 = 0x40a0_f82c;
const MESSAGE_HOOK: u32 = 0x4089_ea94;
const CLASSES: u32 = 0x7cad9c;
const CAPACITIES: u32 = 0x40a0_fa50;
const HANDLE_SERIAL: u32 = 0x409c_2804;
const TICK_TIMER: u32 = 0xfff9_1000;
const INTERFACE_VERSION: u32 = 0x7caf3c;
const CLEAR_START: u32 = 0x89ec00;

extern "C" {
    /// The first address after the start-up clear, which is the bank's base.
    static xm1_start_clear_end: u32;
    fn xm1_stock_preloaded() -> u32;
    fn xm1_stock_fill(address: u32, value: u32, words: u32);
    fn xm1_stock_create(task: *const Task) -> Status;
    fn xm1_stock_clean(address: u32, bytes: u32);
    fn xm1_stock_error(status: Status);
    fn xm1_stock_log(kind: LogKind, number: u32, status: Status);
    fn xm1_stock_copy(to: u32, from: u32, bytes: u32);
    fn xm1_stock_root();
    fn xm1_stock_idle();
    fn xm1_stock_standby();
    fn xm1_stock_exception_report();
}

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
unsafe fn store(address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }

#[derive(Clone, Copy)]
#[repr(u32)]
enum LogKind { Send = 28, Receive = 31 }

/// The words at `TELEMETRY`.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Word { Core0Steps, Core1Tasks, Core0Refused, Delays, LongestDelay, FailedSends, FailedReceives, LastFailure }

fn note(word: Word, value: u32) { unsafe { store(TELEMETRY + 4 * word as u32, value) } }
fn noted(word: Word) -> u32 { unsafe { load(TELEMETRY + 4 * word as u32) } }
fn count(word: Word) { note(word, noted(word).wrapping_add(1)) }

struct TickTimer;
impl delay::Timer for TickTimer {
    #[inline(always)]
    fn count(&self) -> u32 { unsafe { load(TICK_TIMER) } }
    #[inline(always)]
    fn reload(&self) -> u32 { unsafe { load(TICK_TIMER + 4) } }
}

#[no_mangle]
pub extern "C" fn xm1_delay(microseconds: u32) {
    match delay::wait(&TickTimer, microseconds) {
        Ok(counts) => delayed(counts),
        Err(stopped) => halt(Unit::KernelWrappers, stopped as u32),
    }
}

#[inline(never)]
fn delayed(counts: u32) {
    count(Word::Delays);
    if counts > noted(Word::LongestDelay) { note(Word::LongestDelay, counts) }
}

/// # Safety
/// `table` holds `length` words.
unsafe fn table<'a>(table: *const Cell<u32>, length: u32) -> &'a [Cell<u32>] {
    unsafe { core::slice::from_raw_parts(table, length as usize) }
}

/// # Safety
/// `handles` holds `length` words.
#[no_mangle]
pub unsafe extern "C" fn xm1_handle_allocate(index: u32, length: u32, handles: *const Cell<u32>) -> Status {
    unsafe { handles::allocate(table(handles, length), index as usize, &*(HANDLE_SERIAL as *const Cell<u32>)) }
}

/// # Safety
/// `handles` holds `length` words, and `index` takes one.
#[no_mangle]
pub unsafe extern "C" fn xm1_handle_find(handle: u32, length: u32, handles: *const Cell<u32>, index: *mut u32) -> Status {
    match handles::find(unsafe { table(handles, length) }, handle) {
        Some(found) => { unsafe { index.write(found) }; Status::DONE }
        None => Status::UNKNOWN,
    }
}

/// # Safety
/// `handles` holds `length` words.
#[no_mangle]
pub unsafe extern "C" fn xm1_handle_release(index: u32, length: u32, handles: *const Cell<u32>) -> Status {
    handles::release(unsafe { table(handles, length) }, index as usize)
}

/// The interface table of the kernel this core runs.
#[derive(Clone, Copy)]
struct Kernel(u32);

/// A queue with its object class in the upper half, as the kernel takes it.
#[derive(Clone, Copy)]
#[repr(transparent)]
struct Object(u32);

type Query = unsafe extern "C" fn() -> u32;
type TakeBlock = unsafe extern "C" fn(Object, *mut Block) -> Status;
type Post = unsafe extern "C" fn(Object, Block) -> Status;
type Receive = unsafe extern "C" fn(Object, *mut Block, u32) -> Status;

impl Kernel {
    #[inline(always)]
    fn current() -> Self { unsafe { Self(load(ROOTS + 4 * transmute::<usize, Query>(load(load(ROOTS) + 0x1618) as usize)())) } }
    #[inline(always)]
    fn in_handler(self) -> bool { unsafe { transmute::<usize, Query>(load(self.0 + 0x148) as usize)() == 1 } }
    #[inline(always)]
    fn take_block(self) -> TakeBlock { unsafe { transmute(load(self.0 + 0x170) as usize) } }
    #[inline(always)]
    fn post(self) -> Post { unsafe { transmute(load(self.0 + if self.in_handler() { 0xb0 } else { 0xac }) as usize) } }
    #[inline(always)]
    fn receive(self) -> Receive { unsafe { transmute(load(self.0 + 0xc8) as usize) } }
    #[inline(always)]
    fn release_block(self) -> Post { unsafe { transmute(load(self.0 + 0xf8) as usize) } }
}

#[inline(never)]
fn object(queue: u32) -> Object {
    let number = queue & 0xffff;
    Object(unsafe { load(CLASSES + 4 * number - 4) } << 16 | number)
}

/// A kernel message block: a word of the kernel's, the header, the length and the payload.
#[derive(Clone, Copy)]
#[repr(transparent)]
struct Block(u32);

#[repr(C)]
pub struct Message { header: u32, bytes: u32, payload: u32 }

#[inline(never)]
fn record(word: Word, queue: u32, status: Status) {
    unsafe { store(ERROR_WORD, status.0 as u32) };
    count(word);
    note(Word::LastFailure, failure(queue, status));
}

/// # Safety
/// `message` is valid, with `bytes` bytes at `payload`.
#[no_mangle]
pub unsafe extern "C" fn xm1_message_send(queue: u32, message: *mut Message) -> Status {
    unsafe {
        let kernel = Kernel::current();
        let refused = 'send: {
            if (*message).bytes > load(CAPACITIES + 4 * queue - 4).wrapping_sub(8) { break 'send Status::TOO_LONG; }
            transmute::<usize, unsafe extern "C" fn(*mut Message)>(load(MESSAGE_HOOK) as usize)(message);
            let mut taken = MaybeUninit::<Block>::uninit();
            let status = kernel.take_block()(object(queue), taken.as_mut_ptr());
            if status != Status::DONE { break 'send if status == Status::TIMED_OUT { Status::NO_BLOCK } else { status }; }
            let block = || taken.as_ptr().read_volatile();
            store(block().0 + 4, (*message).header);
            store(block().0 + 8, (*message).bytes);
            if (*message).bytes != 0 { xm1_stock_copy(block().0 + 12, (*message).payload, (*message).bytes); }
            let status = kernel.post()(object(queue), block());
            if status == Status::DONE { return status; }
            xm1_stock_log(LogKind::Send, queue, status);
            kernel.release_block()(object(queue), block());
            record(Word::FailedSends, queue, status);
            xm1_stock_error(status);
            return status;
        };
        xm1_stock_log(LogKind::Send, queue, refused);
        record(Word::FailedSends, queue, refused);
        xm1_stock_error(refused);
        refused
    }
}

/// # Safety
/// `message` is valid, with room for the queue's longest payload at `payload`.
#[no_mangle]
pub unsafe extern "C" fn xm1_message_receive(queue: u32, message: *mut Message, timeout: u32) -> Status {
    unsafe {
        let (kernel, object) = (Kernel::current(), object(queue));
        let mut block = Block(0);
        let status = kernel.receive()(object, &mut block, timeout);
        if status == Status::TIMED_OUT { return status; }
        if status != Status::DONE {
            xm1_stock_log(LogKind::Receive, queue, status);
            record(Word::FailedReceives, queue, status);
            xm1_stock_error(status);
            return status;
        }
        (*message).header = load(block.0 + 4);
        let bytes = load(block.0 + 8);
        (*message).bytes = bytes;
        if bytes != 0 { xm1_stock_copy((*message).payload, block.0 + 12, bytes); }
        kernel.release_block()(object, block);
        Status::DONE
    }
}

#[repr(C)]
pub struct Task { number: u32, name: u32, priority: u32, stack: u32, entry: unsafe extern "C" fn(), argument: u32, flags: u32 }

/// The start-up tasks: number, stock's name string, priority.
#[derive(Clone, Copy)]
struct Early(u32, u32, u32);
const ROOT: Early = Early(104, 0x781960, 1);
const IDLE0: Early = Early(102, 0x781968, 15);
const IDLE1: Early = Early(103, 0x781970, 15);
const STANDBY1: Early = Early(93, 0x781978, 13);

#[inline(never)]
fn create(Early(number, name, priority): Early, entry: unsafe extern "C" fn()) -> Status {
    let task = Task { number, name, priority, stack: 1024, entry, argument: 0, flags: 0 };
    match unsafe { xm1_stock_create(&task) } { Status::NOT_RUNNING => Status::DONE, status => status }
}

fn started(status: Status, Early(number, ..): Early) { if status != Status::DONE { note(Word::Core0Refused, failure(number, status)) } }

#[inline(never)]
fn stop(step: Step, detail: u32) -> ! { halt(Unit::StartUp, step.line(detail)) }

/// The loaders' call into image 4. Phases 0 to 3 run on core 0, phase 4 on core 1; phase 2 returns the exception report.
#[no_mangle]
pub extern "C" fn xm1_start_phase(phase: u32) -> u32 {
    match phase {
        0 => {
            unsafe {
                if xm1_stock_preloaded() == 1 { xm1_stock_fill(CLEAR_START, 0, (read_volatile(&raw const xm1_start_clear_end) - CLEAR_START) / 4) }
                // Writes the clear's zeros back before the uncached telemetry is stored.
                xm1_stock_clean(0, 0);
            }
            install();
            note(Word::Core0Steps, 1);
        }
        1 => {
            started(create(ROOT, xm1_stock_root), ROOT);
            note(Word::Core0Steps, 2);
        }
        2 => return xm1_stock_exception_report as *const () as u32,
        3 => {
            started(create(IDLE0, xm1_stock_idle), IDLE0);
            note(Word::Core0Steps, 3);
        }
        4 => core1_tasks(),
        _ => {}
    }
    0
}

#[inline(never)]
fn core1_tasks() {
    let idle = create(IDLE1, xm1_stock_idle);
    let standby = create(STANDBY1, xm1_stock_standby);
    note(Word::Core1Tasks, if idle != Status::DONE { failure(IDLE1.0, idle) } else if standby != Status::DONE { failure(STANDBY1.0, standby) } else { 1 });
}

/// Stock's kernel install: the two interface tables, then the start values of the wrappers' tables.
#[inline(never)]
fn install() {
    unsafe {
        store(ROOTS, load(LOADERS[0]));
        store(ROOTS + 4, load(LOADERS[1]));
        xm1_stock_clean(ROOTS, 32);
        let version = load(INTERFACE_VERSION);
        if version != 3 { stop(Step::InterfaceTable, version) }
        xm1_stock_fill(0x40a0_f870, 0, 120);
        xm1_stock_fill(0x40a0_fc44, 0, 360);
        xm1_stock_fill(0x409c_3904, 0, 720);
        xm1_stock_fill(CAPACITIES, 0, 120);
        xm1_stock_fill(0x409c_3604, 0, 64);
        xm1_stock_fill(0x409c_3804, 0, 64);
        store(0x40a0_f86c, 250);
        store(0x40a0_fc30, 120);
        store(0x40a0_fc34, 120);
        store(0x40a0_fc38, 120);
        store(0x40a0_fc3c, 1);
        store(0x40a0_fc40, 122);
        store(0x409c_3500, 0x7531);
    }
}
