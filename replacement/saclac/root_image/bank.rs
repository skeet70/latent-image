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

/// Enters the placed render unit's terminal path as `record_store`'s handler does; that one is off under the same cfg.
/// `rb_unit_panic_record`'s first word is `call_into_core`'s address and its column 0.
#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn rb_unit_panic_enter();
        fn rb_unit_panic(site: usize, line: u32, column: u32) -> !;
    }
    unsafe {
        rb_unit_panic_enter();
        rb_unit_panic(call_into_core(), info.location().map_or(0, |at| at.line()), 0)
    }
}
