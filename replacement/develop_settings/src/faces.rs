//! Whether a picture is developed with its faces measured.

use crate::{record::StockData, settings::FilmSimulation, shot::{LightSource, Scene}};

/// Stock's code for the flash of a shot, `+0x718`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashLight(pub u8);
impl FlashLight {
    const FIRST: Self = Self(1);
    const SECOND: Self = Self(2);
    pub const NONE: Self = Self(3);
}

/// Stock's code for the part of the sensor that was read, `+0x2204`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SensorWindow(pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceShot {
    pub scene: Scene,
    /// The menu's face detection, `+0x5a0`.
    pub detection: bool,
    pub found: u16,
    /// The first exposure since the release was pressed.
    pub first_exposure: bool,
    pub film: FilmSimulation,
    pub light: LightSource,
    pub flash: FlashLight,
    pub window: SensorWindow,
    /// Bits 12 and 13 of `+0x49c` are both set.
    pub combined_readout: bool,
}

/// `+0x2740` and `+0x2744`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measured {
    pub picture: bool,
    /// For the picture inside a RAW file.
    pub raw: bool,
}

/// How a scene decides, by its class in `0xd79890`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Not in light that hides skin.
    ByLight,
    Any,
    /// Only where the configuration allows it.
    Allowed,
    EveryExposure,
    /// Also with the menu's face detection off.
    Always,
}

mod key {
    pub const ALLOWED: u32 = 0x794e;
    pub const ALLOWED_RECOGNISED: u32 = 0x7952;
    pub const FLASH_WINDOW: u32 = 0x8300;
    pub const FIRST_FLASH: u32 = 0x871f;
    pub const FILM: u32 = 0xa63e;
    pub const FLASH: u32 = 0xa63f;
    pub const ASTIA: u32 = 0xa640;
    pub const VELVIA: u32 = 0xa642;
}

impl FaceShot {
    pub fn measured(&self, stock: &impl StockData) -> Measured {
        let rule = self.rule(stock);
        let wanted = if !self.detection { rule == Rule::Always && self.first_exposure } else {
            !self.combined_readout && match rule {
                Rule::EveryExposure => true,
                Rule::Allowed => self.first_exposure && stock.configured(key::ALLOWED) != 0,
                Rule::ByLight | Rule::Any | Rule::Always => self.first_exposure,
            }
        };
        let raw = wanted && self.found != 0 && stock.configured(self.permission(stock)) == 1;
        Measured { picture: raw && !(rule == Rule::ByLight && hides_skin(self.light)), raw }
    }

    fn rule(&self, stock: &impl StockData) -> Rule {
        match self.scene.code() {
            0x02..=0x04 | 0x1f | 0x21..=0x25 => Rule::ByLight,
            0x0f => Rule::EveryExposure,
            0x1a => Rule::Always,
            0x13 | 0x53 => Rule::Allowed,
            0x38 | 0x39 | 0x5c | 0x5d if stock.configured(key::ALLOWED_RECOGNISED) != 0 => Rule::Allowed,
            _ => Rule::Any,
        }
    }

    fn permission(&self, stock: &impl StockData) -> u32 {
        match self.flash {
            FlashLight::FIRST if self.window.0 < 2 && stock.configured(key::FLASH_WINDOW) != 0 => key::FIRST_FLASH,
            FlashLight::FIRST | FlashLight::SECOND => key::FLASH,
            _ => match self.film {
                FilmSimulation::Astia => key::ASTIA,
                FilmSimulation::Velvia => key::VELVIA,
                _ => key::FILM,
            },
        }
    }
}

const fn hides_skin(LightSource(code): LightSource) -> bool {
    matches!(code, 5..=12 | 23 | 24 | 28 | 35 | 45 | 55 | 61)
}
