//! The order of a picture's operations alone, for its suite.
#![no_std]

#[path = "src/pipeline/picture_order.rs"]
mod picture_order;
#[allow(dead_code)]
#[path = "src/pipeline/picture_order_stock.rs"]
mod picture_order_stock;
#[allow(dead_code)]
#[path = "src/pipeline/shared.rs"]
mod shared;

unsafe extern "C" {
    /// Defined nowhere: the link fails while any panic of this image is reachable.
    fn xm1_no_panic_is_reachable() -> !;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { xm1_no_panic_is_reachable() }
}
