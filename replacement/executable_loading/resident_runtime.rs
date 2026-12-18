#![no_std]

extern crate xm1_executable_loading;
extern crate xm1_loading_policy;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
