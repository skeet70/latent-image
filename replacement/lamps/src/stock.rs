use crate::front::{self, Front, NoTemperatureReader, Pulse};
use crate::lamps::{blink, start, stop, Blink, Board, Channel, Colour, Lamp, Light, Refused, Request};
use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::witness_progress as witness;

const FAILED: i32 = -255;
const LATCHES: u32 = 0xfff8_9000;
const FRONT_LATCH: u32 = LATCHES + 0x40;
const FRONT_FUNCTION: u32 = FRONT_LATCH + 0x0c;
const TIMER_OUTPUT: u32 = 36;

extern "C" {
    static mut xm1_lamps_front: FrontState;
    fn xm1_lamps_configuration(item: u32) -> u32;
    fn xm1_lamps_mask() -> u32;
    fn xm1_lamps_unmask(saved: u32);
    fn xm1_lamps_log(level: u32, message: u32);
    /// 0 outside a task.
    fn xm1_lamps_current_task() -> u32;
    fn xm1_lamps_timer_start(milliseconds: u32, repeats: u32, ended: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_lamps_timer_cancel(handle: u32) -> i32;
    fn xm1_lamps_output_allocate(output: u32, handle: *mut u32) -> i32;
    fn xm1_lamps_output_start(handle: u32, parameters: *const [u32; 5]) -> i32;
    fn xm1_lamps_output_stop(handle: u32) -> i32;
    fn xm1_lamps_output_release(handle: u32) -> i32;
}

#[repr(C)]
struct FrontState {
    front: Front,
    /// Stock's `0xd986cc` installs it.
    temperature: Option<unsafe extern "C" fn(*mut i8) -> i32>,
    output: u32,
}
const _: () = assert!(core::mem::size_of::<FrontState>() == 0x14 && core::mem::offset_of!(FrontState, temperature) == 0x0c);

#[repr(C)]
struct Lamps {
    initialized: u32,
    /// By `Channel`.
    timers: [u32; 3],
    requests: [Request; 3],
    /// Changes of the status lamp left out for a frame of the witness.
    withheld: u32,
}
struct Shared(UnsafeCell<Lamps>);
// SAFETY: Tasks 1 and 3 and Task 9's timers use it, on core 0. No requester's task preempts Task 9.
unsafe impl Sync for Shared {}
const DARK: Request = Request { row: 0, look: 0, blink: Blink { lit: 0, dark: 0 }, phase: 0 };
static STATE: Shared = Shared(UnsafeCell::new(Lamps { initialized: 0, timers: [0; 3], requests: [DARK; 3], withheld: 0 }));
fn state() -> *mut Lamps { STATE.0.get() }

fn log(message: u32) { unsafe { xm1_lamps_log(2, message) } }
const NOT_READY: u32 = 52;
const WRONG_ARGUMENT: u32 = 53;

struct Camera;
impl Camera {
    fn pin(light: Light) -> Option<u32> {
        match light { Light::Status(Colour::Green) => Some(2), Light::Status(Colour::Red) => Some(0), Light::Pin15_1 => Some(1), Light::Front(_) => None }
    }
}
const PORT_15: u32 = LATCHES + 0x40 * 15;
/// Whether the witness sends a frame on the status lamp's green pin. Core 0's tick starts one, so the caller masks interrupts;
/// core 1 starts one only while core 0's tick stands still.
fn frame_runs() -> bool {
    let word = |at: u32| unsafe { read_volatile((witness::ALIAS | at) as *const u32) };
    word(witness::MAGIC_WORD) == witness::MAGIC && (word(witness::LAMP_OWNER) != 0 || !witness::LAMP_IDLE_PHASES.contains(&word(witness::LAMP_PHASE)))
}
fn set_status(pin: u32, lit: bool) {
    unsafe {
        let saved = xm1_lamps_mask();
        if frame_runs() { (*state()).withheld += 1; } else { write_pin(pin, lit); }
        xm1_lamps_unmask(saved);
    }
}
fn write_pin(pin: u32, lit: bool) { unsafe { write_volatile(PORT_15 as *mut u32, 0x1_0000 << pin | u32::from(!lit) << pin) } }

impl Board for Camera {
    fn lit(&mut self, light: Light) -> bool {
        match Self::pin(light) {
            Some(pin) => unsafe { read_volatile(PORT_15 as *const u32) >> pin & 1 == 0 },
            None => front_lit(),
        }
    }
    fn set(&mut self, light: Light, lit: bool) {
        match (light, Self::pin(light)) {
            (Light::Status(_), Some(pin)) => set_status(pin, lit),
            (_, Some(pin)) => write_pin(pin, lit),
            (Light::Front(level), _) => set_front(lit.then_some(level)),
            _ => {}
        }
    }
    fn timer_runs(&mut self, channel: Channel) -> bool { unsafe { (*state()).timers[channel as usize] != 0 } }
    fn start_timer(&mut self, channel: Channel, milliseconds: u32, repeats: bool) {
        let ended = match channel { Channel::Status => xm1_lamps_status_ended, Channel::Front => xm1_lamps_front_ended, Channel::Pin15_1 => xm1_lamps_pin_ended };
        unsafe { xm1_lamps_timer_start(milliseconds, repeats.into(), ended, &raw mut (*state()).timers[channel as usize]) };
    }
    fn stop_timer(&mut self, channel: Channel) {
        unsafe {
            let handle = &raw mut (*state()).timers[channel as usize];
            xm1_lamps_timer_cancel(*handle);
            *handle = 0;
        }
    }
}

impl front::Board for Camera {
    fn configuration(&mut self, item: u32) -> u8 { unsafe { xm1_lamps_configuration(item) as u8 } }
    fn has_temperature_reader(&mut self) -> bool { unsafe { (*(&raw const xm1_lamps_front)).temperature.is_some() } }
    fn temperature(&mut self) -> Option<i8> {
        let mut value = 0;
        let read = unsafe { (*(&raw const xm1_lamps_front)).temperature };
        read.filter(|read| unsafe { read(&mut value) } != 0).map(|_| value)
    }
    fn drive_pin(&mut self, lit: bool) {
        // Function 0 of pin 7 is the latch, 1 the timer's output.
        let (latch, function) = if lit { (0x0080_0080, 0xc000_0000) } else { (0x0080_0000, 0xc000_4000) };
        unsafe {
            write_volatile(FRONT_LATCH as *mut u32, latch);
            write_volatile(FRONT_FUNCTION as *mut u32, function);
        }
    }
    fn start_pulse(&mut self, pulse: Pulse) -> bool {
        unsafe {
            let handle = &raw mut xm1_lamps_front.output;
            xm1_lamps_output_allocate(TIMER_OUTPUT, handle) == 0 && xm1_lamps_output_start(*handle, &[pulse.period, pulse.dark, 2, 0, 0]) == 0
        }
    }
    fn stop_pulse(&mut self) -> bool { unsafe { xm1_lamps_output_stop(xm1_lamps_front.output) == 0 } }
    fn release_pulse(&mut self) { unsafe { xm1_lamps_output_release(xm1_lamps_front.output) }; }
}

fn front_lit() -> bool {
    if unsafe { xm1_lamps_current_task() } == 0 { log(WRONG_ARGUMENT); }
    unsafe { (*(&raw const xm1_lamps_front)).front.lit == 1 }
}
/// `level` is the brightness's configuration item, `None` for dark.
#[inline(never)]
fn set_front(level: Option<u16>) {
    if unsafe { xm1_lamps_current_task() } == 0 { return log(WRONG_ARGUMENT); }
    let front = unsafe { &mut (*(&raw mut xm1_lamps_front)).front };
    match level {
        Some(item) => {
            let level = front::Board::configuration(&mut Camera, item.into());
            if let Err(NoTemperatureReader) = front::light(&mut Camera, front, level) { log(WRONG_ARGUMENT); }
        }
        None => front::darken(&mut Camera, front),
    }
}

/// Once, before the other entries.
#[no_mangle]
extern "C" fn xm1_lamps_initialize() -> i32 {
    let initialized = unsafe { &mut (*state()).initialized };
    if *initialized != 0 {
        log(NOT_READY);
        return FAILED;
    }
    *initialized = 1;
    0
}

#[no_mangle]
extern "C" fn xm1_lamps_stop(row: u32) -> i32 {
    let Some(lamp) = Lamp::new(row) else { return refused() };
    stop(&mut Camera, lamp);
    0
}

#[no_mangle]
extern "C" fn xm1_lamps_start(row: u32, look: u32, lit: u32, dark: u32) -> i32 {
    let Some(lamp) = Lamp::new(row) else { return refused() };
    let request = unsafe { &mut (*state()).requests[lamp.channel() as usize] };
    match start(&mut Camera, request, row, look, Blink { lit, dark }) {
        Ok(()) => 0,
        Err(Refused) => refused(),
    }
}

fn refused() -> i32 {
    log(WRONG_ARGUMENT);
    FAILED
}

fn ended(channel: Channel) { blink(&mut Camera, unsafe { &mut (*state()).requests[channel as usize] }, channel) }
extern "C" fn xm1_lamps_status_ended() { ended(Channel::Status) }
extern "C" fn xm1_lamps_front_ended() { ended(Channel::Front) }
extern "C" fn xm1_lamps_pin_ended() { ended(Channel::Pin15_1) }

/// Stock calls it with the display's kind and ignores it.
#[no_mangle]
extern "C" fn xm1_lamps_nothing() -> i32 { 0 }
