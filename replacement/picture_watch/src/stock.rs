use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};

use xm1_picture_sequence::{FaultPathLimits, Limits, NextName, RequestId, ShutterWord, Tick, Ticks};

use crate::message::Message;
use crate::watch::{Devices, Machine, Notice, Restart, Task, Verdict, Wait, Watch};

const KERNEL_TICK: *const u32 = 0x400c_0800 as *const u32;
const MACHINE_STATES: *const u16 = 0x0154_5850 as *const u16;

const POWER_TASK: u8 = 2;
const RECORDING_TASK: u8 = 3;
const POWER_PART_DONE: u16 = 0x93e7;

const UNITS_PER_TICK: u32 = 10;
const FOREVER: u32 = u32::MAX;
const TIMED_OUT: i32 = -50;

const MOST_WORDS: usize = 16;

#[repr(C)]
pub struct TaskMessage {
    code: u16,
    to: u8,
    from: u8,
    bytes: u32,
    payload: *const u32,
}

/// The interface reads the first two words. Stock leaves the rest as it finds them.
#[repr(C)]
struct NoticeMessage {
    code: u32,
    number: u32,
    unread: [u32; 18],
}

extern "C" {
    /// Uncached, in a cache line of its own.
    static mut xm1_picture_watch_restart_uncached: u32;
    /// One byte for each driver, not zero when its device is lost. Read uncached.
    static xm1_lost_devices: u32;
    fn xm1_stock_receive(queue: u32, message: *mut TaskMessage, timeout: u32) -> i32;
    fn xm1_stock_send(queue: u32, message: *const TaskMessage) -> i32;
    fn xm1_stock_send_notice(notice: *const NoticeMessage) -> i32;
    #[cfg(not(xm1_beside_stock_root))]
    fn xm1_next_name_state() -> u32;
}

const fn ticks(count: u32) -> Ticks {
    match Ticks::new(count) { Some(ticks) => ticks, None => panic!("no time") }
}

/// From stock's emulated shots. ST1's readings replace them (`limits.md`).
const DESK_LIMITS: Limits = match Limits::new(FaultPathLimits { shutter: ticks(100), unasked: ticks(6000) }, ticks(500), ticks(151), ticks(300), ticks(500), ticks(100)) {
    Ok(limits) => limits,
    Err(_) => panic!("the limits contradict each other"),
};

/// Root admits one measured exposure, shorter than a frame.
const EXPOSURE: Ticks = ticks(10);

/// A message the control image swallows.
const LOST: Option<u16> = if cfg!(xm1_lose_raw) { Some(0x137e) }
    else if cfg!(xm1_lose_sensor) { Some(0x135d) }
    else if cfg!(xm1_lose_live_view) { Some(0x13a4) }
    else if cfg!(xm1_lose_file) { Some(0x136a) }
    else if cfg!(xm1_lose_free_space) { Some(0xac27) }
    else if cfg!(xm1_lose_end) { Some(0x9334) }
    else { None };

struct RecordingTask;

impl Task for RecordingTask {
    fn now(&mut self) -> Tick { Tick(unsafe { read_volatile(KERNEL_TICK) }) }

    fn devices(&mut self) -> Devices {
        const UNCACHED: usize = 0x4000_0000;
        let word = (&raw const xm1_lost_devices).map_addr(|address| address | UNCACHED);
        if unsafe { read_volatile(word) } == 0 { Devices::Ready } else { Devices::Lost }
    }

    #[cfg(not(xm1_beside_stock_root))]
    fn next_name(&mut self) -> NextName { if unsafe { xm1_next_name_state() } == 1 { NextName::Free } else { NextName::NotFree } }
    #[cfg(xm1_beside_stock_root)]
    fn next_name(&mut self) -> NextName { NextName::Free }

    #[cfg(not(xm1_beside_stock_root))]
    fn shutter(&mut self) -> ShutterWord {
        const SHUTTER_WORD: *const u32 = 0x40b2_0fc0 as *const u32;
        if unsafe { read_volatile(SHUTTER_WORD) } == 0 { ShutterWord::Clear } else { ShutterWord::Set }
    }
    #[cfg(xm1_beside_stock_root)]
    fn shutter(&mut self) -> ShutterWord { ShutterWord::Clear }

    fn state(&mut self, machine: Machine) -> u16 { unsafe { read_volatile(MACHINE_STATES.add(machine as usize)) } }
    fn notify(&mut self, notice: Notice, number: RequestId) { send_notice(notice as u16, number); }

    fn answer_power_part(&mut self) {
        let message = TaskMessage { code: POWER_PART_DONE, to: POWER_TASK, from: RECORDING_TASK, bytes: 0, payload: core::ptr::null() };
        unsafe { xm1_stock_send(POWER_TASK as u32, &message) };
    }

    fn ask_for_restart(&mut self, restart: Restart) { unsafe { write_volatile(&raw mut xm1_picture_watch_restart_uncached, restart as u32) } }
}

fn send_notice(code: u16, number: RequestId) {
    let message = NoticeMessage { code: code as u32, number: number.0, unread: [0; 18] };
    unsafe { xm1_stock_send_notice(&message) };
}

#[repr(transparent)]
struct Shared(UnsafeCell<Watch>);
// SAFETY: only the recording task calls the two entries.
unsafe impl Sync for Shared {}
#[no_mangle]
static xm1_picture_watch_state: Shared = Shared(UnsafeCell::new(Watch::new(DESK_LIMITS)));

fn watch<'a>() -> &'a mut Watch { unsafe { &mut *xm1_picture_watch_state.0.get() } }

/// # Safety
///
/// Called by the recording task's loop in place of the kernel's receive. `message` names a buffer for the payload.
#[no_mangle]
unsafe extern "C" fn xm1_picture_watch_receive(queue: u32, message: *mut TaskMessage, _forever: u32) -> i32 {
    loop {
        let timeout = match watch().before_wait(EXPOSURE, &mut RecordingTask) {
            Wait::Forever => FOREVER,
            Wait::For(ticks) => ticks.saturating_mul(UNITS_PER_TICK),
        };
        let status = unsafe { xm1_stock_receive(queue, message, timeout) };
        if status == TIMED_OUT { continue; }
        if status != 0 { return status; }
        let received = unsafe { &*message };
        if LOST == Some(received.code) { continue; }
        let words = (received.bytes as usize / 4).min(MOST_WORDS);
        let payload = if words == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(received.payload, words) } };
        if watch().message(Message { code: received.code, payload }, &mut RecordingTask) == Verdict::ToStock { return 0; }
    }
}

#[no_mangle]
extern "C" fn xm1_picture_watch_notice(code: u32, number: u32) -> i32 {
    let (code, number) = (code as u16, RequestId(number));
    if watch().notice(code, number, RecordingTask.now()) { send_notice(code, number); }
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    extern "C" { fn xm1_picture_watch_has_a_reachable_panic() -> !; }
    unsafe { xm1_picture_watch_has_a_reachable_panic() }
}
