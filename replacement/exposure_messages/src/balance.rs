//! Message `0x3c10`, a shot's white balance from 64 parts of the frame, and with flash the way from there to the flash's own
//! weights. Live view's `0x3d02` runs the same steps.
use crate::{colour::Weights, levels::{hundredth, Scale, Table}, settings::{ramp, Setting}};
use core::num::NonZeroU64;
use xm1_saclac_imaging::capture::{gains::{blend_ramp, GainClass, GainRequest}, ports::Adjustments, AdjustmentKey};

pub const PARTS: usize = 64;
const CUSTOM: u32 = 0x1c;
const CUSTOM_VARIANT: u32 = 7;
const PERCENT: u16 = 100;
const FULL: u16 = 0x80;

/// The request without its callback.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Request {
    _00: u32,
    mode: u32,
    _08: u32,
    _0c: u32,
    bank: u32,
    _14: u16,
    _16: u16,
    variant: u32,
    fixed: [u16; 3],
    _22: u16,
    _24: u32,
    custom_source: u32,
    flags: u16,
    /// The frame's, then three more by configuration.
    levels: [u16; 4],
    _36: [u16; 2],
    _3a: u16,
    preset: u32,
    _40: u32,
    flash: u32,
    flash_kind: u32,
    _4c: [u16; 6],
    _58: u32,
    _5c: [u32; 3],
    statistics: u32,
    column: i16,
    light: i16,
    /// A cell's sides.
    cell: [u32; 2],
    exposure: u32,
    sensitivity: u32,
    pixels: u32,
    _84: u32,
    marked: u32,
    movie: u32,
    source: u32,
    shot: [u16; 3],
    _9a: [u16; 6],
    ambient: i16,
    measured: u32,
    choice: u32,
    planned: u16,
    share: u8,
    _b3: u8,
    amounts: [u32; 6],
    correction: u16,
    limit: i16,
    set: u32,
    scene: u32,
    _d8: u32,
}

const _: () = assert!(size_of::<Request>() == 0xdc && core::mem::offset_of!(Request, statistics) == 0x68 && core::mem::offset_of!(Request, amounts) == 0xb4 && core::mem::offset_of!(Request, set) == 0xd0);

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Question {
    mode: u32,
    _04: u32,
    own_mode: u32,
    level: u16,
    _0e: u16,
    flash: u32,
    flash_kind: u32,
    statistics: u32,
    rate: i16,
    column: i16,
    cell: [u32; 2],
    pixels: u32,
    source: u32,
    live: u32,
    profile: u32,
    /// What a part's level counts from.
    origin: u16,
    ambient_level: i16,
    _3c: [u16; 6],
    exposure: i16,
    flash_level: i16,
    flash_correction: u16,
    ambient: i16,
    measured: u32,
    choice: u32,
    planned: i16,
    share: u8,
    _5b: u8,
    /// Before the flash and with it: each at two distances, then both as planned.
    amounts: [u32; 6],
    limit: i16,
    correction: u16,
    set: u32,
    /// Stock never sets it.
    movie: u32,
    marked: u32,
    scene: u32,
    marks: u32,
    marks_age: u32,
    flags: u16,
    _92: u16,
}

const _: () = assert!(size_of::<Question>() == 0x94 && core::mem::offset_of!(Question, origin) == 0x38 && core::mem::offset_of!(Question, amounts) == 0x5c && core::mem::offset_of!(Question, marks) == 0x88);

/// Where a part lies against the bounds of daylight.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct Side(u32);

impl Side {
    const ABOVE: Self = Self(0);
    const WITHIN: Self = Self(1);
    const BELOW: Self = Self(2);
    const UNUSABLE: Self = Self(3);
}

/// Red and blue in percent of green.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Tint { red: u16, blue: u16 }

impl Tint {
    const GREY: Self = Self { red: PERCENT, blue: PERCENT };

    fn from_grey(self) -> u32 {
        let [red, blue] = [self.red, self.blue].map(|share| u32::from(PERCENT).wrapping_sub(u32::from(share)));
        red.wrapping_mul(red).wrapping_add(blue.wrapping_mul(blue))
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Part {
    measured: Tint,
    /// On the curve's other side, and between its bounds.
    moved: Tint,
    drawn: Tint,
    level: u16,
    _0e: u16,
    side: Side,
    counts: u8,
    _15: u8,
    by_place: u16,
    by_distance: u16,
    by_amount: u16,
    drawn_to_curve: u32,
    by_curve: u16,
    draw: u16,
}

/// The parts, their centres, and the curve's point nearest to the last one.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Parts {
    parts: [Part; PARTS],
    first: Tint,
    second: Tint,
    /// Of the first centre from grey, squared.
    distance: u32,
    centre: Tint,
    nearest: Tint,
    from_grey: u32,
    /// How far a part above the curve moves to it, and one below the lower bound: red, then blue.
    from_above: u8,
    from_below: [u8; 2],
    _91b: u8,
    without_centre: u32,
}

/// From the settings `0x8052` to `0x805a`.
#[derive(Clone, Copy)]
#[repr(C)]
struct Drawing {
    applies: u32,
    to: Tint,
    near: u16,
    width: u16,
    most: u8,
    _0d: [u8; 3],
    unmarked: u32,
    oldest: u16,
    _16: u16,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Mix {
    percent: u8,
    red: u8,
    blue: u8,
    _03: u8,
    level: u16,
    share: u8,
    _07: u8,
    by_level: u16,
    _0a: u16,
    before: u32,
    with: u32,
    _14: u32,
    added: i64,
    planned: u8,
    _21: [u8; 7],
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Work {
    level: u16,
    origin: u16,
    mean: i16,
    _06: u16,
    /// Red, green, blue and green by part.
    amounts: [[u32; PARTS]; 4],
    parts: Parts,
    drawing: Drawing,
    follows: u32,
    base: [u16; 3],
    unreduced: [u16; 3],
    by_from_grey: u16,
    by_level: u16,
    shares: [u16; 2],
    flash_share: u16,
    _d5a: [u16; 3],
    result: [u16; 3],
    _d66: u16,
    full: u32,
    kept: u32,
    mix: Mix,
    unmixed: [u16; 3],
    _d9e: u16,
}

const _: () = assert!(size_of::<Part>() == 0x24 && size_of::<Work>() == 0xda0 && core::mem::offset_of!(Work, parts) == 0x408 && size_of::<Parts>() == 0x920
    && core::mem::offset_of!(Work, drawing) == 0xd28 && core::mem::offset_of!(Work, base) == 0xd44 && core::mem::offset_of!(Work, result) == 0xd60 && core::mem::offset_of!(Work, mix) == 0xd70 && core::mem::offset_of!(Work, unmixed) == 0xd98);

/// At `0x16ecac0`.
#[repr(C)]
pub struct State {
    _000: [u8; 0xe0],
    weights: [u16; 3],
    _0e6: u16,
    class: u32,
    chosen: [u16; 3],
    _0f2: [u16; 6],
    limit: u16,
    _100: [u32; 3],
    frame: Question,
    frame_work: Work,
    plain: Question,
    _fd4: u32,
    plain_work: Work,
    other: Question,
    _1e0c: u32,
    other_work: Work,
    question: LimitQuestion,
    limited: Limited,
    _2bf8: [u32; 2],
    values: [u32; 4],
    marks: Marks,
}

#[repr(C)]
struct Marks { ready: u32, cells: [u8; 20 * 15], tick: u32 }

const MARKS_READY: u32 = 3;

const _: () = assert!(core::mem::offset_of!(State, frame) == 0x10c && core::mem::offset_of!(State, plain) == 0xf40 && core::mem::offset_of!(State, plain_work) == 0xfd8 && core::mem::offset_of!(State, other) == 0x1d78
    && core::mem::offset_of!(State, other_work) == 0x1e10 && core::mem::offset_of!(State, question) == 0x2bb0 && core::mem::offset_of!(State, limited) == 0x2bf0 && core::mem::offset_of!(State, marks) == 0x2c10 && core::mem::offset_of!(Marks, tick) == 0x130);

#[derive(Clone, Copy)]
#[repr(C)]
struct LimitQuestion {
    mode: u32,
    variant: u32,
    automatic: u16,
    _0a: u16,
    sensitivity: u32,
    column: u32,
    level: i16,
    bound: i16,
    kind: u32,
    metering: u32,
    range: u32,
    parts: [u16; 2],
    offset: i16,
    added: u16,
    _2c: [u16; 2],
    own: u16,
    _32: u16,
    size: u32,
    light: i16,
    _3a: u16,
    preset: u32,
}

#[repr(C)]
struct Limited { tenths: u8, _1: [u8; 3], applies: u32 }

const _: () = assert!(size_of::<LimitQuestion>() == 0x40 && core::mem::offset_of!(LimitQuestion, size) == 0x34);

/// What the callback receives.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Answer {
    flash: u32,
    weights: [u16; 3],
    _0a: u16,
    class: u32,
    chosen: [u16; 3],
    plain: [u16; 3],
    other: [u16; 3],
    limit: u16,
    limit_level: i16,
    correction: i16,
    nearest: [u32; 2],
}

const _: () = assert!(size_of::<Answer>() == 0x30 && core::mem::offset_of!(Answer, other) == 0x1c && core::mem::offset_of!(Answer, nearest) == 0x28);

pub trait Stock: Scale {
    /// Red, green, blue and green of a cell of the statistics at this address.
    fn cell(&self, statistics: u32, cell: u8) -> [u32; 4];
    /// The marks at this address.
    fn mark(&self, marks: u32, cell: u16) -> u8;
    /// Milliseconds since this tick.
    fn age(&self, tick: u32) -> u32;
    fn weights(&self, class: GainClass, column: i16) -> Weights;
    fn custom_weights(&self, source: u32, column: i16) -> Weights;
    fn class(&self, request: &GainRequest) -> GainClass;
    /// Of a full cell's amount, for `relative`.
    fn reference(&self, amount: u32) -> u16;
    fn relative(&self, amount: u64, reference: u16) -> i16;
    fn rate_class(&self, rate: i16) -> u32;
    fn trace(&self, word: u32);
    fn exposure_level(&self, exposure: u32) -> i32;
    fn sensitivity_level(&self, sensitivity: u32, exposure: u32) -> i32;
    fn pixels_level(&self, pixels: u32) -> i32;
}

fn of(weights: Weights) -> [u16; 3] { [weights.green, weights.red, weights.blue] }

/// Stock stops the camera at a divisor of 0.
fn divided(dividend: u32, divisor: u32) -> u32 { dividend.checked_div(divisor).unwrap_or(if dividend == 0 { 0 } else { u32::MAX }) }

/// `share` of the way from `from` to `to`, in 1/128.
fn mixed(to: u16, from: u16, share: u16) -> u16 { from.wrapping_add(((i32::from(to) - i32::from(from)).wrapping_mul(i32::from(share)) >> 7) as u16) }

/// Rounded towards 0.
fn share_of(distance: i32, share: u16) -> u16 { (distance.wrapping_mul(i32::from(share)) / i32::from(FULL)) as u16 }

/// From the third setting's value at the first one's tenths of a stop to the fourth's at the second's: `0xfe3e48`.
fn by_level(first: Setting, level: i16, scale: &impl Scale) -> u16 {
    let value = |at| i32::from(scale.setting(first.plus(at)));
    ramp(i32::from(level), (value(0) * 10, value(2)), (value(1) * 10, value(3))) as u16
}

/// Between the points whose places enclose `place`; `mask` is what stock keeps of the dividend.
fn along<const N: usize>(places: &[u32; N], place: u32, mask: u32, value: impl Fn(usize) -> u32) -> u32 {
    if places.first().is_some_and(|first| place <= *first) { return value(0); }
    if places.last().is_some_and(|last| *last < place) { return value(N - 1); }
    let mut from = 0;
    for (at, to) in places.iter().copied().enumerate() {
        if place <= to && at != 0 {
            let sum = value(at - 1).wrapping_mul(to - place).wrapping_add(value(at).wrapping_mul(place.wrapping_sub(from)));
            return divided(sum & mask, to.wrapping_sub(from));
        }
        from = to;
    }
    value(N - 1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Light { Available, Flash, Second, SecondOne, SecondTwo }

impl Question {
    fn light(&self) -> Light {
        match (self.flash, self.flash_kind) { (1, _) => Light::Flash, (2 | 3, 1) => Light::SecondOne, (2 | 3, 2) => Light::SecondTwo, (2 | 3, _) => Light::Second, _ => Light::Available }
    }

    fn is_custom(&self) -> bool { self.mode == CUSTOM }

    /// The bounds of usable parts, six each: red, highest blue, lowest blue (`0xfde670`).
    fn bounds(&self) -> Setting {
        Setting(match (self.light(), self.is_custom()) {
            (Light::Flash, true) => 0x798d,
            (Light::Available, true) => 0x797b,
            (_, true) => 0x8328,
            (Light::Flash, false) => 0x7969,
            (Light::Available, false) => 0x7957,
            (Light::SecondOne, false) => 0x8304,
            (Light::SecondTwo, false) => 0x8316,
            (Light::Second, false) => 0x7cd5,
        })
    }

    /// `0xfde930`.
    fn daylight(&self, scale: &impl Scale) -> Daylight {
        let curve = match (self.light(), self.is_custom()) {
            (Light::Flash, _) => 0x1_b800,
            (Light::Available, _) => 0x1_b400,
            (_, true) => 0x1_c400,
            (Light::SecondOne, false) => 0x1_bc00,
            (Light::SecondTwo, false) => 0x1_c000,
            (Light::Second, false) => 0x1_b000,
        };
        let [first, last] = [0, 5].map(|at| 2 * u16::from(scale.setting(self.bounds().plus(at))));
        Daylight { curve: Curve(scale.settings_from(Setting(curve))), lower: Curve(scale.settings_from(Setting(curve + 0x200))), first, last }
    }

    /// Weights by place, three by three: red, then blue (`0xfde82c`).
    fn places(&self) -> Setting {
        Setting(match (self.is_custom(), self.flash) { (true, 0) => 0x79cf, (true, _) => 0x79d5, (false, 1) => 0x79a5, (false, 2 | 3) => 0x7ce8, (false, _) => 0x799f })
    }

    /// Eight squared distances from grey and nine weights: `0xfdebc0`.
    fn by_from_grey(&self) -> [Setting; 2] {
        let [places, values] = match (self.light(), self.profile, self.mode) {
            (Light::Flash, _, CUSTOM) => [0x7a5b, 0x7a74],
            (Light::Flash, _, 3) => [0x7a17, 0x7e89],
            (Light::Flash, _, 0x19) => [0x7a17, 0x7a7d],
            (Light::Flash, _, _) => [0x7a17, 0x7a30],
            (Light::Available, 2, _) => [0x7f97, 0x7fa7],
            (Light::Available, 3, _) => [0x7ff5, 0x8005],
            (Light::Available, _, 3) => [0x7a07, 0x7e80],
            (Light::Available, _, 0xb..=0xd) => [0x7a07, 0x7a42],
            (Light::Available, _, 0x10 | 0x21) => [0x7a07, 0x7a39],
            (Light::Available, _, 0x19) => [0x7a07, 0x7a7d],
            (Light::Available, _, CUSTOM) => [0x7a4b, 0x7a6b],
            (Light::Available, _, _) => [0x7a07, 0x7a27],
            (_, _, CUSTOM) => [0x836e, 0x837e],
            (Light::SecondOne, _, _) => [0x833c, 0x834c],
            (Light::SecondTwo, _, _) => [0x8355, 0x8365],
            (Light::Second, _, _) => [0x7cef, 0x7cff],
        };
        [Setting(places), Setting(values)]
    }

    /// Eight reds, and as many shares of red and then of blue: `0xfdee90`.
    fn shares(&self) -> [Setting; 2] {
        let [places, values] = match (self.light(), self.profile, self.mode) {
            (Light::Flash, _, CUSTOM) => [0x7ade, 0x7af6],
            (Light::Flash, _, 3) => [0x7a8e, 0x7ea3],
            (Light::Flash, _, 0x19) => [0x7a8e, 0x7b16],
            (Light::Flash, _, _) => [0x7a8e, 0x7aa6],
            (Light::Available, 2, _) => [0x7fb0, 0x7fb8],
            (Light::Available, 3, _) => [0x800e, 0x8016],
            (Light::Available, _, 3) => [0x7a86, 0x7e93],
            (Light::Available, _, 0xb..=0xd) => [0x7a86, 0x7ac6],
            (Light::Available, _, 0x10 | 0x21) => [0x7a86, 0x7ab6],
            (Light::Available, _, 0x19) => [0x7a86, 0x7b06],
            (Light::Available, _, CUSTOM) => [0x7ad6, 0x7ae6],
            (Light::Available, _, _) => [0x7a86, 0x7a96],
            (_, _, CUSTOM) => [0x83b7, 0x83bf],
            (Light::SecondOne, _, _) => [0x8387, 0x838f],
            (Light::SecondTwo, _, _) => [0x839f, 0x83a7],
            (Light::Second, _, _) => [0x7d09, 0x7d11],
        };
        [Setting(places), Setting(values)]
    }

    /// Eight reds and eight weights by level: `0xfdf214`.
    fn levels(&self) -> [Setting; 2] {
        let [places, values] = match (self.light(), self.profile, self.mode) {
            (Light::Flash, _, CUSTOM) => [0x7bf8, 0x7c20],
            (Light::Flash, _, 0x19) => [0x7b30, 0x7c40],
            (Light::Flash, _, _) => [0x7b30, 0x7b70],
            (Light::Available, 2, _) => [0x7fc8, 0x7fd0],
            (Light::Available, 3, _) => [0x8026, 0x802e],
            (Light::Available, _, 5) => [0x7b38, 0x7b90],
            (Light::Available, _, 0x12) => [0x7b40, 0x7bb0],
            (Light::Available, _, 0x15) => [0x7b48, 0x7bd0],
            (Light::Available, _, 0x19) => [0x7b28, 0x7c40],
            (Light::Available, _, CUSTOM) => [0x7bf0, 0x7c00],
            (Light::Available, _, _) => [0x7b28, 0x7b50],
            (_, _, CUSTOM) => [0x841f, 0x8427],
            (Light::SecondOne, _, _) => [0x83cf, 0x83d7],
            (Light::SecondTwo, _, _) => [0x83f7, 0x83ff],
            (Light::Second, _, _) => [0x7d22, 0x7d2a],
        };
        [Setting(places), Setting(values)]
    }

    /// The weights for the parts' colours (`0xfdf7fc`) or for the result (`0xfdf874`).
    fn class(&self, use_: Use, scale: &impl Scale) -> GainClass {
        let first = matches!(use_, Use::Parts);
        class(scale.setting(Setting(match (self.flash, self.flash_kind) {
            (2, 1) => if first { 0x8302 } else { 0x833a },
            (2, 2) => if first { 0x8303 } else { 0x833b },
            (2, _) => if first { 0x7cc4 } else { 0x7cc7 },
            (3, _) => if first { 0x7e7d } else { 0x7e7e },
            (1, _) => if first { 0x7cc3 } else { 0x7cc6 },
            _ => if first { 0x7cc2 } else { 0x7cc5 },
        })))
    }

    /// `0xfe085c`.
    pub fn of(request: &Request, live: bool, seen: Seen, before: &Self, stock: &impl Stock) -> Self {
        let film = stock.standard_film() as u16;
        let origin = (request.light as u16).wrapping_sub(request.column as u16).wrapping_add(stock.sensitivity_level(request.sensitivity, request.exposure) as u16)
            .wrapping_add(film).wrapping_add(stock.exposure_level(request.exposure) as u16).wrapping_sub(stock.pixels_level(request.pixels) as u16);
        let [level, second, third, fourth] = request.levels;
        let of_flash = request.flash == 1 && stock.setting(Setting(0x791b)) != 0;
        let ambient = match (of_flash, stock.setting(Setting(0x791a)) != 0) { (false, false) => level, (false, true) => second, (true, false) => third, (true, true) => fourth };
        let [exposure, flash_level, flash_correction] = request.shot;
        Self {
            mode: if request.variant == CUSTOM_VARIANT { CUSTOM } else { request.mode },
            _04: request._08,
            own_mode: if request.mode == CUSTOM { 0 } else { request.mode },
            level: film.wrapping_add(level),
            _0e: before._0e,
            flash: request.flash,
            flash_kind: request.flash_kind,
            statistics: request.statistics,
            rate: request._14 as i16,
            column: request.column,
            cell: request.cell,
            pixels: request.pixels,
            source: request.source,
            live: u32::from(live),
            profile: request.profile(request.mode, request.variant, stock),
            origin,
            ambient_level: film.wrapping_add(ambient) as i16,
            _3c: request._9a,
            exposure: exposure as i16,
            flash_level: flash_level as i16,
            flash_correction,
            ambient: request.ambient,
            measured: request.measured,
            choice: request.choice,
            planned: request.planned as i16,
            share: request.share,
            _5b: before._5b,
            amounts: request.amounts,
            limit: request.limit,
            correction: request.correction,
            set: request.set,
            movie: before.movie,
            marked: request.marked,
            scene: if live { 0 } else { request.scene },
            marks: seen.marks,
            marks_age: seen.age,
            flags: request.flags,
            _92: before._92,
        }
    }
}

/// `marks` is 0 without any.
#[derive(Clone, Copy)]
pub struct Seen { pub marks: u32, pub age: u32 }

impl Seen {
    pub const LIVE: Self = Self { marks: 0, age: u32::MAX };
}

#[derive(Clone, Copy)]
enum Use { Parts, Result }

/// By a setting: `0xfdf99c`.
fn class(number: u8) -> GainClass {
    const CLASSES: [u8; 24] = [0xff, 0x19, 0x1a, 5, 6, 7, 8, 9, 10, 1, 2, 3, 13, 14, 15, 19, 20, 21, 41, 42, 43, 51, 52, 51];
    let [none, ..] = CLASSES;
    GainClass(u32::from(CLASSES.get(usize::from(number)).copied().unwrap_or(none)))
}

struct Program { mode: u32, set: u32, movie: u32, source: u32, flags: u16 }

impl Program {
    /// Whether the switch of this program is on: `0xfde2dc`, `0xfdfc18`.
    fn is_on(&self, switches: Setting, custom: bool, scale: &impl Scale) -> bool {
        let (byte, bit) = match self.mode {
            _ if self.flags & 2 != 0 => (1, 0x01),
            _ if custom => (2, 0x20),
            0 => (0, if self.set == 0 { 0x01 } else { 0x02 }),
            1 | 2 => (1, 0x08),
            3 => (1, 0x10),
            5..=9 => (1, 0x20),
            0xa => (1, 0x40),
            0xb => (1, 0x80),
            0xc | 0xd => (2, 0x01),
            0x10 => (1, if self.source == 5 { 0x04 } else { 0x02 }),
            0x12..=0x14 => (2, 0x10),
            0x15..=0x17 => (2, 0x08),
            0x18 => (2, 0x02),
            0x19..=0x1b => (2, 0x04),
            0x1c => (2, 0x20),
            0x1d => (2, 0x80),
            0x1e => (2, 0x40),
            0x20 => (3, 0x01),
            0x22..=0x24 => (3, 0x10),
            0x25..=0x27 => (3, 0x20),
            0x28..=0x2a => (4, 0x40),
            0x2b..=0x2f | 0x39 => (0, match self.movie { 3 => 0x08, 4 => 0x10, 2 => 0x04, _ => 0x20 }),
            0x30 => (3, 0x08),
            0x31 => (1, 0x01),
            0x32 => (0, 0x80),
            0x33 => (3, 0x02),
            0x34 => (3, 0x04),
            0x35..=0x38 => (0, 0x40),
            _ => return false,
        };
        scale.setting(switches.plus(byte)) & bit != 0
    }
}

impl Request {
    fn values(&self) -> [u32; 4] { let [first, second] = self.cell; [self.statistics, first, second, self.pixels] }

    fn gains(&self) -> GainRequest {
        GainRequest { mode: self.mode, variant: self.variant, bank: self.bank, preset: self.preset, level: self.light, variant_set: self.flash, variant_subset: self.flash_kind, ..GainRequest::default() }
    }

    /// `0xfe0814`.
    fn profile(&self, mode: u32, variant: u32, scale: &impl Scale) -> u32 {
        if self.flash != 0 { return 0; }
        let program = Program { mode, set: self.set, movie: self.movie, source: self.source, flags: self.flags };
        if !program.is_on(Setting(0x7f90), variant == CUSTOM_VARIANT, scale) { 1 } else if self.marked == 0 { 2 } else { 3 }
    }
}

/// Blue by red, a byte each.
#[derive(Clone, Copy)]
struct Curve(Table);

impl Curve {
    fn at(self, red: u16, scale: &impl Scale) -> u16 { u16::from(scale.byte(self.0, u32::from(red))) }
}

struct Daylight { curve: Curve, lower: Curve, first: u16, last: u16 }

fn apart(at: u16, blue: u16, of: Tint) -> u32 {
    let [red, blue] = [i32::from(at) - i32::from(of.red), i32::from(blue) - i32::from(of.blue)];
    red.wrapping_mul(red).wrapping_add(blue.wrapping_mul(blue)) as u32
}

impl Daylight {
    /// The red up from the tint's whose point of `curve` is nearest, while the curve is not below the tint: `0xfe3d70`.
    fn up(&self, curve: Curve, tint: Tint, scale: &impl Scale) -> Option<u16> {
        if tint.red > self.last { return None; }
        nearest(tint, u32::from(tint.red)..u32::from(self.last) + 1, |red| Some(curve.at(red, scale)).filter(|blue| tint.blue <= *blue))
    }

    /// Down from the tint's red, while the curve is not above the tint.
    fn down(&self, tint: Tint, scale: &impl Scale) -> Option<u16> {
        if tint.red < self.first { return None; }
        nearest(tint, (u32::from(self.first)..u32::from(tint.red) + 1).rev(), |red| Some(self.curve.at(red, scale)).filter(|blue| *blue <= tint.blue)).or(Some(tint.red))
    }

    /// The red down from the tint's whose blue on the curve comes closest to it, up to where it moves away: `0xfe3df0`.
    fn level_with(&self, tint: Tint, scale: &impl Scale) -> u16 {
        let (mut nearest, mut least) = (tint.red, u16::MAX);
        if tint.red < self.first { return nearest; }
        for red in (u32::from(self.first)..u32::from(tint.red) + 1).rev() {
            let distance = self.curve.at(red as u16, scale).abs_diff(tint.blue);
            if distance < least { (nearest, least) = (red as u16, distance); } else if distance != least { break; }
        }
        nearest
    }
}

/// The red whose point is nearest to `tint`, up to where `blue` ends. None if it ends at once.
fn nearest(tint: Tint, reds: impl Iterator<Item = u32>, blue: impl Fn(u16) -> Option<u16>) -> Option<u16> {
    let (mut nearest, mut least) = (None, u32::MAX);
    for red in reds {
        let Some(blue) = blue(red as u16) else { break };
        let [across, along] = [(red as i32).wrapping_sub(i32::from(tint.red)), i32::from(blue) - i32::from(tint.blue)];
        let distance = across.wrapping_mul(across).wrapping_add(along.wrapping_mul(along)) as u32;
        if nearest.is_none() || distance < least { (nearest, least) = (Some(red as u16), distance); }
    }
    nearest
}

impl Parts {
    /// `0xfe4304`.
    pub fn clear(&mut self) {
        const NONE: Tint = Tint { red: 0, blue: 0 };
        self.parts = [Part { measured: NONE, moved: NONE, drawn: NONE, level: 0, _0e: 0, side: Side::WITHIN, counts: 0, _15: 0, by_place: 0, by_distance: 0, by_amount: 0, drawn_to_curve: 0, by_curve: 0, draw: 0 }; PARTS];
        (self.first, self.second, self.distance, self.centre, self.nearest, self.from_grey) = (NONE, NONE, 0, NONE, NONE, 0);
        (self.from_above, self.from_below, self._91b, self.without_centre) = (0, [0; 2], 0, 0);
    }

    fn usable(&mut self) -> impl Iterator<Item = (usize, &mut Part)> { self.parts.iter_mut().enumerate().filter(|(_, part)| part.side == Side::WITHIN) }

    /// Which parts lie within the bounds: `0xfe4988`.
    pub fn classify(&mut self, question: &Question, scale: &impl Scale) {
        let six = |first: Setting, factor: u16| core::array::from_fn::<u16, 6, _>(|at| factor * u16::from(scale.setting(first.plus(at as u32))));
        let bounds = question.bounds();
        let (reds, most, least) = (six(bounds, 2), six(bounds.plus(6), 1), six(bounds.plus(12), 1));
        let ([first, ..], [.., last], [highest, ..], [.., lowest]) = (reds, reds, most, least);
        for (_, part) in self.usable() {
            let Tint { red, blue } = part.measured;
            if red < first || highest < blue || last < red || blue < lowest { part.side = Side::UNUSABLE; continue; }
            let mut at = 1;
            while at < 5 && reds[at] < red { at += 1; }
            let ([from_red, to_red], [from_most, to_most], [from_least, to_least]) = ([reds[at - 1], reds[at]], [most[at - 1], most[at]], [least[at - 1], least[at]]);
            // Stock multiplies the 16-bit differences without a sign.
            let bound = |from: u16, to: u16| to.wrapping_add((u32::from(to_red.wrapping_sub(red)).wrapping_mul(u32::from(from.wrapping_sub(to))) as i32).checked_div(i32::from(to_red) - i32::from(from_red)).unwrap_or(0) as u16);
            part.side = if blue > to_most {
                if blue <= bound(from_most, to_most) { Side::WITHIN } else { Side::ABOVE }
            } else if blue < from_least && blue < bound(from_least, to_least) {
                Side::BELOW
            } else {
                Side::WITHIN
            };
            if part.side == Side::WITHIN { part.counts = 1; }
        }
    }

    /// `0xfe4bd4`.
    pub fn weigh_places(&mut self, question: &Question, scale: &impl Scale) {
        let first = question.places();
        let [[red_low, red_middle, red_high], [blue_high, blue_middle, blue_low]] = [(0, 2), (3, 1)].map(|(at, factor)| [0, 1, 2].map(|place| factor * u32::from(scale.setting(first.plus(at + place)))));
        let corners = Setting(if question.is_custom() { 0x79db } else { 0x79ab });
        for (_, part) in self.usable() {
            let [red, blue] = [part.moved.red, part.moved.blue].map(u32::from);
            if red < red_low || blue_high < blue || red_high < red || blue < blue_low { part.by_place = FULL; continue; }
            let (left, reds) = if red_middle < red { (1, [red_middle, red_high]) } else { (0, [red_low, red_middle]) };
            let (upper, blues) = if blue < blue_middle { (1, [blue_middle, blue_low]) } else { (0, [blue_high, blue_middle]) };
            let weight = |across: u32, down: u32| corner(corners.plus(4 * (3 * (left + across) + upper + down)), part.level as i16, scale);
            let row = |down: u32| divided(weight(1, down).wrapping_mul(red.wrapping_sub(reds[0])).wrapping_add(weight(0, down).wrapping_mul(reds[1].wrapping_sub(red))), reds[1].wrapping_sub(reds[0])) & 0xffff;
            part.by_place = divided(blue.wrapping_sub(blues[1]).wrapping_mul(row(0)).wrapping_add(blues[0].wrapping_sub(blue).wrapping_mul(row(1))), blues[0].wrapping_sub(blues[1])) as u16;
        }
    }

    fn sum(&self, weight: impl Fn(&Part) -> u64) -> [u64; 3] {
        self.parts.iter().filter(|part| part.side == Side::WITHIN && part.counts == 1).fold([0; 3], |[red, blue, whole], part| {
            let weight = weight(part);
            [red.wrapping_add(weight.wrapping_mul(u64::from(part.drawn.red))), blue.wrapping_add(weight.wrapping_mul(u64::from(part.drawn.blue))), whole.wrapping_add(weight)]
        })
    }

    /// `0xfe52c0`.
    pub fn first_centre(&mut self) -> Tint {
        let [red, blue, whole] = self.sum(|part| u64::from(part.by_place) * u64::from(part.by_amount) * u64::from(part.by_curve));
        match NonZeroU64::new(whole) {
            Some(whole) => Tint { red: (red / whole) as u16, blue: (blue / whole) as u16 },
            None => { self.without_centre = 1; Tint::GREY }
        }
    }

    /// By how much farther from grey a part lies than the first centre: `0xfe53d0`.
    pub fn weigh_distances(&mut self, mode: u32, scale: &impl Scale) {
        let reach = u32::from(scale.word(Setting(if mode == CUSTOM { 0x7a03 } else { 0x7a01 }))) * 5;
        let centre = self.first.from_grey();
        self.distance = centre;
        for (_, part) in self.usable() {
            let distance = part.drawn.from_grey();
            (part.counts, part.by_distance) = if distance <= centre { (1, FULL) } else if distance < reach.wrapping_add(centre) { (1, FULL.wrapping_sub(divided((distance - centre) << 7, reach) as u16)) } else { (0, 0) };
        }
    }

    /// `0xfe54cc`.
    pub fn second_centre(&mut self) -> Tint {
        let [red, blue, whole] = self.sum(|part| u64::from(part.by_place) * u64::from(part.by_distance) * u64::from(part.by_amount) * u64::from(part.by_curve));
        let centre = NonZeroU64::new(whole).map(|whole| [red, blue].map(|sum| (sum / whole) as u16));
        match centre {
            Some([red, blue]) if red != 0 && blue != 0 => Tint { red, blue },
            _ => { self.without_centre = 1; Tint::GREY }
        }
    }
}

/// A corner's weight by level. Stock divides without a sign, so a weight that rises with the level comes out as it wraps.
fn corner(first: Setting, level: i16, scale: &impl Scale) -> u32 {
    let [from, to, low, high] = [0, 1, 2, 3].map(|at| i32::from(scale.setting(first.plus(at))));
    let (from, to, level) = (from * 10, to * 10, i32::from(level));
    if level <= from { low as u32 } else if to <= level { high as u32 } else { (low as u32).wrapping_sub(divided((low - high).wrapping_mul(level - from) as u32, (to - from) as u32)) & 0xffff }
}

/// A share by level, whose rise stock keeps as a byte.
fn rising(first: Setting, level: i16, scale: &impl Scale) -> u8 {
    let [from, to, low, high] = [0, 1, 2, 3].map(|at| scale.setting(first.plus(at)));
    let (from, to, level) = (i32::from(from) * 10, i32::from(to) * 10, i32::from(level));
    if level <= from { low } else if to <= level { high } else { low.wrapping_add(((level - from) * i32::from(high.wrapping_sub(low))).checked_div(to - from).unwrap_or(0) as u8) }
}

/// Four cells of the marks' grid by part.
const MARKED: Table = Table(0xfe_68ec);

/// `0xfa6cb0` for the brightness alone.
fn brightness([red, green, blue, other_green]: [u32; 4], weights: &Weights) -> u64 {
    let share = |amount: u32, weight: u16| u64::from(amount) * u64::from(weight);
    (share(red, weights.red).wrapping_mul(3) >> 8).wrapping_add(share(other_green.wrapping_add(green), weights.green).wrapping_mul(3) >> 8).wrapping_add(share(blue, weights.blue) >> 8)
}

impl Work {
    /// Each part's amounts, level, weight and place, and the whole frame's level: `0xfe4340`.
    pub fn measure(&mut self, question: &Question, stock: &impl Stock) {
        (self.origin, self.level) = (question.origin, question.level);
        let live = question.live == 1;
        let [width, height] = question.cell;
        let unit = width.wrapping_mul(height) << 2 >> 2;
        let factor = [0x6397, 0x6398, 0x6399].iter().rev().fold(0u32, |sum, at| sum << 8 | u32::from(stock.setting(Setting(*at))));
        self.full = (unit << 2).wrapping_mul(factor);
        let reference = stock.reference(self.full);
        let [low, high] = if live { [0x82d0, 0x82cf] } else { [0x7901, 0x7900] }.map(|setting| stock.unsigned_tenths(Setting(setting)));
        let grey = stock.weights(GainClass(5), question.column);
        let weights = stock.weights(question.class(Use::Parts, stock), question.column);
        let even = stock.setting(Setting(0x791a)) != 0;
        let usable = stock.word(Setting(if matches!(stock.rate_class(question.rate), 1 | 2) { 0x7906 } else { 0x7904 }));
        let amounts = question.by_column(stock);
        let ([from, to], [least, most]) = ([0, 2].map(|at| u32::from(stock.word(amounts.plus(at)))), [4, 5].map(|at| u32::from(stock.setting(amounts.plus(at)))));
        let (mut sum, mut whole) = (0u64, 0u64);
        for at in 0..PARTS {
            let first = (at >> 3) as u8 * 32 + (at & 7) as u8 * 2;
            let mut light = 0u64;
            let (mut red, mut green, mut blue, mut other_green) = (0u32, 0u32, 0u32, 0u32);
            let share = |amount: u32, weight: u16| (u64::from(amount) * u64::from(weight) >> 8) as u32;
            for cell in [0, 1, 16, 17] {
                let own = stock.cell(question.statistics, first + cell);
                light = light.wrapping_add(brightness(own, &grey));
                let [r, g, b, h] = own;
                (red, green, blue, other_green) = (red.wrapping_add(share(r, weights.red)), green.wrapping_add(share(g, weights.green)), blue.wrapping_add(share(b, weights.blue)), other_green.wrapping_add(share(h, weights.green)));
            }
            if !live {
                let share = if even { 1 } else { u64::from(stock.setting(Setting(0x7c62 + u32::from(stock.byte(PLACES, at as u32))))) };
                (sum, whole) = (sum.wrapping_add(light.wrapping_mul(share)), whole.wrapping_add(share));
            }
            let level = i32::from(stock.relative(light, reference));
            let level = if level < -low { -low } else { level.min(high) } as u16;
            let (red, green, blue, other_green) = (divided(red, unit), divided(green, unit), divided(blue, unit), divided(other_green, unit));
            let [reds, greens, blues, other_greens] = &mut self.amounts;
            (reds[at], greens[at], blues[at], other_greens[at]) = (red, green, blue, other_green);
            let green = other_green.wrapping_add(green) >> 1;
            let Some(part) = self.parts.parts.get_mut(at) else { continue };
            part.level = level.wrapping_add(self.origin);
            let limit = u32::from(usable);
            part.by_amount = if green < limit && red < limit && blue < limit {
                (if green >= to { most } else if green <= from { least } else { least.wrapping_add(divided(most.wrapping_sub(least).wrapping_mul(green - from), to.wrapping_sub(from))) }) as u16
            } else {
                part.side = Side::UNUSABLE;
                0
            };
            let tint = if green == 0 { Tint { red: 0, blue: 0 } } else { Tint { red: divided(red.wrapping_mul(100), green) as u16, blue: divided(blue.wrapping_mul(100), green) as u16 } };
            (part.measured, part.moved, part.drawn, part.by_curve, part.draw) = (tint, tint, tint, FULL, 0);
        }
        if !live { self.mean = (stock.relative(NonZeroU64::new(whole).map_or(0, |whole| sum / whole), reference) as u16).wrapping_add(self.origin) as i16; }
    }

    /// Parts above the curve move to it, those below its lower bound to that, and with marks some are drawn to it: `0xfe4ea4`.
    pub fn move_to_curve(&mut self, question: &Question, stock: &impl Stock) {
        let daylight = question.daylight(stock);
        let level = self.level as i16;
        let shares = Setting(if question.is_custom() { 0x7c98 } else if matches!(question.mode, 0xb..=0xd) { 0x7c8f } else { 0x7c86 });
        self.parts.from_above = stock.setting(shares);
        self.parts.from_below = [1, 5].map(|at| rising(shares.plus(at), level, stock));
        self.drawing = Drawing::of(question, &self.drawing, stock);
        let [from_above, below_red, below_blue] = [self.parts.from_above, self.parts.from_below[0], self.parts.from_below[1]].map(u16::from);
        let drawing = &self.drawing;
        for (at, part) in self.parts.usable() {
            let tint = part.measured;
            if daylight.curve.at(tint.red, stock) < tint.blue {
                let way = u32::from(tint.red - daylight.level_with(tint, stock)) * u32::from(from_above) >> 7;
                part.moved.red = tint.red.wrapping_sub(way as u16);
                continue;
            }
            if drawing.applies != 0 && question.marks_of(at, stock) >= stock.setting(Setting(0x805c)) {
                let share = ramp((apart(tint.red, tint.blue, drawing.to) & 0xffff) as i32, (i32::from(drawing.near), i32::from(drawing.most)), (i32::from(drawing.near.wrapping_add(drawing.width)), 0)) as u8;
                part.drawn_to_curve = if share == 0 { 2 } else { 1 };
                let red = daylight.up(daylight.curve, tint, stock).unwrap_or(tint.red);
                part.moved = Tint { red: mixed(red, tint.red, u16::from(share)), blue: mixed(daylight.curve.at(red, stock), tint.blue, u16::from(share)) };
            }
            let tint = part.moved;
            if tint.blue < daylight.lower.at(tint.red, stock) {
                let red = daylight.up(daylight.lower, tint, stock).unwrap_or(tint.red);
                part.moved = Tint { red: mixed(red, tint.red, below_red), blue: mixed(daylight.lower.at(red, stock), tint.blue, below_blue) };
            }
        }
    }

    /// Weights by the distance from the curve, and a part of the way there: `0xfe65b0`.
    pub fn draw_to_curve(&mut self, question: &Question, stock: &impl Stock) {
        let daylight = question.daylight(stock);
        let program = Program { mode: question.mode, set: question.set, movie: question.movie, source: question.source, flags: question.flags };
        let follows = program.is_on(Setting(0x8068), false, stock);
        self.follows = u32::from(follows);
        let level = self.level as i16;
        let [weights, draws] = [0x806e, 0x809f].map(|first| (
            core::array::from_fn::<u32, 8, _>(|at| u32::from(stock.word(Setting(first + 2 * at as u32)).wrapping_shl(1))),
            core::array::from_fn::<u16, 8, _>(|at| by_level(Setting(first + 0x10 + 4 * at as u32), level, stock)),
        ));
        let value = |(places, values): &([u32; 8], [u16; 8]), place: u32| along(places, place, 0xffff, |at| values.get(at).copied().map_or(0, u32::from)) as u16;
        for part in &mut self.parts.parts {
            let tint = part.moved;
            if part.side != Side::WITHIN { (part.draw, part.by_curve, part.drawn) = (0, 0, tint); continue; }
            let to = if daylight.curve.at(tint.red, stock) < tint.blue {
                Tint { red: daylight.level_with(tint, stock), blue: tint.blue }
            } else if follows {
                let red = daylight.up(daylight.curve, tint, stock).unwrap_or(tint.red);
                Tint { red, blue: daylight.curve.at(red, stock) }
            } else {
                (part.draw, part.by_curve, part.drawn) = (0, FULL, tint);
                continue;
            };
            part.by_curve = value(&weights, apart(to.red, to.blue, tint) & 0xffff);
            part.draw = value(&draws, u32::from(tint.red));
            let drawn = |to: u16, from: u16| from.wrapping_add(share_of(i32::from(to) - i32::from(from), part.draw));
            part.drawn = Tint { red: drawn(to.red, tint.red), blue: drawn(to.blue, tint.blue) };
        }
    }

    /// `0xfe67e4`.
    fn weigh(&mut self, question: &Question, stock: &impl Stock) {
        self.parts.classify(question, stock);
        self.parts.weigh_places(question, stock);
        self.move_to_curve(question, stock);
        self.draw_to_curve(question, stock);
        self.parts.first = self.parts.first_centre();
        self.parts.weigh_distances(question.mode, stock);
        self.parts.second = self.parts.second_centre();
        self.parts.centre = self.parts.second;
    }

    /// How much of the way to the centre's colour is taken: `0xfe5648`.
    pub fn reduce(&mut self, question: &Question, stock: &impl Stock) {
        let centre = self.parts.centre;
        let from_grey = centre.from_grey();
        let daylight = question.daylight(stock);
        let on_curve = daylight.curve.at(centre.red, stock);
        let nearest = if on_curve == centre.blue {
            centre
        } else {
            let red = if centre.blue < on_curve { daylight.up(daylight.curve, centre, stock) } else { daylight.down(centre, stock) }.unwrap_or(0);
            Tint { red, blue: daylight.curve.at(red, stock) }
        };
        let red = u32::from(nearest.red);
        let byte = |first: Setting| move |at: usize| u32::from(stock.setting(first.plus(at as u32)));

        let [places, values] = question.by_from_grey();
        let places = core::array::from_fn::<u32, 9, _>(|at| at.checked_sub(1).map_or(0, |at| u32::from(stock.word(places.plus(2 * at as u32))) * 5));
        self.by_from_grey = along(&places, from_grey, u32::MAX, byte(values)) as u16;

        let reds = |first: Setting| core::array::from_fn::<u32, 8, _>(|at| 2 * u32::from(stock.setting(first.plus(at as u32))));
        let [places, values] = question.shares();
        let places = reds(places);
        self.shares = [0, 8].map(|set| along(&places, red, u32::MAX, byte(values.plus(set))) as u16);

        let [places, values] = question.levels();
        let level = self.level as i16;
        self.by_level = along(&reds(places), red, 0xffff, |at| u32::from(by_level(values.plus(4 * at as u32), level, stock))) as u16;
        (self.parts.nearest, self.parts.from_grey) = (nearest, from_grey);
    }

    /// The weights that make the reduced centre grey: `0xfe5c20`.
    pub fn finish(&mut self, question: &Question, stock: &impl Stock) {
        let base = of(stock.weights(question.class(Use::Result, stock), question.column));
        self.flash_share = if question.flash == 0 { 0 } else { by_level(Setting(if question.is_custom() { 0x790c } else if matches!(question.flash, 2 | 3) { 0x7cd0 } else { 0x7908 }), self.level as i16, stock) };
        let [green, red, blue] = base;
        let centre = self.parts.centre;
        let whole = |weight: u16, share: u16, tint: u16| {
            let ratio = divided(divided((u32::from(weight) * u32::from(share)) << 8, u32::from(tint)), u32::from(green)) & 0xffff;
            (u32::from(green) * ratio >> 8) as u16
        };
        let unreduced = [whole(red, self.shares[0], centre.red), whole(blue, self.shares[1], centre.blue)];
        self.kept = question.kept(self.mean, stock);
        let taken = |to: u16, from: u16| {
            let way = u32::from(to.abs_diff(from)).wrapping_mul(u32::from(self.by_from_grey)).wrapping_mul(u32::from(self.by_level)).wrapping_mul(u32::from(FULL).wrapping_sub(self.kept)) >> 21;
            if from > to { from.wrapping_sub(way as u16) } else { from.wrapping_add(way as u16) }
        };
        self.result = [green, taken(unreduced[0], red), taken(unreduced[1], blue)];
        self.unmixed = self.result;
        self.mix = Mix { percent: 0, red: 0, blue: 0, _03: 0, level: 0, share: 0, _07: 0, by_level: 0, _0a: 0, before: 0, with: 0, _14: 0, added: 0, planned: 0, _21: [0; 7] };
        self.mix_flash(question, stock);
        self.base = base;
        self.unreduced = [green, unreduced[0], unreduced[1]];
    }

    fn mix_flash(&mut self, question: &Question, stock: &impl Stock) {
        let (tables, limit) = match question.light() {
            Light::Available if question.flash == 0 => return,
            Light::Second => return,
            Light::SecondOne => ([0x845c, 0x84dd], question.limit),
            Light::SecondTwo => ([0x855e, 0x85df], question.limit),
            Light::Available | Light::Flash => ([0x7d4b, 0x7dcc], stock.word(Setting(0x7cc9)) as i16),
        };
        let percent = if stock.setting(Setting(0x7e79)) == 1 { self.mix_by_amount(question, limit, stock) } else { self.mix_by_level(question, limit, stock) };
        let [highest, lowest] = [0x7ccb, 0x7ccc].map(|setting| stock.setting(Setting(setting)));
        let percent = if percent > u32::from(highest) { highest } else if percent >= u32::from(lowest) { percent as u8 } else { lowest };
        let [red, blue] = tables.map(|first| stock.setting(Setting(first + u32::from(percent))));
        (self.mix.percent, self.mix.red, self.mix.blue) = (percent, red, blue);

        let level = self.level as i16;
        let [near, far] = [0, 1].map(|at| match stock.setting(Setting(question.by_kind([0x7e52, 0x8450, 0x8456]) + at)) { 0 => question.class(Use::Result, stock), number => class(number) }).map(|class| of(stock.weights(class, question.column)));
        self.mix.by_level = by_level(Setting(if question.is_custom() { 0x7e59 } else { question.by_kind([0x7e55, 0x8452, 0x8458]) }), level, stock);
        for (((result, near), far), share) in self.result.iter_mut().zip(near).zip(far).skip(1).zip([red, blue]) {
            let own = mixed(near, far, self.mix.by_level);
            *result = result.wrapping_add(share_of(i32::from(own.wrapping_sub(*result) as i16), u16::from(share)));
        }

        let last = of(stock.weights(GainClass(question.by_kind([2, 0x2a, 0x34])), question.column));
        let share = by_level(Setting(if question.is_custom() { 0x7e62 } else { 0x7e5e }), level, stock);
        for (result, last) in self.result.iter_mut().zip(last) { *result = mixed(*result, last, share); }
    }

    /// The flash's share by the light with it and without: `0xfe5c20` with setting `0x7e79` at 1.
    fn mix_by_amount(&mut self, question: &Question, limit: i16, stock: &impl Stock) -> u32 {
        let measured = stock.setting(Setting(0x7e7a)) != 0;
        let planned = if measured { hundredth(u32::from(question.share) * 0x80) as u8 } else { 0 };
        let share = question.distance_share(measured, stock);
        let toward = |from: u32, to: u32, share: u8| (((0x80 - i64::from(share)).wrapping_mul(i64::from(from))).wrapping_add(i64::from(share) * i64::from(to)) >> 7) as u32;
        let [before_near, with_near, before_far, with_far, before_planned, with_planned] = question.amounts;
        let before = toward(before_far, toward(before_near, before_planned, planned), share);
        let with = toward(with_far, toward(with_near, with_planned, planned), share);
        let level = (stock.word(Setting(0xa59f)) as i16).wrapping_add(question.exposure);
        let added = (i64::from(with) - i64::from(before)).wrapping_mul(i64::from(stock.amount(level.min(limit)))) / 100;
        self.mix.share = share;
        (self.mix.before, self.mix.with, self.mix.added, self.mix.planned) = (before, with, added, planned);
        if before > with { u32::from(stock.setting(Setting(0x7e7b))) } else { (added << 7).checked_div(added.wrapping_add(i64::from(before))).unwrap_or(0) as u32 }
    }

    /// By the levels of flash and ambient light.
    fn mix_by_level(&mut self, question: &Question, limit: i16, stock: &impl Stock) -> u32 {
        let past = if question.exposure > limit { limit.wrapping_sub(question.exposure) } else { 0 };
        let measured = stock.setting(Setting(0x7e7a)) != 0;
        let flash_level = if measured { question.flash_level } else { question.planned };
        let share = question.distance_share(measured, stock);
        let level = ((i32::from(share) * i32::from(flash_level) + (0x80 - i32::from(share)) * i32::from(question.ambient)) / 0x80) as i16;
        let both = past.wrapping_add(level);
        let own = stock.amount(both.wrapping_add(question.correction.wrapping_add(question.flash_correction) as i16));
        let share_above = |amount: u32| { let whole = own.wrapping_add(100).wrapping_sub(amount); if whole as i32 <= 0 { 0 } else { divided(own << 7, whole) } };
        let by_ambient = u32::from(stock.setting(Setting(0x7e6c)));
        (self.mix.level, self.mix.share) = (level as u16, share);
        0x80u32.wrapping_sub(by_ambient).wrapping_mul(share_above(stock.amount(both))).wrapping_add(by_ambient.wrapping_mul(share_above(stock.amount(level)))) >> 7
    }
}

/// The classes of stock's 64 parts by place.
const PLACES: Table = Table(0xf5_6880);

impl Question {
    /// Of three settings the one for this kind of flash.
    fn by_kind(&self, [other, first, second]: [u32; 3]) -> u32 { match self.flash_kind { 1 => first, 2 => second, _ => other } }

    /// `0xfdf674`, `0xfdf708`.
    fn distance_share(&self, measured: bool, scale: &impl Scale) -> u8 {
        scale.setting(Setting(if measured && self.measured != 0 { 0x7e67 } else { match self.choice { 1 => 0x7e69, 2 => 0x7e6a, _ => 0x7e68 } }))
    }

    /// `0xfdf61c`.
    fn by_column(&self, scale: &impl Scale) -> Setting {
        let column = i32::from(self.column);
        Setting(if column < scale.unsigned_tenths(Setting(0x7c82)) { 0x7c70 } else if column < scale.unsigned_tenths(Setting(0x7c83)) { 0x7c76 } else { 0x7c7c })
    }

    /// How much of the base weights stays with flash, the more the brighter the frame is than the ambient level: `0xfe5b40`.
    fn kept(&self, mean: i16, scale: &impl Scale) -> u32 {
        if self.flash == 0 { return 0; }
        let (mean, ambient) = (scale.amount(mean), scale.amount(self.ambient_level));
        let [from, to, low, high] = [0x7912, 0x7913, 0x7914, 0x7915].map(|setting| u32::from(scale.setting(Setting(setting))));
        let share = if ambient == 0 { u32::from(FULL) } else if mean <= ambient { return low } else { divided((mean - ambient) << 7, ambient) };
        if share <= from { low } else if to <= share { high } else { low.wrapping_add(divided(high.wrapping_sub(low).wrapping_mul(share - from), to.wrapping_sub(from))) }
    }

    /// How many of a part's four cells are marked.
    fn marks_of(&self, part: usize, stock: &impl Stock) -> u8 {
        if self.marks == 0 { return 0; }
        (0..4).filter(|cell| stock.mark(self.marks, stock.half(MARKED, 4 * part as u32 + cell)) >> 5 == 5).count() as u8
    }
}

impl Drawing {
    /// `0xfdfbac`.
    fn of(question: &Question, before: &Self, scale: &impl Scale) -> Self {
        let byte = |setting| scale.setting(Setting(setting));
        let word = |setting| scale.word(Setting(setting));
        let (unmarked, oldest) = (u32::from(byte(0x8052)), word(0x805a));
        let asked = question.live == 0 && question.flash == 0 && matches!(question.scene, 0x25 | 0x28) && question.marks_age <= u32::from(oldest);
        Self {
            applies: u32::from(asked && (question.marked == 0 || unmarked == 0)),
            to: Tint { red: u16::from(byte(0x8053)), blue: u16::from(byte(0x8054)) },
            near: word(0x8055).wrapping_mul(5),
            width: word(0x8057).wrapping_mul(5),
            most: byte(0x8059),
            _0d: before._0d,
            unmarked,
            oldest,
            _16: before._16,
        }
    }
}

impl LimitQuestion {
    fn of(request: &Request, before: &Self) -> Self {
        let [first, second] = request._36;
        let [_4c, _4e, _50, _52, _54, _] = request._4c;
        let [exposure, ..] = request.shot;
        Self {
            mode: request.mode, variant: request._08, automatic: request._14, _0a: before._0a, sensitivity: request._24, column: request._84, level: first as i16, bound: second as i16,
            kind: request.flash, metering: request._40, range: request.flash_kind, parts: [_4c, request.column as u16], offset: request.limit, added: _4e, _2c: [_50, _52], own: _54, _32: before._32,
            size: request._58, light: exposure as i16, _3a: before._3a, preset: request.set,
        }
    }

    /// In tenths, 10 without a limit: `0xfe6b3c`.
    fn limit(&self, scale: &impl Scale) -> Limited {
        let applies = (self.kind == 1 || matches!(self.kind, 2 | 3) && matches!(self.range, 1 | 2)) && matches!(self.metering, 1 | 3) && self.level < self.bound
            && self.automatic == 0 && (self.own == 0 || scale.setting(Setting(0x4a20)) == 1);
        if !applies { return Limited { tenths: 10, _1: [0; 3], applies: 0 }; }
        let [first, second] = self.parts;
        let level = first.wrapping_add(second).wrapping_add(self.added).wrapping_add(self.own) as i16;
        let by_size = scale.setting(Setting(match self.size { size @ 1..=5 => 0x825b + size, _ => 0x8263 }));
        let by_blend = blend_ramp(&Keys(scale), self.mode, self.variant, self.column, self.sensitivity, self.preset, level);
        Limited { tenths: self.by_light(scale).min(by_blend).min(by_size), _1: [0; 3], applies: 1 }
    }

    /// `0xfe04c4`.
    fn by_light(&self, scale: &impl Scale) -> u8 {
        let tenths = |setting| scale.tenths(Setting(setting)) as i16;
        let [low, high] = [0x81d4, 0x81d5].map(tenths);
        let from = match self.range { 1 => self.offset.wrapping_add(tenths(0x871c)), 2 => self.offset.wrapping_add(tenths(0x871d)), _ => low };
        let to = if matches!(self.range, 1 | 2) { from.wrapping_add(high.wrapping_sub(low)) } else { high };
        ramp(i32::from(self.light), (i32::from(from), 10), (i32::from(to), i32::from(scale.setting(Setting(0x81d6))))) as u8
    }
}

/// `0xfe6cb0`, tenths of a stop by the limit from 10 on.
const LIMIT_LEVELS: [u8; 41] = [0, 1, 3, 4, 5, 6, 7, 8, 8, 9, 10, 11, 11, 12, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18, 18, 19, 19, 20, 20, 20, 21, 21, 21, 22, 22, 22, 23, 23, 23];

impl State {
    /// `0xfe07ec`.
    pub fn marks_are_ready(&mut self) { self.marks.ready = MARKS_READY; }

    pub fn seen(&self, stock: &impl Stock, marks: u32) -> Seen {
        let ready = self.marks.ready == MARKS_READY;
        Seen { marks: if ready { marks } else { 0 }, age: stock.age(self.marks.tick) }
    }
}

/// `0xfe1a60` up to its diagnostic record.
pub fn balance(request: &Request, state: &mut State, marks: u32, stock: &impl Stock) -> Answer {
    stock.trace(0x401_0000);
    let seen = state.seen(stock, marks);
    let State { weights, class: used, chosen, limit, frame, frame_work, plain, plain_work, other, other_work, question, limited, values, .. } = state;
    *frame = Question::of(request, false, seen, frame, stock);
    frame_work.parts.clear();
    *values = request.values();
    frame_work.measure(frame, stock);
    frame_work.weigh(frame, stock);
    frame_work.reduce(frame, stock);
    frame_work.finish(frame, stock);
    stock.trace(0x401_0100);
    *question = LimitQuestion::of(request, question);
    let found = question.limit(stock);
    (limited.tenths, limited.applies) = (found.tenths, found.applies);
    stock.trace(0x1401_0100);

    let class = stock.class(&request.gains());
    *chosen = match class {
        GainClass(0 | 17 | 24) => frame_work.result,
        GainClass(11 | 12) if request.fixed.iter().all(|weight| *weight != 0) => request.fixed,
        GainClass(11 | 12) => of(stock.weights(GainClass(5), request.column)),
        GainClass(61) => of(stock.custom_weights(request.custom_source, request.column)),
        class => of(stock.weights(class, request.column)),
    };
    (*weights, *used) = (frame_work.result, class.0);
    limited.tenths = limited.tenths.max(10);
    *limit = u16::from(limited.tenths);

    *other = *frame;
    *other_work = *frame_work;
    let (mode, variant) = if other.is_custom() { (other.own_mode, 0) } else { (CUSTOM, CUSTOM_VARIANT) };
    other.mode = mode;
    other.profile = request.profile(mode, variant, stock);
    other_work.weigh(other, stock);
    other_work.reduce(other, stock);
    other_work.finish(other, stock);

    *plain = *frame;
    *plain_work = *frame_work;
    if matches!(plain.profile, 2 | 3) {
        plain.profile = 1;
        plain_work.reduce(plain, stock);
        plain_work.finish(plain, stock);
    }
    let own = [frame_work.result, other_work.result];
    let [weights, other] = if frame.is_custom() { let [frame, other] = own; [other, frame] } else { own };
    let nearest = frame_work.parts.nearest;
    Answer {
        flash: if request.flash == 0 { 0 } else { 0x11 },
        weights, _0a: 0, class: class.0, chosen: *chosen, plain: plain_work.result, other, limit: *limit,
        limit_level: i16::from(LIMIT_LEVELS.get(usize::from((*limit as u8).wrapping_sub(10))).copied().unwrap_or(0)) * 10,
        correction: request.limit,
        nearest: [u32::from(nearest.red), u32::from(nearest.blue)],
    }
}

/// The configuration under the gains' names.
struct Keys<'a, S>(&'a S);

impl<S: Scale> Adjustments for Keys<'_, S> {
    fn byte(&self, key: AdjustmentKey) -> u8 { self.0.setting(Setting(key.0)) }
}
