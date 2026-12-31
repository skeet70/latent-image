//! The fault path that switches outputs off and then releases the camera's power hold, taken only while a class of
//! output is armed (`xm1_trace_wire::switch_off_progress`). A core that is still running afterwards blinks a frame.

use crate::bus::{drive_lamp, Bus, TICK_CELL, TIMER_RELOAD};
use crate::channel;
use crate::fault;
use crate::form::Form;
use crate::forms;
use crate::page::{self, code, core0, DEFAULT_HALF_BIT};
use crate::spin;
use xm1_trace_wire::{guard_progress, switch_off_progress as state};
use xm1_witness_limits::{FILE_TICKS, HANG_TICKS, RELEASE_TICKS, UNASKED_TICKS};

const STATE: u32 = state::ALIAS | state::BASE;

/// The frame's unit in a bounded wait's class.
pub const UNIT: u32 = 0x1d;
pub const FRAME_WORDS: u32 = 4;
const _: () = assert!(UNIT <= code::UNIT_MASK);

/// Why the path was taken, bits 0 to 7 of the frame's second word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Cause {
    /// A fault on core 0; the detail is its saved pc.
    Fault = 1,
    /// A class's due tick passed; the detail is the tick.
    Deadline = 2,
    /// A motor's pins stayed unequal for its class's limit; the detail is the tick.
    Drive = 3,
    /// Core 0's tick stopped; the detail is the tick cell.
    Core0Stopped = 4,
    /// Root's masked panic; the detail is its address.
    Panic = 5,
    /// OFF1's test entry; the detail is the tick.
    Test = 6,
    /// Stock's own switch-off left the camera running, with nothing armed; the detail is the tick that state began. After
    /// the hold's release the tick has driven the known outputs low.
    StillPowered = 7,
}

/// The path's steps, in order. The claim word holds the one under way, and a core whose step faulted goes on with the next.
mod step {
    pub const IDLE: u32 = 1;
    pub const PORTS: u32 = 2;
    pub const HOLD: u32 = 3;
    /// After the hold: no boot code touches these two blocks, so a store there may stall.
    pub const TIMERS: u32 = 4;
    pub const CLEANING: u32 = 5;
    pub const WAIT: u32 = 6;
    pub const IDLE_AGAIN: u32 = 7;
    pub const PORTS_AGAIN: u32 = 8;
    pub const HOLD_AGAIN: u32 = 9;
    /// The outputs driven idle again, since a pad left open rests on the board alone.
    pub const DRIVE: u32 = 10;
    pub const BLINK: u32 = DRIVE + 1;
}

pub const PADS: u32 = 0xfff8_9000;
const PORT_BYTES: u32 = 0x40;
const PORT_COUNT: u32 = 16;
/// A port's registers. The first five take a mask in their upper half.
const LEVEL: u32 = 0x00;
const DIRECTION: u32 = 0x04;
/// Not an output enable: `0x741b94` drives a pin with 0 here and direction 1, and makes an input with 1 here. Record 1 gives
/// the known outputs 1.
const WORD_08: u32 = 0x08;
const FUNCTION_LOW: u32 = 0x0c;
const FUNCTION_HIGH: u32 = 0x10;
const INPUT: u32 = 0x14;
const SENSE: u32 = 0x18;
pub const POWER_HOLD: u32 = 0xfff8_8084;
/// The pulse timers' enables, one mask bit per channel in the upper half.
pub const TIMERS: u32 = 0xfffa_9000;
const ALL_TIMERS_OFF: u32 = 0x0fff_0000;
/// The cleaning drive's control, bit 0 its enable (`0x6606d4`).
pub const CLEANING: u32 = 0xfff1_0048;

/// The lamp's port and pin, which the release leaves alone.
const LAMP_PORT: u32 = 15;
const LAMP_PIN: u32 = 2;
/// The flash charger's, which stays driven low, since nobody knows what the charger does with an open pin.
const CHARGER_PORT: u32 = 7;
const CHARGER_PIN: u32 = 4;

const MOTOR_A: u32 = 1;
const MOTOR_B: u32 = 3;
const LENS: u32 = 2;
/// The known outputs to their level at boot, all low, then to GPIO, since a level register can hold 1 behind the hardware
/// function: motor A (1.1, 1.2); drive B and the position sensors (3.4, 3.5, 3.7); the curtain outputs, the charger and the
/// flash trigger (7.0, 7.1, 7.4, 7.5); 1.0 and 7.3, which stock hands to the image unit in turn; the lens supply in the order
/// of stock's lens stop (2.15, 2.14, `0x6c1f80`); the cleaning drive's gate (2.11).
static IDLE: [u32; 9] = [
    pins(port(MOTOR_A) + LEVEL, 0x0007),
    pins(port(MOTOR_A) + FUNCTION_LOW, 0x003f),
    pins(port(MOTOR_B) + LEVEL, 0x00b0),
    pins(port(MOTOR_B) + FUNCTION_LOW, 0xcf00),
    pins(port(7) + LEVEL, 0x003b),
    pins(port(7) + FUNCTION_LOW, 0x0fcf),
    pins(port(LENS) + LEVEL, 0x8000),
    pins(port(LENS) + LEVEL, 0x4000),
    pins(port(LENS) + LEVEL, 0x0800),
];
/// The same pins as driven outputs, after `IDLE`, but 2.11, which rests as an input.
static DRIVEN: [u32; 8] = [
    pins(port(MOTOR_A) + WORD_08, 0x0007),
    pins(port(MOTOR_A) + DIRECTION, 0x0007),
    pins(port(MOTOR_B) + WORD_08, 0x00b0),
    pins(port(MOTOR_B) + DIRECTION, 0x00b0),
    pins(port(7) + WORD_08, 0x003b),
    pins(port(7) + DIRECTION, 0x003b),
    pins(port(LENS) + WORD_08, 0xc000),
    pins(port(LENS) + DIRECTION, 0xc000),
];

/// The sensor's two supplies, outputs at 0 since boot record 1, in the order of stock's lists (`0x100317c..0x10032cc`), which
/// drive them through its pin table (`0x81aa98`, numbers 2 and 1): first level and function, then as driven outputs.
static SENSOR_OFF: [u32; 4] = [
    pins(port(4) + LEVEL, 0x0001),
    pins(port(5) + LEVEL, 0x0080),
    pins(port(4) + FUNCTION_LOW, 0x0003),
    pins(port(5) + FUNCTION_LOW, 0xc000),
];
static SENSOR_DRIVEN: [u32; 4] = [
    pins(port(4) + WORD_08, 0x0001),
    pins(port(4) + DIRECTION, 0x0001),
    pins(port(5) + WORD_08, 0x0080),
    pins(port(5) + DIRECTION, 0x0080),
];

/// A pad register's offset, and in the low half the bits stored to.
const fn pins(register: u32, mask: u32) -> u32 {
    register - PADS << 16 | mask
}

/// Ticks between two read-backs of the pads, a power of two.
const READBACK_PERIOD: u32 = 16;
/// The image task's shot state, on core 0 alone: 0 when idle, 8 or 9 once a shot's movement is over (`shot_over`).
pub const SHOT_STATE: u32 = 0x016f_83ac;
/// What stock last set motor A's and drive B's pins to, stored by its two setters (`0x1006f10`, `0x1007008`) on core 0.
pub const COMMAND_A: u32 = 0x016f_864c;
pub const COMMAND_B: u32 = 0x016f_8648;
/// The user interface's current screen state (`0x639784`), and its value during stock's switch-off.
pub const SCREEN_STATE: u32 = 0x0095_00ec;
pub const SCREEN_SWITCHING_OFF: u32 = 0xd;
/// The parts that have answered stock's switch-off, a bit each, stored by its reply handlers (`0xec2d90` and its siblings).
pub const PARTS_DONE: u32 = 0x015c_1e5c;
pub const ALL_PARTS: u32 = 0x1ff;
/// The file task, which answers after the orders queued before, and the part whose answer stock waits for before it asks
/// (`0xec2fb0`).
pub const FILE_PART: u32 = 0x002;
pub const BEFORE_FILE_PART: u32 = 0x080;

const fn port(number: u32) -> u32 {
    PADS + PORT_BYTES * number
}

/// The classes with a word set, bit n for word n.
#[inline(always)]
pub fn armed<B: Bus>(bus: &mut B) -> u32 {
    let mut classes = 0;
    let mut class = 0;
    while class < state::CLASSES {
        classes |= ((bus.load32(STATE + state::ARMED + 4 * class) != 0) as u32) << class;
        class += 1;
    }
    classes
}

/// Whether `word` is due at `tick`. A set word without the marker is damaged and counts as due.
#[inline(always)]
fn due(word: u32, tick: u32) -> bool {
    word != 0 && (word & state::ARMED_BIT == 0 || (tick.wrapping_sub(word) << state::FLAG_BITS) as i32 >= 0)
}

/// Gives the bits of each register in `registers` their level in `levels`, 0 or `u32::MAX`.
#[inline(never)]
fn store_all<B: Bus>(bus: &mut B, registers: &[u32], levels: u32) {
    for &register in registers {
        let mask = register & 0xffff;
        bus.store32(PADS + (register >> 16), mask << 16 | mask & levels);
    }
    bus.dsb();
}

/// Record 1's failure path (`0x1de8`) without the lamp's pin and with the charger's driven at the level it has, low after `IDLE`.
/// A released pad's level goes last, once it is no longer driven.
#[inline(never)]
fn release_ports<B: Bus>(bus: &mut B) {
    const ALL: u32 = 0xffff_0000;
    const CHARGER: u32 = 1 << 16 + CHARGER_PIN;
    let mut at = PADS;
    while at != port(PORT_COUNT) {
        let (pins, functions) = if at == port(LAMP_PORT) {
            (ALL & !(1 << 16 + LAMP_PIN), ALL & !(3 << 16 + 2 * LAMP_PIN))
        } else if at == port(CHARGER_PORT) {
            (ALL & !CHARGER, ALL & !(3 << 16 + 2 * CHARGER_PIN))
        } else {
            (ALL, ALL)
        };
        bus.store32(at + SENSE, 0);
        bus.store32(at + FUNCTION_LOW, functions);
        bus.store32(at + FUNCTION_HIGH, ALL);
        bus.store32(at + WORD_08, pins);
        bus.store32(at + DIRECTION, pins);
        bus.store32(at + LEVEL, pins);
        at += PORT_BYTES;
    }
    bus.store32(port(CHARGER_PORT) + WORD_08, CHARGER | CHARGER >> 16);
    bus.store32(port(CHARGER_PORT) + DIRECTION, CHARGER | CHARGER >> 16);
    drive_lamp(bus, true);
    bus.dsb();
}

#[inline(never)]
#[cfg_attr(target_arch = "arm", link_section = ".text.xm1_off_entries.more")]
fn release_hold<B: Bus>(bus: &mut B) {
    let held = bus.load32(POWER_HOLD);
    bus.store32(POWER_HOLD, held & !1);
    bus.dsb();
    let held = bus.load32(POWER_HOLD);
    bus.store32(STATE + state::HOLD, held);
}

/// The known outputs driven low, on pads that were released.
#[inline(never)]
fn drive_low<B: Bus>(bus: &mut B) {
    store_all(bus, &IDLE, 0);
    bus.store32(port(LENS) + FUNCTION_HIGH, 0xf000_0000);
    store_all(bus, &DRIVEN, u32::MAX);
    store_all(bus, &SENSOR_OFF, 0);
    store_all(bus, &SENSOR_DRIVEN, u32::MAX);
}

#[inline(never)]
fn pause<B: Bus>(bus: &mut B, ticks: u32) {
    fault::wait(bus, ticks.saturating_mul(TIMER_RELOAD));
}

/// Whether nothing but the motors' reset is armed and the path was taken for a fault, a panic or a stopped core 0.
fn stays_on<B: Bus>(bus: &mut B) -> bool {
    let cause = bus.load32(STATE + state::CAUSE) & (1 << state::FAULTED_SHIFT) - 1;
    armed(bus) == 1 << state::MOTOR_RESET
        && bus.load32(STATE + state::ARMED + 4 * state::MOTOR_RESET) & state::ARMED_BIT != 0
        && (cause == Cause::Fault as u32 || cause == Cause::Panic as u32 || cause == Cause::Core0Stopped as u32)
}

/// On the core that finds the other's claim, before it parks: with the ports connected its last stores may have driven a motor.
fn park<B: Bus>(bus: &mut B) {
    let runs = bus.load32(STATE + state::RUNS);
    if runs & state::PARKED_BIT == 0 {
        bus.store32(STATE + state::RUNS, runs | state::PARKED_BIT);
        store_all(bus, &IDLE, 0);
    }
}

/// Switches the outputs off and releases the hold, or if the camera `stays_on` sets them idle and stops the lens. True on a
/// camera that is still running, false when the other core has the path.
#[inline(always)]
pub fn switch_off<B: Bus>(bus: &mut B, core: u32, cause: u32, detail: u32) -> bool {
    let owner = core + 1 << state::OWNER_SHIFT;
    let claim = STATE + state::CLAIM;
    let held = bus.load32(claim);
    let mut at = if held == 0 {
        if !bus.claim(claim, owner) {
            park(bus);
            return false;
        }
        bus.store32(STATE + state::CAUSE, cause);
        bus.store32(STATE + state::DETAIL, detail);
        if core != 0 {
            // Task 9's lamp code and core 0's bounded wait leave the lamp alone while it has another owner. A wait core 0
            // already sends keeps it.
            let base = forms::k::FORM.core0;
            bus.claim(base + core0::OWNER, page::owner::CORE1);
            // A wait core 0 is stuck in writes its frame again within `RELEASE_TICKS`.
            bus.store32(base + core0::SPIN_FRAME, 0);
        }
        step::IDLE
    } else {
        if held & !state::STEP_MASK != owner {
            park(bus);
            return false;
        }
        let faulted = held & state::STEP_MASK;
        let causes = bus.load32(STATE + state::CAUSE);
        bus.store32(STATE + state::CAUSE, causes | 1 << state::FAULTED_SHIFT + faulted);
        (faulted + 1).min(step::BLINK)
    };
    let stays_on = stays_on(bus);
    while at < step::BLINK {
        bus.store32(claim, owner | at);
        bus.dsb();
        match at {
            step::IDLE | step::IDLE_AGAIN => store_all(bus, &IDLE, 0),
            step::WAIT => pause(bus, RELEASE_TICKS),
            step::HOLD if stays_on => {
                let held = bus.load32(POWER_HOLD);
                bus.store32(STATE + state::HOLD, held);
            }
            step::DRIVE if stays_on => stop_lens(bus),
            _ if stays_on => {}
            step::PORTS | step::PORTS_AGAIN => release_ports(bus),
            step::HOLD | step::HOLD_AGAIN => release_hold(bus),
            step::TIMERS => bus.store32(TIMERS, ALL_TIMERS_OFF),
            step::CLEANING => {
                if bus.load32(STATE + state::ARMED + 4 * state::CLEANING) != 0 {
                    let control = bus.load32(CLEANING);
                    bus.store32(CLEANING, control & !1);
                }
            }
            _ => drive_low(bus),
        }
        at += 1;
    }
    bus.store32(claim, owner | step::BLINK);
    true
}

/// The frame once: the code word with the armed classes, the cause with the steps that faulted, the detail, and the hold as
/// read back. Core 1 sends the frame of a bounded wait core 0 is stuck in before it. Nothing while the other core owns the lamp.
#[inline(always)]
pub fn blink<B: Bus>(bus: &mut B, form: &Form, core: u32) {
    let mut first = code::MARKER | code::BOUNDED_WAIT << code::CLASS_SHIFT | UNIT << code::UNIT_SHIFT | armed(bus);
    if core != 0 {
        first |= code::CORE1;
    }
    let half = match bus.load32(form.core0 + core0::HALF_BIT) {
        0 => DEFAULT_HALF_BIT,
        value => value,
    };
    if !bus.claim(form.core0 + core0::OWNER, if core != 0 { page::owner::CORE1 } else { page::owner::CORE0 }) {
        pause(bus, half);
        return;
    }
    if core != 0 {
        let wait = form.core0 + core0::SPIN_FRAME;
        if bus.load32(wait) != 0 {
            send(bus, half, 0, wait, spin::FRAME_WORDS as u32);
        }
    }
    let words = STATE + state::CAUSE;
    send(bus, half, first, words, FRAME_WORDS);
}

/// Sends `count` words: those at `at`, or with `first` not 0 that word, the two at `at` and the hold.
#[inline(never)]
fn send<B: Bus>(bus: &mut B, half: u32, first: u32, at: u32, count: u32) {
    let mut slot = 0;
    while slot < channel::slots(count) {
        let index = channel::position(slot).map_or(0, |(index, _, _)| index);
        let word = match index {
            _ if first == 0 => bus.load32(at + 4 * index),
            0 => first,
            3 => bus.load32(STATE + state::HOLD),
            _ => bus.load32(at + 4 * (index - 1)),
        };
        drive_lamp(bus, channel::lit(word, slot));
        pause(bus, half);
        slot += 1;
    }
}

#[inline(always)]
fn shot_over(state: u32) -> bool {
    matches!(state, 0 | 8 | 9)
}

/// Whether pins `pin` and `pin + 1` are at different levels.
#[inline(always)]
fn unequal(levels: u32, pin: u32) -> bool {
    (levels >> pin ^ levels >> pin + 1) & 1 != 0
}

/// One core-0 tick: what it has to switch off for. With the path claimed core 0 enters it, to park.
#[inline(always)]
pub fn tick<B: Bus>(bus: &mut B, form: &Form) -> Option<Cause> {
    let tick = bus.load32(TICK_CELL);
    if bus.load32(STATE + state::CLAIM) != 0 {
        return Some(Cause::Deadline);
    }
    if tick % READBACK_PERIOD == 0 {
        read_back(bus, form);
    }
    let shutter = STATE + state::ARMED + 4 * state::SHUTTER;
    let reset = STATE + state::ARMED + 4 * state::MOTOR_RESET;
    let shot = bus.load32(shutter);
    let watch = bus.load32(reset);
    let motor_a = bus.load32(port(MOTOR_A) + LEVEL);
    let motor_b = bus.load32(port(MOTOR_B) + LEVEL);
    let command_a = bus.load32(COMMAND_A);
    let command_b = bus.load32(COMMAND_B);
    let a = command_a == 1;
    let b = command_b != 0;
    let differ = unequal(motor_a, 1) || unequal(motor_b, 4);
    let armed = (shot != 0) as u32;
    let mut runs = bus.load32(STATE + state::RUNS);
    if shot | watch | runs << 1 != 0 || a || b || differ {
        let commands = command_b << state::LOG_COMMAND_B_SHIFT | (command_a & 3) << state::LOG_COMMAND_A_SHIFT;
        log_levels(bus, tick, motor_b << 16 | motor_a & 0xffff, commands);
    }
    if runs >> 31 != armed {
        runs = 0;
    }
    let run_a = if a { ((runs & 0xffff) + 1).min(0x7fff) } else { 0 };
    let run_b = if b { ((runs >> 16 & 0x7fff) + 1).min(0x7fff) } else { 0 };
    bus.store32(STATE + state::RUNS, armed << 31 | run_b << 16 | run_a);
    if a || b || differ {
        let seen = bus.load32(STATE + state::UNEQUAL_TICKS);
        let longest = if armed == 0 { (seen >> 16).max(run_a).max(run_b) } else { seen >> 16 };
        bus.store32(STATE + state::UNEQUAL_TICKS, longest << 16 | (seen + differ as u32) & 0xffff);
    }
    if shot | watch != 0 {
        let over = shot_over(bus.load32(SHOT_STATE));
        // Stock holds motor A's pins high from the end of a run until it lets go of them.
        if shot & state::SEEN_BIT != 0 && command_a == 0 && !b && over {
            bus.store32(shutter, 0);
        }
        if watch & state::ARMED_BIT != 0 && due(watch, tick) {
            if !a && !b {
                bus.store32(reset, 0);
            } else if due(watch, tick.wrapping_sub(state::RESET_GRACE_TICKS)) {
                bus.store32(reset, 0);
                let seen = bus.load32(STATE + state::SWITCH_OFF);
                bus.store32(STATE + state::SWITCH_OFF, seen | state::RESET_LATE_BIT);
            }
        }
        // A reset arms at every start, and its runs are measured first.
        if shot != 0 && run_a.max(run_b) >= state::SHOT_DRIVE_TICKS {
            return Some(Cause::Drive);
        }
        if shot != 0 && !over {
            bus.store32(shutter, shot | state::SEEN_BIT);
        }
    }
    let mut words = 0;
    let mut class = 0;
    while class < state::CLASSES {
        let word = bus.load32(STATE + state::ARMED + 4 * class);
        words |= word;
        if due(word, tick) {
            match class {
                state::MOTOR_RESET if word & state::ARMED_BIT != 0 => {}
                state::LENS if word & state::ARMED_BIT != 0 => expire_lens(bus, word),
                _ => return Some(Cause::Deadline),
            }
        }
        class += 1;
    }
    // Core 1's fault frame keeps the lamp.
    if still_powered(bus, tick, words != 0) && bus.claim(form.core0 + core0::OWNER, page::owner::CORE0) {
        return Some(Cause::StillPowered);
    }
    None
}

/// Stock's lens stop (`0x6c1f84..0x6c203c`) without its level latches, in the two parts its clears of `LENS_SENSE` follow: the supply off, then
/// the interface pins 0.7, 2.12, 13.8, 13.2 and 13.5 inputs on GPIO.
#[cfg_attr(target_arch = "arm", link_section = ".rodata.xm1_off_ticks")]
static LENS_OFF: [u32; 8] = [
    pins(port(LENS) + LEVEL, 0x8000),
    pins(port(LENS) + LEVEL, 0x4000),
    pins(port(0) + DIRECTION, 0x0080),
    pins(port(0) + FUNCTION_LOW, 0xc000),
    pins(port(LENS) + DIRECTION, 0x1000),
    pins(port(LENS) + FUNCTION_HIGH, 0x0300),
    pins(port(13) + DIRECTION, 0x0100),
    pins(port(13) + FUNCTION_HIGH, 0x0003),
];
#[cfg_attr(target_arch = "arm", link_section = ".rodata.xm1_off_ticks")]
static LENS_OFF_REST: [u32; 4] = [
    pins(port(13) + DIRECTION, 0x0004),
    pins(port(13) + FUNCTION_LOW, 0x0030),
    pins(port(13) + DIRECTION, 0x0020),
    pins(port(13) + FUNCTION_LOW, 0x0c00),
];
/// The word both halves of the lens stop clear a field in: 13.8's, then 13.5's.
const LENS_SENSE: u32 = port(13) + SENSE;

#[inline(never)]
#[cfg_attr(target_arch = "arm", link_section = ".text.xm1_off_entries.more")]
fn stop_lens<B: Bus>(bus: &mut B) {
    store_all(bus, &LENS_OFF, 0);
    let sense = bus.load32(LENS_SENSE);
    bus.store32(LENS_SENSE, sense & !0x0003_0000);
    store_all(bus, &LENS_OFF_REST, 0);
    let sense = bus.load32(LENS_SENSE);
    bus.store32(LENS_SENSE, sense & !0x0000_0c00);
}

/// A lens drive past its tick, once. The word stays set, so no later drive is armed in this boot.
fn expire_lens<B: Bus>(bus: &mut B, word: u32) {
    if word & state::EXPIRED_BIT == 0 {
        stop_lens(bus);
        bus.store32(STATE + state::ARMED + 4 * state::LENS, word | state::EXPIRED_BIT);
    }
}

/// Whether, with nothing armed and stock's switch-off begun, the camera still runs `RELEASE_TICKS` after the hold's release, or
/// without one `HANG_TICKS` after the last part's answer, `UNASKED_TICKS` before any, or `FILE_TICKS` with the file task's open.
/// A hold that never read 1 in this boot does not count as released. Until the path is claimed `DETAIL` keeps the tick that
/// state began.
#[inline(never)]
#[cfg_attr(target_arch = "arm", link_section = ".text.xm1_off_ticks")]
fn still_powered<B: Bus>(bus: &mut B, tick: u32, armed: bool) -> bool {
    let since = bus.load32(STATE + state::DETAIL);
    let before = bus.load32(STATE + state::SWITCH_OFF);
    let mut seen = before;
    let held = bus.load32(POWER_HOLD) & 1 != 0;
    if held {
        seen |= state::HELD_BIT;
    }
    let begun = bus.load32(SCREEN_STATE) == SCREEN_SWITCHING_OFF;
    if begun != (seen & state::BEGUN_BIT != 0) {
        bus.store32(state::ALIAS | state::PICTURE_ENDED, 0);
        bus.store32(state::ALIAS | state::PICTURES_ENDED, 0);
        seen &= !(state::BEGUN_BIT | state::ASKED_BIT | ALL_PARTS << state::PARTS_SHIFT | 0xffff);
        if begun {
            let calls = bus.load32(guard_progress::ALIAS | guard_progress::BACKUP_REQUESTS) & 0xffff;
            let parts = bus.load32(PARTS_DONE) & ALL_PARTS;
            seen |= state::BEGUN_BIT | parts << state::PARTS_SHIFT | calls;
        }
    }
    if seen != before {
        bus.store32(STATE + state::SWITCH_OFF, seen);
    }
    if armed || !begun {
        if since != 0 {
            bus.store32(STATE + state::DETAIL, 0);
            bus.store32(STATE + state::SWITCH_OFF, seen & !(state::RELEASED_BIT | state::LOW_BIT));
        }
        return false;
    }
    let released = !held && seen & state::HELD_BIT != 0;
    if since == 0 || released != (seen & state::RELEASED_BIT != 0) {
        bus.store32(STATE + state::DETAIL, tick.max(1));
        let kept = seen & !(state::RELEASED_BIT | state::LOW_BIT);
        bus.store32(STATE + state::SWITCH_OFF, if released { kept | state::RELEASED_BIT } else { kept });
        return false;
    }
    if !released {
        let parts = bus.load32(PARTS_DONE) & ALL_PARTS;
        let changed = seen >> state::PARTS_SHIFT & ALL_PARTS != parts;
        let asked = changed || seen & state::ASKED_BIT != 0;
        if changed {
            let kept = seen & !(ALL_PARTS << state::PARTS_SHIFT);
            bus.store32(STATE + state::DETAIL, tick.max(1));
            bus.store32(STATE + state::SWITCH_OFF, kept | state::ASKED_BIT | parts << state::PARTS_SHIFT);
            return false;
        }
        let ended = state::ALIAS | state::PICTURE_ENDED;
        if !asked && bus.load32(ended) != 0 {
            bus.store32(ended, 0);
            let count = bus.load32(state::ALIAS | state::PICTURES_ENDED);
            bus.store32(state::ALIAS | state::PICTURES_ENDED, count + 1);
            bus.store32(STATE + state::DETAIL, tick.max(1));
            return false;
        }
        let limit = match parts & (FILE_PART | BEFORE_FILE_PART) {
            _ if !asked => UNASKED_TICKS,
            BEFORE_FILE_PART => FILE_TICKS,
            _ => HANG_TICKS,
        };
        if tick.wrapping_sub(since) < limit {
            return false;
        }
        // The frame ends the motors' own handlers.
        if seen & state::LOW_BIT == 0 {
            bus.store32(STATE + state::SWITCH_OFF, seen | state::LOW_BIT);
            store_all(bus, &IDLE, 0);
            stop_lens(bus);
        }
        return true;
    }
    if tick.wrapping_sub(since) < RELEASE_TICKS {
        return false;
    }
    // Stock released every pad, and the supply may last.
    if seen & state::LOW_BIT == 0 {
        bus.store32(STATE + state::SWITCH_OFF, seen | state::LOW_BIT);
        drive_low(bus);
    }
    true
}

/// Core 0's claim for `Cause::StillPowered`, with the lamp's pin an output again. Core 1 parks on the claim. The cause word
/// also gets the backup-register calls since the switch-off began, where step bits go otherwise.
#[inline(never)]
#[cfg_attr(target_arch = "arm", link_section = ".text.xm1_off_ticks")]
pub fn announce<B: Bus>(bus: &mut B, form: &Form) {
    bus.store32(STATE + state::CLAIM, 1 << state::OWNER_SHIFT | step::BLINK);
    let mut cause = Cause::StillPowered as u32;
    let begun = bus.load32(STATE + state::SWITCH_OFF);
    if begun & state::BEGUN_BIT != 0 {
        let calls = bus.load32(guard_progress::ALIAS | guard_progress::BACKUP_REQUESTS);
        cause |= state::CAUSE_BEGUN | (calls.wrapping_sub(begun) & 0xff) << state::FAULTED_SHIFT;
        cause |= (bus.load32(PARTS_DONE) & ALL_PARTS) << state::CAUSE_PARTS_SHIFT;
    }
    if begun & state::HELD_BIT != 0 {
        cause |= state::CAUSE_HELD;
    }
    if begun & state::RESET_LATE_BIT != 0 {
        cause |= state::CAUSE_RESET_LATE;
    }
    if form.guard.is_some_and(|guard| bus.load32(guard.last) != 0) {
        cause |= state::CAUSE_REFUSED;
    }
    bus.store32(STATE + state::CAUSE, cause);
    let held = bus.load32(POWER_HOLD);
    bus.store32(STATE + state::HOLD, held);
    drive_lamp(bus, true);
    bus.store32(port(LAMP_PORT) + FUNCTION_LOW, 3 << 16 + 2 * LAMP_PIN);
    bus.store32(port(LAMP_PORT) + WORD_08, 0x0001_0001 << LAMP_PIN);
    bus.store32(port(LAMP_PORT) + DIRECTION, 0x0001_0001 << LAMP_PIN);
    bus.dsb();
}

/// Logs `levels` and `commands`, stock's last two in their place in an entry, when either differs from the last ones.
#[inline(never)]
#[cfg_attr(target_arch = "arm", link_section = ".text.xm1_off_ticks")]
fn log_levels<B: Bus>(bus: &mut B, tick: u32, levels: u32, commands: u32) {
    let log = bus.anchor(state::ALIAS | state::LOG);
    let last = bus.load32(log + state::LOG_COUNT);
    let count = last & 0xffff;
    if count != 0 && last >> state::LOG_COMMAND_A_SHIFT == commands >> state::LOG_COMMAND_A_SHIFT && bus.load32(log + state::LOG_LAST) == levels {
        return;
    }
    bus.store32(log + state::LOG_LAST, levels);
    bus.store32(log + state::LOG_COUNT, commands | (count + 1).min(0xffff));
    if count < state::LOG_ENTRIES {
        let entry = log + state::LOG_FIRST + state::LOG_ENTRY_BYTES * count;
        bus.store32(entry, commands | tick & state::LOG_TICK_MASK);
        bus.store32(entry + 4, levels);
    }
}

/// Keeps what the pads' level and input registers read, two halves a word: the lamp's port with the lamp lit, then dark, drive
/// B's, motor A's, and the inputs of ports 0 and 2.
#[inline(never)]
#[cfg_attr(target_arch = "arm", link_section = ".text.xm1_off_ticks")]
fn read_back<B: Bus>(bus: &mut B, form: &Form) {
    let dark = (bus.load32(form.core0 + core0::LEVEL) == 0) as u32;
    let mut index = 0;
    while index < 4 {
        let at = port(if index == 2 { MOTOR_B } else if index == 3 { MOTOR_A } else { LAMP_PORT });
        if index == dark ^ 1 {
            index += 1;
            continue;
        }
        let level = bus.load32(at + LEVEL) & 0xffff;
        let input = bus.load32(at + INPUT) & 0xffff;
        bus.store32(STATE + state::READBACK + 4 * index, input << 16 | level);
        index += 1;
    }
    let first = bus.load32(port(0) + INPUT) & 0xffff;
    let second = bus.load32(port(LENS) + INPUT) & 0xffff;
    bus.store32(STATE + state::READBACK + 16, second << 16 | first);
}
