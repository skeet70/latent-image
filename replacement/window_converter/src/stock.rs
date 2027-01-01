use crate::block::{Device, FilterSettings, Register, SumSettings, Transfer};
use crate::converter::{self, Board, Callback, Failed, NotStarted, Telemetry};
use core::cell::UnsafeCell;
use core::mem::{size_of, transmute};
use core::num::NonZeroU32;
use core::ptr::{read_volatile, write_volatile};

const REGISTERS: u32 = 0xfff4_2000;
/// The semaphore of the block's two users.
const USERS: u32 = 42;
/// In milliseconds. Stock waits without end.
const USER_LIMIT: i32 = 10_000;
/// Clock 4 and the block's place among those that ask for its level.
const CLOCK: u32 = 0x406;
const REQUESTER: u32 = 18;
const WORKING: u32 = 8;
const GATE: u32 = 24;
const INTERRUPT: u32 = 59;

extern "C" {
    fn xm1_window_converter_enter_critical() -> u32;
    fn xm1_window_converter_leave_critical(saved: u32);
    fn xm1_window_converter_take(semaphore: u32, limit: i32) -> i32;
    fn xm1_window_converter_give_back(semaphore: u32) -> i32;
    fn xm1_window_converter_request_level(place: u32, requester: u32, level: u32) -> i32;
    fn xm1_window_converter_open_gate(gate: u32, handle: *mut u32) -> i32;
    fn xm1_window_converter_close_gate(handle: u32) -> i32;
    fn xm1_window_converter_attach(interrupt: u32, handler: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_window_converter_detach(handle: u32) -> i32;
    /// Writes the whole data cache back for a length of 0.
    fn xm1_window_converter_write_back_cache(from: u32, bytes: u32);
    static mut xm1_window_converter_state: State;
    /// The open gate's handle, 0 for none.
    static mut xm1_window_converter_gate: u32;
}

/// Stock's state. Development reads and writes the middle part.
#[repr(C)]
struct State { interrupt: u32, attached: u32, _development: [u32; 14], callback: Option<Callback> }

#[repr(transparent)]
struct Shared(UnsafeCell<Telemetry>);
// SAFETY: the user that holds the semaphore, and the interrupt of its run, which comes only after that user's start.
unsafe impl Sync for Shared {}
#[used]
#[link_section = ".data.telemetry"]
static TELEMETRY: Shared = Shared(UnsafeCell::new(Telemetry::new()));

fn state() -> *mut State { &raw mut xm1_window_converter_state }
fn succeeded(answer: i32) -> Result<(), Failed> { NonZeroU32::new(answer as u32).map_or(Ok(()), |answer| Err(Failed(answer))) }

struct Camera;
impl Device for Camera {
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
}
impl Board for Camera {
    fn telemetry(&mut self) -> &mut Telemetry { unsafe { &mut *TELEMETRY.0.get() } }
    fn take(&mut self) -> bool { unsafe { xm1_window_converter_take(USERS, USER_LIMIT) == 0 } }
    fn give_back(&mut self) { unsafe { xm1_window_converter_give_back(USERS) }; }
    fn open_clock(&mut self) -> bool {
        unsafe {
            let gate = &raw mut xm1_window_converter_gate;
            write_volatile(gate, 0);
            xm1_window_converter_request_level(CLOCK, REQUESTER, WORKING);
            xm1_window_converter_open_gate(GATE, gate) == 0
        }
    }
    fn close_clock(&mut self) {
        unsafe {
            let gate = &raw mut xm1_window_converter_gate;
            let handle = read_volatile(gate);
            if handle != 0 {
                xm1_window_converter_close_gate(handle);
                write_volatile(gate, 0);
            }
            xm1_window_converter_request_level(CLOCK, REQUESTER, 0);
        }
    }
    #[inline(never)]
    fn clear_state(&mut self) { for word in 0..size_of::<State>() / 4 { unsafe { write_volatile(state().cast::<u32>().add(word), 0) } } }
    fn write_back_cache(&mut self) { unsafe { xm1_window_converter_write_back_cache(0, 0) } }
    fn expect_end(&mut self, callback: Callback) { unsafe { write_volatile(&raw mut (*state()).callback, Some(callback)) } }
    #[inline(never)]
    fn take_callback(&mut self) -> Option<Callback> {
        unsafe {
            let saved = xm1_window_converter_enter_critical();
            let place = &raw mut (*state()).callback;
            let callback = read_volatile(place);
            write_volatile(place, None);
            xm1_window_converter_leave_critical(saved);
            callback
        }
    }
    fn attach(&mut self) -> Result<(), Failed> {
        unsafe {
            succeeded(xm1_window_converter_attach(INTERRUPT, xm1_window_converter_complete, &raw mut (*state()).interrupt))?;
            write_volatile(&raw mut (*state()).attached, 1);
        }
        Ok(())
    }
    fn detach(&mut self) -> Result<(), Failed> {
        unsafe {
            let attached = &raw mut (*state()).attached;
            if read_volatile(attached) == 0 { return Ok(()); }
            succeeded(xm1_window_converter_detach(read_volatile(&raw const (*state()).interrupt)))?;
            write_volatile(attached, 0);
        }
        Ok(())
    }
    fn call(&mut self, callback: Callback) {
        // SAFETY: the caller of `submit` or development gave the address of its function.
        unsafe { transmute::<usize, extern "C" fn()>(callback.get() as usize)() }
    }
}

/// Development attaches it too.
#[no_mangle]
extern "C" fn xm1_window_converter_complete() { converter::complete(&mut Camera) }
#[no_mangle]
extern "C" fn xm1_window_converter_sum(settings: &SumSettings) { converter::sum(&mut Camera, settings) }
#[no_mangle]
extern "C" fn xm1_window_converter_filter(settings: &FilterSettings) { converter::filter(&mut Camera, settings) }
/// No caller has a use for stock's answer.
#[no_mangle]
extern "C" fn xm1_window_converter_prepare() { converter::prepare(&mut Camera) }
#[no_mangle]
extern "C" fn xm1_window_converter_release() { converter::release(&mut Camera) }
#[no_mangle]
extern "C" fn xm1_window_converter_begin(first: u32, second: u32) { converter::begin(&mut Camera, [first, second]) }
#[no_mangle]
extern "C" fn xm1_window_converter_configure(transfer: &Transfer) -> u32 { converter::configure(&mut Camera, transfer).is_err().into() }
#[no_mangle]
extern "C" fn xm1_window_converter_submit(inward: &Transfer, outward: &Transfer, first: u32, second: u32, callback: Option<Callback>) -> u32 {
    match converter::submit(&mut Camera, [inward, outward], [first, second], callback) {
        Ok(()) => 0,
        Err(NotStarted::Refused) => 1,
        Err(NotStarted::Failed(Failed(answer))) => answer.get(),
    }
}
/// No caller has a use for stock's answer.
#[no_mangle]
extern "C" fn xm1_window_converter_initialize() { converter::initialize(&mut Camera) }
#[no_mangle]
extern "C" fn xm1_window_converter_finish() -> u32 { converter::finish(&mut Camera).err().map_or(0, |Failed(answer)| answer.get()) }
