#![forbid(unsafe_code)]

//! Base-2 logarithms in hundredths from the image's fraction tables, and integer division
//! helpers.

use core::num::NonZeroU64;

/// The fractional hundredths of log2 the image tabulates.
pub trait FractionTables {
    /// Hundredths of log2(1 + index / 256) for `index` in 0..256.
    fn fraction(&self, index: u8) -> u8;
    /// Hundredths of log2(1 + index / 100) for `index` in 0..100.
    fn wide_fraction(&self, index: u8) -> u8;
}

/// The runtime's single-precision natural logarithm (0x894778).
pub trait FloatLog {
    fn ln(&mut self, value: f32) -> f32;
}

/// The runtime's single-precision square root (0x894df0).
pub trait FloatRoot {
    fn sqrt(&mut self, value: f32) -> f32;
}

/// 0xee9c50.
pub fn square_root(root: &mut impl FloatRoot, value: f32) -> f32 { root.sqrt(value) }

/// log2 of `value` in hundredths (0xee98a0), or `None` for zero (status 0x84).
pub fn centi_log2(tables: &impl FractionTables, value: u32) -> Option<u16> {
    if value == 0 {
        return None;
    }
    let exponent = 31 - value.leading_zeros();
    let mantissa = if exponent > 8 { value >> (exponent - 8) } else { value << (8 - exponent) };
    let fraction = tables.fraction((mantissa - 256) as u8);
    Some(fraction as u16 + exponent as u16 * 100)
}

/// log2 of a 64-bit `value` in hundredths (0xee97f0), or `None` for zero.
pub fn centi_log2_wide(tables: &impl FractionTables, value: u64) -> Option<u32> {
    if value == 0 {
        return None;
    }
    let exponent = 63 - value.leading_zeros();
    let scaled = value.wrapping_mul(100) / (1u64 << exponent);
    let fraction = tables.wide_fraction(scaled.wrapping_sub(100) as u8);
    Some(exponent * 100 + fraction as u32)
}

/// `centi_log2(value) * 100 / 332` (0xee9928). Stock leaves its result undefined for zero.
pub fn scaled_log2(tables: &impl FractionTables, value: u32) -> Option<u32> {
    centi_log2(tables, value).map(|log| log as u32 * 100 / 332)
}

/// log2(first) - log2(second) in hundredths (0xee99f0).
pub fn log2_difference(tables: &impl FractionTables, first: u32, second: u32) -> i16 {
    match (centi_log2(tables, first), centi_log2(tables, second)) {
        (None, _) => -1000,
        (Some(first), Some(second)) => first.wrapping_sub(second) as i16,
        (Some(_), None) => 1000,
    }
}

/// As `log2_difference` for 64-bit numbers (0xee9998).
pub fn log2_difference_wide(tables: &impl FractionTables, first: u64, second: u64) -> i32 {
    match (centi_log2_wide(tables, first), centi_log2_wide(tables, second)) {
        (None, _) => -1000,
        (Some(first), Some(second)) => first.wrapping_sub(second) as i32,
        (Some(_), None) => 1000,
    }
}

/// log2(value) - offset in hundredths (0xee9a78).
pub fn log2_offset(tables: &impl FractionTables, value: u32, offset: i16) -> i16 {
    match centi_log2(tables, value) {
        Some(log) => log.wrapping_sub(offset as u16) as i16,
        None => -1000,
    }
}

/// log2(value) - offset in hundredths, -1000 for zero (0xee9a44).
pub fn log2_offset_wide(tables: &impl FractionTables, value: u64, offset: i32) -> i32 {
    centi_log2_wide(tables, value).map_or(-1000, |log| (log as i32).wrapping_sub(offset))
}

/// log10 of `value` (0xee996c).
pub fn log10(log: &mut impl FloatLog, value: f32) -> f32 {
    let numerator = log.ln(value);
    numerator / log.ln(10.0)
}

/// `numerator / denominator` rounded away from zero (0xee9ce8).
pub fn divide_away_from_zero(numerator: i32, denominator: i32) -> i32 {
    if denominator == 0 {
        return 0;
    }
    let quotient = numerator.wrapping_div(denominator);
    if numerator.wrapping_rem(denominator) == 0 {
        quotient
    } else if (numerator < 0) != (denominator < 0) {
        quotient.wrapping_sub(1)
    } else {
        quotient.wrapping_add(1)
    }
}

/// The powers of two in hundredths of an octave, times 100.
pub trait LinearTable {
    /// `index` is 1 to 199 and stands for the hundredths -99 to 99.
    fn hundredfold(&self, index: u8) -> u8;
}

/// 0xef7314.
pub fn sort_ascending(mut values: &mut [i16]) {
    while let Some((first, rest)) = values.split_first_mut() {
        for other in rest.iter_mut() {
            if *first > *other {
                core::mem::swap(first, other);
            }
        }
        values = rest;
    }
}

/// 100 times two to the power of `level` hundredths (0xee9ab0).
pub fn linear(tables: &impl LinearTable, level: i32) -> u32 {
    let octaves = (level / 100) as i16;
    let part = tables.hundredfold((level % 100 + 100) as u8) as u32;
    let shift = octaves.unsigned_abs() as u8 as u32;
    if octaves < 0 {
        0x1_0000u32.checked_shr(shift).unwrap_or(0).wrapping_mul(part) >> 16
    } else {
        1u32.checked_shl(shift).unwrap_or(0).wrapping_mul(part)
    }
}

const MOST_ROOT_ROUNDS: u32 = 51;

/// The square root of `value`, rounded down (0xee9c60). A negative `value` gives stock's -1 or the last estimate.
pub fn whole_square_root(value: i32) -> i32 {
    if value == 0 {
        return 0;
    }
    let mut root = 1i32;
    for _ in 0..MOST_ROOT_ROUNDS {
        if root == 0 {
            return -1;
        }
        root = value.wrapping_div(root).wrapping_add(root) / 2;
        let next = root.wrapping_add(1);
        if value >= root.wrapping_mul(root) && value < next.wrapping_mul(next) {
            break;
        }
    }
    root
}

/// The runtime's unsigned 64-bit quotient (0x89bed0).
pub const fn runtime_quotient(numerator: u64, divisor: u64) -> u64 {
    match numerator.checked_div(divisor) {
        Some(quotient) => quotient,
        None if numerator == 0 => 0,
        None => u64::MAX,
    }
}

/// `numerator / divisor`, by 1 for a divisor of 0 (0xee9bc8).
pub const fn guarded_quotient(numerator: u64, divisor: u64) -> u64 {
    match NonZeroU64::new(divisor) {
        Some(divisor) => numerator / divisor.get(),
        None => numerator,
    }
}

/// `value / 10` rounded half away from zero (0x741fa0).
pub const fn round_tenths(value: i32) -> i32 {
    let quotient = value / 10;
    match value % 10 {
        5..=9 => quotient + 1,
        -9..=-5 => quotient - 1,
        _ => quotient,
    }
}
