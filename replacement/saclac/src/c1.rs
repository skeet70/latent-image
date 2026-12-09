//! Body-B candidate C1's telemetry in the bank root: its sites, the retained-entry recorder and
//! the trace crate's link-time configuration. The site table is `replacement/saclac/c1-sites.json`.

use core::ptr::{addr_of, read_volatile};

pub const SACLAC_ENTER_WORD: u16 = 0x0102;
pub const SACLAC_CALL3: u16 = 0x0180;
pub const STACK_GUARD: u16 = 0x0404;
pub const HEAP_REFUSED: u16 = 0x0501;
pub const HEAP_CEILING: u16 = 0x0502;
const LINKED_STOCK_CALL: u16 = 0x0189;

/// `address` entered as a retained function: an enter record before, a return record with r0
/// after.
#[inline(always)]
pub fn traced(site: u16, address: u32, call: impl FnOnce() -> u32) -> u32 {
    let (_, caller) = xm1_trace::registers();
    xm1_trace::retained_enter(site, 0, address, caller);
    let result = call();
    xm1_trace::retained_return(site, 0, address, result);
    result
}

/// The enter record of a linker-script stock function the bank calls directly: each
/// `__wrap_<symbol>` stub (`c1-wrap.S`, generated from `C1_WRAPPED` in `bank.bzl`) passes the stock
/// address and its caller's return address, then branches to the stock function with every
/// argument register and the stack as the caller left them.
#[no_mangle]
pub extern "C" fn xm1_c1_wrap_enter(target: u32, caller: u32) { xm1_trace::retained_enter(LINKED_STOCK_CALL, 0, target, caller) }

/// The clock: the core-0 kernel tick word that loader A's root publishes at `root + 0x174`
/// (`replacement/rtos_kernel_init/src/interfaces_b.rs` `TICK`, and loader A's
/// `primary_initializer`), read through its uncached alias as the owned NAND clock does
/// (`replacement/application_nand/src/dma_native.rs` `ClockSource::NativeCore0`). One count is one
/// kernel tick: nominally 10 ms, hardware 99.88 Hz (`replacement/executable_loading/src/timeout.rs`,
/// E-LOG-TICK-SOURCE-150). It wraps at 2^32.
const TICK: u32 = 0x400c_0800;

fn read_clock() -> u32 { unsafe { read_volatile(TICK as *const u32) } }

extern "C" {
    static rb_unit_halt_record: [u32; 5];
    static rb_heap_halt_record: [u32; 3];
    static rb_render_frame_record: [u32; 30];
    static XM1_SACLAC_SELECTION_HALT: [u32; 2];
}

/// The trace crate's configuration, read when its first record finds no header.
#[no_mangle]
pub fn xm1_trace_config() -> xm1_trace::Config<'static> {
    static mut HALTS: [xm1_trace::HaltRecord; 4] = [xm1_trace::HaltRecord { address: 0, bytes: 0 }; 4];
    let halts = unsafe {
        let halts = &mut *core::ptr::addr_of_mut!(HALTS);
        *halts = [
            xm1_trace::HaltRecord { address: addr_of!(rb_unit_halt_record) as u32, bytes: 20 },
            xm1_trace::HaltRecord { address: addr_of!(rb_heap_halt_record) as u32, bytes: 12 },
            xm1_trace::HaltRecord { address: addr_of!(rb_render_frame_record) as u32, bytes: 120 },
            xm1_trace::HaltRecord { address: addr_of!(XM1_SACLAC_SELECTION_HALT) as u32, bytes: 8 },
        ];
        &*halts
    };
    xm1_trace::Config {
        // The fixed record's build id, record word 4.
        build_id: unsafe { read_volatile((xm1_fixed_image_layout::IMAGE_BASE + 0x10) as *const u32) },
        clock: xm1_trace::ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
        read_clock,
        halt_records: halts,
    }
}

/// The panic record for the bank's panic handler, which lives in `record_store` (a `no_builtins`
/// crate, kept out of fat LTO, so it can reach only exported symbols): pc and lr of this call and
/// the panic's location as `file_id(file) ^ line`; context 0 takes the CPSR mode's.
#[no_mangle]
#[inline(never)]
pub fn xm1_c1_panic_record(info: &core::panic::PanicInfo<'_>) {
    let (pc, lr) = xm1_trace::registers();
    let location = info.location().map_or(0, |location| xm1_trace::file_id(location.file()) ^ location.line());
    xm1_trace::panic_record(pc, lr, 0, location);
}
