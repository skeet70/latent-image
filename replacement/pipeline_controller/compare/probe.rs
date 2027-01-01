//! Stock's mode and number functions beside their forms in `profile_geometry`.
#![no_std]

use xm1_saclac_profile_geometry::{
    controller::queries::centred_rectangle,
    numeric,
    profile::{self, ProfileHandle, Profiles, Rectangle, ScalePair},
    services::LevelPair,
    stock::{
        areas::{convert_into, TransitionAreas, AREAS, AREA_LIST_BYTES, TRANSITION_AREA_BYTES},
        StockTables,
    },
};

/// Up to four result words; a function that fills fewer leaves the rest 0.
type Results = [u32; 4];

/// The value is the address of stock's function.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u32)]
enum Function {
    PipelineGroup = 0xed7db0,
    QuadGroup = 0xed7d84,
    Policy = 0xed7ddc,
    Log2 = 0xee98a0,
    WideLog2 = 0xee97f0,
    ScaledLog2 = 0xee9928,
    Log2Difference = 0xee99f0,
    Log2Offset = 0xee9a78,
    DivideAwayFromZero = 0xee9ce8,
    SquareRoot = 0xee9c60,
    Log2OffsetWide = 0xee9a44,
    AspectLimits = 0xef64f4,
    SortAscending = 0xef7314,
    Selector = 0xef4fd8,
    FullRectangle = 0xef5138,
    ClassLimit = 0xef5240,
    SelectionMultiplier = 0xef52b8,
    Aspect = 0xef5310,
    Threshold = 0xef5334,
    SelectedThreshold = 0xef5360,
    ThresholdIndexFor = 0xef5384,
    AspectIndex = 0xef53f8,
    ThresholdIndex = 0xef5420,
    CropRectangle = 0xef5470,
    ExpandedRatio = 0xef5658,
    FlagsLow = 0xef57bc,
    FlagsLowSecond = 0xef57e8,
    FlagsHigh = 0xef5814,
    FlagsLowThird = 0xef5840,
    Flag0 = 0xef586c,
    ClassKind = 0xef58c0,
    RequiresAdjustment = 0xef592c,
    FirstScale = 0xef599c,
    SecondScale = 0xef59c0,
    ScalePairOf = 0xef59e4,
    FirstMultiplier = 0xef5a8c,
    ScaledFirst = 0xef5ab8,
    FirstPairScale = 0xef5af0,
    FlaggedScalePair = 0xef5b5c,
    SecondMultiplier = 0xef5ca8,
    ScaledSecond = 0xef5cc4,
    SecondPairScale = 0xef5cfc,
    MagnificationIndex = 0xef653c,
    Magnification = 0xef6560,
    Flag14 = 0xef663c,
    ExtendedClass = 0xef6884,
    PairedMode = 0xef7820,
    RectangleRow = 0xed7d64,
    CentredRectangle = 0xedb0dc,
    FirstComplement = 0xef75d4,
    RealSquareRoot = 0xee9c50,
    ConvertAreas = 0xeec1a0,
    GuardedQuotient = 0xee9bc8,
    FirstAlone = 0xef75f4,
    WideLog2Difference = 0xee9998,
}

#[derive(Clone, Copy)]
enum Inputs {
    Modes,
    /// Modes, then numbers past the last one.
    AnyMode,
    /// Each mode with a second argument of 0, 1 and 2.
    ModesWithSwitch,
    /// 0 to 600, then words.
    Small,
    Words,
    FewWords,
    PositiveReals,
    WordPairs,
    /// Low and high word of a number whose hundredfold fits 64 bits; past that stock reads behind its table.
    LongNumbers,
}

const COHORT: [(Function, Inputs); 55] = [
    (Function::WideLog2Difference, Inputs::LongNumbers),
    (Function::GuardedQuotient, Inputs::WordPairs),
    (Function::FirstAlone, Inputs::Small),
    (Function::RealSquareRoot, Inputs::PositiveReals),
    (Function::ConvertAreas, Inputs::Modes),
    (Function::RectangleRow, Inputs::Modes),
    (Function::CentredRectangle, Inputs::WordPairs),
    (Function::FirstComplement, Inputs::Small),
    (Function::PipelineGroup, Inputs::AnyMode),
    (Function::QuadGroup, Inputs::AnyMode),
    (Function::Policy, Inputs::AnyMode),
    (Function::Log2, Inputs::Words),
    (Function::WideLog2, Inputs::LongNumbers),
    (Function::ScaledLog2, Inputs::Words),
    (Function::Log2Difference, Inputs::WordPairs),
    (Function::Log2Offset, Inputs::WordPairs),
    (Function::DivideAwayFromZero, Inputs::WordPairs),
    (Function::Selector, Inputs::Small),
    (Function::FullRectangle, Inputs::Modes),
    (Function::ClassLimit, Inputs::Modes),
    (Function::SelectionMultiplier, Inputs::Modes),
    (Function::Aspect, Inputs::Modes),
    (Function::Threshold, Inputs::Small),
    (Function::SelectedThreshold, Inputs::Modes),
    (Function::ThresholdIndexFor, Inputs::Small),
    (Function::AspectIndex, Inputs::Modes),
    (Function::ThresholdIndex, Inputs::Modes),
    (Function::CropRectangle, Inputs::ModesWithSwitch),
    (Function::ExpandedRatio, Inputs::Words),
    (Function::FlagsLow, Inputs::Modes),
    (Function::FlagsLowSecond, Inputs::Modes),
    (Function::FlagsHigh, Inputs::Modes),
    (Function::FlagsLowThird, Inputs::Modes),
    (Function::Flag0, Inputs::Modes),
    (Function::ClassKind, Inputs::Modes),
    (Function::RequiresAdjustment, Inputs::Modes),
    (Function::FirstScale, Inputs::Modes),
    (Function::SecondScale, Inputs::Modes),
    (Function::ScalePairOf, Inputs::Modes),
    (Function::FirstMultiplier, Inputs::Modes),
    (Function::ScaledFirst, Inputs::ModesWithSwitch),
    (Function::FirstPairScale, Inputs::Modes),
    (Function::FlaggedScalePair, Inputs::Modes),
    (Function::SecondMultiplier, Inputs::Modes),
    (Function::ScaledSecond, Inputs::ModesWithSwitch),
    (Function::SecondPairScale, Inputs::Modes),
    (Function::MagnificationIndex, Inputs::Modes),
    (Function::Magnification, Inputs::Modes),
    (Function::Flag14, Inputs::Modes),
    (Function::ExtendedClass, Inputs::Modes),
    (Function::PairedMode, Inputs::Small),
    (Function::SquareRoot, Inputs::FewWords),
    (Function::Log2OffsetWide, Inputs::LongNumbers),
    (Function::AspectLimits, Inputs::Modes),
    (Function::SortAscending, Inputs::WordPairs),
];

const MODES: u32 = 36;
const EDGES: u32 = 32 * 3;
const DRAWN: u32 = 2000;
const FEW_DRAWN: u32 = 600;

fn draw(index: u32) -> u32 {
    let mut word = index.wrapping_mul(0x9e37_79b9) ^ 0x2545_f491;
    for (left, right) in [(13, 17), (5, 11)] {
        word ^= word << left;
        word ^= word >> right;
    }
    word
}

/// One below, at and above each power of two, then drawn words of every length.
fn word(index: u32) -> u32 {
    match index {
        0..EDGES => (1u32 << (index / 3)).wrapping_add(index % 3).wrapping_sub(1),
        _ => draw(index) >> (index % 32),
    }
}

fn input(inputs: Inputs, index: u32) -> Option<[u32; 2]> {
    let (count, pair) = match inputs {
        Inputs::Modes => (MODES, [index, 0]),
        Inputs::AnyMode => (MODES + EDGES, [if index < MODES { index } else { word(index - MODES) }, 0]),
        Inputs::ModesWithSwitch => (MODES * 3, [index / 3, index % 3]),
        Inputs::Small => (601 + EDGES, [if index <= 600 { index } else { word(index - 601) }, 0]),
        Inputs::Words => (EDGES + DRAWN, [word(index), 0]),
        Inputs::FewWords => (EDGES + FEW_DRAWN, [word(index), 0]),
        Inputs::PositiveReals => (FEW_DRAWN, [0x0080_0000 + draw(index) % 0x7f00_0000, 0]),
        Inputs::LongNumbers => (EDGES + DRAWN, [word(index), if index % 4 == 0 { 0 } else { draw(!index) >> (7 + index / 32 % 25) }]),
        Inputs::WordPairs if index == EDGES => (EDGES + 1, [i32::MIN as u32, -1i32 as u32]),
        Inputs::WordPairs => (EDGES + DRAWN, [word(index), if index % 16 == 0 { 0 } else { draw(!index) >> (index / 32 % 32) }]),
    };
    (index < count).then_some(pair)
}

unsafe fn one(function: Function, a: u32) -> u32 {
    let entry: unsafe extern "C" fn(u32) -> u32 = core::mem::transmute(function as usize);
    entry(a)
}

unsafe fn two(function: Function, a: u32, b: u32) -> u32 {
    let entry: unsafe extern "C" fn(u32, u32) -> u32 = core::mem::transmute(function as usize);
    entry(a, b)
}

unsafe fn into(function: Function, a: u32, out: &mut Results) -> u32 {
    let entry: unsafe extern "C" fn(u32, *mut u32, u32) -> u32 = core::mem::transmute(function as usize);
    entry(a, out.as_mut_ptr(), 0)
}

unsafe fn stock(function: Function, [a, b]: [u32; 2]) -> Results {
    let mut out = [0; 4];
    match function {
        Function::FullRectangle | Function::ScalePairOf | Function::FlaggedScalePair => {
            into(function, a, &mut out);
            out
        }
        Function::CropRectangle => {
            let entry: unsafe extern "C" fn(u32, *mut u32, u32) = core::mem::transmute(function as usize);
            entry(a, out.as_mut_ptr(), b);
            out
        }
        Function::Log2 => {
            let status = into(function, a, &mut out);
            [status, out[0], 0, 0]
        }
        Function::ScaledLog2 if a == 0 => [0; 4],
        Function::ScaledLog2 => {
            let status = into(function, a, &mut out);
            [status, out[0], 0, 0]
        }
        Function::Log2OffsetWide => {
            let entry: unsafe extern "C" fn(u32, u32, i32) -> u32 = core::mem::transmute(function as usize);
            [entry(a, b, offset_of(a)), 0, 0, 0]
        }
        Function::AspectLimits => {
            into(function, a, &mut out);
            out
        }
        Function::CentredRectangle => {
            let ([top, left, width, height], scale) = centring_of(a, b);
            let entry: unsafe extern "C" fn(*const u32, *const u32, *mut u32) = core::mem::transmute(function as usize);
            entry([top, left, width, height].as_ptr(), scale.as_ptr(), out.as_mut_ptr());
            out
        }
        Function::FirstComplement => [one(function, [a as u8, 0].as_ptr() as u32), 0, 0, 0],
        Function::FirstAlone => [one(function, [a as u8, (a >> 8) as u8].as_ptr() as u32), 0, 0, 0],
        Function::WideLog2Difference => {
            let (first, second) = differing_of(a, b);
            let entry: unsafe extern "C" fn(u64, u64) -> u32 = core::mem::transmute(function as usize);
            [entry(first, second), 0, 0, 0]
        }
        Function::GuardedQuotient => {
            let (numerator, divisor) = quotient_of(a, b);
            let entry: unsafe extern "C" fn(u64, u64) -> u64 = core::mem::transmute(function as usize);
            words_of(entry(numerator, divisor))
        }
        Function::ConvertAreas => {
            let (answer, mut list) = (Answer::of(a), AreaBytes([UNWRITTEN; AREA_LIST_BYTES]));
            two(function, &mut list as *mut _ as u32, &answer as *const _ as u32);
            digests(&list)
        }
        Function::SortAscending => {
            let mut values = values_of(a, b);
            two(function, values.as_mut_ptr() as u32, count_of(a));
            halves(&values)
        }
        Function::WideLog2 => {
            let entry: unsafe extern "C" fn(u32, u32, *mut u32) -> u32 = core::mem::transmute(function as usize);
            let status = entry(a, b, out.as_mut_ptr());
            [status, out[0], 0, 0]
        }
        Function::ExpandedRatio => {
            let entry: unsafe extern "C" fn(u32) -> u64 = core::mem::transmute(function as usize);
            let ratio = entry(a);
            [ratio as u32, (ratio >> 32) as u32, 0, 0]
        }
        Function::ScaledFirst | Function::ScaledSecond | Function::Log2Difference | Function::DivideAwayFromZero => [two(function, a, b), 0, 0, 0],
        Function::Log2Offset => [two(function, a, b as i16 as u32), 0, 0, 0],
        _ => [one(function, a), 0, 0, 0],
    }
}

/// A rectangle and its scale in ten-thousandths.
const fn centring_of(a: u32, b: u32) -> ([u32; 4], [u32; 2]) { ([a >> 20, b >> 20, a & 0x3fff, b & 0x3fff], [(a >> 7) % 10001, (b >> 7) % 10001]) }

const fn quotient_of(a: u32, b: u32) -> (u64, u64) { ((a as u64) << (b & 31) | b as u64, (b as u64) << (a & 15)) }

const fn differing_of(a: u32, b: u32) -> (u64, u64) {
    let number = a as u64 | (b as u64) << 32;
    match a % 4 {
        0 => (number, a as u64 >> 9),
        1 => (a as u64 >> 9, number),
        _ => (number, number >> (a % 23)),
    }
}

const fn words_of(value: u64) -> Results { [value as u32, (value >> 32) as u32, 0, 0] }

const UNWRITTEN: u8 = 0x5a;
const ANSWER_BYTES: usize = 4 + AREAS * TRANSITION_AREA_BYTES;

/// An area answer whose first byte, the count, is that of its number and whose other bytes are drawn.
#[repr(C, align(4))]
struct Answer([u8; ANSWER_BYTES]);

impl Answer {
    fn of(number: u32) -> Self {
        let mut bytes = [0; ANSWER_BYTES];
        for (index, word) in bytes.chunks_exact_mut(4).enumerate() {
            word.copy_from_slice(&draw(number * 977 + index as u32).to_le_bytes());
        }
        bytes[0] = number as u8;
        Self(bytes)
    }

    fn areas(&self) -> TransitionAreas {
        TransitionAreas { count: self.0[0], areas: core::array::from_fn(|area| core::array::from_fn(|at| self.0[4 + area * TRANSITION_AREA_BYTES + at])) }
    }
}

#[repr(C, align(4))]
struct AreaBytes([u8; AREA_LIST_BYTES]);

/// The list in four parts of every fourth word.
fn digests(list: &AreaBytes) -> Results {
    let mut sums = [0x811c_9dc5u32; 4];
    for (index, word) in list.0.chunks_exact(4).enumerate() {
        let sum = &mut sums[index % 4];
        *sum = (*sum ^ u32::from_le_bytes([word[0], word[1], word[2], word[3]])).wrapping_mul(0x0100_0193).rotate_left(7);
    }
    sums
}

struct Runtime;

impl numeric::FloatRoot for Runtime {
    fn sqrt(&mut self, value: f32) -> f32 { runtime(0x89_4df0, value) }
}

fn runtime(entry: usize, value: f32) -> f32 {
    let entry: extern "C" fn(u32) -> u32 = unsafe { core::mem::transmute(entry) };
    f32::from_bits(entry(value.to_bits()))
}

const fn offset_of(word: u32) -> i32 { (word % 4001) as i32 - 2000 }

const fn count_of(word: u32) -> u32 { word % 8 + 1 }

fn values_of(a: u32, b: u32) -> [i16; 8] {
    let mixed = [a, b, a ^ b.rotate_left(9), b.wrapping_add(a.rotate_left(17))];
    core::array::from_fn(|index| (mixed[index / 2] >> (16 * (index % 2))) as i16)
}

fn halves(values: &[i16; 8]) -> Results { core::array::from_fn(|index| values[2 * index] as u16 as u32 | (values[2 * index + 1] as u16 as u32) << 16) }

const NO_LOGARITHM: Results = [0x84, 0, 0, 0];

fn rectangle(value: Rectangle) -> Results { [value.top, value.left, value.width, value.height] }

fn pair(value: ScalePair) -> Results { [value.first, value.second, 0, 0] }

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_owned(function: Function, a: u32, b: u32, out: &mut Results) {
    let (tables, profiles, mode) = (StockTables, Profiles::new(StockTables), ProfileHandle(a));
    let word = match function {
        Function::FullRectangle => return *out = rectangle(profiles.full_rectangle(mode)),
        Function::CropRectangle => return *out = rectangle(profiles.crop_rectangle(mode, b != 0)),
        Function::ScalePairOf => return *out = pair(profiles.scale_pair(mode)),
        Function::FlaggedScalePair => return *out = pair(profiles.flagged_scale_pair(mode)),
        Function::Log2 => return *out = numeric::centi_log2(&tables, a).map_or(NO_LOGARITHM, |log| [0, log as u32, 0, 0]),
        Function::WideLog2 => return *out = numeric::centi_log2_wide(&tables, a as u64 | (b as u64) << 32).map_or(NO_LOGARITHM, |log| [0, log, 0, 0]),
        Function::ScaledLog2 => return *out = numeric::scaled_log2(&tables, a).map_or([0; 4], |log| [0, log, 0, 0]),
        Function::ExpandedRatio => {
            let ratio = profiles.expanded_ratio(a);
            return *out = [ratio as u32, (ratio >> 32) as u32, 0, 0];
        }
        Function::PipelineGroup => profiles.pipeline_group(mode).0,
        Function::QuadGroup => profiles.quad_group(mode).0,
        Function::Policy => profiles.policy(mode),
        Function::Log2Difference => numeric::log2_difference(&tables, a, b) as u32,
        Function::Log2Offset => numeric::log2_offset(&tables, a, b as i16) as u32,
        Function::DivideAwayFromZero => numeric::divide_away_from_zero(a as i32, b as i32) as u32,
        Function::SquareRoot => numeric::whole_square_root(a as i32) as u32,
        Function::Log2OffsetWide => numeric::log2_offset_wide(&tables, a as u64 | (b as u64) << 32, offset_of(a)) as u32,
        Function::AspectLimits => {
            let [across, down] = profiles.aspect_limits(mode);
            across as u32 | (down as u32) << 16
        }
        Function::SortAscending => {
            let mut values = values_of(a, b);
            if let Some(chosen) = values.get_mut(..count_of(a) as usize) {
                numeric::sort_ascending(chosen);
            }
            return *out = halves(&values);
        }
        Function::RectangleRow => profiles.row(mode).map_or(u32::MAX, |row| row.rectangle_row),
        Function::CentredRectangle => {
            let ([top, left, width, height], scale) = centring_of(a, b);
            return *out = rectangle(centred_rectangle(Rectangle { top, left, width, height }, scale));
        }
        Function::FirstComplement => LevelPair([a as u8, 0]).first_complement() as u32,
        Function::FirstAlone => LevelPair([a as u8, (a >> 8) as u8]).first_alone() as u32,
        Function::WideLog2Difference => {
            let (first, second) = differing_of(a, b);
            numeric::log2_difference_wide(&tables, first, second) as u32
        }
        Function::GuardedQuotient => {
            let (numerator, divisor) = quotient_of(a, b);
            return *out = words_of(numeric::guarded_quotient(numerator, divisor));
        }
        Function::RealSquareRoot => numeric::square_root(&mut Runtime, f32::from_bits(a)).to_bits(),
        Function::ConvertAreas => {
            let mut list = AreaBytes([UNWRITTEN; AREA_LIST_BYTES]);
            convert_into(&Answer::of(a).areas(), &mut list.0);
            return *out = digests(&list);
        }
        Function::Selector => profile::normalize_selector(a),
        Function::ClassLimit => profiles.class_limit(mode) as u32,
        Function::SelectionMultiplier => profiles.selection_multiplier(mode),
        Function::Aspect => profiles.aspect_value(mode) as u32,
        Function::Threshold => profiles.threshold_value(if a > 0xff { 0xff } else { a as u8 }) as u32,
        Function::SelectedThreshold => profiles.selected_threshold(mode) as u32,
        Function::ThresholdIndexFor => profiles.threshold_index_for(a) as u32,
        Function::AspectIndex => profiles.aspect_index(mode) as u32,
        Function::ThresholdIndex => profiles.threshold_index(mode) as u32,
        Function::FlagsLow | Function::FlagsLowSecond | Function::FlagsLowThird => profiles.flags_low(mode) as u32,
        Function::FlagsHigh => profiles.flags_high(mode) as u32,
        Function::Flag0 => profiles.flag0(mode) as u32,
        Function::Flag14 => profiles.flag14(mode) as u32,
        Function::ClassKind => profiles.class_kind(mode) as u32,
        Function::RequiresAdjustment => profiles.requires_adjustment(mode) as u32,
        Function::ExtendedClass => profiles.is_extended_class(mode) as u32,
        Function::FirstScale => profiles.first_scale(mode) as u32,
        Function::SecondScale => profiles.second_scale(mode) as u32,
        Function::FirstMultiplier => profiles.first_multiplier(mode),
        Function::SecondMultiplier => profiles.second_multiplier(mode),
        Function::ScaledFirst => profiles.scaled_first(mode, b != 0) as u32,
        Function::ScaledSecond => profiles.scaled_second(mode, b != 0) as u32,
        Function::FirstPairScale => profiles.first_pair_scale(mode),
        Function::SecondPairScale => profiles.second_pair_scale(mode),
        Function::MagnificationIndex => profiles.magnification_index(mode) as u32,
        Function::Magnification => profiles.magnification(mode),
        Function::PairedMode => profile::is_paired_mode(a) as u32,
    };
    *out = [word, 0, 0, 0];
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
        let mut index = 0;
        while let Some(input) = input(inputs, index) {
            let expected = stock(function, input);
            let mut found = [0; 4];
            xm1_owned(function, input[0], input[1], &mut found);
            if expected != found {
                if report.different == 0 {
                    (report.input, report.stock, report.owned) = (input, expected, found);
                }
                report.different += 1;
            }
            report.compared += 1;
            index += 1;
        }
    }
    COHORT.len() as u32
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
