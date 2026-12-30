//! The values stock's record task keeps for the shooting screen, in its record at `0x9432a0`. The units are read from
//! stock's drawers: shutter `0x1148378`, aperture `0x1143d10`, M's scale `0x11417b4`, ISO `0x1146cf0`, counts `0x11058f0`.

use crate::state::{Battery, FramesLeft, Lever};
use crate::values::{Aperture, Aspect, Choice, ImageFormat, ImageSize, Iso, JpegQuality, ShutterSpeed, Stops};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveExposure {
    /// `+0xf4`: 6000 is 1/60 and -250 is 2.5 seconds.
    pub shutter: i32,
    /// `+0x106`: the f-number times 100. Stock leaves 100 there without a lens; 0 is no aperture.
    pub aperture: u16,
    /// `+0x108`: the metered difference in M, in thirds of a stop.
    pub deviation: i8,
    /// `+0x168`: the ISO of the last metering.
    pub sensitivity: u16,
    /// `0x9568b4`: the fixed ISO in use, in thirds of a stop. 10 is ISO 200.
    pub fixed_iso: u32,
    pub flash: Lever,
}

impl LiveExposure {
    pub fn shutter(self) -> Option<ShutterSpeed> {
        let rate = |hundredths: i32| match hundredths {
            1.. => Some(hundredths.unsigned_abs() * RATE / 100),
            0 => None,
            _ => Some(100 * RATE / hundredths.unsigned_abs()),
        };
        nearest(rate(self.shutter)?, |speed: ShutterSpeed| rate(speed.hundredths()), 13)
    }
    pub fn aperture(self) -> Option<Aperture> {
        nearest(u32::from(self.aperture), |aperture: Aperture| Some(aperture.hundredths()), 7)
    }
    pub fn deviation(self) -> Option<Stops> {
        Stops::from_thirds(self.deviation)
    }
    /// `None` below ISO 200 and above 6400, where stock counts otherwise.
    pub fn fixed_iso(self) -> Option<Iso> {
        let first = Iso::ALL.iter().position(|iso| iso.number() == 200)?;
        (10..=25).contains(&self.fixed_iso).then(|| Iso::ALL.get(first + self.fixed_iso as usize - 10).copied())?
    }
    pub fn sensitivity(self) -> Option<Iso> {
        nearest(u32::from(self.sensitivity), |iso: Iso| Some(iso.number()), 13)
    }
}

/// Exposures of one second are this rate.
const RATE: u32 = 10_000;

/// The step nearest to `value`, if it is within `percent` of it.
fn nearest<T: Choice>(value: u32, of: impl Fn(T) -> Option<u32>, percent: u32) -> Option<T> {
    let distance = |step: &T| of(*step).map_or(u32::MAX, |step| step.abs_diff(value));
    let step = T::ALL.iter().copied().min_by_key(distance)?;
    (u64::from(distance(&step)) * 100 <= u64::from(value) * u64::from(percent)).then_some(step)
}

/// The word of the record that counts the pictures left for files of this format.
pub const fn frames_word(format: ImageFormat) -> usize {
    match format {
        ImageFormat::Raw => 2,
        ImageFormat::Jpeg { size, aspect, quality, with_raw } => {
            let size = match size { ImageSize::Large => 0, ImageSize::Medium => 1, ImageSize::Small => 2 };
            let aspect = match aspect { Aspect::ThreeTwo => 1, Aspect::Wide => 2, Aspect::Square => 3 };
            // Stock reads the second column for every quality code but NORMAL alone.
            let column = match (quality, with_raw) { (JpegQuality::Normal, false) => 0, _ => 1 };
            3 + 8 * size + 2 * aspect + column
        }
    }
}

impl FramesLeft {
    /// Stock counts to 99999.
    pub fn from_count(count: u32) -> Self {
        Self(count.min(Self::MOST.into()) as u16)
    }
}

/// What the battery's input lines say: the flags stock's `0x6a0bb0` returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BatteryFlags(pub u32);

impl BatteryFlags {
    const EXTERNAL: u32 = 1;
    const EMPTY: u32 = 4;
    const LOW: u32 = 8;
    const PARTIAL: u32 = 16;

    /// `None` is an exhausted battery.
    pub const fn level(self) -> Option<Battery> {
        if self.0 & Self::EXTERNAL != 0 {
            Some(Battery::Full)
        } else if self.0 & Self::EMPTY != 0 {
            None
        } else if self.0 & Self::LOW != 0 {
            Some(Battery::Low)
        } else if self.0 & Self::PARTIAL != 0 {
            Some(Battery::TwoThirds)
        } else {
            Some(Battery::Full)
        }
    }
}
