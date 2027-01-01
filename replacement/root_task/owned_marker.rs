//! X-M1 1.50 marker body: x70view 55436fc85c0560dd252b0410af6f2427fe198cd3, 0x0072872c.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{compiler_fence, Ordering};

use super::rtb3::Marker;

const ENABLE: *const u32 = 0x4089_ebec as *const u32;
const TRACE_POINTER: *const u32 = 0x40a5_c8b0 as *const u32;
const TIMER_COUNT: *const u32 = 0xfff9_1000 as *const u32;
const TICK: *const u32 = 0x400c_0800 as *const u32;
const LIMIT: u32 = 0x1540;

#[inline(never)]
pub fn write(operation: u32) -> Marker {
    // SAFETY: the stock trace pointer and slot lifetime are promotion gates.
    unsafe {
        let enabled = read_volatile(ENABLE);
        if enabled != 1 { return Marker::Disabled(enabled); }
        let trace = read_volatile(TRACE_POINTER);
        let count_address = (trace + 0x20) as *mut u32;
        let count = read_volatile(count_address);
        if count >= LIMIT { return Marker::Full(count); }
        let slot = trace + 0x24 + 12 * count;
        write_volatile(count_address, count + 1);
        let raw_count = read_volatile(TIMER_COUNT);
        write_volatile((slot + 4) as *mut u32, 30_000u32.wrapping_sub(raw_count));
        let tick = read_volatile(TICK);
        write_volatile((slot + 8) as *mut u32, tick);
        write_volatile(slot as *mut u32, operation);
        compiler_fence(Ordering::SeqCst);
        Marker::Written { count: raw_count, slot, tick }
    }
}
