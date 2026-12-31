use crate::{balance::{self, Parts, Question, Seen, State, Tint, Work}, colour::{self, Weights}, correction::{self, Limited}, corrections::{self, Areas, Bends, ContrastQuestion, Corrections, Mask, Program}, dynamic, evaluation, faces::{self, Face, FACES}, levels::{Grid, Scale, Sum, Table}, light, settings::{Setting, Settings}, white_balance};
use core::{mem::transmute, ptr::read_volatile};
use xm1_saclac_imaging::capture::{gains::{blend_class, gain_class, GainClass, GainRequest, GainSources, Gains}, ports::Adjustments, AdjustmentKey};

/// The payload in the calculation task's receive buffer: the callback, then the request.
const PAYLOAD: u32 = 0x16c_2380;

extern "C" {
    fn xm1_stock_gains(feature: u32, red: *mut u8, blue: *mut u8);
    fn xm1_stock_white_balance(kind: u32, variant: u32, weights: *mut [u16; 4]);
    fn xm1_stock_cell_size(pixels: u32) -> u32;
    fn xm1_stock_scaled(sum: u64) -> u64;
    fn xm1_stock_divide(dividend: u32, divisor: u32) -> u32;
    fn xm1_stock_level(value: u32, reference: u32) -> i32;
    fn xm1_stock_long_level(value: u64, reference: u64) -> i32;
    fn xm1_stock_setting(setting: Setting) -> u8;
    fn xm1_stock_settings_from(first: Setting) -> Table;
    fn xm1_stock_setting_word(setting: Setting) -> u16;
    fn xm1_stock_tone_curve(number: u32, curve: *mut u32);
    fn xm1_stock_profile_level(profile: u32) -> i32;
    fn xm1_stock_sensitivity_class(sensitivity: i32, second: i32) -> u32;
    fn xm1_stock_trace(word: u32);
    fn xm1_stock_amount(level: i32) -> u32;
    fn xm1_stock_mean_level(amount: u64, offset: i32) -> i32;
    fn xm1_stock_short_mean_level(amount: u32, offset: i32) -> i32;
    fn xm1_stock_shift(plane: *const Grid, exposure: i32);
    fn xm1_stock_custom_white_balance(source: u32, variant: u32, weights: *mut [u16; 4]);
    fn xm1_stock_reference(amount: u32, reference: *mut i16) -> i32;
    fn xm1_stock_rate_class(rate: i32) -> u32;
    fn xm1_stock_forced_class(setting: u32) -> u32;
    fn xm1_stock_exposure_level(exposure: u32) -> i32;
    fn xm1_stock_sensitivity_level(sensitivity: u32, exposure: u32) -> i32;
    fn xm1_stock_pixels_level(pixels: u32) -> i32;
    fn xm1_stock_age(tick: u32) -> u32;
    fn xm1_stock_limit(question: *const LimitQuestion, scene: i32, followed: i32, limit: *mut i16, reference: *mut i16, second_limit: *mut i16, record: u32) -> i32;
}

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }

/// Memory the calculation task alone writes while it runs.
///
/// # Safety
/// `address` holds a `T`, and nothing else borrows it.
unsafe fn owned<T>(address: u32) -> &'static mut T { unsafe { &mut *(address as *mut T) } }

/// Where the levels go: brightness, red, green and blue.
#[derive(Clone, Copy)]
#[repr(C)]
struct Places { cells: [u32; 4], cell_classes: u32, _14: u32, faces: [u32; 4], face_classes: u32 }

struct Frame<'a>(&'a evaluation::Request);

/// The four planes' sums of a cell.
unsafe fn cell(statistics: u32, cell: usize) -> [u32; 4] { [0, 0x400, 0x800, 0xc00].map(|plane| unsafe { load(statistics + plane + 4 * cell as u32) }) }

fn weights(variant: i32) -> Weights {
    let mut weights = [0; 4];
    unsafe { xm1_stock_white_balance(5, variant as u32, &mut weights) };
    let [green, red, blue, _] = weights;
    Weights { green, red, blue }
}

impl colour::Stock for Frame<'_> {
    fn gains(&self, feature: u32) -> [u8; 2] {
        let mut gains = [0; 2];
        let [red, blue] = &mut gains;
        unsafe { xm1_stock_gains(feature, red, blue) };
        gains
    }
    fn white_balance(&self) -> Weights { weights(0) }
    fn cell_size(&self, pixels: u32) -> u32 { unsafe { xm1_stock_cell_size(pixels) } }
    #[inline(always)]
    fn scaled(&self, sum: u64) -> u64 { unsafe { xm1_stock_scaled(sum) } }
    fn divide(&self, dividend: u32, divisor: u32) -> u32 { unsafe { xm1_stock_divide(dividend, divisor) } }
    #[inline(always)]
    fn level(&self, value: u32, reference: u32) -> i32 { unsafe { xm1_stock_level(value, reference) } }
    #[inline(always)]
    fn long_level(&self, value: u64, reference: u64) -> i32 { unsafe { xm1_stock_long_level(value, reference) } }
}

impl evaluation::Stock for Frame<'_> {
    #[inline(always)]
    fn cell(&self, at: usize) -> [u32; 4] { unsafe { cell(self.0.statistics, at) } }
    fn face_size(&self, face: usize) -> [u32; 2] { [0, 4].map(|side| unsafe { load(self.0.face_sizes + 8 * face as u32 + side) }) }
    fn face(&self, face: usize) -> [u64; 4] {
        [0, 8, 16, 24].map(|sum| {
            let at = self.0.face_sums + 32 * face as u32 + sum;
            unsafe { u64::from(load(at)) | u64::from(load(at + 4)) << 32 }
        })
    }
}

/// Stock's handler `0xf496b0`.
#[no_mangle]
pub extern "C" fn xm1_exposure_evaluation_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { *((PAYLOAD + 4) as *const evaluation::Request) };
    let places = unsafe { *((PAYLOAD + 0x68) as *const Places) };
    let mut cells = evaluation::Map { levels: places.cells.map(|at| unsafe { owned(at) }), classes: unsafe { owned(places.cell_classes) } };
    let mut faces = evaluation::Map { levels: places.faces.map(|at| unsafe { owned(at) }), classes: unsafe { owned(places.face_classes) } };
    let answer = evaluation::evaluate(&request, &mut cells, &mut faces, &Frame(&request));
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const evaluation::Answer)>(callback as usize)(&answer) }; }
}

struct Reading<'a>(&'a light::Request);

impl Settings for Reading<'_> {
    fn setting(&self, setting: Setting) -> u8 { unsafe { xm1_stock_setting(setting) } }
}

impl light::Stock for Reading<'_> {
    #[inline(always)]
    fn cell(&self, at: usize) -> [u32; 4] { unsafe { cell(self.0.statistics, at) } }
    fn white_balance(&self, variant: i16) -> Weights { weights(i32::from(variant)) }
    fn tone_curve(&self, number: u8) -> light::ToneCurve {
        let mut curve = 0;
        unsafe { xm1_stock_tone_curve(u32::from(number), &mut curve) };
        light::ToneCurve(curve)
    }
    #[inline(always)]
    fn tone(&self, curve: light::ToneCurve, value: light::Sample) -> u8 { unsafe { read_volatile((curve.0 + value.index()) as *const u8) } }
    fn profile_level(&self) -> i32 { unsafe { xm1_stock_profile_level(3) } }
    fn sensitivity_class(&self, sensitivity: i16) -> u32 { unsafe { xm1_stock_sensitivity_class(i32::from(sensitivity), 0) } }
}

/// Stock's handler `0xf49614`.
#[no_mangle]
pub extern "C" fn xm1_exposure_light_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { &*((PAYLOAD + 4) as *const light::Request) };
    unsafe { xm1_stock_trace(0x401_0400) };
    let answer = light::read(request, &Reading(request));
    unsafe { xm1_stock_trace(0x1401_0400) };
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const light::Answer)>(callback as usize)(&answer) }; }
}

struct Measured<'a>(&'a white_balance::Request);

impl Settings for Measured<'_> {
    fn setting(&self, setting: Setting) -> u8 { unsafe { xm1_stock_setting(setting) } }
    fn word(&self, setting: Setting) -> u16 { unsafe { xm1_stock_setting_word(setting) } }
}

impl white_balance::Stock for Measured<'_> {
    fn amount(&self, plane: white_balance::Plane, cell: u32) -> u32 { unsafe { load(self.0.statistics + 0x400 * plane.0 + 4 * cell) } }
    fn white_balance(&self, variant: i16) -> Weights { weights(i32::from(variant)) }
}

/// Stock's handler `0xf49728`.
#[no_mangle]
pub extern "C" fn xm1_white_balance_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { &*((PAYLOAD + 4) as *const white_balance::Request) };
    unsafe { xm1_stock_trace(0x401_0300) };
    let answer = white_balance::measure(request, &Measured(request));
    unsafe { xm1_stock_trace(0x1401_0300) };
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const white_balance::Answer)>(callback as usize)(&answer) }; }
}

/// What stock's scale leaves out of an amount's level.
const OFFSET: i32 = 0x298;

pub struct Levels;

impl Settings for Levels {
    fn setting(&self, setting: Setting) -> u8 { unsafe { xm1_stock_setting(setting) } }
}

impl Scale for Levels {
    fn amount(&self, level: i16) -> u32 { unsafe { xm1_stock_amount(i32::from(level)) } }
    fn level(&self, amount: u64) -> i16 { unsafe { xm1_stock_mean_level(amount, OFFSET) as i16 } }
    fn short_level(&self, amount: u32) -> i16 { unsafe { xm1_stock_short_mean_level(amount, OFFSET) as i16 } }
    fn between(&self, value: u32, reference: u32) -> i16 { unsafe { xm1_stock_level(value, reference) as i16 } }
    #[inline(always)]
    fn byte(&self, table: Table, index: u32) -> u8 { unsafe { read_volatile((table.0 + index) as *const u8) } }
    #[inline(always)]
    fn half(&self, table: Table, index: u32) -> u16 { unsafe { read_volatile((table.0 + 2 * index) as *const u16) } }
    fn standard_film(&self) -> i16 { unsafe { xm1_stock_profile_level(3) as i16 } }
    fn settings_from(&self, first: Setting) -> Table { unsafe { xm1_stock_settings_from(first) } }
}

#[repr(C)]
struct LimitQuestion { program: u32, _04: u16, _06: u16, _08: [u32; 5], rate: u32, source: u32, _24: u32, exposure: i16, _2a: u8, _2b: u8, _2c: u32, _30: u16, _32: u16, _34: u32 }

const _: () = assert!(size_of::<LimitQuestion>() == 0x38 && core::mem::offset_of!(LimitQuestion, rate) == 0x1c && core::mem::offset_of!(LimitQuestion, exposure) == 0x28);

impl correction::Stock for Levels {
    fn shift(&self, plane: &Grid, exposure: i16) { unsafe { xm1_stock_shift(plane, i32::from(exposure)) } }
    fn limit(&self, request: &correction::Request, scene: i16, followed: i16) -> Limited {
        let [_14, _18, _1c, _20, _24] = request._14;
        let [_38, _, _, _44] = request._38;
        let [_a0, _a4] = request._a0;
        let question = LimitQuestion {
            program: request.program, _04: request._0c as u16, _06: 0, _08: [_14, _18, _20, _24, request._2c], rate: request.rate, source: request.source, _24: _38,
            exposure: request.exposure, _2a: _44 as u8, _2b: 0, _2c: _a0, _30: _a4 as u16, _32: 0, _34: _1c,
        };
        let mut limited = Limited { level: 0, limit: 0, reference: 0, second_limit: 0 };
        limited.level = unsafe { xm1_stock_limit(&question, i32::from(scene), i32::from(followed), &mut limited.limit, &mut limited.reference, &mut limited.second_limit, 0) as i16 };
        limited
    }
}

/// A plane stock names by its address.
unsafe fn plane(address: u32) -> &'static Grid { unsafe { &*(address as *const Grid) } }

/// Stock's record of a face; its size lies in its third and fourth word.
const FACE_BYTES: u32 = 0x68;

unsafe fn frame(record: u32) -> [u32; 2] { [0x10, 0x14].map(|side| unsafe { load(record + side) }) }

/// The faces of stock's list, at most ten.
unsafe fn listed(list: u32, levels: u32, held: &mut [Face; FACES]) -> &mut [Face] {
    let count = unsafe { load(list) } as usize & 0xff;
    let (faces, _) = held.split_at_mut(count.min(FACES));
    for (at, face) in (0..).zip(faces.iter_mut()) {
        face.size = [0xc, 0x10].map(|side| unsafe { load(list + FACE_BYTES * at + side) });
        face.level = unsafe { read_volatile((levels + 2 * at) as *const i16) };
    }
    faces
}

/// Stock's handler `0xf4968c`.
#[no_mangle]
pub extern "C" fn xm1_exposure_correction_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { *((PAYLOAD + 4) as *const correction::Request) };
    let scene = unsafe { owned(load(PAYLOAD + 0xac)) };
    let [levels, ..] = request.face_levels;
    let mut held = [Face::default(); FACES];
    let found = (request.has_faces != 0).then(|| unsafe { (&*listed(request.faces, levels, &mut held), frame(request.frame)) });
    let answer = correction::correct(&request, request.planes.map(|at| unsafe { plane(at) }), scene, found, &Levels);
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const correction::Answer)>(callback as usize)(&answer) }; }
}

/// `0xf557f0`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_contrast(level: i32, plane: &Grid, one_target: u32, live: u32, third_look: u32, movie: u32, corrections: &mut Corrections) {
    corrections::contrast(level as i16, plane, ContrastQuestion { one_target: one_target != 0, live: live != 0, third_look: third_look != 0, movie: movie != 0 }, corrections, &Levels);
}

/// `0xf55aec`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_colour(level: i32, red: &Grid, green: &Grid, blue: &Grid, live: u32, _: u32, corrections: &mut Corrections) {
    corrections::colour(level as i16, [red, green, blue], live != 0, corrections, &Levels);
}

/// `0xf55e98`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_area(_: i32, centre: i32, spot: i32, border: i32, around_spot: i32, plane: &Grid, corrections: &mut Corrections) {
    corrections::area(Areas { centre: centre as i16, spot: spot as i16, border: border as i16, around_spot: around_spot as i16 }, plane, corrections, &Levels);
}

/// `0xf54f0c`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_nearly_full(level: i32, floor: i32, _: i32, _: i32, _: i32, brightness: &Grid, red: &Grid, green: &Grid, blue: &Grid, _: u32, percent: u32, _: u32, _: i32, corrections: &mut Corrections) {
    corrections::nearly_full(level as i16, floor, [brightness, red, green, blue], percent as u16, corrections, &Levels);
}

/// `0xf5553c`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_bright(level: i32, plane: &Grid, _: u32, corrections: &mut Corrections) { corrections::bright(level as i16, plane, corrections, &Levels); }

/// `0xf560a0`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_program(level: i32, bends: &Bends, film: i32, time: i32, corrections: &mut Corrections) {
    corrections.program = corrections::by_program(level as i16, bends, film as i16, time as i16, &Levels);
}

/// `0xf561e0`, whose five arguments are the record's first fields.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_bound(_: i32, _: i32, _: i32, _: i32, _: i32, corrections: &mut Corrections) { corrections::bound(corrections, &Levels); }

/// `0xf54c2c`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_range(level: i32, brightness: &Grid, red: &Grid, green: &Grid, blue: &Grid, _: u32, range: &mut dynamic::Range, _: u32) {
    range.update(dynamic::range(level as i16, [brightness, red, green, blue], &Levels));
}

/// `0xf549d8`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_highest(level: i32, brightness: &Grid, red: &Grid, green: &Grid, blue: &Grid, range: &mut dynamic::Range, _: u32) {
    range.highest = dynamic::by_highest(level as i16, [brightness, red, green, blue], &Levels);
}

/// The answer that `0xf620a8` completes.
#[repr(C)]
pub struct Completed { _00: [u32; 3], centre: i16, spot: i16, window: i16, border: i16, around_spot: i16, outside: i16, mean: i16, _1a: [i16; 5], ending: correction::Ending }

/// `0xf620a8`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_finish(request: &correction::Request, _: u32, answer: &mut Completed) {
    let Completed { centre, spot, border, around_spot, mean, ending, .. } = answer;
    let [brightness, ..] = request.planes;
    ending.finish(request, correction::Origins { centre: *centre, spot: *spot, border: *border, around_spot: *around_spot, mean: *mean }, unsafe { plane(brightness) }, &Levels);
}

/// `0xf54910` of live view, whose faces already have a level.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_draw(level: i32, plane: &Grid, own: i32, share: u32, _: u32, own_out: Option<&mut i16>, percent: &mut i16, by_distance: &mut i16, by_share: &mut i16, by_highlights: &mut i16, distance: &mut i16, highlights: &mut u32, _: u32) -> i32 {
    let (level, own) = (level as i16, own as i16);
    let drawn = faces::draw(level, own, share as u16, plane, &Levels);
    if let Some(out) = own_out { *out = own; }
    (*percent, *by_distance, *by_share, *by_highlights, *distance, *highlights) = (drawn.percent, drawn.by_distance, drawn.by_share, drawn.by_highlights, level.wrapping_sub(own), drawn.highlights);
    i32::from(drawn.level)
}

/// `0xf5ee68`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_bends(movie: u32, number: u32, movie_kind: u32, adjustment: u32, bends: &mut Bends) { *bends = Program { movie, number, movie_kind, adjustment }.bends(&Levels); }

/// `0xf5ed38`, also of live view: whether the program has a second row.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_second_bends(movie: u32, number: u32, _: u32, bends: &mut Bends) -> u32 {
    match (Program { movie, number, movie_kind: 0, adjustment: 0 }).second_bends(&Levels) {
        Some(second) => { *bends = second; 1 }
        None => 0,
    }
}

/// `0xf53850`.
#[no_mangle]
pub extern "C" fn xm1_correction_mean(amount: u64, weight: u64) -> i32 { i32::from(Sum { amount, weight: weight as u32 }.mean(&Levels)) }

/// `0xf539ac`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_scene(plane: Option<&Grid>, scene: Option<&mut correction::Scene>) {
    if let (Some(plane), Some(scene)) = (plane, scene) { *scene = correction::scene_of(plane, &Levels); }
}

/// `0xf53a50`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_masked(plane: &Grid, mask: Mask) -> i32 { i32::from(corrections::masked(plane, mask, &Levels)) }

/// `0xf61e00`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_window(place: &[u32; 2], plane: &Grid, inside: &mut i16, outside: &mut i16) { (*inside, *outside) = correction::window(*place, false, plane, &Levels); }

/// `0xf61fa0`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_wide_window(place: &[u32; 2], plane: &Grid, inside: &mut i16, outside: &mut i16) { (*inside, *outside) = correction::window(*place, true, plane, &Levels); }

/// `0xf53d90`.
#[no_mangle]
pub unsafe extern "C" fn xm1_correction_together(list: u32, record: u32, levels: u32, level: i32, own: &mut i16, share: &mut u16, _: u32) {
    let mut held = [Face::default(); FACES];
    let first = unsafe { read_volatile(levels as *const i16) };
    (*own, *share) = faces::together(level as i16, first, unsafe { listed(list, levels, &mut held) }, unsafe { frame(record) }, &Levels);
}

impl Adjustments for Levels {
    fn byte(&self, key: AdjustmentKey) -> u8 { self.setting(Setting(key.0)) }
}

fn triple(class: GainClass, column: i16) -> Weights {
    let mut weights = [0; 4];
    unsafe { xm1_stock_white_balance(class.0, i32::from(column) as u32, &mut weights) };
    let [green, red, blue, _] = weights;
    Weights { green, red, blue }
}

fn custom_triple(source: u32, column: i16) -> Weights {
    let mut weights = [0; 4];
    unsafe { xm1_stock_custom_white_balance(source, i32::from(column) as u32, &mut weights) };
    let [green, red, blue, _] = weights;
    Weights { green, red, blue }
}

impl GainSources for Levels {
    fn class_gains(&mut self, class: GainClass, column: i16) -> Gains { let Weights { green, red, blue } = triple(class, column); [green, red, blue] }
    fn custom_gains(&mut self, source: u32, column: i16) -> Gains { let Weights { green, red, blue } = custom_triple(source, column); [green, red, blue] }
    fn forced_class(&mut self, setting: u8) -> GainClass { GainClass(unsafe { xm1_stock_forced_class(u32::from(setting)) }) }
    fn temperature_offset(&mut self) -> u16 { self.standard_film() as u16 }
}

impl balance::Stock for Levels {
    #[inline(always)]
    fn cell(&self, statistics: u32, at: u8) -> [u32; 4] { unsafe { cell(statistics, usize::from(at)) } }
    fn mark(&self, marks: u32, at: u16) -> u8 { unsafe { read_volatile((marks + u32::from(at)) as *const u8) } }
    fn age(&self, tick: u32) -> u32 { unsafe { xm1_stock_age(tick) } }
    fn weights(&self, class: GainClass, column: i16) -> Weights { triple(class, column) }
    fn custom_weights(&self, source: u32, column: i16) -> Weights { custom_triple(source, column) }
    fn class(&self, request: &GainRequest) -> GainClass { gain_class(&mut Levels, request) }
    fn reference(&self, amount: u32) -> u16 {
        let mut reference = 0;
        unsafe { xm1_stock_reference(amount, &mut reference) };
        reference as u16
    }
    fn relative(&self, amount: u64, reference: u16) -> i16 { unsafe { xm1_stock_mean_level(amount, i32::from(reference)) as i16 } }
    fn rate_class(&self, rate: i16) -> u32 { unsafe { xm1_stock_rate_class(i32::from(rate)) } }
    fn exposure_level(&self, exposure: u32) -> i32 { unsafe { xm1_stock_exposure_level(exposure) } }
    fn sensitivity_level(&self, sensitivity: u32, exposure: u32) -> i32 { unsafe { xm1_stock_sensitivity_level(sensitivity, exposure) } }
    fn pixels_level(&self, pixels: u32) -> i32 { unsafe { xm1_stock_pixels_level(pixels) } }
    fn trace(&self, word: u32) { unsafe { xm1_stock_trace(word) } }
}

const BALANCE_STATE: u32 = 0x16e_cac0;
/// Its marks.
const MARKS: u32 = BALANCE_STATE + 0x2c14;

/// Stock's handler `0xf496d4`.
#[no_mangle]
pub extern "C" fn xm1_shot_balance_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { &*((PAYLOAD + 4) as *const balance::Request) };
    let answer = balance::balance(request, unsafe { owned(BALANCE_STATE) }, MARKS, &Levels);
    unsafe { xm1_stock_trace(0x1401_0000) };
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const balance::Answer)>(callback as usize)(&answer) }; }
}

/// `0xfe085c`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_question(request: &balance::Request, question: &mut Question, live: u32) {
    let seen = if live == 0 { unsafe { owned::<State>(BALANCE_STATE) }.seen(&Levels, MARKS) } else { Seen::LIVE };
    *question = Question::of(request, live == 1, seen, question, &Levels);
}

/// `0xfe4304`, also of live view, like the steps after it.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_clear(parts: &mut Parts) { parts.clear(); }

/// `0xfe4340`. Every caller names all parts, the first and the last.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_measure(question: &Question, work: &mut Work, _: u32, _: u32) { work.measure(question, &Levels); }

/// `0xfe4988`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_classify(question: &Question, parts: &mut Parts, _: u32, _: u32) { parts.classify(question, &Levels); }

/// `0xfe4bd4`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_places(question: &Question, parts: &mut Parts, _: u32, _: u32) { parts.weigh_places(question, &Levels); }

/// `0xfe4ea4`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_move(question: &Question, work: &mut Work, _: u32, _: u32) { work.move_to_curve(question, &Levels); }

/// `0xfe65b0`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_draw(question: &Question, work: &mut Work, _: u32, _: u32) { work.draw_to_curve(question, &Levels); }

/// `0xfe52c0`, whose place for the answer lies among the parts.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_first(parts: *mut Parts, centre: *mut Tint) { unsafe { let found = (*parts).first_centre(); *centre = found; } }

/// `0xfe53d0`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_distances(parts: &mut Parts, _: u32, _: u32, mode: u32) { parts.weigh_distances(mode, &Levels); }

/// `0xfe54cc`, like `0xfe52c0`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_second(parts: *mut Parts, centre: *mut Tint) { unsafe { let found = (*parts).second_centre(); *centre = found; } }

/// `0xfe5648`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_reduce(question: &Question, work: &mut Work) { work.reduce(question, &Levels); }

/// `0xfe5c20`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_finish(question: &Question, work: &mut Work) { work.finish(question, &Levels); }

/// `0xfe0ccc`, also of `0xfe170c`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_class(mode: u32, variant: u32, bank: u32, preset: u32, level: i32, variant_set: u32, variant_subset: u32) -> u32 {
    gain_class(&mut Levels, &GainRequest { mode, variant, bank, preset, level: level as i16, variant_set, variant_subset, ..GainRequest::default() }).0
}

/// `0xfe0020`, also of `0xfe044c` and `0x7748a4`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_blend_class(mode: u32, variant: u32, sensitivity: u32, preset: u32) -> u32 { blend_class(mode, variant, sensitivity, preset) }

/// `0xfe07ec`, also of `0xfe3d08`.
#[no_mangle]
pub unsafe extern "C" fn xm1_balance_marks_ready() { unsafe { owned::<State>(BALANCE_STATE) }.marks_are_ready(); }
