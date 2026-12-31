//! Message 0x3d00: the brightness of a live frame's 16 by 16 cells and the levels that exposure and focus take from it.
//! Levels are hundredths of a stop.

pub const CELLS: usize = 256;
pub const AREAS: usize = 64;
/// Frames each history has room for.
pub const FRAMES: usize = 12;
/// Selected areas the request block has room for.
pub const SELECTED: usize = 10;

pub type Plane = [i16; CELLS];
/// Brightness, red, green and blue, each for the last frames.
pub type Planes = [[Plane; FRAMES]; 4];
type History = [i16; FRAMES];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    scene: u32,
    mode: u16,
    _6: u16,
    metering_scene: u32,
    start: u32,
    /// 1 for new statistics; otherwise the last frame's levels are repeated.
    fresh: u32,
    program: u32,
    frame_mode: u32,
    base: i16,
    _1e: u16,
    metering: u32,
    correction: i16,
    _26: u16,
    _28: u32,
    _2c: [u16; 2],
    pub feature: u32,
    _34: u16,
    _36: u16,
    _38: [u32; 2],
    width: u32,
    height: u32,
    _48: [u32; 5],
    pub statistics: u32,
    _60: u32,
    pub statistics_bytes: u32,
    _68: u32,
    frames: u8,
    _6d: [u8; 7],
    film: u32,
    _78: u32,
    doubled: u32,
    exposure: i16,
    exposure_limit: i16,
    gains: [i16; 2],
    /// Green, red and blue weights.
    weights: [[u16; 3]; 2],
    own_weights: u32,
    first_weights: u32,
    narrow: u32,
    window: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Levels {
    scene: i16,
    centre: i16,
    whole: i16,
    border: i16,
    spot: i16,
    masked: i16,
    standard: i16,
    metering_scene: i16,
    exposure: i16,
    window: [i16; 2],
}

/// The words stock's `0x3d01` and focus code read.
#[repr(C)]
pub struct State {
    pub request: Request,
    _a8: [u32; 57],
    /// Red, green and blue.
    weights: [u32; 3],
    gains: [u32; 2],
    _1a0: u32,
    highest: i16,
    lowest: i16,
    pub callback: u32,
    _1ac: u32,
    brighter: u16,
    darker: u16,
    _1b4: [u16; 9],
    levels: Levels,
    _1dc: [u16; 2],
    level: i16,
    _1e2: [u16; 2],
    selected: i16,
    _1e8: [u16; 17],
    second_selected: i16,
    _20c: [u32; 40],
    change: i16,
    _2ae: u16,
    _2b0: [u32; 131],
    brightness: u32,
    _4c0: [u32; 42],
    areas: u32,
    selected_areas: u32,
    references: [u32; 4],
    reference_levels: [u32; 4],
    selected_references: [u64; SELECTED],
    colours: [u32; 3],
    slot: u8,
    slots: u8,
    histories: [History; 14],
    _73e: u16,
    selected_slot: u8,
    selected_slots: u8,
    selected_history: History,
    selected_others: [History; 10],
    _84a: [u16; 37],
    previous: u32,
}

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Request>() == 0xa8 && offset_of!(Request, film) == 0x74 && offset_of!(Request, window) == 0xa0);
    assert!(offset_of!(State, weights) == 0x18c && offset_of!(State, highest) == 0x1a4 && offset_of!(State, levels) == 0x1c6);
    assert!(offset_of!(State, level) == 0x1e0 && offset_of!(State, second_selected) == 0x20a && offset_of!(State, change) == 0x2ac);
    assert!(offset_of!(State, brightness) == 0x4bc && offset_of!(State, areas) == 0x568 && offset_of!(State, colours) == 0x5e0);
    assert!(offset_of!(State, histories) == 0x5ee && offset_of!(State, selected_history) == 0x742 && offset_of!(State, previous) == 0x894);
};

/// What the callback receives.
#[repr(C)]
pub struct Answer {
    level: i16,
    /// Scene, centre, whole, border, spot, masked and selected level, less the exposure.
    levels: [i16; 7],
    areas: u32,
    previous: u32,
    brightness: u32,
    colours: [u32; 3],
    _28: u32,
    _2c: [u16; 2],
    gain: i16,
    exposure_limit: i16,
    _34: u16,
    film_level: i16,
    exposure: i16,
    _3a: u16,
    selected: u32,
    _40: u32,
    fresh: u32,
    _48: [u32; 2],
}

const _: () = assert!(size_of::<Answer>() == 0x50);

/// Addresses the state and the answer hold for stock's readers.
pub struct Places { pub planes: [u32; 4], pub areas: u32, pub selected_areas: u32 }

const PLANE_BYTES: u32 = size_of::<Plane>() as u32;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Window { Wide, Narrow }

/// Stock's configuration, tables and arithmetic, and the areas the owner selected.
pub trait Stock {
    fn key(&self, key: u32) -> u8;
    /// The four colour sums of a cell: red, green, blue, green.
    fn sums(&self, cell: usize) -> [u32; 4];
    fn scaled(&self, sum: u64) -> u64;
    fn divide(&self, dividend: u32, divisor: u32) -> u32;
    fn linear(&self, level: i16) -> u32;
    /// `None` for a value of 0.
    fn level(&self, value: u32) -> Option<u16>;
    fn mean(&self, sum: u64, count: u32) -> i16;
    fn white_balance(&self) -> [u16; 3];
    fn feature_gains(&self, feature: u32) -> [u8; 2];
    /// The four colours' reference sums for a cell of this size, and what they and the cells are divided by.
    fn references(&self, width: u32, height: u32, gains: [u32; 2], white: &[u16; 3]) -> ([u32; 4], u8);
    /// The first configuration key of the scene's area weights.
    fn scene_weights(&self, program: u32, scene: u32, mode: u16) -> u32;
    fn weight_class(&self, area: usize) -> u8;
    fn in_centre(&self, area: usize) -> bool;
    fn areas(&self, brightness: &Plane, areas: &mut [i16; AREAS]);
    fn masked(&self, brightness: &Plane) -> i16;
    fn window(&self, window: Window, bounds: &[u32; 2], brightness: &Plane) -> [i16; 2];
    fn film_level(&self, film: u32) -> i16;

    fn selection(&self) -> Option<usize>;
    fn selected_frames(&self) -> u8;
    fn selected_word(&self) -> u32;
    fn selected_reference(&self, area: usize) -> u64;
    /// An area's brightness from its own statistics.
    fn selected_brightness(&self, area: usize) -> u64;
    fn level_above(&self, value: u64, reference: u64) -> i16;
    fn selected_levels(&self, correction: i16) -> [i16; 2];
}

/// Whether the owner's areas are measured, beside being selected.
const MEASURE_SELECTED: u32 = 0x4a07;
const HIGHEST: u32 = 0x6498;
const LOWEST: u32 = 0x6497;
const STANDARD_WEIGHTS: u32 = 0x64bc;
const EXPOSURE_WEIGHTS: u32 = 0x7c62;
/// The four cells around the frame's centre.
const SPOT: [usize; 4] = [119, 120, 135, 136];

#[inline(always)]
fn tenths(key: u8) -> i16 { i16::from(key) * 10 }

fn copy_frame(plane: &mut [Plane; FRAMES], from: usize, to: usize) {
    plane.as_flattened_mut().copy_within(from * CELLS..(from + 1) * CELLS, to * CELLS);
}

impl State {
    /// `count` is the number of measurements since the start, modulo 50, which `0x3d01` reads.
    pub fn measure(&mut self, places: &Places, planes: &mut Planes, areas: &mut [i16; AREAS], selected_areas: &mut [i16; SELECTED], count: &mut u32, divisor: &mut u8, stock: &impl Stock) -> Answer {
        let exposure = self.request.exposure;
        if exposure < self.request.exposure_limit {
            self.request.correction = self.request.correction.wrapping_add(exposure).wrapping_sub(self.request.exposure_limit);
        }
        let starts = self.request.start != 0;
        let (level, correction) = if self.request.fresh == 1 {
            (self.areas, self.selected_areas) = (places.areas, places.selected_areas);
            *divisor = self.prepare(starts, stock);
            if starts { self.restart(planes, stock); *count = 0; } else { *count = if *count >= 49 { 0 } else { *count + 1 }; }
            self.previous = places.planes[0] + u32::from(self.slot) * PLANE_BYTES;
            self.advance();
            let frame = u32::from(self.slot) * PLANE_BYTES;
            self.brightness = places.planes[0] + frame;
            self.colours = [places.planes[1] + frame, places.planes[2] + frame, places.planes[3] + frame];
            self.cells(planes, *divisor, stock);
            self.evaluate(&planes[0][self.slot()], areas, selected_areas, stock);
            (self.level, self.request.correction)
        } else {
            let last = self.slot();
            self.advance();
            let slot = self.slot();
            for ((plane, base), held) in planes.iter_mut().zip(places.planes).zip([self.brightness, self.colours[0], self.colours[1], self.colours[2]]) {
                let from = (held.wrapping_sub(base) / PLANE_BYTES) as usize;
                if from < FRAMES { copy_frame(plane, from, slot); }
            }
            (self.histories[0][last], self.histories[13][last])
        };
        if self.request.start == 1 { self.fill_histories(level, correction); }
        self.count_changes(level.wrapping_sub(correction), stock);
        self.record(level);
        self.answer(exposure, stock)
    }

    fn slot(&self) -> usize { usize::from(self.slot).min(FRAMES - 1) }

    fn advance(&mut self) {
        self.slot = if self.slots <= self.slot.wrapping_add(1) { 0 } else { self.slot + 1 };
    }

    fn gain(&self) -> Option<i16> {
        Some(self.request.gains[0].wrapping_add(self.request.gains[1])).filter(|gain| *gain > 0)
    }

    fn prepare(&mut self, starts: bool, stock: &impl Stock) -> u8 {
        let white = stock.white_balance();
        if starts { self.weights = [white[1], white[0], white[2]].map(u32::from); }
        self.gains = stock.feature_gains(self.request.feature).map(u32::from);
        let (references, divisor) = stock.references(self.request.width, self.request.height, self.gains, &white);
        for ((reference, level), sum) in self.references.iter_mut().zip(&mut self.reference_levels).zip(references) {
            *reference = stock.divide(sum, u32::from(divisor));
            if let Some(found) = stock.level(*reference) { *level = u32::from(found); }
        }
        if !starts {
            let more = if self.request.doubled == 1 { 100 } else { 0 };
            self.highest = i16::from(stock.key(HIGHEST) as i8) * 10 + more;
            self.lowest = i16::from(stock.key(LOWEST) as i8) * 10 + more;
        }
        if let Some(count) = self.measured(stock) {
            for (area, reference) in self.selected_references.iter_mut().enumerate().take(count) { *reference = stock.selected_reference(area); }
        }
        divisor
    }

    /// The number of selected areas, if they are measured.
    fn measured(&self, stock: &impl Stock) -> Option<usize> {
        stock.selection().filter(|_| stock.key(MEASURE_SELECTED) != 0).map(|count| count.min(SELECTED))
    }

    fn restart(&mut self, planes: &mut Planes, stock: &impl Stock) {
        let level = self.request.base.wrapping_add(self.request.correction);
        (self.slot, self.slots) = (0, self.request.frames.min(FRAMES as u8));
        let slots = usize::from(self.slots);
        for plane in planes.iter_mut() { plane.as_flattened_mut()[..slots * CELLS].fill(level); }
        // Stock leaves the unused end of the last history as it was.
        self.histories[..13].fill([0; FRAMES]);
        for history in &mut self.histories { history[..slots].fill(level); }
        (self.selected_slot, self.selected_slots) = (0, stock.selected_frames().min(FRAMES as u8));
        self.selected_history = [0; FRAMES];
        self.selected_others = [[0; FRAMES]; 10];
        self.selected_history[..usize::from(self.selected_slots)].fill(level);
        (self.brighter, self.darker) = (0, 0);
    }

    fn cells(&self, planes: &mut Planes, divisor: u8, stock: &impl Stock) {
        let request = &self.request;
        let gain = self.gain().map(|gain| stock.linear(gain));
        let own = (request.own_weights != 0).then(|| request.weights[usize::from(request.first_weights == 0)]);
        let corrected = |value: u32| {
            let value = if request.doubled == 1 { value << 1 } else { value };
            gain.map_or(value, |gain| (u64::from(value) * u64::from(gain) / 100) as u32)
        };
        let slot = self.slot();
        for cell in 0..CELLS {
            let [red, green, blue, other_green] = stock.sums(cell);
            let colours = [stock.scaled(u64::from(red)) as u32, green.wrapping_add(other_green), stock.scaled(u64::from(blue)) as u32]
                .map(|sum| stock.divide(sum, u32::from(divisor)));
            let weighted = |weights: [u32; 3]| [0, 1, 2].map(|colour| weights[colour].wrapping_mul(colours[colour]) >> 8);
            let balanced = weighted(self.weights);
            let brightness = balanced[0].wrapping_add(balanced[1]).wrapping_mul(3).wrapping_add(balanced[2]);
            let shown = own.map_or(balanced, |own| weighted([own[1], own[0], own[2]].map(u32::from)));
            let values = [brightness, shown[0], shown[1], shown[2]];
            for ((plane, value), reference) in planes.iter_mut().zip(values).zip(self.reference_levels) {
                plane[slot][cell] = self.shown_level(stock.level(corrected(value)), reference);
            }
        }
        if request.start == 1 {
            for plane in planes {
                // As in stock, from the slot on: the frame before it keeps the start level.
                for other in slot + 1..(slot + usize::from(self.slots)).min(FRAMES) { copy_frame(plane, slot, other); }
            }
        }
    }

    fn shown_level(&self, level: Option<u16>, reference: u32) -> i16 {
        let level = level.map_or(-1000, |level| level.wrapping_sub(reference as u16) as i16);
        self.limited(level).wrapping_add(self.request.correction)
    }

    fn limited(&self, level: i16) -> i16 {
        if level < self.lowest { self.lowest } else { level.min(self.highest) }
    }

    fn evaluate(&mut self, brightness: &Plane, areas: &mut [i16; AREAS], selected_areas: &mut [i16; SELECTED], stock: &impl Stock) {
        stock.areas(brightness, areas);
        if let Some(count) = self.measured(stock) {
            let gain = self.gain().map(|gain| stock.linear(gain));
            for (area, (level, reference)) in selected_areas.iter_mut().zip(self.selected_references).enumerate().take(count) {
                let value = stock.selected_brightness(area);
                let value = if self.request.doubled == 1 { value.wrapping_mul(2) } else { value };
                let value = gain.map_or(value, |gain| value.wrapping_mul(u64::from(gain)) / 100);
                *level = self.limited(stock.level_above(value, reference)).wrapping_add(self.request.correction);
            }
        }
        let request = &self.request;
        let keys = [
            request.scene_keys(request.scene, stock), STANDARD_WEIGHTS, request.scene_keys(request.metering_scene, stock), EXPOSURE_WEIGHTS,
        ];
        let (mut sums, mut weights) = ([0u64; 4], [0u32; 4]);
        let (mut centre, mut border) = (0u64, 0u64);
        for (area, level) in areas.iter().enumerate() {
            let value = stock.linear(*level);
            let class = u32::from(stock.weight_class(area));
            for ((sum, total), key) in sums.iter_mut().zip(&mut weights).zip(keys) {
                let weight = u32::from(stock.key(key + class));
                *sum += u64::from(value) * u64::from(weight);
                *total += weight;
            }
            *if stock.in_centre(area) { &mut centre } else { &mut border } += u64::from(value);
        }
        let [scene, standard, metering_scene, exposure] = [0, 1, 2, 3].map(|kind| stock.mean(sums[kind], weights[kind]));
        self.levels = Levels {
            scene, standard, metering_scene, exposure,
            centre: stock.mean(centre, 4),
            border: stock.mean(border, 60),
            whole: stock.mean(centre + border, 64),
            spot: stock.mean(SPOT.iter().map(|cell| u64::from(stock.linear(brightness[*cell]))).sum(), 4),
            masked: stock.masked(brightness),
            window: stock.window(if request.narrow == 0 { Window::Wide } else { Window::Narrow }, &request.window, brightness),
        };
        self.level = if request.metering == 1 { self.levels.spot } else { self.levels.whole };
        self.change = self.level.wrapping_sub(request.correction);
        [self.selected, self.second_selected] = if stock.selection().is_some() { stock.selected_levels(request.correction) } else { [0; 2] };
    }

    fn rows(&self, level: i16, correction: i16) -> [i16; 14] {
        let levels = &self.levels;
        [ level, levels.scene, levels.centre, levels.border, levels.spot, levels.masked, levels.standard, levels.metering_scene
        , levels.exposure, levels.window[0], levels.window[1], levels.whole, self.level, correction ]
    }

    fn fill_histories(&mut self, level: i16, correction: i16) {
        let slots = usize::from(self.slots).min(FRAMES);
        let rows = self.rows(level, correction);
        for (history, value) in self.histories.iter_mut().zip(rows) { history[..slots].fill(value); }
        self.selected_history[..usize::from(self.selected_slots).min(FRAMES)].fill(self.selected);
    }

    fn count_changes(&mut self, change: i16, stock: &impl Stock) {
        let first = self.request.change_keys() + if stock.selection().is_some() { 0x30 } else { 0 };
        let [brighter_frames, brighter, darker_frames, darker] = [0, 1, 2, 3].map(|key| stock.key(first + key));
        let more = if self.request.doubled == 1 { 100 } else { 0 };
        let counted = |count: u16, frames: u8| count.wrapping_add(1).min(u16::from(frames) + 1);
        self.brighter = if change >= tenths(brighter) + more { counted(self.brighter, brighter_frames) } else { 0 };
        self.darker = if change <= more - tenths(darker) { counted(self.darker, darker_frames) } else { 0 };
    }

    fn record(&mut self, level: i16) {
        let slot = self.slot();
        let rows = self.rows(level, self.request.correction);
        for (history, value) in self.histories.iter_mut().zip(rows) { history[slot] = value; }
        self.selected_slot = if self.selected_slots <= self.selected_slot.wrapping_add(1) { 0 } else { self.selected_slot + 1 };
        self.selected_history[usize::from(self.selected_slot).min(FRAMES - 1)] = self.selected;
    }

    fn answer(&self, exposure: i16, stock: &impl Stock) -> Answer {
        let (request, levels) = (&self.request, &self.levels);
        let less = |level: i16| level.wrapping_sub(exposure);
        Answer {
            level: self.level,
            levels: [ less(levels.scene), less(levels.centre), less(levels.whole), less(levels.border), less(levels.spot), less(levels.masked)
                    , if stock.selection().is_some() { less(self.selected) } else { 0 } ],
            areas: self.areas,
            previous: self.previous,
            brightness: self.brightness,
            colours: self.colours,
            _28: request._28,
            _2c: request._2c,
            gain: request.gains[1],
            exposure_limit: request.exposure_limit,
            _34: request._34,
            film_level: stock.film_level(request.film),
            exposure,
            _3a: 0,
            selected: stock.selected_word(),
            _40: 0,
            fresh: request.fresh,
            _48: [0; 2],
        }
    }
}

impl Answer {
    pub fn brightness(&self) -> u32 { self.brightness }
    /// The whole frame's level, less the exposure.
    pub fn whole(&self) -> i16 { self.levels[2] }
}

impl Request {
    pub fn film(&self) -> u32 { self.film }

    /// A new measurement empties the histories and `0x3d01`'s results.
    pub fn starts(&self) -> bool { self.start != 0 && self.fresh == 1 }

    fn scene_keys(&self, scene: u32, stock: &impl Stock) -> u32 { stock.scene_weights(self.program, scene, self.mode) }

    fn change_keys(&self) -> u32 { change_keys(self.program, self.frame_mode) }
}

/// The first of six configuration keys: frames and tenths of a stop for brighter, then for darker, and how far `0x3d01`
/// then follows. `movie` is 1 for a frame mode, otherwise `kind` is a scene.
pub fn change_keys(movie: u32, kind: u32) -> u32 {
    match (movie, kind) {
        (1, 4 | 6 | 22) => 0x643b,
        (1, 15 | 23) => 0x6441,
        (1, 5 | 24) => 0x6447,
        (1, 16 | 25) => 0x644d,
        (1, _) => 0x642f,
        (_, 2 | 17 | 19 | 26 | 27) => 0x6429,
        _ => 0x6423,
    }
}
