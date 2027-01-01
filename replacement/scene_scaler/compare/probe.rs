//! Stock's scaler beside ours: a preparation, then every conversion, over the whole state block and the calls out.
#![no_std]

use xm1_scene_scaler::{
    conversion::{self, Converter, FilterSettings, Listener, Listeners, PictureIndex, Progress, Refused, SumSettings, Transfer},
    layout::{Level, ScalerState},
    BusAddress, SceneRequest, SettingOffset, Settings,
};

const SCALER: usize = 0xeef8e8;
const STATE: *mut State = 0x169bb98 as *mut State;
const SETTINGS_POINTER: *mut usize = 0x96ca50 as *mut usize;

const CONVERT_NEXT: usize = 0xef03cc;
const LEVEL_ENDED: usize = 0xeef720;
const START_SUMS: usize = 0xef0470;
const SUMS_ENDED: usize = 0xeef8a8;
const START_FILTER: usize = 0xef0594;
const FILTER_ENDED: usize = 0xeef868;
const STOP: usize = 0xef03b8;

const WORDS: usize = 219;
type State = [u32; WORDS];

const FIRST_SETTING: u16 = 20992;
const SETTINGS: usize = 46;
type SettingBytes = [u8; SETTINGS];

/// Of the state the emulator left after the recorded SR+ call.
const RECORDED_SUM: u32 = 0x64f9_eb65;

/// After each of the recorded picture's four conversions, then after the start of the sums; without the listeners.
const RECORDED_CHAIN: [u32; 5] = [0xcd5e_8db3, 0x7850_1ea3, 0x0b3a_3343, 0xa2f9_9cd3, 0xd06f_95d3];
const LISTENERS: core::ops::RangeInclusive<usize> = 13..=15;

const SEEDS: u32 = 40;
const ROWS: u32 = 16;

/// The configuration of the recorded body.
const RECORDED: SettingBytes = [
    0, 2, 64, 0, 64, 0, 0, 8, 7, 5, 68, 60, 34, 0, 16, 12, 80, 0, 68, 0, 32, 32, 16, 0, 15, 0, 244, 1, 20, 2, 3, 3, 3, 3, 3, 32, 0, 48, 0, 64, 64, 8,
    32, 0, 2, 33,
];

struct Bytes<'a>(&'a SettingBytes);

impl Settings for Bytes<'_> {
    fn byte(&self, offset: SettingOffset) -> u8 { self.0.get(offset.0.wrapping_sub(FIRST_SETTING) as usize).copied().unwrap_or(0) }
}

fn draw(index: u32) -> u32 {
    let mut word = index.wrapping_mul(0x9e37_79b9) ^ 0x2545_f491;
    for (left, right) in [(13, 17), (5, 11)] {
        word ^= word << left;
        word ^= word >> right;
    }
    word
}

fn settings_of(kind: u32, seed: u32) -> SettingBytes {
    let mut settings = RECORDED;
    if kind >= 2 {
        for (index, byte) in settings.iter_mut().enumerate() {
            *byte = draw(seed * 64 + index as u32) as u8;
        }
    }
    if kind == 3 {
        // Halfwords near their limits, and windows that fit a large picture.
        for (high, most) in [(3, 9), (5, 9), (17, 4), (19, 4), (23, 1), (25, 1), (38, 3), (43, 3), (45, 65)] {
            settings[high] = (draw(seed ^ (high as u32) << 8) % most) as u8;
        }
        settings[14] %= 20;
        settings[15] %= 20;
    }
    settings
}

fn request_of(kind: u32, seed: u32) -> SceneRequest {
    let word = |index: u32| draw(!(seed * 64 + index));
    let recorded = SceneRequest {
        pictures: core::array::from_fn(|index| BusAddress(word(index as u32))),
        work: BusAddress(word(6)),
        line_bytes: 832,
        lines: 336,
        samples: 832,
        unread: [word(7), word(8)],
    };
    if seed == 0 {
        return SceneRequest {
            pictures: [0x4b3f_de00, 0x4b3b_9a00, 0x4b37_5600, 0x4b33_1200, 0x4b2e_ce00, 0].map(BusAddress),
            work: BusAddress(0x4b61_fe00),
            unread: [0; 2],
            ..recorded
        };
    }
    if kind == 0 {
        return recorded;
    }
    let size = |index: u32| word(index) >> (18 + word(index + 8) % 10);
    let samples = if seed % 16 == 0 { word(9) } else { size(10) };
    SceneRequest { line_bytes: if seed % 3 == 0 { samples } else { size(12) }, lines: size(11), samples, ..recorded }
}

/// Zeros for the recorded call, else junk, with the bytes 0 that only ours writes: 751, 758, 759, 766 and 767.
fn state_of(seed: u32) -> State {
    if seed == 0 {
        return [0; WORDS];
    }
    let mut state = core::array::from_fn(|index| draw(seed * 256 + index as u32));
    state[187] &= 0x00ff_ffff;
    state[189] &= 0xffff;
    state[191] &= 0xffff;
    state
}

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_owned(state: &mut ScalerState, request: &SceneRequest, settings: &SettingBytes) { state.prepare(request, &Bytes(settings)) }

#[repr(C)]
pub struct Report {
    function: u32,
    compared: u32,
    different: u32,
    seed: u32,
    /// The first word that differs: of the state, from `LOG_DIFFERS` on of the calls out; `WORDS + 1` for the recorded
    /// preparation, `WORDS + 2` for the recorded chain.
    word: u32,
    stock: u32,
    owned: u32,
}

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { function: 0, compared: 0, different: 0, seed: 0, word: 0, stock: 0, owned: 0 };
static mut OWNED: State = [0; WORDS];

const LOGGED: usize = 700;
#[derive(Clone, Copy)]
struct Log {
    used: usize,
    words: [u32; LOGGED],
}

static mut LOG: Log = Log { used: 0, words: [0; LOGGED] };
static mut STOCK_LOG: Log = Log { used: 0, words: [0; LOGGED] };
static mut SETTINGS_BLOCK: [u8; FIRST_SETTING as usize + SETTINGS] = [0; FIRST_SETTING as usize + SETTINGS];

unsafe fn note(call: u32, words: *const u32, count: usize) {
    let log = &mut *(&raw mut LOG);
    for word in [call].into_iter().chain((0..count).map(|index| *words.add(index))) {
        if let Some(place) = log.words.get_mut(log.used) {
            *place = word;
        }
        log.used += 1;
    }
}

const TRANSFER_WORDS: usize = 5;

#[no_mangle]
unsafe extern "C" fn xm1_record_restart() -> u32 {
    note(1, core::ptr::null(), 0);
    1
}

#[no_mangle]
unsafe extern "C" fn xm1_record_convert(ended: u32, level: *const u32) {
    note(2, &ended, 1);
    note(2, level, 15);
}

#[no_mangle]
unsafe extern "C" fn xm1_record_sum(settings: *const u32) { note(3, settings, 87) }

#[no_mangle]
unsafe extern "C" fn xm1_record_filter(settings: *const u32) { note(4, settings, 107) }

#[no_mangle]
unsafe extern "C" fn xm1_record_start(to: *const u32, from: *const u32, stage: u32, both: u32, ended: u32) -> u32 {
    note(5, to, TRANSFER_WORDS);
    note(5, from, TRANSFER_WORDS);
    note(5, [stage, both, ended].as_ptr(), 3);
    0
}

#[no_mangle]
unsafe extern "C" fn xm1_record_finish() { note(6, core::ptr::null(), 0) }

#[no_mangle]
unsafe extern "C" fn xm1_record_stop() { note(9, core::ptr::null(), 0) }

fn answered(status: u32) -> Result<(), Refused> { if status == 0 { Ok(()) } else { Err(Refused) } }

unsafe extern "C" fn heard_level(progress: u32, picture: u32) { note(7, [progress, picture].as_ptr(), 2) }

unsafe extern "C" fn heard_results(status: u32, results: u32, windows: u32) { note(8, [status, results, windows].as_ptr(), 3) }

struct Recorder;

impl Converter for Recorder {
    fn convert(&mut self, level: &Level) { unsafe { xm1_record_convert(LEVEL_ENDED as u32, (&raw const *level).cast()) } }

    fn sum(&mut self, settings: &SumSettings) { unsafe { xm1_record_sum((&raw const *settings).cast()) } }

    fn filter(&mut self, settings: &FilterSettings) { unsafe { xm1_record_filter((&raw const *settings).cast()) } }

    fn start_sums(&mut self, [to, from]: &[Transfer; 2]) -> Result<(), Refused> {
        answered(unsafe { xm1_record_start((&raw const *to).cast(), (&raw const *from).cast(), 1, 2, SUMS_ENDED as u32) })
    }

    fn start_filter(&mut self, [to, from]: &[Transfer; 2]) -> Result<(), Refused> {
        answered(unsafe { xm1_record_start((&raw const *to).cast(), (&raw const *from).cast(), 2, 2, FILTER_ENDED as u32) })
    }

    fn stop(&mut self) { unsafe { xm1_record_stop() } }

    fn finish(&mut self) { unsafe { xm1_record_finish() } }
}

struct Heard;

impl Listeners for Heard {
    fn level_ended(&mut self, listener: Listener, progress: Progress, picture: PictureIndex) {
        let entry: unsafe extern "C" fn(u32, PictureIndex) = unsafe { core::mem::transmute(listener.0 as usize) };
        unsafe { entry(progress as u32, picture) }
    }

    fn results_ready(&mut self, listener: Listener, results: BusAddress, windows: u16) {
        let entry: unsafe extern "C" fn(u32, BusAddress, u32) = unsafe { core::mem::transmute(listener.0 as usize) };
        unsafe { entry(0, results, windows as u32) }
    }
}

/// More rounds than a picture has levels.
const ROUNDS: u32 = 6;

fn picture_of(seed: u32, round: u32) -> u32 { (seed + round / 5) % 6 }

fn listeners_of(seed: u32) -> [u32; 2] {
    if seed % 5 == 4 { [0; 2] } else { [heard_level as usize as u32, heard_results as usize as u32] }
}

unsafe fn stock_conversions(seed: u32) {
    let entry = |at: usize| core::mem::transmute::<usize, unsafe extern "C" fn(u32, u32) -> u32>(at);
    let [level, results] = listeners_of(seed);
    for round in 0..ROUNDS {
        entry(CONVERT_NEXT)(picture_of(seed, round), level);
        entry(LEVEL_ENDED)(0, 0);
    }
    entry(START_SUMS)(results, 0);
    entry(SUMS_ENDED)(0, 0);
    entry(START_FILTER)(picture_of(seed, 0), results);
    entry(FILTER_ENDED)(0, 0);
    entry(STOP)(0, 0);
}

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_owned_conversions(state: &mut ScalerState, seed: u32) {
    let [level, results] = listeners_of(seed).map(|entry| (entry != 0).then_some(Listener(entry)));
    let Some(picture) = PictureIndex::new(picture_of(seed, 0)) else { return };
    for round in 0..ROUNDS {
        if let Some(picture) = PictureIndex::new(picture_of(seed, round)) {
            state.convert_next(picture, level, &mut Recorder, &mut Heard);
        }
        state.level_ended(&mut Heard);
    }
    if state.start_sums(results, &mut Recorder).is_ok() {
        state.sums_ended(&mut Recorder, &mut Heard);
    }
    if state.start_filter(picture, results, &mut Recorder).is_ok() {
        state.filter_ended(&mut Recorder, &mut Heard);
    }
    conversion::stop(&mut Recorder);
}

const LOG_DIFFERS: u32 = 1000;

fn log_difference(stock: &Log, owned: &Log) -> Option<(u32, u32, u32)> {
    if stock.used != owned.used || stock.used > LOGGED {
        return Some((LOG_DIFFERS - 1, stock.used as u32, owned.used as u32));
    }
    stock.words.iter().zip(&owned.words).take(stock.used).enumerate().find(|(_, (stock, owned))| stock != owned)
        .map(|(index, (&stock, &owned))| (LOG_DIFFERS + index as u32, stock, owned))
}

fn difference(stock: &State, owned: &State) -> Option<(u32, u32, u32)> {
    stock.iter().zip(owned).enumerate().find(|(_, (stock, owned))| stock != owned).map(|(index, (&stock, &owned))| (index as u32, stock, owned))
}

fn sum_of<'a>(words: impl Iterator<Item = &'a u32>) -> u32 { words.fold(0x811c_9dc5, |sum, word| (sum ^ word).wrapping_mul(0x0100_0193)) }

fn sum(state: &State) -> u32 { sum_of(state.iter()) }

fn sum_without_listeners(state: &State) -> u32 {
    sum_of(state.iter().enumerate().filter(|(index, _)| !LISTENERS.contains(index)).map(|(_, word)| word))
}

/// The number of recorded steps after which either side's state differs from the recording.
unsafe fn chain_differences(state: *mut ScalerState) -> u32 {
    let entry = |at: usize| core::mem::transmute::<usize, unsafe extern "C" fn(u32, u32) -> u32>(at);
    let Some(picture) = PictureIndex::new(0) else { return 1 };
    let mut different = 0;
    for (step, recorded) in RECORDED_CHAIN.into_iter().enumerate() {
        if step + 1 < RECORDED_CHAIN.len() {
            entry(CONVERT_NEXT)(0, 0);
            (*state).convert_next(picture, None, &mut Recorder, &mut Heard);
        } else {
            entry(START_SUMS)(0, 0);
            different += (*state).start_sums(None, &mut Recorder).is_err() as u32;
        }
        let sums = [sum_without_listeners(&*STATE), sum_without_listeners(&*state.cast())];
        different += (sums != [recorded; 2]) as u32;
        if step + 1 < RECORDED_CHAIN.len() {
            entry(LEVEL_ENDED)(0, 0);
            (*state).level_ended(&mut Heard);
        }
    }
    different
}

/// Returns the number of rows.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(row: u32) -> u32 {
    let report = &mut *(&raw mut XM1_REPORT);
    report.function = SCALER as u32;
    let stock: unsafe extern "C" fn(*const SceneRequest) -> u32 = core::mem::transmute(SCALER);
    for seed in row * SEEDS..(row + 1) * SEEDS {
        let (settings, request) = (settings_of(row % 4, seed), request_of(row % 4, seed));
        *STATE = state_of(seed);
        let block = (&raw mut SETTINGS_BLOCK).cast::<u8>();
        *block.add(FIRST_SETTING as usize).cast::<SettingBytes>() = settings;
        *SETTINGS_POINTER = block as usize;
        (*(&raw mut LOG)).used = 0;
        stock(&request);
        let recorded = seed != 0 || sum(&*STATE) == RECORDED_SUM;
        stock_conversions(seed);
        *(&raw mut STOCK_LOG) = *(&raw const LOG);
        (*(&raw mut LOG)).used = 0;
        let owned = &raw mut OWNED;
        *owned = state_of(seed);
        xm1_owned(&mut *owned.cast(), &request, &settings);
        xm1_record_restart();
        xm1_owned_conversions(&mut *owned.cast(), seed);
        let mut found = difference(&*STATE, &*owned).or_else(|| log_difference(&*(&raw const STOCK_LOG), &*(&raw const LOG)));
        if !recorded {
            found = Some((WORDS as u32 + 1, 0, RECORDED_SUM));
        }
        if let Some((word, stock, owned)) = found {
            if report.different == 0 {
                (report.seed, report.word, report.stock, report.owned) = (seed, word, stock, owned);
            }
            report.different += 1;
        }
        report.compared += 1;
    }
    if row == 0 {
        let (settings, request, owned) = (settings_of(0, 0), request_of(0, 0), &raw mut OWNED);
        let block = (&raw mut SETTINGS_BLOCK).cast::<u8>();
        *block.add(FIRST_SETTING as usize).cast::<SettingBytes>() = settings;
        (*STATE, *owned) = ([0; WORDS], [0; WORDS]);
        stock(&request);
        xm1_owned(&mut *owned.cast(), &request, &settings);
        let different = chain_differences(owned.cast());
        if different != 0 {
            (report.word, report.stock, report.owned) = (WORDS as u32 + 2, different, 0);
            report.different += different;
        }
    }
    ROWS
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
