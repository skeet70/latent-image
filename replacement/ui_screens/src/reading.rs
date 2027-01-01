//! The settings in use, from the property service and stock's live words.

use crate::adapter::AdapterLens;
use crate::live::LiveExposure;
use crate::scene::RecognizedScene;
use crate::state::*;
use crate::stored::{offered, Change, Stored};
use crate::values::*;
use settings_table::{self as table, PropertyId, Setting, StoredCode};

/// The dial positions whose exposure the settings hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExposureMode {
    Program,
    ShutterPriority,
    AperturePriority,
    Manual,
}

impl Settings {
    /// `Err` is the commit that replaces a code this version leaves out, such as stock's burst drive. Read again after it.
    pub fn read(mode: ExposureMode, live: LiveExposure, get: impl Fn(PropertyId) -> StoredCode) -> Result<Self, Change> {
        let read = Reader(get);
        let mut settings = Self {
            shooting: Shooting::Dial(read.exposure(mode, live)?),
            gain: read.gain(live)?,
            auto_iso: Some(read.auto_iso()?),
            white_balance: read.value()?,
            focus: read.value()?,
            metering: read.value()?,
            release: read.release(live.flash, FlashMode::SETTING)?,
            film: read.value()?,
            format: read.format()?,
            adapter: AdapterLens::read(&read.0),
        };
        // Stock takes ON where the position has not the stored mode.
        let modes = settings.flash_modes();
        if let Release::Single { flash } = &mut settings.release {
            if !modes.clone().any(|mode| mode == flash.mode) {
                flash.mode = FlashMode::Forced;
            }
        }
        Ok(settings)
    }
}

impl ExposureMode {
    /// The program of C's entry, a code of property `0xe9`. Its other codes are positions this version leaves out.
    fn at_custom(code: StoredCode) -> Option<Self> {
        Some(match code.0 {
            0 => Self::AperturePriority,
            1 => Self::ShutterPriority,
            2 => Self::Manual,
            3 => Self::Program,
            _ => return None,
        })
    }
}

impl Settings {
    /// At C stock's properties are those of the entry in use. `None` for an entry with a program this version leaves out.
    pub fn read_custom(bank: Bank, live: LiveExposure, get: impl Fn(PropertyId) -> StoredCode) -> Option<Result<Self, Change>> {
        const PROGRAM: PropertyId = PropertyId(0xe9);
        let mode = ExposureMode::at_custom(get(PROGRAM))?;
        Some(Self::read(mode, live, get).map(|settings| match settings.shooting {
            Shooting::Dial(exposure) => Self { shooting: Shooting::Custom { bank, exposure }, ..settings },
            Shooting::Custom { .. } | Shooting::Automatic { .. } => settings,
        }))
    }

    /// Stock's table `0x79944c` allows one value of each other setting here, and gives the two programs flash modes of
    /// their own.
    pub fn read_automatic(program: AutomaticProgram, live: LiveExposure, get: impl Fn(PropertyId) -> StoredCode) -> Result<Self, Change> {
        let read = Reader(get);
        let flash = Setting { id: PropertyId(match program { AutomaticProgram::Auto => 0x1ef, AutomaticProgram::SceneRecognition => 0x209 }), ..FlashMode::SETTING };
        Ok(Self {
            shooting: Shooting::Automatic {
                program, shutter: live.shutter(), aperture: live.aperture(), iso_limit: live.auto_iso_limit(),
                scene: RecognizedScene::from_code(live.scene).filter(|_| program == AutomaticProgram::SceneRecognition),
            },
            gain: Gain::automatic(live.sensitivity()),
            auto_iso: None,
            white_balance: WhiteBalance::Auto,
            focus: read.value()?,
            metering: Metering::Multi,
            release: read.release(live.flash, flash)?,
            film: live.film().unwrap_or(FilmSimulation::Provia),
            format: read.format()?,
            adapter: AdapterLens::read(&read.0),
        })
    }
}

struct Reader<Get>(Get);

impl<Get: Fn(PropertyId) -> StoredCode> Reader<Get> {
    fn value<T: Stored>(&self) -> Result<T, Change> {
        self.value_in(T::SETTING)
    }
    fn value_in<T: Stored>(&self, setting: Setting) -> Result<T, Change> {
        self.decoded(setting, offered::<T>().next().map(Stored::code), T::from_code)
    }
    /// `first` stands in where stock takes the default from the body's adjustment data.
    fn decoded<T>(&self, setting: Setting, first: Option<StoredCode>, decode: impl Fn(StoredCode) -> Option<T>) -> Result<T, Change> {
        let default = setting.default.filter(|code| decode(*code).is_some()).or(first).unwrap_or(StoredCode(0));
        decode((self.0)(setting.id)).ok_or(Change { property: setting.id, code: default })
    }

    fn exposure(&self, mode: ExposureMode, live: LiveExposure) -> Result<Exposure, Change> {
        let compensation = || self.value::<Stops>();
        Ok(match mode {
            ExposureMode::Program => Exposure::Program { shutter: live.shutter(), aperture: live.aperture(), compensation: compensation()? },
            ExposureMode::ShutterPriority => Exposure::ShutterPriority {
                shutter: self.value_in(table::shutter_priority::SETTING)?, aperture: live.aperture(), compensation: compensation()?,
            },
            // The lens limits the stored aperture, so the one in use is shown.
            ExposureMode::AperturePriority => Exposure::AperturePriority { shutter: live.shutter(), aperture: live.aperture(), compensation: compensation()? },
            ExposureMode::Manual => Exposure::Manual {
                shutter: self.value_in(table::shutter_manual::SETTING)?, aperture: live.aperture(), deviation: live.deviation(),
            },
        })
    }

    fn gain(&self, live: LiveExposure) -> Result<Gain, Change> {
        let fixed = self.decoded(table::iso_is_fixed::SETTING, None, |code| match code {
            table::iso_is_fixed::AUTO => Some(false),
            table::iso_is_fixed::FIXED => Some(true),
            _ => None,
        })?;
        // The DR bracket raises the ISO in use and leaves the stored one.
        let sensitivity = if fixed { Sensitivity::Fixed(live.fixed_iso().map_or_else(|| self.value(), Ok)?) } else { Sensitivity::Auto { picked: live.sensitivity() } };
        Gain::new(sensitivity, self.value()?)
            .map_err(|_| Change { property: table::dynamic_range::ID, code: DynamicRange::Dr100.code() })
    }

    fn auto_iso(&self) -> Result<AutoIso, Change> {
        let default = self.decoded(table::auto_iso_default::SETTING, None, |code| {
            use table::auto_iso_default::*;
            (ISO_6400..=ISO_200).contains(&code).then(|| Iso::from_code(StoredCode(table::iso::ISO_6400.0 - code.0)))?
        })?;
        let maximum = self.decoded(table::auto_iso_maximum::SETTING, None, |code| {
            use table::auto_iso_maximum::*;
            Iso::from_code(match code {
                ISO_400 => table::iso::ISO_400,
                ISO_800 => table::iso::ISO_800,
                ISO_1600 => table::iso::ISO_1600,
                ISO_3200 => table::iso::ISO_3200,
                ISO_6400 => table::iso::ISO_6400,
                _ => return None,
            })
        })?;
        let slowest = self.decoded(table::auto_iso_slowest_shutter::SETTING, None, |code| {
            use table::auto_iso_slowest_shutter::*;
            ShutterSpeed::named(match code {
                S_1_125 => "1/125",
                S_1_100 => "1/100",
                S_1_80 => "1/80",
                S_1_60 => "1/60",
                S_1_40 => "1/40",
                S_1_30 => "1/30",
                S_1_15 => "1/15",
                S_1_8 => "1/8",
                S_1_4 => "1/4",
                _ => return None,
            })
        })?;
        Ok(AutoIso::new(default, maximum, slowest))
    }

    fn release(&self, lever: Lever, flash_mode: Setting) -> Result<Release, Change> {
        Ok(Release::Bracket(match self.value::<Drive>()? {
            Drive::Single => {
                let flash = Flash { mode: self.value_in(flash_mode)?, compensation: self.value_in(table::flash_compensation::SETTING)?, lever };
                return Ok(Release::Single { flash });
            }
            Drive::ExposureBracket => Bracket::Exposure,
            Drive::IsoBracket => Bracket::Iso,
            Drive::FilmBracket => Bracket::Film,
            Drive::RangeBracket => Bracket::DynamicRange,
        }))
    }

    fn format(&self) -> Result<ImageFormat, Change> {
        let (size, aspect) = (self.value::<ImageSize>()?.code(), self.value::<Aspect>()?.code());
        self.decoded(table::image_quality::SETTING, Some(table::image_quality::NORMAL), |files| ImageFormat::from_codes(files, size, aspect))
    }
}
