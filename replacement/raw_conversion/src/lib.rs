//! A RAW conversion: the picture's record that `xm1_raw_file` restored, the settings laid over it, and what our development
//! takes from it.
#![no_std]

pub mod picture;

use xm1_develop_settings::settings::{DynamicRange, FilmSimulation, PictureSettings, Step};
use xm1_raw_file::RECORD_BYTES;

/// Brighter or darker than taken, in third stops from -3 to 9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Push(i8);
impl Push {
    pub const NONE: Self = Self(0);
    pub const fn new(thirds: i8) -> Option<Self> {
        if -3 <= thirds && thirds <= 9 { Some(Self(thirds)) } else { None }
    }
}

/// One of the 31 colour temperatures of the camera's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Temperature(u8);
impl Temperature {
    pub const KELVIN: [u16; 31] = [
        2500, 2550, 2650, 2700, 2800, 2850, 2950, 3000, 3100, 3200, 3300, 3400, 3600, 3700, 3800, 4000, 4200, 4300, 4500, 4800, 5000, 5300, 5600, 5900, 6300,
        6700, 7100, 7700, 8300, 9100, 10000,
    ];
    pub fn new(kelvin: u16) -> Option<Self> {
        Self::KELVIN.iter().position(|&listed| listed == kelvin).map(|index| Self(index as u8))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteBalance {
    /// What the camera measured when the picture was taken.
    Auto,
    Daylight,
    Shade,
    Fluorescent1,
    Fluorescent2,
    Fluorescent3,
    Incandescent,
    Underwater,
    Custom,
    Temperature(Temperature),
}

/// Where a white balance is kept in the record.
struct Balance {
    setting: u32,
    light_source: u32,
    gains: usize,
}
impl WhiteBalance {
    const fn kept(self) -> Balance {
        let (setting, light_source, gains) = match self {
            Self::Auto => (0, 0, 0x71c),
            Self::Daylight => (1, 5, 0x1894),
            Self::Shade => (2, 6, 0x189a),
            Self::Fluorescent1 => (3, 7, 0x18a0),
            Self::Fluorescent2 => (4, 8, 0x18a6),
            Self::Fluorescent3 => (5, 9, 0x18ac),
            Self::Incandescent => (6, 10, 0x18b2),
            Self::Underwater => (7, 24, 0x18be),
            Self::Custom => (8, 11, 0x18b8),
            Self::Temperature(Temperature(index)) => (10, 61, 0x18c4 + 6 * index as usize),
        };
        Balance { setting, light_source, gains }
    }
}

/// A shift of the white balance, from -9 to 9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift(i8);
impl Shift {
    pub const NONE: Self = Self(0);
    pub const fn new(steps: i8) -> Option<Self> {
        if -9 <= steps && steps <= 9 { Some(Self(steps)) } else { None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    Srgb,
    AdobeRgb,
}

/// How the camera was held, from the preview's Exif data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Level,
    UpsideDown,
    Clockwise,
    Counterclockwise,
}
impl Orientation {
    pub const fn from_exif(value: u16) -> Self {
        match value {
            3 => Self::UpsideDown,
            6 => Self::Clockwise,
            8 => Self::Counterclockwise,
            _ => Self::Level,
        }
    }
}

/// What the preview's Exif data says about the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub orientation: Orientation,
    /// `DateTimeOriginal` and `DateTimeDigitized`.
    pub dates: [[u8; 20]; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changes {
    pub push: Push,
    pub settings: PictureSettings,
    pub white_balance: WhiteBalance,
    /// `+0x4f8` and `+0x4fc`, in the order of stock's page.
    pub shift: [Shift; 2],
    pub color_space: ColorSpace,
}
impl Changes {
    /// The caller still sets the time of the conversion, `+0x1684`.
    pub fn apply(&self, taken: &Taken, record: &mut [u8; RECORD_BYTES]) {
        let mut record = Record(record);
        let shot_range = record.word(0x6c8);
        let range = match self.settings.dynamic_range {
            DynamicRange::Percent100 => 1,
            DynamicRange::Percent200 => 2,
            DynamicRange::Percent400 => 3,
        };
        record.put(0x1d3c, i32::from(self.push.0) as u32);
        record.put(0x1888, shot_range);
        for at in [0x520, 0x6c8, 0x2254] {
            record.put(at, range);
        }
        self.balance(&mut record);
        self.look(&mut record);
        self.start(taken, shot_range, range, &mut record);
    }

    fn balance(&self, record: &mut Record) {
        let kept = self.white_balance.kept();
        record.copy(kept.gains, 0x2224, 6);
        record.put(0x2250, kept.light_source);
        record.put(0x4f4, kept.setting);
        if let WhiteBalance::Temperature(Temperature(index)) = self.white_balance {
            record.put(0x5fc, index.into());
        }
        record.put(0x4f8, i32::from(self.shift[0].0) as u32);
        record.put(0x4fc, i32::from(self.shift[1].0) as u32);
    }

    fn look(&self, record: &mut Record) {
        const fn rising(step: Step) -> u32 {
            step as u32
        }
        const fn falling(step: Step) -> u32 {
            4 - step as u32
        }
        let settings = &self.settings;
        let film = match settings.film {
            FilmSimulation::Provia => 0,
            FilmSimulation::Astia => 1,
            FilmSimulation::Velvia => 3,
            FilmSimulation::Monochrome => 4,
            FilmSimulation::Sepia => 5,
            FilmSimulation::ProNegStandard => 11,
            FilmSimulation::ProNegHigh => 12,
        };
        let color = match (settings.film, settings.color.0) {
            (FilmSimulation::Monochrome, _) => 1,
            (FilmSimulation::Sepia, _) | (_, Step::Zero) => 0,
            (_, Step::Plus2) => 2,
            (_, Step::Plus1) => 3,
            (_, Step::Minus2) => 4,
            (_, Step::Minus1) => 5,
        };
        record.put(0x508, film);
        record.put(0x504, color);
        record.put(0x500, rising(settings.sharpness.0));
        record.put(0x524, rising(settings.noise_reduction.0));
        record.put(0x5f4, falling(settings.highlight.0));
        record.put(0x5f8, falling(settings.shadow.0));
        record.put(0x5f0, u32::from(self.color_space == ColorSpace::AdobeRgb));
    }

    /// What stock sets for every conversion.
    fn start(&self, taken: &Taken, shot_range: u32, range: u32, record: &mut Record) {
        record.put(0x1604, match taken.orientation {
            Orientation::Level => 1,
            Orientation::Clockwise => 2,
            Orientation::UpsideDown => 3,
            Orientation::Counterclockwise => 4,
        });
        record.put(0x578, 0);
        if record.word(0x4b4) == 0 {
            record.put(0x4b4, 0x21);
            record.put(0x638, 0x21);
            record.put(0x710, 0);
        }
        // Two exposures of one picture become one when the wider range is given up.
        if record.word(0x63c) == 2 && record.word(0x64c) != record.word(0x648) && matches!(shot_range, 2 | 3) && range == 1 {
            record.put(0x63c, 1);
            record.put(0x49c, 0x1011);
            record.0[0x19b4] = 1;
        }
        let several = u32::from(record.word(0x63c) != 0);
        for (at, value) in [(0x644, several), (0x4e8, several), (0x4f0, 1), (0x50c, 1), (0x2764, 1), (0x2754, 0), (0x275c, 0), (0x2768, 0), (0x2748, 1)] {
            record.put(at, value);
        }
        record.0[0x197e..0x1992].copy_from_slice(&taken.dates[0]);
        record.0[0x1992..0x19a6].copy_from_slice(&taken.dates[1]);
    }
}

struct Record<'a>(&'a mut [u8; RECORD_BYTES]);
impl Record<'_> {
    fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.0[at..at + 4].try_into().unwrap())
    }
    fn put(&mut self, at: usize, value: u32) {
        self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn copy(&mut self, from: usize, to: usize, bytes: usize) {
        self.0.copy_within(from..from + bytes, to);
    }
}
