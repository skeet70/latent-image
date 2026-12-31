//! The owner's settings in the camera: read from the card before the first screen, noted at each commit, and written back.
//! It shares stock's application task, 1, and media task, 28.
#![no_std]

mod application;
mod bank;
mod camera;
mod card;
mod message;

use xm1_settings_keeper::Desk;

static DESK: Desk = Desk::new();

/// The emulator stops at the undefined instruction.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
