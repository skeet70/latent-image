use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::ptr::{null, read_volatile, write_volatile};
use core::time::Duration;
use xm1_hdmi::driver::{Announcement, Board, Driver, Lines, Message, Poll, State};
use xm1_hdmi::transmitter::{hide_picture, show_picture, Port, Register, StageOption};
use xm1_hdmi::Format;

const TASK: u32 = 69;
const PRIORITY: u32 = 7;
const STACK_BYTES: u32 = 3072;
const MESSAGE_BYTES: u32 = 48;
const MESSAGES: u32 = 16;
const FAILED: i32 = -255;
const FOREVER: i32 = -1;

const CABLE_INTERRUPT: u32 = 89;
const POLL_MILLISECONDS: u32 = 12;
const GATE: u32 = 11;
const STAGE_OPTION: u32 = 0x119a;
const PADS: u32 = 0xfff8_9014;
const SENSE: u32 = 0xfff7_637c;
/// Stock's number for no television.
const NO_SOURCE: u32 = 12;

#[repr(C)]
struct Post { code: u16, from: u8, to: u8, bytes: u32, body: *const c_void }
#[repr(C)]
struct Queue { bytes: u32, count: u32 }
#[repr(C)]
struct Task { number: u32, name: u32, priority: u32, stack: u32, entry: extern "C" fn(*const c_void) -> !, argument: *const c_void }
/// A notice to the UI, of which it copies 80 bytes.
#[repr(C)]
struct Notice { event: u32, body: [u32; 19] }

extern "C" {
    fn xm1_television_queue_create(number: u32, queue: *const Queue) -> i32;
    fn xm1_television_task_create(task: *const Task) -> i32;
    fn xm1_television_post(queue: u32, post: *const Post) -> i32;
    fn xm1_television_receive(queue: u32, message: *mut [u32; MESSAGE_BYTES as usize / 4], timeout: i32) -> i32;
    fn xm1_television_notify(notice: *const Notice) -> i32;
    fn xm1_television_attach(source: u32, handler: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_television_detach(handle: u32) -> i32;
    fn xm1_television_timer_start(milliseconds: u32, repeats: u32, ended: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_television_timer_cancel(handle: u32) -> i32;
    fn xm1_television_open_gate(gate: u32, handle: *mut u32) -> i32;
    fn xm1_television_configuration(item: u32) -> u32;
    fn xm1_television_hold(microseconds: u32);
    fn xm1_television_sleep(milliseconds: u32);
    fn xm1_television_sleep_ticks(ticks: u32);
}

struct Shared {
    /// Stock's `0x73c540` or its like: called when a request to the kernel fails.
    failed: Option<extern "C" fn()>,
    driver: Driver,
    poll: Poll,
    timer: u32,
    interrupt: u32,
    gate: u32,
}
struct Cell(UnsafeCell<Shared>);
// SAFETY: core 0 alone. The driver is the task's; the poll and the cable's handler only read its state.
unsafe impl Sync for Cell {}
static STATE: Cell = Cell(UnsafeCell::new(Shared { failed: None, driver: Driver::NEW, poll: Poll::NEW, timer: 0, interrupt: 0, gate: 0 }));
fn shared() -> *mut Shared { STATE.0.get() }

fn report() {
    if let Some(failed) = unsafe { (*shared()).failed } { failed(); }
}

fn code(message: Message) -> u16 {
    match message {
        Message::Attention => 0x5500,
        Message::Plugged => 0x5501,
        Message::Unplugged => 0x5502,
        Message::BlockPolled => 0x5503,
        Message::Continue => 0x5504,
    }
}
fn message(code: u16) -> Option<Message> {
    [Message::Attention, Message::Plugged, Message::Unplugged, Message::BlockPolled, Message::Continue].into_iter().find(|&message| self::code(message) == code)
}
fn post(message: Message) {
    /// Not a task.
    const HANDLER: u8 = 0xff;
    let from = if message == Message::Continue { TASK as u8 } else { HANDLER };
    unsafe { xm1_television_post(TASK, &Post { code: code(message), from, to: TASK as u8, bytes: 0, body: null() }) };
}

struct Camera;
impl Port for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile(register.0 as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile(register.0 as *mut u32, value) } }
    fn hold(&mut self, time: Duration) { unsafe { xm1_television_hold(time.subsec_micros()) } }
    fn sleep(&mut self, time: Duration) { unsafe { xm1_television_sleep(time.subsec_millis()) } }
    fn sleep_tick(&mut self) { unsafe { xm1_television_sleep_ticks(1) } }
}
impl Board for Camera {
    fn post(&mut self, message: Message) { post(message) }
    fn watch_cable(&mut self) {
        let interrupt = unsafe { &raw mut (*shared()).interrupt };
        if unsafe { *interrupt } == 0 { unsafe { xm1_television_attach(CABLE_INTERRUPT, cable_changed, interrupt) }; }
    }
    fn ignore_cable(&mut self) {
        let interrupt = unsafe { &raw mut (*shared()).interrupt };
        if unsafe { *interrupt } != 0 {
            unsafe {
                xm1_television_detach(*interrupt);
                *interrupt = 0;
            }
        }
    }
    fn start_poll(&mut self) {
        if self.polls() { return; }
        unsafe {
            (*shared()).poll = Poll::NEW;
            xm1_television_timer_start(POLL_MILLISECONDS, 1, poll_ended, &raw mut (*shared()).timer);
        }
    }
    fn stop_poll(&mut self) {
        let timer = unsafe { &raw mut (*shared()).timer };
        if unsafe { *timer } != 0 {
            unsafe {
                xm1_television_timer_cancel(*timer);
                *timer = 0;
            }
        }
    }
    fn polls(&mut self) -> bool { unsafe { (*shared()).timer != 0 } }
    fn announce(&mut self, announcement: Announcement) {
        let event = match announcement { Announcement::Connected => 0x1a, Announcement::Disconnected => 0x9a };
        if unsafe { xm1_television_notify(&Notice { event, body: [0; 19] }) } != 0 { report(); }
    }
    fn stage_option(&mut self) -> StageOption { StageOption(unsafe { xm1_television_configuration(STAGE_OPTION) } & 1 != 0) }
}

extern "C" fn cable_changed() {
    Camera.ignore_cable();
    post(Message::Attention);
}
extern "C" fn poll_ended() {
    let lines = unsafe { Lines { cable: read_volatile(PADS as *const u32) & 1 << 1 == 0, receiver: read_volatile(SENSE as *const u32) & 1 << 6 != 0 } };
    let state = unsafe { (*shared()).driver.state() };
    if let Some(message) = unsafe { (*shared()).poll.poll(lines, state) } { post(message); }
    if state == State::AwaitBlock { post(Message::BlockPolled); }
}

// Stock's forwarders, each with the space it had.
core::arch::global_asm!(
    ".arm",
    ".section .text.forward,\"ax\",%progbits",
    ".macro forward name, target, words",
    ".global \\name",
    "\\name:",
    "b \\target",
    ".fill \\words - 1, 4, 0xe7f0def0",
    ".endm",
    "forward xm1_television_forward_create, xm1_television_create, 8",
    "forward xm1_television_forward_show, xm1_television_show_picture, 5",
    "forward xm1_television_forward_hide, xm1_television_hide_picture, 4",
    "forward xm1_television_forward_source, xm1_television_source, 12",
    "forward xm1_television_forward_mute, xm1_television_sound, 4",
    "forward xm1_television_forward_unmute, xm1_television_sound, 4",
    ".purgem forward",
    ".text",
);

/// `failed` is called when a request to the kernel fails.
#[no_mangle]
extern "C" fn xm1_television_create(failed: Option<extern "C" fn()>) -> i32 {
    if unsafe { xm1_television_queue_create(TASK, &Queue { bytes: MESSAGE_BYTES, count: MESSAGES }) } != 0 { return FAILED; }
    unsafe { (*shared()).failed = failed };
    let task = Task { number: TASK, name: 0x0078_1e40, priority: PRIORITY, stack: STACK_BYTES, entry: xm1_television_task, argument: null() };
    if unsafe { xm1_television_task_create(&task) } == 0 { 0 } else { FAILED }
}

#[no_mangle]
extern "C" fn xm1_television_task(_: *const c_void) -> ! {
    let driver = unsafe { &mut *(&raw mut (*shared()).driver) };
    unsafe { xm1_television_open_gate(GATE, &raw mut (*shared()).gate) };
    driver.start(&mut Camera);
    loop {
        let mut received = [0; MESSAGE_BYTES as usize / 4];
        if unsafe { xm1_television_receive(TASK, &mut received, FOREVER) } != 0 { report(); }
        else if let Some(message) = message(received[0] as u16) { driver.handle(message, &mut Camera); }
    }
}

/// # Safety
///
/// `source` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_television_source(source: *mut u32) -> i32 {
    let number = match unsafe { (*shared()).driver.format() } {
        Some(Format::Interlaced1080At60) => 5,
        Some(Format::Interlaced1080At50) => 6,
        Some(Format::Progressive480) => 0,
        None => NO_SOURCE,
    };
    unsafe { source.write(number) };
    0
}

fn connected() -> bool { unsafe { (*shared()).driver.state() == State::Connected } }
#[no_mangle]
extern "C" fn xm1_television_hide_picture() { if connected() { hide_picture(&mut Camera); } }
#[no_mangle]
extern "C" fn xm1_television_show_picture() { if connected() { show_picture(&mut Camera); } }
/// Stock's sound mute. The sound stays muted.
#[no_mangle]
extern "C" fn xm1_television_sound() {}
