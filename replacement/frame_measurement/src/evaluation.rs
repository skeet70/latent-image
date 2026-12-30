//! Message 0x3d01: from the last measurements of `0x3d00` to the exposure of the next frame, for live view and for a half
//! press. Levels are hundredths of a stop.

use crate::measurement::{Plane, Planes, CELLS, FRAMES};

type History = [i16; FRAMES];

/// What the half press (`0xf236ac`) or live view (`0xf2e67c`) asks for.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    start: u32,
    _4: [u32; 6],
    frame_time: u32,
    _20: [u32; 6],
    target: u16,
    /// How often the current frame counts beside the held ones.
    current_weight: u16,
    _3c: [u32; 4],
    film: u32,
    _50: u32,
    exposure: i16,
    exposure_limit: i16,
    _58: [u32; 22],
    /// Row of stock's program table.
    program: u32,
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
    _dd: [u8; 7],
}

/// The words `0x3d00` and stock's focus code share with it.
#[repr(C)]
pub struct State {
    _0: [u32; 42],
    pub request: Request,
    _18c: [u32; 8],
    pub callback: u32,
    _1b0: [u16; 11],
    /// Scene, centre, whole, border, spot, masked, standard, metering scene, exposure and both windows.
    levels: [i16; 11],
    found: u32,
    level: i16,
    _1e2: [u16; 65],
    _264: u16,
    _266: [u16; 33],
    second_correction: [u16; 2],
    _2ac: [u16; 2],
    scene_level: i16,
    _2b2: [u16; 5],
    brightness: Plane,
    _4bc: u32,
    pub profile: [u32; 42],
    _568: [u32; 33],
    slot: u8,
    slots: u8,
    level_history: History,
    histories: [History; 12],
    _726: [u16; 185],
    pub adjustment: [u32; 75],
    pub own_adjustment: [u32; 134],
    /// Red, green and blue.
    colours: [Plane; 3],
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Request>() == 0xe4 && offset_of!(Request, film) == 0x4c && offset_of!(Request, exposes) == 0xb8 && offset_of!(Request, pressed) == 0xdc);
    assert!(offset_of!(State, callback) == 0x1ac && offset_of!(State, levels) == 0x1c6 && offset_of!(State, _264) == 0x264);
    assert!(offset_of!(State, second_correction) == 0x2a8 && offset_of!(State, scene_level) == 0x2b0 && offset_of!(State, brightness) == 0x2bc);
    assert!(offset_of!(State, profile) == 0x4c0 && offset_of!(State, slot) == 0x5ec && offset_of!(State, adjustment) == 0x898);
    assert!(offset_of!(State, own_adjustment) == 0x9c4 && offset_of!(State, colours) == 0xbdc);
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
}
const _: () = assert!(core::mem::offset_of!(Records, _7a) == 0x7a);

/// The program's limits of the exposure time, and whether they moved.
#[repr(C)]
pub struct Limits { moved: u32, bounds: [u32; 2] }

pub trait Stock {
    fn divide_signed(&self, dividend: i32, divisor: i32) -> i32;
    fn film_level(&self, film: u32) -> i16;
    fn limits(&self, program: u32, frame_time: u32) -> [u32; 2];
}

impl Request {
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
        self.second_correction = [0; 2];
        if self.request.start == 1 {
            (self.found, self._264) = (0, 0);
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

    /// How far the adjustment's own starting level lies from the scene's; 0 without an adjustment.
    pub fn adjustment_shift(&self, stock: &impl Stock) -> i16 {
        if !self.request.is_adjusted() { return 0; }
        let level = (self.adjustment[ADJUSTMENT_LEVEL / 2] >> (16 * (ADJUSTMENT_LEVEL % 2))) as i16;
        level.wrapping_sub(stock.film_level(self.request.film)).wrapping_sub(self.request.exposure)
    }
}
