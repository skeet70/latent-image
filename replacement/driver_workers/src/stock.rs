use crate::{
    intervals::{Intervals, Source, Step, SLOTS},
    jobs::{take, Lane, Use, Worker, WORKERS},
    timers::{Clock, Timers, TIMERS},
    Status,
};
use core::{arch::asm, cell::Cell, mem::{offset_of, transmute, MaybeUninit}, ptr::{read_volatile, write_volatile}};

const WORKER_TABLE: u32 = 0x4089_e9f8;
const BUFFERS: u32 = 0x409c_2f5c;
const BUFFER_BYTES: usize = 268;
const INTERVALS: u32 = 0x95_52f8;
/// Behind the message Task 37 receives and its payload.
const TIMERS_AT: u32 = 0x93_ad58;
/// The cyclic check's task, 1 to 104.
const CHECKED_TASK: u32 = 0x82_8094;
const LAST_CHECKED_TASK: u32 = 104;
const EXCEPTION_CALLBACK: u32 = 0x89_f794;
/// Core 1's interrupt bank.
const INTERRUPT_BANK: u32 = 0xfffb_4000;

const TIMER_TASK: u32 = 37;
const FOREVER: u32 = u32::MAX;

extern "C" {
    fn xm1_stock_mask() -> u32;
    fn xm1_stock_restore(mask: u32);
    fn xm1_stock_current_task() -> u32;
    fn xm1_stock_sleep() -> Status;
    fn xm1_stock_wake(task: u32) -> Status;
    fn xm1_stock_set_priority(task: u32, priority: u32) -> Status;
    fn xm1_stock_take_semaphore(number: u32, timeout: u32) -> Status;
    fn xm1_stock_give_semaphore(number: u32) -> Status;
    fn xm1_stock_create_semaphore(number: u32, count: u32) -> Status;
    fn xm1_stock_create_queue(queue: u32, size: *const QueueSize) -> Status;
    fn xm1_stock_create_task(task: *const TaskForm) -> Status;
    fn xm1_stock_send(queue: u32, message: *const Message) -> Status;
    fn xm1_stock_receive(queue: u32, message: *mut Message, timeout: u32) -> Status;
    fn xm1_stock_wait_flags(flags: u32, found: *mut u32, timeout: u32) -> Status;
    fn xm1_stock_check_stack(task: u32) -> Status;
    fn xm1_stock_copy(to: u32, from: u32, bytes: u32);
    fn xm1_stock_log(service: u32, line: u32);
    fn xm1_stock_trace(point: u32);
    fn xm1_stock_print(channel: u32, text: *const u8);
    fn xm1_stock_take_number(index: u32, count: u32, numbers: u32) -> Status;
    fn xm1_stock_release_number(index: u32, count: u32, numbers: u32) -> Status;
    fn xm1_stock_start_ticks(milliseconds: u32, callback: unsafe extern "C" fn()) -> Status;
    fn xm1_stock_stop_ticks() -> Status;
    fn xm1_stock_register_cyclic(milliseconds: u32, kind: u32, callback: u32, token: *mut u32) -> Status;
    fn xm1_stock_unregister_cyclic(token: u32) -> Status;
    fn xm1_stock_start_timer(milliseconds: u32, kind: u32, callback: u32, token: *mut u32) -> Status;
    fn xm1_stock_stop_timer(token: u32) -> Status;
    fn xm1_stock_clean_cache(address: u32, bytes: u32);
    fn xm1_stock_mask_interrupts() -> u32;
    fn xm1_stock_restore_interrupts(mask: u32);
    fn xm1_stock_data_cache_off();
    fn xm1_stock_code_cache_off();
    fn xm1_stock_data_cache_on();
    fn xm1_stock_code_cache_on();
    /// The witness's report of a task whose stack is overrun.
    fn xm1_witness_stack_overrun() -> !;
}

#[repr(C)]
struct QueueSize { messages: u32, bytes: u32 }
#[repr(C)]
struct TaskForm { task: u32, name: u32, priority: u32, stack: u32, entry: usize, parameter: u32 }

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct Code(u16);

impl Code {
    const JOB: Self = Self(0x6800);
    const START_TIMER: Self = Self(0x3500);
    const STOP_TIMER: Self = Self(0x3501);
    const TIMER_DUE: Self = Self(0x3502);
}

#[repr(C)]
struct Message { code: Code, from: u8, to: u8, bytes: u32, payload: *mut u8 }

impl Message {
    /// `from` is 0 until its task is known.
    #[inline(always)]
    fn receiver<T>(payload: &mut MaybeUninit<T>) -> Self { Self { code: Code(0), from: 0, to: 0, bytes: size_of::<T>() as u32, payload: payload.as_mut_ptr().cast() } }
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Job { caller: u32, priority: u32, function: u32, argument: u32, bytes: u32, done: u32, slot: u32 }

#[repr(C)]
struct TimerRequest { timer: u32, milliseconds: u32, handler: u32 }

/// What a waiting job looks at, in its worker's buffer.
#[repr(C)]
struct Wait { pending: *const Cell<u32>, waiter: u32, flag: Cell<u32>, completion: Cell<u32> }

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
unsafe fn store(address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
fn workers() -> &'static [Worker; WORKERS] { unsafe { &*(WORKER_TABLE as *const [Worker; WORKERS]) } }
fn intervals() -> &'static Intervals { unsafe { &*(INTERVALS as *const Intervals) } }
fn timers() -> &'static Timers { unsafe { &*(TIMERS_AT as *const Timers) } }
fn buffer(slot: usize) -> u32 { BUFFERS + (BUFFER_BYTES * slot) as u32 }
fn wait_of(slot: usize) -> &'static Wait { unsafe { &*(buffer(slot) as *const Wait) } }
fn current_task() -> u32 { unsafe { xm1_stock_current_task() } }

#[inline(always)]
fn masked<T>(work: impl FnOnce() -> T) -> T {
    let mask = unsafe { xm1_stock_mask() };
    let result = work();
    unsafe { xm1_stock_restore(mask) };
    result
}

/// Stock stays in a loop where this halts.
#[inline(always)]
#[track_caller]
fn required(status: Status) { if status != Status::DONE { panic!() } }

#[inline(always)]
fn invoke(function: u32) { unsafe { transmute::<usize, unsafe extern "C" fn()>(function as usize)() } }

#[inline(never)]
fn give_worker_back(lane: Lane) { unsafe { xm1_stock_give_semaphore(lane.semaphore()) }; }

#[inline(never)]
fn take_worker(lane: Lane, used: Use) -> usize {
    required(unsafe { xm1_stock_take_semaphore(lane.semaphore(), FOREVER) });
    let Some(slot) = masked(|| take(workers(), lane, used)) else { panic!() };
    slot
}

#[inline(never)]
fn hand_over(job: &mut Job) {
    let worker = &workers()[job.slot as usize % WORKERS];
    job.caller = current_task();
    worker.set_caller(job.caller);
    let message = Message { code: Code::JOB, from: job.caller as u8, to: worker.task() as u8, bytes: size_of::<Job>() as u32, payload: (&raw mut *job).cast() };
    required(unsafe { xm1_stock_send(worker.task(), &message) });
}

/// Hands `function(argument, bytes)` to a worker, with a copy of `bytes` bytes of the argument if there are any.
#[inline(always)]
fn submit(lane: u32, priority: u32, function: u32, argument: u32, bytes: u8, done: unsafe extern "C" fn(u32, u32, u32) -> Status) -> usize {
    let slot = take_worker(Lane::named(lane), Use::Job);
    let copy = buffer(slot);
    if bytes != 0 && argument != 0 { unsafe { xm1_stock_copy(copy, argument, bytes.into()) }; }
    hand_over(&mut Job { caller: 0, priority, function, argument: copy, bytes: bytes.into(), done: done as usize as u32, slot: slot as u32 });
    slot
}

/// Runs a job on a worker and gives back its result. Stock takes the low byte of `bytes`.
#[no_mangle]
pub extern "C" fn xm1_job_submit(lane: u32, priority: u32, function: u32, argument: u32, bytes: u32) -> u32 {
    let slot = submit(lane, priority, function, argument, bytes as u8, job_done);
    unsafe { xm1_stock_sleep() };
    let result = masked(|| workers()[slot % WORKERS].release());
    give_worker_back(Lane::named(lane));
    result
}

#[no_mangle]
pub extern "C" fn xm1_job_call(priority: u32, function: u32, argument: u32, bytes: u32) -> u32 { xm1_job_submit(1, priority, function, argument, bytes) }

/// Runs a job on a worker without waiting for it.
#[no_mangle]
pub extern "C" fn xm1_job_post(lane: u32, priority: u32, function: u32, argument: u32, bytes: u32) -> Status {
    submit(lane, priority, function, argument, bytes as u8, job_forgotten);
    Status::DONE
}

#[no_mangle]
pub extern "C" fn xm1_job_clean_cache(priority: u32, address: u32, bytes: u32) -> u32 {
    let range = [address, bytes];
    xm1_job_call(priority, clean_cache as *const () as u32, range.as_ptr() as u32, size_of_val(&range) as u32)
}

extern "C" fn clean_cache(range: &[u32; 2]) -> u32 {
    const ALIAS: u32 = 0x4000_0000;
    unsafe { xm1_stock_clean_cache(range[0] & !ALIAS, range[1]) };
    0
}

extern "C" fn job_done(slot: u32, caller: u32, result: u32) -> Status {
    masked(|| workers()[slot as usize % WORKERS].set_result(result));
    unsafe { xm1_stock_wake(caller) }
}

extern "C" fn job_forgotten(slot: u32, _: u32, _: u32) -> Status {
    let worker = &workers()[slot as usize % WORKERS];
    masked(|| worker.release());
    unsafe { xm1_stock_give_semaphore(worker.lane().map_or(166, Lane::semaphore)) }
}

/// Holds core 1 in a worker until `xm1_wait_end`, and answers with the worker once it runs.
#[no_mangle]
pub extern "C" fn xm1_wait_begin() -> u32 {
    let slot = take_worker(Lane::Second, Use::Wait);
    let wait = buffer(slot) as *mut Wait;
    unsafe {
        (&raw mut (*wait).pending).write_volatile((&raw const (*wait).flag).cast());
        (&raw mut (*wait).waiter).write_volatile(current_task());
    }
    wait_of(slot).flag.set(1);
    wait_of(slot).completion.set(0);
    hand_over(&mut Job { caller: 0, priority: 1, function: hold as *const () as u32, argument: wait as u32, bytes: 8, done: 0, slot: slot as u32 });
    unsafe { xm1_stock_sleep() };
    slot as u32
}

#[no_mangle]
pub extern "C" fn xm1_wait_end(slot: u32) {
    let slot = slot as usize % WORKERS;
    if !workers()[slot].waits() { return; }
    masked(|| {
        wait_of(slot).flag.set(0);
        workers()[slot].release();
    });
    give_worker_back(Lane::Second);
}

/// Gives the holding worker a function to call once.
#[no_mangle]
pub extern "C" fn xm1_wait_set_completion(slot: u32, completion: u32) { set_completion(slot, completion) }

#[inline(never)]
fn set_completion(slot: u32, completion: u32) {
    let slot = slot as usize % WORKERS;
    if !workers()[slot].waits() { return; }
    let held = wait_of(slot).completion.as_ptr();
    if unsafe { read_volatile(held) } != 0 { panic!() }
    unsafe { write_volatile(held, completion) };
}

/// The other core changes both cells while this runs.
extern "C" fn hold(wait: &Wait) -> u32 {
    let complete = || {
        let completion = unsafe { read_volatile(wait.completion.as_ptr()) };
        if completion != 0 {
            unsafe { write_volatile(wait.completion.as_ptr(), 0) };
            invoke(completion);
        }
    };
    unsafe { xm1_stock_wake(wait.waiter) };
    while unsafe { read_volatile((*wait.pending).as_ptr()) } != 0 { complete(); }
    complete();
    0
}

/// The body of the five worker tasks.
extern "C" fn worker() -> ! {
    const REST: u32 = 2;
    let task = current_task();
    loop {
        let mut job = MaybeUninit::<Job>::zeroed();
        let mut message = Message::receiver(&mut job);
        let status = unsafe { xm1_stock_receive(task, &mut message, FOREVER) };
        if status != Status::DONE || message.code != Code::JOB { continue; }
        let job = unsafe { job.assume_init_ref() };
        unsafe {
            xm1_stock_set_priority(task, job.priority);
            let result = transmute::<usize, unsafe extern "C" fn(u32, u32) -> u32>(job.function as usize)(job.argument, job.bytes & 0xff);
            xm1_stock_set_priority(task, REST);
            if job.done != 0 { transmute::<usize, unsafe extern "C" fn(u32, u32, u32)>(job.done as usize)(job.slot, job.caller, result); }
        }
    }
}

#[no_mangle]
pub extern "C" fn xm1_workers_create() -> Status {
    const NAME: u32 = 0x78_1a3c;
    let mut counts = [0; 2];
    for worker in workers() {
        let size = QueueSize { messages: 48, bytes: 36 };
        if unsafe { xm1_stock_create_queue(worker.task(), &size) } != Status::DONE { return Status::FAILED; }
        let form = TaskForm { task: worker.task(), name: NAME, priority: 2, stack: 4096, entry: worker_entry(), parameter: 0 };
        if unsafe { xm1_stock_create_task(&form) } != Status::DONE { return Status::FAILED; }
        if let Some(lane) = worker.lane() { counts[lane as usize] += 1; }
    }
    let mut status = Status::DONE;
    for (lane, count) in [Lane::First, Lane::Second].into_iter().zip(counts) {
        if unsafe { xm1_stock_create_semaphore(lane.semaphore(), count) } != Status::DONE { status = Status::FAILED; }
    }
    status
}

fn worker_entry() -> usize { worker as *const () as usize }

#[no_mangle]
pub extern "C" fn xm1_workers_start() { required(xm1_workers_create()) }

const ERROR_CALLBACK: u32 = 0x69_c9f8;

/// A driver's start in stock's order. Each gets `argument`.
struct Driver { start: u32, argument: u32 }

static DRIVERS: [Driver; 20] = [
    Driver { start: 0x69_b1a0, argument: ERROR_CALLBACK }, Driver { start: 0x64_dc00, argument: ERROR_CALLBACK },
    Driver { start: 0x69_d2e8, argument: ERROR_CALLBACK }, Driver { start: 0x6b_789c, argument: 0 },
    Driver { start: 0x6c_6c6c, argument: 0 }, Driver { start: 0x71_fd40, argument: 0 },
    Driver { start: 0x6b_7028, argument: ERROR_CALLBACK }, Driver { start: 0x73_bf64, argument: 0 },
    Driver { start: 0x73_ac74, argument: 0 }, Driver { start: 0x6c_e82c, argument: ERROR_CALLBACK },
    Driver { start: 0x6b_d9a0, argument: 0 }, Driver { start: 0x6c_5924, argument: 0 },
    Driver { start: 0x6c_08ac, argument: 0 }, Driver { start: 0x89_2334, argument: 0 },
    Driver { start: 0x6c_f398, argument: ERROR_CALLBACK }, Driver { start: 0x6d_7f88, argument: 0 },
    Driver { start: 0x6c_6d00, argument: 0 }, Driver { start: 0x6a_ff94, argument: ERROR_CALLBACK },
    Driver { start: 0x73_afe0, argument: 0 }, Driver { start: 0x6e_2f10, argument: 0 },
];
/// Started before the driver at this place, without a result.
const QUIET: (usize, u32) = (13, 0x77_2ccc);

/// Starts image 4's drivers. A panic's line tells which one refused.
#[no_mangle]
pub extern "C" fn xm1_drivers_start() {
    unsafe { xm1_stock_trace(0x0101_0100) };
    for (place, driver) in DRIVERS.iter().enumerate() {
        let start = |address: u32, argument: u32| unsafe { transmute::<usize, unsafe extern "C" fn(u32, u32) -> Status>(address as usize)(argument, 0) };
        if place == QUIET.0 { start(QUIET.1, 0); }
        if start(driver.start, driver.argument) != Status::DONE { xm1_witness_panic::halt(xm1_witness_panic::Unit::DriverWorkers, DRIVER_LINES + place as u32); }
    }
    unsafe { xm1_stock_trace(0x1101_0100) };
}

/// Panic lines from here on are places in the drivers' order.
const DRIVER_LINES: u32 = 2000;

/// Every tick of the cyclic check looks at one more task's stack.
#[no_mangle]
pub extern "C" fn xm1_stack_check_tick() {
    let task = unsafe { load(CHECKED_TASK) };
    if unsafe { xm1_stock_check_stack(task) } == Status::STACK_OVERRUN {
        unsafe {
            xm1_stock_mask();
            xm1_witness_stack_overrun()
        }
    }
    unsafe { store(CHECKED_TASK, if task.wrapping_add(1) as i32 > LAST_CHECKED_TASK as i32 { 1 } else { task + 1 }) };
}

#[no_mangle]
pub extern "C" fn xm1_exception_report(kind: u32, address: u32) {
    const DIGITS: usize = 12;
    let mut text = *b"Exception(0x        )\0";
    for (place, digit) in text[DIGITS..DIGITS + 8].iter_mut().enumerate() {
        let value = (address >> (28 - 4 * place)) as u8 & 15;
        *digit = if value < 10 { b'0' + value } else { b'A' - 10 + value };
    }
    unsafe {
        xm1_stock_print(255, text.as_ptr());
        let callback = load(EXCEPTION_CALLBACK);
        if callback != 0 { transmute::<usize, unsafe extern "C" fn(u32, u32)>(callback as usize)(kind, address); }
    }
}

#[no_mangle]
pub extern "C" fn xm1_set_exception_callback(callback: u32) { unsafe { store(EXCEPTION_CALLBACK, callback) } }

/// Core 1's sleep on request: caches off, every line of its bank off but line 120, until that one comes.
#[no_mangle]
pub extern "C" fn xm1_core1_standby() -> ! {
    const STANDBY: u32 = 1;
    loop {
        let mut found = 0;
        unsafe { xm1_stock_wait_flags(STANDBY, &mut found, FOREVER) };
        if unsafe { read_volatile(&found) } == STANDBY { sleep_until_doorbell(); }
    }
}

#[inline(never)]
fn sleep_until_doorbell() {
    const ENABLE: u32 = INTERRUPT_BANK + 0x80;
    const DISABLE: u32 = INTERRUPT_BANK + 0xa0;
    const DOORBELL: u32 = 1 << (120 - 96);
    const LAST: usize = 3;
    let line = |register: u32, word: usize| register + 4 * word as u32;
    unsafe {
        let mask = xm1_stock_mask_interrupts();
        xm1_stock_clean_cache(0, 0);
        xm1_stock_data_cache_off();
        xm1_stock_code_cache_off();
        let enabled: [u32; 4] = core::array::from_fn(|word| load(line(ENABLE, word)));
        for word in 0..=LAST { store(line(DISABLE, word), u32::MAX); }
        store(line(ENABLE, LAST), DOORBELL);
        asm!("wfi", options(nostack));
        store(line(DISABLE, LAST), DOORBELL);
        for (word, lines) in enabled.into_iter().enumerate() { store(line(ENABLE, word), lines); }
        xm1_stock_restore_interrupts(mask);
        xm1_stock_data_cache_on();
        xm1_stock_code_cache_on();
    }
}

const LOG_DRIVER: u32 = 2;

fn numbers() -> u32 { INTERVALS + offset_of!(Intervals, numbers) as u32 }
unsafe fn step_at(address: u32) -> &'static Step { unsafe { &*(address as *const Step) } }

/// Runs the chain of steps at `steps` on the device timer. `number` gets the timer's number.
///
/// # Safety
/// The steps are valid until the chain has ended, and `number` is writable.
#[no_mangle]
pub unsafe extern "C" fn xm1_interval_start(steps: u32, number: *mut u32) -> Status {
    let table = intervals();
    if table.is(Source::Closed) {
        unsafe { xm1_stock_log(LOG_DRIVER, 43) };
        return Status::FAILED;
    }
    let Some(slot) = masked(|| table.take()) else {
        unsafe { xm1_stock_log(LOG_DRIVER, 43) };
        return Status::NO_SLOT;
    };
    let status = masked(|| unsafe { xm1_stock_take_number(slot as u32, SLOTS as u32, numbers()) });
    if status != Status::DONE {
        unsafe { xm1_stock_log(LOG_DRIVER, 44) };
        return status;
    }
    unsafe { number.write_volatile(table.numbers[slot].get()) };
    table.load(slot, steps, unsafe { step_at(steps) }.ticks.get());
    masked(|| {
        table.count(slot);
        if !table.is(Source::Stopped) { return Status::DONE; }
        let status = unsafe { xm1_stock_start_ticks(1, tick) };
        table.set(Source::Running);
        status
    })
}

unsafe extern "C" fn tick() {
    let table = intervals();
    if !table.is(Source::Running) { return; }
    for slot in 0..SLOTS {
        table.tick(slot, |step| unsafe { step_at(step) }, invoke, || { unsafe { xm1_stock_release_number(slot as u32, SLOTS as u32, numbers()) }; });
    }
    masked(|| if table.idle() && !table.is(Source::Stopped) {
        unsafe { xm1_stock_stop_ticks() };
        table.set(Source::Stopped);
    });
}

/// The body of Task 37.
#[no_mangle]
pub extern "C" fn xm1_timer_task() -> ! { serve_timers() }

#[inline(never)]
fn serve_timers() -> ! {
    loop {
        let mut request = MaybeUninit::<TimerRequest>::zeroed();
        let mut message = Message::receiver(&mut request);
        unsafe { xm1_stock_receive(TIMER_TASK, &mut message, FOREVER) };
        let request = unsafe { request.assume_init_ref() };
        match message.code {
            Code::START_TIMER => { timers().start(request.timer, request.milliseconds, request.handler, begin); }
            Code::STOP_TIMER => { timers().stop(request.timer, end); }
            Code(code) => {
                let timer = code.wrapping_sub(Code::TIMER_DUE.0) as usize;
                let handler = if timer < TIMERS { timers().handler(timer) } else { 0 };
                if handler != 0 { invoke(handler); }
            }
        }
    }
}

fn begin(clock: Clock, milliseconds: u32, timer: usize, token: &Cell<u32>) -> Status {
    let callback = [xm1_timer_0_due, xm1_timer_1_due, xm1_timer_2_due, xm1_timer_3_due, xm1_timer_4_due as extern "C" fn() -> Status][timer % TIMERS] as usize as u32;
    match clock {
        Clock::Cyclic => unsafe { xm1_stock_register_cyclic(milliseconds, 0, callback, token.as_ptr()) },
        Clock::Driver => unsafe { xm1_stock_start_timer(milliseconds, 1, callback, token.as_ptr()) },
    }
}

fn end(clock: Clock, token: u32) -> Status {
    match clock {
        Clock::Cyclic => unsafe { xm1_stock_unregister_cyclic(token) },
        Clock::Driver => unsafe { xm1_stock_stop_timer(token) },
    }
}

#[inline(never)]
fn due(timer: u16) -> Status {
    let message = Message { code: Code(Code::TIMER_DUE.0 + timer), from: current_task() as u8, to: TIMER_TASK as u8, bytes: 0, payload: core::ptr::null_mut() };
    unsafe { xm1_stock_send(TIMER_TASK, &message) }
}

#[no_mangle]
pub extern "C" fn xm1_timer_0_due() -> Status { due(0) }
#[no_mangle]
pub extern "C" fn xm1_timer_1_due() -> Status { due(1) }
#[no_mangle]
pub extern "C" fn xm1_timer_2_due() -> Status { due(2) }
#[no_mangle]
pub extern "C" fn xm1_timer_3_due() -> Status { due(3) }
#[no_mangle]
pub extern "C" fn xm1_timer_4_due() -> Status { due(4) }
