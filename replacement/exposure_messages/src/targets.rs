//! Message `0x3c02`: what a shot is exposed at, for every cell, every range and every shot of a bracket. Live view's `0x3d01` asks the
//! same. Levels are hundredths of a stop.

use crate::{levels::Scale, settings::{Setting, Settings}};
use core::mem::{offset_of, size_of};

const COLUMNS: usize = 3;
const ROWS: usize = 3;
const RANGES: usize = 3;
/// Of a bracket.
const SHOTS: usize = 3;

type Cells<T> = [[T; ROWS]; COLUMNS];

/// The number of a lens step.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Step(pub u32);

impl Step {
    /// Leaves the step to the search.
    const OPEN: Self = Self(0x80);
}

/// How the sensor is read.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Readout(pub u32);

/// A row of stock's table of exposure lines, `0xf83484`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Line(pub u32);

/// Stock's number of a cell, `0xef7380`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct CellNumber(pub u32);

/// How a level left its limits, `0xf72ea4`.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Outside(pub u32);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Bracket(u32);

impl Bracket {
    const EXPOSURE: Self = Self(2);
    const RANGE: Self = Self(5);
    /// One exposure for all its shots.
    const DEVELOPED: Self = Self(0xd);
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Mode(u32);

impl Mode {
    /// Those that hold time and lens step: the light decides how far the picture is off.
    fn is_manual(self) -> bool { matches!(self.0, 0x2f | 0x38) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Cell { column: u8, row: u8 }

/// What the owner asked for.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Asked { _00: u16, level: i16, sensitivity: i16, _06: u16, readout: Readout, automatic: u32, _10: u32 }

/// The shots of a bracket; what `each` leads to depends on its kind.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Shots { pub count: u32, pub each: u32 }

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Program {
    pub movie: u32,
    pub mode: Mode,
    pub variant: u16,
    pub _0a: u16,
    pub bracket: Bracket,
    pub _10: u32,
    pub _14: [u32; 2],
    pub _1c: [u32; 2],
    pub source: u32,
    pub choice: u32,
    pub metering: u32,
    pub before: i16,
    pub correction: i16,
    pub steps: u32,
    pub offset: i16,
    pub _3a: u16,
    pub _3c: u32,
    pub _40: [u16; 3],
    pub _46: u16,
    pub _48: u32,
    pub _4c: u32,
    pub _50: u32,
    pub _54: u32,
    pub _58: u32,
    pub _5c: u32,
    pub follows: u32,
    pub _64: u32,
    pub _68: u32,
    pub _6c: [u32; 3],
    pub _78: u32,
    pub _7c: [u32; 3],
    pub _88: u32,
    pub _8c: u32,
    pub _90: u32,
    pub _94: u32,
    pub _98: u32,
    pub _9c: u32,
    pub _a0: u32,
    pub number: CellNumber,
    pub _a8: u32,
    pub _ac: u32,
}

const _: () = assert!(size_of::<Program>() == 0xb0 && offset_of!(Program, before) == 0x30 && offset_of!(Program, follows) == 0x60 && offset_of!(Program, _88) == 0x88 && offset_of!(Program, number) == 0xa4);

/// What the limits of a cell are looked up for, `0xf69514`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Selection { pub _00: u32, pub _04: [u16; 2], pub level: i16, pub _0a: [u16; 5], pub second_level: i16, pub _16: u16, pub asked: u32, pub _1c: u32, pub range: u32, pub row_level: i16, pub _26: u16, pub _28: u32 }

const _: () = assert!(size_of::<Selection>() == 0x2c && offset_of!(Selection, second_level) == 0x14 && offset_of!(Selection, asked) == 0x18 && offset_of!(Selection, row_level) == 0x24);

#[repr(C)]
pub struct Request {
    _000: u32,
    ranges: u32,
    /// The row of the lens's tables of steps.
    lens: u32,
    step: Step,
    level: i16,
    _012: u16,
    shots: Shots,
    asked: Asked,
    limits: u32,
    has_offsets: u32,
    second_level: i16,
    _03a: u16,
    end: Cell,
    begin: Cell,
    alternate: u32,
    amount: u16,
    less: [i16; 3],
    least: i16,
    _04e: u16,
    program: Program,
    selection: Selection,
}

const _: () = assert!(size_of::<Request>() == 0x12c && offset_of!(Request, asked) == 0x1c && offset_of!(Request, end) == 0x3c && offset_of!(Request, less) == 0x46 && offset_of!(Request, program) == 0x50 && offset_of!(Request, selection) == 0x100);

/// An exposure.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Exposure {
    pub level: i16,
    pub _02: u16,
    pub step: Step,
    pub compensated: i16,
    pub time: i16,
    pub gain: i16,
    pub _0e: u16,
    pub readout_level: i16,
    pub raised: i16,
    pub floor: i16,
    pub before: i16,
    pub column_level: i16,
    pub row_level: i16,
    pub number: CellNumber,
    pub has_column: u32,
    pub kind: u32,
    pub readout: Readout,
    pub _2c: u8,
    pub _2d: [u8; 7],
    pub chosen: Readout,
    pub line_level: i16,
    pub line_gain: i16,
    pub line_part: i16,
    pub percent: i16,
    pub line_time: u16,
    pub selector: u8,
    pub _43: u8,
    pub second_compensated: i16,
    pub _46: u16,
    pub correction: i16,
    pub cap: i16,
    pub target: i16,
    /// Without the lens step.
    pub light: i16,
    pub is_above: u32,
}

const _: () = assert!(size_of::<Exposure>() == 0x54 && offset_of!(Exposure, readout_level) == 0x10 && offset_of!(Exposure, has_column) == 0x20 && offset_of!(Exposure, chosen) == 0x34 && offset_of!(Exposure, line_time) == 0x40 && offset_of!(Exposure, second_compensated) == 0x44 && offset_of!(Exposure, light) == 0x4e);

/// The limits a cell reaches, by shot of a range bracket.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Reached { flags: u8, _01: [u8; 15] }

impl Reached {
    /// Past a limit the sensitivity cannot follow.
    const PAST: u8 = 0xa;
}

/// A cell's levels.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Place { reached: [Reached; SHOTS], _30: u16, level: i16, second_level: i16, start: i16, by_shot: [i16; SHOTS], _3e: u16, is_past: u32 }

const _: () = assert!(size_of::<Place>() == 0x44 && offset_of!(Place, start) == 0x36);

#[repr(C)]
pub struct Answer {
    _0000: u32,
    /// By the exposure line alone.
    plain: Exposure,
    count: u32,
    shots: Cells<[Exposure; SHOTS]>,
    _0938: [u32; 0x26d],
    outside: Cells<[Outside; SHOTS]>,
    excess: Cells<[i16; SHOTS]>,
    _138e: u16,
    shown: Cells<Exposure>,
    ranged: [Cells<[Exposure; SHOTS]>; RANGES],
    _3118: [u32; 0x747],
    ranged_outside: [Cells<[Outside; SHOTS]>; RANGES],
    ranged_excess: [Cells<[i16; SHOTS]>; RANGES],
    _501a: u16,
    ranged_shown: [Cells<Exposure>; RANGES],
    single: Exposure,
    single_outside: Outside,
    single_excess: i16,
    _5952: u16,
    _5954: u32,
    responses: Cells<i16>,
    offsets: Cells<i16>,
    steps: Cells<[i16; SHOTS]>,
    ranged_steps: [Cells<[i16; SHOTS]>; RANGES],
    places: Cells<Place>,
    ranged_places: [Cells<Place>; RANGES],
    level: i16,
    corrected_level: i16,
    selection: u32,
}

const _: () = assert!(size_of::<Answer>() == 0x63ec && offset_of!(Answer, shots) == 0x5c && offset_of!(Answer, outside) == 0x12ec && offset_of!(Answer, shown) == 0x1390 && offset_of!(Answer, ranged) == 0x1684 && offset_of!(Answer, ranged_outside) == 0x4e34
    && offset_of!(Answer, ranged_shown) == 0x501c && offset_of!(Answer, single) == 0x58f8 && offset_of!(Answer, responses) == 0x5958 && offset_of!(Answer, steps) == 0x597c && offset_of!(Answer, places) == 0x5a54 && offset_of!(Answer, ranged_places) == 0x5cb8 && offset_of!(Answer, level) == 0x63e4);

/// What stock's search for a lens step reads and finds, `0xf72ea4`.
#[repr(C)]
pub struct Search {
    pub start: i16,
    pub _02: u16,
    pub mode: Mode,
    pub variant: u16,
    pub _0a: u16,
    pub bracket: Bracket,
    pub _10: u32,
    pub _14: u32,
    pub steps: u32,
    pub lens: u32,
    pub shift: i16,
    pub offset: i16,
    pub _24: u32,
    pub _28: [u16; 3],
    pub before: i16,
    pub correction: i16,
    pub _32: [u8; 2],
    pub automatic: u32,
    pub reached: u8,
    pub _39: u8,
    pub level: i16,
    pub mark: i16,
    pub cell: Cell,
    pub _40: u32,
    pub range: u32,
    pub past: u32,
    pub readout: Readout,
    pub _50: u32,
    pub _54: u32,
    pub source: u32,
    pub _5c: u32,
    pub follows: u32,
    pub step: Step,
    pub found: i16,
    pub cap: i16,
    pub target: i16,
    pub raised: i16,
    pub floor: i16,
    pub _72: u16,
    pub compensated: i16,
    pub _76: u16,
    pub is_above: u32,
}

const _: () = assert!(size_of::<Search>() == 0x7c && offset_of!(Search, shift) == 0x20 && offset_of!(Search, before) == 0x2e && offset_of!(Search, automatic) == 0x34 && offset_of!(Search, level) == 0x3a && offset_of!(Search, range) == 0x44 && offset_of!(Search, follows) == 0x60 && offset_of!(Search, compensated) == 0x74);

/// What an exposure line is chosen by, `0xf77c8c`.
#[repr(C)]
pub struct Choice { movie: u32, _04: u32, kind: u32, mode: Mode, _10: u32, held: u32, _18: u32, _1c: u32, _20: u32, _24: u16, _26: u8, _27: u8 }

/// One of a line's ranges, `0xf78440`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct LineRange { pub low: Setting, pub high: Setting, pub option: u32, pub time: u16, pub _0e: u16 }

const _: () = assert!(size_of::<LineRange>() == 0x10);

const LINE_RANGES: u8 = 5;

/// `0xf789b4`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Window { pub base: i16, pub below: i16, pub _04: [u16; 3], pub gain: u16, pub option: u8, pub _0d: [u8; 3] }

const _: () = assert!(size_of::<Window>() == 0x10 && offset_of!(Window, gain) == 0xa);

/// A place on an exposure line.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct OnLine { level: i16, compensated: i16, step: Step, profile_level: i16, gain: i16, time: i16, _0e: u16 }

/// The two halves of a line's gain, `0xf7882c` and `0xf788dc`.
pub struct Split { pub first: i16, pub second: i16 }

pub struct Placed { pub level: i16, pub gain: i16, pub time: i16 }

/// The question `0xf7a0cc` answers, and what it changes.
pub struct Settling { pub step: Step, pub near: Step, pub compensated: i16, pub gain: i16, pub time: i16, pub kind: u32, pub lens: u32, pub source: u32 }

pub struct Settled { pub readout: Readout, pub compensated: i16, pub gain: i16, pub part: i16, pub time: u16, pub selector: u8 }

pub trait Stock: Scale {
    fn number(&self, cell: Cell) -> CellNumber;
    fn row_level(&self, cell: Cell) -> i16;
    fn number_level(&self, number: CellNumber) -> i16;
    /// The place of a cell's settings among their kind's: `0xfa68ac`.
    fn setting_of(&self, number: CellNumber) -> u32;
    fn readout_level(&self, readout: Readout) -> i16;
    fn step_level(&self, step: Step, lens: u32) -> i16;
    fn profile_level(&self, profile: u32) -> i16;
    fn has_line(&self, program: &Program) -> bool;
    fn limits(&self, program: &Program, selection: &Selection, shots: &Shots, place: &mut Place);
    /// Also finds the bounds.
    fn is_past(&self, program: &Program, selection: &Selection, bounds: &mut Bounds) -> u32;
    fn search(&self, search: &mut Search) -> Outside;
    fn excess(&self, search: &Search, exposure: &Exposure, floor: i16) -> i16;
    fn follows_past(&self, movie: u32, mode: Mode, variant: u16, search: &Search, extra: u32) -> bool;
    fn sensor_choice(&self, program: &Program) -> u32;
    fn line(&self, choice: &Choice) -> Line;
    fn line_kind(&self, line: Line) -> u32;
    fn line_level(&self, line: Line) -> i16;
    /// Where a line's own setting lies: `0xf78810`.
    fn line_setting(&self, line: Line) -> Setting;
    fn line_range(&self, line: Line, range: u8) -> LineRange;
    /// The nearest and the farthest step.
    fn line_steps(&self, line: Line, lens: u32) -> [Step; 2];
    fn window(&self, line: Line, target: i16, step: Step, lens: u32) -> Window;
    fn highest_step(&self, nearest: Step) -> Step;
    fn neighbours(&self, line: Line, step: Step, steps: [Step; 2], lens: u32) -> [i16; 2];
    fn least_level(&self, line: Line, lens: u32) -> i16;
    fn placed(&self, line: Line, level: i16, step: Step, lens: u32) -> Placed;
    fn split(&self, line: Line, level: i16, gain: i16) -> Split;
    fn readout(&self, option: u32, window: u8, line: Line) -> Readout;
    fn asked_range(&self, source: u32, line: Line, range: u8) -> u8;
    fn settle(&self, line: Line, settling: &Settling) -> Settled;
    fn is_second_group(&self, mode: Mode) -> bool;
    fn compensation(&self, step: Step, lens: u32) -> i16;
    /// The step, level and readout the owner set for tests: `0xeea030`, `0xeea094`.
    fn forced(&self) -> (Step, i16, i16, Readout);
    /// A shot's exposure, or whether it has a range of its own.
    fn each(&self, shots: &Shots, shot: usize) -> Each;
    fn trace(&self, word: u32);
}

/// A word of a range bracket, and the halfword of an exposure bracket at the same number.
#[derive(Clone, Copy)]
pub struct Each { pub word: u32, pub half: i16 }

/// The levels between which a cell's step may move.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Bounds { low: i16, high: i16 }

const LIMIT: i16 = 200;

/// `0xf5f57c` with its last argument 0.
pub fn corrected(level: i16, correction: i16) -> i16 { level.wrapping_sub(correction.clamp(-LIMIT, LIMIT)) }

/// `0xf5f550`.
fn keeps_before(choice: u32, reached: u8) -> bool { choice > 1 || reached & 1 == 0 }

/// By how much the amount of light moves a cell: `0xf5f734`.
pub fn response(cell: Cell, alternate: bool, amount: u16, metering: u32, stock: &impl Stock) -> i16 {
    let first = if alternate { 0x4a8d } else if matches!(metering, 1 | 2) { 0x4ad3 } else { 0x4a79 };
    let first = Setting(first).plus(4 * stock.setting_of(stock.number(cell)));
    let [from, to] = [0, 1].map(|at| u16::from(stock.setting(first.plus(at))));
    let [low, high] = [2, 3].map(|at| stock.signed(first.plus(at)));
    let level = if amount <= from { low } else if to < amount { high } else { low.wrapping_add((high - low).wrapping_mul(i32::from(amount.wrapping_sub(from) as i16)).checked_div(i32::from(to) - i32::from(from)).unwrap_or(0)) };
    (level as i16).wrapping_neg()
}

/// `0xf5f86c`.
pub fn offset(cell: Cell, alternate: bool, enabled: bool, stock: &impl Stock) -> i16 {
    if !enabled { return 0; }
    (stock.tenths(Setting(if alternate { 0x4aa6 } else { 0x4aa1 }).plus(stock.setting_of(stock.number(cell)))) as i16).wrapping_neg()
}

/// How far a cell past its limit moves: `0xf5f8c0`.
fn past_step(cell: Cell, request: &Request, is_past: bool, reached: u8, stock: &impl Stock) -> i16 {
    if !is_past { return 0; }
    let first = match (request.alternate != 0, request.has_offsets != 0, reached != 0) {
        (false, false, true) => 0x4aab,
        (false, false, false) => 0x4ab0,
        (false, true, true) => 0x4ab5,
        (false, true, false) => 0x4aba,
        (true, false, true) => 0x4abf,
        (true, false, false) => 0x4ac4,
        (true, true, true) => 0x4ac9,
        (true, true, false) => 0x4ace,
    };
    (stock.tenths(Setting(first).plus(stock.setting_of(stock.number(cell)))) as i16).wrapping_neg()
}

impl Bounds {
    /// The step from `level` as far as the bounds let it: `0xf5f954`.
    fn held(self, step: i16, level: i16) -> i16 {
        let (from, to) = (i32::from(level), i32::from(level) + i32::from(step));
        let up_to = |bound: i16| bound.wrapping_sub(level);
        if step == 0 { return 0; }
        if step > 0 { return if from < i32::from(self.high) && i32::from(self.high) <= to { up_to(self.high).wrapping_sub(1) } else { step }; }
        let past = |bound: i16| if i32::from(bound) <= from && to < i32::from(bound) { up_to(bound) } else { step };
        past(self.high).max(past(self.low))
    }
}

/// A cell's limits and levels: `0xf66080`.
fn place(request: &Request, cell: Cell, moved: i16, range: u32, bounds: &mut Bounds, steps: &mut [i16; SHOTS], place: &mut Place, stock: &impl Stock) {
    let mut asked = request.asked;
    let mut selection = request.selection;
    selection.range = range;
    let row = stock.row_level(cell);
    if asked.automatic == 1 {
        selection.level = selection.level.wrapping_add(row);
        selection.second_level = selection.second_level.wrapping_add(row);
        selection.row_level = row;
    } else {
        asked.level = asked.level.wrapping_sub(row).max(stock.profile_level(2));
        selection.row_level = 0;
    }
    selection.level = selection.level.wrapping_add(moved);
    selection.second_level = selection.second_level.wrapping_add(moved);
    selection.asked = core::ptr::from_ref(&asked) as usize as u32;
    let is_past = stock.is_past(&request.program, &selection, bounds);
    place.is_past = is_past;
    let level = selection.level;
    stock.limits(&request.program, &selection, &request.shots, place);
    let step = |reached: u8, bounds: &Bounds| bounds.held(past_step(cell, request, is_past != 0, reached, stock), level);
    let step = if request.program.bracket == Bracket::RANGE && request.shots.each != 0 {
        for (shot, (to, reached)) in steps.iter_mut().zip(&place.reached).enumerate() { *to = if shot < request.shots.count as u8 as usize { step(reached.flags, bounds) } else { 0 }; }
        place.by_shot = *steps;
        0
    } else {
        let [Reached { flags, .. }, ..] = place.reached;
        let step = step(flags, bounds);
        (*steps, place.by_shot) = ([step; SHOTS], [0; SHOTS]);
        step
    };
    place.level = place.level.wrapping_add(step);
    place.second_level = place.second_level.wrapping_add(step);
    place.start = asked.level;
}

impl Search {
    /// `0xf663d8`.
    fn of(request: &Request, place: &Place, cell: Cell, mark: i16, range: u32, stock: &impl Stock) -> Self {
        let (program, asked) = (&request.program, &request.asked);
        let [Reached { flags: reached, .. }, ..] = place.reached;
        let mut search = Self {
            start: place.start, _02: 0, mode: program.mode, variant: program.variant, _0a: 0, bracket: program.bracket, _10: program.choice, _14: program._4c, steps: program.steps, lens: request.lens,
            shift: 0, offset: program.offset, _24: program._3c, _28: program._40, before: program.before, correction: program.correction, _32: [0; 2], automatic: asked.automatic, reached, _39: 0,
            level: place.level, mark, cell, _40: program._48, range, past: 0, readout: asked.readout, _50: program._58, _54: program._5c, source: program.source, _5c: program._68,
            follows: u32::from(stock.setting(Setting(0x5256)) & 3 != 0 && program.follows != 0),
            step: Step(0), found: 0, cap: 0, target: 0, raised: 0, floor: 0, _72: 0, compensated: 0, _76: 0, is_above: 0,
        };
        search.past = u32::from(stock.follows_past(program.movie, search.mode, search.variant, &search, program._64) && reached & Reached::PAST != 0);
        search
    }

    /// `0xf662ec`.
    fn exposure(&self, exposure: &mut Exposure, stock: &impl Stock) {
        let readout_level = stock.readout_level(self.readout);
        *exposure = Exposure {
            level: self.level, _02: exposure._02, step: self.step, compensated: self.compensated, time: self.found, gain: self.start.wrapping_add(self.raised).wrapping_sub(readout_level), _0e: exposure._0e, readout_level,
            raised: if self.floor == 0 { 0 } else { readout_level.wrapping_add(self.raised) }, floor: self.floor, before: self.shift.wrapping_sub(self.before),
            readout: self.readout, _2c: 0, chosen: self.readout, line_level: 0, line_gain: 0, line_part: 0, percent: 100, line_time: 0, selector: 0, second_compensated: self.compensated, _46: 0,
            correction: self.raised, cap: self.cap, target: self.target, is_above: self.is_above, ..*exposure
        };
    }

    /// `0xf6661c`.
    fn light(&self, stock: &impl Stock) -> i16 {
        let light = self.found.wrapping_sub(self.compensated).wrapping_add(stock.step_level(self.step, self.lens));
        if self.mode.is_manual() || self.mode == Mode(0x18) { light.wrapping_sub(self.correction) } else { light }
    }

    /// How far the picture is off where time and step are held.
    fn excess(&self, exposure: &Exposure, with_row: bool, stock: &impl Stock) -> i16 {
        let row = if with_row && self.mode.is_manual() && exposure.floor != 0 { stock.row_level(self.cell) } else { 0 };
        stock.excess(self, exposure, exposure.raised.wrapping_add(row))
    }

    /// The step, its exposure and what the light alone asks for.
    fn shot(&mut self, with_row: bool, out: &mut Shot<'_>, stock: &impl Stock) {
        *out.outside = stock.search(self);
        self.exposure(out.exposure, stock);
        *out.excess = self.excess(out.exposure, with_row, stock);
        out.exposure.light = self.light(stock);
    }

    /// Only what the light asks for, without the owner's compensation.
    fn uncompensated(&mut self, light: &mut i16, stock: &impl Stock) {
        stock.search(self);
        *light = self.light(stock);
    }
}

struct Shot<'a> { exposure: &'a mut Exposure, outside: &'a mut Outside, excess: &'a mut i16 }

/// The shots of a cell.
struct Taken<'a> { exposures: &'a mut [Exposure; SHOTS], outside: &'a mut [Outside; SHOTS], excess: &'a mut [i16; SHOTS] }

impl Taken<'_> {
    fn shot(&mut self, at: usize) -> Option<Shot<'_>> { Some(Shot { exposure: self.exposures.get_mut(at)?, outside: self.outside.get_mut(at)?, excess: self.excess.get_mut(at)? }) }

    /// `0xf6667c`.
    fn by_exposure(&mut self, search: &mut Search, shots: &Shots, level: i16, compensated: bool, stock: &impl Stock) {
        for at in 0..SHOTS.min(shots.count as usize) {
            let Some(mut shot) = self.shot(at) else { break };
            let by = stock.each(shots, at).half;
            (search.shift, search.level) = (by.wrapping_neg(), level.wrapping_sub(by));
            if compensated { search.shot(true, &mut shot, stock); } else { search.uncompensated(&mut shot.exposure.light, stock); }
        }
    }

    /// `0xf667c8`.
    fn by_range(&mut self, search: &mut Search, request: &Request, place: &Place, mark: i16, level: i16, compensated: bool, stock: &impl Stock) {
        let shots = &request.shots;
        let (first, own_level) = (search.reached, search.level);
        let count = SHOTS.min(shots.count as usize);
        let mut last = 0;
        for (at, reached) in place.reached.iter().enumerate().take(count) { if stock.each(shots, at).word != 0 { last = reached.flags; } }
        search.past = u32::from(stock.follows_past(0, Mode(0x10), request.program.variant, search, request.program._64) && last & Reached::PAST != 0);
        for (at, (reached, by)) in place.reached.iter().zip(place.by_shot).enumerate().take(count) {
            let Some(mut shot) = self.shot(at) else { break };
            (search.reached, search.level) = if stock.each(shots, at).word != 0 { (reached.flags, by.wrapping_add(own_level)) } else { (0, by.wrapping_add(level)) };
            search.mark = by.wrapping_add(mark);
            if compensated { search.shot(false, &mut shot, stock); } else { search.uncompensated(&mut shot.exposure.light, stock); }
        }
        search.reached = first;
    }
}

/// A place on the line for a level, `0xf7948c`.
struct Found { on: OnLine, readout: Readout, part: i16, time: u16, selector: u8 }

/// The last of the line's ranges with an upper end, or its first.
fn last_range(line: Line, stock: &impl Stock) -> LineRange {
    let mut last = 0;
    for range in 0..LINE_RANGES {
        if stock.half_setting(stock.line_range(line, range).high) == -1 { break; }
        last = range;
    }
    stock.line_range(line, last)
}

trait Halves: Settings {
    fn half_setting(&self, setting: Setting) -> i16 { self.word(setting) as i16 }
}

impl<S: Settings> Halves for S {}

/// The level from which a line's last range ends at this step.
fn last_level(line: Line, step: Step, base: i16, lens: u32, stock: &impl Stock) -> i16 {
    let last = stock.half_setting(last_range(line, stock).high);
    let own = stock.unsigned_tenths(stock.line_setting(line)) as i16;
    last.wrapping_sub(stock.line_level(line).wrapping_add(stock.window(line, -1, step, lens).below)).wrapping_add(base).wrapping_sub(own)
}

struct ByLight<'a> { program: &'a Program, line: Line, lens: u32, level: i16, sensitivity: i16, step: Step }

/// `0xf7948c`.
fn found(question: &ByLight<'_>, stock: &impl Stock) -> Found {
    let ByLight { program, line, lens, level, sensitivity, step } = *question;
    let most = stock.half_setting(Setting(0x6c05));
    let line_level = stock.line_level(line);
    let profile_level = stock.profile_level(3);
    let wanted = corrected(line_level.wrapping_add(level.wrapping_add(profile_level).wrapping_sub(sensitivity)), program.before);
    let [nearest, _] = stock.line_steps(line, lens);
    let level = last_level(line, step, stock.step_level(stock.highest_step(nearest), lens), lens, stock).max(wanted);
    let base = stock.step_level(step, lens);
    let first = stock.line_range(line, 0);
    let window = stock.window(line, level, step, lens);
    let (mut selector, mut time, mut option, mut compensated) = (0, first.time, first.option, level.wrapping_sub(base).min(most));
    let (mut gain, mut rest) = (0, 0);
    for at in 0..LINE_RANGES {
        let range = stock.line_range(line, at);
        let low = stock.half_setting(range.low);
        if low == -1 { break; }
        let above = base.wrapping_sub(window.gain as i16);
        if level <= above.wrapping_add(low) {
            compensated = stock.half_setting(range.high);
            (selector, time, option, gain, rest) = (at, range.time, range.option, window.gain as i16, above.wrapping_sub(level).wrapping_add(compensated));
        }
    }
    let mut readout = stock.readout(option, window.option, line);
    if program.source != 0 {
        selector = stock.asked_range(program.source, line, selector);
        readout = stock.readout(stock.line_range(line, selector).option, window.option, line);
    }
    let Split { first, second } = halved(line, rest, stock);
    Found { on: OnLine { level, compensated, step, profile_level, gain: first, time: line_level.wrapping_add(gain), _0e: 0 }, readout, part: second, time, selector }
}

/// `0xf788dc`.
pub fn halved(line: Line, level: i16, stock: &impl Stock) -> Split {
    let common = stock.unsigned_tenths(Setting(0x6c07)) as i16;
    let own = (stock.unsigned_tenths(stock.line_setting(line)) as i16).wrapping_sub(common).max(0);
    let (first, second) = if level <= own { (level, 0) } else { (own, if i32::from(level) - i32::from(own) > i32::from(common) { common } else { level.wrapping_sub(own) }) };
    Split { first: first.max(0), second: second.max(0) }
}

/// At a step the owner holds: `0xf79a6c`.
pub fn at_step(line: Line, before: i16, lens: u32, level: i16, sensitivity: i16, step: Step, on: &mut OnLine, stock: &impl Stock) {
    let wanted = corrected(level.wrapping_add(on.profile_level).wrapping_sub(sensitivity).wrapping_add(stock.line_level(line)), before);
    let level = stock.least_level(line, lens).max(wanted);
    let placed = stock.placed(line, level, step, lens);
    let Split { first, second } = stock.split(line, placed.level, placed.gain);
    (on.level, on.compensated, on.step, on.gain, on.time) = (level, placed.level, step, first.wrapping_add(second), placed.time);
}

/// At the step the line itself has for the level: `0xf79e48`.
pub fn along(line: Line, before: i16, lens: u32, level: i16, sensitivity: i16, on: &mut OnLine, stock: &impl Stock) {
    let steps = stock.line_steps(line, lens);
    let line_level = stock.line_level(line);
    let wanted = corrected(line_level.wrapping_add(level.wrapping_add(on.profile_level).wrapping_sub(sensitivity)), before);
    let [nearest, farthest] = steps;
    let base = stock.window(line, -1, farthest, lens).base;
    let mut step = farthest;
    while nearest.0 < step.0 {
        let next = Step(step.0 - 1);
        let [from, _] = stock.neighbours(line, step, steps, lens);
        let [_, to] = stock.neighbours(line, next, steps, lens);
        let above = |level: i16, step: Step| level.wrapping_sub(base).wrapping_add(stock.step_level(step, lens));
        let middle = (i32::from(above(from, step)) + i32::from(above(to, next))) / 2;
        if middle < i32::from(wanted) { break; }
        step = next;
    }
    let level = stock.least_level(line, lens).max(wanted);
    let placed = stock.placed(line, level, step, lens);
    let Split { first, second } = stock.split(line, placed.level, placed.gain);
    let gain = first.wrapping_add(second);
    (on.level, on.compensated, on.step, on.gain, on.time) = (placed.level.wrapping_sub(gain).wrapping_add(stock.step_level(step, lens)), placed.level, step, gain, line_level.wrapping_add(placed.time));
}

/// Whether a level lies past the line's ends at this step: `0xf79178`.
pub fn past_line(mode: Mode, line: Line, lens: u32, step: Step, level: i16, stock: &impl Stock) -> Outside {
    let [nearest, farthest] = if stock.is_second_group(mode) { [step; 2] } else { stock.line_steps(line, lens) };
    let highest = stock.half_setting(Setting(0x6c05)).wrapping_add(stock.step_level(farthest, lens));
    let lowest = last_level(line, nearest, stock.step_level(nearest, lens), lens, stock);
    Outside(u32::from(highest < level) << 1 | u32::from(level < lowest))
}

impl Exposure {
    /// Without what the cell and the search add.
    fn on_line(&mut self, on: &OnLine, before: i16, row_level: i16, number: CellNumber, readout: Readout, stock: &impl Stock) {
        *self = Self {
            level: on.level, _02: self._02, step: on.step, compensated: 0, time: on.compensated, gain: on.gain.wrapping_add(on.profile_level), _0e: self._0e, readout_level: stock.readout_level(readout), raised: 0, floor: 0,
            before: corrected(0, before), column_level: 0, row_level, number, has_column: self.has_column, kind: 0, readout, _2c: 0, _2d: self._2d, chosen: readout, line_level: on.profile_level, line_gain: on.gain,
            line_part: 0, percent: 100, line_time: 0, selector: 0, _43: self._43, second_compensated: 0, _46: 0, correction: 0, cap: 0, target: 0, light: 0, is_above: 0,
        };
    }

    /// What the cell adds: `0xf66d7c`.
    fn in_cell(&mut self, cell: Cell, stock: &impl Stock) {
        let row = stock.row_level(cell);
        (self._0e, self.column_level, self.row_level, self.number) = (0, i16::from(cell.column) * 100, row, stock.number(cell));
        self.has_column = u32::from(cell.column != 0);
        self.kind = match cell { Cell { column: 0, .. } => 0, Cell { row: 0, .. } => 1, _ => 2 };
        if self.floor != 0 { self.raised = self.raised.wrapping_add(row); }
    }

    /// The owner's test settings in place of the search: `0xf66530`.
    fn force(&mut self, lens: u32, stock: &impl Stock) {
        let (step, time, gain, readout) = stock.forced();
        let readout_level = stock.readout_level(readout);
        let compensation = stock.compensation(step, lens);
        *self = Self {
            step, time, gain: gain.wrapping_sub(readout_level).max(stock.profile_level(2)), compensated: compensation, second_compensated: compensation, readout, _2c: 0, readout_level, chosen: readout, raised: 0, floor: 0, before: 0,
            line_level: 0, line_gain: 0, line_part: 0, percent: 100, line_time: 0, selector: 0, _46: 0, correction: 0, cap: 0, target: 500, is_above: 0, ..*self
        };
    }
}

/// The level and step the exposures shown before the shot are for.
struct Shown { level: i16, sensitivity: i16, step: Step }

impl Shown {
    /// `0xf669b4`.
    fn exposure(&self, request: &Request, taken: Step, sensitivity: i16, shown: &mut Exposure, stock: &impl Stock) {
        let program = &request.program;
        let step = if self.step == Step::OPEN { taken } else { self.step };
        let held = stock.has_line(program);
        let kind = if matches!(program._98, 1 | 2) { program._9c } else { program._98 };
        let (level, sensitivity) = if held { (stock.step_level(step, request.lens).wrapping_add(program.offset), sensitivity) } else { (self.level, self.sensitivity) };
        let choice = Choice { movie: program.movie, _04: program._a0, kind, mode: program.mode, _10: program._a8, held: u32::from(held), _18: program._88, _1c: 0, _20: 0, _24: 10, _26: if stock.sensor_choice(program) == 1 { 2 } else { 1 }, _27: 0 };
        let found = found(&ByLight { program, line: stock.line(&choice), lens: request.lens, level, sensitivity, step }, stock);
        shown.on_line(&found.on, program.before, stock.number_level(program.number), program.number, found.readout, stock);
        (shown.line_part, shown.line_time, shown.selector) = (found.part, found.time, found.selector);
    }
}

/// `0xf66e3c`'s exposure by the line alone, and how it lies past the line's ends.
fn plain(request: &Request, level: i16, plain: &mut Exposure, stock: &impl Stock) -> Outside {
    let (program, lens, sensitivity) = (&request.program, request.lens, request.asked.level);
    let line = stock.line(&Choice { movie: program.movie, _04: program._a0, kind: program._98, mode: program.mode, _10: program._a8, held: 0, _18: program._88, _1c: 0, _20: 0, _24: 10, _26: 0, _27: 2 });
    let [near, _] = stock.line_steps(line, lens);
    let mut on = OnLine { level: 0, compensated: 0, step: Step(0), profile_level: stock.profile_level(3), gain: 0, time: 0, _0e: 0 };
    if stock.line_kind(line) == 0x2e { at_step(line, program.before, lens, level, sensitivity, Step(program._3c), &mut on, stock); } else { along(line, program.before, lens, level, sensitivity, &mut on, stock); }
    let settled = stock.settle(line, &Settling { step: on.step, near, compensated: on.compensated, gain: on.gain, time: on.time, kind: program._98, lens, source: program.source });
    (on.compensated, on.gain) = (settled.compensated, settled.part.wrapping_add(settled.gain));
    plain.on_line(&on, program.before, stock.number_level(program.number), program.number, settled.readout, stock);
    (plain.line_part, plain.line_time, plain.selector) = (settled.part, settled.time, settled.selector);
    if program.movie != 1 { return Outside(0); }
    let past = past_line(program.mode, line, lens, on.step, on.profile_level.wrapping_add(level).wrapping_sub(sensitivity).wrapping_add(stock.line_level(line)), stock);
    if program.choice == 6 { past } else { Outside(0) }
}

/// The ranges besides the plain one that a shot is exposed for.
fn ranges(asked: u32) -> core::ops::Range<usize> { match asked { 3 => 0..0, 1 => 1..2, 0 => 0..1, 4 => 0..3, _ => 2..3 } }

/// Every cell, with its place among what is kept by cell.
fn each_cell(mut take: impl FnMut(Cell, usize, usize)) { for column in 0..COLUMNS { for row in 0..ROWS { take(Cell { column: column as u8, row: row as u8 }, column, row); } } }

impl Request {
    fn has(&self, cell: Cell) -> bool { (self.begin.column..self.end.column).contains(&cell.column) && (self.begin.row..self.end.row).contains(&cell.row) }

    /// The limits of all cells for a range; answers those of the first one in use.
    fn place(&self, range: u32, moved: &Cells<i16>, steps: &mut Cells<[i16; SHOTS]>, places: &mut Cells<Place>, stock: &impl Stock) -> (Bounds, bool) {
        let mut first = (Bounds::default(), false);
        each_cell(|cell, column, row| {
            let (mut bounds, kept) = (Bounds::default(), &mut places[column][row]);
            place(self, cell, moved[column][row], range, &mut bounds, &mut steps[column][row], kept, stock);
            if cell == self.begin { first = (bounds, kept.is_past != 0); }
        });
        first
    }

    /// A cell's shots and what is shown for them; answers how many they are.
    fn expose(&self, cell: Cell, place: &Place, mark: i16, range: u32, single: Option<Shot<'_>>, taken: &mut Taken<'_>, shown: &mut Exposure, by: &Shown, stock: &impl Stock) -> u32 {
        let program = &self.program;
        let forced = stock.setting(Setting(0xa8)) & 1 != 0;
        let mut search = Search::of(self, place, cell, mark, range, stock);
        let [Reached { flags, .. }, ..] = place.reached;
        let again = keeps_before(program.choice, flags) && program.before != 0;
        let is_single = !matches!(program.bracket, Bracket::EXPOSURE | Bracket::RANGE);
        if let Some(mut single) = single {
            search.whole(forced, &mut single, stock);
            if is_single { taken.keep(&single); }
        } else if is_single {
            if let Some(mut first) = taken.shot(0) { search.whole(forced, &mut first, stock); }
        }
        let count = match program.bracket {
            Bracket::EXPOSURE => {
                taken.by_exposure(&mut search, &self.shots, place.level, true, stock);
                if again {
                    search.before = 0;
                    taken.by_exposure(&mut search, &self.shots, place.level.wrapping_add(program.before), false, stock);
                }
                self.shots.count
            }
            Bracket::RANGE => {
                taken.by_range(&mut search, self, place, mark, place.second_level, true, stock);
                if again {
                    (search.level, search.before) = (search.level.wrapping_add(program.before), 0);
                    taken.by_range(&mut search, self, place, mark, place.second_level.wrapping_add(program.before), false, stock);
                }
                self.shots.count
            }
            _ => {
                let [first, ..] = &mut *taken.exposures;
                first.light = search.light(stock);
                if again {
                    (search.level, search.before) = (search.level.wrapping_add(program.before), 0);
                    search.uncompensated(&mut first.light, stock);
                }
                1
            }
        };
        let [first, ..] = &*taken.exposures;
        let sensitivity = if self.asked.automatic == 1 { first.readout_level.wrapping_add(first.gain).wrapping_add(stock.row_level(cell)) } else { self.asked.sensitivity };
        by.exposure(self, first.step, sensitivity, shown, stock);
        count
    }
}

impl Search {
    /// The shot without a bracket.
    fn whole(&mut self, forced: bool, out: &mut Shot<'_>, stock: &impl Stock) {
        *out.outside = stock.search(self);
        self.exposure(out.exposure, stock);
        if forced && self.range == PLAIN {
            *out.excess = self.excess(out.exposure, true, stock);
            out.exposure.force(self.lens, stock);
        } else {
            if forced { out.exposure.force(self.lens, stock); }
            *out.excess = self.excess(out.exposure, true, stock);
        }
    }
}

impl Taken<'_> {
    fn keep(&mut self, single: &Shot<'_>) { if let Some(first) = self.shot(0) { (*first.exposure, *first.outside, *first.excess) = (*single.exposure, *single.outside, *single.excess); } }

    /// What the cell adds to its shots, and the first one for all of them where only their development differs.
    fn end(&mut self, cell: Cell, count: u32, repeated: Option<u32>, stock: &impl Stock) {
        for exposure in self.exposures.iter_mut().take(count as usize) { exposure.in_cell(cell, stock); }
        if let Some(count) = repeated { self.repeat(count); }
    }

    /// The first shot for all of them.
    fn repeat(&mut self, count: u32) {
        for at in 1..SHOTS.min(count as usize) { (self.exposures[at], self.outside[at], self.excess[at]) = (self.exposures[0], self.outside[0], self.excess[0]); }
    }
}

/// The number of the range without one.
const PLAIN: u32 = 4;

/// `0xf66e3c`.
pub fn expose(request: &Request, answer: &mut Answer, stock: &impl Stock) {
    stock.trace(0x0201_0400);
    let (program, alternate) = (&request.program, request.alternate != 0);
    let mut moved = [[0; ROWS]; COLUMNS];
    each_cell(|cell, column, row| {
        let less = if alternate { 0 } else {
            let number = stock.number(cell);
            if number.0 < 4 { request.less.get(stock.setting_of(number) as usize).copied().unwrap_or(0) } else { 0 }
        };
        let response = response(cell, alternate, request.amount, program.metering, stock).wrapping_sub(less);
        let offset = offset(cell, alternate, request.has_offsets != 0, stock);
        (answer.responses[column][row], answer.offsets[column][row], moved[column][row]) = (response, offset, response.wrapping_add(offset));
    });

    let mut first = (Bounds::default(), false);
    let used = ranges(request.ranges);
    for range in used.clone() { first = request.place(range as u32, &moved, &mut answer.ranged_steps[range], &mut answer.ranged_places[range], stock); }
    if matches!(request.ranges, 3 | 4) { first = request.place(PLAIN, &moved, &mut answer.steps, &mut answer.places, stock); }

    let begin = request.begin;
    let own = moved.as_flattened().get(usize::from(begin.column) * ROWS + usize::from(begin.row)).copied().unwrap_or(0);
    let row = if program.movie == 1 { stock.row_level(begin) } else { 0 };
    let level = own.wrapping_sub(request.least).wrapping_add(row).wrapping_add(request.selection.level);
    let (bounds, is_past) = first;
    let level = level.wrapping_add(bounds.held(past_step(begin, request, is_past, 0, stock), level));
    answer.level = level;
    answer.corrected_level = if request.step == Step::OPEN { level.wrapping_sub(program.correction) } else { request.level };
    let by = Shown { level: answer.corrected_level, sensitivity: request.asked.level, step: request.step };

    let [[Place { level: mark, .. }, ..], ..] = answer.places;
    let mut is_begun = false;
    let is_repeated = program.bracket == Bracket::DEVELOPED;
    each_cell(|cell, column, row| {
        if !request.has(cell) { return; }
        // Only the first cell is asked whether it lies past the line.
        let outside = if is_begun { Outside(0) } else {
            answer._5954 = 0;
            plain(request, level, &mut answer.plain, stock)
        };
        is_begun = true;
        let mut taken = Taken { exposures: &mut answer.shots[column][row], outside: &mut answer.outside[column][row], excess: &mut answer.excess[column][row] };
        let mut single = Shot { exposure: &mut answer.single, outside: &mut answer.single_outside, excess: &mut answer.single_excess };
        let shown = &mut answer.shown[column][row];
        answer.count = if program.movie == 1 {
            (*single.exposure, *single.outside, *single.excess, *shown) = (answer.plain, outside, 0, answer.plain);
            taken.keep(&single);
            1
        } else {
            request.expose(cell, &answer.places[column][row], mark, PLAIN, Some(single), &mut taken, shown, &by, stock)
        };
        taken.end(cell, answer.count, is_repeated.then_some(request.shots.count), stock);
    });

    for range in used {
        let places = &answer.ranged_places[range];
        let [[Place { level: mark, .. }, ..], ..] = *places;
        each_cell(|cell, column, row| {
            if !request.has(cell) { return; }
            let mut taken = Taken { exposures: &mut answer.ranged[range][column][row], outside: &mut answer.ranged_outside[range][column][row], excess: &mut answer.ranged_excess[range][column][row] };
            let count = request.expose(cell, &places[column][row], mark, range as u32, None, &mut taken, &mut answer.ranged_shown[range][column][row], &by, stock);
            if matches!(program.bracket, Bracket::EXPOSURE | Bracket::RANGE) { answer.count = count; }
            taken.end(cell, answer.count, is_repeated.then_some(request.shots.count), stock);
        });
    }
    if program.bracket == Bracket::DEVELOPED { answer.count = request.shots.count; }
    (answer._0000, answer.selection) = (0, request.selection._00);
    stock.trace(0x1201_0400);
}
