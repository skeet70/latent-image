use crate::converter::{result, start, stop, Board, Channel, Register};
use bounded_wait::{camera, Timer};
use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};

const REGISTERS: u32 = 0xfff8_a000;
const REFUSED: i32 = -30;

extern "C" {
    fn xm1_adc_delay(microseconds: u32);
}

struct Camera;
impl Timer for Camera {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}
impl Board for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile((REGISTERS + register.offset()) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
    fn delay(&mut self, microseconds: u32) { unsafe { xm1_adc_delay(microseconds) } }
}

/// The wait for the first full round, read over USB.
#[repr(C)]
struct FirstRound {
    /// Of the tick timer, or `NEVER`.
    counts: u32,
    /// 0 before the start.
    polls: u32,
}
const NEVER: u32 = u32::MAX;
struct Shared(UnsafeCell<FirstRound>);
// SAFETY: only the first task uses it.
unsafe impl Sync for Shared {}
static STATE: Shared = Shared(UnsafeCell::new(FirstRound { counts: 0, polls: 0 }));

#[no_mangle]
extern "C" fn xm1_adc_clear() { unsafe { STATE.0.get().write_volatile(FirstRound { counts: 0, polls: 0 }) } }

/// `mode` is 1 to start, and 0 to stop what a start left running.
#[no_mangle]
extern "C" fn xm1_adc_start(mode: u32) -> i32 {
    if mode > 1 { return REFUSED; }
    let state = STATE.0.get();
    if unsafe { (*state).polls } != 0 { stop(&mut Camera); }
    if mode == 0 { return 0; }
    let waited = start(&mut Camera);
    let first_round = match waited { Ok(waited) => FirstRound { counts: waited.counts, polls: waited.polls }, Err(waited) => FirstRound { counts: NEVER, polls: waited.polls } };
    unsafe { state.write_volatile(first_round) };
    assert!(waited.is_ok());
    0
}

/// # Safety
///
/// `value` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_adc_read(channel: u32, value: *mut u16) -> i32 {
    let Some(channel) = Channel::new(channel) else { return REFUSED };
    unsafe { value.write(result(&mut Camera, channel)) };
    0
}
