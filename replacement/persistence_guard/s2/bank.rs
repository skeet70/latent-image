#![no_std]

extern crate xm1_persistence_guard;

use core::ptr::read_volatile;
use xm1_trace::{ClockProvenance, Config, PaintedStack};

/// Playback's `XM1_TRACE` configuration (`replacement/playback/cold_telemetry.rs`), so either
/// writer initializes the shared recorder with the same header.
#[unsafe(no_mangle)]
fn xm1_trace_config() -> Config<'static> {
    Config {
        build_id: unsafe { read_volatile(0x00ac_a410 as *const u32) },
        clock: ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
        halt_records: &[],
        task43_stack: PaintedStack::NONE,
        menu_engine_stack: PaintedStack::NONE,
    }
}

#[unsafe(no_mangle)]
fn xm1_trace_read_clock() -> u32 {
    unsafe { read_volatile(0x400c_0800 as *const u32) }
}

#[panic_handler]
fn panic(_information: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
