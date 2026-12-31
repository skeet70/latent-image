//! Message `0x3c11`, a shot's one reading of the light: how many cells of a frame are dark and how many bright, and the
//! factor by which that and the exposure's settings reduce a correction. 128 is the whole correction.
use crate::{colour::{Colours, Weights}, evaluation::CELLS, settings::{Curve, Setting, Settings}};
use core::num::NonZeroU32;

const FULL: u8 = 0x80;

/// The request without its callback.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Request {
    pub statistics: u32,
    /// Not 0: nothing is read, and the answer is 0.
    pub skipped: u32,
    /// Hundredths of a stop, like the two after it.
    pub sensitivity: i16,
    pub compensation: i16,
    pub level: i16,
    pub reference: i16,
    /// 1: the second set of settings.
    pub set: u32,
    pub white_balance: i16,
    pub _16: u16,
    /// Of a cell.
    pub size: [u32; 2],
    pub _20: u32,
    pub step: i32,
    pub follows_level: u32,
    pub _2c: [u32; 2],
}

const _: () = assert!(size_of::<Request>() == 0x34 && core::mem::offset_of!(Request, set) == 0x10 && core::mem::offset_of!(Request, step) == 0x24);

/// What the callback receives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Answer { factor: u8, _1: u8, dark: u16, bright: u16 }

pub trait Stock: Settings {
    /// Red, green, blue and green.
    fn cell(&self, cell: usize) -> [u32; 4];
    fn white_balance(&self, variant: i16) -> Weights;
    fn tone_curve(&self, number: u8) -> ToneCurve;
    fn tone(&self, curve: ToneCurve, value: Sample) -> u8;
    /// The level that belongs to stock's third profile.
    fn profile_level(&self) -> i32;
    /// By sensitivity, 1 to 5.
    fn sensitivity_class(&self, sensitivity: i16) -> u32;
}

/// Where one of stock's curves over 12 bits lies.
#[derive(Clone, Copy, Debug)]
pub struct ToneCurve(pub u32);

/// 12 bits.
#[derive(Clone, Copy, Debug)]
pub struct Sample(u16);

impl Sample {
    fn of(value: u64) -> Self { Self(((value >> 2) as u32).min(0xfff) as u16) }
    pub fn index(self) -> u32 { u32::from(self.0) }
}

/// Above the first byte's value, up to the second's.
#[derive(Clone, Copy)]
struct Range { above: Setting, to: Setting }

impl Range {
    fn read(self, settings: &impl Settings) -> [u16; 2] { [self.above, self.to].map(|bound| u16::from(settings.setting(bound))) }
}

/// The settings of a set.
struct Set {
    /// Dark and bright by sensitivity class, from class 0.
    ranges: [[Range; 2]; 4],
    dark: Curve<3>,
    bright: Curve<3>,
    /// Factors for up to the four steps, and past them.
    steps: Setting,
    /// The first of 13 factors by compensation.
    compensations: Setting,
    level: Curve<2>,
}

const fn ranges(first: u32) -> [Range; 2] {
    [Range { above: Setting(first + 1), to: Setting(first) }, Range { above: Setting(first + 3), to: Setting(first + 2) }]
}

/// `0xfe7cc4`, `0xfe7c5c`.
const SETS: [Set; 2] = [
    Set {
        ranges: [ranges(0xc757), ranges(0xc757), ranges(0xc75b), ranges(0xc75f)],
        dark: Curve { places: Setting(0xc77f), values: Setting(0xc782) },
        bright: Curve { places: Setting(0xc785), values: Setting(0xc788) },
        steps: Setting(0xc78b),
        compensations: Setting(0xc795),
        level: Curve { places: Setting(0xc7a2), values: Setting(0xc7a4) },
    },
    Set {
        ranges: [ranges(0xc76b), ranges(0xc76b), ranges(0xc76f), ranges(0xc773)],
        dark: Curve { places: Setting(0xc7aa), values: Setting(0xc7ad) },
        bright: Curve { places: Setting(0xc7b0), values: Setting(0xc7b3) },
        steps: Setting(0xc7b6),
        compensations: Setting(0xc7c0),
        level: Curve { places: Setting(0xc7cd), values: Setting(0xc7cf) },
    },
];

/// Thirds of a stop, from -2 to 2 stops.
const COMPENSATIONS: [i16; 13] = [-200, -167, -133, -100, -67, -33, 0, 33, 67, 100, 133, 167, 200];
const STEPS: Setting = Setting(0xa924);
const TONE_CURVE: Setting = Setting(0xc752);

/// `0xfe7d14`.
pub fn read(request: &Request, stock: &impl Stock) -> Answer {
    if request.skipped != 0 { return Answer::default(); }
    let set = if request.set == 1 { &SETS[1] } else { &SETS[0] };
    let [dark, bright] = request.count(set, stock);
    let [dark_factor, bright_factor] = [set.dark.at(dark, stock), set.bright.at(bright, stock)].map(|factor| u32::from(factor as u8));
    let cells = (dark_factor * bright_factor >> 7).min(u32::from(FULL));
    let settings = u32::from(request.step_factor(set, stock)) * u32::from(request.compensation_factor(set, stock)) * u32::from(request.level_factor(set, stock));
    Answer { factor: (cells * settings >> 21) as u8, _1: 0, dark, bright }
}

impl Request {
    /// The number of dark and of bright cells: `0xfe7788`, `0xfe780c`.
    fn count(&self, set: &Set, stock: &impl Stock) -> [u16; 2] {
        let class = stock.sensitivity_class(self.sensitivity) as usize;
        let [dark, bright] = set.ranges.get(class).unwrap_or(&set.ranges[3]).map(|range| range.read(stock));
        let weights = stock.white_balance(self.white_balance);
        let quarter = self.size[0].wrapping_mul(self.size[1]) / 4;
        let scale = NonZeroU32::new(quarter << 8).unwrap_or(NonZeroU32::MIN);
        let curve = stock.tone_curve(stock.setting(TONE_CURVE));
        let mut counts = [0; 2];
        for cell in 0..CELLS {
            let level = level(stock.cell(cell), &weights, scale, curve, stock);
            let within = |[above, to]: [u16; 2]| above < level && level <= to;
            if within(dark) { counts[0] += 1; } else if within(bright) { counts[1] += 1; }
        }
        counts
    }

    /// `0xfe7a38`.
    fn step_factor(&self, set: &Set, stock: &impl Stock) -> u8 {
        let mut step = 0;
        while step < 4 && self.step > i32::from(stock.setting(STEPS.plus(step))) { step += 1; }
        stock.setting(set.steps.plus(step))
    }

    /// `0xfe7ad0`.
    fn compensation_factor(&self, set: &Set, stock: &impl Stock) -> u8 {
        let place = COMPENSATIONS.iter().position(|compensation| *compensation == self.compensation);
        place.map_or(FULL, |place| stock.setting(set.compensations.plus(place as u32)))
    }

    /// `0xfe7b7c`.
    fn level_factor(&self, set: &Set, stock: &impl Stock) -> u8 {
        if self.follows_level == 0 { return FULL; }
        set.level.at(((stock.profile_level() + i32::from(self.level)) / 10) as u16, stock) as u8
    }
}

/// A cell's level: `0xfe765c`.
fn level([red, green, blue, other_green]: [u32; 4], weights: &Weights, scale: NonZeroU32, curve: ToneCurve, stock: &impl Stock) -> u16 {
    let sums = Colours { red, green: green.wrapping_add(other_green) >> 1, blue };
    let weights = Colours { red: weights.red, green: weights.green, blue: weights.blue };
    let Colours { red, green, blue } = sums.zip(weights, |sum, weight| u32::from(stock.tone(curve, Sample::of(u64::from(sum) * u64::from(weight) / u64::from(scale.get())))));
    ((3 * (red + 2 * green) + blue) / 10) as u16
}
