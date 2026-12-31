//! Stock's radial table (0xedc2f0) beside Root's calls into the radial model.
#![no_std]

use xm1_saclac_profile_geometry::ports::{RadialBuffer, RadialGeometry};
use xm1_saclac_shared::stock::Guest;

mod geometry {
    pub struct Stages<M> { pub machine: M }
    pub struct GeometryBindings<M, P, I> { pub stages: Stages<M>, pub others: core::marker::PhantomData<(P, I)> }
}
#[path = "../src/stock/geometry_radial.rs"]
mod geometry_radial;

const PROFILES: u32 = 36;
const SIZES: [(u32, u32); 10] = [(424, 640), (480, 640), (720, 1280), (1080, 1920), (1280, 1920), (3264, 4896), (640, 424), (1000, 1000), (0, 640), (480, 0)];
const CASES: u32 = 240;
const CLOCKS: (u32, u32) = (4896, 3264);
const PAIR: *mut u32 = 0x169_9d7c as *mut u32;
const RECORD_WORDS: usize = 35;

fn draw(index: u32) -> u32 {
    let mut word = index.wrapping_mul(0x9e37_79b9) ^ 0x2545_f491;
    for (left, right) in [(13, 17), (5, 11)] {
        word ^= word << left;
        word ^= word >> right;
    }
    word
}

unsafe fn call<const N: usize>(entry: usize, given: [u32; N]) -> u32 {
    let mut a = [0; 5];
    a[..N].copy_from_slice(&given);
    let entry: extern "C" fn(u32, u32, u32, u32, u32) -> u32 = core::mem::transmute(entry);
    entry(a[0], a[1], a[2], a[3], a[4])
}

/// Where the runner maps the two parts of the configuration that are read.
const CONFIGURATION: u32 = 0x200_0000;
const COEFFICIENTS: *mut [u8; 97] = (CONFIGURATION + 0x40_3900) as *mut [u8; 97];
const REFIT_ALWAYS: *mut u8 = (CONFIGURATION + 0x1_8f45) as *mut u8;

/// Writes the first set of kind 2 and the output's lines and columns.
unsafe fn stage(index: u32) {
    let set = &mut *COEFFICIENTS;
    // Further from 1 than a fifth, stock leaves the table and divides by 0.
    let slope = (draw(index) % 800) as i32 - 400;
    for point in 0..31 {
        let value = (0x1_0000 + slope * point as i32) as u32 + draw(index ^ point as u32) % 16;
        set[3 * point..3 * point + 3].copy_from_slice(&value.to_le_bytes()[..3]);
    }
    set[93..95].copy_from_slice(&(3500 + draw(!index) as u16 % 1000).to_le_bytes());
    set[95..97].copy_from_slice(&(3500 + draw(index ^ 0x55) as u16 % 1000).to_le_bytes());
    REFIT_ALWAYS.write_volatile((index / 5 % 2) as u8);
    (0x96_ca50 as *mut u32).write_volatile(CONFIGURATION);
    let (lines, columns) = SIZES[index as usize % SIZES.len()];
    PAIR.write_volatile(lines);
    PAIR.add(1).write_volatile(columns);
}

unsafe fn stock(profile: u32, record: &mut [u32; RECORD_WORDS]) -> u32 { call(0xed_c2f0, [profile, 2, 0, record.as_mut_ptr() as u32, 0]) }

#[no_mangle]
#[inline(never)]
unsafe fn xm1_owned(profile: u32, record: &mut [u32; RECORD_WORDS]) -> u32 {
    let mut ports: geometry::GeometryBindings<Guest, (), ()> = geometry::GeometryBindings { stages: geometry::Stages { machine: Guest }, others: core::marker::PhantomData };
    let pair = [PAIR.read_volatile(), PAIR.add(1).read_volatile()];
    if pair == [0, 0] { return 0; }
    let set = &*COEFFICIENTS;
    let half = |at: usize| u16::from_le_bytes([set[at], set[at + 1]]);
    let mut table = RadialBuffer::default();
    for (point, bytes) in table.points.iter_mut().zip(set.chunks_exact(3)) { *point = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]); }
    let mut model = ports.radial_model(&table.points);
    let mut scales = [0u16; 2];
    call(0xed_bfd4, [profile, &raw mut scales[0] as u32, &raw mut scales[1] as u32]);
    table.scales = scales;
    let compact = call(0xed_7db0, [profile]);
    if call(0xed_e988, [compact]) != 0 {
        let second = ports.radial_model(&table.points);
        if !ports.fit_compact(CLOCKS, &second, &mut table) { return 0; }
    } else {
        table.gains = [half(93), half(95)];
        table.bounds[0] = ports.radial_bound(CLOCKS);
        let centre = ports.radial_centre(&mut model);
        table.bounds[1] = ports.radial_extent(CLOCKS, centre, table.bounds[0], table.gains[0]);
    }
    table.shift = ports.radial_table(CLOCKS, pair, &model, table.bounds[1], table.scales, table.gains[1]);
    record[..31].copy_from_slice(&table.points);
    let two = |a: u16, b: u16| a as u32 | (b as u32) << 16;
    record[31] = two(table.scales[0], table.scales[1]);
    record[32] = two(table.bounds[0], table.bounds[1]);
    record[33] = two(table.gains[0], table.gains[1]);
    record[34] = two(table.shift, 0);
    1
}

#[repr(C)]
pub struct Report {
    function: u32,
    compared: u32,
    different: u32,
    /// The first input that gave two results, and both: the answer, the bounds, the gains, the shift.
    input: [u32; 2],
    stock: [u32; 4],
    owned: [u32; 4],
}

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { function: 0, compared: 0, different: 0, input: [0; 2], stock: [0; 4], owned: [0; 4] };

/// Returns the size of the cohort.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(row: u32) -> u32 {
    if row == 0 {
        let report = &mut *(&raw mut XM1_REPORT);
        report.function = 0xed_c2f0;
        for index in 0..CASES {
            stage(index);
            let profile = index * 7 % PROFILES;
            let (mut expected, mut found) = ([0; RECORD_WORDS], [0; RECORD_WORDS]);
            let answers = [stock(profile, &mut expected), xm1_owned(profile, &mut found)];
            // The record's last halfword is not part of it.
            expected[34] &= 0xffff;
            if answers[0] != answers[1] || (answers[0] != 0 && expected != found) {
                if report.different == 0 {
                    report.input = [index, profile];
                    report.stock = [answers[0], expected[32], expected[33], expected[34]];
                    report.owned = [answers[1], found[32], found[33], found[34]];
                }
                report.different += 1;
            }
            report.compared += 1;
        }
    }
    1
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }
