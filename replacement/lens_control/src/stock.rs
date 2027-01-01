use crate::aim::{Goal, Zoomed};
use crate::bookkeeping::ZoomReading;
use crate::drive::{Event, Focus, Lens, Mover, Order, Question, Rate, Services, Stop, Ticks, Travel, RATE_SHIFT};
use crate::memory::{LastDrive, Answers, FIRST_SIDE, Memory, Movement, Movements, REST, Runtime};
use crate::reading::Failed;
use crate::request::{Command, Commands, Number, Pair};
use crate::task::{self, Rooms, TaskServices};
use crate::shared::{Callback, Shared};
use crate::focus_requests::{Teller, Along, FocusRequest, FocusServices, Group, Jobs, LimitsJob, Place};
use crate::start::{Kept, Machines, Moving, Start, StartServices, Wanted};
use core::num::NonZeroU32;
use core::ptr::{read_volatile, write_volatile};

#[path = "doors.rs"]
mod doors;

const TASK: u8 = 0x32;
const LINK_TASK: u8 = 0x62;
const READY: u32 = 2;
/// The task's own message after a start.
const STARTED: u16 = 0x424c;
/// The value the lens watch looks after for a moving aperture.
const APERTURE_VALUE: u32 = 2;
const RELEASED: u32 = 1;
/// Core 0's tick, 10 ms.
const TICK: u32 = 0x400c_0800;
/// The fault path's word for the lens, `switch_off_progress::ARMED` of class `LENS` in `replacement/trace/wire`.
const DEADLINE: u32 = 0x40b2_0fc4;
const ARMED: NonZeroU32 = NonZeroU32::new(1 << 31).unwrap();
const EXPIRED: u32 = 1 << 30;
const DRIVE_TICKS: u32 = 300;
/// Stock's status for a reading that failed.
const FAILED: u32 = 0x86;

#[repr(C)]
struct Message { number: Number, sender: u8, receiver: u8, bytes: u32, payload: *const u8 }
type Sent = extern "C" fn(u32);
type Called = extern "C" fn();

extern "C" {
    static xm1_lens_last_drive: LastDrive;
    static xm1_lens_runtime: Runtime;
    static xm1_lens_answers: Answers;
    static xm1_lens_movements: Movements;
    static xm1_lens_aperture_kind: Shared<u32>;
    fn xm1_lens_mask() -> u32;
    fn xm1_lens_unmask(saved: u32);
    fn xm1_lens_current_task() -> u32;
    fn xm1_lens_send(task: u32, message: *const Message) -> i32;
    fn xm1_lens_notify(task: u32, bits: u32) -> i32;
    fn xm1_lens_forget_events() -> i32;
    fn xm1_lens_wait_events(bits: u32, seen: *mut u32, timeout: u32) -> i32;
    fn xm1_lens_timer_start(ticks: u32, repeats: u32, end: Called, word: *const u8);
    fn xm1_lens_timer_cancel(word: u32);
    fn xm1_lens_phase() -> u32;
    fn xm1_lens_hold_pin(held: u32);
    fn xm1_lens_wait_for_edge(edge: u32, end: Option<Called>);
    fn xm1_lens_watch_value(value: u32, ticks: u32, changes: u32, end: Called) -> i32;
    fn xm1_lens_forget_value(value: u32) -> i32;
    fn xm1_lens_setting(key: u32) -> u32;
    fn xm1_lens_ask_unknown(end: extern "C" fn(u32, *const [u32; 3]));
    fn xm1_lens_ask_zoom(end: extern "C" fn(u32, *const [u32; 2]));
    fn xm1_lens_ask_place(end: extern "C" fn(u32, i32), which: u32, chosen: u32, all: u32);
    fn xm1_lens_ask_aperture(end: extern "C" fn(u32, *const [u32; 2]), which: u32, chosen: u32, all: u32);
    fn xm1_lens_ask_switches(end: extern "C" fn(u32, *const [u32; 3]));
    fn xm1_lens_ask_warmth(end: extern "C" fn(u32));
    fn xm1_lens_wait_at_rest(ticks: u32) -> u32;
    fn xm1_lens_order_class(class: u32) -> u32;
    fn xm1_lens_stop_number(index: u32) -> u32;
    fn xm1_lens_stop_group(index: u32) -> u32;
    fn xm1_lens_stop_index(stop: u32) -> u32;
    fn xm1_lens_zoom_known(zoom: u32) -> u32;
    fn xm1_lens_zoom_has_parts() -> u32;
    fn xm1_lens_focus_context() -> u32;
    fn xm1_lens_travel(kind: u32, half: u32, zoom: u32, part: u32, bias: u32, low: *mut i16, high: *mut i16, warmth: u32, zero: u32, margin: u32, zero_too: u32, context: u32) -> u32;
    fn xm1_lens_warmth_ready() -> u32;
    fn xm1_lens_give_warmth(answer: *mut [u32; 2]);
    fn xm1_lens_forget_warmth() -> u32;
    fn xm1_lens_watch_warmth(end: Called) -> u32;
    fn xm1_lens_watch_zoom(end: u32, slow: u32) -> u32;
    fn xm1_lens_read_zoom(answer: *mut ZoomReading);
    fn xm1_lens_forget_zoom() -> u32;
}

// SAFETY: stock never moves these, and every access goes through `Shared`.
static MEMORY: Memory = unsafe { Memory { last_drive: &xm1_lens_last_drive, runtime: &xm1_lens_runtime, answers: &xm1_lens_answers, movements: &xm1_lens_movements, aperture_kind: &xm1_lens_aperture_kind } };
fn runtime() -> &'static Runtime { MEMORY.runtime }
fn answers() -> &'static Answers { MEMORY.answers }
fn lens(camera: &mut Camera) -> Lens<'_, Camera> { Lens { memory: &MEMORY, services: camera } }

#[inline(never)]
fn answered(status: u32, failed: &Shared<u32>, event: Event) {
    failed.set(u32::from(status != 0));
    unsafe { xm1_lens_notify(u32::from(TASK), event as u32) };
}
fn keep<const COUNT: usize>(kept: [&Shared<u32>; COUNT], answer: *const [u32; COUNT]) { for (kept, word) in kept.into_iter().zip(unsafe { answer.read() }) { kept.set(word); } }
extern "C" fn unknown(status: u32, answer: *const [u32; 3]) { keep(answers().unknown.each_ref(), answer); answered(status, &answers().unknown_failed, Event::Unknown); }
extern "C" fn switches(status: u32, answer: *const [u32; 3]) { keep(answers().switches.each_ref(), answer); answered(status, &answers().switches_failed, Event::Switches); }
extern "C" fn zoom(status: u32, answer: *const [u32; 2]) { keep([&answers().zoom_missing, &answers().zoom], answer); answered(status, &answers().zoom_failed, Event::Zoom); }
extern "C" fn aperture(status: u32, answer: *const [u32; 2]) { keep([&answers().aperture_missing, &answers().aperture], answer); answered(status, &answers().aperture_failed, Event::Aperture); }
extern "C" fn place(status: u32, place: i32) { answers().place.set(place as i16); answered(status, &answers().place_failed, Event::Place); }
extern "C" fn warmth_answered(status: u32) { answered(status, &answers().warmth_failed, Event::Warmth); }
extern "C" fn reported(status: u32) { answered(status, &answers().report_failed, Event::Report); }
extern "C" fn ordered(status: u32) { answered(status, &answers().order_failed, Event::Order); }

extern "C" fn focus_ended() { lens(&mut Camera).ended(Mover::Focus); }
extern "C" fn aperture_ended() { lens(&mut Camera).ended(Mover::Aperture); }
extern "C" fn start_ended() { lens(&mut Camera).ended(Mover::Start); }
extern "C" fn aperture_at_rest() { lens(&mut Camera).aperture_seen_at_rest(); }
extern "C" fn focus_late() { lens(&mut Camera).late(Mover::Focus); }
extern "C" fn aperture_late() { lens(&mut Camera).late(Mover::Aperture); }
extern "C" fn start_late() { lens(&mut Camera).late(Mover::Start); }

#[inline(never)]
fn send(task: u8, number: u16, payload: *const u8, bytes: u32) -> bool {
    let sender = unsafe { xm1_lens_current_task() } as u8;
    // An interrupt has no task of its own.
    let message = Message { number: Number(number), sender: if sender == 0 { u8::MAX } else { sender }, receiver: task, bytes, payload };
    unsafe { xm1_lens_send(u32::from(task), &message) == 0 }
}
#[inline(never)]
fn command(number: u16, commands: &Commands, end: Sent) {
    if !send(LINK_TASK, number, (commands as *const Commands).cast(), core::mem::size_of::<Commands>() as u32) { end(1); }
}
fn one(number: u16, word: Command, end: Sent) { command(number, &Commands::new(Callback(end as usize as u32), [word]), end); }

struct Camera;
impl Services for Camera {
    type Locked = u32;
    fn lock(&mut self) -> u32 { unsafe { xm1_lens_mask() } }
    fn unlock(&mut self, locked: u32) { unsafe { xm1_lens_unmask(locked) } }
    fn ready(&mut self) -> bool { unsafe { xm1_lens_phase() == READY } }
    fn forget_events(&mut self) { unsafe { xm1_lens_forget_events() }; }
    fn tell_pin_free(&mut self) { unsafe { xm1_lens_notify(u32::from(TASK), Event::Pin as u32) }; }
    fn wait(&mut self, event: Event, ticks: Ticks) -> bool {
        let mut seen = 0;
        unsafe { xm1_lens_wait_events(event as u32, &mut seen, ticks.0) == 0 }
    }
    fn order(&mut self, order: Order) {
        let caller = Callback(ordered as Sent as usize as u32);
        match order {
            Order::Report(report) => one(0x722b, Command::new(0xa0, Pair { first: 1, second: report as u8 }.switch_and_count()), reported),
            Order::Focus(drive) => {
                let mut version = 0;
                unsafe { xm1_lens_program_version(&mut version) };
                command(0x721d, &drive.commands(caller, version), ordered);
            }
            Order::Rate(rate) => one(0x721e, Command::new(0x54, rate.wire()), ordered),
            Order::Aperture(aperture) => command(0x7222, &aperture.commands(caller), ordered),
            Order::Start(argument) => one(0x7218, Command::new(0x40, Pair { first: argument, second: 0 }.first_low()), ordered),
            Order::Hold => one(0x721f, Command::plain(0x58), ordered),
        }
    }
    fn ask(&mut self, question: Question) {
        unsafe {
            match question {
                Question::Unknown => xm1_lens_ask_unknown(unknown),
                Question::Zoom => xm1_lens_ask_zoom(zoom),
                Question::Place(which) => xm1_lens_ask_place(place, which.wrapping_sub(u32::from(which != 0)) & 0xff, u32::from(which != 0), u32::from(which == 0)),
                Question::Aperture => xm1_lens_ask_aperture(aperture, 0, 0, 1),
                Question::Switches => xm1_lens_ask_switches(switches),
                Question::Warmth => xm1_lens_ask_warmth(warmth_answered),
            }
        }
    }
    fn call(&mut self, callback: Callback) {
        // SAFETY: an asker gives the address of a function that takes this word or none.
        let callback: extern "C" fn(u32) = unsafe { core::mem::transmute(callback.0) };
        callback(0);
    }
    fn report_start(&mut self) { xm1_lens_report_start(); }
    fn free_pin(&mut self) { unsafe { xm1_lens_hold_pin(0) }; }
    fn await_release(&mut self, mover: Option<Mover>) {
        let end = mover.map(|mover| -> Called { match mover { Mover::Focus => focus_ended, Mover::Aperture => aperture_ended, Mover::Start => start_ended } });
        unsafe { xm1_lens_wait_for_edge(RELEASED, end) };
    }
    fn poll_aperture(&mut self, polled: bool) {
        if polled { unsafe { xm1_lens_watch_value(APERTURE_VALUE, 10, 1, aperture_at_rest) }; } else { unsafe { xm1_lens_forget_value(APERTURE_VALUE) }; }
    }
    fn start_timer(&mut self, mover: Mover, ticks: Ticks, movement: &Movement) {
        let late: Called = match mover { Mover::Focus => focus_late, Mover::Aperture => aperture_late, Mover::Start => start_late };
        unsafe { xm1_lens_timer_start(ticks.0, 0, late, movement.timer.address()) };
    }
    fn cancel_timer(&mut self, timer: u32) { unsafe { xm1_lens_timer_cancel(timer) }; }
    fn tick(&mut self) -> u32 { unsafe { read_volatile(TICK as *const u32) } }
    fn due(&mut self) -> NonZeroU32 {
        ARMED | self.tick().wrapping_add(DRIVE_TICKS) & (EXPIRED - 1)
    }
    fn arm(&mut self, due: Option<NonZeroU32>) { if !self.expired() { unsafe { write_volatile(DEADLINE as *mut u32, due.map_or(0, NonZeroU32::get)) }; } }
    fn expired(&mut self) -> bool { unsafe { read_volatile(DEADLINE as *const u32) & EXPIRED != 0 } }
    fn travel(&mut self) -> Option<Travel> {
        let (context, zoom, warmth) = unsafe { (xm1_lens_focus_context(), lens(&mut Camera).known_zoom(), runtime().warmth.get()) };
        let mut ends = [0; 4];
        let [low, high, other_low, other_high] = &mut ends;
        unsafe {
            xm1_lens_travel(0, 0, zoom, 0, 0, low, high, warmth, 0, 1, 0, context);
            xm1_lens_travel(0, 1, zoom, 0, 0, other_low, other_high, warmth, 0, 1, 0, context);
        }
        Travel::between(ends)
    }
    fn setting(&mut self, key: u32) -> u8 { unsafe { xm1_lens_setting(key) as u8 } }
    fn class(&mut self, class: u32) -> u8 { unsafe { xm1_lens_order_class(class) as u8 } }
    fn stop(&mut self, index: u32) -> u32 { unsafe { xm1_lens_stop_number(index) } }
    fn stop_group(&mut self, index: u32) -> u32 { unsafe { xm1_lens_stop_group(index) } }
    fn stop_index(&mut self, stop: u32) -> u32 { unsafe { xm1_lens_stop_index(stop) } }
    fn zoom_known(&mut self, zoom: u32) -> bool { unsafe { xm1_lens_zoom_known(zoom) != 0 } }
}
extern "C" { fn xm1_lens_program_version(version: *mut u16) -> u32; }

fn status(result: Result<(), Failed>) -> u32 { if result.is_ok() { 0 } else { FAILED } }

/// Drives.
#[no_mangle]
extern "C" fn xm1_lens_focus_by(done: Callback, distance: i32, approach: u32, _: u32, side: u32, class: u32, last: u32) -> u32 {
    lens(&mut Camera).focus(&Focus { distance: distance as i16, rate: Rate::NONE, approach, side, class, last: last == 1 }, done);
    0
}
#[no_mangle]
extern "C" fn xm1_lens_focus_at_rate(done: Callback, distance: i32, approach: u32, rate: u32, _: u32, side: u32, class: u32, last: u32) -> u32 {
    lens(&mut Camera).focus(&Focus { distance: distance as i16, rate: scaled(rate), approach, side, class, last: last == 1 }, done);
    0
}
fn scaled(rate: u32) -> Rate { Rate::scaled(rate, Camera.setting(RATE_SHIFT)) }
#[no_mangle]
extern "C" fn xm1_lens_change_rate(rate: u32) -> u32 { lens(&mut Camera).change_rate(scaled(rate)); 0 }
#[no_mangle]
extern "C" fn xm1_lens_aperture_to(done: Callback, index: u32, fast: u32, _: u32, side: u32, kind: u32) -> u32 {
    lens(&mut Camera).aperture(&Stop { index, fast: fast == 1, side, kind }, done);
    0
}
#[no_mangle]
extern "C" fn xm1_lens_stop_reached(index: u32, fast: u32, side: u32) -> u32 { u32::from(lens(&mut Camera).stop_reached(&Stop { index, fast: fast == 1, side, kind: 0 })) }
/// Two drives by request `0x7241` and `0x7242`, which the camera never sends.
#[no_mangle]
extern "C" fn xm1_lens_focus_7241(done: Callback) -> u32 { if let Some(done) = done.given() { Camera.call(done); } 0 }
core::arch::global_asm!(".section .text.xm1_lens_focus_7242,\"ax\",%progbits\n.arm\n.global xm1_lens_focus_7242\n.type xm1_lens_focus_7242,%function\nxm1_lens_focus_7242:\nb xm1_lens_focus_7241\n");
#[no_mangle]
extern "C" fn xm1_lens_report_start() { send(TASK, STARTED, core::ptr::null(), 0); }
#[no_mangle]
extern "C" fn xm1_lens_begin(argument: u32) { lens(&mut Camera).start(argument as u8); }
#[no_mangle]
#[inline(never)]
extern "C" fn xm1_lens_hold() -> u32 { lens(&mut Camera).hold(); 0 }
#[no_mangle]
extern "C" fn xm1_lens_hold_again() { xm1_lens_hold(); }

/// Readings.
#[no_mangle]
extern "C" fn xm1_lens_read_unknown() -> u32 { lens(&mut Camera).read_unknown(); 0 }
#[no_mangle]
extern "C" fn xm1_lens_read_place(which: u32) -> u32 { status(lens(&mut Camera).read_place(which)) }
#[no_mangle]
extern "C" fn xm1_lens_began() { began(); }
#[inline(never)]
fn began() { lens(&mut Camera).began(); }
#[no_mangle]
extern "C" fn xm1_lens_focus_settled() { lens(&mut Camera).focus_settled(); }
#[no_mangle]
extern "C" fn xm1_lens_focus_moved(read_unknown: u32, direction: i32, mode: u32) { lens(&mut Camera).focus_moved(read_unknown != 0, direction, mode); }
#[no_mangle]
extern "C" fn xm1_lens_aperture_settled() { lens(&mut Camera).aperture_settled(); }
fn warmth() -> u32 {
    let mut answer = [1, 0];
    if unsafe { xm1_lens_warmth_ready() } == 0 { unsafe { xm1_lens_give_warmth(&mut answer) }; }
    if answer[0] == 0 { answer[1] & 0xff } else { u32::MAX }
}
extern "C" fn warmth_changed() { lens(&mut Camera).note_warmth(warmth(), false); }
#[inline(never)]
fn watch_warmth() -> u32 {
    let ready = Camera.ready();
    unsafe { xm1_lens_forget_warmth() };
    if ready { lens(&mut Camera).ask_warmth(); }
    lens(&mut Camera).note_warmth(if ready { warmth() } else { u32::MAX }, true);
    unsafe { xm1_lens_watch_warmth(warmth_changed) }
}
extern "C" fn zoom_watched(reading: *const ZoomReading) { if let Some(reading) = unsafe { reading.as_ref() } { lens(&mut Camera).zoom_changed(*reading); } }
#[no_mangle]
extern "C" fn xm1_lens_begin_warmth() -> u32 { watch_warmth() }
#[no_mangle]
extern "C" fn xm1_lens_end_warmth() { lens(&mut Camera).forget_warmth(); }
#[no_mangle]
extern "C" fn xm1_lens_begin_zoom(end: u32, slow: u32) -> u32 { unsafe { xm1_lens_watch_zoom(end, slow) } }
#[no_mangle]
extern "C" fn xm1_lens_end_zoom() -> u32 { unsafe { xm1_lens_forget_zoom() } }
#[no_mangle]
extern "C" fn xm1_lens_wait_for_rest() -> u32 { wait_for_rest() }
fn wait_for_rest() -> u32 {
    Camera.forget_events();
    let answer = unsafe { xm1_lens_wait_at_rest(0x10) };
    Camera.forget_events();
    answer
}

#[repr(C)]
struct Slept { valid: u32, unused: [u32; 2], place: i16, zoom: i32, unused_14: u32, approach: u32 }
#[allow(clippy::too_many_arguments)]
mod places {
    extern "C" {
        pub(super) fn xm1_lens_no_distance(wanted: u32) -> u32;
        pub(super) fn xm1_lens_distance(wanted: u32) -> u32;
        pub(super) fn xm1_lens_has_distance(wanted: u32) -> u32;
        pub(super) fn xm1_lens_distance_width(wanted: u32) -> u32;
        pub(super) fn xm1_lens_distance_kind(wanted: u32) -> u32;
        pub(super) fn xm1_lens_place_for_scale(scale: i32, place: i32, switch: u32, warmth: u32) -> i32;
        pub(super) fn xm1_lens_scale_place(scale: u32, zoom: i32, zero: u32, warmth: u32, one: u32) -> i32;
        pub(super) fn xm1_lens_far_place(zoom: i32, zero: u32, distance: u32, zero_too: u32, warmth: u32, last: u32) -> i32;
        pub(super) fn xm1_lens_place_at_zoom(from: i32, from_table: u32, to: i32, to_table: u32, place: i32, zero_1: u32, zero_2: u32, zero_3: u32, zero_4: u32, one: u32, way: u32, distance: u32, zero: u32, has_distance: u32, width: u32, warmth: u32, kind: u32, state: *mut u8) -> i32;
        pub(super) fn xm1_lens_good_places(scale: i32, way: u32, width: u32, distance: u32, has_distance: u32, low: *mut i16, high: *mut i16, one: u32, zero: u32, warmth: u32, kind: u32, zero_too: u32);
        pub(super) fn xm1_lens_way_in_limits(scale: u32, width: u32, way: u32, place: i32, last_way: u32, toward: u32, warmth: u32, approach: *mut u32) -> i32;
        pub(super) fn xm1_lens_range(kind: u32, end: u32, zoom: i32, way: u32, low: *mut i16, high: *mut i16, warmth: u32, zero_1: u32, zero_2: u32, zero_3: u32);
    }
}
impl StartServices for Camera {
    fn forget_state(&mut self) { forget_state(); }
    fn wait_for_rest(&mut self) -> bool { wait_for_rest() == 1 }
    fn machines(&self) -> &'static Machines { unsafe { &xm1_lens_machines } }
    fn unknown(&mut self) -> bool { group(runtime(), 0, &runtime().zoom_moves) == 2 || group(runtime(), 1, &runtime().focus_moves) == 2 }
    fn place_from_sleep(&mut self) -> Option<Kept> { let slept = unsafe { core::ptr::read_volatile(&raw const xm1_lens_slept) }; (slept.valid == 1).then_some(Kept { place: slept.place, approach: slept.approach, zoom: slept.zoom }) }
    fn same_lens(&mut self) -> bool { unsafe { xm1_lens_same_lens((&raw const xm1_lens_kept_lens).cast()) != 0 } }
    fn place_for_scale(&mut self, scale: i32, warmth: u32) -> i16 { unsafe { places::xm1_lens_place_for_scale(scale, i32::from(runtime().place.get()), last_way(), warmth) as i16 } }
    fn wanted_place(&mut self, wanted: Wanted, warmth: u32) -> i16 {
        let (mut low, mut high) = (0, 0);
        let place = unsafe {
            places::xm1_lens_range(2, distance(wanted), wanted_zoom(), way(), &mut low, &mut high, warmth, 0, 0, 0);
            places::xm1_lens_scale_place(xm1_lens_picture_scale(), wanted_zoom(), 0, warmth, 1)
        };
        (place.min(i32::from(high)) as i16).max(low)
    }
    fn far_place(&mut self, wanted: Wanted, warmth: u32) -> i16 { unsafe { places::xm1_lens_far_place(wanted_zoom(), 0, distance(wanted), 0, warmth, 0) as i16 } }
    fn has_distance(&mut self, wanted: Wanted) -> bool { unsafe { places::xm1_lens_has_distance(wanted.0) != 0 } }
    fn place_now(&mut self, kept: Kept, wanted: Wanted, warmth: u32) -> i16 {
        let zoom = wanted_zoom();
        let way = match zoom.cmp(&kept.zoom) { core::cmp::Ordering::Equal => 0, core::cmp::Ordering::Greater => 1, core::cmp::Ordering::Less => 2 };
        let mut place = i32::from(kept.place);
        unsafe {
            if way != 0 {
                let width = if places::xm1_lens_no_distance(wanted.0) != 0 { 0 } else { places::xm1_lens_distance_width(wanted.0) };
                place = places::xm1_lens_place_at_zoom(kept.zoom, Zoomed::word(kept.zoom as u32, 0), zoom, Zoomed::word(zoom as u32, 0), place, 0, 0, 0, 0, 1, way, places::xm1_lens_distance(wanted.0), 0,
                    places::xm1_lens_has_distance(wanted.0), width, warmth, places::xm1_lens_distance_kind(wanted.0), wants());
            }
        }
        let (low, high) = (range(0, zoom, way, warmth).0, range(2, zoom, way, warmth).1);
        (place as i16).max(low).min(high)
    }
    fn is_last(&mut self) -> bool { matches!(runtime().warmth_side.get(), 1 | 3) }
}
/// The lowest place on the one side, 0, and the highest on the other, 2.
#[inline(never)]
fn range(end: u32, zoom: i32, way: u32, warmth: u32) -> (i16, i16) {
    let (mut low, mut high) = (0, 0);
    unsafe { places::xm1_lens_range(0, end, zoom, way, &mut low, &mut high, warmth, 0, 0, 0) };
    (low, high)
}
fn wants() -> *mut u8 { (&raw const runtime().wants).cast_mut().cast() }
fn last_way() -> u32 { lens(&mut Camera).last_way() }
fn wanted_zoom() -> i32 { runtime().zoom_read.get() as i32 }
fn distance(wanted: Wanted) -> u32 { unsafe { if places::xm1_lens_no_distance(wanted.0) != 0 { 0 } else { places::xm1_lens_distance(wanted.0) } } }
extern "C" {
    static xm1_lens_machines: Machines;
    static xm1_lens_slept: Slept;
    static xm1_lens_kept_lens: [Shared<u16>; 9];
    static xm1_lens_told: Shared<u16>;
    fn xm1_lens_taken(group: u32) -> u32;
    fn xm1_lens_free(group: u32) -> u32;
    fn xm1_lens_busy(event: u32) -> u32;
    fn xm1_lens_idle(event: u32) -> u32;
    fn xm1_lens_keep_lens(lens: *mut u8);
    fn xm1_lens_same_lens(lens: *const u8) -> u32;
}
#[no_mangle]
extern "C" fn xm1_lens_start_new(event: task::Event, wanted: Wanted) -> u32 { lens(&mut Camera).hear_start(Start::New, event, wanted) as u32 }
#[no_mangle]
extern "C" fn xm1_lens_start_again(event: task::Event, wanted: Wanted) -> u32 { lens(&mut Camera).hear_start(Start::Again, event, wanted) as u32 }

extern "C" {
    static xm1_lens_jobs: Jobs;
    static xm1_lens_along: Along;
    fn xm1_lens_goes_alone(row: u32) -> *const [u32; 8];
    fn xm1_lens_tell_zoom(zoom: u32);
    fn xm1_lens_picture_place(place: i32, scale: i32, third: u32, warmth: u32, way: u32) -> u32;
    fn xm1_lens_picture_takes(place: u32);
    fn xm1_lens_picture_scale() -> u32;
    fn xm1_lens_zoom_first(wanted: Wanted) -> u32;
    fn xm1_lens_zoom_places() -> i32;
    fn xm1_lens_with_play(distance: i32, last: u32, toward: u32) -> i32;
    fn xm1_lens_rate_for(distance: i32, class: u32, last: u32) -> u32;
}
/// Any of these bits asks for where the focus was sent in the picture's data.
const PICTURE_NOTES: (u32, u8) = (0x88ef, 0xe);
/// The direction of the last movement as the tables of places have it.
fn way() -> u32 { match runtime().switch_100.get() { 1 => 2, 2 => 1, _ => 0 } }
impl FocusServices for Camera {
    fn jobs(&self) -> &'static Jobs { unsafe { &xm1_lens_jobs } }
    fn along(&self) -> &'static Along { unsafe { &xm1_lens_along } }
    fn zoom(&self) -> Group { Group::of(group(runtime(), 0, &runtime().zoom_moves)) }
    fn focus(&self) -> Group { Group::of(group(runtime(), 1, &runtime().focus_moves)) }
    fn aperture(&self) -> Group { Group::of(group(runtime(), 2, &runtime().aperture_moves)) }
    fn zoom_moved(&self) -> bool { moved(&runtime().zoom_moves, &runtime().zoom_side) != 0 }
    fn focus_moved(&self) -> bool { moved(&runtime().focus_moves, &runtime().focus_side) != 0 }
    fn aperture_moved(&self) -> bool { moved(&runtime().aperture_moves, &runtime().aperture_side) != 0 }
    fn rooms(&self) -> &'static Rooms { unsafe { &xm1_lens_rooms } }
    fn told(&self) -> &'static Shared<u16> { unsafe { &xm1_lens_told } }
    fn teller(&self, teller: Teller) -> Callback {
        let told: Called = match teller { Teller::Moved => tellers::moved, Teller::AtRate => tellers::at_rate, Teller::ToLimit => tellers::to_limit, Teller::InSpan => tellers::in_span, Teller::ToScale => tellers::to_scale, Teller::Combined => tellers::combined, Teller::Aperture => tellers::aperture };
        Callback(told as usize as u32)
    }
    fn goes_alone(&mut self, row: u32, column: usize) -> bool {
        const YES: u32 = 0;
        // SAFETY: stock gives a row of eight words for any number.
        unsafe { *(*xm1_lens_goes_alone(row)).get_unchecked(column & 7) == YES }
    }
    fn tell_taken(&mut self, moving: Moving, taken: bool) { unsafe { if taken { xm1_lens_taken(moving as u32) } else { xm1_lens_free(moving as u32) } }; }
    fn tell_busy(&mut self, moving: Moving, busy: bool) {
        let event = match moving { Moving::Start => 1, Moving::Focus => 0, Moving::Aperture => 2 };
        unsafe { if busy { xm1_lens_busy(event) } else { xm1_lens_idle(event) } };
    }
    fn version(&mut self) -> Option<u16> {
        let mut version = 0;
        (unsafe { xm1_lens_program_version(&mut version) } != 0).then_some(version)
    }
    fn keep_lens(&mut self) { unsafe { xm1_lens_keep_lens((&raw const xm1_lens_kept_lens).cast_mut().cast()) }; }
    fn forget_lens(&mut self) { for word in unsafe { &xm1_lens_kept_lens } { word.set(0); } }
    fn answer(&mut self, callback: Callback, words: [u32; 4]) {
        let [first, second, third, fourth] = words;
        // SAFETY: the asker gave the function with its request.
        unsafe { core::mem::transmute::<usize, extern "C" fn(u32, u32, u32, u32)>(callback.0 as usize)(first, second, third, fourth) };
    }
    fn place_of_scale(&mut self, scale: i32, wanted: Wanted, warmth: u32) -> i16 { unsafe { places::xm1_lens_far_place(scale, 0, distance(wanted), 0, warmth, 1) as i16 } }
    fn place_at_zoom(&mut self, from: Zoomed, to: Zoomed, place: i16, wanted: Wanted) -> i16 {
        let runtime = runtime();
        let [first, third, second, fourth] = runtime.zoom_ends.each_ref().map(|end| i32::from(end.get()) as u32);
        let [one, way] = runtime.zoom_words.each_ref().map(Shared::get);
        unsafe {
            places::xm1_lens_place_at_zoom(from.zoom as i32, from.table, to.zoom as i32, to.table, i32::from(place), first, second, third, fourth, one, way, places::xm1_lens_distance(wanted.0), 0,
                places::xm1_lens_has_distance(wanted.0), places::xm1_lens_distance_width(wanted.0), runtime.warmth.get(), places::xm1_lens_distance_kind(wanted.0), wants()) as i16
        }
    }
    fn read_zoom(&mut self) -> ZoomReading {
        let mut reading = ZoomReading::NONE;
        unsafe { xm1_lens_read_zoom(&mut reading) };
        reading
    }
    fn zoom_has_parts(&mut self) -> bool { unsafe { xm1_lens_zoom_has_parts() != 0 } }
    fn watch_zoom(&mut self, slow: u32) { unsafe { xm1_lens_watch_zoom(zoom_watched as extern "C" fn(*const ZoomReading) as usize as u32, slow) }; }
    fn forget_zoom(&mut self) { unsafe { xm1_lens_forget_zoom() }; }
    fn watch_warmth(&mut self) { watch_warmth(); }
    fn forget_warmth(&mut self) { unsafe { xm1_lens_forget_warmth() }; }
    fn tell_zoom(&mut self, zoom: u32) { unsafe { xm1_lens_tell_zoom(zoom) }; }
    fn show_place(&mut self, place: i16, scale: i32, warmth: u32, way: u32) { show_place(i32::from(place), scale, 0, warmth, way); }
    fn zoom_first(&mut self, wanted: Wanted) -> bool { unsafe { xm1_lens_zoom_first(wanted) != 0 } }
    fn zoom_places(&mut self) -> i32 { unsafe { xm1_lens_zoom_places() } }
    fn with_play(&mut self, distance: i16, toward: u32) -> i16 {
        let last = last_way();
        if last == toward { distance } else { unsafe { xm1_lens_with_play(i32::from(distance), last, toward) as i16 } }
    }
    fn rate_for(&mut self, distance: i16, class: u32, last: bool) -> u32 { unsafe { xm1_lens_rate_for(i32::from(distance), class, u32::from(last)) } }
    fn picture_notes_aim(&mut self) -> bool { self.setting(PICTURE_NOTES.0) & PICTURE_NOTES.1 != 0 }
    fn good_places(&mut self, scale: i32, wanted: Wanted) -> (i16, i16) {
        let (mut low, mut high) = (0, 0);
        unsafe {
            places::xm1_lens_good_places(scale, way(), places::xm1_lens_distance_width(wanted.0), distance(wanted), places::xm1_lens_has_distance(wanted.0), &mut low, &mut high, 1, 0, runtime().warmth.get(), places::xm1_lens_distance_kind(wanted.0), 0);
        }
        (low, high)
    }
    fn way_in_limits(&mut self, job: &LimitsJob, toward: u32) -> (i16, u32) {
        let mut approach = 0;
        let distance = unsafe { places::xm1_lens_way_in_limits(job.scale.get(), job.width.get(), way(), i32::from(runtime().place.get()), last_way(), toward.min(2), runtime().warmth.get(), &mut approach) };
        (distance as i16, approach)
    }
}
#[repr(C)]
struct Inbox { unused: u32, header: Header, payload: [u32; 9] }
#[repr(C)]
struct Header { number: u16, sender: u8, receiver: u8, bytes: u32, payload: *const u32 }
const FOREVER: u32 = u32::MAX;
extern "C" {
    static mut xm1_lens_inbox: Inbox;
    static xm1_lens_rooms: Rooms;
    fn xm1_lens_receive(task: u32, header: *mut Header, ticks: u32) -> u32;
}
impl TaskServices for Camera {
    fn receive(&mut self) -> task::Event {
        let inbox = &raw mut xm1_lens_inbox;
        // SAFETY: the inbox belongs to this task.
        unsafe {
            loop {
                (&raw mut (*inbox).header.payload).write_volatile((&raw const (*inbox).payload).cast());
                if xm1_lens_receive(u32::from(TASK), &raw mut (*inbox).header, FOREVER) == 0 { return task::Event(u32::from((&raw const (*inbox).header.number).read_volatile()).wrapping_sub(u32::from(task::MESSAGES))); }
            }
        }
    }
    fn take_payload(&mut self, room: &[Shared<u32>; 9]) {
        // SAFETY: the queue has filled the header, whose payload is a whole number of words or shorter than its last one.
        unsafe {
            let header = (&raw const xm1_lens_inbox.header).read_volatile();
            for (at, word) in room.iter().enumerate().take((header.bytes as usize).div_ceil(4)) { word.set(header.payload.add(at).read_volatile()); }
        }
    }
    fn message_asker(&mut self) -> Callback { Callback(unsafe { (&raw const xm1_lens_inbox.payload).cast::<u32>().read_volatile() }) }
    fn tell_place(&mut self, watcher: Callback, place: i16) { self.answer(watcher, [i32::from(place) as u32, last_way(), 0, 0]); }
    fn tell_read(&mut self, done: Callback, failed: bool, place: i16) { self.answer(done, [u32::from(failed), i32::from(place) as u32, 0, 0]); }
    fn distance_kind(&mut self, wanted: Wanted) -> u32 { unsafe { places::xm1_lens_distance(wanted.0) } }
    fn tell_unknown(&mut self, watcher: Callback, unknown: u32) { self.answer(watcher, [unknown, 0, 0, 0]); }
}
#[inline(never)]
fn show_place(place: i32, scale: i32, third: u32, warmth: u32, way: u32) { if Camera.zoom_known(scale as u32) { unsafe { xm1_lens_picture_takes(xm1_lens_picture_place(place, scale, third, warmth, way)) }; } }

/// For the comparison with stock.
#[no_mangle]
extern "C" fn xm1_lens_aim_at(number: u32, wanted: Wanted) { if let Some(goal) = Goal::of(number) { lens(&mut Camera).aim(goal, wanted); } }
/// Each tells the task that a movement is over.
mod tellers {
    use super::{send, Teller, TASK};
    static DONE: u32 = 0;
    #[inline(never)]
    fn tell(teller: Teller) { send(TASK, teller as u16, (&raw const DONE).cast(), 4); }
    pub(super) extern "C" fn moved() { tell(Teller::Moved); }
    pub(super) extern "C" fn at_rate() { tell(Teller::AtRate); }
    pub(super) extern "C" fn to_limit() { tell(Teller::ToLimit); }
    pub(super) extern "C" fn in_span() { tell(Teller::InSpan); }
    pub(super) extern "C" fn to_scale() { tell(Teller::ToScale); }
    pub(super) extern "C" fn combined() { tell(Teller::Combined); }
    pub(super) extern "C" fn aperture() { send(TASK, Teller::Aperture as u16, core::ptr::null(), 0); }
}
/// The task.
#[no_mangle]
extern "C" fn xm1_lens_control_task() -> ! { lens(&mut Camera).run() }

/// One event for the machines, as the comparison with stock gives them.
#[no_mangle]
extern "C" fn xm1_lens_whole(event: task::Event, wanted: Wanted) -> u32 { lens(&mut Camera).whole_event(event, wanted) as u32 }
#[inline(never)]
fn ask(request: FocusRequest, event: task::Event) -> u32 { lens(&mut Camera).ask(request, event) as u32 }
macro_rules! machines { ($($entry:ident $wanted:ident $request:expr),+ $(,)?) => { $(
    #[no_mangle]
    extern "C" fn $entry(event: task::Event, $wanted: Wanted) -> u32 { ask($request, event) }
)+ } }
machines! {
    xm1_lens_by_distance _wanted FocusRequest::Distance,
    xm1_lens_at_rate _wanted FocusRequest::Rate,
    xm1_lens_into_limits _wanted FocusRequest::Limits,
    xm1_lens_to_scale _wanted FocusRequest::Scale,
    xm1_lens_to_first wanted FocusRequest::Wanted(Place::First, wanted),
    xm1_lens_to_second wanted FocusRequest::Wanted(Place::Second, wanted),
    xm1_lens_to_third wanted FocusRequest::Wanted(Place::Third, wanted),
    xm1_lens_combined wanted FocusRequest::Combined(wanted),
    xm1_lens_span _wanted FocusRequest::Span,
}
#[no_mangle]
extern "C" fn xm1_lens_along_event(event: task::Event) -> u32 { lens(&mut Camera).along(event) as u32 }
#[no_mangle]
extern "C" fn xm1_lens_forget_along() { unsafe { xm1_lens_along.clear() }; }

#[inline(never)]
fn clear_state() {
    lens(&mut Camera).forget_movements();
    let runtime = runtime();
    let words = [&runtime.aperture, &runtime.zoom_moves, &runtime.focus_moves, &runtime.aperture_moves, &runtime.zoom_side, &runtime.focus_side, &runtime.aperture_side, &runtime.switch_100, &runtime.switch_108];
    for word in words.into_iter().chain(&runtime.unknown) { word.set(0); }
    runtime.place.set(0);
    runtime.switch_104.set(2);
}
#[no_mangle]
extern "C" fn xm1_lens_forget_state() { forget_state(); }
fn forget_state() {
    clear_state();
    runtime().zoom.set(0);
    runtime().zoom_table.set(0);
}
#[no_mangle]
extern "C" fn xm1_lens_clear() {
    clear_state();
    let bytes = [((answers() as *const Answers).cast::<Shared<u8>>(), core::mem::size_of::<Answers>()), ((MEMORY.movements as *const Movements).cast(), core::mem::size_of::<Movements>())];
    // SAFETY: both structures are made of `Shared` values that may be 0.
    for (memory, count) in bytes { for at in 0..count { unsafe { (*memory.add(at)).set(0) }; } }
}

/// What stock asks of the state: entry and value.
macro_rules! values { ($($entry:ident $value:expr),+ $(,)?) => { $(
    #[no_mangle]
    extern "C" fn $entry() -> u32 { let value: fn(&Runtime) -> u32 = $value; value(runtime()) }
)+ } }
/// 2 without a value from the lens, else whether the group moves.
fn group(runtime: &Runtime, unknown: usize, moves: &Shared<u32>) -> u32 { if runtime.unknown.get(unknown).is_some_and(|unknown| unknown.get() == 1) { 2 } else { u32::from(moves.get() == FIRST_SIDE) } }
#[inline(never)]
fn moved(moves: &Shared<u32>, side: &Shared<u32>) -> u32 { u32::from(moves.get() == 1 || side.get() != REST) }
values! {
    xm1_lens_switch_100 |runtime| runtime.switch_100.get(),
    xm1_lens_switch_104 |runtime| runtime.switch_104.get(),
    xm1_lens_zoom |runtime| runtime.zoom.get(),
    xm1_lens_place |runtime| i32::from(runtime.place.get()) as u32,
    xm1_lens_aperture_index |runtime| runtime.aperture.get(),
    xm1_lens_aperture_number |runtime| Camera.stop(runtime.aperture.get()),
    xm1_lens_aperture_moves |runtime| runtime.aperture_moves.get(),
    xm1_lens_focus_group |runtime| group(runtime, 1, &runtime.focus_moves),
    xm1_lens_aperture_group |runtime| group(runtime, 2, &runtime.aperture_moves),
    xm1_lens_zoom_group |runtime| group(runtime, 0, &runtime.zoom_moves),
    xm1_lens_focus_moved_at_all |runtime| moved(&runtime.focus_moves, &runtime.focus_side),
    xm1_lens_aperture_moved_at_all |runtime| moved(&runtime.aperture_moves, &runtime.aperture_side),
    xm1_lens_zoom_moved_at_all |runtime| moved(&runtime.zoom_moves, &runtime.zoom_side),
    xm1_lens_absent |_| u32::from(!Camera.ready()),
    xm1_lens_always |_| 1,
}
/// Entries without a body in stock. The compiler would make one function of those that are alike.
macro_rules! empty { ($($entry:literal $first:literal),+ $(,)?) => { $(
    core::arch::global_asm!(concat!(".section .text.xm1_lens_", $entry, ",\"ax\",%progbits\n.arm\n.global xm1_lens_", $entry, "\n.type xm1_lens_", $entry, ",%function\nxm1_lens_", $entry, ":\n", $first, "\nbx lr\n"));
)+ } }
empty! {
    "same_76a1d8" "", "same_76a244" "", "same_76a2c8" "", "same_76a5fc" "",
    "nothing_76a20c" "mov r0, #0", "nothing_76a258" "mov r0, #0", "nothing_76a2f8" "mov r0, #0", "nothing_76a310" "mov r0, #0",
}

extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
