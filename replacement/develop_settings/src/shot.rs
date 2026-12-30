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

/// A shot in P, S, A or M.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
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
