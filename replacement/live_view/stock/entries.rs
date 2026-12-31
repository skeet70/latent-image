//! Live view on stock's memory and beside stock's other tasks: the entries that the interrupts and task 48 call.
#![no_std]

use core::{mem::MaybeUninit, panic::PanicInfo};
use xm1_image_messages::{LiveViewOperation, TaskId};
use xm1_saclac_profile_geometry::profile::ProfileHandle;
use xm1_live_view::{FaceSearch, LiveView, Shared, Unwritten, services::*, state::*};

type Entry = extern "C" fn();
#[repr(C)]
struct Message { operation: u16, sender: u8, receiver: u8, payload: [u32; 2] }

extern "C" {
    fn xm1_no_panic_is_reachable() -> !;
    fn xm1_stock_enter_critical() -> u32;
    fn xm1_stock_leave_critical(token: u32);
    fn xm1_stock_current_task() -> u8;
    fn xm1_stock_send(queue: u32, message: *const Message) -> i32;

    fn xm1_stock_sensor_mode() -> SensorMode;
    fn xm1_stock_mode_is_extended(mode: SensorMode) -> u32;
    fn xm1_stock_get_readout(readout: *mut Readout);
    fn xm1_stock_set_readout(readout: *const Readout) -> i32;
    fn xm1_stock_stamp_readout(readout: *mut Readout, scene: u32);
    fn xm1_stock_get_exposure(exposure: *mut Exposure);
    fn xm1_stock_set_exposure(exposure: *const Exposure) -> i32;
    fn xm1_stock_set_targets(frame: u32, display: u32) -> i32;
    fn xm1_stock_aperture_index() -> u32;
    fn xm1_stock_aperture_position() -> u32;
    fn xm1_stock_place(placement: *const Placement, placed: *mut u32, _: u32, _: u32) -> i32;
    fn xm1_stock_hide_picture(hidden: u32) -> i32;
    fn xm1_stock_flush_display(output: u32) -> i32;
    fn xm1_stock_start_readout(second_field: Entry);
    fn xm1_stock_start_display_signals(signal: Entry) -> i32;
    fn xm1_stock_reduce(done: Entry, reducing: *const Reducing) -> i32;

    fn xm1_stock_change_area();
    fn xm1_stock_change_configuration();
    fn xm1_stock_start_contrast();
    fn xm1_stock_follow_focus_window();
    fn xm1_stock_count_process();
    fn xm1_stock_run_process();
    fn xm1_stock_feed_second_output();
    fn xm1_stock_start_focus_window();
    fn xm1_stock_paired_second_field();
    fn xm1_stock_finish_stop();
    fn xm1_stock_draw_overlay();
    fn xm1_stock_step_scaler();
    fn xm1_stock_place_movie_picture(_: u32) -> i32;
    fn xm1_stock_reduce_movie_frame();
    fn xm1_stock_search_faces(search: *const FaceSearch);

    static xm1_stock_request_rate: RateRequest;
    static xm1_stock_live_state: State;
    static xm1_stock_live_callbacks: Callbacks;
    static xm1_stock_overlay_held: Shared<u32>;
    static xm1_stock_face_search: FaceSearch;
}

struct Stock;

fn message(operation: LiveViewOperation, sender: u8) -> Message {
    Message { operation: operation.number().0, sender, receiver: TaskId::LIVE_VIEW.0, payload: [0; 2] }
}

// SAFETY for every call below: the link names stock's functions with their signatures, and each pointer is to a
// complete value that lives through the call.
impl Services for Stock {
    fn critical<R>(&self, section: impl FnOnce() -> R) -> R {
        let token = unsafe { xm1_stock_enter_critical() };
        let result = section();
        unsafe { xm1_stock_leave_critical(token) };
        result
    }
    fn post(&self, operation: LiveViewOperation) {
        unsafe { xm1_stock_send(u32::from(TaskId::LIVE_VIEW.0), &message(operation, xm1_stock_current_task())) };
    }
    fn post_from_interrupt(&self, operation: LiveViewOperation) {
        unsafe { xm1_stock_send(u32::from(TaskId::LIVE_VIEW.0), &message(operation, TaskId::LIVE_VIEW.0)) };
    }
    fn call(&self, callback: Callback, result: i32) {
        // SAFETY: whoever asked for the answer left a function of one argument here.
        let callback = unsafe { core::mem::transmute::<usize, extern "C" fn(i32)>(callback.0 as usize) };
        callback(result);
    }
    fn start_display_signals(&self) { unsafe { xm1_stock_start_display_signals(xm1_live_display) }; }

    fn sensor_mode(&self) -> SensorMode { unsafe { xm1_stock_sensor_mode() } }
    fn mode_is_extended(&self, mode: SensorMode) -> bool { unsafe { xm1_stock_mode_is_extended(mode) != 0 } }
    fn frame_time(&self, mode: SensorMode) -> Option<u32> {
        xm1_exposure::stock::timing().frame_time(ProfileHandle(mode.0), xm1_exposure::stock::programmed_lines)
    }
    fn readout(&self) -> Readout {
        let mut readout = MaybeUninit::uninit();
        // SAFETY: stock fills all 0xc8 bytes.
        unsafe { xm1_stock_get_readout(readout.as_mut_ptr()); readout.assume_init() }
    }
    fn set_readout(&self, readout: &Readout) { unsafe { xm1_stock_set_readout(readout) }; }
    fn stamp(&self, readout: &mut Readout) { unsafe { xm1_stock_stamp_readout(readout, 0) }; }
    fn exposure(&self) -> Exposure {
        let mut exposure = MaybeUninit::uninit();
        // SAFETY: stock fills all 0x48 bytes.
        unsafe { xm1_stock_get_exposure(exposure.as_mut_ptr()); exposure.assume_init() }
    }
    fn set_exposure(&self, exposure: &Exposure) { unsafe { xm1_stock_set_exposure(exposure) }; }
    fn set_targets(&self, frame: u32, display: u32) { unsafe { xm1_stock_set_targets(frame, display) }; }
    fn aperture_index(&self) -> u32 { unsafe { xm1_stock_aperture_index() } }
    fn aperture_position(&self) -> u16 { unsafe { xm1_stock_aperture_position() as u16 } }

    fn place(&self, placement: &Placement) -> bool {
        let mut placed = 0;
        unsafe { xm1_stock_place(placement, &mut placed, 0, 0) };
        placed == 1
    }
    fn set_picture_shown(&self, shown: bool) { unsafe { xm1_stock_hide_picture(u32::from(!shown)) }; }
    fn flush_display(&self) { unsafe { xm1_stock_flush_display(0) }; }
    fn reduce(&self, reducing: &Reducing) { unsafe { xm1_stock_reduce(xm1_live_shown, reducing) }; }
}

impl Unwritten for Stock {
    fn change_area(&self) { unsafe { xm1_stock_change_area() } }
    fn change_configuration(&self) { unsafe { xm1_stock_change_configuration() } }
    fn start_contrast(&self) { unsafe { xm1_stock_start_contrast() } }
    fn follow_focus_window(&self) { unsafe { xm1_stock_follow_focus_window() } }
    fn count_process(&self) { unsafe { xm1_stock_count_process() } }
    fn run_process(&self) { unsafe { xm1_stock_run_process() } }
    fn feed_second_output(&self) { unsafe { xm1_stock_feed_second_output() } }
    fn start_focus_window(&self) { unsafe { xm1_stock_start_focus_window() } }
    fn paired_second_field(&self) { unsafe { xm1_stock_paired_second_field() } }
    fn finish_stop(&self) { unsafe { xm1_stock_finish_stop() } }
    fn draw_overlay(&self) { unsafe { xm1_stock_draw_overlay() } }
    fn step_scaler(&self) { unsafe { xm1_stock_step_scaler() } }
    fn place_movie_picture(&self) -> bool { unsafe { xm1_stock_place_movie_picture(0) == 1 } }
    fn reduce_movie_frame(&self) { unsafe { xm1_stock_reduce_movie_frame() } }
    fn search_faces(&self) { unsafe { xm1_stock_search_faces(&xm1_stock_face_search) } }
}

// SAFETY: the link places these at stock's addresses, and every field is one of `Shared`.
static LIVE_VIEW: LiveView<'static, Stock> =
    unsafe { LiveView { state: &xm1_stock_live_state, callbacks: &xm1_stock_live_callbacks, overlay_held: &xm1_stock_overlay_held, face_search: &xm1_stock_face_search, services: Stock } };

/// Where stock's start and restart of live view call `0x102e2a4`, before they register a field callback. The task that
/// comes here waits until the loader has opened the range of this code, so no interrupt can enter it earlier.
#[no_mangle]
pub extern "C" fn xm1_live_start_readout(second_field: Entry) { unsafe { xm1_stock_start_readout(second_field) } }
/// Stock `0x1031ad4`.
#[no_mangle]
pub extern "C" fn xm1_live_first_field() { LIVE_VIEW.first_field(); }
/// Stock `0x1031b78`.
#[no_mangle]
pub extern "C" fn xm1_live_second_field() { LIVE_VIEW.second_field(); }
/// Stock `0x1031c54`.
#[no_mangle]
pub extern "C" fn xm1_live_display() { LIVE_VIEW.display_signal(); }
/// Stock `0x102dec8`.
#[no_mangle]
pub extern "C" fn xm1_live_shown() { LIVE_VIEW.reduced(); }
/// Stock `0x103243c`.
#[no_mangle]
pub extern "C" fn xm1_live_on_first_field() { LIVE_VIEW.on_first_field(); }
/// Stock `0x1031ca8`.
#[no_mangle]
pub extern "C" fn xm1_live_on_second_field() { LIVE_VIEW.on_second_field(); }
/// Stock `0x1031dc0`.
#[no_mangle]
pub extern "C" fn xm1_live_on_display() { LIVE_VIEW.on_display_signal(); }
/// Stock `0x1031928`.
#[no_mangle]
pub extern "C" fn xm1_live_on_shown() { LIVE_VIEW.on_reduced(); }

/// Stock `0x102d1d8`.
#[no_mangle]
pub extern "C" fn xm1_live_on_rate() { LIVE_VIEW.change_rate(unsafe { &xm1_stock_request_rate }); }
#[panic_handler]
fn panic(_: &PanicInfo) -> ! { unsafe { xm1_no_panic_is_reachable() } }
