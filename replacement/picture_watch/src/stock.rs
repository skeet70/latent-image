use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};

use xm1_picture_sequence::{FaultPathLimits, Limits, Mode, NextName, RequestId, ShutterWord, Tick, Ticks};

use crate::closing::{ClosingLimits, Order, Route};
use crate::kept::Kept;
use crate::message::Message;
use crate::watch::{Devices, Machine, NextShot, Notice, Restart, Task, Verdict, Wait, Watch, WatchLimits};

const KERNEL_TICK: *const u32 = 0x400c_0800 as *const u32;
const MACHINE_STATES: *const u16 = 0x0154_5850 as *const u16;
/// The recording task's word with the address of the picture settings.
const PICTURE_SETTINGS: *const u32 = 0x0152_9fb4 as *const u32;
/// 1 while the scene recognition of SR+ is on.
const SCENE_RECOGNITION: *const u32 = 0x0091_68d8 as *const u32;
const SCENE_FLAGS: *const u32 = 0x0091_68e0 as *const u32;
const SHAKE_REDUCTION: u32 = 1 << 10;
/// Lens control's words for a running focus and aperture movement.
const LENS_MOVES: [*const u32; 2] = [0x0094_2b90 as *const u32, 0x0094_2b94 as *const u32];

const INTERFACE_TASK: u8 = 1;
const POWER_TASK: u8 = 2;
const RECORDING_TASK: u8 = 3;
const SENSOR_TASK: u8 = 43;
const LENS_TASK: u8 = 50;
const LENS_WATCH_TASK: u8 = 99;
const POWER_PART_DONE: u16 = 0x93e7;
const LENS_CLOSED: u16 = 0x139a;

/// Stock's callbacks: each posts its answer to the recording task, the first `0x13c5`, which nobody needs here.
const LENS_FOLLOWED: u32 = 0xdf_6b48;
const LIVE_VIEW_STOPPED: u32 = 0xde_fc10;
const LENS_ENDED: u32 = 0xde_fb50;
const LENS_CONTROL_ENDED: u32 = 0xde_fd88;
const LENS_LINK_CLOSED: u32 = 0xde_8784;

/// Stock sends 1 in place of 15 when this word is 1 (`0xdf1ae8`). Nothing in its task is known to set it.
const SHORT_LENS_END: *const u32 = 0x0152_c984 as *const u32;

const UNITS_PER_TICK: u32 = 10;
const FOREVER: u32 = u32::MAX;
const TIMED_OUT: i32 = -50;

const MOST_WORDS: usize = 16;

#[repr(C)]
pub struct TaskMessage {
    code: u16,
    from: u8,
    to: u8,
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
    /// 1 or 0, for the interface.
    static mut xm1_picture_watch_busy_uncached: u32;
    /// For the interface, which must not erase meanwhile.
    static mut xm1_picture_watch_unsaved_uncached: u32;
    /// Pictures saved since the start.
    static mut xm1_picture_watch_saved_uncached: u32;
    /// One byte for each driver, not zero when its device is lost: JPEG decoder, warp, copy engine, still processor. Read
    /// uncached.
    static xm1_lost_devices: u32;
    fn xm1_stock_receive(queue: u32, message: *mut TaskMessage, timeout: u32) -> i32;
    fn xm1_stock_send(queue: u32, message: *const TaskMessage) -> i32;
    fn xm1_stock_current_task() -> u32;
    fn xm1_stock_send_notice(notice: *const NoticeMessage) -> i32;
    #[cfg(not(xm1_beside_stock_root))]
    fn xm1_next_name_state() -> u32;
}

const fn ticks(count: u32) -> Ticks {
    match Ticks::new(count) { Some(ticks) => ticks, None => panic!("no time") }
}

const FAULT_PATH: FaultPathLimits = FaultPathLimits { shutter: ticks(100), unasked: ticks(6000), part: ticks(1500) };

/// The lens drive's own 3 s (LENS1). Twice ST2's longest reading if that is more.
const LENS_MOVEMENT: Ticks = ticks(300);

/// `taking` from stock's emulated shots, the picture's others from its shots on Body B (ST1).
const DESK_LIMITS: WatchLimits = WatchLimits {
    picture: match Limits::new(FAULT_PATH, ticks(500), ticks(151), ticks(1600), ticks(500), ticks(100)) {
        Ok(limits) => limits,
        Err(_) => panic!("the limits contradict each other"),
    },
    closing: match ClosingLimits::new(FAULT_PATH, ticks(200), LENS_MOVEMENT, LENS_MOVEMENT, ticks(100), ticks(100)) {
        Ok(limits) => limits,
        Err(_) => panic!("the closing reaches the fault path's limit"),
    },
    // Autofocus is not measured.
    half_press: ticks(500),
};

/// Root admits one measured exposure, shorter than a frame.
const EXPOSURE: Ticks = ticks(10);

/// The messages the control image swallows.
const LOST: &[u16] = if cfg!(any(xm1_lose_raw, xm1_lose_half_press_end)) { &[0x137e] }
    else if cfg!(xm1_lose_sensor) { &[0x135d] }
    else if cfg!(xm1_lose_live_view) { &[0x13a4] }
    else if cfg!(xm1_lose_file) { &[0x136a] }
    else if cfg!(xm1_lose_free_space) { &[0xac27] }
    else if cfg!(xm1_lose_end) { &[0x9334] }
    else if cfg!(xm1_lose_stop_answer) { &[0x136a, 0x139d] }
    else if cfg!(xm1_lose_lens_answers) { &[0x136a, 0x139a, 0x1395, 0x13ea] }
    else { &[] };

/// `xm1_trace_wire::next_shot`. Root writes it through the cache, on this core.
#[cfg(not(xm1_beside_stock_root))]
const NEXT_SHOT: *const u32 = 0x00bf_19a8 as *const u32;
#[cfg(not(xm1_beside_stock_root))]
const TAKEN: u32 = 1;

/// The interface's screen state, and its values from the switch-off's begin on: 12 while an external supply keeps the camera on.
const SCREEN_STATE: *const u32 = 0x0095_00ec as *const u32;
const SWITCHING_OFF: [u32; 2] = [12, 13];

struct RecordingTask;

impl Task for RecordingTask {
    fn now(&mut self) -> Tick { Tick(unsafe { read_volatile(KERNEL_TICK) }) }

    fn mode(&mut self) -> Mode {
        let [number, recognition, flags] = [unsafe { read_volatile(PICTURE_SETTINGS) } as *const u32, SCENE_RECOGNITION, SCENE_FLAGS].map(|word| unsafe { read_volatile(word) });
        Mode::at_press(number, recognition == 1 && flags & SHAKE_REDUCTION != 0)
    }
    fn devices(&mut self) -> Devices {
        const UNCACHED: usize = 0x4000_0000;
        /// No picture starts the JPEG decoder.
        const NEEDED: u32 = !0xff;
        let word = (&raw const xm1_lost_devices).map_addr(|address| address | UNCACHED);
        if unsafe { read_volatile(word) } & NEEDED == 0 { Devices::Ready } else { Devices::Lost }
    }

    #[cfg(not(xm1_beside_stock_root))]
    fn next_name(&mut self) -> NextName { if unsafe { xm1_next_name_state() } == 1 { NextName::Free } else { NextName::NotFree } }
    #[cfg(xm1_beside_stock_root)]
    fn next_name(&mut self) -> NextName { NextName::Free }

    #[cfg(not(xm1_beside_stock_root))]
    fn next_shot(&mut self) -> NextShot { if unsafe { read_volatile(NEXT_SHOT) } & 0xff == TAKEN { NextShot::Taken } else { NextShot::NotTaken } }
    #[cfg(xm1_beside_stock_root)]
    fn next_shot(&mut self) -> NextShot { NextShot::Taken }

    fn switching_off(&mut self) -> bool { SWITCHING_OFF.contains(&unsafe { read_volatile(SCREEN_STATE) }) }

    fn half_press_measures(&mut self) -> bool { !cfg!(xm1_beside_stock_root) }

    #[cfg(not(xm1_beside_stock_root))]
    fn shutter(&mut self) -> ShutterWord {
        const SHUTTER_WORD: *const u32 = 0x40b2_0fc0 as *const u32;
        if unsafe { read_volatile(SHUTTER_WORD) } == 0 { ShutterWord::Clear } else { ShutterWord::Set }
    }
    #[cfg(xm1_beside_stock_root)]
    fn shutter(&mut self) -> ShutterWord { ShutterWord::Clear }

    fn takes_series(&mut self) -> bool { cfg!(xm1_beside_stock_root) }

    fn state(&mut self, machine: Machine) -> u16 { unsafe { read_volatile(MACHINE_STATES.add(machine as usize)) } }
    fn notify(&mut self, notice: Notice, number: RequestId) { send_notice(notice as u16, number); }

    fn lens_moves(&mut self) -> bool { LENS_MOVES.iter().any(|word| unsafe { read_volatile(*word) } != 0) }

    fn order(&mut self, order: Order) {
        match order {
            Order::StopLiveView => {
                send(RECORDING_TASK, SENSOR_TASK, 0x3b25, &[LENS_FOLLOWED, 0, 0]);
                send(RECORDING_TASK, SENSOR_TASK, 0x3b03, &[LIVE_VIEW_STOPPED, 3, 2, 0, 0, 0]);
            }
            Order::EndLens(Route::SensorTask) => send(RECORDING_TASK, SENSOR_TASK, 0x3b05, &[LENS_ENDED, lens_end(), 0]),
            Order::EndLens(Route::Direct) => {
                send(RECORDING_TASK, LENS_TASK, 0x4203, &[xm1_picture_watch_lens_closed as *const () as u32, lens_end(), 0, 0]);
            }
            Order::EndLensControl(Route::SensorTask) => send(RECORDING_TASK, SENSOR_TASK, 0x3b01, &[LENS_CONTROL_ENDED]),
            Order::EndLensControl(Route::Direct) => send(RECORDING_TASK, LENS_TASK, 0x4201, &[]),
            Order::CloseLensLink => send(RECORDING_TASK, LENS_WATCH_TASK, 0x7302, &[LENS_LINK_CLOSED, 0, 0, 0, 0, 0]),
        }
    }

    fn answer_power_part(&mut self) { send(RECORDING_TASK, POWER_TASK, POWER_PART_DONE, &[]) }

    fn ask_for_restart(&mut self, restart: Restart) { unsafe { write_volatile(&raw mut xm1_picture_watch_restart_uncached, restart as u32) } }
    fn show_unsaved(&mut self, pictures: u32) { unsafe { write_volatile(&raw mut xm1_picture_watch_unsaved_uncached, pictures) } }
    fn show_busy(&mut self, busy: bool) { unsafe { write_volatile(&raw mut xm1_picture_watch_busy_uncached, busy as u32) } }
    #[cfg(not(xm1_beside_stock_root))]
    fn tell_fault_path_of_an_end(&mut self) {
        const PICTURE_ENDED: *mut u32 = 0x40b2_0cb0 as *mut u32;
        unsafe { write_volatile(PICTURE_ENDED, 1) }
    }
    #[cfg(xm1_beside_stock_root)]
    fn tell_fault_path_of_an_end(&mut self) {}

    fn count_saved(&mut self) {
        let word = &raw mut xm1_picture_watch_saved_uncached;
        unsafe { write_volatile(word, read_volatile(word).wrapping_add(1)) }
    }
}

/// The word that Task 43 passes on from `0x3b05` to `0x4203` (`0xf151e8`).
fn lens_end() -> u32 { if unsafe { read_volatile(SHORT_LENS_END) } == 1 { 1 } else { 15 } }

/// The kernel copies the payload.
fn send(from: u8, to: u8, code: u16, payload: &[u32]) {
    let message = TaskMessage { code, to, from, bytes: size_of_val(payload) as u32, payload: payload.as_ptr() };
    unsafe { xm1_stock_send(to as u32, &message) };
}

/// Lens control calls it from its own task.
extern "C" fn xm1_picture_watch_lens_closed(_status: u32, _detail: u32) { send(LENS_TASK, RECORDING_TASK, LENS_CLOSED, &[]) }

fn send_notice(code: u16, number: RequestId) {
    let message = NoticeMessage { code: code as u32, number: number.0, unread: [0; 18] };
    unsafe { xm1_stock_send_notice(&message) };
}

#[repr(transparent)]
struct Shared(UnsafeCell<Watch>);
// SAFETY: only the recording task gets past the two entries' first lines.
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
        if let Some(kept) = watch().next_kept(RecordingTask.now()) {
            if watch().message(Message { code: kept.code, payload: kept.payload() }, &mut RecordingTask) == Verdict::Kept { continue; }
            unsafe { hand_over(message, &kept) };
            return 0;
        }
        let status = unsafe { xm1_stock_receive(queue, message, timeout) };
        if status == TIMED_OUT { continue; }
        // Stock's loop dispatches the buffer again after a failed receive.
        if status != 0 { if watch().keeps_all() { continue; } return status; }
        let received = unsafe { &*message };
        if LOST.contains(&received.code) { continue; }
        let words = (received.bytes as usize / 4).min(MOST_WORDS);
        let payload = if words == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(received.payload, words) } };
        if watch().message(Message { code: received.code, payload }, &mut RecordingTask) == Verdict::ToStock { return 0; }
    }
}

/// # Safety
///
/// `message` names a buffer for the payload, as for the kernel's receive.
unsafe fn hand_over(message: *mut TaskMessage, kept: &Kept) {
    let payload = kept.payload();
    unsafe {
        let buffer = (*message).payload.cast_mut();
        for (index, word) in payload.iter().enumerate() { buffer.add(index).write(*word); }
        message.write(TaskMessage { code: kept.code, to: RECORDING_TASK, from: INTERFACE_TASK, bytes: size_of_val(payload) as u32, payload: buffer });
    }
}

/// Called by //replacement/picture_machine in the recording task.
#[no_mangle]
extern "C" fn xm1_picture_watch_unfollowed_mode() { watch().found_unfollowed_mode() }

#[no_mangle]
extern "C" fn xm1_picture_watch_notice(code: u32, number: u32) -> i32 {
    let (code, number) = (code as u16, RequestId(number));
    if unsafe { xm1_stock_current_task() } as u8 != RECORDING_TASK { send_notice(code, number); return 0; }
    if cfg!(xm1_lose_half_press_end) && code == Notice::Done as u16 && number.0 & 0xffc0 == 0x22c0 { return 0; }
    if watch().notice(code, number, &mut RecordingTask) { send_notice(code, number); }
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    extern "C" { fn xm1_picture_watch_has_a_reachable_panic() -> !; }
    unsafe { xm1_picture_watch_has_a_reachable_panic() }
}
