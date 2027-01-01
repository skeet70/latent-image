//! The questions about the pictures alone, for their suite.
#![no_std]

#[allow(dead_code)]
#[path = "../src/pipeline/picture_order.rs"]
mod picture_order;
#[allow(dead_code)]
#[path = "../src/pipeline/picture_order_stock.rs"]
mod picture_order_stock;
#[path = "../src/pipeline/pictures.rs"]
mod pictures;
#[path = "../src/pipeline/exposure_request.rs"]
mod exposure_request;
#[path = "../src/pipeline/frame_arrival.rs"]
mod frame_arrival;
#[path = "../src/pipeline/frame_buffers.rs"]
mod frame_buffers;
#[path = "../src/pipeline/messages.rs"]
mod messages;
#[path = "../src/pipeline/steps.rs"]
mod steps;
#[path = "../src/pipeline/new_picture.rs"]
mod new_picture;
#[path = "../src/pipeline/operation_start.rs"]
mod operation_start;
#[path = "../src/pipeline/notices.rs"]
mod notices;
#[allow(dead_code)]
#[path = "../src/pipeline/shared.rs"]
mod shared;

unsafe extern "C" {
    /// Defined nowhere: the link fails while any panic of this image is reachable.
    fn xm1_no_panic_is_reachable() -> !;
}


#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { xm1_no_panic_is_reachable() }
}
