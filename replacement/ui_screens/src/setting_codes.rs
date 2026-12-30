//! Property service codes to values, where the code is bound: `reports/settings-byte-map-150.md` and
//! `reports/custom-settings.md` section 7. The drive codes are byte-read at `0xd598a0`'s callers.

use crate::values::{DynamicRange, Drive, FilmSimulation, ImageSize, Iso, Sensitivity};

/// A stored code this version has no value for: one it leaves out, or one nobody has bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnknownSettingCode(pub u32);

pub trait FromSettingCode: Sized {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode>;
}

/// Property `0xfe`.
impl FromSettingCode for FilmSimulation {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Provia),
            1 => Ok(Self::Astia),
            3 => Ok(Self::Velvia),
            0xb => Ok(Self::Monochrome),
            0xc => Ok(Self::Sepia),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
/// Property `0x104`.
impl FromSettingCode for DynamicRange {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Auto),
            1 => Ok(Self::Dr100),
            2 => Ok(Self::Dr200),
            3 => Ok(Self::Dr400),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
/// Property `0x141`. The codes of L100, H12800 and H25600 are not bound.
impl FromSettingCode for Sensitivity {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        const ISO_200: u32 = 8;
        const ISO_6400: u32 = 23;
        match code {
            ISO_200..=ISO_6400 => Ok(Self::Fixed(Iso::at((code - ISO_200 + 1) as u8))),
            0x1b => Ok(Self::Auto { picked: None }),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
/// Property `0x1b1`. Code 1 is burst, which this version leaves out.
impl FromSettingCode for Drive {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Single),
            4 => Ok(Self::RangeBracket),
            5 => Ok(Self::FilmBracket),
            6 => Ok(Self::ExposureBracket),
            7 => Ok(Self::IsoBracket),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
/// Property `0xf6`.
impl FromSettingCode for ImageSize {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Large),
            1 => Ok(Self::Medium),
            2 => Ok(Self::Small),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
