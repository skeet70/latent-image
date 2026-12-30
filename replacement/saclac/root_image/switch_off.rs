//! Root's side of the path that switches outputs off (`xm1_trace_wire::switch_off_progress`,
//! `replacement/witness/src/off.rs`). An image with this Root needs that path staged over it.

use xm1_trace_wire::switch_off_progress as state;

/// The stage tool and the card tool refuse an image that holds this without the path (`recovery/SdBootCard.hs`).
#[used]
#[no_mangle]
static XM1_ROOT_NEEDS_SWITCH_OFF: [u8; 16] = *b"XM1:needs b28608";

/// Stock's image task may run the shutter's motors on either.
const VIEW_START: u16 = 0x3f26;
const VIEW_STOP: u16 = 0x3f27;
/// Ticks of 10 ms from a request to the end of its watch.
const MOTOR_TICKS: u32 = 300;
const TICK_COUNT: *const u32 = 0x400c_0800 as *const u32;
/// Position inputs 29 and 30 are bits 9 and 6 of the first register, 31 is bit 8 of the second.
const POSITION_INPUTS: [*const u32; 2] = [0xfff8_9014 as *const u32, 0xfff8_9094 as *const u32];
const IMAGE_TASK: u32 = 47;

unsafe extern "C" {
    static mut XM1_ROOT_POSITION_INPUTS: [u32; 2];
    fn xm1_root_switch_off(address: u32, line: u32);
    fn xm1_kernel_running_task() -> u32;
}

/// Keeps the position inputs as stock is about to test them.
#[no_mangle]
extern "C" fn xm1_root_before_post(operation: u16) {
    if !matches!(operation, VIEW_START | VIEW_STOP) { return; }
    let word = (state::ALIAS + state::BASE + state::ARMED + 4 * state::MOTOR_RESET) as *mut u32;
    let mask = (1 << (32 - state::FLAG_BITS)) - 1;
    unsafe {
        if operation == VIEW_START {
            (&raw mut XM1_ROOT_POSITION_INPUTS).write_volatile(POSITION_INPUTS.map(|register| register.read_volatile()));
        }
        word.write_volatile(state::ARMED_BIT | TICK_COUNT.read_volatile().wrapping_add(MOTOR_TICKS) & mask);
    }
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
