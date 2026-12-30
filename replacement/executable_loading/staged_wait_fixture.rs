#![no_std]

//! The stock services around the staged resident loader, and the calls of its entries. The host maps a branch at each
//! stock address to the service of the same name here.

use core::ptr::{addr_of_mut, read_volatile, write_volatile};

/// The staged body's addresses.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Body {
    startup: extern "C" fn(u32) -> i32,
    request: extern "C" fn(u32, u32, u32) -> i32,
    barrier: extern "C" fn(u32) -> i32,
    /// Returns its error code and detail in r0 and r1.
    receive: extern "C" fn() -> u64,
    borrowed: *mut u32,
}

#[repr(u32)]
#[derive(Clone, Copy, Eq, PartialEq)]
enum Case { Contended, Reposted, Budget }

/// Words the host reads.
#[repr(usize)]
#[derive(Clone, Copy)]
enum Word { Startup, Barrier, Waits, Delays, Sent, Callbacks, Argument, Latch, Tick, Answered, DelaysAtEnd }

#[derive(Clone, Copy)]
struct Envelope { header: u32, id: u32, kind: u32 }

#[repr(C)]
struct Message { header: u32, bytes: u32, data: *mut u32 }

const COMMAND: u32 = 7;
const SEMAPHORE: u32 = 0x53;
const LATCH: *mut u32 = 0x94_445c as *mut u32;
const TICK: *mut u32 = 0x400c_0800 as *mut u32;
const COUNTER: *mut u32 = 0xfff9_1000 as *mut u32;

struct State { case: Case, body: Option<Body>, result: *mut u32, queue: [Envelope; 4], sent: usize, taken: usize, refuse_release: bool }

static mut STATE: State = State {
    case: Case::Contended, body: None, result: core::ptr::null_mut(),
    queue: [Envelope { header: 0, id: 0, kind: 0 }; 4], sent: 0, taken: 0, refuse_release: false,
};

fn state() -> &'static mut State { unsafe { &mut *addr_of_mut!(STATE) } }
fn observe(word: Word, value: u32) { unsafe { write_volatile(state().result.add(word as usize), value) } }
fn observed(word: Word) -> u32 { unsafe { read_volatile(state().result.add(word as usize)) } }
fn count(word: Word) -> u32 { let next = observed(word) + 1; observe(word, next); next }
fn hold_sender(held: bool) { if let Some(body) = state().body { unsafe { write_volatile(body.borrowed, u32::from(held)) } } }
fn advance(ticks: u32) { unsafe { write_volatile(TICK, read_volatile(TICK) + ticks) } }

/// Task 60's loop body, until its queue is empty.
fn run_task60() {
    if let Some(body) = state().body {
        while state().taken < state().sent { (body.receive)(); }
    }
}

extern "C" fn callback(argument: u32, _: u32) {
    count(Word::Callbacks);
    observe(Word::Argument, argument);
}

/// # Safety
/// `body` names the mapped staged loader and `result` 16 writable words.
#[no_mangle]
pub unsafe extern "C" fn xm1_staged_wait(case: u32, body: *const Body, result: *mut u32) -> i32 {
    let body = unsafe { body.read() };
    *state() = State {
        case: match case { 0 => Case::Contended, 1 => Case::Reposted, _ => Case::Budget }, body: Some(body), result,
        queue: [Envelope { header: 0, id: 0, kind: 0 }; 4], sent: 0, taken: 0, refuse_release: false,
    };
    observe(Word::Startup, (body.startup)(0) as u32);
    if state().case == Case::Reposted {
        state().refuse_release = true;
        (body.request)(COMMAND, 0, 0);
        run_task60();
        state().refuse_release = false;
        // Any later post reaps the failed command.
        (body.request)(1, 0, 0);
    } else {
        hold_sender(true);
    }
    observe(Word::Barrier, (body.barrier)(COMMAND) as u32);
    observe(Word::Tick, unsafe { read_volatile(TICK) });
    if state().case == Case::Contended {
        hold_sender(true);
        observe(Word::Answered, (body.request)(COMMAND, callback as *const () as u32, 0x2468) as u32);
    }
    observe(Word::DelaysAtEnd, observed(Word::Delays));
    observe(Word::Latch, unsafe { read_volatile(LATCH) });
    0
}

#[no_mangle]
extern "C" fn xm1_loading_delay(_: u32) -> i32 {
    let delays = count(Word::Delays);
    match state().case {
        Case::Contended if delays == 3 => hold_sender(false),
        Case::Reposted => run_task60(),
        Case::Budget => {
            advance(1000);
            if delays == 2 { hold_sender(false); }
        }
        _ => {}
    }
    if delays > 8 { -18 } else { 0 }
}

#[no_mangle]
extern "C" fn xm1_loading_wait_reserved(semaphore: u32, timeout: u32) -> i32 {
    if semaphore != SEMAPHORE || timeout == 0 { return -30; }
    let waits = count(Word::Waits);
    if waits > 8 { return -17; }
    match state().case {
        Case::Contended => { run_task60(); 0 }
        Case::Reposted => 0,
        Case::Budget => { advance(500); -50 }
    }
}

#[no_mangle]
extern "C" fn xm1_loading_send_message(queue: u32, message: *const Message) -> i32 {
    let state = state();
    if queue == 100 { return if state.refuse_release { -19 } else { 0 }; }
    if state.sent == state.queue.len() { return -62; }
    let message = unsafe { message.read() };
    let kind = unsafe { message.data.add(1).read() };
    state.queue[state.sent] = Envelope { header: message.header, id: unsafe { message.data.read() }, kind };
    state.sent += 1;
    if kind == COMMAND { count(Word::Sent); }
    0
}

#[no_mangle]
extern "C" fn xm1_loading_receive_message(_: u32, message: *mut Message, _: u32) -> i32 {
    let state = state();
    while state.taken < state.sent {
        let envelope = state.queue[state.taken];
        state.taken += 1;
        if envelope.kind != COMMAND { continue; }
        unsafe {
            (*message).header = envelope.header;
            (*message).bytes = 8;
            (*message).data.write(envelope.id);
            (*message).data.add(1).write(envelope.kind);
        }
        return 0;
    }
    -50
}

#[no_mangle]
extern "C" fn xm1_lower_read_clock_mask() -> u32 {
    unsafe { write_volatile(COUNTER, read_volatile(COUNTER) + 1) };
    0
}

macro_rules! answers {
    ($($name:ident = $value:expr;)*) => { $(#[no_mangle] extern "C" fn $name() -> i32 { $value })* };
}
answers! {
    xm1_lower_read_clock_restore = 0;
    xm1_loading_mode = 1;
    xm1_loading_current_task = 59;
    xm1_loading_sleep = 0;
    xm1_loading_signal_reserved = 0;
    xm1_loading_create_channel = 0;
    xm1_loading_create_task = 0;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop { core::hint::spin_loop(); } }
