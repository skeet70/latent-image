//! Compares an owned frame message of core 1's calculation task with stock: first on the inputs a recorded run gave it,
//! then on streams of made-up requests that start from one of those. Everything the message calls is stock's own code,
//! except the callback, the cache operations and the trace, which only record their arguments.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::files::{read, sha256, write};
use fujimod_replay::linked_unit::{fault, Elf, Fault};
use serde::{de::IgnoredAny, Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};


type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "message-replay 3c00|3c01|3c0f|3c10|3c11|3c0c|3d00|3d01[@STOP]|3d00-corrections|3d01-corrections|3d02-corrections|3d02 PARENT_FFBOOT IMAGE5 CONFIGURATION UNIT_ELF OUTPUT_JSON RECORDING...\n       message-replay inputs 3c00|3c01|3c0f|3c11|3c0c|3c0e|3d00|3d01|3d02 PARENT_FFBOOT CONFIGURATION RECORDING...\n       message-replay edge PARENT_FFBOOT CONFIGURATION CORRECTION_ELF RECORDING\n       message-replay cost 3c00|3c01|3c0f|3c10|3c11|3c0c|3d00|3d01|3d00-corrections|3d01-corrections|3d02-corrections|3d02 PARENT_FFBOOT CONFIGURATION UNIT_ELF RECORDING...";

const IMAGE5: u32 = 0xbf1a00;
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const CHIP_RAM: (u32, usize) = (0x5ff0_0000, 0x100000);
const BANK: u32 = 0x1acd800;
const BANK_WORD: u32 = 0x96ca50;

const STUBS: u32 = 0x6000_0000;
const END: u32 = STUBS + 0xf00;
const LOG: u32 = STUBS + 0x1000;
const STACK: u32 = STUBS + 0x8000;
const CALLBACK: u32 = STUBS;
/// Where a callback leaves an answer that it received on the stack.
const ANSWER: u32 = STUBS + 0x800;
/// The cache clean, the cache invalidation and the trace.
const CLEAN: u32 = 0x740e3c;
const RECORDED: [u32; 3] = [CLEAN, 0x740e74, TRACE];
const LIMIT: usize = 8_000_000;

type Unset = (fn(&Guest) -> Result<bool>, &'static [(u32, u32)]);

struct Message {
    /// What the caller names it by.
    command: &'static str,
    site: &'static str,
    entry: u32,
    extents: &'static [(u32, u32)],
    pieces: &'static [u32],
    /// Pieces a recording holds again after the call, at its site NAME-end.
    ends: &'static [u32],
    compared: &'static [(u32, u32)],
    /// What stock alone writes.
    unlike: &'static [(u32, u32)],
    /// Words that stock publishes from unset stack slots, and when it does.
    unset: Option<Unset>,
    /// A stock function the owned message does not call.
    dropped: Option<u32>,
    streams: u64,
    /// Bytes of the answer that the callback receives by an address on the stack; 0 when it lies in compared memory.
    answer: u8,
    /// The word of the received message that holds the callback.
    callback: u32,
    stream: Stream,
    /// The word of the received message that names stock's diagnostic record; the owned message does not fill it.
    diagnostic: Option<u32>,
    /// Whether stock's colour correction can read past its table of tones, which it does not check. The owned one holds the
    /// last tone, so a stream is compared up to the first call in which stock does.
    tones: bool,
}

const REQUEST: u32 = 0x146_00fc;
const SELECTION: u32 = 0x16d_4280;
const STATISTICS: u32 = 0x5ffe_c1b4;
const SUMS: u32 = 0x5ffe_d304;
const BALANCE_STATE: u32 = 0x16e_f820;
/// What the first step sets anew.
const SETTINGS: (u32, u32) = (0x7c, 0x158);
const EVALUATION_BOUNDS: u32 = 0x16d_4760;
/// Stock's live times are numbered from 0 to 30, and from 31 to 61 once more.
const EXPOSURE_TIMES: u32 = 31;
const EVALUATION_ANSWER: u32 = 0x16d_5420;
/// The head of the table of entries, which each evaluation writes.
const ENTRIES: u32 = 0x16c_dd40;
const AREAS: u32 = 0x5ffc_0140;
const SELECTED_STATISTICS: u32 = 0x5ff1_0000;
const HISTORIES: (u32, u32) = (0x146_0b46, 0x146_0da2);
const HISTORY_SLOT: u32 = 0x146_0b44;
/// Two numbers of weight tables in stock's colour correction, whose lookup has no end check.
const COLOUR_WEIGHTS: (u32, u32) = (0x6535, 0x653b);
/// The configuration of the correction for highlights: limits and values by scene.
const HIGHLIGHT_KEYS: (u32, u32) = (0x4a70, 0x4ae0);
/// Fields that every evaluation sets: its corrections, the comparison with the frame before, and the records behind the
/// current record's number.
const EVALUATED: [(u32, u32); 3] = [(0x146_07b4, 0x146_0808), (0x16d_4160, 0x16d_41dc), (0x16d_47a4, 0x16d_53fc)];
/// The half press's own table: entries by kind and program, two bytes each.
const OWN_ENTRIES: (u32, u32) = (0x171_7d54 + 344, 0x171_7d54 + 402);
const FRAME_MODE: u32 = 0x146_0570;
/// Frames in a row that were brighter, and darker, than `0x3d00`'s bounds.
const CHANGED_FRAMES: u32 = 0x146_0708;
const CHIP_PLANES: u32 = 0x5ffc_0340;
/// The state's pointer to the selected areas' levels, and where `0x3d00` leaves them.
const SELECTED_LEVELS_AT: u32 = 0x146_0ac4;
const SELECTED_LEVELS: u32 = 0x5ffc_6340;
/// The selected areas' current history slot, then their number, at most 12.
const SELECTED_SLOT: u32 = 0x146_0c98;
const RESULTS: (u32, u32) = (0x16d_47a0, 0x16d_541c);

/// The debug ring, a copy of request bytes nothing reads, and answer bytes stock leaves as they were.
const UNLIKE: [(u32, u32); 5] = [(0x5ffc_6354, 0x5ffd_3584), (0x10e_3858, 0x10e_385c), (0x16d_423a, 0x16d_423c), (0x16d_4240, 0x16d_4244), (0x16d_4248, 0x16d_4250)];
const MEASUREMENT: Message = Message {
    command: "3d00",
    site: "3d00",
    entry: 0xf7448c,
    extents: &[(0xf7448c, 0xf76414)],
    answer: 0,
    pieces: &[0x146_00f0, 0x146_0558, SELECTION, STATISTICS, 0x5ffc_0140, 0x5ffc_1140, 0x5ffc_2140, 0x5ffc_3140, 0x5ffc_4140, 0x5ffc_5140, 0x5ffc_6140,
        0x10e_3850, LENS, LENS + 0x1000, LENS + 0x2000, LENS + 0x3000, LENS + 0x4000, LENS_TABLE, COLOURS],
    ends: &[0x146_0558, 0x16d_4200, 0x16d_5200, 0x10e_3850, 0x5ffc_0140, 0x5ffc_1140, 0x5ffc_2140, 0x5ffc_3140, 0x5ffc_4140, 0x5ffc_5140, 0x5ffc_6140],
    compared: &[(0x146_00f0, 0x146_0e68), (0x16d_4200, 0x16d_5420), (0x10e_3850, 0x10e_385c), (0x171_7768, 0x171_7770), (0x5ffc_0000, 0x5ffc_7000)],
    unlike: &UNLIKE,
    unset: None,
    dropped: Some(0xfa7ecc),
    callback: REQUEST + 0xa8,
    streams: 400,
    stream: measurements,
    diagnostic: None,
    tones: false,
};

const BALANCE: Message = Message {
    command: "3d02",
    site: "3d02",
    entry: 0xfe6cdc,
    extents: &[(0xfe6cdc, 0xfe7300)],
    answer: 0,
    pieces: &[0x146_00f0, 0x16e_f820, SUMS, AREAS, LENS, LENS + 0x1000, LENS + 0x2000, LENS + 0x3000, LENS + 0x4000, LENS_TABLE, COLOURS],
    ends: &[0x16e_f820],
    compared: &[(0x146_00f0, 0x146_01e4), (0x16e_f820, 0x16f_07cc), (SUMS, SUMS + 0x1000), (AREAS, AREAS + 0x80)],
    // A copy of the received message nothing reads.
    unlike: &[(0x146_01e4, 0x146_02d8)],
    unset: None,
    dropped: Some(0xf49c58),
    callback: REQUEST + 0x7c,
    streams: 400,
    stream: balances,
    diagnostic: None,
    tones: false,
};

/// The lens's data in the configuration bank.
const LENS: u32 = BANK + 0x3e_0000;
const LENS_TABLE: u32 = BANK + 0x3f_2400;
/// The number of live exposure times; by frame time the first and the last one, each twice; their levels. Recordings have one.
const TIME_COUNT: u32 = LENS + 0xf82;
const FIRST_TIMES: [u32; 2] = [LENS + 0x22c8, LENS + 0x47c6];
const LAST_TIMES: [u32; 2] = [LENS + 0x232d, LENS + 0x4761];
/// White balance coefficients that image 4 computes at the start.
const COLOURS: u32 = 0x94_0b00;
const CONTRAST: Message = Message {
    command: "3d01",
    site: "3d01",
    entry: 0xf7aa88,
    extents: &[(0xf7aa88, 0xf7e364)],
    answer: 0,
    pieces: &[0x146_00f0, 0x146_0300, 0x146_1300, 0x146_2300, 0x10e_3850, 0x16c_c900, 0x16c_d900, 0x16c_e900, 0x16c_f900, 0x16d_0900, 0x16d_1900, 0x16d_2900, 0x16d_3900, 0x16d_4900, 0x16d_8700, 0x171_7b80,
        0x5ffc_0000, 0x5ffc_1000, 0x5ffc_2000, 0x5ffc_3000, 0x5ffc_4000, 0x5ffc_5000, 0x5ffc_6000, LENS, LENS + 0x1000, LENS + 0x2000, LENS + 0x3000, LENS + 0x4000, LENS_TABLE, 0x91_4db8],
    ends: &[0x146_0300, 0x146_1300, 0x146_2300, 0x10e_3850, 0x16c_c900, 0x16c_d900, 0x16c_e900, 0x16c_f900, 0x16d_0900, 0x16d_1900, 0x16d_2900, 0x16d_3900, 0x16d_4900, 0x16d_8700],
    compared: &[(0x146_00f0, 0x146_01e4), (0x146_0300, 0x146_2600), (0x10e_3850, 0x10e_385c), (0x16c_c900, 0x16d_5600), (0x16d_8700, 0x16d_8720), (0x5ffc_6340, 0x5ffd_3580)],
    unlike: &[],
    unset: Some((without_profile, &[(0x16d_54a4, 0x16d_54a8), (0x16d_551c, 0x16d_5520)])),
    dropped: None,
    callback: REQUEST + 0xe4,
    streams: 240,
    stream: evaluations,
    diagnostic: None,
    tones: false,
};

/// Core 0's calculation task receives here.
const RECEIVED: u32 = 0x16c_2374;
const FLICKER: Message = Message {
    command: "3c0c",
    site: "3c0c",
    entry: 0xf49384,
    extents: &[(0xf7e624, 0xf7fb04)],
    answer: 0,
    pieces: &[RECEIVED, 0x16d_5554, 0x16d_5800, 0x16d_5c00, STATISTICS],
    ends: &[0x16d_5554, 0x16d_5800, 0x16d_5c00],
    compared: &[(0x16d_5554, 0x16d_6058)],
    unlike: &[],
    unset: None,
    dropped: None,
    callback: RECEIVED + 0x58,
    streams: 0,
    stream: |_, _, _, _, _| Ok(true),
    diagnostic: None,
    tones: false,
};

const FLOOR: Message = Message {
    command: "3c0e",
    site: "3c0e",
    entry: 0xf4977c,
    extents: &[(0xfb1ee4, 0xfb236c)],
    answer: 0,
    pieces: &[RECEIVED, 0x5ffb_6120, LENS + 0x4000],
    ends: &[RECEIVED],
    compared: &[(RECEIVED, RECEIVED + 252)],
    unlike: &[],
    unset: None,
    dropped: None,
    callback: RECEIVED + 0xc,
    streams: 0,
    stream: |_, _, _, _, _| Ok(true),
    diagnostic: None,
    tones: false,
};

const LEVELS: (u32, u32) = (0x5ffb_ece0, 0x5ffb_f640);
const FACE_CLASSES: u32 = 0x5ffc_0130;
const EXPOSURE: Message = Message {
    command: "3c00",
    site: "3c00",
    entry: 0xf4_96b0,
    extents: &[(0xf4_96b0, 0xf4_96d4), (0xf6_27d0, 0xf6_35dc)],
    pieces: &[RECEIVED, 0x5ffb_6120, 0x5ffb_7120, 0x5ffb_8120, 0x5ffb_9120, 0x5ffb_a120, 0x5ffb_b120, 0x5ffb_c120, 0x5ffb_d120, 0x5ffb_e120, 0x5ffb_f120, FACE_CLASSES, COLOURS],
    ends: &[LEVELS.0, FACE_CLASSES, ANSWER],
    compared: &[(RECEIVED, RECEIVED + 252), LEVELS, (FACE_CLASSES, FACE_CLASSES + 16)],
    unlike: &[],
    unset: None,
    dropped: None,
    answer: 16,
    callback: RECEIVED + 0xc,
    streams: 600,
    stream: exposures,
    diagnostic: None,
    tones: false,
};

/// Settings of a shot's reading of the light: ranges, curves and factors, the bounds of its steps, of the sensitivity
/// classes, and the level of the third profile.
const LIGHT_KEYS: [(u32, u32); 4] = [(0xc757, 0xc7d1), (0xa924, 0xa928), (0x4a25, 0x4a29), (0x1906, 0x1908)];
/// The number of the tone curve, and how many curves stock has.
const TONE_CURVE: (u32, u32) = (0xc752, 3);
const LIGHT: Message = Message {
    command: "3c11",
    site: "3c11",
    entry: 0xf4_9614,
    extents: &[(0xf4_9614, 0xf4_9668), (0xfe_765c, 0xfe_7f3c)],
    pieces: &[RECEIVED, 0x5ffb_6120, COLOURS],
    ends: &[],
    compared: &[(RECEIVED, RECEIVED + 252), (0x16f_0840, 0x16f_0880)],
    // Stock's working state, which nothing else reads.
    unlike: &[(0x16f_0864, 0x16f_087c)],
    unset: None,
    dropped: None,
    answer: 6,
    callback: RECEIVED + 0xc,
    streams: 600,
    stream: lights,
    diagnostic: None,
    tones: false,
};

/// The levels of a half press, its scene of 8 by 8 cells, and the plane on another exposure.
const PRESS_PLANES: u32 = 0x5ffb_ece0;
const PRESS_FACE_LEVELS: u32 = 0x5ffb_f4e0;
const SCENE: u32 = 0x5ffe_be8c;
/// Where stock puts live view's cells in order.
const LIVE_ORDER: (u32, u32) = (0x146_0354, 0x146_0554);
/// The corrections' working state, which nothing else reads.
const CORRECTION_STATE: (u32, u32) = (0x16c_c960, 0x16c_d2a0);
const SHIFTED: (u32, u32) = (0x16c_bc80, 0x16c_bec0);
const CORRECTION_EXTENTS: &[(u32, u32)] = &[(0xf4968c, 0xf496b0), (0xf53424, 0xf5387c), (0xf538d4, 0xf53c60), (0xf53d90, 0xf54570), (0xf54910, 0xf56280), (0xf5ed38, 0xf5f2d8), (0xf61e00, 0xf624a8), (0xf635dc, 0xf643a4)];
const CORRECTION: Message = Message {
    command: "3c01",
    site: "3c01",
    entry: 0xf4_968c,
    extents: CORRECTION_EXTENTS,
    pieces: &[RECEIVED, 0x146_0000, 0x16c_7000, 0x16c_8000, 0x16c_9000, 0x16c_a000, 0x16c_b000, 0x16c_c000, 0x16c_d000, 0x16d_4000, 0x5ffb_e000, 0x5ffb_f000, 0x5ffc_0000, SCENE, COLOURS],
    ends: &[],
    compared: &[(RECEIVED, RECEIVED + 252), (SCENE, SCENE + 128), SHIFTED],
    // The first words of the answer and two bytes before its last ones are what the stack held.
    unlike: &[CORRECTION_STATE, (ANSWER, ANSWER + 4), (ANSWER + 0x72, ANSWER + 0x74)],
    unset: None,
    dropped: None,
    answer: 0x7c,
    callback: RECEIVED + 0xc,
    streams: 600,
    stream: corrections,
    diagnostic: Some(RECEIVED + 0xc0),
    tones: true,
};

/// Stock's `0x3d01` over the corrections that it shares with `0x3c01`.
const LIVE_CORRECTION: Message = Message { command: "3d01-corrections", extents: CORRECTION_EXTENTS, unlike: &[CORRECTION_STATE, LIVE_ORDER], stream: live_corrections, tones: true, ..CONTRAST };
/// Stock's `0x3d00` over the levels that it shares with `0x3c01`.
const LIVE_LEVELS: Message = Message { command: "3d00-corrections", extents: CORRECTION_EXTENTS, dropped: None, ..MEASUREMENT };

/// Bounds of the colours, green's weight and the bounds of the weights.
const BALANCE_KEYS: (u32, u32) = (0x7ca8, 0x7cc0);
const WHITE_BALANCE: Message = Message {
    command: "3c0f",
    site: "3c0f",
    entry: 0xf4_9728,
    extents: &[(0xf4_9728, 0xf4_977c), (0xfe_7300, 0xfe_765c)],
    pieces: &[RECEIVED, 0x5ffb_6120, COLOURS],
    ends: &[],
    compared: &[(RECEIVED, RECEIVED + 252), (0x16f_07c0, 0x16f_0880)],
    // Stock's working state, which nothing else reads.
    unlike: &[(0x16f_07ec, 0x16f_0850)],
    unset: None,
    dropped: None,
    answer: 12,
    callback: RECEIVED + 0xc,
    streams: 600,
    stream: white_balances,
    diagnostic: None,
    tones: false,
};

/// The state of a shot's balance: the question of its frame, its marks and their tick.
const SHOT_STATE: u32 = 0x16e_cac0;
/// The colours of the three outputs, the balance's settings and tables, its curves of daylight, the flash's shares, the
/// limits by light, size and program.
const SHOT_KEYS: [(u32, u32); 12] = [(0x4a20, 0x4a21), (0x6397, 0x639a), (0x7900, 0x7ca8), (0x7cc2, 0x7eb4), (0x7f90, 0x8038), (0x8052, 0x80d0), (0x81d4, 0x8292), (0x82cf, 0x8660), (0x871c, 0x871e), (0xa59f, 0xa5a1), (0xb0, 0xb1), (0x1_b000, 0x1_c800)];
const SHOT_BALANCE: Message = Message {
    command: "3c10",
    site: "3c10",
    entry: 0xf4_96d4,
    extents: SHOT_EXTENTS,
    pieces: &[RECEIVED, 0x5ffb_6120, 0x16e_c000, 0x16e_d000, 0x16e_e000, 0x16e_f000, 0x16f_0000, COLOURS],
    ends: &[],
    compared: &[(RECEIVED, RECEIVED + 252), (SHOT_STATE, SHOT_STATE + 0x2d44)],
    unlike: &[],
    unset: None,
    dropped: None,
    answer: 0x30,
    callback: RECEIVED + 0xc,
    streams: 600,
    stream: shots,
    diagnostic: None,
    tones: false,
};
const SHOT_EXTENTS: &[(u32, u32)] = &[(0xf4_96d4, 0xf4_9728), (0xfd_e2dc, 0xfd_e63c), (0xfd_e670, 0xfe_044c), (0xfe_04c4, 0xfe_0694), (0xfe_07ec, 0xfe_170c), (0xfe_1a1c, 0xfe_3cbc), (0xfe_3d70, 0xfe_68dc), (0xfe_6b3c, 0xfe_6cdc)];
/// Stock's `0x3d02` over the steps that it shares with `0x3c10`.
const LIVE_BALANCE: Message = Message { command: "3d02-corrections", extents: SHOT_EXTENTS, dropped: None, stream: live_balances, ..BALANCE };

struct Dice(u64);
impl Dice {
    fn word(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, end: u32) -> u32 { self.word() % end }
    fn once_in(&mut self, chances: u32) -> bool { self.below(chances) == 0 }
    fn of<T: Copy>(&mut self, choices: &[T]) -> T { choices[self.below(choices.len() as u32) as usize] }
    fn around(&mut self, middle: i32, reach: u32) -> i16 { (middle + self.below(2 * reach + 1) as i32 - reach as i32) as i16 }
}

#[derive(Default)]
struct Seen { written: BTreeSet<(u32, u32)>, executed: BTreeSet<u32>, lowest: u32, instructions: u64, longest: u64, supplied: Vec<(u32, u32)>, own: BTreeSet<u32>, unsupplied: BTreeMap<u32, u32>, settings: BTreeSet<u32>, stops: BTreeMap<u32, u32>, past_tones: bool }
struct Context { cpu: *const dyn Cpu, seen: UnsafeCell<Seen> }
/// The CPU drops first: its hooks and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, context: Box<Context>, _ram: Backing, stop: u32 }

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let seen = unsafe { &mut *context.seen.get() };
    seen.executed.insert(address as u32);
    seen.instructions += 1;
    let mut bytes = [0; 4];
    if unsafe { &*context.cpu }.read_register(arm::CORE[13], &mut bytes).is_ok() { seen.lowest = seen.lowest.min(u32::from_le_bytes(bytes)); }
}
fn physical(address: u32) -> u32 { if (ALIAS..ALIAS + RAM_BYTES as u32).contains(&address) { address - ALIAS } else { address } }
unsafe fn store(_: Access, address: u64, _: i32, _: i64, data: *mut c_void) {
    let seen = unsafe { &mut *(*data.cast::<Context>()).seen.get() };
    let from = physical(address as u32) & !63;
    seen.written.insert((from, from + 64));
}

/// Stock's colour correction, and what follows its table of tones.
const COLOUR: (u32, u32) = (0xf5_5aec, 0xf5_5e98);
const PAST_TONES: u32 = 0xf5_c220;
/// Its three loads of a tone, `ldrb rN, [r8, r3, lsr #5]`, and the register each fills.
const TONE_LOADS: [(u32, u32); 3] = [(0xf5_5bfc, 10), (0xf5_5c20, 9), (0xf5_5c44, 1)];
/// Within reach of a branch from the loads.
const TONE_STUBS: u32 = 0x1ff_f000;
/// The load with the last tone for every place past the table. The call before it leaves ip and lr free.
fn held_tone(register: u32) -> [u32; 6] {
    // `lsr ip, r3, #5; cmp ip, #4096; movwcs ip, #4095; ldrb rN, [r8, ip]; bx lr`
    [0xe1a0c2a3, 0xe35c0a01, 0x2300cfff, 0xe7d8000c | register << 12, 0xe12fff1e, 0xe1a00000]
}
fn call_to(from: u32, to: u32) -> u32 { 0xeb00_0000 | (to.wrapping_sub(from + 8) >> 2 & 0xff_ffff) }
/// Where the task's planes begin; past here a read is a plane's.
const ALLOCATED: u32 = 0x146_0000;
unsafe fn past_tones(_: Access, address: u64, _: i32, _: i64, data: *mut c_void) {
    if address < u64::from(PAST_TONES) || address >= u64::from(ALLOCATED) { return; }
    let context = unsafe { &*data.cast::<Context>() };
    let mut pc = [0; 4];
    if unsafe { &*context.cpu }.read_register(arm::PC, &mut pc).is_ok() && (COLOUR.0..COLOUR.1).contains(&u32::from_le_bytes(pc)) {
        unsafe { (*context.seen.get()).past_tones = true; }
    }
}

/// The variables of image 4, and the RAM past the images. A load elsewhere finds what the camera's flash holds.
const DATA: [(u32, u32); 2] = [(0x89_ec00, 0xac_a400), (0x10e_0000, STUBS)];
unsafe fn trace(access: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let seen = unsafe { &mut *context.seen.get() };
    let words = (physical(address as u32) & !3..physical(address as u32) + bytes as u32).step_by(4);
    if access == Access::Write { return seen.own.extend(words); }
    for word in words {
        if (BANK..BANK + 0x40_0000).contains(&word) { seen.settings.insert(word); }
        if word != BANK_WORD && DATA.iter().any(|(from, to)| (*from..*to).contains(&word)) && !seen.own.contains(&word) && !seen.supplied.iter().any(|(from, to)| (*from..*to).contains(&word)) {
            let mut pc = [0; 4];
            if unsafe { &*context.cpu }.read_register(arm::PC, &mut pc).is_ok() { seen.unsupplied.entry(word).or_insert(u32::from_le_bytes(pc)); }
        }
    }
}

/// Takes one argument; the second register holds what the caller left there.
const TRACE: u32 = 0x72872c;

/// A stub that appends its first two arguments and its number to the log and answers with a value no caller may use.
fn recorder(number: u32) -> [u32; 13] {
    let second = if number == TRACE { 0xe1a00000 } else { 0xe5831014 };
    [0xe59f2024, 0xe592c000, 0xe082300c, 0xe5830010, second, 0xe59f0014, 0xe5830018, 0xe28cc010, 0xe582c000, 0xe3e000a5, 0xe12fff1e, LOG, number]
}

/// A callback that keeps `bytes` from the address it receives, and logs no argument.
fn keeper(bytes: u8) -> Vec<u32> {
    // `mov r2, #bytes; ldr r1, ANSWER; 1: subs r2, r2, #1; ldrb r3, [r0, r2]; strb r3, [r1, r2]; bne 1b; mov r0, #0; mov r1, #0; b past ANSWER`
    let mut words = vec![0xe3a02000 | u32::from(bytes), 0xe59f1018, 0xe2522001, 0xe7d03002, 0xe7c13002, 0x1afffffb, 0xe3a00000, 0xe3a01000, 0xea000000, ANSWER];
    words.extend(recorder(CALLBACK));
    words
}

struct Images<'a> { message: &'static Message, parent: &'a [u8], configuration: &'a [u8], unit: &'a Elf, stop: u32 }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Lengthened, Owned }
#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }

#[derive(Clone, PartialEq, Eq)]
struct Left { returned: bool, calls: Vec<[u32; 3]>, memory: Vec<Vec<u8>> }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>, observed: bool) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(CHIP_RAM.0), CHIP_RAM.1, 3)?;
        cpu.map_zeroed(u64::from(STUBS), 0x10000, 7)?;
        let context = Box::new(Context { cpu: &raw const *cpu, seen: UnsafeCell::new(Seen { lowest: STACK, ..Seen::default() }) });
        let guest = Self { cpu, context, _ram: ram, stop: if role == Role::Owned { END } else { images.stop } };
        guest.bytes(0, images.parent)?;
        guest.put(BANK_WORD, &[BANK | ALIAS])?;
        if role == Role::Owned {
            for (from, to) in images.message.extents { guest.put(*from, &vec![UNDEFINED; ((to - from) / 4) as usize])?; }
            for (address, bytes) in &images.unit.sections { guest.bytes(*address, bytes)?; }
        } else {
            if let Some(dropped) = images.message.dropped { guest.put(dropped, &[0xe12fff1e])?; }
        }
        if role == Role::Lengthened {
            for ((load, register), stub) in TONE_LOADS.into_iter().zip((TONE_STUBS..).step_by(0x20)) {
                guest.put(stub, &held_tone(register))?;
                guest.put(load, &[call_to(load, stub)])?;
            }
        }
        if let Some(mutation) = mutation { guest.put(mutation.address, &[mutation.word])?; }
        if images.message.answer == 0 { guest.put(CALLBACK, &recorder(CALLBACK))?; } else { guest.put(CALLBACK, &keeper(images.message.answer))?; }
        for (entry, stub) in RECORDED.into_iter().zip((STUBS + 0x80..).step_by(0x40)) {
            guest.put(stub, &recorder(entry))?;
            // `ldr pc, [pc, #-4]`
            guest.put(entry, &[0xe51ff004, stub])?;
        }
        // `ldr r0, [pc]; ldr pc, [pc]` around the words, then `ldr r0, [r0]; bx lr`.
        guest.put(0x743dd8, &[0xe59f_0000, 0xe59f_f000, AGE, STUBS + 0xe08])?;
        guest.put(STUBS + 0xe08, &[0xe590_0000, 0xe12f_ff1e])?;
        guest.put(END, &[0xeafffffe])?;
        if observed {
            let data: *mut c_void = (&raw const *guest.context).cast_mut().cast();
            unsafe { guest.cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: store, data, read: false, write: true, range: HookRange::All }])? };
            if role == Role::Stock && images.message.tones { unsafe { guest.cpu.install_hooks(&[Hook::Memory { callback: past_tones, data, read: true, write: false, range: HookRange::All }])? }; }
        }
        Ok(guest)
    }
    fn bytes(&self, address: u32, bytes: &[u8]) -> Result<()> { Ok(self.cpu.write_memory(u64::from(address), bytes)?) }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> { self.bytes(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>()) }
    fn get(&self, address: u32, bytes: usize) -> Result<Vec<u8>> {
        let mut held = vec![0; bytes];
        self.cpu.read_memory(u64::from(address), &mut held)?;
        Ok(held)
    }
    fn load(&self, message: &Message, call: &[Vec<u8>]) -> Result<()> { message.pieces.iter().zip(call).try_for_each(|(address, bytes)| self.bytes(*address, bytes)) }

    fn call(&self, message: &Message) -> Result<Left> {
        self.put(LOG, &[0; 0x400])?;
        self.put(ANSWER, &[0; 64])?;
        self.bytes(STACK - 0x800, &[0x5a; 0x800])?;
        for (from, to) in message.unlike { self.bytes(*from, &vec![0; (to - from) as usize])?; }
        unsafe { ((*self.context.seen.get()).instructions, (*self.context.seen.get()).past_tones) = (0, false); }
        self.cpu.write_register(arm::CPSR, &0x13u32.to_le_bytes())?;
        for (register, value) in [(13, STACK), (14, END)] { self.cpu.write_register(arm::CORE[register], &value.to_le_bytes())?; }
        let exit = self.cpu.run(Run { begin: u64::from(message.entry), until: Some(u64::from(self.stop)), watchdog_us: 0, instructions: Some(LIMIT) });
        let seen = unsafe { &mut *self.context.seen.get() };
        seen.longest = seen.longest.max(seen.instructions);
        let mut pc = [0; 4];
        self.cpu.read_register(arm::PC, &mut pc)?;
        if u32::from_le_bytes(pc) != self.stop {
            *seen.stops.entry(u32::from_le_bytes(pc)).or_default() += 1;
            if std::env::var_os("STOPS").is_some() && seen.stops.values().sum::<u32>() <= 3 {
                let core: Vec<String> = arm::CORE.iter().map(|register| { let mut word = [0; 4]; let _ = self.cpu.read_register(*register, &mut word); format!("{:x}", u32::from_le_bytes(word)) }).collect();
                eprintln!("STOP {exit:?} {core:?} after {} last {:x?}", seen.instructions, seen.executed.iter().rev().take(3).collect::<Vec<_>>());
            }
        }
        let unset = match message.unset { Some((applies, words)) if applies(self)? => words, _ => &[] };
        let memory = message.compared.iter().chain((message.answer != 0).then_some(&(ANSWER, ANSWER + 256))).map(|(from, to)| {
            let mut bytes = self.get(*from, (to - from) as usize)?;
            for (unlike, end) in message.unlike.iter().chain(unset) { for address in (*unlike).max(*from)..(*end).min(*to) { bytes[(address - from) as usize] = 0; } }
            Ok(bytes)
        }).collect::<Result<_>>()?;
        let log = self.get(LOG, 0x1000)?;
        let word = |at: usize| u32::from_le_bytes(log[at..at + 4].try_into().unwrap());
        let cleans_working_state = |[entry, at, _]: &[u32; 3]| *entry == CLEAN && message.unlike.iter().any(|(from, to)| (*from..*to).contains(&physical(*at)));
        let calls = (0..word(0) as usize / 16).take(200).map(|entry| [0x18, 0x10, 0x14].map(|at| word(16 * entry + at))).filter(|call| !cleans_working_state(call)).collect();
        Ok(Left { returned: exit.is_ok() && u32::from_le_bytes(pc) == self.stop, calls, memory })
    }
}

/// `0xf7a4c8` for a movie: its branch at `0xf7a69c` leaves the level and the last word unset that it hands to `0xf738b8`.
fn without_profile(guest: &Guest) -> Result<bool> {
    let request = guest.get(REQUEST, 0xe4)?;
    Ok(request[0x30..0x34] != [0; 4] && request[0xb8..0xbc] != [1, 0, 0, 0] && request[0xdc] != 1)
}

/// Runs the cases and hands each call's result to `take`, which ends the run by answering false.
type Take<'a> = &'a mut dyn FnMut(String, Left) -> bool;
/// Runs a seed's made-up calls and answers false when `take` ends the run.
type Stream = fn(&Guest, &Images<'_>, &mut Dice, u64, Take<'_>) -> Result<bool>;

const CALLS: u32 = 5;

/// Configuration the measurement reads: change keys, limits, weights, and the owner's areas.
const KEYS: [(u32, u32); 5] = [(0x6399, 0x639e), (0x6423, 0x6499), (0x6499, 0x6540), (0x7c62, 0x7c72), (0x4a07, 0x4a08)];

/// 0 at `0x8e40` takes the white balance weights from the configuration, 1 from `COLOURS`.
fn colours(guest: &Guest, dice: &mut Dice) -> Result<()> {
    guest.bytes(BANK + 0x8e40, &[dice.below(2) as u8])?;
    if dice.once_in(2) { guest.bytes(COLOURS, &(0..256).flat_map(|_| (100 + dice.below(500) as u16).to_le_bytes()).collect::<Vec<_>>())?; }
    Ok(())
}

/// A stream's configuration, the owner's areas and their statistics.
fn surroundings(guest: &Guest, images: &Images<'_>, dice: &mut Dice) -> Result<()> {
    colours(guest, dice)?;
    for (from, to) in KEYS { guest.bytes(BANK + from, &images.configuration[from as usize..to as usize])?; }
    if dice.once_in(2) {
        for (from, to) in KEYS { guest.bytes(BANK + from, &(from..to).map(|_| dice.below(40) as u8).collect::<Vec<_>>())?; }
        guest.bytes(BANK + 0x6497, &[(-(dice.below(60) as i32)) as u8, dice.below(128) as u8])?;
        guest.bytes(BANK + 0x4a07, &[u8::from(!dice.once_in(4))])?;
    }
    let count = if dice.once_in(2) { 0 } else { dice.below(11) };
    let any = dice.of(&[0, 1, 1, 1]);
    guest.put(SELECTION, &[any, count])?;
    guest.put(SELECTION + 0x430, &(0..10).map(|_| dice.below(4)).collect::<Vec<_>>())?;
    guest.put(SELECTION + 0x458, &[dice.below(15)])?;
    guest.put(SELECTION + 0x45c, &(0..20).map(|_| 8 + dice.below(200)).collect::<Vec<_>>())?;
    guest.put(SELECTION + 0x4ac, &[SELECTED_STATISTICS, 320])?;
    let areas: Vec<u32> = (0..10).flat_map(|_| {
        let bits = 8 + dice.below(37);
        [0; 4].map(|_| (u64::from(dice.word()) << 32 | u64::from(dice.word())) >> (64 - bits)).into_iter().flat_map(|sum| [sum as u32, (sum >> 32) as u32]).collect::<Vec<_>>()
    }).collect();
    guest.put(SELECTED_STATISTICS, &areas)
}

fn request(dice: &mut Dice, first: bool) -> [u8; 0xac] {
    let mut bytes = [0; 0xac];
    let mut set = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
    let word = |value: u32| value.to_le_bytes();
    let half = |value: i16| value.to_le_bytes();
    for at in (0..0xac).step_by(4) { set(at, &word(dice.word())); }
    set(0x00, &word(dice.of(&[45, 0, 1, 6, 13, 20, 33, 47])));
    set(0x04, &half(dice.below(4) as i16));
    set(0x08, &word(dice.of(&[45, 0, 2, 7, 14, 21, 34])));
    set(0x0c, &word(if first { dice.of(&[1, 1, 1, 2]) } else if dice.once_in(8) { dice.of(&[1, 2]) } else { 0 }));
    set(0x10, &word(if first { 1 } else { dice.of(&[1, 1, 1, 0, 2]) }));
    set(0x14, &word(dice.of(&[0, 1, 1, 2])));
    set(0x18, &word(dice.of(&[0, 2, 3, 4, 5, 6, 15, 16, 17, 19, 22, 23, 24, 25, 26, 27])));
    set(0x1c, &half(dice.around(500, 300)));
    set(0x20, &word(dice.below(3)));
    set(0x24, &half(dice.around(0, 400)));
    set(0x30, &word(dice.below(8)));
    set(0x40, &word(dice.of(&[48, 24, 96, 60])));
    set(0x44, &word(dice.of(&[153, 76, 50, 102])));
    set(0x5c, &word(STATISTICS));
    set(0x64, &word(4096));
    set(0x6c, &[dice.of(&[2, 0, 1, 3, 4, 7, 11])]);
    set(0x74, &word(dice.below(20)));
    set(0x7c, &word(dice.of(&[0, 0, 1, 2])));
    set(0x80, &half(dice.around(0, 200)));
    set(0x82, &half(dice.around(0, 200)));
    set(0x84, &half(if dice.once_in(2) { 0 } else { dice.around(100, 300) }));
    set(0x86, &half(if dice.once_in(2) { 0 } else { dice.around(100, 300) }));
    for at in (0x88..0x94).step_by(2) { set(at, &half(200 + dice.below(400) as i16)); }
    for at in [0x94, 0x98, 0x9c] { set(at, &word(dice.of(&[0, 1, 2]))); }
    // Stock's tables hold seven places of the focus window.
    for at in [0xa0, 0xa4] { set(at, &word(dice.below(7))); }
    set(0xa8, &word(if dice.once_in(12) { 0 } else { CALLBACK }));
    bytes
}

fn measurements(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    surroundings(guest, images, dice)?;
    // What a start clears: the histories from their first row on, and `0x3d01`'s results.
    guest.bytes(HISTORIES.0, &(HISTORIES.0..HISTORIES.1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    guest.bytes(SELECTED_SLOT, &[0, dice.below(13) as u8])?;
    guest.bytes(RESULTS.0, &(RESULTS.0..RESULTS.1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    for call in 0..CALLS {
        guest.bytes(REQUEST, &request(dice, call == 0))?;
        if !dice.once_in(4) { statistics(guest, STATISTICS, dice)?; }
        if !take(format!("stream {seed}, call {call}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

fn statistics(guest: &Guest, address: u32, dice: &mut Dice) -> Result<()> {
    let bits = 4 + dice.below(24);
    let scale = 1 + dice.below(1 << bits);
    guest.put(address, &(0..1024).map(|_| if dice.once_in(100) { 0 } else { dice.word() % scale }).collect::<Vec<_>>())
}

/// The rows of stock's program table.
const PROGRAMS: u32 = 213;

/// A recorded call with other request fields, histories and planes, and with a made-up block of faces: the emulator
/// shows none.
fn evaluations(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    guest.bytes(BANK + 0x6394, &[dice.word() as u8])?;
    let settings = guest.get(BANK + COLOUR_WEIGHTS.0, (COLOUR_WEIGHTS.1 - COLOUR_WEIGHTS.0) as usize)?;
    if dice.once_in(3) { for (from, to) in KEYS { guest.bytes(BANK + from, &(from..to).map(|_| dice.below(40) as u8).collect::<Vec<_>>())?; } }
    guest.bytes(BANK + COLOUR_WEIGHTS.0, &settings)?;
    guest.put(CONTRAST.callback, &[if dice.once_in(12) { 0 } else { CALLBACK }])?;
    guest.bytes(BANK + HIGHLIGHT_KEYS.0, &(HIGHLIGHT_KEYS.0..HIGHLIGHT_KEYS.1).map(|_| dice.below(30) as u8).collect::<Vec<_>>())?;
    guest.bytes(OWN_ENTRIES.0, &(OWN_ENTRIES.0..OWN_ENTRIES.1).map(|at| dice.below(if at % 2 == 0 { 8 } else { 3 }) as u8).collect::<Vec<_>>())?;
    let recorded = guest.get(REQUEST, 0xe4)?;
    let (middle, reach) = (dice.below(700) as i32 - 400, dice.of(&[5, 60, 300]));
    // Within the measured range: stock's colour table has no end check.
    let levels = |dice: &mut Dice, count: u32| (0..count).flat_map(|_| dice.around(middle, reach).clamp(-350, 250).to_le_bytes()).collect::<Vec<_>>();
    guest.bytes(CHIP_PLANES, &levels(dice, 4 * 12 * 256))?;
    guest.bytes(HISTORIES.0, &levels(dice, 12 * 14))?;
    let slots = 1 + dice.below(12);
    guest.bytes(HISTORY_SLOT, &[dice.below(slots) as u8, slots as u8])?;
    let selected_slots = 1 + dice.below(12);
    guest.bytes(SELECTED_SLOT, &[dice.below(selected_slots) as u8, selected_slots as u8])?;
    guest.bytes(SELECTED_SLOT + 2, &levels(dice, 12))?;
    guest.put(SELECTION, &[dice.below(2), dice.below(11)])?;
    guest.put(SELECTED_LEVELS_AT, &[SELECTED_LEVELS])?;
    guest.bytes(SELECTED_LEVELS, &levels(dice, 10))?;
    for profile in [0x171_7b80, 0x171_7f78] {
        guest.put(profile + 0x78, &[u32::from(dice.once_in(3))])?;
        guest.put(profile + 0xa8 + 0x28, &[dice.below(2)])?;
    }
    guest.put(FRAME_MODE, &[dice.below(31)])?;
    if !dice.once_in(4) {
        guest.bytes(TIME_COUNT, &[EXPOSURE_TIMES as u8])?;
        let step = dice.of(&[20, 33, 50]);
        for frame in 0..3 {
            let first = dice.below(8);
            let last = first + dice.below(EXPOSURE_TIMES - first);
            for (tables, time) in [(FIRST_TIMES, first), (LAST_TIMES, last)] { for table in tables { guest.bytes(table + frame, &[time as u8])?; } }
            let base = dice.around(-200, 200);
            guest.bytes(LENS_TABLE + 2 * EXPOSURE_TIMES * frame, &(0..EXPOSURE_TIMES as i16).flat_map(|time| (base + step * time).to_le_bytes()).collect::<Vec<_>>())?;
        }
    }
    for call in 0..CALLS {
        let mut request = recorded.clone();
        let mut set = |at: usize, value: &[u8]| request[at..at + value.len()].copy_from_slice(value);
        let (word, half) = (|value: u32| value.to_le_bytes(), |value: i16| value.to_le_bytes());
        set(0x00, &word(u32::from(call == 0 || dice.once_in(4))));
        set(0x04, &word(dice.of(&[0, 11, 44, 45, 46, 47, 54, 56])));
        // Every recorded call has time 0 in all of these.
        for at in [0x34, 0x44, 0xe0] {
            let times = if dice.once_in(4) { 2 * EXPOSURE_TIMES } else { EXPOSURE_TIMES };
            set(at, &word(dice.below(times)));
        }
        set(0xc8, &word(dice.of(&[0, 0, 1, 2])));
        set(0xcc, &word(dice.of(&[0, 0, 1, 2])));
        set(0x6c, &half(dice.of(&[0, 600, 200, 1200])));
        set(0x1c, &word(dice.of(&[0, 0, 1, 2])));
        set(0x28, &half(dice.of(&[0, 0, -100, 100])));
        set(0x5a, &[dice.below(4) as u8]);
        set(0x8c, &word(dice.of(&[0, 0, 1, 2])));
        set(0xdd, &[dice.below(5) as u8]);
        set(0x26, &half(dice.of(&[0, 0, 33, 67, 100, 133, 167, 200, -33, -67, -100, -133, -167, -200, 300, -300])));
        set(0x30, &word(u32::from(dice.once_in(5))));
        set(0x38, &half(dice.around(100, 500)));
        set(0x3a, &half(dice.below(4) as i16));
        set(0x3c, &half(dice.of(&[20, 0, 50])));
        set(0x3e, &half(dice.of(&[200, 100, 30])));
        set(0x40, &[dice.of(&[100, 50, 25])]);
        set(0x4c, &word(dice.of(&[3, 2, 1, 4])));
        set(0x54, &half(dice.around(0, 200)));
        set(0x56, &half(if dice.once_in(2) { 0 } else { dice.around(0, 200) }));
        set(0x58, &half(dice.of(&[0, 0, 100, 200])));
        set(0x60, &word(dice.below(2)));
        set(0x68, &word(dice.below(31)));
        set(0x80, &word(u32::from(dice.once_in(6))));
        set(0x84, &half(dice.around(0, 100)));
        set(0x88, &word(u32::from(dice.once_in(3))));
        set(0x94, &word(u32::from(dice.once_in(4))));
        set(0xb0, &word(if dice.once_in(2) { dice.of(&[0, 76, 147]) } else { dice.below(PROGRAMS) }));
        for at in [0xb8, 0xd4] { set(at, &word(dice.below(2))); }
        let pressed = dice.once_in(3);
        set(0xdc, &[u8::from(pressed)]);
        // A half press brings its profile, that one's adjustment and the table of its own.
        if pressed { for (at, address) in [(0xbc, 0x4171_7b80), (0xc0, 0x4171_7c28), (0xc4, 0x4171_7d54)] { set(at, &word(address)); } }
        guest.bytes(REQUEST, &request)?;
        guest.bytes(CHANGED_FRAMES, &[dice.below(4) as u8, 0, dice.below(4) as u8, 0])?;
        for (address, bytes) in [(EVALUATION_ANSWER, 0x114), (ENTRIES, 0x58)] { guest.bytes(address, &(0..bytes).map(|_| dice.word() as u8).collect::<Vec<_>>())?; }
        for (from, to) in EVALUATED { guest.bytes(from, &(from..to).map(|_| dice.word() as u8).collect::<Vec<_>>())?; }
        // How often it searched, and whether either end held it.
        guest.put(EVALUATION_ANSWER + 0xac, &[u32::from(dice.once_in(3))])?;
        guest.put(EVALUATION_ANSWER + 0xd4, &[u32::from(dice.once_in(5)), u32::from(dice.once_in(5))])?;
        if dice.once_in(3) { guest.put(EVALUATION_BOUNDS, &[dice.below(2), dice.below(EXPOSURE_TIMES), dice.below(EXPOSURE_TIMES)])?; }
        if !take(format!("stream {seed}, call {call}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

fn balances(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    let mut request = [0u8; 0x80];
    let mut set = |at: usize, value: &[u8]| request[at..at + value.len()].copy_from_slice(value);
    for at in (0..0x80).step_by(4) { set(at, &dice.word().to_le_bytes()); }
    let half = |value: i16| value.to_le_bytes();
    let words = [(0x00, u32::from(!dice.once_in(20))), (0x0c, dice.of(&[45, 0, 1, 6, 13, 20, 33, 47])), (0x1c, dice.below(20)), (0x24, dice.below(EXPOSURE_TIMES)), (0x2c, dice.below(20)), (0x30, dice.below(3)),
        (0x34, dice.of(&[48, 24, 96])), (0x38, dice.of(&[153, 76, 102])), (0x3c, dice.of(&[48, 24, 96])), (0x40, dice.of(&[153, 76, 102])),
        (0x58, SUMS), (0x64, 100 + dice.below(60)), (0x68, dice.of(&[0, 1, 2])), (0x74, AREAS), (0x7c, if dice.once_in(12) { 0 } else { CALLBACK })];
    for (at, value) in words { set(at, &value.to_le_bytes()); }
    set(0x28, &half(dice.around(0, 200)));
    set(0x2a, &half(if dice.once_in(2) { 0 } else { dice.around(100, 300) }));
    set(0x48, &half(dice.of(&[256, 256, 64, 1, 0])));
    for at in [0x70, 0x72] { set(at, &half(dice.around(0, 300))); }
    let (bits, tint) = (8 + dice.below(18), [0; 3].map(|_| 40 + dice.below(120)));
    let cells: Vec<u32> = (0..256).map(|_| if dice.once_in(100) { 0 } else { (1 << bits) + dice.below(1 << bits) }).collect();
    let sums: Vec<u32> = [0, 1, 2, 1].into_iter().flat_map(|colour| cells.iter().map(move |cell| (u64::from(*cell) * u64::from(tint[colour]) / 100) as u32)).collect();
    guest.put(SUMS, &sums)?;
    let middle = dice.below(1400) as i32 - 200;
    let areas: Vec<u8> = (0..64).flat_map(|_| dice.around(middle, 250).to_le_bytes()).collect();
    guest.bytes(AREAS, &areas)?;
    guest.bytes(BANK + 0x8067, &[dice.below(2) as u8])?;
    colours(guest, dice)?;
    guest.bytes(BALANCE_STATE + SETTINGS.0, &(SETTINGS.0..SETTINGS.1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    for step in [1, 2, 3, dice.below(6) as u8] {
        request[4] = step;
        guest.bytes(REQUEST, &request)?;
        if !take(format!("stream {seed}, step {step}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

/// Where a made-up frame has its faces: their sizes, then their sums.
const MADE_UP_FACES: u32 = 0x5ff1_0000;
/// The gains for red and blue, by feature.
const GAINS: (u32, u32) = (0x82c8, 0x82ce);
const FEATURES: u32 = 36;

/// A half press: a first frame, then further ones, each over the levels and classes of those before.
fn exposures(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    colours(guest, dice)?;
    guest.bytes(BANK + GAINS.0, &(GAINS.0..GAINS.1).map(|_| dice.of(&[128, 128, 100, 160, 255])).collect::<Vec<_>>())?;
    let recorded = guest.get(RECEIVED + 0xc, 0xec)?;
    let statistics = u32::from_le_bytes(recorded[0x14..0x18].try_into().unwrap());
    let feature = dice.below(FEATURES);
    // Stock counts in the low half, but looks for faces in the whole word.
    let faces = if dice.once_in(2) { 0 } else if dice.once_in(12) { 0x1_0000 } else { dice.below(11) };
    let bits = 4 + dice.below(24);
    guest.bytes(LEVELS.0, &(0..0x850).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
    for (at, count) in [(LEVELS.0 + 0x850, 256), (FACE_CLASSES, 10)] { guest.bytes(at, &(0..count).map(|_| dice.below(3) as u8).collect::<Vec<_>>())?; }
    let mut exposure = dice.around(300, 300);
    for call in 0..CALLS {
        let mut payload = recorded.clone();
        let mut set = |at: usize, value: &[u8]| payload[at..at + value.len()].copy_from_slice(value);
        let (word, half) = (|value: u32| value.to_le_bytes(), |value: i16| value.to_le_bytes());
        let lower = if dice.once_in(4) { i16::MIN } else { exposure };
        exposure = dice.around(300, 300);
        let highest = dice.of(&[200, 100, 0]);
        set(0x00, &word(if dice.once_in(12) { 0 } else { CALLBACK }));
        set(0x04, &word(dice.below(8)));
        for (at, side) in [(0x08, 200), (0x0a, 40)] { set(at, &half(1 + dice.below(side) as i16)); }
        let rate = 100 + dice.below(2000);
        for (at, share) in [(0x20, 10), (0x24, 1), (0x28, 2), (0x2c, 1)] { set(at, &word(rate * share)); }
        set(0x30, &word(dice.of(&[0, 0, 1, 2])));
        set(0x34, &half(exposure));
        set(0x36, &half(lower));
        set(0x38, &half(highest));
        set(0x3a, &half(dice.of(&[-300, -100, 0])));
        set(0x3c, &half(dice.of(&[250, 150])));
        set(0x3e, &half(dice.of(&[-900, -600, -50])));
        set(0x40, &word(if call == 0 { 0 } else { dice.below(5) }));
        set(0x44, &word(dice.of(&[0, 0, 0, 1])));
        for (at, value) in [(0x50, faces), (0x54, MADE_UP_FACES), (0x58, MADE_UP_FACES + 0x100), (0x64, feature)] { set(at, &word(value)); }
        for at in [0x5c, 0x5e, 0x60] { set(at, &half(dice.of(&[256, 300, 567, 1000]) + dice.below(50) as i16)); }
        guest.bytes(RECEIVED + 0xc, &payload)?;
        guest.put(statistics, &(0..1024).map(|_| if dice.once_in(60) { 0 } else { dice.word() % (1 << bits) }).collect::<Vec<_>>())?;
        guest.put(MADE_UP_FACES, &(0..20).map(|_| 1 + dice.below(400)).collect::<Vec<_>>())?;
        guest.put(MADE_UP_FACES + 0x100, &(0..40).flat_map(|_| if dice.once_in(12) { [0, 0] } else { [dice.word() >> dice.below(20), if dice.once_in(3) { dice.below(200) } else { 0 }] }).collect::<Vec<_>>())?;
        if !take(format!("stream {seed}, call {call}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

/// A shot's reading over frames whose cells spread over the whole of the ranges.
fn lights(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    colours(guest, dice)?;
    let recorded = guest.get(RECEIVED + 0xc, 0xec)?;
    let statistics = u32::from_le_bytes(recorded[0x4..0x8].try_into().unwrap());
    for (from, to) in LIGHT_KEYS { guest.bytes(BANK + from, &images.configuration[from as usize..to as usize])?; }
    if !dice.once_in(3) {
        guest.bytes(BANK + LIGHT_KEYS[0].0, &(LIGHT_KEYS[0].0..LIGHT_KEYS[0].1).map(|_| dice.word() as u8).collect::<Vec<_>>())?;
        guest.bytes(BANK + TONE_CURVE.0, &[dice.below(TONE_CURVE.1) as u8])?;
        guest.bytes(BANK + LIGHT_KEYS[3].0, &dice.around(0, 1200).to_le_bytes())?;
    }
    for _ in 0..CALLS {
        let mut payload = recorded.clone();
        let mut set = |at: usize, value: &[u8]| payload[at..at + value.len()].copy_from_slice(value);
        let (word, half) = (|value: u32| value.to_le_bytes(), |value: i16| value.to_le_bytes());
        let size = [1 + dice.below(60), 1 + dice.below(2000)];
        set(0x00, &word(if dice.once_in(12) { 0 } else { CALLBACK }));
        set(0x08, &word(if dice.once_in(12) { 1 + dice.below(3) } else { 0 }));
        set(0x0c, &half(dice.around(100, 250)));
        set(0x0e, &half(if dice.once_in(4) { dice.around(0, 250) } else { dice.of(&[-200, -167, -133, -100, -67, -33, 0, 33, 67, 100, 133, 167, 200]) }));
        set(0x10, &half(dice.around(300, 1500)));
        set(0x14, &word(dice.below(3)));
        set(0x18, &half(dice.of(&[0, 600, -300])));
        for (at, side) in [(0x1c, size[0]), (0x20, size[1])] { set(at, &word(side)); }
        set(0x28, &word(dice.below(16).wrapping_sub(2)));
        set(0x2c, &word(dice.below(3)));
        guest.bytes(RECEIVED + 0xc, &payload)?;
        // With a weight of 1 a mean of 0x4000 fills a sample.
        let full = u64::from(size[0] * size[1]) << 12;
        let share = 1 + dice.below(16);
        guest.put(statistics, &(0..1024).map(|_| if dice.once_in(60) { dice.word() } else { (full * u64::from(dice.word() >> 16) * u64::from(share) >> 20) as u32 }).collect::<Vec<_>>())?;
        if !take(format!("stream {seed}, {size:?}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

/// Settings of the corrections: weights, corrections, faces, highlights, steps of the range. The wanted means are places in
/// stock's tables and stay.
const CORRECTION_KEYS: [(u32, u32); 7] = [(0x6394, 0x6395), (0x64bc, 0x6535), (0x6537, 0x6538), (0x653a, 0x65c4), (0x6601, 0x6865), (0x4a00, 0x4a3d), (0x7401, 0x74a6)];
const TARGET_COUNT: u32 = 0x4a23;
const PRESS_FACES: u32 = 0x5ff1_0000;

/// From how many whole stops above a face a cell counts, and up to how many: close enough together for cells beyond both.
const HIGHLIGHTS: u32 = 0x749f;
fn highlights(guest: &Guest, dice: &mut Dice) -> Result<()> {
    if dice.once_in(2) { guest.bytes(BANK + HIGHLIGHTS, &[dice.below(3) as u8, 1 + dice.below(4) as u8])?; }
    Ok(())
}

/// A half press's levels, with and without faces, in each way of metering and each program.
fn corrections(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    let recorded = guest.get(RECEIVED + 0xc, 0xec)?;
    for (from, to) in CORRECTION_KEYS { guest.bytes(BANK + from, &images.configuration[from as usize..to as usize])?; }
    if !dice.once_in(3) {
        for (from, to) in CORRECTION_KEYS { if !dice.once_in(3) { guest.bytes(BANK + from, &(from..to).map(|_| if dice.once_in(6) { dice.word() as u8 } else { dice.below(40) as u8 }).collect::<Vec<_>>())?; } }
        highlights(guest, dice)?;
        guest.bytes(BANK + TARGET_COUNT, &[dice.below(3) as u8])?;
        guest.bytes(BANK + TARGET_COUNT + 1, &[0; 8].map(|_| dice.below(12) as u8))?;
        for shift in [0x656d, 0x656f] { guest.bytes(BANK + shift, &dice.around(0, 60).to_le_bytes())?; }
        // The coloured cells' hue in degrees, and how many cells near full scale start and complete their correction.
        let least = dice.below(300);
        for (at, hue) in [(0x654b, least + dice.below(200)), (0x654d, least)] { guest.bytes(BANK + at, &(hue as u16).to_le_bytes())?; }
        for choice in [0x6567, 0x6584] { guest.bytes(BANK + choice, &[dice.below(2) as u8])?; }
        let fewest = dice.below(60);
        guest.bytes(BANK + 0x65b9, &[fewest as u8, (fewest + dice.below(196)) as u8])?;
        // Tenths of a stop, two bytes each.
        guest.bytes(BANK + 0x6601, &(0..0x113).flat_map(|_| dice.around(0, 60).to_le_bytes()).collect::<Vec<_>>())?;
    }
    for call in 0..CALLS {
        let mut payload = recorded.clone();
        let mut set = |at: usize, value: &[u8]| payload[at..at + value.len()].copy_from_slice(value);
        let (word, half) = (|value: u32| value.to_le_bytes(), |value: i16| value.to_le_bytes());
        let faces = if dice.once_in(2) { 0 } else { dice.below(11) };
        let wide = dice.below(2);
        set(0x00, &word(if dice.once_in(12) { 0 } else { CALLBACK }));
        set(0x04, &word(dice.of(&[0, 0, 0, 0, 1, 2])));
        set(0x08, &word(u32::from(dice.once_in(5))));
        let follows = dice.below(2);
        // With the faces' level stock looks the program up in a table that has no end check.
        set(0x0c, &word(if follows == 0 { dice.below(0x38) } else { dice.of(&[45, 46, 47]) }));
        set(0x7c, &word(follows));
        set(0x14, &word(dice.below(12)));
        set(0x2c, &word(if dice.once_in(2) { 0 } else { dice.below(16) }));
        set(0x34, &word(100 * (1 + dice.below(300))));
        set(0x38, &word(1 + dice.below(400)));
        set(0x5c, &half(dice.around(500, 400)));
        set(0x60, &half(dice.around(500, 400)));
        set(0x64, &word(dice.of(&[0x64bc, 0x64bc, 0x7c62])));
        set(0x68, &half(dice.of(&[100, 50, 0, 200])));
        let middle = dice.around(100, 300);
        let reach = dice.of(&[0, 5, 60, 200, 300]);
        let near = middle + reach as i16 + dice.around(0, 150);
        set(0x6a, &half(dice.of(&[2500, near, -600])));
        for at in [0x6c, 0x70] { set(at, &word(dice.below(if wide == 0 { 8 } else { 7 }))); }
        set(0xa0, &word(wide));
        for at in [0x74, 0x78, 0x88] { set(at, &word(dice.below(2))); }
        for (at, value) in [(0x80, PRESS_FACES), (0x84, PRESS_FACES + 0x800)] { set(at, &word(value)); }
        guest.bytes(RECEIVED + 0xc, &payload)?;
        guest.put(RECEIVED + 0xc0, &[0])?;
        guest.put(PRESS_FACES, &[faces])?;
        guest.put(PRESS_FACES + 0x810, &[if dice.once_in(10) { 0 } else { 1 + dice.below(640) }, 1 + dice.below(480)])?;
        for face in 0..10 { guest.put(PRESS_FACES + 0x68 * face + 0xc, &[dice.below(300), dice.below(300)])?; }
        // Most frames stay within stock's table of tones, 2.5 stops above the scene's level.
        let ceiling = if dice.once_in(6) { 1000 } else { 120 };
        let planes: Vec<u8> = (0..4).flat_map(|plane| {
            let own = i32::from(middle) + if plane == 0 { 0 } else { i32::from(dice.around(0, 80)) };
            (0..256).flat_map(|_| dice.around(own, reach).min(middle.saturating_add(ceiling)).to_le_bytes()).collect::<Vec<_>>()
        }).collect();
        guest.bytes(PRESS_PLANES, &planes)?;
        guest.bytes(PRESS_FACE_LEVELS, &(0..10).flat_map(|_| dice.around(i32::from(middle), 200).to_le_bytes()).collect::<Vec<_>>())?;
        if !take(format!("stream {seed}, call {call}, {faces} faces"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

/// Live view's evaluations with the settings of the programs and the faces varied too.
fn live_corrections(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    for (from, to) in [(0x6601, 0x6865), (0x7401, 0x74a6)] { guest.bytes(BANK + from, &images.configuration[from as usize..to as usize])?; }
    if !dice.once_in(3) {
        guest.bytes(BANK + 0x6601, &(0..0x113).flat_map(|_| dice.around(0, 60).to_le_bytes()).collect::<Vec<_>>())?;
        guest.bytes(BANK + 0x7401, &(0x7401..0x74a6).map(|_| if dice.once_in(6) { dice.word() as u8 } else { dice.below(40) as u8 }).collect::<Vec<_>>())?;
        highlights(guest, dice)?;
    }
    // Each kind of coloured cell: its value and its saturation or hue, most and least; then whether the program corrects.
    for (from, to) in [(0x653b, 0x653f), (0x6543, 0x6547), (0x654b, 0x6551), (0x6567, 0x6568)] { guest.bytes(BANK + from, &images.configuration[from as usize..to as usize])?; }
    if !dice.once_in(3) {
        for at in [0x653b, 0x653d, 0x6543, 0x6545, 0x654f] { let least = dice.below(60); guest.bytes(BANK + at, &[(least + dice.below(70)) as u8, least as u8])?; }
        let least = dice.below(300);
        for (at, hue) in [(0x654b, least + dice.below(200)), (0x654d, least)] { guest.bytes(BANK + at, &(hue as u16).to_le_bytes())?; }
        guest.bytes(BANK + 0x6567, &[dice.below(2) as u8])?;
        guest.bytes(LENS + 9, &[dice.below(2) as u8])?;
    }
    evaluations(guest, images, dice, seed, take)
}

/// Frames whose middle has a colour of its own, below, within and above the bounds.
fn white_balances(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    colours(guest, dice)?;
    let recorded = guest.get(RECEIVED + 0xc, 0xec)?;
    let statistics = 0x5ffb_6120;
    guest.bytes(BANK + BALANCE_KEYS.0, &images.configuration[BALANCE_KEYS.0 as usize..BALANCE_KEYS.1 as usize])?;
    let made_up = !dice.once_in(3);
    if made_up {
        // Least and most by colour, green's weight, least and most weights.
        for at in 0..3 { guest.bytes(BANK + 0x7ca8 + 2 * at, &(1 + dice.below(300) as u16).to_le_bytes())?; }
        for at in 0..3 { guest.bytes(BANK + 0x7cae + 2 * at, &(500 + dice.below(4000) as u16).to_le_bytes())?; }
        guest.bytes(BANK + 0x7cb6, &(100 + dice.below(400) as u16).to_le_bytes())?;
        for at in [0x7cb4, 0x7cb8] { guest.bytes(BANK + at, &(dice.below(400) as u16).to_le_bytes())?; }
        for at in [0x7cba, 0x7cbe] { guest.bytes(BANK + at, &(300 + dice.below(2000) as u16).to_le_bytes())?; }
    }
    for _ in 0..CALLS {
        let mut payload = recorded.clone();
        let mut set = |at: usize, value: &[u8]| payload[at..at + value.len()].copy_from_slice(value);
        let word = |value: u32| value.to_le_bytes();
        let size = [1 + dice.below(60), 1 + dice.below(2000)];
        set(0x00, &word(if dice.once_in(12) { 0 } else { CALLBACK }));
        set(0x04, &word(dice.word()));
        set(0x08, &word(statistics));
        set(0x0c, &dice.of(&[0i16, 600, -300]).to_le_bytes());
        for (at, side) in [(0x10, size[0]), (0x14, size[1])] { set(at, &word(side)); }
        guest.bytes(RECEIVED + 0xc, &payload)?;
        // A level of 1 takes this much per cell.
        let one = u64::from((size[0] * size[1] / 4).max(1));
        let middle = 1 << dice.below(13);
        let planes: Vec<u32> = (0..4).flat_map(|_| {
            let level = middle + dice.below(2 * middle);
            (0..256).map(|_| (one * u64::from(level) * u64::from(900 + dice.below(200)) / 1000) as u32).collect::<Vec<_>>()
        }).collect();
        guest.put(statistics, &planes)?;
        if !take(format!("stream {seed}, {size:?}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

/// Milliseconds since a tick, for stock's `0x743dd8`.
const AGE: u32 = STUBS + 0xe00;

/// The balance's settings as the owner has them, or some of them shifted or drawn anew.
fn balance_settings(guest: &Guest, images: &Images<'_>, dice: &mut Dice) -> Result<()> {
    let own = |(from, to): (u32, u32)| &images.configuration[from as usize..to as usize];
    for range in SHOT_KEYS { guest.bytes(BANK + range.0, own(range))?; }
    // Which of stock's 24 sets of weights an output takes, and switches.
    let classes = [0x7cc2, 0x7cc3, 0x7cc4, 0x7cc5, 0x7cc6, 0x7cc7, 0x7e7d, 0x7e7e, 0x8302, 0x8303, 0x833a, 0x833b, 0x7e52, 0x7e53, 0x8450, 0x8451, 0x8456, 0x8457];
    let switches = [(0x791a, 2), (0x791b, 2), (0x7e79, 2), (0x7e7a, 2), (0x4a20, 2), (0x844b, 2), (0x7cce, 2), (0x7ccf, 2), (0x8449, 2), (0x844a, 2), (0x8052, 3), (0x805c, 4)];
    if !dice.once_in(3) {
        for range in SHOT_KEYS {
            if dice.once_in(2) { continue; }
            let reach = dice.of(&[1, 3, 12]);
            let shifted: Vec<u8> = own(range).iter().map(|value| if dice.once_in(3) { (i32::from(*value) + i32::from(dice.around(0, reach))).clamp(1, 255) as u8 } else { *value }).collect();
            guest.bytes(BANK + range.0, &shifted)?;
        }
        for at in classes { guest.bytes(BANK + at, &[if dice.once_in(4) { 0 } else { dice.below(24) as u8 }])?; }
        for (at, end) in switches { guest.bytes(BANK + at, &[dice.below(end) as u8])?; }
        for at in (0x7f90..0x7f95).chain(0x8068..0x806d).chain(0x794c..0x7950).chain([0xb0]) { guest.bytes(BANK + at, &[dice.word() as u8])?; }
        // Where parts are drawn to the curve, how near, how much, and for how long after the marks.
        guest.bytes(BANK + 0x8053, &[80 + dice.below(80) as u8, 60 + dice.below(80) as u8])?;
        for at in [0x8055, 0x8057] { guest.bytes(BANK + at, &(dice.below(400) as u16).to_le_bytes())?; }
        guest.bytes(BANK + 0x8059, &[dice.below(160) as u8])?;
        guest.bytes(BANK + 0x805a, &(dice.below(3000) as u16).to_le_bytes())?;
    }
    guest.put(AGE, &[dice.below(4000)])
}

/// Shots of one half press: programs, flash and light, over a frame whose parts scatter around one colour.
fn shots(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    colours(guest, dice)?;
    let recorded = guest.get(RECEIVED + 0xc, 0xec)?;
    let statistics = u32::from_le_bytes(recorded[0x6c..0x70].try_into().unwrap());
    // Which movie the frame's question was for: stock never sets it.
    guest.put(SHOT_STATE + 0x10c + 0x7c, &[dice.below(6)])?;
    for _ in 0..CALLS {
        balance_settings(guest, images, dice)?;
        let mut payload = recorded.clone();
        // The callback comes before the request.
        let mut set = |at: usize, value: &[u8]| payload[at + 4..at + 4 + value.len()].copy_from_slice(value);
        let (word, half) = (|value: u32| value.to_le_bytes(), |value: i16| value.to_le_bytes());
        let mode = if dice.once_in(2) { dice.of(&[0, 0, 0x1c, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f, 0x39, 0x19]) } else { dice.below(0x3b) };
        let size = [1 + dice.below(60), 1 + dice.below(60)];
        let words = [(0x04, mode), (0x08, dice.below(15)), (0x10, dice.below(2)), (0x18, dice.below(15)), (0x24, dice.below(6)), (0x3c, dice.below(6)), (0x40, dice.of(&[1, 3, 0, 2])), (0x44, dice.of(&[0, 0, 0, 1, 1, 2, 3, 4])),
            (0x48, dice.below(4)), (0x58, dice.below(8)), (0x70, size[0]), (0x74, size[1]), (0x84, dice.below(3)), (0x88, dice.below(2)), (0x8c, dice.below(6)), (0x90, dice.below(7)), (0xa8, dice.below(2)), (0xac, dice.below(4)),
            (0xd0, dice.below(2)), (0xd4, dice.of(&[0x25, 0x28, 0, 1])), (0xd8, 0)];
        for (at, value) in words { set(at, &word(value)); }
        set(0x14, &half(dice.of(&[0, 0, 1, 2])));
        let fixed = dice.once_in(2);
        for at in [0x1c, 0x1e, 0x20] { set(at, &half(if fixed { 1 + dice.below(900) as i16 } else { dice.below(3) as i16 })); }
        set(0x2c, &half(dice.of(&[0, 0, 1, 2, 3])));
        for at in [0x2e, 0x30, 0x32, 0x34, 0x6c, 0x6e] { set(at, &half(dice.around(400, 600))); }
        for at in [0x36, 0x38, 0x4c, 0x4e, 0x50, 0x52, 0x54, 0x94, 0x96, 0x98, 0xa6, 0xb0, 0xcc, 0xce] { set(at, &half(dice.around(100, 500))); }
        if dice.once_in(2) { set(0x54, &half(0)); }
        for at in (0x9a..0xa6).step_by(2) { set(at, &half(dice.around(0, 500))); }
        set(0xb2, &[dice.below(101) as u8]);
        let light = 1 << dice.below(24);
        for at in (0xb4..0xcc).step_by(4) { set(at, &word(if dice.once_in(12) { 0 } else { light + dice.below(2 * light) })); }
        guest.bytes(RECEIVED + 0xc, &payload)?;
        guest.put(RECEIVED + 0xc, &[if dice.once_in(12) { 0 } else { CALLBACK }])?;
        guest.put(SHOT_STATE + 0x2c10, &[dice.of(&[3, 3, 3, 0, 1, 2])])?;
        let marked = 1 + dice.below(4);
        guest.bytes(SHOT_STATE + 0x2c14, &(0..300).map(|_| if dice.once_in(marked) { 0xa0 | dice.below(32) as u8 } else { dice.word() as u8 }).collect::<Vec<_>>())?;
        guest.put(statistics, &scattered(dice, size[0] * size[1]))?;
        if !take(format!("stream {seed}, mode {mode:#x}"), guest.call(images.message)?) { return Ok(false); }
    }
    Ok(true)
}

/// Four planes whose parts of two by two cells have a brightness and a colour of their own around the frame's.
fn scattered(dice: &mut Dice, size: u32) -> Vec<u32> {
    let bits = 2 + dice.below(12);
    let (red, blue) = (30 + dice.below(190) as i32, 30 + dice.below(190) as i32);
    let reach = dice.of(&[0, 10, 40, 100]);
    let mut planes = vec![0; 1024];
    for part in 0..64 {
        let green = u64::from(size) * u64::from((1 << bits) + dice.below(3 << bits));
        // About what stock's weights make of a neutral part.
        let shares = [i32::from(dice.around(red, reach)) * 60, 10_000, i32::from(dice.around(blue, reach)) * 45, 10_000].map(|share| share.max(0) as u64);
        for cell in [0, 1, 16, 17] {
            for (plane, share) in shares.into_iter().enumerate() { planes[256 * plane + (part / 8 * 32 + part % 8 * 2 + cell) as usize] = if dice.once_in(400) { 0 } else { (green * share * u64::from(95 + dice.below(10)) / 4_000_000) as u32 }; }
        }
    }
    planes
}

fn live_balances(guest: &Guest, images: &Images<'_>, dice: &mut Dice, seed: u64, take: Take<'_>) -> Result<bool> {
    balance_settings(guest, images, dice)?;
    balances(guest, images, dice, seed, take)
}

fn cases(guest: &Guest, images: &Images<'_>, recorded: &[Vec<Vec<u8>>], take: Take<'_>) -> Result<()> {
    let message = images.message;
    guest.bytes(BANK, images.configuration)?;
    for (index, call) in recorded.iter().enumerate() {
        guest.load(message, call)?;
        guest.put(message.callback, &[CALLBACK])?;
        if let Some(record) = message.diagnostic { guest.put(record, &[0])?; }
        if !take(format!("recorded call {index}"), guest.call(message)?) { return Ok(()); }
    }
    for seed in 0..message.streams {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ seed.wrapping_add(1).wrapping_mul(0x2545_f491_4f6c_dd1d));
        guest.load(message, &recorded[dice.below(recorded.len() as u32) as usize])?;
        if !(message.stream)(guest, images, &mut dice, seed, &mut *take)? { return Ok(()); }
    }
    Ok(())
}

#[derive(Serialize)]
struct Difference { name: String, fields: Vec<&'static str>, first: Vec<u32>, values: Vec<[u8; 2]>, calls: Option<[Vec<[u32; 3]>; 2]> }

fn difference(message: &Message, name: String, stock: &Left, owned: &Left) -> Option<Difference> {
    let fields: Vec<_> = [("returned", stock.returned == owned.returned), ("calls", stock.calls == owned.calls), ("memory", stock.memory == owned.memory)]
        .into_iter().filter(|(_, same)| !same).map(|(field, _)| field).collect();
    let unequal: Vec<(u32, [u8; 2])> = message.compared.iter().chain([&(ANSWER, ANSWER + 256)]).zip(stock.memory.iter().zip(&owned.memory)).flat_map(|((from, _), (stock, owned))|
        stock.iter().zip(owned).enumerate().filter(|(_, (stock, owned))| stock != owned).map(move |(at, (stock, owned))| (from + at as u32, [*stock, *owned]))).take(12).collect();
    let (first, values) = unequal.into_iter().unzip();
    let calls = (stock.calls != owned.calls).then(|| [stock.calls.clone(), owned.calls.clone()]);
    (!fields.is_empty()).then_some(Difference { name, fields, first, values, calls })
}

#[derive(Deserialize)]
struct Recording { sites: Vec<(IgnoredAny, IgnoredAny, String, IgnoredAny, IgnoredAny, Vec<String>, IgnoredAny)> }

fn recorded(name: &str, pieces: usize, path: &PathBuf) -> Result<Vec<Vec<Vec<u8>>>> {
    let recording: Recording = serde_json::from_slice(&read(path)?).map_err(|error| error.to_string())?;
    let decode = |text: &String| (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).map_err(|error| error.to_string())).collect::<Result<Vec<u8>>>();
    recording.sites.iter().filter(|site| site.2 == name && site.5.len() == pieces && site.5.iter().all(|piece| !piece.is_empty()))
        .map(|site| site.5.iter().map(decode).collect()).collect()
}

fn recorded_ends(message: &Message, path: &PathBuf) -> Result<Vec<Vec<Vec<u8>>>> { recorded(&format!("{}-end", message.site), message.ends.len(), path) }

#[derive(Serialize)]
struct Report { parent: String, configuration: String, unit: String, recorded: usize, calls: usize, past_tones: usize, stopped: usize, stock_stops: BTreeMap<u32, u32>, differences: Vec<Difference>, strays: [Vec<(u32, u32)>; 2], stack: [u32; 2], most_instructions: [u64; 2], faults: usize, missed: Vec<(Fault, Mutation)>, unexecuted: Vec<u32>, stock_unexecuted: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("message-replay: {error}"); ExitCode::from(2) }
    }
}

/// Runs stock alone on the recorded calls and prints each word it reads that neither the recording, the configuration nor
/// the call itself has set, with the first instruction that read it. Then each word that differs from the RAM recorded after
/// the call, and the code that ran.
fn inputs(arguments: &[PathBuf]) -> Result<bool> {
    let [name, parent, configuration, recordings @ ..] = arguments else { return Err(USAGE.into()) };
    let message = [&EXPOSURE, &CORRECTION, &LIVE_CORRECTION, &LIVE_LEVELS, &WHITE_BALANCE, &LIGHT, &FLICKER, &FLOOR, &MEASUREMENT, &CONTRAST, &BALANCE, &SHOT_BALANCE, &LIVE_BALANCE].into_iter().find(|message| name.as_os_str() == message.command).ok_or(USAGE)?;
    let (parent, configuration) = (read(parent)?, read(configuration)?);
    let images = Images { message, parent: &parent, configuration: &configuration, unit: &Elf { sections: Vec::new(), symbols: BTreeMap::new() }, stop: END };
    let calls = recordings.iter().map(|path| recorded(message.site, message.pieces.len(), path)).collect::<Result<Vec<_>>>()?.concat();
    let ends = recordings.iter().map(|path| recorded_ends(message, path)).collect::<Result<Vec<_>>>()?.concat();
    if !ends.is_empty() && ends.len() != calls.len() { return Err(format!("{} calls, {} ends", calls.len(), ends.len())); }
    let guest = Guest::open(&images, Role::Stock, None, true)?;
    let data: *mut c_void = (&raw const *guest.context).cast_mut().cast();
    unsafe { guest.cpu.install_hooks(&[Hook::Memory { callback: trace, data, read: true, write: true, range: HookRange::All }])? };
    guest.bytes(BANK, &configuration)?;
    let (mut returned, mut unlike) = (0, BTreeMap::<u32, Vec<usize>>::new());
    let supplied = |word: u32| message.pieces.iter().zip(&calls[0]).any(|(at, bytes)| (*at..at + bytes.len() as u32).contains(&word));
    let own = |word: u32| message.callback == word || message.unlike.iter().any(|(from, to)| (*from..*to).contains(&word));
    for (index, call) in calls.iter().enumerate() {
        guest.load(message, call)?;
        guest.put(message.callback, &[CALLBACK])?;
        if let Some(record) = message.diagnostic { guest.put(record, &[0])?; }
        let seen = unsafe { &mut *guest.context.seen.get() };
        seen.own.clear();
        seen.supplied = message.pieces.iter().zip(call).map(|(at, bytes)| (*at, at + bytes.len() as u32)).chain([(BANK, BANK + configuration.len() as u32)]).collect();
        returned += usize::from(guest.call(message)?.returned);
        for (at, end) in message.ends.iter().zip(ends.get(index).into_iter().flatten()) {
            let left = guest.get(*at, end.len())?;
            for at in (0..end.len()).step_by(4).filter(|word| left[*word..word + 4] != end[*word..word + 4]).map(|word| at + word as u32) {
                if (supplied(at) || seen.own.contains(&at)) && !own(at) { unlike.entry(at).or_default().push(index); }
            }
        }
    }
    let seen = unsafe { &*guest.context.seen.get() };
    println!("{} calls, {returned} returned, stack {}, longest {}", calls.len(), STACK - seen.lowest, seen.longest);
    for (at, pc) in &seen.stops { println!("stopped at {at:#x}: {pc}"); }
    for (word, pc) in &seen.unsupplied { println!("{word:#x} read at {pc:#x}"); }
    println!("{} ends compared", ends.len());
    for (word, calls) in &unlike { println!("{word:#x} differs from the recording in {} calls: {:?}", calls.len(), &calls[..calls.len().min(12)]); }
    for (from, _) in seen.written.iter().filter(|(from, to)| *from < STUBS && !message.compared.iter().any(|(start, end)| from < end && to > start)) { println!("{from:#x} written, not compared"); }
    let ran: Vec<u32> = seen.executed.iter().copied().filter(|address| *address < STUBS).collect();
    println!("configuration read: {}", seen.settings.iter().map(|word| format!("{:x}", word - BANK)).collect::<Vec<_>>().join(" "));
    for run in ran.chunk_by(|address, next| *next == address + 4) { println!("ran {:#x} to {:#x}", run[0], run[run.len() - 1] + 4); }
    Ok(!calls.is_empty() && returned == calls.len() && seen.unsupplied.is_empty())
}

/// Raises eight cells of a uniform half press over the scene's level in hundredths of a stop, across the end of stock's
/// table of tones, and prints the corrected level and the level a shot is exposed for: stock's, then the owned one's.
fn edge(arguments: &[PathBuf]) -> Result<bool> {
    let [parent, configuration, unit, recording] = arguments else { return Err(USAGE.into()) };
    let (parent, configuration, unit) = (read(parent)?, read(configuration)?, Elf::parse(&read(unit)?)?);
    let images = Images { message: &CORRECTION, parent: &parent, configuration: &configuration, unit: &unit, stop: END };
    let calls = recorded(CORRECTION.site, CORRECTION.pieces.len(), recording)?;
    let call = calls.first().ok_or("no recorded call")?;
    let guests = [Guest::open(&images, Role::Stock, None, true)?, Guest::open(&images, Role::Owned, None, true)?];
    // Red, green and blue beside the brightness.
    // The spot, and a quarter and a half of the picture; near a neutral colour, reddish and bluish.
    for (area, tint) in [(0..4, 6..10), (0..8, 0..8), (0..8, 0..16)].into_iter().flat_map(|area| [[4, 0, -4], [60, 0, -80], [-80, 0, 60]].map(|tint| (area.clone(), tint))) {
        let (rows, columns) = area;
        println!("cells {rows:?} {columns:?}, tint {tint:?}\nabove past stock-corrected stock-level owned-corrected owned-level");
        for above in 0..=700 {
            let planes: Vec<u8> = [0, tint[0], tint[1], tint[2]].iter().flat_map(|tint| (0..256).map(move |cell: i16| (*tint, cell))).flat_map(|(tint, cell)| {
                let raised = rows.contains(&(cell >> 4)) && columns.contains(&(cell & 15));
                (if raised { above + tint } else { 0i16 }).to_le_bytes()
            }).collect();
            let mut row = Vec::new();
            for guest in &guests {
                guest.bytes(BANK, &configuration)?;
                guest.load(&CORRECTION, call)?;
                guest.put(CORRECTION.callback, &[CALLBACK])?;
                guest.put(RECEIVED + 0xc0, &[0])?;
                guest.bytes(PRESS_PLANES, &planes)?;
                if !guest.call(&CORRECTION)?.returned { return Err(format!("{above}: no return")); }
                for at in [0x1c, 0x42] { let level = guest.get(ANSWER + at, 2)?; row.push(i16::from_le_bytes([level[0], level[1]])); }
            }
            let past = unsafe { (*guests[0].context.seen.get()).past_tones };
            println!("{above} {} {} {} {} {}", u8::from(past), row[0], row[1], row[2], row[3]);
        }
    }
    Ok(true)
}

unsafe fn count(address: u64, _: u32, data: *mut c_void) {
    *unsafe { &mut *data.cast::<UnsafeCell<BTreeMap<u32, u64>>>() }.get_mut().entry(address as u32).or_default() += 1;
}

/// Prints how often each instruction runs over the recorded calls, stock's and then the owned one's.
fn cost(arguments: &[PathBuf]) -> Result<bool> {
    let [name, parent, configuration, unit, recordings @ ..] = arguments else { return Err(USAGE.into()) };
    let message = [&EXPOSURE, &CORRECTION, &LIVE_CORRECTION, &LIVE_LEVELS, &WHITE_BALANCE, &LIGHT, &FLICKER, &MEASUREMENT, &CONTRAST, &BALANCE, &SHOT_BALANCE, &LIVE_BALANCE].into_iter().find(|message| name.as_os_str() == message.command).ok_or(USAGE)?;
    let (parent, configuration, unit) = (read(parent)?, read(configuration)?, Elf::parse(&read(unit)?)?);
    let images = Images { message, parent: &parent, configuration: &configuration, unit: &unit, stop: END };
    let calls = recordings.iter().map(|path| recorded(message.site, message.pieces.len(), path)).collect::<Result<Vec<_>>>()?.concat();
    if calls.is_empty() { return Err("no recorded call with its whole input".into()); }
    for (role, title) in [(Role::Stock, "stock"), (Role::Owned, "owned")] {
        let mut counts = Box::new(UnsafeCell::new(BTreeMap::<u32, u64>::new()));
        let guest = Guest::open(&images, role, None, false)?;
        let data: *mut c_void = (&raw mut *counts).cast();
        unsafe { guest.cpu.install_hooks(&[Hook::Instruction { callback: count, data, range: HookRange::All }])? };
        guest.bytes(BANK, &configuration)?;
        for call in &calls {
            guest.load(message, call)?;
            guest.put(message.callback, &[CALLBACK])?;
            if let Some(record) = message.diagnostic { guest.put(record, &[0])?; }
            if !guest.call(message)?.returned { return Err(format!("{title}: no return")); }
        }
        drop(guest);
        println!("{title} {} calls", calls.len());
        for (address, times) in counts.get_mut() { println!("{address:x} {times}"); }
    }
    Ok(true)
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if arguments.first().is_some_and(|verb| verb == "inputs") { return inputs(&arguments[1..]); }
    if arguments.first().is_some_and(|verb| verb == "edge") { return edge(&arguments[1..]); }
    if arguments.first().is_some_and(|verb| verb == "cost") { return cost(&arguments[1..]); }
    let [name, parent, image5, configuration, unit, output, recordings @ ..] = arguments.as_slice() else { return Err(USAGE.into()) };
    let name = name.to_str().ok_or(USAGE)?;
    // At STOP stock's part of the message ends; the owned one returns there.
    let (name, stop) = match name.split_once('@') {
        Some((name, stop)) => (name, u32::from_str_radix(stop, 16).map_err(|error| error.to_string())?),
        None => (name, END),
    };
    let message = [&EXPOSURE, &CORRECTION, &LIVE_CORRECTION, &LIVE_LEVELS, &WHITE_BALANCE, &LIGHT, &FLICKER, &MEASUREMENT, &CONTRAST, &BALANCE, &SHOT_BALANCE, &LIVE_BALANCE].into_iter().find(|message| name == message.command).ok_or(USAGE)?;
    let (parent, image5, configuration, unit_bytes) = (read(parent)?, read(image5)?, read(configuration)?, read(unit)?);
    let differs = |from: u32, to: u32| parent.get(from as usize..to as usize) != image5.get((from - IMAGE5) as usize..(to - IMAGE5) as usize);
    if let Some((from, _)) = message.extents.iter().find(|(from, to)| differs(*from, *to)) { return Err(format!("the parent is not stock at {from:#x}")); }
    let unit = Elf::parse(&unit_bytes)?;
    if let Some((at, _)) = unit.sections.iter().find(|(at, bytes)| !message.extents.iter().any(|(from, to)| at >= from && at + bytes.len() as u32 <= *to)) { return Err(format!("the unit leaves its extent at {at:#x}")); }
    let recorded: Vec<_> = recordings.iter().map(|path| recorded(message.site, message.pieces.len(), path)).collect::<Result<Vec<_>>>()?.concat();
    if recorded.is_empty() { return Err("no recorded call with its whole input".into()); }
    let images = Images { message, parent: &parent, configuration: &configuration, unit: &unit, stop };
    let mut stock = Vec::new();
    let guests = [Guest::open(&images, Role::Stock, None, true)?, Guest::open(&images, Role::Owned, None, true)?];
    let (mut lengthened, mut past) = (Vec::new(), None::<String>);
    cases(&guests[0], &images, &recorded, &mut |name, left| {
        // Later calls of a stream go on from this one's results.
        let stream = name.split(", ").next().unwrap_or_default();
        if unsafe { (*guests[0].context.seen.get()).past_tones } { past = Some(stream.into()); }
        lengthened.push(past.as_deref() == Some(stream));
        stock.push(left);
        true
    })?;
    let (mut differences, mut index) = (Vec::new(), 0);
    if message.tones {
        // Where stock stays within its table, the longer one must change nothing.
        let guest = Guest::open(&images, Role::Lengthened, None, false)?;
        let mut unlike = None;
        cases(&guest, &images, &recorded, &mut |name, left| {
            if lengthened[index] { stock[index] = left; } else if stock[index] != left { unlike = Some(name); }
            index += 1;
            unlike.is_none()
        })?;
        if let Some(name) = unlike { return Err(format!("{name}: the longer table changes stock within its own")); }
        index = 0;
    }
    cases(&guests[1], &images, &recorded, &mut |name, left| {
        if let Some(difference) = difference(message, name, &stock[index], &left) { differences.push(difference); }
        index += 1;
        differences.len() < 20
    })?;
    let seen = guests.each_ref().map(|guest| unsafe { &*guest.context.seen.get() });
    let known = |from: u32, to: u32| from >= STUBS || message.compared.iter().chain(message.unlike).any(|(start, end)| from < *end && to > *start);
    let strays: [Vec<(u32, u32)>; 2] = seen.map(|seen| seen.written.iter().copied().filter(|(from, to)| !known(*from, *to)).collect());
    let code: Vec<(u32, u32)> = unit.sections.iter()
        .flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let trials: Vec<_> = code.iter().filter(|(address, _)| seen[1].executed.contains(address))
        .filter_map(|&(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).collect();
    let survives = |mutation| -> Result<bool> {
        let guest = Guest::open(&images, Role::Owned, Some(mutation), false)?;
        let (mut index, mut same) = (0, true);
        cases(&guest, &images, &recorded, &mut |_, left| { same = stock[index] == left; index += 1; same })?;
        Ok(same)
    };
    let trials = if differences.is_empty() { trials } else { Vec::new() };
    let share = trials.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    let missed: Vec<_> = std::thread::scope(|scope| {
        let survives = &survives;
        let threads: Vec<_> = trials.chunks(share).map(|trials| scope.spawn(move || -> Result<Vec<_>> {
            let mut missed = Vec::new();
            for trial in trials { if survives(trial.1)? { missed.push(*trial); } }
            Ok(missed)
        })).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Result<Vec<_>>>()
    })?.concat();
    let unexecuted = code.iter().filter(|(address, word)| !seen[1].executed.contains(address) && fault(*word).is_some()).map(|(address, _)| *address).collect();
    // Of the replaced extents: what no call reached is not compared.
    let stock_unexecuted = message.extents.iter().flat_map(|(from, to)| (*from..*to).step_by(4)).filter(|address| !seen[0].executed.contains(address)).collect();
    let stopped = stock.iter().filter(|left| !left.returned).count();
    let passed = differences.is_empty() && index == stock.len() && strays[0] == strays[1];
    let report = Report { parent: sha256(&parent), configuration: sha256(&configuration), unit: sha256(&unit_bytes), recorded: recorded.len(), calls: index, past_tones: lengthened.iter().filter(|past| **past).count(), stopped, stock_stops: seen[0].stops.clone(), differences, strays,
        stack: seen.map(|seen| STACK - seen.lowest), most_instructions: seen.map(|seen| seen.longest), faults: trials.len(), missed, unexecuted, stock_unexecuted, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
