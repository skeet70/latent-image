//! Message `0x3c01`: from the levels of a half press's frames to the level a shot is exposed for, with stock's corrections
//! for the scene and its faces.
use crate::{corrections::{self, Areas, ContrastQuestion, Corrections, Exposure, Mask, Program, WEIGHTS}, dynamic::{self, Range}, faces::{self, Face, FACES}, levels::{Grid, Scale, Sum, Table, CELLS}, settings::{ramp, Setting}};

/// The scene's cells, 8 by 8.
pub const SCENE_CELLS: usize = 64;
pub type Scene = [i16; SCENE_CELLS];

/// The request without its callback.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Request {
    /// 0: the scene with corrections, 1: the spot, 2: the mean.
    pub metering: u32,
    pub movie: u32,
    pub program: u32,
    pub _0c: u32,
    pub movie_kind: u32,
    pub _14: [u32; 5],
    pub adjustment: u32,
    pub _2c: u32,
    pub rate: u32,
    pub source: u32,
    pub _38: [u32; 4],
    pub planes: [u32; 4],
    pub exposure: i16,
    pub _5a: u16,
    pub time: i16,
    pub _5e: u16,
    pub own_weights: Setting,
    /// Of what `corrections::nearly_full` finds.
    pub percent: u16,
    pub floor: i16,
    pub window: [u32; 2],
    pub third_look: u32,
    pub has_faces: u32,
    /// The answer goes on from the faces' level.
    pub follows_faces: u32,
    pub faces: u32,
    pub frame: u32,
    pub one_target: u32,
    pub face_levels: [u32; 4],
    pub _98: u32,
    pub wide_window: u32,
    pub _a0: [u32; 2],
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Request>() == 0xa8 && offset_of!(Request, adjustment) == 0x28 && offset_of!(Request, planes) == 0x48 && offset_of!(Request, own_weights) == 0x60);
    assert!(offset_of!(Request, window) == 0x68 && offset_of!(Request, faces) == 0x7c && offset_of!(Request, face_levels) == 0x88 && offset_of!(Request, wide_window) == 0x9c);
};

/// What the callback receives.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Answer {
    _00: [u16; 2],
    exposure: i16,
    /// The scene's level by three sets of weights.
    scenes: [i16; 3],
    centre: i16,
    spot: i16,
    window: i16,
    border: i16,
    around_spot: i16,
    outside: i16,
    mean: i16,
    base: i16,
    corrected: i16,
    again: i16,
    /// The corrected level of programs 0 and 11.
    others: [i16; 2],
    ending: Ending,
    range: Range,
    targets: [i16; 4],
}

/// The part that live view's exposure has too.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Ending {
    source: u32,
    rate: u32,
    limit: i16,
    reference: i16,
    second_limit: i16,
    limited: i16,
    fewest: u16,
    bright: u16,
    step: i16,
    from: i16,
    towards: i16,
    origin: i16,
    otherwise: i16,
    pub level: i16,
    pub scene: i16,
    pub followed: i16,
    pub faces: i16,
    pub percent: i16,
    pub face_levels: [i16; FACES],
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Answer>() == 0x7c && offset_of!(Answer, ending) == 0x24 && offset_of!(Answer, range) == 0x60);
    assert!(offset_of!(Ending, limit) == 8 && offset_of!(Ending, level) == 0x1e && offset_of!(Ending, faces) == 0x24);
};

pub trait Stock: Scale {
    /// Leaves the plane on another exposure for stock's scene recognition.
    fn shift(&self, plane: &Grid, exposure: i16);
    /// Keeps the scene's and the faces' level within what flash and sensitivity can expose, and returns the level: `0xf54570`.
    fn limit(&self, request: &Request, scene: i16, followed: i16) -> Limited;
}

#[derive(Clone, Copy)]
pub struct Limited { pub level: i16, pub limit: i16, pub reference: i16, pub second_limit: i16 }

/// By scene cell the number of its weight, and how far it lies from the centre.
const NUMBERS: Table = Table(0xf5_6880);
const DISTANCES: Table = Table(0xf5_69c0);
/// By the window's place: its first cell, counted from 16, and its width, or its first and last cell where it is wide.
const WINDOW_FIRST: Table = Table(0xf5_6a00);
const WINDOW_SIZE: Table = Table(0xf5_6a08);
const WIDE_WINDOW: Table = Table(0xf5_b210);

/// The means of four cells each: `0xf539ac`.
#[inline(never)]
pub fn scene_of(plane: &Grid, scale: &impl Scale) -> Scene {
    core::array::from_fn(|at| {
        let first = (at & 7) * 2 + (at >> 3) * 32;
        Sum::of([0, 1, 16, 17].map(|cell| plane[(first + cell) % CELLS]), scale).mean(scale)
    })
}

/// The level in the window, and outside it where it is wide: `0xf61e00`, `0xf61fa0`.
#[inline(never)]
pub fn window(place: [u32; 2], wide: bool, plane: &Grid, scale: &impl Scale) -> (i16, i16) {
    let bounds = place.map(|place| {
        if !wide {
            let first = u32::from(scale.byte(WINDOW_FIRST, place)).wrapping_sub(16);
            (first, first.wrapping_add(u32::from(scale.byte(WINDOW_SIZE, place))))
        } else {
            (u32::from(scale.byte(WIDE_WINDOW, 2 * place)), u32::from(scale.byte(WIDE_WINDOW, 2 * place + 1)) + 1)
        }
    });
    let [(left, right), (top, bottom)] = bounds;
    let (mut inside, mut outside) = (Sum::default(), Sum::default());
    for (cell, level) in plane.iter().enumerate() {
        let (column, row) = (cell as u32 & 15, cell as u32 >> 4);
        let part = if (left..right).contains(&column) && (top..bottom).contains(&row) { &mut inside } else { &mut outside };
        part.add(scale.amount(*level), 1);
    }
    (inside.mean(scale), if wide { outside.mean(scale) } else { 0 })
}

/// `0xf639c8`.
pub fn correct(request: &Request, planes: [&Grid; 4], scene: &mut Scene, faces: Option<(&[Face], [u32; 2])>, stock: &impl Stock) -> Answer {
    let [brightness, colours @ ..] = planes;
    *scene = scene_of(brightness, stock);
    let mut answer = Answer { exposure: request.exposure, ..Answer::default() };
    let mut weighted = [Sum::default(); 3];
    let (mut centre, mut border) = (Sum::default(), Sum::default());
    for (cell, level) in scene.iter().enumerate() {
        let amount = stock.amount(*level);
        let number = u32::from(stock.byte(NUMBERS, cell as u32));
        for (sum, weights) in weighted.iter_mut().zip([WEIGHTS, request.own_weights, Setting(0x7c62)]) { sum.add(amount, stock.setting(weights.plus(number))); }
        if stock.byte(DISTANCES, cell as u32) == 0 { centre.add(amount, 1) } else { border.add(amount, 1) }
    }
    // Stock divides by the whole number of cells.
    let whole = Sum { amount: centre.amount + border.amount, weight: SCENE_CELLS as u32 };
    (centre.weight, border.weight) = (4, 60);
    answer.scenes = weighted.map(|sum| sum.mean(stock));
    (answer.centre, answer.border, answer.mean) = (centre.mean(stock), border.mean(stock), whole.mean(stock));
    answer.spot = Sum::of([brightness[119], brightness[120], brightness[135], brightness[136]], stock).mean(stock);
    answer.around_spot = corrections::masked(brightness, Mask::AROUND_SPOT, stock);
    (answer.window, answer.outside) = window(request.window, request.wide_window != 0, brightness, stock);
    stock.shift(brightness, request.exposure);
    match request.metering {
        0 => {
            answer.correct_scene(request, brightness, colours, stock);
            answer.base = answer.scenes[1];
        }
        metering => {
            answer.base = if metering == 1 { answer.spot } else { answer.mean };
            answer.corrected = answer.base;
            answer.others = [answer.base; 2];
        }
    }
    let ending = &mut answer.ending;
    ending.scene = answer.corrected;
    if let Some((faces, frame)) = faces {
        for (level, face) in ending.face_levels.iter_mut().zip(faces) { *level = face.level; }
        ending.followed = answer.corrected;
        if !faces.is_empty() {
            let followed = faces::follow(answer.corrected, faces, frame, brightness, stock);
            (ending.followed, ending.faces, ending.percent) = (followed.level, followed.faces, followed.percent);
        }
    }
    ending.finish(request, Origins { centre: answer.centre, spot: answer.spot, border: answer.border, around_spot: answer.around_spot, mean: answer.mean }, brightness, stock);
    let level = if request.follows_faces == 0 { ending.scene } else { ending.followed };
    answer.range = dynamic::range(level, planes, stock);
    answer.again = answer.corrected;
    answer
}

impl Answer {
    /// `0xf63744`.
    #[inline(never)]
    fn correct_scene(&mut self, request: &Request, brightness: &Grid, colours: [&Grid; 3], stock: &impl Stock) {
        let level = self.mean;
        let mut corrections = Corrections::default();
        corrections::contrast(level, brightness, ContrastQuestion { one_target: request.one_target != 0, live: false, third_look: request.third_look != 0, movie: request.movie != 0 }, &mut corrections, stock);
        self.targets = corrections.targets;
        corrections::colour(corrections.contrast.wrapping_add(level), colours, false, &mut corrections, stock);
        corrections::area(Areas { centre: self.centre, spot: self.spot, border: self.border, around_spot: self.around_spot }, brightness, &mut corrections, stock);
        if stock.setting(Setting(0x6394)) & 4 != 0 {
            let level = level.wrapping_add(corrections.contrast).wrapping_add(corrections.colour).wrapping_add(corrections.area);
            let [red, green, blue] = colours;
            corrections::nearly_full(level, i32::from(request.floor), [brightness, red, green, blue], request.percent, &mut corrections, stock);
        }
        let own = Program { movie: request.movie, number: request.program, movie_kind: request.movie_kind, adjustment: request.adjustment };
        let exposure = Exposure { film: request.exposure, time: request.time };
        let [corrected, others @ ..] = [own, Program { movie: 0, number: 0, ..own }, Program { movie: 0, number: 11, ..own }]
            .map(|program| corrections::corrected(program, level, brightness, exposure, &mut corrections.clone(), stock));
        self.others = others;
        let [first, rest @ ..] = &mut self.targets;
        for target in rest { *target = target.wrapping_sub(*first); }
        self.corrected = corrected.wrapping_sub(*first);
        *first = 0;
    }
}

/// The levels a bright area can stand out from.
#[derive(Clone, Copy)]
pub struct Origins { pub centre: i16, pub spot: i16, pub border: i16, pub around_spot: i16, pub mean: i16 }

impl Ending {
    /// How far the cells above their surroundings raise the level: `0xf620a8`.
    #[inline(never)]
    pub fn finish(&mut self, request: &Request, levels: Origins, brightness: &Grid, stock: &impl Stock) {
        (self.source, self.rate) = (request.source, request.rate / 100);
        let with_faces = request.follows_faces != 0;
        let (origin, mask, threshold) = if with_faces {
            (self.otherwise, self.origin) = (0, 0);
            (self.faces, None, Setting(0x4a00))
        } else {
            let (origin, mask, otherwise) = if stock.setting(Setting(0x6584)) == 1 { (levels.spot, Mask::AROUND_SPOT, levels.around_spot) } else { (levels.centre, Mask::AROUND_CENTRE, levels.border) };
            (self.otherwise, self.origin) = (otherwise, origin);
            (origin, Some(mask), Setting(0x6585))
        };
        self.fewest = u16::from(stock.setting(threshold.plus(1)));
        let (bright, level) = corrections::brighter(brightness, origin, i32::from(stock.setting(threshold)), mask, stock);
        self.bright = bright;
        self.towards = if bright < self.fewest { if with_faces { levels.mean } else { self.otherwise } } else { level };
        let (from, most, first) = if with_faces && stock.setting(Setting(0x657d)) != 0 {
            let limited = stock.limit(request, self.scene, self.followed);
            (self.limit, self.reference, self.second_limit, self.limited) = (limited.limit, limited.reference, limited.second_limit, limited.level);
            (limited.level, Some(limited.limit), Setting(0x4a02))
        } else {
            (self.limit, self.reference, self.second_limit, self.limited) = (0, 0, 0, 0);
            (self.scene, None, Setting(0x6587))
        };
        self.from = from;
        (self.step, self.level) = towards(from, self.towards, most, bright, first, stock);
    }
}

/// The step from `from` that `bright` cells ask for, and the level it leads to, which stays before `to`: `0xf53bbc`.
fn towards(from: i16, to: i16, most: Option<i16>, bright: u16, first: Setting, stock: &impl Stock) -> (i16, i16) {
    let [start, end] = [0, 1].map(|at| i32::from(stock.setting(first.plus(at))));
    let [least, full] = [2, 3].map(|at| stock.tenths(first.plus(at)));
    let bright = i32::from(bright);
    let step = if bright >= end { full } else { ramp(bright, (start, least), (end, full)) } as i16;
    let step = most.map_or(step, |most| step.min(most));
    let level = if to < from { from } else if i32::from(step) < i32::from(to) - i32::from(from) { from.wrapping_add(step) } else { to };
    (step, level)
}
