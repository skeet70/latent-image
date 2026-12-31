//! What an exposure needs from its readout, and what follows from it, for a picture in P, S, A, M or SR+.

use crate::{conditions::{DarkFrame, Drive, Files}, record::StockData, shot::Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exposure { Picture, DarkFrame }

/// Stock's set of the readout's results, `0xe79e64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadoutParts(u32);
impl ReadoutParts {
    const RAW: Self = Self(0x001);
    /// The statistics and small pictures that the development reads.
    const MEASURED: Self = Self(0x18e);
    const SCREEN: Self = Self(0x020);
    const FIRST: Self = Self(0x040);
    const LATER: Self = Self(0x080);
    const SINGLE: Self = Self(0x200);
    pub const fn bits(self) -> u32 { self.0 }
    const fn and(self, other: Self) -> Self { Self(self.0 | other.0) }
    const fn and_if(self, wanted: bool, other: Self) -> Self { if wanted { self.and(other) } else { self } }

    /// `exposures_begun` counts from the press of the shutter button and holds this exposure.
    pub fn new(exposure: Exposure, drive: Drive, dark_frame: DarkFrame, exposures_begun: u32) -> Self {
        let first = exposures_begun == 1;
        let picture = exposure == Exposure::Picture;
        let single = drive == Drive::Single;
        Self(0)
            .and_if(picture || dark_frame == DarkFrame::Buffered, Self::RAW)
            .and_if(picture && first, Self::FIRST)
            .and_if(picture && single, Self::SINGLE)
            .and_if(picture, Self::SCREEN)
            .and(if single || first { Self::MEASURED } else { Self::LATER })
    }
}

/// Stock's code for how the picture was lit, record `+0x388`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lighting(pub u32);
impl Lighting { const FLASH: Self = Self(0); }

/// A picture that has been read out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadPicture {
    pub scene: Scene,
    pub drive: Drive,
    pub files: Files,
    /// The faces in the picture's list.
    pub faces: u32,
    pub face_detection: bool,
    /// Red-eye removal, as set when the last picture's record was opened.
    pub red_eye_removal: bool,
    pub lighting: Lighting,
    /// IMAGE DISP. is CONTINUOUS or 1.5 SEC, record `+0x38c`.
    pub review_waits: bool,
}

/// Recognised scenes in which red eyes stay.
const RED_EYES_STAY: [u8; 2] = [0x08, 0x49];
const FACE_USE: u32 = 0xa440;
const AFTER_FLASH: u8 = 2;
const ALWAYS: u8 = 3;

impl ReadPicture {
    /// `0xe75bf8`: whether the picture is searched for red eyes.
    pub fn red_eyes_searched(&self, stock: &impl StockData) -> bool {
        !matches!(self.scene, Scene::Recognised(scene) if RED_EYES_STAY.contains(&scene.code())) && self.drive == Drive::Single && self.files != Files::Raw && self.red_eye_removal && self.face_detection && self.faces != 0
            && match stock.configured(FACE_USE) { AFTER_FLASH => self.lighting == Lighting::FLASH, ALWAYS => true, _ => false }
    }

    /// `+0x2760`: whether more than the raw frame is developed.
    pub const fn developed(&self) -> bool {
        !matches!((self.drive, self.files), (Drive::Single, Files::Raw)) || self.review_waits
    }
}
