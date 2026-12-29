//! Image 4's string, memory, decimal and integer-divide helpers at their stock entries.
//!
//! An owned body keeps every register its stock twin keeps, r1-r3 and r12 included, and ends with stock's values in
//! the ones it writes and in the flags. `contract.json` names the exceptions.
#![no_std]
#![no_builtins]

use core::panic::PanicInfo;

/// One template line, and the line the `mutants` image has in its place.
#[cfg(not(feature = "mutants"))]
macro_rules! seeded {
    ($owned:literal, $mutant:literal) => {
        $owned
    };
}
#[cfg(feature = "mutants")]
macro_rules! seeded {
    ($owned:literal, $mutant:literal) => {
        $mutant
    };
}

mod decimal;
mod divide;
mod memory;
mod string;
mod string16;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {}
}
