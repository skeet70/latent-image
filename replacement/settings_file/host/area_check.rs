//! The firmware's check of sector 0 for the card tool.
#![no_std]

use xm1_settings_file::area::{leaves_the_area_free, SectorPage};

/// # Safety
///
/// `sector` points to 512 readable bytes.
#[no_mangle]
pub unsafe extern "C" fn xm1_leaves_the_area_free(sector: *const SectorPage) -> u8 {
    // SAFETY: the caller's contract.
    u8::from(leaves_the_area_free(unsafe { &*sector }))
}

/// The prebuilt `core` names it, though nothing here unwinds.
#[no_mangle]
extern "C" fn rust_eh_personality() {}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    extern "C" {
        fn abort() -> !;
    }
    // SAFETY: `abort` of the C library takes nothing and does not return.
    unsafe { abort() }
}
