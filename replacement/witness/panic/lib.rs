//! The shared owned panic: the unit id in r0, the source line in r1, then `svc #SVC_IMMEDIATE; b .`. Stock's SVC
//! vector sends any nonzero immediate to `kernel_exception_dispatch` as class 2, whose record (`0x4004f118` /
//! `0x400df0d8`) then holds r0 and r1 in frame words 0 and 1. W2 takes an entry as an owned panic only when the
//! instruction before its saved pc is this `svc`, and then blinks the unit and line.
#![no_std]

use core::arch::asm;

/// Owned unit ids, the value of r0 in a panic's record. The lamp's frame has six bits for it: a unit from `SECOND_PAGE` on
/// panics as `SECOND_PAGE_MARK`.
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
    /// The witness stage's thunk at stock `cpu_stack_guard_tick`'s park; the line is the failing task id.
    StackGuard = 0x10,
    K9Scheduler = 0x11,
    K10Dispatcher = 0x12,
    /// The bounded waits' lamp codes, which halt nothing.
    WaitIrqVector = 0x13,
    WaitCriticalPair = 0x14,
    WaitSchedulerAcquire = 0x15,
    /// Stock's held one-word loops, by interrupt source; the line is the loop's place in `Replacement.Witness.HeldLoops`.
    HeldSource54 = 0x16,
    HeldSource57 = 0x17,
    HeldSource36 = 0x18,
    HeldSource102 = 0x19,
    HeldTask = 0x1a,
    /// The runtime-helper check's lamp frames, which halt nothing.
    HelperCheck = 0x1b,
    ThumbProbe = 0x1c,
    PropertyService = 0x1d,
    RecordStore = 0x1e,
    /// Root's separate image.
    SaclacRoot = 0x1f,
    /// Needs the witness bank with the 6-bit unit field.
    TimeServices = 0x20,
    /// The start of the time services; the line is `xm1_time_services`'s step and status.
    TimeStart = 0x21,
    SensorClocks = 0x22,
    SensorSupply = 0x23,
    /// Image 4's start-up phases; the line is `xm1_startup_services`'s step and detail.
    StartUp = 0x24,
    /// The message, handle and delay wrappers.
    KernelWrappers = 0x25,
    CalculationMessages = 0x26,
    LoaderServices = 0x27,
    FrameMeasurement = 0x28,
    ExposureMessages = 0x29,
    /// Task 34, the panel.
    PanelTask = 0x2a,
    SilentSound = 0x2b,
    FaceSearch = 0x2c,
    WindowConverter = 0x2d,
    DevelopmentDrivers = 0x2e,
    SerialPort = 0x30,
    Input = 0x31,
    Clocks = 0x32,
    Adc = 0x33,
    ClockChip = 0x34,
    Lamps = 0x35,
    Television = 0x36,
    Calendar = 0x37,
    KeySounds = 0x38,
    ImageInput = 0x39,
    ImageStatistics = 0x3a,
    ImageLevels = 0x3b,
    ImageOutputs = 0x3c,
    ImagePage11 = 0x3d,
    ImageParameters = 0x3e,
    TimerChannels = 0x41,
    /// Image 6's areas.
    LoadedAreas = 0x40,
    OutputTask = 0x42,
}

pub const SECOND_PAGE: u32 = 0x40;
/// r0 of a unit on the second page. r1 then holds the unit's number on the page above the line in steps of four, and r2 the
/// line.
pub const SECOND_PAGE_MARK: u32 = 0x3f;
const PAGED_LINE_BITS: u32 = 8;

/// Lines of `Unit::Witness` panics that are not source lines.
pub mod witness_line {
    /// The scheduled test terminal Task 28 takes once the witness trigger is due.
    pub const TEST_TERMINAL: u32 = 1;
    /// The same terminal after core 1's step ran in the bank.
    pub const CORE1_PROVEN: u32 = 2;
}

/// The panic's ARM svc immediate. No ARM svc in the boot ROM, the two boot records, the two loaders or images 4 to 6
/// carries it, and a Thumb svc's 8-bit immediate cannot.
pub const SVC_IMMEDIATE: u32 = 0x57_544e;

#[inline(always)]
pub fn halt(unit: Unit, line: u32) -> ! {
    let unit = unit as u32;
    if unit < SECOND_PAGE {
        unsafe { asm!("svc #{imm}", "b .", imm = const SVC_IMMEDIATE, in("r0") unit, in("r1") line, options(noreturn, nostack)) }
    }
    let paged = unit - SECOND_PAGE << PAGED_LINE_BITS | (line / 4).min((1 << PAGED_LINE_BITS) - 1);
    unsafe { asm!("svc #{imm}", "b .", imm = const SVC_IMMEDIATE, in("r0") SECOND_PAGE_MARK, in("r1") paged, in("r2") line, options(noreturn, nostack)) }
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
