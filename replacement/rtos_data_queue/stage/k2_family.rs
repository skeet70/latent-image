//! K2: the owned data-queue and fixed-pool stage adapters of one domain in one link.
#![no_std]

extern crate xm1_k2_data_queue as _;
extern crate xm1_k2_fixed_pool as _;

#[cfg(target_arch = "arm")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
