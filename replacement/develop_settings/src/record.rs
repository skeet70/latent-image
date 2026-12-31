//! The record that the coefficient tables are read by, in stock's layout.

use crate::{settings::{IsoSetting, PictureSettings}, shot::{LightSource, Pass, Scene, Sensitivity, Shot}};

/// Data of the owner's camera that no image of ours carries.
pub trait StockData {
    /// The adjustment data of the camera's own flash.
    fn configured(&self, key: u32) -> u8;
    /// A row of the table at `0xd797a4`: a light source's code and its group.
    fn light_source(&self, row: LightRow) -> [u16; 2];

    fn configured_half(&self, key: u32) -> u16 { u16::from_le_bytes([self.configured(key), self.configured(key + 1)]) }
}

/// Below `LightRow::COUNT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightRow(u32);
impl LightRow {
    pub const COUNT: u32 = 59;
    pub const fn index(self) -> u32 { self.0 }
}

mod key {
    /// Nine rising sensitivities.
    pub const SENSITIVITY_BANDS: u32 = 0xa910;
    pub const FINE_BAND_START: u32 = 0xa922;
    pub const FILTER_LEVEL: u32 = 0xbbf6;
    pub const LENS_LEVEL: u32 = 0x1_8ac0;
    /// Fourteen rising focal lengths.
    pub const FOCAL_ZONES: u32 = 0x3e_3d40;
}

/// `0x244` bytes. The fields without a name are stock's constants for a still picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Record {
    /// The stage switches, filled from the pass's template.
    pub stages: [u32; 55],
    pub _dc: [u32; 2],
    pub kind: u32,
    pub effect: u32,
    pub scene_recognised: u32,
    pub reduction_quarters: u32,
    pub sensitivity_band: u32,
    pub _f8: u32,
    pub highlight: u32,
    pub shadow: u32,
    pub film: u32,
    pub _108: u32,
    pub color: u32,
    pub _110: u32,
    pub sharpness: u32,
    pub tone_lift: u16,
    pub focal_length: u8,
    pub aperture: u8,
    pub exposure_values: [i32; 2],
    pub light: u32,
    pub second_capture: u32,
    pub fine_band: u32,
    pub sensitivity: u32,
    pub _134: [u32; 7],
    pub largest_face: u32,
    pub dynamic_range: u32,
    pub sensor_band: u32,
    pub _15c: u32,
    pub _160: [u32; 3],
    pub focal_zone: u32,
    pub _170: [u32; 3],
    pub _17c: u32,
    pub _180: [u32; 3],
    pub noise_reduction_off: u32,
    pub _190: u32,
    pub noise_reduction: u32,
    pub gain_blend: u8,
    pub _199: u8,
    pub sensor_level: u16,
    pub iso: u32,
    pub noise_gain: u16,
    pub noise_tag: u8,
    pub _1a3: u8,
    pub noise_scale: u16,
    pub gain_percent: u16,
    pub reduction_step: u32,
    pub converted: u8,
    pub reduction_percent: u8,
    pub _1ae: u8,
    pub conversion_kind: u8,
    pub _1b0: u32,
    pub flash: u32,
    pub _1b8: u32,
    pub noise_preset: u32,
    pub _1c0: [u32; 8],
    pub filter_level: u32,
    pub lens_uncorrected: u32,
    pub apertures: [i16; 2],
    pub conversion_block: [u8; 57],
    pub _225: [u8; 3],
    pub _228: u32,
    pub _22c: u32,
    pub threshold: i32,
    pub grid: [u16; 2],
    pub distance: u32,
    pub _23c: [u32; 2],
}

const _: () = assert!(size_of::<Record>() == 0x244);

/// What selects the coefficients when a RAW is developed again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conversion {
    /// Third stops, from -3 to 9.
    pub push: i8,
    pub kind: u8,
    pub block: [u8; 57],
}

fn band(sensitivity: Sensitivity, stock: &impl StockData) -> u32 {
    (0..9).take_while(|index| sensitivity.0 >= stock.configured_half(key::SENSITIVITY_BANDS + 2 * index)).count() as u32
}

/// Tens for the stop and units for the third above the start, 0 from five stops up and 100 below it.
fn fine_band(Sensitivity(value): Sensitivity, stock: &impl StockData) -> u32 {
    let start = u32::from(stock.configured(key::FINE_BAND_START)) * 100;
    let value = u32::from(value);
    if value < start { return 100; }
    if value >= start + 500 { return 0; }
    let third = match value % 100 { 0..=32 => 0, 33..=66 => 1, _ => 2 };
    third + (value - start) / 100 * 10
}

fn focal_zone(focal_length: u8, stock: &impl StockData) -> u32 {
    let before = focal_length.wrapping_sub(1);
    (0..14).take_while(|index| before > stock.configured(key::FOCAL_ZONES + index)).count() as u32
}

fn filter_level(stock: &impl StockData) -> u32 {
    let level = stock.configured(key::FILTER_LEVEL);
    u32::from((10..16).contains(&level) && stock.configured(key::LENS_LEVEL) >= level)
}

/// The first row answers for code 0. A code without a row is in group 0.
fn light_group(LightSource(code): LightSource, stock: &impl StockData) -> u32 {
    let group = |row| stock.light_source(LightRow(row));
    if code == 0 { return u32::from(group(0)[1]); }
    (1..LightRow::COUNT).map(group).find(|row| row[0] == u16::from(code)).map_or(0, |row| u32::from(row[1]))
}

impl Record {
    pub fn converted(self, conversion: &Conversion) -> Self {
        Self {
            reduction_step: self.reduction_step.wrapping_add_signed(-i32::from(conversion.push)),
            converted: 1,
            _1ae: 1,
            conversion_kind: conversion.kind,
            conversion_block: conversion.block,
            ..self
        }
    }

    pub fn new(picture: &PictureSettings, shot: &Shot, pass: &Pass, stock: &impl StockData) -> Self {
        Self {
            stages: [0; 55],
            _dc: [0; 2],
            kind: shot.scene.number(),
            effect: 0,
            scene_recognised: u32::from(matches!(shot.scene, Scene::Recognised(_))),
            reduction_quarters: pass.reduction.quarters(),
            sensitivity_band: band(shot.sensitivity, stock),
            _f8: 2,
            highlight: picture.highlight_index(),
            shadow: picture.shadow_index(),
            film: picture.film_index(),
            _108: 0,
            color: picture.color_index(),
            _110: 0,
            sharpness: picture.sharpness_index(),
            tone_lift: shot.tone.lift,
            focal_length: shot.lens.focal_length,
            aperture: shot.lens.aperture,
            exposure_values: shot.exposure_values,
            light: light_group(shot.light, stock),
            second_capture: u32::from(shot.second_capture),
            fine_band: if shot.iso == IsoSetting::Auto { fine_band(shot.sensitivity, stock) } else { 100 },
            sensitivity: u32::from(shot.sensitivity.0),
            _134: [0; 7],
            largest_face: u32::from(shot.largest_face),
            dynamic_range: picture.range_index(),
            sensor_band: band(shot.sensor_sensitivity, stock),
            _15c: 1,
            _160: [0; 3],
            focal_zone: focal_zone(shot.lens.focal_length, stock),
            _170: [0; 3],
            _17c: 1,
            _180: [0; 3],
            noise_reduction_off: u32::from(!pass.noise_reduction),
            _190: 0,
            noise_reduction: picture.noise_reduction_index(),
            gain_blend: shot.tone.gain_blend,
            _199: 0,
            sensor_level: shot.tone.sensor_level,
            iso: shot.iso.index(),
            noise_gain: shot.noise.gain,
            noise_tag: shot.noise.tag,
            _1a3: 0,
            noise_scale: shot.noise.scale,
            gain_percent: 100,
            reduction_step: 9,
            converted: 0,
            reduction_percent: shot.reduction_percent,
            _1ae: 0,
            conversion_kind: 0,
            _1b0: 0,
            flash: u32::from(shot.flash),
            _1b8: 0,
            noise_preset: u32::from(shot.noise.second_preset),
            _1c0: [0; 8],
            filter_level: filter_level(stock),
            lens_uncorrected: u32::from(!shot.lens.corrected),
            apertures: shot.lens.apertures.map(|stops| stops.0),
            conversion_block: [0; 57],
            _225: [0; 3],
            _228: 1,
            _22c: 0,
            threshold: i32::from(shot.tone.threshold),
            grid: shot.grid,
            distance: shot.lens.distance,
            _23c: [0; 2],
        }
    }
}
