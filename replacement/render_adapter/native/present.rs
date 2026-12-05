#![no_std]
#![no_main]

extern crate menu_engine;
#[path = "../present.rs"]
mod present;

core::arch::global_asm!(include_str!("../entry.S"), options(raw));
core::arch::global_asm!(include_str!("bank_calls.S"), options(raw));

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop { core::hint::spin_loop(); } }
