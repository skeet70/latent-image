//! Stock's frame and exposure functions beside ours.
#![no_std]

use xm1_exposure::{stock, timing::{self, ClockSelection, LineEighths, ScanClock, Stops}};
use xm1_saclac_profile_geometry::profile::ProfileHandle;

type Results = [u32; 4];

/// The value is the address of stock's function.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u32)]
enum Function {
    ResetMode = 0x1003704,
    HighestRate = 0x1003860,
    NearestLine = 0x1003518,
    FrameLength = 0x10058ec,
    ShutterPlace = 0x1005c34,
    FrameSpan = 0x1005d0c,
    ExposureLength = 0x1003884,
    LinePlace = 0x100398c,
    ScanRatio = 0x1007d94,
    ScanRate = 0x1007ce0,
    FrameTime = 0x1005f60,
    GainCode = 0x1006360,
    ReachedGain = 0x10065fc,
    OutputLevel = 0x1004618,
}

const COHORT: [(Function, u32); 14] = [
    (Function::ResetMode, MODES), (Function::HighestRate, MODES), (Function::NearestLine, 2000), (Function::FrameLength, 20 * MODES),
    (Function::ShutterPlace, 1200), (Function::FrameSpan, 40 * MODES), (Function::ExposureLength, 24 * MODES), (Function::LinePlace, 40 * MODES),
    (Function::ScanRatio, 12 * SCANS), (Function::ScanRate, 12 * SCANS), (Function::FrameTime, 20 * MODES),
    (Function::GainCode, 5 * MODES), (Function::ReachedGain, 4 * MODES), (Function::OutputLevel, 40),
];

const MODES: u32 = 36;
const SCANS: u32 = 3 * 6;
/// Written before a call: stock leaves some results alone.
const UNTOUCHED: u32 = 0x5a5a_5a5a;

fn draw(index: u32) -> u32 {
    let mut word = index.wrapping_mul(0x9e37_79b9) ^ 0x2545_f491;
    for (left, right) in [(13, 17), (5, 11)] {
        word ^= word << left;
        word ^= word >> right;
    }
    word
}

static mut CONFIGURATION: [u8; 0x7000] = [0; 0x7000];

/// Draws the configuration words, the sensor's line count and the current scan of one input.
unsafe fn stage(function: Function, index: u32) {
    let bank = &raw mut CONFIGURATION as *mut u8;
    let put = |at: usize, word: u16| for (offset, byte) in word.to_le_bytes().into_iter().enumerate() { bank.add(at + offset).write_volatile(byte); };
    put(0x1acc, draw(index) as u16 >> (index % 16));
    put(0x1af2, if index % 3 == 0 { 0x8000 } else { draw(!index) as u16 });
    put(0x1bb9, draw(index ^ 0x55aa) as u16 >> (index % 7));
    let scans = if matches!(function, Function::ScanRatio | Function::ScanRate) { 0x6d17..0x6d84 } else { 0..0 };
    for (order, at) in scans.step_by(2).enumerate() {
        let word = draw(index.wrapping_add(order as u32 * 7919)) as u16 >> (index % 13);
        // Stock traps on a rate over 0; the ratio takes 0 for 1.
        put(at, if function == Function::ScanRatio && index % 11 == 0 { 0 } else { word | 1 });
    }
    if matches!(function, Function::GainCode | Function::ReachedGain) {
        put(0x1900, 400 + draw(index) as u16 % 500);
        put(0x1a7b, (draw(!index) as u16 % 200).wrapping_sub(100));
        put(0x2a81, if index % 3 == 0 { draw(index ^ 0x77) as u16 } else { draw(index ^ 0x77) as u16 % 0x800 });
        (0x16f_8558 as *mut u32).write_volatile(index % MODES);
    }
    (0x16f_8654 as *mut u32).write_volatile(draw(index));
    (0x96_ca50 as *mut u32).write_volatile(&raw const CONFIGURATION as u32);
    (0x16f_8f26 as *mut u16).write_volatile(draw(index ^ 0x1234) as u16);
    (0x16f_8658 as *mut u32).write_volatile(index % SCANS / 6);
    (0x16f_8664 as *mut u8).write_volatile((index % 6) as u8);
}

/// The arguments of one call.
fn arguments(function: Function, index: u32) -> [u32; 4] {
    let mode = index % MODES;
    match function {
        Function::NearestLine | Function::ShutterPlace => [draw(index) >> (index % 32), 0, 0, 0],
        Function::ExposureLength => {
            let parts = if index % 5 == 0 { draw(index) as u8 } else { 8 };
            let speed = if index % 2 == 0 { draw(!index) as i32 % 1600 } else { draw(!index) as i32 % 25_600 };
            [index / MODES % 5, mode, parts as u32, speed as u32]
        }
        Function::LinePlace => [mode, draw(index) >> (index % 32), draw(!index) & 0xffff, index % 8],
        Function::ScanRatio => [index % SCANS / 6, index % 6, 0, 0],
        // Below a 65,536th of the base stock takes the logarithm of 0 from its stack.
        Function::GainCode | Function::ReachedGain => [(draw(index ^ 0x99) as i32 % 1000 + 700) as u32, mode, 0, 0],
        _ => [mode, 0, 0, 0],
    }
}

unsafe fn stock(function: Function, [a, b, c, d]: [u32; 4]) -> Results {
    let mut out = [UNTOUCHED; 4];
    let at = function as usize;
    let [first, second, third, fourth] = out.each_mut().map(|word| word as *mut u32);
    match function {
        Function::ResetMode | Function::HighestRate => {
            let entry: unsafe extern "C" fn(u32) -> u32 = core::mem::transmute(at);
            [entry(a), 0, 0, 0]
        }
        Function::ScanRatio => {
            let entry: unsafe extern "C" fn(u32, u32) -> u32 = core::mem::transmute(at);
            [entry(a, b), 0, 0, 0]
        }
        Function::GainCode => {
            let entry: unsafe extern "C" fn(i32, *mut u16, *mut u8) = core::mem::transmute(at);
            let (mut code, mut flag) = (0u16, 0xffu8);
            entry(a as i32, &mut code, &mut flag);
            [code as u32, flag as u32, 0, 0]
        }
        Function::ReachedGain => {
            let entry: unsafe extern "C" fn(i32, *mut u16) = core::mem::transmute(at);
            let mut gain = [0xffffu16; 2];
            entry(a as i32, gain.as_mut_ptr());
            [gain[0] as u32, gain[1] as u32 & 0xff, 0, 0]
        }
        Function::ScanRate | Function::OutputLevel => {
            let entry: unsafe extern "C" fn() -> u32 = core::mem::transmute(at);
            [entry(), 0, 0, 0]
        }
        Function::NearestLine => {
            let entry: unsafe extern "C" fn(u32, *mut u32) = core::mem::transmute(at);
            out[0] = a;
            entry(0, first);
            [out[0], 0, 0, 0]
        }
        Function::FrameLength | Function::FrameTime => {
            let entry: unsafe extern "C" fn(u32, *mut u32) -> u32 = core::mem::transmute(at);
            let status = entry(a, first);
            [status, out[0], 0, 0]
        }
        Function::ShutterPlace => {
            let entry: unsafe extern "C" fn(u32, *mut u16, *mut u16, *mut u16, *mut u16, *mut i16) = core::mem::transmute(at);
            let (mut words, mut eighth) = ([0u16; 4], 0i16);
            let [start, offset, margin, line] = words.each_mut().map(|word| word as *mut u16);
            entry(a, start, offset, margin, line, &mut eighth);
            [words[0] as u32 | (words[1] as u32) << 16, words[2] as u32 | (words[3] as u32) << 16, eighth as u32, 0]
        }
        Function::FrameSpan => {
            let entry: unsafe extern "C" fn(u32, u32, *mut u32, *mut u32) -> u32 = core::mem::transmute(at);
            entry(a, 0, first, second);
            [out[0], out[1], 0, 0]
        }
        Function::ExposureLength => {
            let entry: unsafe extern "C" fn(u32, u32, u32, i32) -> u32 = core::mem::transmute(at);
            [entry(a, b, c, d as i32), 0, 0, 0]
        }
        Function::LinePlace => {
            let entry: unsafe extern "C" fn(u32, u32, u32, u32, *mut u32, *mut u32, *mut u32, *mut u32) = core::mem::transmute(at);
            entry(a, b, c, d, first, second, third, fourth);
            out
        }
    }
}

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_owned(function: Function, &[a, b, c, d]: &[u32; 4], out: &mut Results) {
    let (exposure, mode) = (stock::timing(), ProfileHandle(a));
    *out = match function {
        Function::ResetMode => [exposure.reset_mode(mode).0 as u32, 0, 0, 0],
        Function::HighestRate => [exposure.highest_rate(mode), 0, 0, 0],
        Function::NearestLine => [timing::nearest_line(LineEighths(a)).0, 0, 0, 0],
        Function::FrameLength => exposure.frame_length(mode, stock::programmed_lines).map_or([0x84, UNTOUCHED, 0, 0], |frame| [0, frame.0, 0, 0]),
        Function::ShutterPlace => {
            let place = exposure.shutter_place();
            [place.start as u32 | (place.offset as u32) << 16, place.margin as u32 | (place.line as u32) << 16, place.eighth as u32, 0]
        }
        Function::FrameSpan => exposure.frame_span(mode, stock::programmed_lines).map_or([UNTOUCHED, UNTOUCHED, 0, 0], |span| [span.frame.0, span.within.0, 0, 0]),
        Function::ExposureLength => [exposure.exposure_length(ClockSelection(a), ProfileHandle(b), c as u8, Stops(d as i16)), 0, 0, 0],
        Function::LinePlace => {
            let [first, second] = [b, d.wrapping_add(c << 3)].map(|time| exposure.line_place(mode, LineEighths(time)));
            [first.line, first.clock, second.line, second.clock]
        }
        Function::ScanRatio => [exposure.scan_ratio(ScanClock { row: a, column: b }), 0, 0, 0],
        Function::ScanRate => [exposure.scan_rate(stock::current_scan()), 0, 0, 0],
        Function::FrameTime => exposure.frame_time(mode, stock::programmed_lines).map_or([0x85, UNTOUCHED, 0, 0], |time| [0, time, 0, 0]),
        Function::GainCode => [exposure.gain_code(stock::current_mode(), Stops(a as i16)).0 as u32, 0, 0, 0],
        Function::ReachedGain => [exposure.reached_gain(stock::current_mode(), Stops(a as i16)) as u32, 0, 0, 0],
        Function::OutputLevel => [stock::output_level(), 0, 0, 0],
    };
}

#[repr(C)]
pub struct Report {
    function: u32,
    compared: u32,
    different: u32,
    /// The first input that gave two results, and both.
    input: [u32; 2],
    stock: Results,
    owned: Results,
}

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { function: 0, compared: 0, different: 0, input: [0; 2], stock: [0; 4], owned: [0; 4] };

/// Returns the size of the cohort.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(row: u32) -> u32 {
    if let Some(&(function, inputs)) = COHORT.get(row as usize) {
        let report = &mut *(&raw mut XM1_REPORT);
        report.function = function as u32;
        for index in 0..inputs {
            stage(function, index);
            let arguments = arguments(function, index);
            let expected = stock(function, arguments);
            let mut found = [0; 4];
            xm1_owned(function, &arguments, &mut found);
            if expected != found {
                if report.different == 0 { (report.input, report.stock, report.owned) = ([index, arguments[0]], expected, found); }
                report.different += 1;
            }
            report.compared += 1;
        }
    }
    COHORT.len() as u32
}

extern "C" {
    /// Undefined: the link fails when a panic can be reached.
    fn xm1_no_panic_is_reachable() -> !;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
