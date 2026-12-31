//! Stock's lens limits and curve positions beside `xm1_saclac_config::limits` over Root's calls into stock.
//!
//! With `root_inputs` the calls are those of Root's `calibration_inputs.rs`.
//!
//! Each input is drawn apart from the others, so two exchanged inputs show. For each argument the probe also counts the
//! cases in which another value alone changes stock's result: an argument that never does was not tested.
#![no_std]

use xm1_saclac_config::limits::{self, Kind, LimitMode, LimitQuery, PositionQuery, Side, WordQuery};
use xm1_saclac_config::ports::RangeQuery;
use xm1_saclac_config::table::Step;
#[cfg(not(root_inputs))]
use xm1_saclac_search_bindings::calc::Derivations;
use xm1_saclac_shared::settings::Channel;
use xm1_saclac_shared::stock::{Guest, Stock};

/// The cases of a function's row, and in how many of them each argument is changed alone. The runner ends a row at 4,000,000 instructions.
const CASES: [(u32, u32); 6] = [(40, 20), (40, 20), (40, 20), (16, 7), (40, 20), (16, 6)];
const FUNCTIONS: [(u32, usize); 6] = [(0x74_9430, 3), (0x74_92ac, 10), (0x74_9e98, 6), (0x74_9fac, 7), (0x74_ab14, 6), (0x74_c568, 12)];
const ARGUMENTS: usize = 14;
/// Where the runner maps the configuration.
const CONFIGURATION: u32 = 0x200_0000;
const SETTINGS: (u32, u32) = (CONFIGURATION + 0x3e_0000, CONFIGURATION + 0x3f_6000);
const LOW_SETTINGS: (u32, u32) = (CONFIGURATION, CONFIGURATION + 0x1_0000);
/// What `calibration_inputs.rs` takes from the rest of Root.
#[cfg(root_inputs)]
mod stock {
    use xm1_saclac_shared::stock::Machine;

    #[derive(Clone, Copy)]
    pub(crate) struct ControlDistance(pub(crate) i16);
    pub struct ControlDistanceLimit(pub i32);
    pub fn control_distance_limit(machine: &impl Machine) -> ControlDistanceLimit { ControlDistanceLimit(machine.enter(0x100_5700, &[]) as i32) }

    pub mod acquisition {
        #[repr(align(4))]
        pub(crate) struct Aligned<const N: usize>(pub(crate) [u8; N]);
        impl<const N: usize> core::ops::Deref for Aligned<N> {
            type Target = [u8];
            fn deref(&self) -> &[u8] { &self.0 }
        }
        impl<const N: usize> core::ops::DerefMut for Aligned<N> {
            fn deref_mut(&mut self) -> &mut [u8] { &mut self.0 }
        }
    }
}
#[cfg(root_inputs)]
#[allow(dead_code)]
#[path = "../src/calibration_inputs.rs"]
mod calibration_inputs;

const CURVE_POINTS: u32 = 101;
/// The channels' curves, `CURVE_POINTS` halfwords each, and the axis behind them.
const CURVES: (u32, u32) = (0x40a6_c7ec, 0x40a7_19f8);
const DISABLED: u32 = 0x3e_0009;

type Arguments = [u32; ARGUMENTS];
type Results = [u32; 3];

fn draw(index: u32) -> u32 {
    let mut word = index.wrapping_mul(0x9e37_79b9) ^ 0x2545_f491;
    for (left, right) in [(13, 17), (5, 11)] {
        word ^= word << left;
        word ^= word >> right;
    }
    word
}

unsafe fn call<const N: usize>(entry: usize, given: [u32; N]) -> u32 {
    let mut a = [0; ARGUMENTS];
    a[..N].copy_from_slice(&given);
    let entry: extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32) -> u32 = core::mem::transmute(entry);
    entry(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9], a[10], a[11], a[12], a[13])
}

unsafe fn set(key: u32, value: u8) { ((CONFIGURATION + key) as *mut u8).write_volatile(value) }

/// Applied to the drawn settings: stock takes many branches only for a setting of 0, 1, 2 or 3.
const MASKS: [u32; 3] = [u32::MAX, 0x0303_0303, 0x0101_0101];

/// Fills the settings and gives every channel a falling curve.
unsafe fn stage(seed: u32, mask: u32) {
    (0x96_ca50 as *mut u32).write_volatile(CONFIGURATION);
    for (at, (low, high)) in [LOW_SETTINGS, SETTINGS].into_iter().enumerate() {
        let mut word = draw(seed ^ (at as u32) << 20) | 1;
        for address in (low..high).step_by(4) {
            word = word.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            (address as *mut u32).write_volatile((word ^ word >> 16) & mask);
        }
    }
    set(DISABLED, 0);
    set(COUNT, CHANNELS as u8);
    let (mut level, mut left) = (0i16, 0);
    for address in (CURVES.0..CURVES.1).step_by(2) {
        let word = draw(seed ^ address);
        if left == 0 { (level, left) = (9000 + (word >> 20) as i16, CURVE_POINTS); }
        level -= 40 + (word & 0x7f) as i16;
        left -= 1;
        (address as *mut i16).write_volatile(level);
    }
}

/// The adjustment key of the channel count.
const COUNT: u32 = 0x3e_0f80;
const CHANNELS: u32 = 5;

/// One input of `function`, every argument from its own range.
fn input(function: usize, index: u32) -> Arguments {
    let part = |at: u32, count: u32| draw(index.wrapping_mul(31) ^ at.wrapping_mul(0x0101_0101)) % count;
    let level = |at| (part(at, 16000) as i32 - 8000) as u32;
    let mut a = [0; ARGUMENTS];
    match function {
        0 => a[..3].copy_from_slice(&[part(0, CHANNELS), part(1, 12), part(2, 4000)]),
        1 => a[..10].copy_from_slice(&[
            part(0, CHANNELS), part(1, 12), part(2, 3000), 1 + part(3, 900), part(4, 6000), part(5, 3000),
            part(6, 2), part(7, 2), part(8, 14), part(9, 3),
        ]),
        2 => a[..6].copy_from_slice(&[level(0), part(1, CHANNELS), part(2, 12), part(3, 0x100), part(4, 3), part(5, 3)]),
        3 => a[..7].copy_from_slice(&[level(0), part(1, CHANNELS), part(2, 0x1_0000), part(3, 12), part(4, 0x100), part(5, 3), part(6, 3)]),
        4 => a[..6].copy_from_slice(&[level(0), part(1, CHANNELS), part(2, 12), part(3, 0x100), part(4, 3), part(5, 3)]),
        _ => a[..12].copy_from_slice(&[
            part(0, CHANNELS), part(1, 12), part(2, 40), part(3, 3), part(4, 2), part(5, 0x100),
            part(6, 2), part(7, 2), part(8, 12), part(9, 2), part(10, 2), part(11, 3),
        ]),
    }
    a
}

unsafe fn stock(function: usize, a: &Arguments) -> Results {
    let mut out: Results = [0; 3];
    let at = out.as_mut_ptr() as u32;
    match function {
        0 => out[0] = call(0x74_9430, [a[0], a[1], a[2]]) & 0xffff,
        1 => {
            let mut scaled = [0u16; 2];
            let limit = call(0x74_92ac, [a[0], a[1], a[2], a[3], a[4], a[5], scaled.as_mut_ptr() as u32, a[6], a[7], a[8], a[9]]);
            out = [u32::from(scaled[0]), limit, 0];
        }
        2 => { call(0x74_9e98, [at, a[0], a[1], a[2], a[3], a[4], a[5]]); }
        3 => { call(0x74_9fac, [at, a[0], a[1], a[2], a[3], a[4], a[5], a[6]]); }
        4 => out[0] = call(0x74_ab14, [a[0], a[1], a[2], a[3], a[4], a[5]]),
        _ => { call(0x74_c568, [a[0], a[1], a[2], a[3], a[4], a[5], at, at + 2, a[6], a[7], a[8], a[9], a[10], a[11]]); }
    }
    core::hint::black_box(&mut out);
    out
}

#[no_mangle]
#[inline(never)]
fn xm1_owned(function: usize, a: &Arguments) -> Results {
    let machine = Guest;
    let area = Stock::new(Guest);
    let channel = |at: usize| Channel(a[at] as i32);
    let words = |value: limits::CurvePositions| [value.centre, value.lower, value.upper];
    #[cfg(not(root_inputs))]
    let mut ports = Derivations::new(&machine);
    #[cfg(root_inputs)]
    let mut ports = calibration_inputs::Native(&machine, &area);
    match function {
        0 => [u32::from(limits::scaled_value(&mut ports, channel(0), a[1], a[2])), 0, 0],
        1 => {
            let mode = match a[9] { 2 => LimitMode::Uncapped, 1 => LimitMode::Bounded { upper: a[4] as i16, lower: a[5] as i16 }, _ => LimitMode::Capped };
            let (scaled, limit) = limits::selected_limit(&area, &mut ports, LimitQuery {
                channel: channel(0), first: a[1], value: a[2], divisor: a[3], mode,
                kind: if a[6] == 0 { Kind::First } else { Kind::Second }, side: if a[7] == 1 { Side::One } else { Side::Other }, limit_mode: a[8],
            });
            [u32::from(scaled), limit, 0]
        }
        2 => words(limits::curve_positions(&area, &mut ports, a[0] as i16, channel(1), PositionQuery { first: a[2], export_first: a[3], direction_mode: a[4], export_second: a[5] })),
        3 => limits::interpolated_curve_positions(&area, &mut ports, a[0] as i16, channel(1), a[2],
            PositionQuery { first: a[3], export_first: a[4], direction_mode: a[5], export_second: a[6] }).map_or([0; 3], words),
        4 => [limits::channel_step_word(&area, &mut ports, WordQuery {
            level: a[0] as i16, channel: channel(1), step: Step(a[2]), export_first: a[3], export_second: a[4], direction_mode: a[5] }) as u32, 0, 0],
        _ => {
            #[repr(align(4))]
            struct Range([u8; 4]);
            let mut range = Range([0; 4]);
            #[cfg(not(root_inputs))]
            let at = 0;
            #[cfg(root_inputs)]
            let at = range.0.as_mut_ptr() as u32;
            #[cfg(not(root_inputs))]
            { ports.range = Some(&mut range.0); }
            limits::lens_range(&mut ports, RangeQuery([a[0], a[1], a[2], a[3], a[4], a[5], at, if at == 0 { 0 } else { at + 2 }, a[6], a[7], a[8], a[9], a[10], a[11]]));
            core::hint::black_box(&mut range);
            [u32::from_le_bytes(range.0), 0, 0]
        }
    }
}

#[repr(C)]
pub struct Report {
    function: u32,
    compared: u32,
    different: u32,
    /// The first input that gave two results, and both; or the arguments no other value of which changed stock's result.
    case: u32,
    stock: Results,
    owned: Results,
    untested: u32,
}

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { function: 0, compared: 0, different: 0, case: 0, stock: [0; 3], owned: [0; 3], untested: 0 };

/// Row `r` is function `r % 6` on the settings of seed `r`.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(row: u32) -> u32 {
    let report = &mut *(&raw mut XM1_REPORT);
    let function = row as usize % FUNCTIONS.len();
    // The runner has no VFP arithmetic, which Root's scales for 0x749430 use.
    #[cfg(root_inputs)]
    let function = function.max(1);
    let (entry, arguments) = FUNCTIONS[function];
    report.function = entry;
    stage(draw(row), MASKS[row as usize / FUNCTIONS.len() % MASKS.len()]);
    let (cases, changed_cases) = CASES[function];
    let mut effective = 0u32;
    for case in 0..cases {
        let given = input(function, case + row * cases);
        let expected = stock(function, &given);
        let found = xm1_owned(function, &given);
        if expected != found {
            if report.different == 0 { (report.case, report.stock, report.owned) = (case, expected, found); }
            report.different += 1;
        }
        report.compared += 1;
        if case >= changed_cases { continue; }
        let other = input(function, !case);
        for at in 0..arguments {
            if effective >> at & 1 != 0 { continue; }
            let mut changed = given;
            changed[at] = other[at];
            let result = stock(function, &changed);
            if result != expected { effective |= 1 << at; }
            if xm1_owned(function, &changed) != result {
                if report.different == 0 { (report.case, report.stock, report.owned) = (0x100 * (at as u32 + 1) + case, result, [at as u32, given[at], changed[at]]); }
                report.different += 1;
            }
            report.compared += 1;
        }
    }
    report.untested = !effective & ((1 << arguments) - 1);
    FUNCTIONS.len() as u32
}

/// What the panic handler of `record_store` calls.
#[cfg(root_inputs)]
#[no_mangle]
extern "C" fn rb_unit_panic_enter() { loop {} }
#[cfg(root_inputs)]
#[no_mangle]
extern "C" fn rb_unit_panic() { loop {} }

#[cfg(not(root_inputs))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }
