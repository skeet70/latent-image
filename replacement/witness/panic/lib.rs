//! The shared owned panic: the unit id in r0, the source line in r1, then `svc #0x1010; b .` as stock
//! `kernel_supervisor_trap` (`0x43604`). Stock's SVC vector sends it to `kernel_exception_dispatch` as class 2, whose
//! record (`0x4004f118` / `0x400df0d8`) then holds r0 and r1 in frame words 0 and 1, and W2 blinks them.
#![no_std]

use core::arch::asm;

/// Owned unit ids, the value of r0 in a panic's record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Unit {
    DisplayScanout = 0x01,
    DisplayScanoutS2Bank = 0x02,
    FileServiceCold = 0x03,
    RtosTimer = 0x04,
    RtosDataQueue = 0x05,
    RtosObjectsK4 = 0x06,
    RtosObjectsK5 = 0x07,
    RtosSchedulerS3d = 0x08,
    K7aTasks = 0x09,
    K7bS3d = 0x0a,
    K7cRecords = 0x0b,
    K8Cyclic = 0x0c,
    Core1Regions = 0x0d,
    C1Telemetry = 0x0e,
    Witness = 0x0f,
}

/// Lines of `Unit::Witness` panics that are not source lines.
pub mod witness_line {
    /// The scheduled test terminal Task 28 takes once the witness trigger is due.
    pub const TEST_TERMINAL: u32 = 1;
}

#[inline(always)]
pub fn halt(unit: Unit, line: u32) -> ! {
    unsafe { asm!("svc #0x1010", "b .", in("r0") unit as u32, in("r1") line, options(noreturn, nostack)) }
}

/// Defines the crate's `#[panic_handler]` as `halt(unit, line of the panic)`.
#[macro_export]
macro_rules! panic_handler {
    ($unit:expr) => {
        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
            $crate::halt($unit, info.location().map_or(0, |location| location.line()))
        }
    };
}
