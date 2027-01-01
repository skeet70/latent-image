//! What the rest of the camera asks of lens control: requests, which become messages to the task, and values.
use super::*;

const UNSENT: u32 = 0x84;
const NO_SUCH_APPROACH: u32 = 0x81;
const NOT_CREATED: u32 = 0x83;
const APPROACHES: u32 = 3;

#[inline(never)]
fn request(event: task::Event, words: &[u32]) -> u32 {
    let payload = if words.is_empty() { core::ptr::null() } else { words.as_ptr().cast() };
    if send(TASK, event.message(), payload, core::mem::size_of_val(words) as u32) { 0 } else { UNSENT }
}
fn half(value: i32) -> u32 { value as u32 & 0xffff }

#[no_mangle]
extern "C" fn xm1_lens_open() { request(task::Event::OPEN, &[]); }
#[no_mangle]
extern "C" fn xm1_lens_close() { request(task::Event::CLOSE, &[]); }
#[no_mangle]
extern "C" fn xm1_lens_drive_by(done: Callback, distance: i32, approach: u32, unused: u32, side: u32, class: u32, last: u32) -> u32 {
    if approach >= APPROACHES { return NO_SUCH_APPROACH; }
    request(task::Event::BY_DISTANCE, &[done.0, half(distance), approach, unused, side, class, last])
}
#[no_mangle]
extern "C" fn xm1_lens_drive_at(done: Callback, distance: i32, approach: u32, rate: u32, unused: u32, side: u32, class: u32, last: u32) -> u32 {
    if approach >= APPROACHES { return NO_SUCH_APPROACH; }
    request(task::Event::AT_RATE, &[done.0, half(distance), rate, approach, unused, side, class, last])
}
#[no_mangle]
extern "C" fn xm1_lens_drive_faster(rate: u32) -> u32 { request(task::Event::NEW_RATE, &[rate]) }
#[no_mangle]
extern "C" fn xm1_lens_drive_halts() -> u32 { request(task::Event::AT_RATE_HALTS, &[]) }
#[no_mangle]
extern "C" fn xm1_lens_drive_into(done: Callback, toward: u32, scale: u32, low: i32, high: i32, unused: u32, side: u32, class: u32, kind: u32, width: u32) -> u32 {
    if toward >= APPROACHES { return NO_SUCH_APPROACH; }
    request(task::Event::INTO_LIMITS, &[done.0, toward, scale, unused, half(low) | half(high) << 16, side, class, kind, width])
}
#[no_mangle]
extern "C" fn xm1_lens_drive_between(done: Callback, distance: i32, low: i32, high: i32, class: u32, unused: u32, scale: u32) -> u32 {
    request(task::Event::SPAN, &[done.0, half(distance) | half(low) << 16, half(high), class, unused, scale])
}
#[no_mangle]
extern "C" fn xm1_lens_drive_aperture(done: Callback, stop: u32, fast: u32, unused: u32, side: u32, class: u32) -> u32 { request(task::Event::APERTURE, &[done.0, stop, fast, unused, side, class]) }
#[no_mangle]
extern "C" fn xm1_lens_stop_waiting() { request(task::Event::STOPS, &[]); }
#[no_mangle]
extern "C" fn xm1_lens_watch_place(watcher: Callback, watched: u32) -> u32 { request(task::Event::WATCH, &[watcher.0, watched]) }
#[no_mangle]
extern "C" fn xm1_lens_ask_for_place(done: Callback, which: u32) { request(task::Event::READ_PLACE, &[done.0, which & 0xff]); }
#[no_mangle]
extern "C" fn xm1_lens_give_picture_zoom(zoom: u32, table: u32, first: u32) -> u32 { request(task::Event::PICTURE_ZOOM, &[zoom, table, first]) }

/// Bit 6 of the lens's status, of unknown meaning.
#[no_mangle]
extern "C" fn xm1_lens_status_6() -> u32 { if Camera.ready() { unsafe { xm1_lens_status_bit() } } else { 0 } }
fn alone<T>(inside: impl FnOnce() -> T) -> T {
    unsafe { xm1_lens_enter_critical() };
    let value = inside();
    unsafe { xm1_lens_leave_critical() };
    value
}
/// Whether the aperture may move now. Yes also marks a movement as under way.
#[no_mangle]
extern "C" fn xm1_lens_claim_aperture() -> u32 { alone(|| u32::from(lens(&mut Camera).claim_aperture())) }
/// Whether the zoom has turned since the last question.
#[no_mangle]
extern "C" fn xm1_lens_take_turned() -> u32 {
    alone(|| {
        let runtime = runtime();
        let turned = runtime.turned.get();
        runtime.turned_from.set(runtime.zoom.get() as i32);
        runtime.turned.set(0);
        turned
    })
}
#[no_mangle]
extern "C" fn xm1_lens_known_zoom() -> u32 { lens(&mut Camera).known_zoom() }
#[no_mangle]
extern "C" fn xm1_lens_aim_zoom() -> u32 { lens(&mut Camera).zoom_of_aim() }
#[no_mangle]
extern "C" fn xm1_lens_last_way() -> u32 { last_way() }
#[no_mangle]
unsafe extern "C" fn xm1_lens_zoom_now(zoom: *mut u32, part: *mut u16) {
    let now = lens(&mut Camera).zoom_now();
    unsafe {
        zoom.write(now.zoom);
        part.write(now.table as u16);
    }
}
/// 0 between the bounds.
#[no_mangle]
extern "C" fn xm1_lens_warmth_side() -> u32 { match runtime().warmth_side.get() { side @ 0..=1 => side, side => u32::from(side == 3) } }
#[repr(C)]
struct KeptPlace { place: Shared<i16>, unused_02: Shared<u16>, zoom: Shared<i32>, aperture: Shared<u32>, approach: Shared<u32> }
#[no_mangle]
unsafe extern "C" fn xm1_lens_give_kept(to: &KeptPlace) {
    let runtime = runtime();
    to.place.set(runtime.kept_place.get());
    to.zoom.set(runtime.kept_zoom.get());
    to.aperture.set(runtime.kept_aperture.get());
    to.approach.set(runtime.kept_approach.get());
}
#[no_mangle]
extern "C" fn xm1_lens_show_place(place: i32, scale: i32, third: u32, warmth: u32, way: u32) { show_place(place, scale, third, warmth, way); }

macro_rules! words { ($($entry:ident $field:ident),+ $(,)?) => { $( #[no_mangle] extern "C" fn $entry() -> u32 { runtime().$field.get() } )+ } }
words! { xm1_lens_warmth warmth, xm1_lens_way_noted way_noted, xm1_lens_together together }
/// The compiler would merge these with the entries they lead to.
macro_rules! doors { ($($entry:literal $body:literal),+ $(,)?) => { $(
    core::arch::global_asm!(concat!(".section .text.xm1_lens_door_", $entry, ",\"ax\",%progbits\n.arm\n.global xm1_lens_door_", $entry, "\n.type xm1_lens_door_", $entry, ",%function\nxm1_lens_door_", $entry, ":\n", $body, "\n"));
)+ } }
doors! {
    "76d9c8" "b xm1_lens_known_zoom", "76d9a8" "b xm1_lens_zoom_group", "76d9b8" "b xm1_lens_zoom", "76d9ec" "b xm1_lens_switch_100", "76da28" "b xm1_lens_zoom_known", "76da38" "b xm1_lens_focus_group", "76da84" "b xm1_lens_place",
    "76dac4" "b xm1_lens_focus_moved_at_all", "76dba4" "b xm1_lens_aperture_group", "76dbb4" "b xm1_lens_aperture_number", "76dbc4" "b xm1_lens_aperture_index",
    "76e790" "b xm1_lens_focus_7241",
    "76f2ec" "mov r0, #0\nbx lr", "76f32c" "bx lr", "76f420" "mov r0, #0\nbx lr", "76ffd4" "uxth r0, r0\nbx lr",
}

#[repr(C)]
struct QueueShape { places: u32, options: u32 }
#[repr(C)]
struct TaskShape { task: u32, name: *const u8, priority: u32, stack: u32, entry: extern "C" fn() -> !, argument: u32, fill: u32 }
const STACK_FILL: u32 = 0xa5f0_a5f0;
#[inline(never)]
fn zero<T>(memory: &'static T) { for word in 0..core::mem::size_of::<T>() / 4 { unsafe { (*(memory as *const T).cast::<Shared<u32>>().add(word)).set(0) }; } }
#[no_mangle]
extern "C" fn xm1_lens_control_create() -> u32 {
    let runtime = runtime();
    zero(runtime);
    zero(Camera.rooms());
    // SAFETY: nobody else has the inbox before the task runs.
    unsafe { (&raw mut xm1_lens_inbox).write_volatile(core::mem::zeroed()) };
    xm1_lens_clear();
    runtime.current.set(task::NONE);
    let mut camera = Camera;
    let mut lens = lens(&mut camera);
    lens.forget_wants();
    lens.forget_kept();
    lens.no_scale();
    runtime.warmth.set(u32::MAX);
    let opened = unsafe { xm1_lens_open_queue(u32::from(TASK), &QueueShape { places: 0x30, options: 0x2c }) } == 0;
    unsafe { xm1_lens_start_task(&TaskShape { task: u32::from(TASK), name: c"lensdc".as_ptr().cast(), priority: 3, stack: 0xc00, entry: xm1_lens_control_task, argument: 0, fill: STACK_FILL }) };
    if opened { 0 } else { NOT_CREATED }
}
extern "C" {
    fn xm1_lens_status_bit() -> u32;
    fn xm1_lens_enter_critical();
    fn xm1_lens_leave_critical();
    fn xm1_lens_open_queue(task: u32, shape: *const QueueShape) -> i32;
    fn xm1_lens_start_task(shape: *const TaskShape) -> i32;
}
