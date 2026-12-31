#![no_std]
#![deny(unsafe_code)]

//! Root alone: machine 0's dispatcher, router and driver over `xm1_saclac_root`, without the kernel, display, file and
//! menu units of the composed bank (`../src/lib.rs`).

#[path = "../src/engine.rs"]
pub mod engine;
#[path = "../src/driver.rs"]
pub mod driver;
#[path = "../src/stock.rs"]
#[allow(unsafe_code)]
pub mod stock;
#[path = "../src/task_stack.rs"]
#[allow(unsafe_code)]
mod task_stack;
#[cfg(xm1_c1)]
#[path = "../src/c1.rs"]
#[allow(unsafe_code)]
mod c1;
#[allow(unsafe_code)]
mod switch_off;

/// The first return address on the frame chain outside `core`'s text (`core-text.sh`). A frame is the caller's frame
/// pointer, then the return address.
#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
#[inline(always)]
fn call_into_core() -> usize {
    unsafe extern "C" {
        static __core_text_start: u8;
        static __core_text_end: u8;
    }
    let core = (&raw const __core_text_start).addr()..(&raw const __core_text_end).addr();
    let mut frame: *const [usize; 2];
    unsafe {
        #[cfg(xm1_root_thumb)]
        core::arch::asm!("mov {}, r7", out(reg) frame, options(nomem, nostack, preserves_flags));
        #[cfg(not(xm1_root_thumb))]
        core::arch::asm!("mov {}, r11", out(reg) frame, options(nomem, nostack, preserves_flags));
        loop {
            let [caller, address] = frame.read();
            // A call that does not return can end its function.
            if !core.contains(&(address - 2)) { return address & !1; }
            frame = caller as *const [usize; 2];
        }
    }
}

#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
pub(crate) fn fatal<const UNIT: u32>(line: u32) -> ! {
    // The witness bank this image is staged over sends five unit bits, and the stage tool cannot read a unit through
    // `xm1_root_fatal`.
    const { assert!(UNIT < 0x20) }
    unsafe extern "C" { fn xm1_root_fatal(unit: u32, line: u32) -> !; }
    switch_off::on_panic(fatal::<UNIT> as fn(u32) -> ! as usize, line, false);
    unsafe { xm1_root_fatal(UNIT, line) }
}

/// Stops at `line` of Root's own code.
#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
#[no_mangle]
extern "C" fn xm1_root_halt(line: u32) -> ! { fatal::<{ xm1_witness_panic::Unit::SaclacRoot as u32 }>(line) }

/// Whether the caller runs in an interrupt handler or with IRQ masked, where no task can park.
#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
fn masked_or_handler() -> bool {
    const IRQ_NESTING: *const u32 = 0x4005_45a4 as *const u32;
    const IRQ_MASKED: u32 = 0x80;
    let status: u32;
    unsafe {
        core::arch::asm!("mrs {}, cpsr", out(reg) status, options(nomem, nostack, preserves_flags));
        status & IRQ_MASKED != 0 || IRQ_NESTING.read_volatile() != 0
    }
}

/// The first panic of a task: what USB reads, and domain B's exception record, from which core 0's leaf repeats a lamp
/// frame while the camera runs. Class 5 with a site whose bit 0 is clear is this panic
/// (`Replacement.Witness.Decode`). Returns when the kernel refuses the sleep.
#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
fn record_and_park(site: usize, line: u32) {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
    #[repr(C)]
    struct Record { count: AtomicU32, site: AtomicU32, line: AtomicU32 }
    const EXCEPTION_CLASS: *mut u32 = 0x400d_f0d8 as *mut u32;
    const EXCEPTION_PC: usize = 0x40 / 4;
    const SOFTWARE: u32 = 5;
    const PARK_MS: u32 = 1000;
    unsafe extern "C" {
        static XM1_ROOT_PANIC: Record;
        fn xm1_root_sleep(milliseconds: u32) -> u32;
    }
    unsafe {
        if XM1_ROOT_PANIC.count.fetch_add(1, Relaxed) == 0 {
            XM1_ROOT_PANIC.site.store(site as u32, Relaxed);
            XM1_ROOT_PANIC.line.store(line, Relaxed);
            if EXCEPTION_CLASS.read_volatile() == 0 {
                EXCEPTION_CLASS.add(EXCEPTION_PC).write_volatile(site as u32);
                EXCEPTION_CLASS.write_volatile(SOFTWARE);
            }
        }
        while xm1_root_sleep(PARK_MS) == 0 {}
    }
}

/// A task that can sleep parks and the rest of the camera runs on. Elsewhere the witness stops it and blinks the unit and
/// line.
#[cfg(xm1_root_panic)]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    let line = info.location().map_or(0, |at| at.line());
    let (site, parks) = (call_into_core(), !masked_or_handler());
    switch_off::on_panic(site, line, parks);
    if parks { record_and_park(site, line); }
    fatal::<{ xm1_witness_panic::Unit::SaclacRoot as u32 }>(line)
}
