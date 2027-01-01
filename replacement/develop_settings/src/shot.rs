//! What a picture's parameters take from the exposure and the lens. The offsets are the capture record's.

use crate::settings::IsoSetting;

/// An exposure index in hundredths of a stop: 500 is ISO 100, 600 is ISO 200.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sensitivity(pub u16);

/// Hundredths of a stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stops(pub i16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lens {
    /// `+0x2220`.
    pub focal_length: u8,
    /// `+0x2258`, in third stops.
    pub aperture: u8,
    /// `+0x668` and `+0x664`: the lens fully open, and as the picture was taken.
    pub apertures: [Stops; 2],
    /// `+0x2710`.
    pub distance: u32,
    /// `+0x62c`.
    pub corrected: bool,
}

/// Stock's code for the light source that white balance found or was set to, `+0x2250`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightSource(pub u8);

/// How bright parts of the scene were rendered, decided with the exposure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneTone {
    /// `+0x2246`: what the tone curve is raised by.
    pub lift: u16,
    /// `+0x2248`: the share of the second gain curve, of 128.
    pub gain_blend: u8,
    /// `+0x2264`.
    pub threshold: i16,
    /// `+0x2290`.
    pub sensor_level: u16,
}

/// The noise measured for the exposure, `+0x2700` to `+0x2708`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Noise {
    pub gain: u16,
    pub tag: u8,
    pub scale: u16,
    pub second_preset: bool,
}

/// Stock's code for a dial position or for the scene that SR+ recognised, `+0x4b4` and `+0x638`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneCode(u8);
impl SceneCode {
    pub const MANUAL: Self = Self(0x24);
    /// By code, the scene's number in the coefficient record, `0xd78088`. 0 has none.
    const NUMBERS: [u8; 0x68] = [
        0, 0, 2, 3, 4, 5, 35, 6, 8, 38, 39, 14, 11, 11, 16, 19,
        29, 32, 28, 25, 24, 23, 20, 22, 37, 53, 54, 49, 50, 55, 0, 1,
        0, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 52, 0, 17, 18,
        9, 10, 7, 7, 30, 31, 33, 34, 26, 27, 21, 0, 0, 0, 36, 53,
        40, 41, 42, 43, 44, 45, 46, 47, 48, 51, 0, 0, 5, 6, 8, 11,
        11, 29, 32, 25, 9, 10, 7, 7, 30, 31, 33, 34, 26, 27, 40, 41,
        42, 43, 44, 45, 46, 47, 48, 51,
    ];
    const SEVERAL_EXPOSURES: [u32; 2] = [0x19, 0x3f];

    /// Nothing for a code that stock's record has no number for, and for a picture made of several exposures, whose record needs more.
    fn new(code: u32) -> Option<Self> {
        let number = *Self::NUMBERS.get(code as usize)?;
        (number != 0 && !Self::SEVERAL_EXPOSURES.contains(&code)).then_some(Self(code as u8))
    }
    pub(crate) const fn code(self) -> u8 { self.0 }
    fn number(self) -> u32 { Self::NUMBERS.get(usize::from(self.0)).copied().map_or(0, u32::from) }
}

/// What the picture is developed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    /// The dial's own position.
    Set(SceneCode),
    /// By SR+.
    Recognised(SceneCode),
}
impl Scene {
    const SR_PLUS: u32 = 1;

    /// `several_exposures` is bit 10 of `+0x710`.
    pub fn new(position: u32, recognised: u32, several_exposures: bool) -> Option<Self> {
        if position != Self::SR_PLUS { return SceneCode::new(position).map(Self::Set); }
        if several_exposures { None } else { SceneCode::new(recognised).map(Self::Recognised) }
    }
    pub(crate) const fn code(self) -> u8 { match self { Self::Set(scene) | Self::Recognised(scene) => scene.code() } }
    pub(crate) fn number(self) -> u32 { match self { Self::Set(scene) | Self::Recognised(scene) => scene.number() } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    pub scene: Scene,
    pub iso: IsoSetting,
    /// `+0x2244`: what the picture is developed for.
    pub sensitivity: Sensitivity,
    /// `+0x224c`: what the sensor was read out at.
    pub sensor_sensitivity: Sensitivity,
    /// `+0x223c` and `+0x2240`.
    pub exposure_values: [i32; 2],
    pub lens: Lens,
    pub light: LightSource,
    pub tone: SceneTone,
    pub noise: Noise,
    /// `+0x548`.
    pub second_capture: bool,
    /// `+0x6c2`.
    pub flash: bool,
    /// The height of the largest face found, 0 without one.
    pub largest_face: u16,
    /// `+0x448` and `+0x44c`.
    pub grid: [u16; 2],
    /// `+0x270e`.
    pub reduction_percent: u8,
}

/// One development of the shot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pass {
    pub noise_reduction: bool,
    pub reduction: Reduction,
}

/// The raw frame's height over two thirds of the picture's width, with twelve bits of fraction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reduction(pub u32);
impl Reduction {
    pub(crate) const fn quarters(self) -> u32 { let quarters = self.0 / 1024; if quarters > 40 { 40 } else { quarters } }
}
