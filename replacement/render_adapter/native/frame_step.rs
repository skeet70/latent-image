#![no_std]
#![no_main]

extern crate render_commands;
#[path = "../frame.rs"]
mod frame;

core::arch::global_asm!(concat!(include_str!("../entry.S"), include_str!("../frame.S")), options(raw));

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop { core::hint::spin_loop(); } }
