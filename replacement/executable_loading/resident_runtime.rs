#![no_std]

extern crate xm1_executable_loading;
extern crate xm1_loading_policy;

#[cfg(loading_resident_controls)]
#[path = "resident_wait_fixture.rs"]
mod fixture;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
