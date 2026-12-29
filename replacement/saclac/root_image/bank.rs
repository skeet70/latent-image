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

/// Enters the placed render unit's terminal path as `record_store`'s handler does; that one is off under the same cfg.
#[cfg(xm1_root_panic)]
#[allow(unsafe_code)]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    unsafe extern "C" {
        fn rb_unit_panic_enter();
        fn rb_unit_panic(location: *const u8, line: u32, column: u32) -> !;
    }
    unsafe { rb_unit_panic_enter() };
    match info.location() {
        Some(at) => unsafe { rb_unit_panic(core::ptr::from_ref(at).cast(), at.line(), at.column()) },
        None => unsafe { rb_unit_panic(usize::MAX as *const u8, 0, 0) },
    }
}
