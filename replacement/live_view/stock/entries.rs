//! Live view on stock's memory and beside stock's other tasks: the entries that the interrupts and task 48 call.
#![no_std]

use core::{mem::MaybeUninit, panic::PanicInfo};
use xm1_image_messages::{LiveViewOperation, TaskId};
use xm1_saclac_profile_geometry::profile::ProfileHandle;
use xm1_live_view::{FaceSearch, LiveView, MeteredRequest, PressRequest, RateRequest, Shared, ShotRequest, StartRequest, StopRequest, Unwritten, services::*, state::*};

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
    fn xm1_stock_mode_overlaps(mode: SensorMode) -> u32;
    fn xm1_stock_get_readout(readout: *mut Readout);
    fn xm1_stock_set_readout(readout: *const Readout) -> i32;
    fn xm1_stock_stamp_readout(readout: *mut Readout, scene: u32);
    fn xm1_stock_get_exposure(exposure: *mut Exposure);
    fn xm1_stock_set_exposure(exposure: *const Exposure) -> i32;
    fn xm1_stock_set_targets(frame: u32, display: u32) -> i32;
    fn xm1_stock_zoom_index() -> u32;
    fn xm1_stock_focus_position() -> u32;
    fn xm1_stock_place(placement: *const Placement, placed: *mut u32, _: u32, _: u32) -> i32;
    fn xm1_stock_hide_picture(hidden: u32) -> i32;
    fn xm1_stock_flush_display(output: u32) -> i32;
    fn xm1_stock_start_readout(second_field: Entry);
    fn xm1_stock_start_display_signals(signal: Entry) -> i32;
    fn xm1_stock_stop_display_signals() -> i32;
    fn xm1_stock_attach_field(line: u32, callback: Entry, order: u32, handle: *const Shared<u32>) -> i32;
    fn xm1_stock_detach_field(line: u32, handle: u32) -> i32;
    fn xm1_stock_configuration_byte(offset: u32) -> u8;
    fn xm1_stock_start_wide_pair(frame: u32, display: u32, second_field: Entry) -> u32;
    fn xm1_stock_start_pair(frame: u32, display: u32, second_field: Entry) -> u32;
    fn xm1_stock_stop_pair() -> i32;
    fn xm1_stock_begin_press_transfers() -> i32;
    fn xm1_stock_start_shot_pair(readout: *const ShotReadout, second_field: extern "C" fn(u32)) -> u32;
    fn xm1_stock_stop_shot_pair_after_frame() -> i32;
    fn xm1_stock_set_selection(selection: u32) -> i32;
    fn xm1_stock_balance(record_code: u32, triplet: *const [u16; 3], _: u32, balanced: *mut [u16; 3], _: u32, at_78: i32, _: u32);
    fn xm1_stock_switch_extra_target(value: u32) -> i32;
    fn xm1_stock_reduce(done: Entry, reducing: *const Reducing) -> i32;

    fn xm1_stock_change_area();
    fn xm1_stock_change_configuration();
    fn xm1_stock_start_contrast();
    fn xm1_stock_follow_focus_window();
    fn xm1_stock_count_process();
    fn xm1_stock_run_process();
    fn xm1_stock_feed_second_output();
    fn xm1_stock_start_focus_window();
    fn xm1_stock_start_movie_press_readout(second_field: Entry);
    fn xm1_stock_aim_movie_sensor();
    fn xm1_stock_turn_movie_frames();
    fn xm1_stock_turn_movie_display();
    fn xm1_stock_show_movie();
    fn xm1_stock_place_movie_press();
    fn xm1_stock_rest_movie_press();
    fn xm1_stock_stop_movie_press();
    fn xm1_stock_prepare_focus_copies();
    fn xm1_stock_shape_focus_copies();
    fn xm1_stock_filled_frame() -> u32;
    fn xm1_stock_copy_for_focus(frame: u32);
    fn xm1_stock_end_focus_copies();
    fn xm1_stock_finish_movie_stop();
    fn xm1_stock_stop_contrast();
    fn xm1_stock_clear_overlay();
    fn xm1_stock_clear_overlay_counts();
    fn xm1_stock_stop_scene_search();
    fn xm1_stock_reset_scene_search_inputs();
    fn xm1_stock_stop_scaler_job();
    fn xm1_stock_abandon_scaler();
    fn xm1_stock_reset_process();
    fn xm1_stock_prepare_process();
    fn xm1_stock_clear_frame_memory();
    fn xm1_stock_restart_scaler();
    fn xm1_stock_resume_scaler(scaler: ScalerState);
    fn xm1_stock_draw_overlay();
    fn xm1_stock_step_scaler();
    fn xm1_stock_place_movie_picture(_: u32) -> i32;
    fn xm1_stock_reduce_movie_frame();
    fn xm1_stock_tell_movie_zoom(zoom_index: u32);
    fn xm1_stock_search_faces(search: *const FaceSearch);

    /// The payload of the message that task 48 handles.
    static xm1_stock_request_start: StartRequest;
    static xm1_stock_request_press: PressRequest;
    static xm1_stock_request_metered: MeteredRequest;
    static xm1_stock_request_shot: ShotRequest;
    static xm1_stock_request_stop: StopRequest;
    static xm1_stock_request_word: Shared<u32>;
    static xm1_stock_request_rate: RateRequest;
    static xm1_stock_live_state: State;
    static xm1_stock_live_callbacks: Callbacks;
    static xm1_stock_overlay_held: Shared<u32>;
    static xm1_stock_face_search: FaceSearch;
}

struct Stock;

fn second_field_of(watcher: Watcher) -> Entry { match watcher { Watcher::Live => xm1_live_second_field, Watcher::Press => xm1_live_press_second_field, Watcher::Metered => xm1_live_metered_second_field } }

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
    fn call_shot(&self, callback: Callback, picture: &ShotPicture) {
        // SAFETY: the shot's sender left a function of these arguments here.
        let callback = unsafe { core::mem::transmute::<usize, extern "C" fn(i32, *const ShotPicture)>(callback.0 as usize) };
        callback(0, picture);
    }
    fn attach(&self, callback: FieldCallback, handle: &Shared<u32>) {
        let (line, entry, order): (u32, Entry, u32) = match callback {
            FieldCallback::First => (0, xm1_live_first_field, 0),
            FieldCallback::Stage | FieldCallback::PressStage | FieldCallback::MeteredStage => (1, xm1_live_stage, 1),
            FieldCallback::PressFirst => (0, xm1_live_press_first_field, 1),
            FieldCallback::MeteredFirst => (0, xm1_live_metered_first_field, 1),
            FieldCallback::ShotFirst => (0, xm1_live_shot_first_field, 1),
        };
        unsafe { xm1_stock_attach_field(line, entry, order, handle) };
    }
    fn detach_field(&self, handle: u32) { unsafe { xm1_stock_detach_field(0, handle) }; }
    fn detach_stage(&self, handle: u32) { unsafe { xm1_stock_detach_field(1, handle) }; }
    fn start_display_signals(&self, watcher: Watcher) {
        let entry: Entry = match watcher { Watcher::Live => xm1_live_display, Watcher::Press => xm1_live_press_display, Watcher::Metered => xm1_live_metered_display };
        unsafe { xm1_stock_start_display_signals(entry) };
    }
    fn stop_display_signals(&self) { unsafe { xm1_stock_stop_display_signals() }; }
    fn configuration(&self, offset: u16) -> u8 { unsafe { xm1_stock_configuration_byte(u32::from(offset)) } }
    fn start_wide_readout(&self, frame: u32, display: u32, watcher: Watcher) -> u32 { unsafe { xm1_stock_start_wide_pair(frame, display, second_field_of(watcher)) } }
    fn start_readout(&self, frame: u32, display: u32, watcher: Watcher) -> u32 { unsafe { xm1_stock_start_pair(frame, display, second_field_of(watcher)) } }
    fn stop_readout(&self) { unsafe { xm1_stock_stop_pair() }; }
    fn begin_press_transfers(&self) { unsafe { xm1_stock_begin_press_transfers() }; }
    fn start_shot_readout(&self, readout: &ShotReadout) -> u32 { unsafe { xm1_stock_start_shot_pair(readout, xm1_live_shot_second_field) } }
    fn stop_shot_readout_after_frame(&self) { unsafe { xm1_stock_stop_shot_pair_after_frame() }; }
    fn set_selection(&self, selection: u32) { unsafe { xm1_stock_set_selection(selection) }; }
    fn balance(&self, record_code: u32, triplet: [u16; 3], at_78: i16) -> [u16; 3] {
        let mut balanced = triplet;
        unsafe { xm1_stock_balance(record_code, &triplet, 0, &mut balanced, 0, i32::from(at_78), 0) };
        balanced
    }
    fn switch_extra_target(&self, on: bool) { unsafe { xm1_stock_switch_extra_target(if on { 7 } else { 0 }) }; }

    fn sensor_mode(&self) -> SensorMode { unsafe { xm1_stock_sensor_mode() } }
    fn mode_is_extended(&self, mode: SensorMode) -> bool { unsafe { xm1_stock_mode_is_extended(mode) != 0 } }
    fn mode_overlaps(&self, mode: SensorMode) -> bool { unsafe { xm1_stock_mode_overlaps(mode) != 0 } }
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
    fn zoom_index(&self) -> u32 { unsafe { xm1_stock_zoom_index() } }
    fn focus_position(&self) -> u16 { unsafe { xm1_stock_focus_position() as u16 } }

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
    fn start_movie_press_readout(&self) { unsafe { xm1_stock_start_movie_press_readout(xm1_live_press_second_field) } }
    fn aim_movie_sensor(&self) { unsafe { xm1_stock_aim_movie_sensor() } }
    fn turn_movie_pools(&self) { unsafe { xm1_stock_turn_movie_frames(); xm1_stock_turn_movie_display() } }
    fn show_movie_press(&self) { unsafe { xm1_stock_show_movie(); xm1_stock_place_movie_press() } }
    fn rest_movie_press(&self) { unsafe { xm1_stock_rest_movie_press() } }
    fn stop_movie_press(&self) { unsafe { xm1_stock_stop_movie_press() } }
    fn prepare_focus_copies(&self) { unsafe { xm1_stock_prepare_focus_copies() } }
    fn shape_focus_copies(&self) { unsafe { xm1_stock_shape_focus_copies() } }
    fn copy_for_focus(&self) { unsafe { xm1_stock_copy_for_focus(xm1_stock_filled_frame()) } }
    fn end_focus_copies(&self) { unsafe { xm1_stock_end_focus_copies() } }
    fn finish_movie_stop(&self) { unsafe { xm1_stock_finish_movie_stop() } }
    fn stop_contrast(&self) { unsafe { xm1_stock_stop_contrast() } }
    fn clear_overlay(&self) { unsafe { xm1_stock_clear_overlay() } }
    fn clear_overlay_counts(&self) { unsafe { xm1_stock_clear_overlay_counts() } }
    fn stop_scene_search(&self) { unsafe { xm1_stock_stop_scene_search() } }
    fn reset_scene_search_inputs(&self) { unsafe { xm1_stock_reset_scene_search_inputs() } }
    fn stop_scaler_job(&self) { unsafe { xm1_stock_stop_scaler_job() } }
    fn abandon_scaler(&self) { unsafe { xm1_stock_abandon_scaler() } }
    fn reset_process(&self) { unsafe { xm1_stock_reset_process() } }
    fn prepare_process(&self) { unsafe { xm1_stock_prepare_process() } }
    fn clear_frame_memory(&self) { unsafe { xm1_stock_clear_frame_memory() } }
    fn restart_scaler(&self) { unsafe { xm1_stock_restart_scaler() } }
    fn resume_scaler(&self) { unsafe { xm1_stock_resume_scaler(ScalerState::REFILLING) } }
    fn draw_overlay(&self) { unsafe { xm1_stock_draw_overlay() } }
    fn step_scaler(&self) { unsafe { xm1_stock_step_scaler() } }
    fn place_movie_picture(&self) -> bool { unsafe { xm1_stock_place_movie_picture(0) == 1 } }
    fn reduce_movie_frame(&self) { unsafe { xm1_stock_reduce_movie_frame() } }
    fn tell_movie_zoom(&self) { unsafe { xm1_stock_tell_movie_zoom(xm1_stock_zoom_index()) } }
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

/// Stock `0x1032c34`.
#[no_mangle]
pub extern "C" fn xm1_live_press_first_field() { LIVE_VIEW.press_first_field(); }
/// Stock `0x1032cb0`.
#[no_mangle]
pub extern "C" fn xm1_live_press_second_field() { LIVE_VIEW.press_second_field(); }
/// Stock `0x1032b40`, and `0x1032b94` of a movie.
#[no_mangle]
pub extern "C" fn xm1_live_press_display() { LIVE_VIEW.press_display_signal(); }
/// Stock `0x1032d4c`.
#[no_mangle]
pub extern "C" fn xm1_live_on_start_press() { LIVE_VIEW.start_press(unsafe { &xm1_stock_request_press }); }
/// Stock `0x1033004`.
#[no_mangle]
pub extern "C" fn xm1_live_on_press_first_field() { LIVE_VIEW.on_press_first_field(); }
/// Stock `0x10330c0`.
#[no_mangle]
pub extern "C" fn xm1_live_on_press_second_field() { LIVE_VIEW.on_press_second_field(); }
/// Stock `0x1033240`.
#[no_mangle]
pub extern "C" fn xm1_live_on_press_display() { LIVE_VIEW.on_press_display_signal(); }

/// Stock `0x1033844`.
#[no_mangle]
pub extern "C" fn xm1_live_metered_first_field() { LIVE_VIEW.metered_first_field(); }
/// Stock `0x103357c`.
#[no_mangle]
pub extern "C" fn xm1_live_metered_second_field() { LIVE_VIEW.metered_second_field(); }
/// Stock `0x1033344`.
#[no_mangle]
pub extern "C" fn xm1_live_metered_display() { LIVE_VIEW.metered_display_signal(); }
/// Stock `0x1028a80`.
#[no_mangle]
pub extern "C" fn xm1_live_shot_first_field() { LIVE_VIEW.shot_first_field(); }
/// Stock `0x10324e8`.
#[no_mangle]
pub extern "C" fn xm1_live_on_start() { LIVE_VIEW.start(unsafe { &xm1_stock_request_start }); }
/// Stock `0x1033b90`.
#[no_mangle]
pub extern "C" fn xm1_live_on_start_metered() { LIVE_VIEW.start_metered(unsafe { &xm1_stock_request_metered }); }
/// Stock `0x1029d00`.
#[no_mangle]
pub extern "C" fn xm1_live_on_shot() { LIVE_VIEW.start_shot(unsafe { &xm1_stock_request_shot }); }
/// Stock `0x1028c4c`.
#[no_mangle]
pub extern "C" fn xm1_live_on_stop() { LIVE_VIEW.stop(unsafe { &xm1_stock_request_stop }); }
/// Stock `0x102d4e8`.
#[no_mangle]
pub extern "C" fn xm1_live_on_double_balance() { LIVE_VIEW.double_balance(unsafe { xm1_stock_request_word.get() }); }
/// Stock `0x102d1d8`.
#[no_mangle]
pub extern "C" fn xm1_live_on_rate() { LIVE_VIEW.change_rate(unsafe { &xm1_stock_request_rate }); }
/// Stock `0x1029584`.
#[no_mangle]
pub extern "C" fn xm1_live_on_shot_first_field() { LIVE_VIEW.on_shot_first_field(); }
/// Stock `0x102a058`.
#[no_mangle]
pub extern "C" fn xm1_live_on_shot_second_field() { LIVE_VIEW.on_shot_second_field(); }
/// Stock `0x1033e00`.
#[no_mangle]
pub extern "C" fn xm1_live_on_metered_first_field() { LIVE_VIEW.on_metered_first_field(); }
/// Stock `0x1033e40`.
#[no_mangle]
pub extern "C" fn xm1_live_on_metered_second_field() { LIVE_VIEW.on_metered_second_field(); }
/// Stock `0x1033ee8`.
#[no_mangle]
pub extern "C" fn xm1_live_on_metered_display() { LIVE_VIEW.on_metered_display_signal(); }
/// Stock `0x10289ec`.
#[no_mangle]
pub extern "C" fn xm1_live_shot_second_field(failed: u32) { LIVE_VIEW.shot_second_field(failed); }
/// Stock `0x1031a88`, `0x1032be8` and `0x10332f8`, which have no effect either.
#[no_mangle]
pub extern "C" fn xm1_live_stage() {}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { unsafe { xm1_no_panic_is_reachable() } }
