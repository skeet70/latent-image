//! Root's side of the path that switches outputs off (`xm1_trace_wire::switch_off_progress`,
//! `replacement/witness/src/off.rs`). An image with this Root needs that path staged over it.

use xm1_saclac_root::measured_shot::{allows_drive_limit, NextShot, ShotSource, SOURCE};
use xm1_trace_wire::{next_shot::{self, Answer}, switch_off_progress as state};

/// The stage tool and the card tool refuse an image that holds this without the path (`recovery/SdBootCard.hs`).
#[used]
#[no_mangle]
static XM1_ROOT_NEEDS_SWITCH_OFF: [u8; 16] = *b"XM1:needs b28608";

/// Whose shot this Root takes. The card tool writes no image with the emulator's to a card.
#[used]
#[no_mangle]
static XM1_ROOT_SHOT_SOURCE: [u8; 16] = match SOURCE {
    None => *b"XM1:shot=none   ",
    Some(ShotSource::Camera) => *b"XM1:shot=camera ",
    Some(ShotSource::Emulator) => *b"XM1:shot=emulate",
};

const _: () = assert!(allows_drive_limit(state::SHOT_DRIVE_TICKS));

/// Stock's image task may run the shutter's motors on either.
const VIEW_START: u16 = 0x3f26;
const VIEW_STOP: u16 = 0x3f27;
const TICK_COUNT: *const u32 = 0x400c_0800 as *const u32;
/// Position inputs 29 and 30 are bits 9 and 6 of the first register, 31 is bit 8 of the second.
const POSITION_INPUTS: [*const u32; 2] = [0xfff8_9014 as *const u32, 0xfff8_9094 as *const u32];
const IMAGE_TASK: u32 = 47;

unsafe extern "C" {
    static mut XM1_ROOT_POSITION_INPUTS: [u32; 2];
    static mut XM1_ROOT_LIVE_VIEW_HOLDS: u32;
    static mut XM1_ROOT_SHOT_REFUSAL: u32;
    fn xm1_root_switch_off(address: u32, line: u32);
    fn xm1_kernel_running_task() -> u32;
}

/// Keeps the position inputs as stock is about to test them.
#[no_mangle]
extern "C" fn xm1_root_before_post(operation: u16) {
    if !matches!(operation, VIEW_START | VIEW_STOP) { return; }
    unsafe {
        if operation == VIEW_START {
            (&raw mut XM1_ROOT_POSITION_INPUTS).write_volatile(POSITION_INPUTS.map(|register| register.read_volatile()));
        }
    }
    arm(state::MOTOR_RESET, state::RESET_WATCH_TICKS);
}

fn armed_word(class: u32) -> *mut u32 { (state::ALIAS + state::BASE + state::ARMED + 4 * class) as *mut u32 }

fn arm(class: u32, ticks: u32) {
    let mask = (1 << (32 - state::FLAG_BITS)) - 1;
    unsafe { armed_word(class).write_volatile(state::ARMED_BIT | TICK_COUNT.read_volatile().wrapping_add(ticks) & mask); }
}

#[no_mangle]
extern "C" fn xm1_root_shutter_armed() -> bool { unsafe { armed_word(state::SHUTTER).read_volatile() != 0 } }

#[no_mangle]
extern "C" fn xm1_root_arm_shutter(ticks: u32) { arm(state::SHUTTER, ticks); }

#[no_mangle]
extern "C" fn xm1_root_disarm_shutter() { unsafe { armed_word(state::SHUTTER).write_volatile(0); } }

#[no_mangle]
extern "C" fn xm1_root_run_ticks_left() -> u32 {
    let runs = unsafe { ((state::ALIAS + state::BASE + state::RUNS) as *const u32).read_volatile() };
    state::SHOT_DRIVE_TICKS.saturating_sub((runs & 0x7fff).max(runs >> 16 & 0x7fff))
}

#[no_mangle]
extern "C" fn xm1_root_count_hold() {
    let holds = &raw mut XM1_ROOT_LIVE_VIEW_HOLDS;
    unsafe { holds.write_volatile(holds.read_volatile().wrapping_add(1)); }
}

#[no_mangle]
extern "C" fn xm1_root_keep_shot_refusal(word: u32) { unsafe { (&raw mut XM1_ROOT_SHOT_REFUSAL).write_volatile(word); } }

#[no_mangle]
extern "C" fn xm1_root_publish_next_shot(next: NextShot, flash_mode: u8, level: i16) {
    let answer = match next {
        NextShot::NotMeasured => Answer::NotMeasured,
        NextShot::Takes => Answer::Takes,
        NextShot::LongerThanFrame => Answer::LongerThanFrame,
        NextShot::FlashMayFire => Answer::FlashMayFire,
        NextShot::OutsideTable => Answer::OutsideTable,
        NextShot::NoTable => Answer::NoTable,
    };
    unsafe { (next_shot::ADDRESS as *mut u32).write_volatile(answer.word(flash_mode, level)); }
}

/// Does not return while an output is armed, except for a task other than the image task.
pub(crate) fn on_panic(address: usize, line: u32, parks: bool) {
    unsafe {
        if parks && xm1_kernel_running_task() != IMAGE_TASK { return; }
        let status: u32;
        core::arch::asm!("mrs {}, cpsr", "cpsid i", out(reg) status, options(nostack, preserves_flags));
        xm1_root_switch_off(address as u32, line);
        core::arch::asm!("msr cpsr_c, {}", in(reg) status, options(nostack, preserves_flags));
    }
}
