//! Property service codes to values, where the code is bound: `reports/settings-byte-map-150.md` and
//! `reports/custom-settings.md` section 7. The drive codes are byte-read at `0xd598a0`'s callers, the white balance and
//! ISO codes in the menu nodes `0x7866f8` and `0x7851c4` with their tables.

use crate::values::{DynamicRange, Drive, FilmSimulation, FocusMode, ImageSize, Iso, JpegQuality, Sensitivity, WhiteBalance};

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
impl Sensitivity {
    /// Properties `0x146` and `0x141` in P, S, A and M. Under AUTO, `0x141` holds the limit and not a sensitivity.
    pub fn from_setting_codes(fixed: u32, iso: u32) -> Result<Self, UnknownSettingCode> {
        match fixed {
            0 => Ok(Self::Auto { picked: None }),
            1 => Iso::from_setting_code(iso).map(Self::Fixed),
            _ => Err(UnknownSettingCode(fixed)),
        }
    }
}
/// Property `0x141`.
impl FromSettingCode for Iso {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        const ISO_200: u32 = 8;
        const ISO_6400: u32 = 23;
        match code {
            ISO_200..=ISO_6400 => Ok(Self::at((code - ISO_200 + 1) as u8)),
            7 => Ok(Self::at(0)),
            0x19 => Ok(Self::at(17)),
            0x1a => Ok(Self::at(18)),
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
/// Property `0xed`. Codes 7, 8 and 10 are in no menu.
impl FromSettingCode for WhiteBalance {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Auto),
            1 => Ok(Self::Fine),
            2 => Ok(Self::Shade),
            3 => Ok(Self::Fluorescent1),
            4 => Ok(Self::Fluorescent2),
            5 => Ok(Self::Fluorescent3),
            6 => Ok(Self::Incandescent),
            9 => Ok(Self::Custom),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
/// Property `0x129`. Code 5 is tracking, which this version leaves out.
impl FromSettingCode for FocusMode {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Multi),
            2 => Ok(Self::Area),
            3 => Ok(Self::Continuous),
            4 => Ok(Self::Manual),
            _ => Err(UnknownSettingCode(code)),
        }
    }
}
/// Which files a shot makes, without their size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    Raw,
    Jpeg { quality: JpegQuality, with_raw: bool },
}
/// Property `0xfa`.
impl FromSettingCode for FileKind {
    fn from_setting_code(code: u32) -> Result<Self, UnknownSettingCode> {
        match code {
            0 => Ok(Self::Jpeg { quality: JpegQuality::Fine, with_raw: false }),
            1 => Ok(Self::Jpeg { quality: JpegQuality::Normal, with_raw: false }),
            2 => Ok(Self::Jpeg { quality: JpegQuality::Fine, with_raw: true }),
            3 => Ok(Self::Jpeg { quality: JpegQuality::Normal, with_raw: true }),
            4 => Ok(Self::Raw),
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
