#![no_std]

extern crate modal_runtime;
extern crate render_adapter;

#[panic_handler]
fn panic(_information: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
