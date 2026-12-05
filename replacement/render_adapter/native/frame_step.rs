#![no_std]
#![no_main]

extern crate render_commands;
#[path = "../frame.rs"]
mod frame;

core::arch::global_asm!(concat!(include_str!("../entry.S"), include_str!("../frame.S")), options(raw));

/// The sysroot's `__aeabi_fcmpgt` moves its operands through VFP registers, which the native runner refuses; the
/// render's result floor compare (`render_stage`) is the frame step's only float operation.
#[no_mangle]
pub extern "C" fn __aeabi_fcmpgt(a: u32, b: u32) -> i32 {
    fn ordered(bits: u32) -> Option<i32> {
        let magnitude = bits & 0x7fff_ffff;
        if magnitude > 0x7f80_0000 { return None; }
        Some(if bits & 0x8000_0000 != 0 { -(magnitude as i32) } else { magnitude as i32 })
    }
    match (ordered(a), ordered(b)) {
        (Some(a), Some(b)) => i32::from(a > b),
        _ => 0,
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop { core::hint::spin_loop(); } }
