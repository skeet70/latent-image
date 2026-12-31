//! Stock's scaler preparation beside ours, over the whole state block.
#![no_std]

use xm1_scene_scaler::{layout::ScalerState, BusAddress, SceneRequest, SettingOffset, Settings};

const SCALER: usize = 0xeef8e8;
const STATE: *mut State = 0x169bb98 as *mut State;
const SETTINGS_POINTER: *mut usize = 0x96ca50 as *mut usize;
const CONVERTER_STARTS: *mut u32 = 0x16a0000 as *mut u32;

const WORDS: usize = 219;
type State = [u32; WORDS];

const FIRST_SETTING: u16 = 20992;
const SETTINGS: usize = 46;
type SettingBytes = [u8; SETTINGS];

/// Of the state the emulator left after the recorded SR+ call.
const RECORDED_SUM: u32 = 0x64f9_eb65;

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
    /// The first word that differs; `WORDS` for the converter's start, one more for the recorded state's sum.
    word: u32,
    stock: u32,
    owned: u32,
}

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { function: 0, compared: 0, different: 0, seed: 0, word: 0, stock: 0, owned: 0 };
static mut OWNED: State = [0; WORDS];

fn difference(stock: &State, owned: &State) -> Option<(u32, u32, u32)> {
    stock.iter().zip(owned).enumerate().find(|(_, (stock, owned))| stock != owned).map(|(index, (&stock, &owned))| (index as u32, stock, owned))
}

fn sum(state: &State) -> u32 { state.iter().fold(0x811c_9dc5, |sum, word| (sum ^ word).wrapping_mul(0x0100_0193)) }

/// Returns the number of rows.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(row: u32) -> u32 {
    let report = &mut *(&raw mut XM1_REPORT);
    report.function = SCALER as u32;
    let stock: unsafe extern "C" fn(*const SceneRequest) -> u32 = core::mem::transmute(SCALER);
    for seed in row * SEEDS..(row + 1) * SEEDS {
        let (settings, request) = (settings_of(row % 4, seed), request_of(row % 4, seed));
        *STATE = state_of(seed);
        *CONVERTER_STARTS = 0;
        *SETTINGS_POINTER = (settings.as_ptr() as usize).wrapping_sub(FIRST_SETTING as usize);
        let status = stock(&request);
        let owned = &raw mut OWNED;
        *owned = state_of(seed);
        xm1_owned(&mut *owned.cast(), &request, &settings);
        let starts = *CONVERTER_STARTS;
        let mut found = difference(&*STATE, &*owned).or((status != 0 || starts != 1).then_some((WORDS as u32, starts, 1)));
        if seed == 0 && sum(&*STATE) != RECORDED_SUM {
            found = Some((WORDS as u32 + 1, sum(&*STATE), RECORDED_SUM));
        }
        if let Some((word, stock, owned)) = found {
            if report.different == 0 {
                (report.seed, report.word, report.stock, report.owned) = (seed, word, stock, owned);
            }
            report.different += 1;
        }
        report.compared += 1;
    }
    ROWS
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
