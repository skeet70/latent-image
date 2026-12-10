//! Body-B candidate C1's telemetry in the bank root: its sites, the retained-entry recorder and
//! the trace crate's link-time configuration. The site table is `replacement/saclac/c1-sites.json`.

use core::ptr::{addr_of, read_volatile};

pub const SACLAC_ENTER_WORD: u16 = 0x0102;
pub const SACLAC_CALL3: u16 = 0x0180;
pub const STACK_GUARD: u16 = 0x0404;
pub const HEAP_REFUSED: u16 = 0x0501;
pub const HEAP_CEILING: u16 = 0x0502;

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

/// Each core's direct-call counter array for the `-c1-stubs` counting stubs (`c1-wrap.S`), which
/// add the bit-30 alias themselves (a stored alias address would be a reference outside the
/// image): counter `index` of core `c` is word `index` from entry `c`. Their counter index is the
/// direct-call counter itself.
#[repr(transparent)]
pub struct CounterArray(*const u32);
unsafe impl Sync for CounterArray {}
const _: () = assert!(matches!(xm1_trace::direct_call_counter(0), Some(0)));
#[no_mangle]
pub static XM1_C1_WRAP_COUNTERS: [CounterArray; 2] = [
    CounterArray((core::ptr::addr_of!(xm1_trace::XM1_TRACE) as *const u8)
        .wrapping_add((xm1_trace::CORE_OFFSET + xm1_trace::COUNTER_OFFSET) as usize) as *const u32),
    CounterArray((core::ptr::addr_of!(xm1_trace::XM1_TRACE) as *const u8)
        .wrapping_add((xm1_trace::CORE_OFFSET + xm1_trace::CORE_STRIDE + xm1_trace::COUNTER_OFFSET) as usize) as *const u32),
];

/// The clock: the core-0 kernel tick word that loader A's root publishes at `root + 0x174`
/// (`replacement/rtos_kernel_init/src/interfaces_b.rs` `TICK`, and loader A's
/// `primary_initializer`), read through its uncached alias as the owned NAND clock does
/// (`replacement/application_nand/src/dma_native.rs` `ClockSource::NativeCore0`). One count is one
/// kernel tick: nominally 10 ms, hardware 99.88 Hz (`replacement/executable_loading/src/timeout.rs`,
/// E-LOG-TICK-SOURCE-150). It wraps at 2^32.
const TICK: u32 = 0x400c_0800;

/// The trace clock, which the trace crate calls directly (no stored function pointer, so every
/// owned transfer stays direct for the stack gates).
#[no_mangle]
pub fn xm1_trace_read_clock() -> u32 { unsafe { read_volatile(TICK as *const u32) } }

/// The kernel tick at or after which the terminal-event controls (`-c1-panic-task`, `-c1-fault`;
/// never shipped) fire: on scenario v3 the `-c1` e2e boot attaches near tick 560 and its first stop,
/// two seconds later, reads tick 760, so the event falls about 1.2 s after that stop, well after
/// first idle. `display_scanout`'s `-c1-panic-handler` control uses the same tick.
#[cfg(any(xm1_c1_panic_task, xm1_c1_fault_control))]
pub const TERMINAL_EVENT_TICK: u32 = 880;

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
        halt_records: halts,
        // Task 43's stack: its base word (0 until allocated), 0x8000 bytes, which stock's task
        // wrapper fills with the task id byte (`driver::check_stack_paint`).
        task43_stack: xm1_trace::PaintedStack {
            base: crate::task_stack::STACK.as_ptr() as u32,
            indirect: true,
            bytes: crate::task_stack::STACK_BYTES,
            paint: 0x2b2b_2b2b,
        },
        // The menu engine's stack, painted with RB_MENU_ENGINE_STACK_PAINT by its section fill
        // (replacement/menu_engine/adapter/entry.S).
        menu_engine_stack: xm1_trace::PaintedStack {
            base: addr_of!(__rb_menu_engine_stack_bottom) as u32,
            indirect: false,
            bytes: addr_of!(__rb_menu_engine_stack_top) as u32 - addr_of!(__rb_menu_engine_stack_bottom) as u32,
            paint: 0xa5c3_c3a5,
        },
    }
}

extern "C" {
    static __rb_menu_engine_stack_bottom: u8;
    static __rb_menu_engine_stack_top: u8;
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
