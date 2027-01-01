//! Each of our handlers for machine 20 against stock's own bytes for it, on the same memory and with the same answers
//! from the functions they call, and then with one-word faults in ours.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{Elf, Fault, fault}, replay::{UNDEFINED, get, on_threads, put, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "picture-machine-replay IMAGE5 LINK_ELF OUTPUT_JSON";
const RAM_BYTES: usize = 0x2000000;
const IMAGE: u32 = 0xbf1a00;
const SCRATCH: u32 = 0x60000000;
const END: u32 = SCRATCH;
const STACK: u32 = SCRATCH + 0x10000;
const RETURN: u32 = 0xe12fff1e;
const PIECE: (u32, u32) = (0xf99ad0, 0xf9c740);

const RECORD: u32 = 0x1526a78;
const RECORD_BYTES: usize = 0x10000;
const STATES: u32 = 0x1545790;
const STATES_BYTES: usize = 0x180;
const PICTURE: u32 = 0xc;
const SETTINGS: [u32; 4] = [SCRATCH + 0x8000, SCRATCH + 0x8200, SCRATCH + 0x8400, SCRATCH + 0x8600];
/// Of each settings block: the mode, and the words at `0x7c` and `0xfc`.
const SETTING_VALUES: [[u32; 3]; 4] = [[1, 3, 0], [34, 4, 1], [35, 5, 2], [1, 6, 2]];
/// Settings blocks with a mode that our request handler refuses.
const LEFT_OUT: [u32; 6] = [SCRATCH + 0x8800, SCRATCH + 0x8a00, SCRATCH + 0x8c00, SCRATCH + 0x8e00, SCRATCH + 0x9000, SCRATCH + 0x9200];
const LEFT_OUT_MODES: [u32; 6] = [25, 26, 29, 30, 31, 32];
/// The scene recognition of SR+ is on, and its flags. Bit 10 asks for several exposures. Offsets from the task's memory.
const RECOGNITION: u32 = 0x9168d8u32.wrapping_sub(RECORD);
const FLAGS: u32 = 0x9168e0u32.wrapping_sub(RECORD);

#[derive(Clone, Copy)]
enum Argument {
    Value,
    /// Address of this many words that the callee reads.
    Reads(usize),
    /// Address of words that the callee writes, or 0. The first is the case's `output`.
    Writes(usize),
}
use Argument::{Reads, Value, Writes};
struct Callee { at: u32, arguments: &'static [Argument] }
const CALLEES: [Callee; 69] = [
    Callee { at: 0xdd86a4, arguments: &[Value] },
    Callee { at: 0xdd74e0, arguments: &[] },
    Callee { at: 0xdce40c, arguments: &[Value; 3] },
    Callee { at: 0xdd6a74, arguments: &[Value; 2] },
    Callee { at: 0xde9ed0, arguments: &[Value; 2] },
    Callee { at: 0xdd7a34, arguments: &[Value; 2] },
    Callee { at: 0xdd7af0, arguments: &[Value; 2] },
    Callee { at: 0xdd8620, arguments: &[Value] },
    Callee { at: 0xdd7854, arguments: &[] },
    Callee { at: 0xdcceb8, arguments: &[Value] },
    Callee { at: 0xde9bc4, arguments: &[] },
    Callee { at: 0xdd01d4, arguments: &[] },
    Callee { at: 0xdd97a0, arguments: &[Reads(10), Writes(3)] },
    Callee { at: 0xdec664, arguments: &[Reads(2), Writes(7)] },
    Callee { at: 0xdf2378, arguments: &[Value; 3] },
    Callee { at: 0xdd95ec, arguments: &[] },
    Callee { at: 0xdccb58, arguments: &[] },
    Callee { at: 0xde9504, arguments: &[Value] },
    Callee { at: 0xdcce7c, arguments: &[Value] },
    Callee { at: 0xdcce28, arguments: &[Value; 2] },
    Callee { at: 0xdd7bd4, arguments: &[] },
    Callee { at: 0xdea390, arguments: &[Value; 2] },
    Callee { at: 0xdcb730, arguments: &[] },
    Callee { at: 0xdd7bfc, arguments: &[Value] },
    Callee { at: 0xdd8770, arguments: &[Value] },
    Callee { at: 0xdd6e50, arguments: &[] },
    Callee { at: 0xdd6d7c, arguments: &[Value] },
    Callee { at: 0xdd720c, arguments: &[] },
    Callee { at: 0xdd8600, arguments: &[] },
    Callee { at: 0xdce1f8, arguments: &[Value] },
    Callee { at: 0xdcb6c0, arguments: &[Value; 2] },
    Callee { at: REFUSE, arguments: &[] },
    Callee { at: 0xdced58, arguments: &[Value; 2] },
    Callee { at: 0xdcde04, arguments: &[] },
    Callee { at: 0xdd7254, arguments: &[] },
    Callee { at: 0xdd7bb4, arguments: &[] },
    Callee { at: 0xdd69b0, arguments: &[] },
    Callee { at: 0xdd78b8, arguments: &[Value] },
    Callee { at: 0xdcd4a8, arguments: &[Value] },
    Callee { at: 0xdf6a24, arguments: &[Reads(2), Writes(1)] },
    Callee { at: 0xdd9694, arguments: &[Value] },
    Callee { at: COPY_SETTINGS, arguments: &[] },
    Callee { at: 0xdcd314, arguments: &[] },
    Callee { at: 0xdf6598, arguments: &[Reads(2), Writes(2)] },
    Callee { at: 0xdd7798, arguments: &[Value] },
    Callee { at: 0xdcccc4, arguments: &[Value] },
    Callee { at: 0xdd6e98, arguments: &[Value] },
    Callee { at: 0xdccbb0, arguments: &[Value] },
    Callee { at: 0xdd6a40, arguments: &[] },
    Callee { at: 0xdcbafc, arguments: &[Value] },
    Callee { at: 0xdd93a4, arguments: &[] },
    Callee { at: 0xdd8728, arguments: &[] },
    Callee { at: 0xdd7c64, arguments: &[] },
    Callee { at: 0xdea0f0, arguments: &[] },
    Callee { at: 0xdeaafc, arguments: &[] },
    Callee { at: 0xdec9d4, arguments: &[Value; 3] },
    Callee { at: 0xdeab48, arguments: &[Value; 3] },
    Callee { at: 0xdd9534, arguments: &[] },
    Callee { at: 0xdf10a0, arguments: &[Value; 2] },
    Callee { at: 0xdd0698, arguments: &[Value; 2] },
    Callee { at: 0xde9d08, arguments: &[Value] },
    Callee { at: 0xded4a0, arguments: &[Value; 2] },
    Callee { at: 0xdd721c, arguments: &[] },
    Callee { at: 0xdcfcc4, arguments: &[] },
    Callee { at: 0xdea4e8, arguments: &[] },
    Callee { at: 0xdd94dc, arguments: &[] },
    Callee { at: EMPTY[0], arguments: &[] },
    Callee { at: EMPTY[1], arguments: &[] },
    Callee { at: FILL, arguments: &[] },
];
/// Copies the settings of the next picture, its mode among them.
const COPY_SETTINGS: u32 = 0xdd8ef8;
/// Refuses the request of the message under way with `0x838`.
const REFUSE: u32 = 0xdcb764;
/// They only return.
const EMPTY: [u32; 2] = [0xdcb634, 0xdd0978];
/// Stock fills its buffers with it.
const FILL: u32 = 0x7221c8;

/// A word a handler reads, and the values that tell its branches apart.
struct Cell { offset: u32, values: &'static [u32] }
struct Handler { name: &'static str, table: u32, stock: (u32, u32), cells: &'static [Cell], results: &'static [u32], left_out: &'static [(u32, u32)] }

const NUMBER: Cell = Cell { offset: PICTURE, values: &[0x2381, 0x2382] };
/// AUTO, SR+, P, S, A, M. The dial's Adv. gives 25, 26 and 29 to 32.
const MODE: Cell = Cell { offset: 0x4d38, values: &[0, 1, 33, 34, 35, 36] };

const WORD_3ED4: Cell = Cell { offset: 0x3ed4, values: &[0, 1, 1, 2] };
const VIEW_AFTER: Cell = Cell { offset: 0x4cdc, values: &[0x81, 0x81, 0x96, 0] };
const PRESS_WITH_ONE: Cell = Cell { offset: 0x3e9c, values: &[0, 0, 1, 2] };
const FREE_SPACE_KNOWN: Cell = Cell { offset: 0x4c98, values: &[0, 1, 2] };
const SETTINGS_ADDRESS: Cell = Cell { offset: 0x353c, values: &SETTINGS };
const REVIEW: Cell = Cell { offset: 0x3eac, values: &[4, 7] };
const WORD_4CA0: Cell = Cell { offset: 0x4ca0, values: &[0, 1, 4, 5] };

const WORD_4CB4: Cell = Cell { offset: 0x4cb4, values: &[0, 1, 1, 2] };
const MACHINE_3_ANSWER: Cell = Cell { offset: 0x95cc, values: &[0, 1, 2, 2, 3] };
const MACHINE_3_STEP: Cell = Cell { offset: 0x95d0, values: &[3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 0xffff_ffff] };
const EVENT_NUMBER: Cell = Cell { offset: 0x4534, values: &[0x2381, 0x2382] };
const PERMIT_MODE: Cell = Cell { offset: 0x4540, values: &[0, 0, 0, 3] };
const PERMIT_OPEN: Cell = Cell { offset: 0x45b8, values: &[0, 1, 2] };
const PERMITTED: Cell = Cell { offset: 0x452c, values: &[0, 1, 2] };
const WORD_4E60: Cell = Cell { offset: 0x4e60, values: &[0, 1, 1, 2] };
const OUTCOME: Cell = Cell { offset: 0x453c, values: &[0, 1, 2, 8] };

const REQUESTED: u32 = 0xe3bf44;
/// The full press while the picture before it is being saved, and while that waits for its end.
const FOLLOWING: [u32; 2] = [0xe3bf4c, 0xe3bf50];
const SHOWN: u32 = 0x3ec0;
const WITH_LEFT_OUT: [u32; 14] = [SETTINGS[0], SETTINGS[1], SETTINGS[2], SETTINGS[3], SETTINGS[0], SETTINGS[1], SETTINGS[2], SETTINGS[3], LEFT_OUT[0], LEFT_OUT[1], LEFT_OUT[2], LEFT_OUT[3], LEFT_OUT[4], LEFT_OUT[5]];

const HANDLERS: [Handler; 29] = [
    Handler { name: "waiting", table: 0xe3bf40, stock: (0xe1356c, 0xe1357c), cells: &[], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[] },
    Handler { name: "next development with live view", table: 0xe3bfd4, stock: (0xe16fb4, 0xe171ec), cells: &[NUMBER, PERMIT_MODE, PERMITTED, PERMIT_OPEN, MACHINE_3_ANSWER, MACHINE_3_STEP], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[] },
    Handler { name: "can be shown with live view", table: 0xe3bff8, stock: (0xe17aa4, 0xe17af0), cells: &[WORD_3ED4], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[] },
    Handler { name: "developed with live view", table: 0xe3c010, stock: (0xe17c24, 0xe17c58), cells: &[NUMBER], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[] },
    Handler { name: "saved with live view", table: 0xe3c028, stock: (0xe18444, 0xe18538), cells: &[NUMBER, MODE], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[(0xe184bc, 0xe184c8), (0xe184f8, 0xe18520)] },
    Handler { name: "end after free space", table: 0xe3c030, stock: (0xe18564, 0xe18650), cells: &[MODE, Cell { offset: 0x4c9c, values: &[0x2381, 0x2382] }, OUTCOME], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[(0xe18598, 0xe185e0)] },
    Handler { name: "machine 3 with live view", table: 0xe3c0a8, stock: (0xe1bac4, 0xe1bb40), cells: &[MACHINE_3_ANSWER, PERMITTED, EVENT_NUMBER], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[] },
    Handler { name: "end after machine 3", table: 0xe3c0ac, stock: (0xe1bb40, 0xe1bcc0), cells: &[MODE, FREE_SPACE_KNOWN, WORD_4CB4, WORD_4E60, OUTCOME], results: &[0, 1, 1, 2, 0x2381, 0x2382], left_out: &[(0xe1bbcc, 0xe1bc14)] },
    Handler { name: "requested", table: REQUESTED, stock: (0xe1357c, 0xe1399c), cells: &[
        Cell { offset: 0, values: &[0x206, 0x0377_0206, 0x207] }, MODE, Cell { offset: 0x1a0, values: &[0, 0x40, 0xffff_ffbf, 0xffff_ffff] }, Cell { offset: 0x3d60, values: &[0, 1, 2] },
        VIEW_AFTER, Cell { offset: 0x35ec, values: &[0, 4, 0xffff_fffb] }, Cell { offset: SETTINGS_ADDRESS.offset, values: &WITH_LEFT_OUT },
        Cell { offset: RECOGNITION, values: &[0, 1, 1, 2] }, Cell { offset: FLAGS, values: &[0, 0, 0x2000, 0x400] },
    ], results: &[0, 1, 1, 2, 0x2381],
        // Mode 31, and modes 30 and 31 on both ways to the exposure.
        left_out: &[(0xe135c4, 0xe135dc), (0xe137d4, 0xe137dc), (0xe13904, 0xe1390c)] },
    Handler { name: "requested while saving", table: FOLLOWING[0], stock: (0xe139b0, 0xe13e3c), cells: &[
        Cell { offset: 0, values: &[0x206, 0x0377_0206, 0x207] }, MODE, Cell { offset: 0x1a0, values: &[0, 0x40, 0xffff_ffbf, 0xffff_ffff] }, Cell { offset: 0x3d60, values: &[0, 1, 2] },
        VIEW_AFTER, Cell { offset: 0x35ec, values: &[0, 4, 0xffff_fffb] }, Cell { offset: SETTINGS_ADDRESS.offset, values: &WITH_LEFT_OUT },
        Cell { offset: RECOGNITION, values: &[0, 1, 1, 2] }, Cell { offset: FLAGS, values: &[0, 0, 0x2000, 0x400] }, Cell { offset: SHOWN, values: &[0, 1, 1, 1, 1, 1, 2] },
        Cell { offset: 0x4530, values: &[0, 1, 1, 2] }, EVENT_NUMBER, Cell { offset: 0x4ea0, values: &[0, 1, 2] },
    ], results: &[0, 1, 1, 2, 0x2381],
        // Mode 31, and modes 30 and 31 on both ways to the exposure.
        left_out: &[(0xe13a40, 0xe13a58), (0xe13c48, 0xe13c50), (0xe13d88, 0xe13d90)] },
    Handler { name: "requested before the end", table: FOLLOWING[1], stock: (0xe13e3c, 0xe14268), cells: &[
        Cell { offset: 0, values: &[0x206, 0x0377_0206, 0x207] }, MODE, Cell { offset: 0x1a0, values: &[0, 0x40, 0xffff_ffbf, 0xffff_ffff] }, Cell { offset: 0x3d60, values: &[0, 1, 2] },
        VIEW_AFTER, Cell { offset: 0x35ec, values: &[0, 4, 0xffff_fffb] }, Cell { offset: SETTINGS_ADDRESS.offset, values: &WITH_LEFT_OUT },
        Cell { offset: RECOGNITION, values: &[0, 1, 1, 2] }, Cell { offset: FLAGS, values: &[0, 0, 0x2000, 0x400] }, Cell { offset: SHOWN, values: &[0, 1, 1, 1, 1, 1, 2] },
    ], results: &[0, 1, 1, 2, 0x2381], left_out: &[(0xe13ec4, 0xe13edc), (0xe140cc, 0xe140d4), (0xe141e0, 0xe141e8)] },
    Handler { name: "saved while exposing", table: 0xe3c014, stock: (0xe17c58, 0xe17d78), cells: &[NUMBER, MODE], results: &[0, 1, 2, 0x2381, 0x2382],
        // Modes 29 and 31.
        left_out: &[(0xe17cb4, 0xe17cdc), (0xe17d48, 0xe17d6c)] },
    Handler { name: "saved after the raw frame", table: 0xe3c018, stock: (0xe17d78, 0xe17f70), cells: &[
        NUMBER, MODE, VIEW_AFTER, PRESS_WITH_ONE, WORD_4CA0, SETTINGS_ADDRESS, REVIEW,
    ], results: &[0, 1, 2, 0x2381, 0x2382], left_out: &[(0xe17dd8, 0xe17e00), (0xe17e6c, 0xe17e90)] },
    Handler { name: "earlier ended", table: 0xe3c060, stock: (0xe19908, 0xe1995c), cells: &[NUMBER], results: &[0, 1, 2], left_out: &[] },
    Handler { name: "earlier ended with live view", table: 0xe3c06c, stock: (0xe19a04, 0xe19a58), cells: &[NUMBER], results: &[0, 1, 2], left_out: &[] },
    Handler { name: "raw frame", table: 0xe3bfa8, stock: (0xe1557c, 0xe15a3c), cells: &[
        MODE, Cell { offset: 0x20, values: &[0x2381, 0x2382] }, Cell { offset: 0x4e8c, values: &[0, 1, 2] }, WORD_3ED4, PERMIT_MODE, Cell { offset: 0x4530, values: &[0, 1, 1, 1, 2] },
        EVENT_NUMBER, MACHINE_3_ANSWER, MACHINE_3_STEP, PERMIT_OPEN, PRESS_WITH_ONE,
    ], results: &[0, 1, 1, 2, 0x2381],
        // Modes 30 and 31, then 25, 26 and 29 at each of the five places that ask for them.
        left_out: &[(0xe155f0, 0xe1563c), (0xe1567c, 0xe15680), (0xe156c0, 0xe156c4), (0xe1574c, 0xe15754), (0xe15798, 0xe1579c), (0xe159ec, 0xe159f0)] },
    Handler { name: "live view", table: 0xe3c0a4, stock: (0xe1b410, 0xe1bac4), cells: &[
        MODE, SETTINGS_ADDRESS, MACHINE_3_ANSWER, PERMITTED, EVENT_NUMBER, Cell { offset: 0x4e58, values: &[0, 1, 1, 2] }, Cell { offset: 0x4e5c, values: &[0, 0, 1, 2] },
        VIEW_AFTER, PRESS_WITH_ONE, Cell { offset: 0x3eb4, values: &[0, 0, 1] }, WORD_4CB4, Cell { offset: 0x4cb8, values: &[0, 1, 1, 2] }, Cell { offset: 0x4cbc, values: &[0, 1, 1, 2] },
        Cell { offset: 0x4e94, values: &[0, 1, 2] }, Cell { offset: 0x35ec, values: &[0, 4, 0xffff_ffff] }, Cell { offset: 0x4c90, values: &[0, 1, 2] }, WORD_3ED4,
        Cell { offset: 0x3ec0, values: &[0, 0, 1, 2] }, Cell { offset: 0x3ec4, values: &[0, 1, 2] },
    ], results: &[0, 1, 1, 1, 0x84],
        // Mode 30.
        left_out: &[(0xe1b5ec, 0xe1b620)] },
    Handler { name: "while exposing", table: 0xe3c084, stock: (0xe1a6ec, 0xe1a850), cells: &[
        WORD_3ED4, SETTINGS_ADDRESS, Cell { offset: 0x96a0, values: &[0, 1, 0x100, 0x101, 2] }, WORD_4CA0, Cell { offset: 0x4ca4, values: &[0, 1, 2] }, REVIEW,
    ], results: &[0, 1, 1, 2], left_out: &[] },
    Handler { name: "raw ended", table: 0xe3bfdc, stock: (0xe17350, 0xe175e4), cells: &[
        MODE, VIEW_AFTER, PRESS_WITH_ONE, WORD_3ED4, WORD_4CA0, SETTINGS_ADDRESS, REVIEW,
    ], results: &[0, 1, 2],
        // Mode 30.
        left_out: &[(0xe173cc, 0xe17480)] },
    Handler { name: "next development", table: 0xe3bfd0, stock: (0xe16d34, 0xe16fb4), cells: &[
        NUMBER, EVENT_NUMBER, PERMIT_MODE, PERMITTED, PERMIT_OPEN, MACHINE_3_ANSWER, MACHINE_3_STEP,
    ], results: &[0, 1, 2, 0x2381, 0x2382], left_out: &[] },
    Handler { name: "end", table: 0xe3c058, stock: (0xe195a0, 0xe198b4), cells: &[
        NUMBER, MODE, FREE_SPACE_KNOWN, WORD_4CB4, WORD_4E60, OUTCOME, MACHINE_3_ANSWER,
    ], results: &[0, 1, 1, 0x83],
        // Mode 29, on both ways to the end.
        left_out: &[(0xe1962c, 0xe19674), (0xe197c4, 0xe1980c)] },
    Handler { name: "nothing", table: 0xe3bf34, stock: (0xe13524, 0xe1353c), cells: &[], results: &[0], left_out: &[] },
    Handler { name: "accepted", table: 0xe3bf90, stock: (0xe15314, 0xe15340), cells: &[], results: &[0], left_out: &[] },
    Handler { name: "exposure began", table: 0xe3bf8c, stock: (0xe152e8, 0xe15314), cells: &[], results: &[0, 0x2381], left_out: &[] },
    Handler { name: "can be shown", table: 0xe3bfec, stock: (0xe177e8, 0xe1787c), cells: &[
        WORD_3ED4, VIEW_AFTER, PRESS_WITH_ONE,
    ], results: &[0, 0x2381], left_out: &[] },
    Handler { name: "developed", table: 0xe3c004, stock: (0xe17b88, 0xe17bbc), cells: &[NUMBER], results: &[0, 1], left_out: &[] },
    Handler { name: "step 19", table: 0xe3bffc, stock: (0xe17af0, 0xe17b38), cells: &[NUMBER], results: &[0, 1, 2], left_out: &[] },
    Handler { name: "saved", table: 0xe3c024, stock: (0xe18358, 0xe18444), cells: &[NUMBER, MODE], results: &[0, 1, 2, 0x2381, 0x2382],
        // Modes 31 and 29.
        left_out: &[(0xe183d0, 0xe183dc), (0xe1840c, 0xe18434)] },
    Handler { name: "free space", table: 0xe3c02c, stock: (0xe18538, 0xe18564), cells: &[], results: &[0], left_out: &[] },
];
const RUNS_FOR_EACH_CELL: u32 = 600;

/// `change`: the call at which a word changes, its offset and new value. `forced_mode`: what `COPY_SETTINGS` leaves as the mode.
#[derive(Clone)]
struct Case { seed: u32, cells: Vec<(u32, u32)>, answers: Vec<u32>, output: u32, change: Option<(usize, u32, u32)>, forced_mode: Option<u32> }

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step { Call { at: u32, arguments: Vec<u32> }, Store { at: u32, bytes: u32, value: u32 } }
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen { result: u32, steps: Vec<Step>, record: Vec<u32>, states: Vec<u32>, reports: bool }

struct State { case: Case, calls: usize, steps: Vec<Step>, executed: BTreeSet<u32>, lowest: u32, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, watch: Option<(u32, Vec<u8>)>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

struct Random(u32);
impl Random {
    fn next(&mut self) -> u32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5; self.0 }
    fn of(&mut self, values: &[u32]) -> u32 { values[self.next() as usize % values.len()] }
}
fn filler(seed: u32, at: u32) -> u32 { (at ^ seed).wrapping_mul(0x9e37_79b1) | 0x8000_0000 }

fn call(cpu: &dyn Cpu, state: &mut State, at: u32) -> Result<()> {
    let callee = CALLEES.iter().find(|callee| callee.at == at).ok_or("no such callee")?;
    let index = state.calls;
    if at == FILL {
        let [address, byte, bytes] = [0, 1, 2].map(|register| get(cpu, arm::CORE[register]));
        let (address, bytes) = (address?, bytes?);
        if address < STACK - 0x1000 || address + bytes > STACK { return Err(format!("fills {address:#x}")); }
        cpu.write_memory(u64::from(address), &vec![byte? as u8; bytes as usize])?;
    } else if !EMPTY.contains(&at) {
        let mut arguments = Vec::new();
        for (register, argument) in callee.arguments.iter().enumerate() {
            let value = get(cpu, arm::CORE[register])?;
            match *argument {
                Value => arguments.push(value),
                Reads(count) => arguments.extend(words(cpu, value, 4 * count)?),
                Writes(_) if value == 0 => {}
                Writes(count) => put(cpu, value, &(0..count).map(|word| if word == 0 { state.case.output } else { filler(state.case.seed, word as u32) }).collect::<Vec<_>>())?,
            }
        }
        if let Some((_, offset, value)) = state.case.change.filter(|(when, ..)| *when == index) { put(cpu, RECORD.wrapping_add(offset), &[value])?; }
        if let (COPY_SETTINGS, Some(mode)) = (at, state.case.forced_mode) { put(cpu, RECORD + MODE.offset, &[mode])?; }
        state.steps.push(Step::Call { at, arguments });
        state.calls += 1;
    }
    set(cpu, arm::CORE[0], state.case.answers[index % state.case.answers.len()])?;
    for register in [1, 2, 3, 12] { set(cpu, arm::CORE[register], 0x7700 + register as u32)?; }
    Ok(())
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let done = if address as u32 == END { cpu.stop() } else { call(cpu, state, address as u32) };
    if let Err(error) = done { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}
unsafe fn memory(access: Access, address: u64, bytes: i32, value: i64, data: *mut c_void) {
    let (_, state) = unsafe { parts(data) };
    if access == Access::Write { state.steps.push(Step::Store { at: address as u32, bytes: bytes as u32, value: value as u32 }); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    state.executed.insert(address as u32);
    if let Ok(stack) = get(cpu, arm::CORE[13]) { state.lowest = state.lowest.min(stack); }
}
unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}

#[derive(Clone, Copy)]
enum Code<'a> { Stock(&'a [u8]), Ours(&'a Elf) }
/// Where our handlers lie: the piece, and the places of stock's longest.
const OURS: [(u32, u32); 8] = [PIECE, (0xe1357c, 0xe1399c), (0xe139b0, 0xe14268), (0xe17c58, 0xe17f70), (0xe195a0, 0xe198b4), (0xe1557c, 0xe15a3c), (0xe16d34, 0xe171ec), (0xe1b410, 0xe1bac4)];

impl Guest {
    fn open(code: Code, mutation: Option<(u32, u32)>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        unsafe { cpu.map_backing(0, RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? };
        cpu.map_zeroed(u64::from(SCRATCH), 0x20000, 7)?;
        let case = Case { seed: 0, cells: Vec::new(), answers: vec![0], output: 0, change: None, forced_mode: None };
        let state = Box::new(UnsafeCell::new(State { case, calls: 0, steps: Vec::new(), executed: BTreeSet::new(), lowest: STACK, failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        // A call that is not declared in `CALLEES` stops the run.
        put(&*cpu, IMAGE, &vec![UNDEFINED; ((RECORD - IMAGE) / 4) as usize])?;
        let traced: Vec<(u32, u32)> = match code {
            Code::Stock(image) => {
                for (start, end) in HANDLERS.iter().map(|handler| handler.stock) { cpu.write_memory(u64::from(start), &image[(start - IMAGE) as usize..(end - IMAGE) as usize])?; }
                HANDLERS.iter().map(|handler| handler.stock).collect()
            }
            Code::Ours(link) => {
                for (address, bytes) in &link.sections { cpu.write_memory(u64::from(*address), bytes)?; }
                OURS.to_vec()
            }
        };
        unsafe {
            for at in CALLEES.iter().map(|callee| callee.at).chain([END]) {
                put(&*cpu, at, &[RETURN])?;
                cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })?;
            }
            for (start, bytes) in [(RECORD, RECORD_BYTES), (STATES, STATES_BYTES)] {
                cpu.install_hook(Hook::Memory { callback: memory, data, read: false, write: true, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(start) + bytes as u64 - 1 } })?;
            }
            for (start, end) in traced {
                cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?;
            }
        }
        for (address, mode) in LEFT_OUT.into_iter().zip(LEFT_OUT_MODES) { put(&*cpu, address, &[mode])?; }
        for (address, values) in SETTINGS.into_iter().zip(SETTING_VALUES) {
            for (offset, value) in [0, 0x7c, 0xfc].into_iter().zip(values) { put(&*cpu, address + offset, &[value])?; }
        }
        if let Some((address, word)) = mutation { put(&*cpu, address, &[word])?; }
        let watch = match code {
            Code::Stock(_) => None,
            Code::Ours(link) => {
                let at = link.symbols.get("xm1_picture_watch_state").ok_or("the link has no watch")?;
                Some(link.sections.iter().find(|(address, _)| address == at).ok_or("the watch has no section of its own")?.clone())
            }
        };
        Ok(Self { cpu, watch, state, _context: context, _ram: ram })
    }
    fn run(&mut self, entry: u32, case: &Case) -> Result<Seen> {
        let cpu = &*self.cpu;
        if let Some((address, bytes)) = &self.watch { cpu.write_memory(u64::from(*address), bytes)?; }
        let (record, states) = untouched(case);
        put(cpu, RECORD, &record)?;
        put(cpu, STATES, &states)?;
        for (offset, value) in case.cells.iter().filter(|(offset, _)| *offset >= RECORD_BYTES as u32) { put(cpu, RECORD.wrapping_add(*offset), &[*value])?; }
        let state = self.state.get_mut();
        (state.case, state.calls, state.steps) = (case.clone(), 0, Vec::new());
        set(cpu, arm::CPSR, 0x13)?;
        for register in 0..13 { set(cpu, arm::CORE[register], 0x4b00 + register as u32)?; }
        for (register, value) in [(13, STACK), (14, END)] { set(cpu, arm::CORE[register], value)?; }
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(100_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if get(cpu, arm::PC)? != END { return Err("does not return".into()); }
        for register in 4..12 { if get(cpu, arm::CORE[register])? != 0x4b00 + register as u32 { return Err(format!("changes r{register}")); } }
        if get(cpu, arm::CORE[13])? != STACK { return Err("moves the stack".into()); }
        // The watch hears of a mode it does not follow, and of nothing else.
        let reports = match &self.watch {
            None => false,
            Some((address, before)) => {
                let mut after = vec![0; before.len()];
                cpu.read_memory(u64::from(*address), &mut after)?;
                after != *before
            }
        };
        Ok(Seen { reports, result: get(cpu, arm::CORE[0])?, steps: std::mem::take(&mut state.steps), record: words(cpu, RECORD, RECORD_BYTES)?, states: words(cpu, STATES, STATES_BYTES)? })
    }
}

/// What our request handlers return for a mode they refuse before they do anything else. Stock takes them on ways that
/// ours do not have.
fn refused(handler: &Handler, case: &Case) -> Option<u32> {
    let value = |offset| case.cells.iter().find(|(cell, _)| *cell == offset).map(|(_, value)| *value);
    let result = if handler.table == REQUESTED { 0 } else if FOLLOWING.contains(&handler.table) && value(SHOWN) == Some(1) { 0x83 } else { return None };
    (value(SETTINGS_ADDRESS.offset).is_some_and(|address| LEFT_OUT.contains(&address)) || value(RECOGNITION) == Some(1) && value(FLAGS).is_some_and(|flags| flags & 0x400 != 0)).then_some(result)
}

/// What stock did up to `COPY_SETTINGS`, where our request handler stops when that leaves a mode it does not follow.
fn until_settings(case: &Case, stock: Seen, mode: u32) -> Result<Seen> {
    let end = stock.steps.iter().position(|step| matches!(step, Step::Call { at: COPY_SETTINGS, .. })).ok_or("stock copies no settings")?;
    let (mut record, states) = untouched(case);
    let mut calls = 0;
    for step in &stock.steps[..=end] {
        match *step {
            Step::Call { .. } => {
                if let Some((_, offset, value)) = case.change.filter(|(when, ..)| *when == calls) { if let Some(word) = record.get_mut(offset as usize / 4) { *word = value; } }
                calls += 1;
            }
            Step::Store { at, bytes, value } => {
                let (word, shift) = ((at - RECORD) as usize / 4, 8 * (at % 4));
                let mask = (u32::MAX >> (32 - 8 * bytes)) << shift;
                record[word] = record[word] & !mask | value << shift & mask;
            }
        }
    }
    record[MODE.offset as usize / 4] = mode;
    Ok(Seen { result: 0, steps: stock.steps[..=end].to_vec(), record, states, reports: true })
}

/// The task's memory and the machines' states as a case begins.
fn untouched(case: &Case) -> (Vec<u32>, Vec<u32>) {
    let fill = |start: u32, bytes: usize| (0..bytes as u32 / 4).map(|index| filler(case.seed, start + 4 * index)).collect::<Vec<_>>();
    let mut record = fill(RECORD, RECORD_BYTES);
    for (offset, value) in &case.cells { if let Some(word) = record.get_mut(*offset as usize / 4) { *word = *value; } }
    (record, fill(STATES, STATES_BYTES))
}

fn cases(handler: &Handler) -> Vec<Case> {
    let mut random = Random(0x2026_0104);
    (0..RUNS_FOR_EACH_CELL * (handler.cells.len() as u32 + 1)).map(|seed| {
        let change = (!handler.cells.is_empty() && random.next() % 3 == 0).then(|| {
            let cell = &handler.cells[random.next() as usize % handler.cells.len()];
            (random.next() as usize % 5, cell.offset, random.of(cell.values))
        });
        Case { seed, cells: handler.cells.iter().map(|cell| (cell.offset, random.of(cell.values))).collect(), answers: (0..7).map(|_| random.of(handler.results)).collect(), output: random.next() % 2, change, forced_mode: ((handler.table == REQUESTED || FOLLOWING.contains(&handler.table)) && random.next() % 6 == 0).then(|| random.of(&LEFT_OUT_MODES)) }
    }).collect()
}

#[derive(Serialize)]
struct Missed { address: u32, fault: Fault }
#[derive(Default, Serialize)]
struct Row { name: &'static str, runs: usize, stock_words: usize, stock_not_run: Vec<u32>, words: usize, stack: u32, faults: usize, missed: Vec<Missed>, failure: Option<String> }
#[derive(Serialize)]
struct Report { link: String, handlers: Vec<Row>, passed: bool }

fn compare(image: &[u8], link: &Elf, handler: &Handler, entry: u32) -> Result<Row> {
    let mut stock = Guest::open(Code::Stock(image), None)?;
    let mut guest = Guest::open(Code::Ours(link), None)?;
    let cases = cases(handler);
    let mut row = Row { name: handler.name, runs: cases.len(), ..Row::default() };
    let mut reference = Vec::new();
    for case in &cases {
        let mut seen = stock.run(handler.stock.0, &Case { forced_mode: None, ..case.clone() }).map_err(|error| format!("stock's {}: {error}", handler.name))?;
        if let Some(result) = refused(handler, case) {
            let (mut record, states) = untouched(case);
            // The refusal is call 0, and a case may let it change a word.
            if let Some((0, offset, value)) = case.change { if let Some(word) = record.get_mut(offset as usize / 4) { *word = value; } }
            seen = Seen { result, steps: vec![Step::Call { at: REFUSE, arguments: Vec::new() }], record, states, reports: false };
        } else if let Some(mode) = case.forced_mode.filter(|_| seen.steps.iter().any(|step| matches!(step, Step::Call { at: COPY_SETTINGS, .. }))) {
            seen = until_settings(case, seen, mode)?;
        }
        reference.push(seen);
    }
    let executed = std::mem::take(&mut stock.state.get_mut().executed);
    let within = |at: &u32, ranges: &[(u32, u32)]| ranges.iter().any(|(start, end)| (start..end).contains(&at));
    // What follows a function's return is a constant.
    let last = executed.last().copied().unwrap_or(0);
    (row.stock_words, row.stock_not_run) = (executed.len(), (handler.stock.0..last).step_by(4).filter(|at| !executed.contains(at) && !within(at, handler.left_out)).collect());
    for (case, stock) in cases.iter().zip(&reference) {
        match guest.run(entry, case) {
            Ok(ours) if ours == *stock => {}
            Ok(ours) => { row.failure = Some(format!("{:x?} {:x?}: {:x?} {:x?}, stock {:x?} {:x?}, record equal {}", case.cells, case.change, ours.result, ours.steps, stock.result, stock.steps, ours.record == stock.record)); return Ok(row); }
            Err(error) => { row.failure = Some(error); return Ok(row); }
        }
    }
    let state = guest.state.get_mut();
    (row.words, row.stack) = (state.executed.len(), STACK - state.lowest);
    let faults: Vec<(u32, Fault, u32)> = state.executed.iter().filter_map(|at| words(&*guest.cpu, *at, 4).ok().and_then(|word| fault(word[0])).map(|(kind, word)| (*at, kind, word))).collect();
    row.faults = faults.len();
    let survivors = on_threads(faults.len(), |index| -> Result<bool> {
        let mut guest = Guest::open(Code::Ours(link), Some((faults[index].0, faults[index].2)))?;
        Ok(cases.iter().zip(&reference).all(|(case, stock)| guest.run(entry, case).as_ref() == Ok(stock)))
    });
    for ((address, fault, _), survives) in faults.into_iter().zip(survivors) { if survives? { row.missed.push(Missed { address, fault }); } }
    Ok(row)
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [image, link, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (image, link) = (read(image)?, read(link)?);
    let elf = Elf::parse(&link)?;
    let entry = |table: u32| elf.sections.iter().find(|(address, _)| *address == table).map(|(_, bytes)| u32::from_le_bytes(bytes[..4].try_into().unwrap())).ok_or("the link has no such table word");
    let handlers = HANDLERS.iter().map(|handler| compare(&image, &elf, handler, entry(handler.table)?)).collect::<Result<Vec<_>>>()?;
    let passed = handlers.iter().all(|row| row.failure.is_none() && row.stock_not_run.is_empty());
    write(output, &serde_json::to_vec_pretty(&Report { link: sha256(&link), handlers, passed }).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("picture-machine-replay: {error}"); ExitCode::from(2) }
    }
}
