//! Port and timer registers, retained services, and the C entries behind stock's.
#![allow(unsafe_code)]
use crate::driver::{Board, Callback, Driver, Request, Shared, State, Status};
use crate::table::{Byte, Channel, Code, Half, Item, PadIndex, Pin, Query, Row, Rows, Slot, Word, SLOTS};
use crate::telemetry::Telemetry;
use core::ptr::read_volatile;

const PORTS: u32 = 0xfff8_9000;
const PORT_INPUT: u32 = 0x14;
const PORTS_AT_RESET: u32 = 0x400a_0000;
/// The 10 ms tick's timer counts down from its reload value at 3 MHz.
const TICK_RELOAD: u32 = 0xfff9_1000;
const TICK_COUNTER: u32 = 0xfff9_1004;
const COUNTS_PER_TICK: u32 = 30_000;
const POWER_FIELD: u32 = 5;
const DIAL_TIMER: u32 = 1;
const DIAL_SCAN_MS: u32 = 2;
const EARLY_POSTS: usize = 64;

/// Stock's description of an interrupt pad.
#[repr(C)]
struct Pad { interrupt: u32, priority: u32, trigger: u32 }
type Handler = extern "C" fn();

/// The codes the early start posted, each in a 76-byte message.
#[repr(C)]
struct EarlyPosts { messages: [[Word; 19]; EARLY_POSTS], count: Word }

extern "C" {
    static xm1_input_rows: Rows;
    static xm1_input_remote: Row;
    static xm1_input_slots: [Slot; SLOTS];
    static xm1_input_voltages: [Half; 12];
    static xm1_input_power_word: Word;
    static xm1_input_power_countdown: Word;
    static xm1_input_scan_timer: Word;
    static xm1_input_start_callback: Word;
    static xm1_input_supply_sample: Half;
    static xm1_input_handlers: [Handler; SLOTS];
    static xm1_input_pads: [Pad; 0];
    static xm1_input_ticks: u32;

    fn xm1_input_post(code: u32, argument: u32) -> i32;
    fn xm1_input_card_abort();
    fn xm1_input_card_clear();
    fn xm1_input_request_level(request: u32, level: u32, argument: u32);
    fn xm1_input_attach(pad: u32, handler: Handler, handle: *mut u32) -> i32;
    fn xm1_input_detach(handle: u32) -> i32;
    fn xm1_input_refresh_voltages();
    fn xm1_input_read_voltage(channel: u32, voltage: *mut u16) -> i32;
    fn xm1_input_read_power(field: u32) -> u32;
    fn xm1_input_configuration(item: u32) -> u32;
    fn xm1_input_start_power();
    fn xm1_input_early_posts(posts: *mut EarlyPosts);
    fn xm1_input_start_devices();
    fn xm1_input_start_scan_timer() -> i32;
    fn xm1_input_start_timer(timer: u32, milliseconds: u32, callback: Handler) -> i32;
    fn xm1_input_dispatch_off();
    fn xm1_input_dispatch_on();
    fn xm1_input_lens_callback(event: u32, count: u32, kind: u32, callback: Handler);
    fn xm1_input_lens_ring_moved();
    fn xm1_input_lens_position_moved();
    fn xm1_input_entry_6a3b4c();
}

static STATE: State = State::NEW;
static TELEMETRY: Telemetry = Telemetry::ZERO;

fn level(address: u32, pin: Pin) -> bool { unsafe { read_volatile(address as *const u32) >> pin.bit() & 1 != 0 } }

struct Camera;
impl Board for Camera {
    fn level(&self, pin: Pin) -> bool { level(PORTS + 0x40 * pin.port() + PORT_INPUT, pin) }
    fn level_at_reset(&self, pin: Pin) -> bool { level(PORTS_AT_RESET + 4 * pin.port(), pin) }
    fn active_level(&self, pad: PadIndex) -> bool {
        let pads = (&raw const xm1_input_pads).cast::<Pad>();
        let trigger = unsafe { read_volatile(&raw const (*pads.add(usize::from(pad.0))).trigger) };
        !matches!(trigger, 0 | 2)
    }
    fn refresh_voltages(&self) { unsafe { xm1_input_refresh_voltages() } }
    fn main_dial_voltage(&self) -> u16 {
        let mut voltage = 0;
        unsafe { xm1_input_read_voltage(Channel::MainDial as u32, &mut voltage) };
        voltage
    }
    fn power_word(&self) -> u32 { unsafe { xm1_input_read_power(POWER_FIELD) } }
    fn configuration(&self, item: Item) -> u8 { unsafe { xm1_input_configuration(item.0.into()) as u8 } }
    fn query(&self, query: Query) -> u32 {
        let ask: extern "C" fn() -> u32 = unsafe { core::mem::transmute(query.0 as usize) };
        ask()
    }
    fn clock(&self) -> u32 {
        loop {
            let (ticks, left) = unsafe { (read_volatile(&raw const xm1_input_ticks), read_volatile(TICK_COUNTER as *const u32)) };
            if ticks == unsafe { read_volatile(&raw const xm1_input_ticks) } {
                let reload = unsafe { read_volatile(TICK_RELOAD as *const u32) };
                return ticks.wrapping_mul(COUNTS_PER_TICK).wrapping_add(reload.wrapping_sub(left));
            }
        }
    }

    fn post(&self, code: Code, argument: u32) -> Status { Status(unsafe { xm1_input_post(code.0, argument) }) }
    fn card_changed(&self) {
        unsafe {
            xm1_input_card_abort();
            xm1_input_card_clear();
        }
    }
    fn request_performance(&self, request: Request, wanted: bool) { unsafe { xm1_input_request_level(request as u32, if wanted { 8 } else { 0 }, 0) } }
    fn combination(&self, callback: Callback) {
        let act: extern "C" fn(u32) = unsafe { core::mem::transmute(callback.0 as usize) };
        act(0);
    }

    fn attach(&self, pad: PadIndex, slot: usize, handle: &Word) {
        if let Some(handler) = unsafe { &*(&raw const xm1_input_handlers) }.get(slot) { unsafe { xm1_input_attach(pad.0.into(), *handler, handle.as_ptr()) }; }
    }
    fn detach(&self, handle: u32) { unsafe { xm1_input_detach(handle) }; }

    fn start_power(&self) { unsafe { xm1_input_start_power() } }
    fn early_posts(&self, mut take: impl FnMut(Code, u32)) {
        let posts = (&raw const TELEMETRY).cast_mut().cast::<EarlyPosts>();
        unsafe { xm1_input_early_posts(posts) };
        let posts = unsafe { &*posts };
        for message in posts.messages.iter().take(posts.count.get() as usize) { take(Code(message[0].get()), message[1].get()); }
    }
    fn start_devices(&self) { unsafe { xm1_input_start_devices() } }
    fn start_scan_timer(&self) -> Status { Status(unsafe { xm1_input_start_scan_timer() }) }
    fn start_dial_timer(&self, started: &Byte) -> Status {
        unsafe { xm1_input_dispatch_off() };
        let status = if started.get() == 0 {
            let status = unsafe { xm1_input_start_timer(DIAL_TIMER, DIAL_SCAN_MS, core::mem::transmute::<unsafe extern "C" fn(), Handler>(xm1_input_entry_6a3b4c)) };
            started.set(1);
            Status(status)
        } else { Status::OK };
        unsafe { xm1_input_dispatch_on() };
        status
    }
    fn register_lens_callbacks(&self) {
        unsafe {
            xm1_input_lens_callback(4, 1, 14, core::mem::transmute::<unsafe extern "C" fn(), Handler>(xm1_input_lens_ring_moved));
            xm1_input_lens_callback(32, 1, 2, core::mem::transmute::<unsafe extern "C" fn(), Handler>(xm1_input_lens_position_moved));
        }
    }
}

fn driver() -> Driver<'static, Camera> {
    let shared = unsafe {
        Shared {
            rows: &*(&raw const xm1_input_rows),
            remote: &*(&raw const xm1_input_remote),
            slots: &*(&raw const xm1_input_slots),
            voltages: &*(&raw const xm1_input_voltages),
            power_word: &*(&raw const xm1_input_power_word),
            power_countdown: &*(&raw const xm1_input_power_countdown),
            scan_timer: &*(&raw const xm1_input_scan_timer),
            start_callback: &*(&raw const xm1_input_start_callback),
            supply_sample: &*(&raw const xm1_input_supply_sample),
        }
    };
    Driver { board: Camera, shared, state: &STATE, telemetry: &TELEMETRY }
}

/// # Safety
///
/// `state` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_input_supply_state(state: *mut u32) { unsafe { state.write(driver().supply_state()) } }
#[no_mangle]
extern "C" fn xm1_input_set_settled(code: Code, value: u32) { driver().set_settled(code, value) }
#[no_mangle]
extern "C" fn xm1_input_is_settled(code: Code) -> u32 { driver().is_settled(code).into() }
#[no_mangle]
extern "C" fn xm1_input_set_repeat(code: Code, delay: i32, interval: i32) -> Status { driver().set_repeat(code, delay, interval) }
#[no_mangle]
extern "C" fn xm1_input_set_voltage_profile(profile: u32) -> u32 { driver().set_voltage_profile(profile).into() }
#[no_mangle]
extern "C" fn xm1_input_deliver(code: Code) -> Status { driver().deliver(code) }
#[no_mangle]
extern "C" fn xm1_input_early_start(callback: u32) -> Status {
    driver().early_start(callback);
    Status::OK
}
#[no_mangle]
extern "C" fn xm1_input_release_all() -> Status { driver().release_all() }
#[no_mangle]
extern "C" fn xm1_input_start(callback: u32) -> Status { driver().start(callback) }
#[no_mangle]
extern "C" fn xm1_input_set_combination(callback: u32) { driver().set_combination(callback) }
#[no_mangle]
extern "C" fn xm1_input_shutter(slot: usize) { driver().shutter_interrupt(slot) }
#[no_mangle]
extern "C" fn xm1_input_scan() { driver().scan() }
#[no_mangle]
extern "C" fn xm1_input_scan_dials() { driver().scan_dials(); }
#[no_mangle]
extern "C" fn xm1_input_start_dials() -> u32 { (driver().start_dials() != Status::OK).into() }
