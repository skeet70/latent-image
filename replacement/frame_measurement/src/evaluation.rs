//! Message 0x3d01: from the last measurements of `0x3d00` to the exposure of the next frame, for live view and for a half
//! press. Levels are hundredths of a stop.

use crate::measurement::{change_keys, Plane, Planes, CELLS, FRAMES};

type History = [i16; FRAMES];

/// What the half press (`0xf236ac`) or live view (`0xf2e67c`) asks for.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    start: u32,
    pub mode: u32,
    _8: u32,
    pub _c: u32,
    _10: [u32; 3],
    pub frame_time: u32,
    pub _20: u32,
    held_film: u16,
    pub compensation: i16,
    least: i16,
    time_shift: i16,
    _2c: u32,
    pub movie: u32,
    /// The exposure time the current frame has.
    pub current_time: u32,
    pub target: u16,
    /// How often the current frame counts beside the held ones.
    current_weight: u16,
    tolerance: i16,
    most: i16,
    percent: u8,
    _41: u8,
    pub aperture: i16,
    /// Exposure time as stock numbers it.
    pub time: u32,
    _48: u32,
    pub film: u32,
    _50: u32,
    pub exposure: i16,
    exposure_limit: i16,
    raised_gain: i16,
    pub kind: u8,
    _5b: u8,
    pub _5c: u32,
    faces: u32,
    _64: u32,
    pub scene: u32,
    pub _6c: i16,
    _6e: u16,
    _70: u32,
    film_gain: u32,
    _78: [u32; 2],
    /// Not 0: the scene's level stands without corrections.
    uncorrected: u32,
    preset: u16,
    _86: u16,
    two_levels: u32,
    pub series: u32,
    _90: u32,
    flash: u32,
    _98: [u32; 4],
    _a8: u32,
    _ac: u32,
    /// Row of stock's program table.
    pub program: u32,
    _b4: u32,
    exposes: u32,
    pub profile: u32,
    pub adjustment: u32,
    /// 0 without.
    pub own_adjustment: u32,
    pub counters: [u32; 2],
    _d0: u32,
    fixed: u32,
    _d8: u32,
    pressed: u8,
    pub step_kind: u8,
    _de: u16,
    own_time: u32,
}

/// The words `0x3d00` and stock's focus code share with it.
#[repr(C)]
pub struct State {
    _0: [u32; 6],
    frame_mode: u32,
    _1c: [u32; 32],
    narrow: u32,
    _a0: [u32; 2],
    pub request: Request,
    _18c: [u32; 8],
    pub callback: u32,
    /// Frames in a row beyond `0x3d00`'s bounds.
    brighter: u16,
    darker: u16,
    _1b4: [u16; 9],
    /// Scene, centre, whole, border, spot, masked, standard, metering scene, exposure and both windows.
    levels: [i16; 11],
    found: u32,
    level: i16,
    with_selection: i16,
    /// The corrected level the next exposure starts from.
    corrected: i16,
    selection_level: i16,
    selection_first: i16,
    selection_second: i16,
    selected: [i16; 10],
    /// What `Stock::with_selection` found beside the level.
    selection_details: [i16; 6],
    selection_word: u32,
    _210: [u16; 4],
    _218: i16,
    _21a: [u16; 33],
    /// The last ones `Stock::corrected` applied.
    corrections: Corrections,
    gain_corrections: [i16; 2],
    change: i16,
    _2ae: u16,
    pub scene_level: i16,
    next_level: i16,
    /// By the standard correction, by that of mode 11, and by the profile's own.
    levels_by_correction: [i16; 3],
    _2ba: u16,
    brightness: Plane,
    _4bc: u32,
    pub profile: [u32; 42],
    _568: u32,
    pub selected_areas: u32,
    _570: [u32; 31],
    slot: u8,
    slots: u8,
    level_history: History,
    histories: [History; 12],
    _726: [u16; 13],
    selected_slot: u8,
    selected_slots: u8,
    selected_history: History,
    _75a: [u16; 159],
    pub adjustment: [u32; 75],
    pub own_adjustment: [u32; 134],
    /// Red, green and blue.
    colours: [Plane; 3],
    /// All four planes on the adjustment's level.
    shifted: [Plane; 4],
    pressed: Pressed,
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Request>() == 0xe4 && offset_of!(Request, film) == 0x4c && offset_of!(Request, exposes) == 0xb8 && offset_of!(Request, pressed) == 0xdc);
    assert!(offset_of!(State, callback) == 0x1ac && offset_of!(State, levels) == 0x1c6 && offset_of!(State, corrections) == 0x25c);
    assert!(offset_of!(State, gain_corrections) == 0x2a8 && offset_of!(State, scene_level) == 0x2b0 && offset_of!(State, brightness) == 0x2bc);
    assert!(offset_of!(State, profile) == 0x4c0 && offset_of!(State, slot) == 0x5ec && offset_of!(State, adjustment) == 0x898);
    assert!(offset_of!(State, own_adjustment) == 0x9c4 && offset_of!(State, colours) == 0xbdc);
    assert!(offset_of!(Request, compensation) == 0x26 && offset_of!(Request, faces) == 0x60 && offset_of!(Request, uncorrected) == 0x80 && offset_of!(Request, program) == 0xb0);
    assert!(offset_of!(State, corrected) == 0x1e4 && offset_of!(State, selected) == 0x1ec && offset_of!(State, pressed) == 0x19dc);
    assert!(offset_of!(State, levels_by_correction) == 0x2b4 && offset_of!(State, selected_areas) == 0x56c && offset_of!(State, selected_history) == 0x742);
};

/// The history each of `State::levels` comes from.
const LEVEL_SOURCES: [usize; 11] = [0, 1, 10, 2, 3, 4, 5, 6, 7, 8, 9];
/// In `State::adjustment`, the brightness the adjustment starts from.
const ADJUSTMENT_LEVEL: usize = 0x1e / 2;

const RECORDS: usize = 20;
/// The last evaluations.
#[repr(C)]
pub struct Records {
    index: u8,
    count: u8,
    levels: [i16; RECORDS],
    _2a: [i16; RECORDS],
    _52: [i16; RECORDS],
    _7a: [u16; 761],
    corrections: [[i16; 38]; RECORDS],
}
const _: () = assert!(core::mem::offset_of!(Records, _7a) == 0x7a);

/// The program's limits of the exposure time, and whether they moved.
#[repr(C)]
pub struct Limits { moved: u32, bounds: [u32; 2] }

/// Beside the planes stock compares: the profile's references, less its own.
#[repr(C)]
pub struct Comparison {
    _0: [u16; 2],
    adjustment: i16,
    standard: i16,
    metering_scene: i16,
    exposure: i16,
    centre: i16,
    spot: i16,
    first_window: i16,
    border: i16,
    masked: i16,
    second_window: i16,
    whole: i16,
    base: i16,
    corrected: [i16; 2],
    by_correction: [i16; 2],
    _24: [u16; 16],
    selection: [i16; 4],
    selected: [i16; 10],
    highlights: [i16; 10],
    references: [i16; 4],
}
const _: () = assert!(size_of::<Comparison>() == 0x7c && core::mem::offset_of!(Comparison, selection) == 0x44);

/// What a half press with a fixed exposure keeps for the next one.
#[repr(C)]
#[derive(Clone, Copy)]
struct Pressed { time: i16, aperture: i16, film: i16 }

/// One entry of the table stock evaluates for a profile.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Evaluated {
    pub level: i16,
    _2: u16,
    pub time: u32,
    _8: u16,
    /// Bytes 10 to 19 and 26.
    pub levels: [i16; 5],
    _14: [u16; 3],
    pub last: i16,
    pub kind: u32,
    _20: [u32; 13],
}
const _: () = assert!(size_of::<Evaluated>() == 84 && core::mem::offset_of!(Evaluated, last) == 26);

/// The entry of the table: contrast and saturation, by number.
pub type Entry = [u8; 2];

/// What is to be exposed: the level that time and aperture answer, and that of the film.
#[derive(Clone, Copy)]
pub struct Exposure { level: i16, pub film: i16, settled: bool }

/// Tenths of a stop between which all corrections together stay.
const MOST_RAISED: u32 = 0x641e;
const MOST_LOWERED: u32 = 0x641f;
/// Halfword of `State::adjustment` that takes the frame's level, words with the profile's own entry and with whether a
/// fixed exposure compares.
const ADJUSTMENT_FRAME: usize = 0x38 / 4;
const ADJUSTMENT_ENTRY: usize = 1;
const ADJUSTMENT_COMPARES: usize = 10;
/// Words of `State::profile` that point to `State::shifted`.
const PROFILE_PLANES: usize = 18;
/// Modes whose exposure time is the owner's.
const OWN_TIME_MODES: [u32; 4] = [46, 47, 54, 56];

/// What stock's corrections add to the scene's level: contrast, colour, area and extra first.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Corrections([i16; 38]);

impl Corrections {
    pub const NONE: Self = Corrections([0; 38]);
    pub fn first(&self) -> [i16; 10] { let [first @ .., _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _] = self.0; first }
}

/// One round of corrections: the standard one, or the profile's own.
pub struct Round { pub standard: bool, pub contrast: u32, pub variant: u32, extra_bit: u8, preset: u16 }

/// Which corrections are on.
const EXTRA_CORRECTIONS: u32 = 0x6394;
const EXTRA_SCALE: u32 = 2500;
/// The film speed the extra correction is made for.
const STANDARD_FILM: u32 = 3;
/// The mode whose correction is kept beside the current one.
const SECOND_MODE: u32 = 11;
/// Words of `State::profile`.
const PROFILE_MODE: usize = 2;
const PROFILE_PRESET: usize = 25;
const PROFILE_VARIANT: usize = 28;
const PROFILE_FACES: usize = 30;
const PROFILE_CONTRAST: usize = 33;

impl Records {
    fn advance(&mut self, keeps: bool) {
        let index = usize::from(self.index).min(RECORDS - 1);
        if !keeps {
            self._52[index] = 0;
            self.corrections[index] = [0; 38];
        }
        self.index = if self.index.wrapping_add(1) > 19 { 0 } else { self.index + 1 };
        self.count = if self.count.wrapping_add(1) > 19 { 20 } else { self.count + 1 };
    }
}

pub trait Stock {
    fn divide_signed(&self, dividend: i32, divisor: i32) -> i32;
    fn film_level(&self, film: u32) -> i16;
    fn limits(&self, program: u32, frame_time: u32) -> [u32; 2];
    fn key(&self, key: u32) -> u8;
    fn contrast(&self, level: i16, brightness: &Plane, round: &Round, movie: u32, corrections: &mut Corrections);
    fn colour(&self, level: i16, colours: &[Plane; 3], round: &Round, corrections: &mut Corrections);
    fn area(&self, level: i16, levels: [i16; 4], brightness: &Plane, corrections: &mut Corrections);
    fn extra(&self, level: i16, scale: u32, levels: [i16; 3], brightness: &Plane, colours: &[Plane; 3], preset: u16, film: i16, corrections: &mut Corrections);
    /// The scene's level with a mode's corrections, which it also records.
    fn corrected(&self, state: &mut State, records: &mut Records, mode: u32, corrections: &Corrections, own: bool) -> i16;
    /// The number of selected areas, which core 0 writes.
    fn selected_areas(&self) -> u32;
    fn selected_area(&self, areas: u32, area: usize) -> i16;
    /// The level between the selected areas' and the frame's.
    fn with_selection(&self, state: &mut State, selected: i16, level: i16) -> i16;
    fn film_pair(&self, film_gain: u32) -> [u8; 2];
    fn highlights(&self, level: i16, brightness: &Plane, colours: &[Plane; 3], corrections: &mut Corrections);
    fn highlight_correction(&self, film: &[u8; 2], cells: u16, uncorrected: u32) -> i16;
    fn selection_correction(&self, film: &[u8; 2], selected: bool) -> i16;
    fn has_selection(&self) -> bool;
    /// The brightest cells of the shifted planes.
    fn brightest(&self, level: i16, planes: &[Plane; 4], corrections: &mut Corrections);
    fn plane_address(&self, plane: &Plane) -> u32;
    /// Fills the table of entries from the profile and the adjustment, chooses the one that answers `level` and records it with
    /// `own_time` or its own. Returns it and the level of the first one.
    fn evaluate(&self, state: &mut State, comparison: &mut Comparison, level: i16, own_time: Option<u32>) -> (Entry, i16);
    fn is_pressed_program(&self, program: u32) -> bool;
    fn exposure_level(&self, time: u32, frame_time: u32) -> i16;
    /// The film's level in an entry of the table, its decade included.
    fn entry_film(&self, entry: Entry) -> i16;

    /// The number of an exposure time, and its opposite.
    fn time_index(&self, time: u32) -> u32;
    fn time(&self, index: u32) -> u32;
    /// The longest time of the program, as an index.
    fn longest(&self, program: u32, frame_time: u32) -> u32;
    /// Whether the program goes straight to the owner's time.
    fn is_direct(&self, program: u32) -> bool;
    /// Four levels around the target: for the frame, and on the way there.
    fn spread(&self, answer: &mut Answer, request: &Request, level: i16) -> [i16; 4];
    fn direct_step(&self, answer: &mut Answer, request: &Request, exposure: &Exposure, level: i16, time: u32, value: &mut i16, corrections: &mut Corrections) -> [i16; 4];
    /// The levels at which the program leaves a time for a shorter and for a longer one.
    fn reach(&self, request: &Request, time: u32, first: u32, last: u32) -> [i16; 2];
    /// Goes further than one time, as far as `level` needs.
    fn settle(&self, request: &Request, longer: bool, first: u32, last: u32, next: &mut u32, level: &mut i16);
    fn step(&self, answer: &mut Answer, level: i16, times: [u32; 2], first: u32, last: u32, series: u32) -> [i16; 4];
    /// Fills the table's head for a level without a profile.
    fn unadjusted(&self, state: &mut State, level: i16);
    fn found(&self, request: &Request, level: i16, change: i16) -> u32;
    /// Keeps the scene's level and the next one beside the frame's planes.
    fn record(&self, levels: [i16; 2]);
    fn compensation_level(&self, compensation: i16) -> i16;
    fn gain_word(&self, gain: i16) -> u32;
    fn set_steady(&self, steady: bool);
    fn set_compensation(&self, compensation: i16);
}

impl Request {
    /// The key of the most the extra correction may lower the level, in tenths of a stop.
    fn compensation_key(&self) -> u32 {
        match self.compensation {
            -200 => 0x6532,
            -167 => 0x6531,
            -133 => 0x6530,
            -100 => 0x652f,
            -67 => 0x652e,
            -33 => 0x652d,
            33 => 0x652b,
            67 => 0x652a,
            100 => 0x6529,
            133 => 0x6528,
            167 => 0x6527,
            200 => 0x6526,
            _ => 0x652c,
        }
    }

    /// Whether the profile and its adjustment come with the message.
    pub fn is_adjusted(&self) -> bool { self.exposes == 1 || self.fixed == 1 || self.pressed == 1 }

    fn limit_exposure(&mut self) {
        if self.exposure < self.exposure_limit {
            self.target = self.target.wrapping_add(self.exposure as u16).wrapping_sub(self.exposure_limit as u16);
        }
    }
}

impl State {
    pub fn begin(&mut self, limits: &mut Limits, stock: &impl Stock) {
        self.request.limit_exposure();
        self.gain_corrections = [0; 2];
        if self.request.start == 1 {
            (self.found, self.corrections.0[4]) = (0, 0);
            limits.bounds = stock.limits(self.request.program, self.request.frame_time);
        }
    }

    /// Averages the held frames' levels and cells, and records the level of the scene.
    pub fn average(&mut self, planes: &Planes, records: &mut Records, stock: &impl Stock) {
        let weight = i32::from(self.request.current_weight as i16);
        let slots = usize::from(self.slots).min(FRAMES);
        let slot = usize::from(self.slot).min(FRAMES - 1);
        let mean = |current: i16, sum: i32| stock.divide_signed(i32::from(current).wrapping_mul(weight).wrapping_add(sum), weight + slots as i32) as i16;
        let held = |history: &History| mean(history[slot], history[..slots].iter().map(|level| i32::from(*level)).sum());
        for (level, source) in self.levels.iter_mut().zip(LEVEL_SOURCES) { *level = held(&self.histories[source]); }
        self.level = held(&self.histories[11]);
        let [red, green, blue] = &mut self.colours;
        for (average, plane) in [&mut self.brightness, red, green, blue].into_iter().zip(planes) {
            for cell in 0..CELLS { average[cell] = mean(plane[slot][cell], plane[..slots].iter().map(|frame| i32::from(frame[cell])).sum()); }
        }
        self.scene_level = held(&self.level_history);
        let shift = stock.film_level(self.request.film).wrapping_add(self.request.exposure);
        records.levels[usize::from(records.index).min(RECORDS - 1)] = self.scene_level.wrapping_sub(shift);
    }

    fn correct_round(&self, round: &Round, corrections: &mut Corrections, stock: &impl Stock) {
        let [scene, centre, _, border, spot, masked, ..] = self.levels;
        stock.contrast(self.scene_level, &self.brightness, round, self.request.movie, corrections);
        stock.colour(self.scene_level.wrapping_add(corrections.0[0]), &self.colours, round, corrections);
        stock.area(self.scene_level, [centre, spot, border, masked], &self.brightness, corrections);
        let film = stock.film_level(self.request.film).wrapping_sub(stock.film_level(STANDARD_FILM));
        if stock.key(EXTRA_CORRECTIONS) & round.extra_bit != 0 {
            let level = corrections.0[..3].iter().fold(self.scene_level, |level, correction| level.wrapping_add(*correction));
            stock.extra(level, EXTRA_SCALE, [scene, centre, border], &self.brightness, &self.colours, round.preset, film, corrections);
        }
    }

    /// Limits how far the extra correction may lower the level, by the exposure compensation.
    fn limit_extra(&self, corrections: &mut Corrections, stock: &impl Stock) {
        let most = i16::from(stock.key(self.request.compensation_key())) * 10;
        if -i32::from(corrections.0[3]) > i32::from(most) { corrections.0[3] = -most; }
    }

    /// Returns the level that the exposure is to answer.
    pub fn correct(&mut self, corrections: &mut Corrections, comparison: &mut Comparison, records: &mut Records, stock: &impl Stock) -> i16 {
        let adjusted = self.request.is_adjusted();
        let mode = self.request.mode;
        let [standard, second, own] = if self.request.uncorrected != 0 {
            if adjusted { comparison.references = [0; 4]; }
            [self.scene_level; 3]
        } else {
            self.correct_round(&Round { standard: true, contrast: 1, variant: 0, extra_bit: 2, preset: self.request.preset }, corrections, stock);
            self.limit_extra(corrections, stock);
            let second = (self.request.two_levels != 0 && self.request.movie != 1).then(|| stock.corrected(self, records, SECOND_MODE, corrections, false));
            let standard = stock.corrected(self, records, mode, corrections, false);
            let own = if adjusted {
                let profile = &self.profile;
                self.correct_round(&Round { standard: false, contrast: profile[PROFILE_CONTRAST], variant: profile[PROFILE_VARIANT], extra_bit: 4, preset: profile[PROFILE_PRESET] as u16 }, corrections, stock);
                let own = match (self.request.two_levels, self.request.movie) {
                    (0, _) => stock.corrected(self, records, mode, corrections, true),
                    (_, 0) => stock.corrected(self, records, self.profile[PROFILE_MODE], corrections, true),
                    _ => 0,
                };
                let less = |level: i16| level.wrapping_sub(self.corrections.0[11]);
                comparison.references = [0, less(self.corrections.0[12]), less(self.corrections.0[13]), less(self.corrections.0[14])];
                less(own)
            } else {
                0
            };
            [standard, second.unwrap_or(standard), own]
        };
        self.levels_by_correction = [standard, second, own];
        records.advance(self.request.exposes == 1);
        self.corrected = if adjusted { own } else { standard };
        let level = self.select(standard, adjusted, stock);
        self.raise(level, corrections, stock)
    }

    /// Draws the levels towards the selected areas', if faces are found.
    fn select(&mut self, level: i16, adjusted: bool, stock: &impl Stock) -> i16 {
        let areas = stock.selected_areas();
        if self.request.faces == 0 || areas == 0 { return level; }
        let slots = usize::from(self.selected_slots).min(FRAMES);
        let weight = i32::from(self.request.current_weight as i16);
        let sum: i32 = self.selected_history[..slots].iter().map(|level| i32::from(*level)).sum();
        let current = i32::from(self.selected_history[usize::from(self.selected_slot).min(FRAMES - 1)]);
        let selected = stock.divide_signed(current.wrapping_mul(weight).wrapping_add(sum), weight + slots as i32) as i16;
        self.selected = [0; 10];
        for (area, level) in self.selected.iter_mut().enumerate().take(areas as usize & 0xff) { *level = stock.selected_area(self.selected_areas, area); }
        let level = stock.with_selection(self, selected, level);
        if adjusted && self.profile[PROFILE_FACES] != 0 {
            self.levels_by_correction[2] = stock.with_selection(self, selected, self.levels_by_correction[2]);
        }
        level
    }

    /// With a raised gain the highlights' correction and the selection's come on top of it.
    fn raise(&mut self, level: i16, corrections: &mut Corrections, stock: &impl Stock) -> i16 {
        let gain = self.request.raised_gain;
        if gain <= 0 { return level; }
        let film = stock.film_pair(self.request.film_gain);
        stock.highlights(level, &self.brightness, &self.colours, corrections);
        let selected = self.request.faces != 0 && stock.selected_areas() != 0;
        self.gain_corrections = [stock.highlight_correction(&film, corrections.0[5] as u16, self.request.uncorrected), stock.selection_correction(&film, selected)];
        self.gain_corrections.iter().fold(level.wrapping_add(gain), |level, correction| level.wrapping_add(*correction))
    }

    pub fn is_pressed(&self) -> bool { self.request.pressed != 0 }
    pub fn own_entry(&self) -> u32 { self.adjustment[ADJUSTMENT_ENTRY] }

    /// From the level the frame has to the one the next exposure answers.
    pub fn aim(&self, level: i16, stock: &impl Stock) -> Exposure {
        stock.set_compensation(self.request.compensation);
        let wanted = self.compensated(level, stock);
        let (level, settled) = self.approach(wanted);
        Exposure { level: self.follow(level, stock), film: stock.film_level(self.request.film), settled }
    }

    fn compensated(&self, level: i16, stock: &impl Stock) -> i16 {
        let compensation = self.request.compensation;
        let compensation = if compensation > 99 { compensation - 100 } else { compensation };
        let added = [self.corrections.0[5], self.gain_corrections[0], self.gain_corrections[1]].iter().fold(self.corrections.0[7], |sum, correction| sum.wrapping_add(*correction));
        let beyond = i32::from(added) - i32::from(compensation);
        let most = |key| i16::from(stock.key(key) as i8) * 10;
        let level = level.wrapping_sub(compensation);
        let held = |most: i16| level.wrapping_add(compensation).wrapping_sub(added).wrapping_add(most);
        let (raised, lowered) = (most(MOST_RAISED), most(MOST_LOWERED));
        if beyond > i32::from(raised) { held(raised) } else if beyond >= i32::from(lowered) { level } else { held(lowered) }
    }

    /// One step from the target to `level`, and whether they lie within the tolerance.
    fn approach(&self, level: i16) -> (i16, bool) {
        let target = self.request.target as i16;
        let darker = level < target;
        let distance = if darker { target.wrapping_sub(level) } else { level.wrapping_sub(target) };
        if self.request.tolerance >= distance { return (target, true); }
        let step = ((i32::from(self.request.percent) * i32::from(distance)) / 100) as i16;
        let step = if self.request.most > step { step } else { self.request.most };
        (if darker { target.wrapping_sub(step) } else { target.wrapping_add(step) }, false)
    }

    /// Follows a change that has lasted long enough by a step of its own.
    fn follow(&self, level: i16, stock: &impl Stock) -> i16 {
        let kind = if self.request.movie == 1 { self.frame_mode } else { self.request.scene };
        let first = change_keys(self.request.movie, kind) + if stock.has_selection() { 0x30 } else { 0 };
        let [brighter_frames, darker_frames] = [0, 2].map(|key| u16::from(stock.key(first + key)));
        let [up, down] = [4, 5].map(|key| i16::from(stock.key(first + key)) * 10);
        let brighter = self.brighter >= brighter_frames;
        let darker = !brighter && self.darker >= darker_frames;
        stock.set_steady(!brighter && !darker);
        if brighter { level.wrapping_add(up) } else if darker { level.wrapping_sub(down) } else { level }
    }

    /// With an adjustment, chooses its entry and the exposure that belongs to it.
    pub fn adjust(&mut self, corrections: &mut Corrections, comparison: &mut Comparison, exposure: Exposure, stock: &impl Stock) -> Exposure {
        if !self.request.is_adjusted() { return exposure; }
        let shift = self.adjustment_shift(stock);
        if self.request.pressed == 0 {
            let word = &mut self.adjustment[ADJUSTMENT_FRAME];
            *word = *word & 0xffff_0000 | u32::from(shift.wrapping_add(self.level) as u16);
        }
        self.compare(corrections, comparison, shift, stock);
        let pressed = stock.is_pressed_program(self.request.program);
        let own_time = pressed.then_some(self.request.own_time);
        let (entry, first_level) = stock.evaluate(self, comparison, self.levels_by_correction[2], own_time);
        match (pressed, self.request.fixed == 1) {
            (_, true) => {
                let time = stock.exposure_level(self.request.time, self.request.frame_time);
                let shifted = if pressed { 0 } else { self.request.time_shift };
                Exposure { level: time.wrapping_add(self.request.aperture).wrapping_add(shifted), film: self.pressed_film(time, entry, exposure.settled, stock), ..exposure }
            }
            (true, false) => {
                if !OWN_TIME_MODES.contains(&self.request.mode) { self.request.time = self.request.own_time; }
                Exposure { level: first_level, film: self.request.held_film as i16, ..exposure }
            }
            (false, false) => exposure,
        }
    }

    fn compare(&mut self, corrections: &mut Corrections, comparison: &mut Comparison, shift: i16, stock: &impl Stock) {
        let shifted = |level: i16| level.wrapping_add(shift);
        let [red, green, blue] = &self.colours;
        for ((shifted_plane, plane), pointer) in self.shifted.iter_mut().zip([&self.brightness, red, green, blue]).zip(&mut self.profile[PROFILE_PLANES..]) {
            for (to, from) in shifted_plane.iter_mut().zip(plane) { *to = from.wrapping_add(shift); }
            *pointer = stock.plane_address(shifted_plane);
        }
        let [_, centre, whole, border, spot, masked, standard, metering_scene, exposure, first_window, second_window] = self.levels.map(shifted);
        comparison.adjustment = (self.adjustment[ADJUSTMENT_LEVEL / 2] >> 16) as i16;
        (comparison.standard, comparison.metering_scene, comparison.exposure) = (standard, metering_scene, exposure);
        (comparison.centre, comparison.spot, comparison.border, comparison.masked, comparison.whole) = (centre, spot, border, masked, whole);
        (comparison.first_window, comparison.second_window) = (first_window, second_window);
        comparison.base = if self.request.uncorrected == 0 { metering_scene } else { shifted(self.level) };
        comparison.corrected = [shifted(self.corrected); 2];
        comparison.by_correction = [shifted(self.levels_by_correction[0]), shifted(self.levels_by_correction[1])];
        comparison.selection = [shifted(self.corrected), shifted(self.with_selection), shifted(self.selection_level), self.selection_second];
        for (to, from) in comparison.selected.iter_mut().zip(self.selected).take(stock.selected_areas() as usize & 0xff) { *to = shifted(from); }
        if self.request.pressed == 0 {
            let level = if self.profile[PROFILE_FACES] == 0 { self.corrected } else { self.with_selection };
            stock.brightest(shifted(level), &self.shifted, corrections);
            comparison.highlights = corrections.first();
        }
    }

    /// The film's level of a half press with a fixed exposure: looked up again when anything moved.
    fn pressed_film(&mut self, time: i16, entry: Entry, settled: bool, stock: &impl Stock) -> i16 {
        if self.adjustment[ADJUSTMENT_COMPARES] != 1 { return self.request.held_film as i16; }
        let aperture = self.request.aperture;
        if self.request.start == 1 || !settled || self.pressed.time != time || self.pressed.aperture != aperture { self.pressed.film = stock.entry_film(entry); }
        (self.pressed.time, self.pressed.aperture) = (time, aperture);
        self.pressed.film
    }

    /// How far the adjustment's own starting level lies from the scene's; 0 without an adjustment.
    pub fn adjustment_shift(&self, stock: &impl Stock) -> i16 {
        if !self.request.is_adjusted() { return 0; }
        let level = (self.adjustment[ADJUSTMENT_LEVEL / 2] >> (16 * (ADJUSTMENT_LEVEL % 2))) as i16;
        level.wrapping_sub(stock.film_level(self.request.film)).wrapping_sub(self.request.exposure)
    }
}

/// Four levels, for each: the exposure's, the film's, a correction and what is left.
type Steps = [[i16; 4]; 4];

/// What the callback receives.
#[repr(C)]
pub struct Answer {
    level: i16,
    _2: u16,
    found: u32,
    _8: [u16; 7],
    selection: [i16; 2],
    selection_levels: [i16; 2],
    selection_details: [i16; 6],
    _2a: u16,
    selection_word: u32,
    _30: i16,
    _32: u16,
    time: u32,
    steps: Steps,
    next_time: u32,
    next_steps: Steps,
    _7c: [i16; 3],
    pub entry_level: i16,
    _84: [i16; 13],
    compensation: i16,
    compensated: u32,
    flash: u32,
    pub brighter: u32,
    searches: u32,
    pub _b0: u32,
    by_correction: [i16; 2],
    next_level: i16,
    _ba: u16,
    series: u32,
    _c0: u32,
    comparison: u32,
    candidates: u32,
    steady: u32,
    exposes: u32,
    held: [u32; 2],
    scene: u32,
    _e0: u32,
    _e4: u32,
    fixed: u32,
    _ec: [u32; 10],
}

/// The table's head.
#[repr(C)]
pub struct Head {
    _0: u32,
    entry_level: i16,
    _6: u16,
    time: u32,
    _c: i16,
    level: i16,
    film: i16,
    _12: u16,
    rest: i16,
    _16: [i16; 2],
    compensation: i16,
    _1c: i16,
    gain: i16,
    gain_word: u32,
    _24: u32,
    _28: u32,
    kind: u32,
    _30: u8,
    _31: [u8; 11],
    films: [i16; 3],
    percent: i16,
    _44: i16,
    _46: u8,
    _47: u8,
    _48: [i16; 6],
    _54: u32,
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Answer>() == 0x114 && offset_of!(Answer, time) == 0x34 && offset_of!(Answer, next_steps) == 0x5c && offset_of!(Answer, entry_level) == 0x82);
    assert!(offset_of!(Answer, compensation) == 0x9e && offset_of!(Answer, by_correction) == 0xb4 && offset_of!(Answer, held) == 0xd4 && offset_of!(Answer, fixed) == 0xe8);
    assert!(size_of::<Head>() == 0x58 && offset_of!(Head, compensation) == 0x1a && offset_of!(Head, kind) == 0x2c && offset_of!(Head, films) == 0x3c && offset_of!(Head, _48) == 0x48);
};

/// The addresses that the answer names.
pub struct Places { pub comparison: u32, pub candidates: u32 }

/// The next time in either direction, within the program's bounds.
fn longer(time: u32, first: u32, last: u32) -> u32 { if first > last { time.min(last) } else { (time + 1).max(first).min(last) } }
fn shorter(time: u32, first: u32, last: u32) -> u32 { if last < first { time.max(first) } else { (time - 1).min(last).max(first) } }

impl Answer {
    fn is_free(&self, limits: &Limits) -> bool { self.searches == 0 && self.held == [0; 2] && limits.moved == 0 }

    fn set_steps(steps: &mut Steps, index: usize, step: [i16; 4]) {
        for (row, value) in steps.iter_mut().zip(step) { row[index] = value; }
    }
}

impl State {
    /// Chooses the next exposure time for `exposure`.
    pub fn search(&mut self, answer: &mut Answer, limits: &mut Limits, corrections: &mut Corrections, exposure: Exposure, stock: &impl Stock) {
        self.next_level = exposure.level;
        answer.brighter = u32::from(exposure.level > self.request.target as i16);
        if self.request.flash != 0 { answer.searches = 1; }
        if stock.is_direct(self.request.program) || (self.request.fixed == 1 && self.narrow != 0) {
            self.answer_directly(answer, corrections, exposure, stock);
        } else {
            self.answer_stepwise(answer, limits, exposure, stock);
        }
    }

    fn answer_directly(&mut self, answer: &mut Answer, corrections: &mut Corrections, exposure: Exposure, stock: &impl Stock) {
        let request = &self.request;
        let levels = stock.spread(answer, request, exposure.level);
        let times = [request.current_time, request.time];
        let mut value = 0;
        for (round, time) in times.into_iter().enumerate() {
            if round == 0 { answer.time = time; } else { answer.next_time = time; }
            corrections.0[4] = stock.film_level(STANDARD_FILM);
            for (index, level) in levels.into_iter().enumerate() {
                let step = stock.direct_step(answer, request, &exposure, level, time, &mut value, corrections);
                Answer::set_steps(if round == 0 { &mut answer.steps } else { &mut answer.next_steps }, index, step);
            }
        }
        if stock.time_index(times[0]) == stock.time_index(times[1]) { answer.held[1] = 0; }
    }

    fn answer_stepwise(&mut self, answer: &mut Answer, limits: &mut Limits, exposure: Exposure, stock: &impl Stock) {
        let request = &self.request;
        let frame = request.current_time;
        let last = stock.longest(request.program, request.frame_time);
        let time = stock.time_index(frame);
        let bounds = stock.limits(request.program, request.frame_time);
        if limits.moved == 0 && limits.bounds != bounds { limits.moved = 1; }
        limits.bounds = bounds;
        let [first, bend] = bounds;
        let (mut level, mut next) = (exposure.level, frame);
        if last < time {
            next = stock.time(last);
        } else {
            let [shorter_level, longer_level] = stock.reach(request, time, first, last);
            if request.flash != 1 {
                if (shorter_level < level && time < bend) || time < first {
                    next = longer(time, first, last);
                    if answer.is_free(limits) && next != last { stock.settle(request, true, first, last, &mut next, &mut level); }
                } else if longer_level >= level && time > first {
                    next = shorter(time, first, last);
                    if answer.is_free(limits) && next != first { stock.settle(request, false, first, last, &mut next, &mut level); }
                } else {
                    (answer.searches, answer.held, limits.moved) = (0, [0; 2], 0);
                }
            }
        }
        answer._b0 = 0;
        let levels = stock.spread(answer, request, level).map(|level| level.max(request.least));
        answer.time = frame;
        for (index, level) in levels.into_iter().enumerate() {
            let step = stock.step(answer, level, [frame, next], first, last, request.series);
            Answer::set_steps(&mut answer.steps, index, step);
        }
        answer.next_time = next;
        for (index, level) in levels.into_iter().enumerate() {
            let step = stock.step(answer, level, [next, frame], first, last, request.series);
            Answer::set_steps(&mut answer.next_steps, index, step);
        }
    }

    /// `level` is what `correct` returned.
    pub fn answer(&mut self, answer: &mut Answer, head: &mut Head, places: &Places, level: i16, stock: &impl Stock) {
        let request = &self.request;
        if request.exposes == 1 || request.pressed == 1 {
            let film = stock.film_level(request.film);
            let steps = &answer.next_steps;
            (head.entry_level, head.time) = (answer.entry_level, stock.time_index(answer.next_time));
            (head._c, head.level, head.film, head.rest) = (0, steps[0][3], steps[1][3].wrapping_add(film), steps[3][3]);
            head.compensation = stock.compensation_level(answer.compensation);
            (head._16, head._1c, head.gain, head.gain_word) = ([0; 2], 0, request.raised_gain, stock.gain_word(request.raised_gain));
            (head._28, head.kind, head._30) = (0, 12, 0);
            (head.films, head.percent) = ([film, steps[1][3], steps[2][3]], 100);
            (head._44, head._46, head._48, head._54) = (0, 0, [0; 6], 0);
            (answer.comparison, answer.candidates) = (places.comparison, places.candidates);
        } else {
            stock.unadjusted(self, level);
        }
        let request = &self.request;
        answer.compensated = u32::from(request.compensation > 99);
        if request.pressed == 0 { self.found = stock.found(request, self.level, self.change); }
        stock.record([self.scene_level, self.next_level]);
        let less = |level: i16| level.wrapping_sub(request.exposure);
        (answer.level, answer.found, answer.flash, answer.series) = (level, self.found, request.flash, request.series);
        (answer.exposes, answer.scene, answer._e0, answer.fixed) = (request.exposes, request.scene, request._a8, request.fixed);
        answer.by_correction = [less(self.levels_by_correction[0]), less(self.levels_by_correction[1])];
        answer.compensation = request.compensation;
        answer.selection = if stock.has_selection() { [less(self.with_selection), less(self.corrected)] } else { [0; 2] };
        answer.selection_levels = [less(self.selection_first), self.selection_second];
        (answer.selection_details, answer.selection_word, answer._30) = (self.selection_details, self.selection_word, self._218);
        answer.next_level = less(self.next_level);
    }

}
