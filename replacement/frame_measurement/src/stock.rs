use crate::{balance, evaluation, measurement};
use core::{mem::transmute, ptr::{read_volatile, write_volatile}};

const CONFIGURATION: u32 = 0x96_ca50;

/// The request of `0x3d00` and its callback in core 1's receive buffer.
const MEASUREMENT_REQUEST: u32 = 0x146_00fc;
const MEASUREMENT_CALLBACK: u32 = 0x146_01a4;
const MEASUREMENT_STATE: u32 = 0x146_0558;
const MEASUREMENT_ANSWER: u32 = 0x16d_4200;
/// `0x3d01`'s results.
const EVALUATION: u32 = 0x16d_47a0;
/// The owner's areas, which core 0 writes: a word that is not 0 with any, their number, shapes and statistics.
const SELECTION: u32 = 0x16d_4280;
const SELECTION_SHAPES: u32 = SELECTION + 0x430;
const SELECTION_FRAMES: u32 = SELECTION + 0x458;
const SELECTION_SIZES: u32 = SELECTION + 0x45c;
const SELECTION_STATISTICS: u32 = SELECTION + 0x4ac;
const DIVISOR: u32 = 0x10e_3850;
const COUNT: u32 = 0x10e_3854;
const AREAS: u32 = 0x5ffc_0140;
const PLANES: u32 = 0x5ffc_0340;
const SELECTED_AREAS: u32 = 0x5ffc_6340;
/// By area: its weight class, and 0 for the four in the centre. By cell: the masked ones.
const WEIGHT_CLASSES: u32 = 0xf5_6880;
const CENTRE: u32 = 0xf5_69c0;
const MASK: u32 = 0xf5_68c0;
/// Words of the exposure module that take the latest brightness plane and level.
const LATEST_PLANE: u32 = 0x4171_7768;
const LATEST_LEVEL: u32 = 0x4171_776c;


extern "C" {
    fn xm1_stock_clean(address: u32, bytes: u32);
    fn xm1_stock_divide(dividend: u32, divisor: u32) -> u32;
    fn xm1_stock_scaled(sum: u64) -> u64;
    fn xm1_stock_invalidate(address: u32, bytes: u32);
    fn xm1_stock_cell_size(cells: u32) -> u32;
    fn xm1_stock_references(first: *mut u32, second: *mut u32, third: *mut u32, fourth: *mut u32, size: u32, scale: u32);
    fn xm1_stock_feature_gains(feature: u32, first: *mut u8, second: *mut u8);
    fn xm1_stock_white_balance(kind: u32, variant: u32, weights: *mut [u16; 8]);
    fn xm1_stock_divisor(height: u32, width: u32, first: u32, second: u32, unused: *const [u32; 4], weights: *const u16) -> u32;
    fn xm1_stock_level(value: u32, level: *mut u16) -> u32;
    fn xm1_stock_level_above(value: u64, reference: u64) -> i32;
    fn xm1_stock_linear(level: i32) -> u32;
    fn xm1_stock_mean(sum: u64, count: u64) -> i32;
    fn xm1_stock_scene_weights(program: u32, scene: u32, mode: u32) -> u32;
    fn xm1_stock_areas(brightness: *const measurement::Plane, areas: *mut i16);
    fn xm1_stock_masked(brightness: *const measurement::Plane, mask: u32) -> i32;
    fn xm1_stock_window_wide(bounds: *const [u32; 2], brightness: *const measurement::Plane, first: *mut i16, second: *mut i16);
    fn xm1_stock_window_narrow(bounds: *const [u32; 2], brightness: *const measurement::Plane, first: *mut i16, second: *mut i16);
    fn xm1_stock_film_level(film: u32) -> i32;
    fn xm1_stock_brightness(red: u64, green: u64, blue: u64, unused: u32, weights: *const u16) -> u64;
    fn xm1_stock_selected_levels(selection: u32, shapes: u32, areas: u32, correction: i32, first: *mut i16, second: *mut i16, unused: u32);
    fn xm1_stock_slots_prepare(settings: *const balance::Settings, slots: u32, one: u32);
    fn xm1_stock_slots_clear(envelopes: u32);
    fn xm1_stock_slots_fill(slots: u32, levels: u32, first: u32, last: u32);
    fn xm1_stock_slots_classify(slots: u32, envelopes: u32, first: u32, last: u32, light: u32, zero: u32);
    fn xm1_stock_slots_reclassify(slots: u32, envelopes: u32, first: u32, last: u32, light: u32, zero: u32);
    fn xm1_stock_slots_move(slots: u32, levels: u32, first: u32, last: u32, film_level: i32, light: u32, zero: u32);
    fn xm1_stock_slots_weigh(slots: u32, levels: u32, first: u32, last: u32);
    fn xm1_stock_envelopes_sum(envelopes: u32, totals: u32);
    fn xm1_stock_envelopes_limit(envelopes: u32, first: u32, last: u32, light: u32);
    fn xm1_stock_envelopes_centre(envelopes: u32, light: u32);
    fn xm1_stock_slots_blend(slots: u32, levels: u32);
    fn xm1_stock_slots_output(slots: u32, levels: u32);
    fn xm1_stock_divide_signed(dividend: i32, divisor: i32) -> i32;
    fn xm1_stock_limits(program: u32, frame_time: u32, first: *mut u32, second: *mut u32);
}

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }

fn configured(key: u32) -> u8 { unsafe { read_volatile(load(CONFIGURATION).wrapping_add(key) as *const u8) } }

/// Memory the calculation task on core 1 alone writes while it runs.
///
/// # Safety
/// `address` holds a `T`, and nothing else borrows it.
unsafe fn owned<T>(address: u32) -> &'static mut T { unsafe { &mut *(address as *mut T) } }

struct Measurement { statistics: u32, quarter: u32 }

fn white_balance() -> [u16; 8] {
    let mut weights = [0; 8];
    unsafe { xm1_stock_white_balance(5, 0, &mut weights) };
    weights
}

impl measurement::Stock for Measurement {
    fn key(&self, key: u32) -> u8 { configured(key) }
    #[inline(always)]
    fn sums(&self, cell: usize) -> [u32; 4] { [0, 1, 2, 3].map(|colour| unsafe { load(self.statistics + 4 * cell as u32 + colour * self.quarter) }) }
    #[inline(always)]
    fn scaled(&self, sum: u64) -> u64 { unsafe { xm1_stock_scaled(sum) } }
    fn divide(&self, dividend: u32, divisor: u32) -> u32 { unsafe { xm1_stock_divide(dividend, divisor) } }
    fn linear(&self, level: i16) -> u32 { unsafe { xm1_stock_linear(i32::from(level)) } }
    fn level(&self, value: u32) -> Option<u16> {
        let mut level = 0;
        (unsafe { xm1_stock_level(value, &mut level) } == 0).then_some(level)
    }
    fn mean(&self, sum: u64, count: u32) -> i16 { unsafe { xm1_stock_mean(sum, u64::from(count)) as i16 } }
    fn white_balance(&self) -> [u16; 3] {
        let [green, red, blue, ..] = white_balance();
        [green, red, blue]
    }
    fn feature_gains(&self, feature: u32) -> [u8; 2] {
        let mut gains = [0; 2];
        let [first, second] = &mut gains;
        unsafe { xm1_stock_feature_gains(feature, first, second) };
        gains
    }
    fn references(&self, width: u32, height: u32, gains: [u32; 2], white: &[u16; 3]) -> ([u32; 4], u8) {
        let mut references = [0; 4];
        let [first, second, third, fourth] = &mut references;
        let divisor = unsafe {
            xm1_stock_references(first, second, third, fourth, xm1_stock_cell_size(width.wrapping_mul(height)), 1);
            xm1_stock_divisor(height & 0xffff, width & 0xffff, gains[0], gains[1], &[0; 4], white.as_ptr())
        };
        (references, divisor as u8)
    }
    fn scene_weights(&self, program: u32, scene: u32, mode: u16) -> u32 { unsafe { xm1_stock_scene_weights(program, scene, u32::from(mode)) } }
    fn weight_class(&self, area: usize) -> u8 { unsafe { read_volatile((WEIGHT_CLASSES + area as u32) as *const u8) } }
    fn in_centre(&self, area: usize) -> bool { unsafe { read_volatile((CENTRE + area as u32) as *const u8) == 0 } }
    fn areas(&self, brightness: &measurement::Plane, areas: &mut [i16; measurement::AREAS]) { unsafe { xm1_stock_areas(brightness, areas.as_mut_ptr()) } }
    fn masked(&self, brightness: &measurement::Plane) -> i16 { unsafe { xm1_stock_masked(brightness, MASK) as i16 } }
    fn window(&self, window: measurement::Window, bounds: &[u32; 2], brightness: &measurement::Plane) -> [i16; 2] {
        let mut levels = [0; 2];
        let [first, second] = &mut levels;
        unsafe {
            match window {
                measurement::Window::Wide => xm1_stock_window_wide(bounds, brightness, first, second),
                measurement::Window::Narrow => xm1_stock_window_narrow(bounds, brightness, first, second),
            }
        }
        levels
    }
    fn film_level(&self, film: u32) -> i16 { unsafe { xm1_stock_film_level(film) as i16 } }

    fn selection(&self) -> Option<usize> { unsafe { (load(SELECTION) != 0).then(|| load(SELECTION + 4) as usize & 0xffff) } }
    fn selected_frames(&self) -> u8 { unsafe { load(SELECTION_FRAMES) as u8 } }
    fn selected_word(&self) -> u32 { unsafe { load(SELECTION + 4) } }
    fn selected_reference(&self, area: usize) -> u64 {
        let size = SELECTION_SIZES + 8 * area as u32;
        let cells = unsafe { xm1_stock_cell_size(load(size).wrapping_mul(load(size + 4))) };
        let weight = u32::from_le_bytes([configured(0x639a), configured(0x639b), configured(0x639c), 0]);
        u64::from(cells) * u64::from(weight)
    }
    fn selected_brightness(&self, area: usize) -> u64 {
        let statistics = unsafe { load(SELECTION_STATISTICS) + load(SELECTION_STATISTICS + 4) / measurement::SELECTED as u32 * area as u32 };
        let [red, green, blue, other_green] = [0, 8, 16, 24].map(|sum| unsafe { u64::from(load(statistics + sum)) | u64::from(load(statistics + sum + 4)) << 32 });
        let weights = white_balance();
        unsafe { xm1_stock_brightness(xm1_stock_scaled(red), green.wrapping_add(other_green), xm1_stock_scaled(blue), 0, weights.as_ptr()) }
    }
    fn level_above(&self, value: u64, reference: u64) -> i16 { unsafe { xm1_stock_level_above(value, reference) as i16 } }
    fn selected_levels(&self, correction: i16) -> [i16; 2] {
        let mut levels = [0; 2];
        let [first, second] = &mut levels;
        unsafe { xm1_stock_selected_levels(SELECTION + 4, SELECTION_SHAPES, SELECTED_AREAS, i32::from(correction), first, second, 0) };
        levels
    }
}

/// The request of `0x3d02` and its callback in core 1's receive buffer.
const BALANCE_REQUEST: u32 = 0x146_00fc;
const BALANCE_CALLBACK: u32 = 0x146_0178;
const BALANCE_STATE: u32 = 0x16e_f820;
const BALANCE_ANSWER: u32 = 0x16f_07c0;
/// The 64 areas' slots, their levels, the light sources' envelopes, and what is summed over those.
const SLOTS: u32 = BALANCE_STATE + 0x158;
const SLOT_LEVELS: u32 = BALANCE_STATE + 0x1f0;
const ENVELOPES: u32 = BALANCE_STATE + 0x5f8;
const TOTALS: u32 = BALANCE_STATE + 0xef8;
const CENTRE_LIGHT: u32 = BALANCE_STATE + 0xf04;
const LAST: u32 = balance::AREAS as u32 - 1;
/// Whether settled slots are weighed and moved once more.
const WEIGH_SLOTS: u32 = 0x8067;

struct Balance { settings: *const balance::Settings }

impl balance::Stock for Balance {
    fn key(&self, key: u32) -> u8 { configured(key) }
    fn weight_class(&self, area: usize) -> u8 { unsafe { read_volatile((WEIGHT_CLASSES + area as u32) as *const u8) } }
    fn linear(&self, level: i16) -> u32 { unsafe { xm1_stock_linear(i32::from(level)) } }
    fn mean(&self, sum: u64, count: u32) -> i16 { unsafe { xm1_stock_mean(sum, u64::from(count & 0xffff)) as i16 } }
    fn film_level(&self, film: u32) -> i16 { unsafe { xm1_stock_film_level(film) as i16 } }
    fn cell_size(&self, cells: u32) -> u32 { unsafe { xm1_stock_cell_size(cells) } }
    #[inline(always)]
    fn scaled(&self, sum: u32) -> u32 { unsafe { xm1_stock_scaled(u64::from(sum)) as u32 } }
    fn feature_gains(&self, feature: u32) -> [u8; 2] {
        let mut gains = [0; 2];
        let [first, second] = &mut gains;
        unsafe { xm1_stock_feature_gains(feature, first, second) };
        gains
    }
    fn prepare_slots(&self) {
        unsafe {
            xm1_stock_slots_prepare(self.settings, SLOTS, 1);
            xm1_stock_slots_clear(ENVELOPES);
        }
    }
    fn classify_slots(&self, light: u32) {
        unsafe {
            xm1_stock_slots_fill(SLOTS, SLOT_LEVELS, 0, LAST);
            xm1_stock_slots_classify(SLOTS, ENVELOPES, 0, LAST, light, 0);
        }
    }
    fn settle_slots(&self, light: u32, film_level: i16) {
        unsafe {
            xm1_stock_slots_reclassify(SLOTS, ENVELOPES, 0, LAST, light, 0);
            xm1_stock_slots_move(SLOTS, SLOT_LEVELS, 0, LAST, i32::from(film_level), light, 0);
            if configured(WEIGH_SLOTS) != 0 { xm1_stock_slots_weigh(SLOTS, SLOT_LEVELS, 0, LAST); }
            xm1_stock_envelopes_sum(ENVELOPES, TOTALS);
            xm1_stock_envelopes_limit(ENVELOPES, 0, LAST, light);
            xm1_stock_envelopes_centre(ENVELOPES, CENTRE_LIGHT);
            xm1_stock_slots_blend(SLOTS, SLOT_LEVELS);
            xm1_stock_slots_output(SLOTS, SLOT_LEVELS);
        }
    }
}

#[no_mangle]
pub extern "C" fn xm1_balance_message() {
    let state: *mut balance::State = BALANCE_STATE as *mut _;
    unsafe {
        (*state).request = *(BALANCE_REQUEST as *const balance::Request);
        (*state).callback = load(BALANCE_CALLBACK);
        let stock = Balance { settings: &raw const (*state).settings };
        match (*state).step() {
            Some(balance::Step::Prepare) => {
                let (areas, sums) = ((*state).request.areas, (*state).request.sums);
                (*state).prepare(owned(areas), owned(sums), &stock);
            }
            Some(balance::Step::Classify) => (*state).classify(&stock),
            Some(balance::Step::Settle) => (*state).settle(&stock),
            None => {}
        }
        if (*state).is_valid() { *owned::<balance::Answer>(BALANCE_ANSWER) = (*state).answer(); }
        if (*state).callback != 0 { transmute::<usize, extern "C" fn(u32, *const balance::Answer)>((*state).callback as usize)(0, BALANCE_ANSWER as *const _); }
        xm1_stock_clean(BALANCE_ANSWER, size_of::<balance::Answer>() as u32);
    }
}

#[no_mangle]
pub extern "C" fn xm1_measurement_message() {
    let state: &mut measurement::State = unsafe { owned(MEASUREMENT_STATE) };
    state.request = unsafe { *(MEASUREMENT_REQUEST as *const measurement::Request) };
    state.callback = unsafe { load(MEASUREMENT_CALLBACK) };
    if state.request.starts() { unsafe { owned::<[u32; 0x31f]>(EVALUATION) }.fill(0); }
    let plane = size_of::<[measurement::Plane; measurement::FRAMES]>() as u32;
    let places = measurement::Places { planes: [0, 1, 2, 3].map(|colour| PLANES + colour * plane), areas: AREAS, selected_areas: SELECTED_AREAS };
    let stock = Measurement { statistics: state.request.statistics, quarter: state.request.statistics_bytes >> 2 };
    let answer: &mut measurement::Answer = unsafe { owned(MEASUREMENT_ANSWER) };
    *answer = state.measure(&places, unsafe { owned(PLANES) }, unsafe { owned(AREAS) }, unsafe { owned(SELECTED_AREAS) }, unsafe { owned(COUNT) }, unsafe { owned(DIVISOR) }, &stock);
    unsafe {
        write_volatile(LATEST_PLANE as *mut u32, answer.brightness());
        let level = xm1_stock_film_level(2).wrapping_sub(xm1_stock_film_level(state.request.film())) as i16;
        write_volatile(LATEST_LEVEL as *mut i16, level.wrapping_add(answer.whole()));
        if state.callback != 0 { transmute::<usize, extern "C" fn(u32, *const measurement::Answer)>(state.callback as usize)(0, answer); }
        xm1_stock_clean(EVALUATION, 0xc5c);
        xm1_stock_clean(MEASUREMENT_ANSWER, size_of::<measurement::Answer>() as u32);
        xm1_stock_invalidate(SELECTION, 0x4b4);
    }
}

/// The callback of `0x3d01` in core 1's receive buffer; its request lies where the others' do.
const EVALUATION_CALLBACK: u32 = 0x146_01e0;
const EVALUATION_LIMITS: u32 = 0x16d_4760;
/// Two words of the answer that keep their value from one message to the next.
const EVALUATION_COUNTERS: u32 = 0x16d_54f4;

struct Evaluation;

impl evaluation::Stock for Evaluation {
    fn divide_signed(&self, dividend: i32, divisor: i32) -> i32 { unsafe { xm1_stock_divide_signed(dividend, divisor) } }
    fn film_level(&self, film: u32) -> i16 { unsafe { xm1_stock_film_level(film) as i16 } }
    fn limits(&self, program: u32, frame_time: u32) -> [u32; 2] {
        let mut limits = [0; 2];
        let [first, second] = &mut limits;
        unsafe { xm1_stock_limits(program, frame_time, first, second) };
        limits
    }
}

#[no_mangle]
pub extern "C" fn xm1_evaluation_message() {
    let state: &mut evaluation::State = unsafe { owned(MEASUREMENT_STATE) };
    state.request = unsafe { *(MEASUREMENT_REQUEST as *const evaluation::Request) };
    state.callback = unsafe { load(EVALUATION_CALLBACK) };
    let counters: &mut [u32; 2] = unsafe { owned(EVALUATION_COUNTERS) };
    if counters[0] == 0 { counters[0] = state.request.counters[0]; }
    counters[1] = state.request.counters[1];
    state.begin(unsafe { owned(EVALUATION_LIMITS) }, &Evaluation);
    if state.request.is_adjusted() {
        unsafe {
            state.profile = *owned(state.request.profile);
            state.adjustment = *owned(state.request.adjustment);
            if state.request.own_adjustment != 0 { state.own_adjustment = *owned(state.request.own_adjustment); }
        }
    }
    state.average(unsafe { owned(PLANES) }, unsafe { owned(EVALUATION) }, &Evaluation);
}
