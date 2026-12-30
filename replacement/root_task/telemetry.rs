use core::ptr::{addr_of, read_volatile};
use xm1_trace::{ClockProvenance, Config, PaintedStack};

#[repr(transparent)]
struct Site(u16);
#[repr(transparent)]
struct RetainedTarget(u32);
#[repr(transparent)]
struct Continuation(u32);
#[repr(transparent)]
struct ReturnedR0(u32);

const ROOT_TASK: u8 = 104;
const CORE0_TICK: *const u32 = 0x400c_0800 as *const u32;

extern "C" {
    static __fixed_header_build_id: u32;
}

#[no_mangle]
fn xm1_trace_config() -> Config<'static> {
    Config {
        // SAFETY: the SD fixed-bank record carries this aligned, immutable header word.
        build_id: unsafe { read_volatile(addr_of!(__fixed_header_build_id)) },
        clock: ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
        halt_records: &[],
        task43_stack: PaintedStack::NONE,
        menu_engine_stack: PaintedStack::NONE,
    }
}

#[no_mangle]
fn xm1_trace_read_clock() -> u32 {
    // SAFETY: loader A publishes this aligned tick word before Root104 enters.
    unsafe { read_volatile(CORE0_TICK) }
}

#[no_mangle]
extern "C" fn xm1_root_trace_prepare() {
    xm1_trace::prepare();
}

#[no_mangle]
extern "C" fn xm1_root_trace_enter(site: Site, target: RetainedTarget, next: Continuation) {
    xm1_trace::retained_enter(site.0, ROOT_TASK, target.0, next.0);
}

#[no_mangle]
extern "C" fn xm1_root_trace_return(site: Site, target: RetainedTarget, result: ReturnedR0) {
    xm1_trace::retained_return(site.0, ROOT_TASK, target.0, result.0);
}
