//! What our development takes from a picture's record.

use xm1_develop_settings::{
    record::Conversion,
    settings::{Color, DynamicRange, FilmSimulation, HighlightTone, IsoSetting, NoiseReduction, PictureSettings, ShadowTone, Sharpness, Step},
    shot::{Lens, LightSource, Noise, SceneTone, Sensitivity, Shot, Stops},
};
use xm1_raw_file::{COEFFICIENT_BLOCK_BYTES, RECORD_BYTES};

use crate::Push;

/// The place in the record that holds a value our development has no meaning for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unknown(pub usize);

struct Record<'a>(&'a [u8; RECORD_BYTES]);
impl Record<'_> {
    fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.0[at..at + 4].try_into().unwrap())
    }
    fn half(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }
    /// A word whose value is a half's.
    fn small<T: TryFrom<u32>>(&self, at: usize) -> Result<T, Unknown> {
        self.word(at).try_into().map_err(|_| Unknown(at))
    }
    fn signed(&self, at: usize) -> Result<i16, Unknown> {
        (self.word(at) as i32).try_into().map_err(|_| Unknown(at))
    }
    /// The step that the record keeps as its place in `order`.
    fn step(&self, at: usize, order: [Step; 5]) -> Result<Step, Unknown> {
        order.get(self.word(at) as usize).copied().ok_or(Unknown(at))
    }
    fn iso(&self, at: usize) -> Result<IsoSetting, Unknown> {
        let listed = match self.word(at) {
            // The menu's three limits of AUTO have codes of their own.
            0..=4 => 0,
            8 => 1,
            code @ 10..=25 => code as usize - 8,
            code @ 27..=28 => code as usize - 9,
            _ => return Err(Unknown(at)),
        };
        Ok(IsoSetting::ALL[listed])
    }
}

const RISING: [Step; 5] = [Step::Minus2, Step::Minus1, Step::Zero, Step::Plus1, Step::Plus2];
const FALLING: [Step; 5] = [Step::Plus2, Step::Plus1, Step::Zero, Step::Minus1, Step::Minus2];

pub fn settings(record: &[u8; RECORD_BYTES]) -> Result<PictureSettings, Unknown> {
    let record = Record(record);
    let film = match record.word(0x508) {
        0 => FilmSimulation::Provia,
        1 => FilmSimulation::Astia,
        3 => FilmSimulation::Velvia,
        4 => FilmSimulation::Monochrome,
        5 => FilmSimulation::Sepia,
        11 => FilmSimulation::ProNegStandard,
        12 => FilmSimulation::ProNegHigh,
        _ => return Err(Unknown(0x508)),
    };
    Ok(PictureSettings {
        film,
        dynamic_range: match record.word(0x2254) {
            1 => DynamicRange::Percent100,
            2 => DynamicRange::Percent200,
            3 => DynamicRange::Percent400,
            _ => return Err(Unknown(0x2254)),
        },
        highlight: HighlightTone(record.step(0x5f4, FALLING)?),
        shadow: ShadowTone(record.step(0x5f8, FALLING)?),
        // Monochrome is kept as 1.
        color: Color(match record.word(0x504) {
            0 | 1 => Step::Zero,
            2 => Step::Plus2,
            3 => Step::Plus1,
            4 => Step::Minus2,
            5 => Step::Minus1,
            _ => return Err(Unknown(0x504)),
        }),
        sharpness: Sharpness(record.step(0x500, RISING)?),
        noise_reduction: NoiseReduction(record.step(0x524, RISING)?),
    })
}

/// Refuses a picture of a scene position, of SR+ or of an effect: each has coefficients of its own.
fn ordinary(record: &Record) -> Result<(), Unknown> {
    if !matches!(record.word(0x4b4), 0x1f | 0x21..=0x25) {
        return Err(Unknown(0x4b4));
    }
    if record.word(0x530) != 0 {
        return Err(Unknown(0x530));
    }
    Ok(())
}

/// `record` has its changes, `block` comes from the file.
pub fn conversion(record: &[u8; RECORD_BYTES], block: &[u8; COEFFICIENT_BLOCK_BYTES]) -> Result<Conversion, Unknown> {
    let record = Record(record);
    let push = i8::try_from(record.word(0x1d3c) as i32).ok().and_then(Push::new).ok_or(Unknown(0x1d3c))?;
    Ok(Conversion { push: push.0, kind: record.0[0x188c], block: *block })
}

/// The faces' count, their first entry and an entry's length; the height lies at `HEIGHT` in it.
const FACES: usize = 0x1b74;
const FACE_BYTES: usize = 44;
const HEIGHT: usize = 30;

pub fn shot(record: &[u8; RECORD_BYTES]) -> Result<Shot, Unknown> {
    let record = Record(record);
    ordinary(&record)?;
    let faces = usize::from(record.0[FACES]);
    if FACES + FACE_BYTES * faces > RECORD_BYTES {
        return Err(Unknown(FACES));
    }
    Ok(Shot {
        iso: record.iso(0x4bc)?,
        sensitivity: Sensitivity(record.half(0x2244)),
        sensor_sensitivity: Sensitivity(record.half(0x224c)),
        exposure_values: [record.word(0x223c) as i32, record.word(0x2240) as i32],
        lens: Lens {
            focal_length: record.0[0x2220],
            aperture: record.0[0x2258],
            apertures: [Stops(record.signed(0x668)?), Stops(record.signed(0x664)?)],
            distance: record.word(0x2710),
            corrected: record.word(0x62c) == 0,
        },
        light: LightSource(record.small(0x2250)?),
        tone: SceneTone {
            lift: record.half(0x2246),
            gain_blend: record.0[0x2248],
            threshold: record.half(0x2264) as i16,
            sensor_level: record.half(0x2290),
        },
        noise: Noise { gain: record.half(0x2700), tag: record.0[0x2702], scale: record.half(0x2704), second_preset: record.word(0x2708) != 0 },
        second_capture: record.word(0x548) == 1,
        flash: record.half(0x6c2) != 0,
        largest_face: (0..faces).map(|face| record.half(FACES + FACE_BYTES * face + HEIGHT)).max().unwrap_or(0),
        grid: [record.small(0x448)?, record.small(0x44c)?],
        reduction_percent: record.0[0x270e],
    })
}
