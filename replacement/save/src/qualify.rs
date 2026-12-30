#![no_std]
#![allow(unexpected_cfgs)]

#[path = "lib.rs"]
mod save;

#[cfg(xm1_freestanding)]
unsafe extern "C" {
    /// Defined nowhere: the link fails while any panic of this image is reachable.
    fn xm1_no_panic_is_reachable() -> !;
}

#[cfg(xm1_freestanding)]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { xm1_no_panic_is_reachable() }
}
