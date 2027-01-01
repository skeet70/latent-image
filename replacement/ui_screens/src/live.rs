//! The values stock's record task keeps for the shooting screen, in its record at `0x9432a0`. The units are read from
//! stock's drawers: shutter `0x1148378`, aperture `0x1143d10`, M's scale `0x11417b4`, ISO `0x1146cf0`, counts `0x11058f0`.

use crate::state::{Battery, Fault, FramesLeft, Lever, RestartReason, ShutterRelease, WhiteBalanceStep};
use crate::values::{Aperture, Aspect, Choice, FilmSimulation, ImageFormat, ImageSize, Iso, JpegQuality, ShutterSpeed, Stops};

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
    /// `0x9568b4`: the fixed ISO in use, in thirds of a stop. 10 is ISO 200, and 1 to 5 are AUTO up to 400, 800, 1600, 3200
    /// and 6400.
    pub fixed_iso: u32,
    /// `0x9568b8`: the film simulation in use.
    pub film: u32,
    /// `0x9168dc`: the scene SR+ recognizes, by the code of the picture's development.
    pub scene: u32,
    pub flash: Lever,
}

impl LiveExposure {
    pub fn shutter(self) -> Option<ShutterSpeed> {
        nearest_shutter(self.shutter)
    }
    pub fn aperture(self) -> Option<Aperture> {
        nearest_aperture(self.aperture.into())
    }
    pub fn deviation(self) -> Option<Stops> {
        Stops::from_thirds(self.deviation)
    }
    pub fn auto_iso_limit(self) -> Option<Iso> {
        let limit = 200 << self.fixed_iso.min(6);
        Iso::ALL.iter().copied().find(|iso| (1..=5).contains(&self.fixed_iso) && iso.number() == limit)
    }
    /// 1 has not been seen: it is the one film simulation left for it.
    pub fn film(self) -> Option<FilmSimulation> {
        Some(match self.film {
            0 => FilmSimulation::Provia,
            1 => FilmSimulation::Astia,
            3 => FilmSimulation::Velvia,
            4 => FilmSimulation::Monochrome,
            5 => FilmSimulation::Sepia,
            _ => return None,
        })
    }
    /// `None` below ISO 200 and above 6400, where stock counts otherwise.
    pub fn fixed_iso(self) -> Option<Iso> {
        let first = Iso::ALL.iter().position(|iso| iso.number() == 200)?;
        (10..=25).contains(&self.fixed_iso).then(|| Iso::ALL.get(first + self.fixed_iso as usize - 10).copied())?
    }
    pub fn sensitivity(self) -> Option<Iso> {
        nearest_iso(self.sensitivity.into())
    }
}

/// Exposures of one second are this rate.
const RATE: u32 = 10_000;

/// As stock counts: 6000 is 1/60 and -250 is 2.5 seconds.
pub(crate) fn nearest_shutter(hundredths: i32) -> Option<ShutterSpeed> {
    let rate = |hundredths: i32| match hundredths {
        1.. => Some(hundredths.unsigned_abs() * RATE / 100),
        0 => None,
        _ => Some(100 * RATE / hundredths.unsigned_abs()),
    };
    nearest(rate(hundredths)?, |speed: ShutterSpeed| rate(speed.hundredths()), 13)
}

pub(crate) fn nearest_aperture(hundredths: u32) -> Option<Aperture> {
    nearest(hundredths, |aperture: Aperture| Some(aperture.hundredths()), 7)
}

pub(crate) fn nearest_iso(number: u32) -> Option<Iso> {
    nearest(number, |iso: Iso| Some(iso.number()), 13)
}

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

/// The warnings stock has raised, a bit for each number: `0x950118`. Stock draws their texts in `0x112ede0`, over its own
/// live view only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Warnings(pub u64);

impl Warnings {
    /// Stock's numbers for each fault, the gravest first. The later numbers are those of its other screens.
    const FAULTS: [(Fault, &'static [u8]); 10] = [
        (Fault::TurnOff, &[0x16, 0x17, 0x18, 0x19]),
        (Fault::LensError, &[0x1a]),
        (Fault::LensControlError, &[0x1b]),
        (Fault::WriteError, &[0x1d, 0x29, 0x32]),
        (Fault::CardError, &[0x13, 0x2e]),
        (Fault::CardNotInitialized, &[0x12]),
        (Fault::CardProtected, &[0x1e]),
        (Fault::CardFull, &[0x14, 0x2f, 0x30]),
        (Fault::FrameNumbersFull, &[0x15, 0x28, 0x31]),
        (Fault::NoCard, &[0x11, 0x1c, 0x2d]),
    ];

    /// Why a custom white balance was not measured: stock's UNDER and OVER.
    pub fn white_balance(self) -> Option<WhiteBalanceStep> {
        const OVER: u64 = 1 << 0x20;
        const UNDER: u64 = 1 << 0x21;
        match self.0 {
            raised if raised & UNDER != 0 => Some(WhiteBalanceStep::TooDark),
            raised if raised & OVER != 0 => Some(WhiteBalanceStep::TooBright),
            _ => None,
        }
    }

    pub fn fault(self) -> Option<Fault> {
        let raised = |number: &u8| self.0 >> number & 1 != 0;
        Self::FAULTS.iter().find(|(_, numbers)| numbers.iter().any(raised)).map(|(fault, _)| *fault)
    }
}

/// Why the picture sequence takes no more pictures. An image without it has code at the word's place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SequenceStop(pub u32);

impl SequenceStop {
    pub const fn restart(self) -> Option<RestartReason> {
        match self.0 {
            1 => Some(RestartReason::ShutterFailed),
            2 => Some(RestartReason::PictureLost),
            3 => Some(RestartReason::LiveViewLost),
            5 => Some(RestartReason::LiveViewSilent),
            _ => None,
        }
    }
    pub const fn fault(self) -> Option<Fault> {
        match self.0 {
            4 => Some(Fault::DeviceLost),
            _ => None,
        }
    }
}

/// Why the card writer has closed the card until the next start. An image without the writer has a trap at the word's
/// place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CardStop(pub u32);

impl CardStop {
    pub const fn fault(self) -> Option<Fault> {
        const FOLDER: u32 = 1;
        const TABLE: u32 = 2;
        match self.0 {
            FOLDER | TABLE => Some(Fault::CardDamaged),
            _ => None,
        }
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

/// Root's word about the picture that the half press prepared (`xm1_trace_wire::next_shot`). 0 where it was not measured
/// and in an image whose Root does not write it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NextShot(pub u32);

impl NextShot {
    pub const fn release(self) -> ShutterRelease {
        match self.0 & 0xff {
            2 => ShutterRelease::TooSlow,
            3 => ShutterRelease::FlashRaised,
            4 => ShutterRelease::NotAllowed,
            5 => ShutterRelease::Off,
            _ => ShutterRelease::Free,
        }
    }
}
