//! The fault path that switches outputs off and then releases the camera's power hold, taken only while a class of
//! output is armed (`xm1_trace_wire::switch_off_progress`). A core that is still running afterwards blinks a frame.

use crate::bus::{drive_lamp, Bus, TICK_CELL, TIMER_RELOAD};
use crate::channel;
use crate::fault;
use crate::form::Form;
use crate::page::{code, core0, DEFAULT_HALF_BIT};
use xm1_trace_wire::switch_off_progress as state;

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
    /// A motor's pins stayed unequal for `DRIVE_TICKS`; the detail is the tick.
    Drive = 3,
    /// Core 0's tick stopped; the detail is the tick cell.
    Core0Stopped = 4,
    /// Root's masked panic; the detail is its address.
    Panic = 5,
    /// OFF1's test entry; the detail is the tick.
    Test = 6,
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
const ENABLE: u32 = 0x08;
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

const MOTOR_A: u32 = 1;
const MOTOR_B: u32 = 3;
const LENS: u32 = 2;
/// The known outputs to their level at boot, all low, then to GPIO, since a level register can hold 1 behind the hardware
/// function: motor A (1.1, 1.2); drive B and the position sensors (3.4,
/// 3.5, 3.7); the curtain outputs, the charger and the flash trigger (7.0, 7.1, 7.4, 7.5); the lens supply in the order of
/// stock's lens stop (2.15, 2.14, `0x6c1f80`); the cleaning drive's gate (2.11).
static IDLE: [(u32, u32); 9] = [
    (port(MOTOR_A) + LEVEL, 0x0006_0000),
    (port(MOTOR_A) + FUNCTION_LOW, 0x003c_0000),
    (port(MOTOR_B) + LEVEL, 0x00b0_0000),
    (port(MOTOR_B) + FUNCTION_LOW, 0xcf00_0000),
    (port(7) + LEVEL, 0x0033_0000),
    (port(7) + FUNCTION_LOW, 0x0f0f_0000),
    (port(LENS) + LEVEL, 0x8000_0000),
    (port(LENS) + LEVEL, 0x4000_0000),
    (port(LENS) + LEVEL, 0x0800_0000),
];
/// The same pins as driven outputs, after `IDLE`, but 2.11, which rests as an input.
static DRIVEN: [(u32, u32); 9] = [
    (port(LENS) + FUNCTION_HIGH, 0xf000_0000),
    (port(MOTOR_A) + ENABLE, 0x0006_0006),
    (port(MOTOR_A) + DIRECTION, 0x0006_0006),
    (port(MOTOR_B) + ENABLE, 0x00b0_00b0),
    (port(MOTOR_B) + DIRECTION, 0x00b0_00b0),
    (port(7) + ENABLE, 0x0033_0033),
    (port(7) + DIRECTION, 0x0033_0033),
    (port(LENS) + ENABLE, 0xc000_c000),
    (port(LENS) + DIRECTION, 0xc000_c000),
];

/// Ticks before a camera that is still running blinks.
const RELEASE_TICKS: u32 = 200;
/// Ticks a motor's two pins may differ. Stock's longest run is 300 ms in the emulator, 150 ms if its timer counts in 1 us.
pub const DRIVE_TICKS: u32 = 45;
/// Ticks between two read-backs of the pads, a power of two.
const READBACK_PERIOD: u32 = 16;
/// The image task's shot state, on core 0 alone: 0 when idle, 8 or 9 once a shot's movement is over (`shot_over`).
pub const SHOT_STATE: u32 = 0x016f_83ac;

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

#[inline(never)]
fn store_all<B: Bus>(bus: &mut B, stores: &[(u32, u32); 9]) {
    for &(address, value) in stores {
        bus.store32(address, value);
    }
    bus.dsb();
}

/// Record 1's failure path (`0x1de8`) without the lamp's pin. A pad's level goes last, once it is no longer driven.
#[inline(never)]
fn release_ports<B: Bus>(bus: &mut B) {
    const ALL: u32 = 0xffff_0000;
    let mut at = PADS;
    while at != port(PORT_COUNT) {
        let lamp = at == port(LAMP_PORT);
        let pins = if lamp { ALL & !(1 << 16 + LAMP_PIN) } else { ALL };
        bus.store32(at + SENSE, 0);
        bus.store32(at + FUNCTION_LOW, if lamp { ALL & !(3 << 16 + 2 * LAMP_PIN) } else { ALL });
        bus.store32(at + FUNCTION_HIGH, ALL);
        bus.store32(at + ENABLE, pins);
        bus.store32(at + DIRECTION, pins);
        bus.store32(at + LEVEL, pins);
        at += PORT_BYTES;
    }
    drive_lamp(bus, true);
    bus.dsb();
}

#[inline(never)]
fn release_hold<B: Bus>(bus: &mut B) {
    let held = bus.load32(POWER_HOLD);
    bus.store32(POWER_HOLD, held & !1);
    bus.dsb();
    let held = bus.load32(POWER_HOLD);
    bus.store32(STATE + state::HOLD, held);
}

#[inline(never)]
fn pause<B: Bus>(bus: &mut B, ticks: u32) {
    fault::wait(bus, ticks.saturating_mul(TIMER_RELOAD));
}

/// Switches the outputs off and releases the hold. True on a camera that is still running, false when the other core has the
/// path.
#[inline(always)]
pub fn switch_off<B: Bus>(bus: &mut B, core: u32, cause: u32, detail: u32) -> bool {
    let owner = core + 1 << state::OWNER_SHIFT;
    let claim = STATE + state::CLAIM;
    let held = bus.load32(claim);
    let mut at = if held == 0 {
        if !bus.claim(claim, owner) {
            return false;
        }
        bus.store32(STATE + state::CAUSE, cause);
        bus.store32(STATE + state::DETAIL, detail);
        step::IDLE
    } else {
        if held & !state::STEP_MASK != owner {
            return false;
        }
        let faulted = held & state::STEP_MASK;
        let causes = bus.load32(STATE + state::CAUSE);
        bus.store32(STATE + state::CAUSE, causes | 1 << state::FAULTED_SHIFT + faulted);
        (faulted + 1).min(step::BLINK)
    };
    while at < step::BLINK {
        bus.store32(claim, owner | at);
        bus.dsb();
        match at {
            step::IDLE | step::IDLE_AGAIN => store_all(bus, &IDLE),
            step::PORTS | step::PORTS_AGAIN => release_ports(bus),
            step::HOLD | step::HOLD_AGAIN => release_hold(bus),
            step::TIMERS => bus.store32(TIMERS, ALL_TIMERS_OFF),
            step::CLEANING => {
                if bus.load32(STATE + state::ARMED + 4 * state::CLEANING) != 0 {
                    let control = bus.load32(CLEANING);
                    bus.store32(CLEANING, control & !1);
                }
            }
            step::WAIT => pause(bus, RELEASE_TICKS),
            _ => {
                store_all(bus, &IDLE);
                store_all(bus, &DRIVEN);
            }
        }
        at += 1;
    }
    bus.store32(claim, owner | step::BLINK);
    true
}

/// The frame once: the code word with the armed classes, the cause with the steps that faulted, the detail, and the hold as
/// read back.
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
    let mut slot = 0;
    while slot < channel::slots(FRAME_WORDS) {
        let word = match channel::position(slot) {
            Some((1, _, _)) => bus.load32(STATE + state::CAUSE),
            Some((2, _, _)) => bus.load32(STATE + state::DETAIL),
            Some((3, _, _)) => bus.load32(STATE + state::HOLD),
            _ => first,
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
    if shot | watch != 0 {
        let motor_a = bus.load32(port(MOTOR_A) + LEVEL);
        let a = unequal(motor_a, 1);
        let b = unequal(bus.load32(port(MOTOR_B) + LEVEL), 4);
        let over = shot_over(bus.load32(SHOT_STATE));
        let runs = bus.load32(STATE + state::RUNS);
        let run_a = if a { (runs & 0xffff) + 1 } else { 0 };
        let run_b = if b { (runs >> 16) + 1 } else { 0 };
        bus.store32(STATE + state::RUNS, run_b << 16 | run_a);
        if a || b {
            let total = bus.load32(STATE + state::UNEQUAL_TICKS);
            bus.store32(STATE + state::UNEQUAL_TICKS, total.wrapping_add(1));
        } else {
            // Stock holds motor A's pins high from the end of a run until it lets go of them.
            if shot & state::SEEN_BIT != 0 && motor_a & 0x0006 == 0 && over {
                bus.store32(shutter, 0);
            }
            if watch & state::ARMED_BIT != 0 && due(watch, tick) {
                bus.store32(reset, 0);
            }
        }
        if run_a >= DRIVE_TICKS || run_b >= DRIVE_TICKS {
            return Some(Cause::Drive);
        }
        if shot != 0 && !over {
            bus.store32(shutter, shot | state::SEEN_BIT);
        }
    }
    let mut class = 0;
    while class < state::CLASSES {
        let word = bus.load32(STATE + state::ARMED + 4 * class);
        if due(word, tick) && !(class == state::MOTOR_RESET && word & state::ARMED_BIT != 0) {
            return Some(Cause::Deadline);
        }
        class += 1;
    }
    None
}

/// Keeps what the pads' level and input registers read, two halves a word: the lamp's port with the lamp lit, then dark, drive
/// B's, motor A's, and the inputs of ports 0 and 2.
#[inline(never)]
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
