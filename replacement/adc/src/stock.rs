use crate::converter::{result, start, stop, Board, Channel, Error, Register};
use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};

const REGISTERS: u32 = 0xfff8_a000;
/// Stock's kernel error entry and its two codes for a converter that does not start.
const NOT_STARTED: (u32, u32) = (2, 35);

extern "C" {
    fn xm1_adc_delay(microseconds: u32);
    fn xm1_adc_milliseconds() -> i32;
    fn xm1_adc_report(kind: u32, code: u32);
}

struct Camera;
impl Board for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile((REGISTERS + register.offset()) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
    fn delay(&mut self, microseconds: u32) { unsafe { xm1_adc_delay(microseconds) } }
    fn milliseconds(&mut self) -> i32 { unsafe { xm1_adc_milliseconds() } }
}

#[repr(C)]
struct State { first_round_milliseconds: u32, started: u32 }
struct Shared(UnsafeCell<State>);
// SAFETY: only the start-up code uses it, before the first task.
unsafe impl Sync for Shared {}
static STATE: Shared = Shared(UnsafeCell::new(State { first_round_milliseconds: 0, started: 0 }));

#[no_mangle]
extern "C" fn xm1_adc_clear() { unsafe { STATE.0.get().write_volatile(State { first_round_milliseconds: 0, started: 0 }) } }

/// `mode` is 1 to start, and 0 to stop what a start left running.
#[no_mangle]
extern "C" fn xm1_adc_start(mode: u32) -> i32 {
    if mode > 1 { return Error::Argument as i32; }
    let state = unsafe { &mut *STATE.0.get() };
    if state.started != 0 { stop(&mut Camera); }
    if mode == 0 { return 0; }
    state.started = 1;
    match start(&mut Camera) {
        Ok(milliseconds) => { state.first_round_milliseconds = milliseconds; 0 }
        Err(error) => {
            unsafe { xm1_adc_report(NOT_STARTED.0, NOT_STARTED.1) };
            error as i32
        }
    }
}

/// # Safety
///
/// `value` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_adc_read(channel: u32, value: *mut u16) -> i32 {
    let Some(channel) = Channel::new(channel) else { return Error::Argument as i32 };
    unsafe { value.write(result(&mut Camera, channel)) };
    0
}
