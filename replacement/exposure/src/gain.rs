#![forbid(unsafe_code)]

use xm1_saclac_profile_geometry::{ports::ConfigOffset, profile::{ProfileHandle, ProfileKind, ProfileTables}};

use crate::timing::{power, tenth, word, ConfigurationBytes, SensorTables, Stops, Timing};

/// The sensor's analogue gain, 4095 / (4095 - code).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GainCode(pub u16);

const STEPS: i64 = 4095;
const UNITY: u64 = 100_000_000;
const BASE_SPEED: ConfigOffset = ConfigOffset(0x1900);
const SPEED_CORRECTION: ConfigOffset = ConfigOffset(0x1a7b);
const BASE_CODE: ConfigOffset = ConfigOffset(0x2a81);

/// 10,000 times log2 of `value` (0x10033fc).
fn binary_logarithm(tables: &impl SensorTables, value: u64) -> Option<u32> {
    let whole = value.checked_ilog2()?;
    let index = (value.wrapping_mul(10_000) >> whole) as usize - 10_000;
    Some(10_000 * whole + tables.binary_logarithm(index) as u32)
}

/// 100,000,000 times log10 of `value` over that of `UNITY` (0x10034b4, used in pairs).
fn below_unity(tables: &impl SensorTables, value: u64) -> i64 {
    let ten = binary_logarithm(tables, 10).unwrap_or(1) as u64;
    let logarithm = |value| (binary_logarithm(tables, value).unwrap_or(0) as u64 * UNITY).checked_div(ten).unwrap_or(0) as u32 as i64;
    logarithm(value) - logarithm(UNITY)
}

/// 10,000 times 10^(exponent / 10,000) (0x10035f8).
fn power_of_ten(tables: &impl SensorTables, exponent: i16) -> u64 {
    let (whole, rest) = (exponent / 10_000, exponent % 10_000 + 10_000);
    let fraction = tables.power_of_ten(rest as usize) as u64;
    if whole < 0 { fraction.checked_div(10u64.pow(-whole as u32)).unwrap_or(0) } else { fraction * 10u64.pow(whole as u32) }
}

/// `UNITY` over the gain of `code`.
fn attenuation(code: i16) -> u64 { ((STEPS - code as i64) * UNITY as i64) as u64 / STEPS as u64 }

impl<S: SensorTables, P: ProfileTables, C: ConfigurationBytes> Timing<S, P, C> {
    /// The code that reaches `speed`, on top of the configured one (0x1006360).
    pub fn gain_code(&self, mode: ProfileHandle, speed: Stops) -> GainCode {
        let words = &self.configuration;
        let (speed, highest) = match self.profiles.entry(mode).kind {
            ProfileKind(0 | 1) if speed.0 > 549 => (speed.0, 0xefc),
            ProfileKind(0 | 1) => (speed.0.wrapping_add(100), 0xefc),
            _ => (speed.0.wrapping_add(word(words, SPEED_CORRECTION) as i16), 0xfbe),
        };
        let configured = (word(words, BASE_CODE) as i16).min(highest);
        let step = Stops((speed as i32 - word(words, BASE_SPEED) as i32) as i16);
        // Twenty times log10 of both gains, as stock scales it.
        let configured = below_unity(&self.tables, attenuation(configured)) * -200_000 / 10_000;
        let wanted = (below_unity(&self.tables, power(&self.tables, step) * 100) * 20 + configured) * 10 / -200_000;
        let inverse = power_of_ten(&self.tables, (wanted / 10 + (wanted % 10 >= 5) as i64) as i16) as i32;
        let code = inverse.wrapping_mul(-(STEPS as i32)).wrapping_add(STEPS as i32 * 10_000) / 1000;
        GainCode((code / 10 + (code % 10 > 4) as i32).clamp(0, highest as i32) as u16)
    }

    /// Hundredths of the gain that `speed` gets when its code is rounded to a multiple of 10 (0x10065fc).
    pub fn reached_gain(&self, mode: ProfileHandle, speed: Stops) -> u16 {
        let code = tenth(self.gain_code(mode, speed).0 as u64) as i16 * 10;
        let exponent = below_unity(&self.tables, attenuation(code)) * -200_000 / 200_000_000;
        tenth(power_of_ten(&self.tables, tenth(exponent as u64) as i16) / 10) as u16
    }
}
