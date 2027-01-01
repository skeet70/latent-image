//! Runs what moves the lens beside stock's: the drives, their ends and the readings after them.
//! A RAM capture of a camera with a lens gives that lens's tables and the settings. The lens's answers are the case's.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{Coverage, UNDEFINED, fault, get, on_threads, put, sections, set, symbols, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-control-replay IMAGE4 ELF CAPTURE OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
/// The task with its machines, and what moves.
const OWNED: [(u32, u32); 23] = [(0x75e71c, 0x76610c), (0x766228, 0x766494), (0x7680f4, 0x768170), (0x768188, 0x768584), (0x768b9c, 0x768bbc), (0x768cd0, 0x769318), (0x769e84, 0x76ceb4), (0x76d8f8, 0x76d9fc), (0x76da28, 0x76da94), (0x76dac4, 0x76db18), (0x76dba4, 0x76dbd4), (0x76e1ac, 0x76e270), (0x76e2d0, 0x76e5b0), (0x76e654, 0x76e7ac), (0x76f1a0, 0x76f210), (0x76f2ec, 0x76f304), (0x76f32c, 0x76f46c), (0x76f5dc, 0x76f6d8), (0x76fb00, 0x76fb94), (0x76fbac, 0x76fc0c), (0x76fc4c, 0x76fc6c), (0x76fce4, 0x76fec8), (0x76ffd4, 0x76ffec)];
const RAM_BYTES: usize = 0x1000000;
const END: u32 = 0x60000000;
/// Guest code that hands the lens's answers to a waiting task.
const WAITER: u32 = END + 0x100;
const NEXT: u32 = END + 0x200;
const CHECK: u32 = END + 0x204;
const ASKER: u32 = END + 0x208;
/// Askers that are told something: one word at 4 before this, two at it, and so on.
const TOLD: u32 = END + 0x220;
const STACK: u32 = 0x60010000;
const DATA: u32 = 0x60012000;
const ENDS: u32 = 0x60013000;
const RETURN: u32 = 0xe12fff1e;
const BANK_POINTER: u32 = 0x96ca50;
const BANK_BYTES: usize = 0x430000;

const RUNTIME: u32 = 0x942ab0;
const ANSWERS: u32 = 0x95b304;
const MOVEMENTS: u32 = 0x9160c8;
const PLACE: u32 = RUNTIME + 0xd4;
const FOCUS_MOVES: u32 = RUNTIME + 0xe0;
const DEADLINE: u32 = 0x40b20fc4;
const TICK: u32 = 0x400c0800;
const APERTURE_KIND: u32 = 0x829d10;
const RATE_SHIFT: u32 = 0x3e162f;
const STOP_CLASS: u32 = 0x3e2740;
const STOP_COUNT: u32 = 0x3e0f82;
/// The tables of the travel, a halfword for each place of the zoom.
const LOW_ENDS: [u32; 4] = [0x3e0317, 0x3e0704, 0x3e07e2, 0x3e07f7];
const HIGH_ENDS: [u32; 4] = [0x3e0572, 0x3e063b, 0x3e07cd, 0x3e0572];
const MARGINS: [u32; 4] = [0x3e0b40, 0x3e0c09, 0x3e0cd2, 0x3e0d9b];
const TABLES: (u32, usize) = (0x3e0300, 0xc90);
/// The number of the zoom's places, 1 for a lens without a zoom.
const ZOOM_COUNT: u32 = 0x3e0f80;
/// How far the focus turns back before the lens moves with it.
const GEAR_PLAY: u32 = 0x3e0240;
/// Bytes 2 and 3 are the lens's version.
const VERSION: u32 = 0x93c5a4;
/// Byte 1 is not 0 for a lens that is asked which of its tables counts.
const CONTEXT: u32 = 0x93adf0;

const MASK: u32 = 0x42574;
const UNMASK: u32 = 0x4257c;
const TIMER_START: u32 = 0x69b328;
const TIMER_CANCEL: u32 = 0x69b7a4;
const HOLD_PIN: u32 = 0x6b8194;
const AWAIT_EDGE: u32 = 0x6b8284;
const PHASE: u32 = 0x6c5b44;
const WATCH: u32 = 0x6c5b54;
const UNWATCH: u32 = 0x6c5bd8;
const CURRENT_TASK: u32 = 0x723cb8;
const WAIT: u32 = 0x7243a8;
const NOTIFY: u32 = 0x724558;
const FORGET: u32 = 0x724638;
const SEND: u32 = 0x72503c;
const LOG: u32 = 0x726658;
const ASK_PLACE: u32 = 0x744388;
const ASK_APERTURE: u32 = 0x7443e4;
const ASK_SWITCHES: u32 = 0x7448d0;
const ASK_ZOOM: u32 = 0x744c48;
const ASK_UNKNOWN: u32 = 0x744c6c;
const ASK_IRIS: u32 = 0x744c90;
const REST: u32 = 0x744cb4;
const TRAVEL: u32 = 0x74b05c;
/// Notes the time in the word it is given, and tells how long ago a noted time was.
const NOTE_TIME: u32 = 0x7257a8;
const SINCE: u32 = 0x7257e0;
const FOCUS_CONTEXT: u32 = 0x746054;
const ZOOM_INDEX: u32 = 0x76d9c8;
/// Stock keeps other tasks out here while it copies.
const COPYING: [u32; 2] = [0x7235d8, 0x7236b0];
/// What the calculations want of the focus: no distance, the distance, whether there is one, its width and its kind.
const WANTS: [u32; 5] = [0x7503ec, 0x74f9a4, 0x74fa2c, 0x74e648, 0x74fc64];
/// Tell the rest of the camera that a group of the lens is taken and free, that the camera is busy with it, and that it is not.
const GROUPS: [u32; 4] = [0x740d3c, 0x740d50, 0x74046c, 0x740404];
/// Tells the picture's data the zoom.
const TELL_ZOOM: u32 = 0x740b18;
/// Tells the display where the focus goes.
const SHOW_PLACE: u32 = 0x76fb00;
/// Works out what the display shows for it, and hands that on.
const PICTURE_PLACE: u32 = 0x749be4;
const PICTURE_TAKES: u32 = 0x740384;
const STATUS_BIT: u32 = 0x744eac;
/// Whether the lens has told its warmth, and the value.
const WARMTH: u32 = 0x744be0;
/// Keep other tasks off.
const CRITICAL: [u32; 2] = [0x723efc, 0x723f7c];
const OPEN_QUEUE: u32 = 0x724cdc;
const START_TASK: u32 = 0x725dd8;
/// What the rest of the camera calls: the requests, then the values.
const OPEN: u32 = 0x76d8f8;
const CLOSE: u32 = 0x76d950;
const CREATE: u32 = 0x76fce4;
const DRIVE_BY: u32 = 0x76e1ac;
const DRIVE_AT: u32 = 0x76e2d0;
const DRIVE_INTO: u32 = 0x76e4d4;
/// These two write to where their arguments say.
const GIVE_KEPT: u32 = 0x76fb54;
const ZOOM_NOW: u32 = 0x76fbac;
const DOORS: [u32; 41] = [OPEN, CLOSE, CREATE, DRIVE_BY, DRIVE_AT, DRIVE_INTO, GIVE_KEPT, ZOOM_NOW, SHOW_PLACE, 0x76d9a8, 0x76d9b8, 0x76d9ec, 0x76da28, 0x76da38, 0x76da48, 0x76da84, 0x76dac4, 0x76dad4, 0x76dba4, 0x76dbb4, 0x76dbc4, 0x76e3d4, 0x76e450, 0x76e4b0, 0x76e654, 0x76e73c, 0x76f1a0, 0x76f2ec, 0x76f32c, 0x76f340, 0x76f360, 0x76f394, 0x76f420, 0x76f438, 0x76f5dc, 0x76f660, 0x76fc4c, 0x76fe1c, 0x76ffd4, ZOOM_INDEX, 0x768b9c];
const READ_ZOOM: u32 = 0x744d3c;
/// Notes which lens it is.
const KEEP_LENS: u32 = 0x744cc4;
/// Which drives go alone: eight words for each of 11 kinds, for two ways of the camera.
const ALONE: u32 = 0x818b00;
/// How much of a start its asker knows. Stock has two words for the state after its first answer, ours one.
const TOLD_START: u32 = 0x955e8c;
/// The lens's tables that a start asks, with the number of words each takes from the stack. They run themselves.
const ASKED: [(u32, usize); 5] = [(0x74bdd4, 14), (0x7499a0, 1), (0x748730, 2), (0x74b5fc, 6), (0x74a76c, 0)];
/// Where stock's start and ours ask them from.
const ASKERS: std::ops::Range<u32> = MINE;
/// Whether the lens is the one whose place was kept.
const SAME_LENS: u32 = 0x744ce0;
const RECEIVE: u32 = 0x725318;
/// Whether the zoom goes first.
const ZOOM_FIRST: u32 = 0x74e5c0;
/// Ends what came at the wrong time. For the requests that ours leaves out it is all that happens.
const REJECT: u32 = 0x7675e8;
/// The task, and its way into the machines.
const TASK: u32 = 0x75fe54;
/// The content of the task's last message.
const MESSAGE: u32 = 0x972ea4;
const WHOLE: u32 = 0x75e838;
const LEFT_OUT: [u32; 7] = [0x15, 0x16, 0x18, 0x19, 0x1a, 0x1c, 0x1d];
/// Writes down where the focus goes, by the number of who asks.
const AIM_AT: u32 = 0x768da0;
/// The places that are as good as the wanted one, and the way within the limits of request `0x420f`.
const GOOD_PLACES: u32 = 0x74bd64;
const WAY_IN_LIMITS: u32 = 0x74baf4;
/// Where lens control calls from.
const MINE: std::ops::Range<u32> = 0x75e000..0x76f400;
/// [`GOOD_PLACES`] itself: its first instruction and a jump to its second.
const NESTED: u32 = END + 0x300;
/// Stock's note of a request that does not fit. Ours makes none.
const MISFIT: u32 = 0x7420b4;
const SERVICES: [u32; 61] = [
    WARMTH,     RECEIVE, ZOOM_FIRST, TOLD - 4, TOLD + 4, TOLD + 8, TOLD + 12, GOOD_PLACES, WAY_IN_LIMITS, TOLD, MISFIT, SAME_LENS, WANTS[0], WANTS[1], WANTS[2], WANTS[3], WANTS[4], NOTE_TIME, SINCE, COPYING[0], COPYING[1], MASK, UNMASK, TIMER_START, TIMER_CANCEL, HOLD_PIN, AWAIT_EDGE, PHASE, WATCH, UNWATCH, CURRENT_TASK, NOTIFY, FORGET, SEND, LOG, ASK_PLACE, ASK_APERTURE, ASK_SWITCHES, ASK_ZOOM, ASK_UNKNOWN, ASK_IRIS, REST, END, NEXT, CHECK, ASKER, 0x742154, GROUPS[0], GROUPS[1], GROUPS[2], GROUPS[3], TELL_ZOOM, READ_ZOOM, KEEP_LENS, PICTURE_PLACE, PICTURE_TAKES, STATUS_BIT, CRITICAL[0], CRITICAL[1], OPEN_QUEUE, START_TASK,
];

/// The states of the machines of requests `0x4202` and `0x4203`, and the requests with their askers.
const MACHINES: u32 = 0x957060;
const NEW: u32 = MACHINES + 0x10;
const JOBS: u32 = 0x95dc24;
/// The place the focus had when the camera went to sleep.
const SLEPT: u32 = 0x91988c;
/// The states of the machines, as a word of [`Guest::answers`].
const STATES: usize = 0x98 / 4 + 1;
/// A machine that drives the focus: its entry, its place among stock's 17, the states it can have, its events, the request itself first.
struct Machine { entry: u32, slot: usize, states: &'static [u32], events: &'static [u32] }
const FOCUS_MACHINES: [Machine; 9] = [
    Machine { entry: 0x75f078, slot: 3, states: &[0, 1, 2, 3, 4, 5, 6], events: &[0xb, 0x5c, 0x46, 0x33, 0x39, 0x13, 0x40, 0x45] },
    Machine { entry: 0x75f1e4, slot: 4, states: &[0, 1, 2], events: &[0xf, 0x33, 0x35, 0x13, 0x40, 0x45] },
    Machine { entry: 0x75f300, slot: 5, states: &[0, 1, 2, 3, 4], events: &[5, 0x33, 0x13, 0x40, 0x45] },
    Machine { entry: 0x75f3f4, slot: 6, states: &[0, 1, 2, 3, 4], events: &[6, 0x33, 0x13, 0x40, 0x45] },
    Machine { entry: 0x75f4ec, slot: 7, states: &[0, 1, 2, 3, 4, 5, 6], events: &[0xc, 0x5c, 0xd, 0xe, 0x34, 0x39, 0x13, 0x40, 0x45] },
    // Its states 1, 2, 3 and 5 come only from `0x766c3c`, which always says 0.
    Machine { entry: 0x75f7a8, slot: 10, states: &[0, 4, 6, 7, 8], events: &[4, 0x24, 0x2a, 0x33, 0x13, 0x40, 0x45] },
    Machine { entry: 0x75fad4, slot: 14, states: &[0, 1, 2, 3], events: &[7, 0x24, 9, 8, 0x2a, 0x38, 0x13, 0x40, 0x45] },
    Machine { entry: 0x75fc50, slot: 15, states: &[0, 1], events: &[0x10, 0x36] },
    Machine { entry: 0x75fcd0, slot: 16, states: &[0, 1, 2, 3, 4, 5], events: &[0x11, 0x12, 0x37, 0x13, 0x40, 0x45] },
];
/// Any other event.
const NOT_MINE: u32 = 0x60;
/// The machines above them, by slot. The first one's states 4, 7 and 14 come from `0x766e08` and `0x765584`, which always say 1, and from `0x767538`, which always says 0, its state 15 from requests that ours leaves out, the third one's state 5 from `0x7665b0`, which never says 4.
const UPPER: [(usize, &[u32]); 4] = [(0, &[0, 1, 2, 3, 5, 6, 8, 9, 10, 11, 12, 13]), (1, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]), (2, &[0, 1, 2, 3, 4]), (13, &[0, 1])];
/// Who asks for a goal, and a number that asks for none. Stock's `0x2a` is for a drive it never makes.
const GOALS: [u32; 9] = [4, 5, 6, 7, 0xf, 0x1e, 0x20, 0x54, 8];
/// Every event that means something to one of the machines, with one that means nothing.
const DRIVING: [u32; 15] = [0xb, 0xc, 0xd, 0xe, 0xf, 0x10, 0x11, 0x12, 5, 0x39, 0x3a, 0x13, 0x45, 0x46, 0x33];
const PLACING: [u32; 8] = [4, 6, 7, 9, 0x33, 0x38, 0x40, 0x45];
fn event(random: &mut Random) -> u32 { if random.one_in(12) { return random.pick(&LEFT_OUT); } match random.below(3) { 0 => random.pick(&DRIVING), 1 => random.pick(&PLACING), _ => random.pick(&EVENTS) } }
const EVENTS: [u32; 48] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0xa, 0xb, 0xc, 0xd, 0xe, 0xf, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1c, 0x1d, 0x1e, 0x20, 0x31, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3c, 0x3f, 0x40, 0x41, 0x45, 0x46, 0x4c, NOT_MINE];
/// Whether lens control's machines drive the focus here, and not an order straight to it.
fn by_machine(entry: u32) -> bool { matches!(entry, START_NEW | TASK | WHOLE | ALONG_EVENT) || focus_machine(entry).is_some() }
fn focus_machine(entry: u32) -> Option<&'static Machine> { FOCUS_MACHINES.iter().find(|machine| machine.entry == entry) }
/// The machine of the aperture along with a drive.
const ALONG_EVENT: u32 = 0x766228;
const ALONG: u32 = 0x95b39c;
const START_NEW: u32 = 0x75f680;
const START_AGAIN: u32 = 0x75f728;
const FOCUS_BY: u32 = 0x76cbf0;
const FOCUS_AT_RATE: u32 = 0x76b564;
const APERTURE_TO: u32 = 0x76c51c;
const BEGIN: u32 = 0x76b2d8;
/// Entries that need no argument.
const PLAIN: [u32; 37] = [0x76a1d8, 0x76a1ec, 0x76a20c, 0x76a224, 0x76a244, 0x76a258, 0x76a270, 0x76a290, 0x76a2b0, 0x76a2c8, 0x76a2dc, 0x76a2f8, 0x76a310, 0x76a328, 0x76a3d8, 0x76a42c, 0x76a490, 0x76a4a8,
    0x76a768, 0x76aab8, 0x76af94, 0x76b00c, 0x76b45c, 0x76b494, 0x76b4b4, 0x76b50c, 0x76b8b4, 0x76b9ac, 0x76b9f8, 0x76be84, 0x76bfb0, 0x76c188, 0x76c328, 0x76c338, 0x76c39c, 0x76a5fc, 0x76c318];
const READINGS: [u32; 6] = [0x76be84, 0x76be84, 0x76bfb0, 0x76c188, 0x76c39c, 0x76a42c];
/// Entries whose result stock leaves to chance.
const NOTHING: [u32; 24] = [OPEN, CLOSE, 0x76e73c, 0x76f660, 0x76f32c, SHOW_PLACE, GIVE_KEPT, ZOOM_NOW, CREATE, AIM_AT, TASK, 0x76a1d8, 0x76a244, 0x76a2c8, 0x76a3d8, 0x76a42c, 0x76aab8, 0x76b00c, 0x76b2d8, 0x76be84, 0x76bfb0, 0x76c068, 0x76c188, 0x76c338];
/// Requests stock can make and the camera never does. Ours only calls the asker back.
const REFUSED: [u32; 2] = [0x76c8f4, 0x76ca68];

/// Stock's functions that go on into code ours replaces. Only such code called them.
const LEFT_WITHOUT_CALLERS: [(u32, u32); 7] = [(0x769318, 0x769384), (0x76ceb4, 0x76cee0), (0x76cee0, 0x76cf0c), (0x76cfec, 0x76cffc), (0x76d098, 0x76d0b0), (0x76d128, 0x76d14c), (0x76d14c, 0x76d170)];
/// The first byte of the image's data.
const DATA_FROM: u32 = 0x780000;
/// Direct branches from the code of stock that stays into replaced code, past its entries, and calls of the functions above.
fn ways_in(stock: &[u8], elf: &[u8]) -> Result<Vec<String>> {
    let owned = |at: u32| OWNED.iter().any(|(from, to)| (*from..*to).contains(&at));
    let entries: BTreeSet<u32> = symbols(elf)?.into_iter().filter(|(name, _)| name.starts_with("xm1_")).map(|(_, at)| at).collect();
    let code = stock.chunks_exact(4).enumerate().map(|(index, word)| (IMAGE4 + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))).take_while(|(at, _)| *at < DATA_FROM);
    let branches = code.filter(|(at, word)| word >> 25 & 7 == 5 && word >> 28 != 15 && !owned(*at)).map(|(at, word)| (at, at.wrapping_add(8).wrapping_add(((word << 8) as i32 >> 6) as u32)));
    Ok(branches.filter(|(at, to)| {
        let without_callers = LEFT_WITHOUT_CALLERS.iter().any(|(from, end)| (*from..*end).contains(at));
        owned(*to) && !entries.contains(to) && !without_callers || LEFT_WITHOUT_CALLERS.iter().any(|(from, _)| from == to)
    }).map(|(at, to)| format!("{at:x} goes to {to:x}")).collect())
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }
    fn below(&mut self, count: u64) -> u32 { (self.next() % count) as u32 }
    fn one_in(&mut self, count: u64) -> bool { self.below(count) == 0 }
    fn pick(&mut self, from: &[u32]) -> u32 { from[self.below(from.len() as u64) as usize] }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect {
    /// Whether the message gives a function for the answer, then the commands.
    Post { task: u32, request: u16, sender: u8, asks: bool, commands: Vec<u32> },
    Ask(u32, [u32; 3]),
    HoldPin(u32),
    AwaitRelease(bool),
    WatchAperture(bool),
    WatchOther(Vec<u32>),
    WaitAtRest(u32),
    AskerCalled,
    AskerTold(Vec<u32>),
    Announce(u32, [u32; 2]),
    Tables(u32, Vec<u32>),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Own { TimerStarted(u32), TimerCancelled, Drive(u32) }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Step { Call { entry: u32, arguments: [u32; 8] }, Released, AtRest, IrisChanged, Late }
/// What the lens says to the readings of one step, which of its answers fails, and after which it is taken off.
#[derive(Clone, Debug, Serialize)]
struct Lens { phase: u32, unknown: [u32; 3], zoom: [u32; 2], place: u32, aperture: [u32; 2], switches: [u32; 3], failing: Option<usize>, gone_after: Option<usize>, at_rest: u32, ticks: u32, wants: [u32; 5] }
#[derive(Clone, Debug, Serialize)]
struct Case { tick: u32, words: Vec<(u32, u32)>, settings: Vec<(u32, u8)>, steps: Vec<(Step, Lens)> }

#[derive(Clone, Copy, Debug)]
struct Pending { callback: u32, status: u32, value: Answer }
#[derive(Clone, Copy, Debug)]
enum Answer { None, Word(u32), Words([u32; 3]) }

#[derive(Default)]
struct State {
    lens: Option<Lens>,
    /// The task's next message, and the states the machines have then.
    message: Option<(u32, u32, Vec<u32>)>,
    answered: usize,
    pending: VecDeque<Pending>,
    events: u32,
    pin: u32,
    poll: u32,
    iris: u32,
    /// The pin is free already when a movement waits for it.
    released: bool,
    /// The link answers nothing.
    silent: bool,
    waits: u32,
    /// The lens never lets go of the pin.
    stuck: bool,
    timers: BTreeMap<u32, u32>,
    next_timer: u32,
    effects: Vec<Effect>,
    own: Vec<Own>,
    masked: bool,
    finished: bool,
    executed: BTreeSet<u32>,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks point into the other fields.
struct Guest { deepest: u32, cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, bank: u32, image: Vec<(u32, Vec<u32>)>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) { unsafe { parts(data) }.1.executed.insert(address as u32); }
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if let Err(error) = serve(cpu, state, address as u32) { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}

unsafe fn asked(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let found = (|| -> Result<()> {
        if !ASKERS.contains(&get(cpu, arm::CORE[14])?) { return Ok(()); }
        let (at, count) = ASKED.into_iter().find(|(at, _)| u64::from(*at) == address).ok_or("no table")?;
        let mut given = (0..4).map(|index| get(cpu, arm::CORE[index])).collect::<Result<Vec<_>>>()?;
        given.extend(words(cpu, get(cpu, arm::CORE[13])?, 4 * count)?);
        for word in &mut given { if (END..END + 0x20000).contains(word) { *word = 0; } }
        state.effects.push(Effect::Tables(at, given));
        Ok(())
    })();
    if let Err(error) = found { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}
fn serve(cpu: &dyn Cpu, state: &mut State, at: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let answer = |value: u32| set(cpu, arm::CORE[0], value);
    let lens = state.lens.clone().ok_or("no lens")?;
    let later = |state: &mut State, callback: u32, value: Answer| {
        if state.silent { return; }
        let status = u32::from(lens.failing == Some(state.answered));
        state.answered += 1;
        state.pending.push_back(Pending { callback, status, value });
    };
    match at {
        END => { state.finished = true; cpu.stop() }
        MASK => { state.masked = true; answer(0x13) }
        UNMASK => if std::mem::take(&mut state.masked) { Ok(()) } else { Err("changes the deadline with interrupts on".into()) },
        LOG | 0x7235d8 | 0x7236b0 | MISFIT => Ok(()),
        _ if GROUPS.contains(&at) => { state.effects.push(Effect::Announce(at, [argument(0)?, 0])); answer(0) }
        TELL_ZOOM => { state.effects.push(Effect::Announce(at, [argument(0)?, 0])); Ok(()) }
        PICTURE_PLACE => { state.effects.push(Effect::Tables(at, vec![argument(0)?, argument(1)?, argument(2)?, argument(3)?, words(cpu, get(cpu, arm::CORE[13])?, 4)?[0]])); answer(lens.ticks) }
        PICTURE_TAKES => { state.effects.push(Effect::Announce(at, [argument(0)?, 0])); Ok(()) }
        STATUS_BIT => answer(lens.ticks & 1),
        _ if CRITICAL.contains(&at) => { state.effects.push(Effect::Announce(at, [0; 2])); Ok(()) }
        WARMTH => put(cpu, argument(0)?, &[u32::from(lens.ticks % 9 == 0), lens.ticks & 0xff]),
        OPEN_QUEUE => { let mut given = vec![argument(0)?]; given.extend(words(cpu, argument(1)?, 8)?); state.effects.push(Effect::Tables(at, given)); answer(u32::from(lens.ticks % 4 == 0)) }
        // The name's letters for its address.
        START_TASK => { let mut given = words(cpu, argument(0)?, 28)?; let name = words(cpu, given[1] & !3, 12)?; let from = (given[1] & 3) as usize; let letters: Vec<u8> = name.iter().flat_map(|word| word.to_le_bytes()).skip(from).take(7).collect(); given.remove(1); given.extend(letters.iter().map(|letter| u32::from(*letter))); state.effects.push(Effect::Tables(at, given)); answer(0) }
        // The zoom may have turned since the lens was asked.
        READ_ZOOM => put(cpu, argument(0)?, &[lens.zoom[0], lens.zoom[1] ^ u32::from(lens.ticks % 3 == 0)]),
        KEEP_LENS => { state.effects.push(Effect::Announce(at, [0; 2])); cpu.write_memory(u64::from(argument(0)?), &[0x5e; 18]) }
        0x742154 => cpu.write_memory(u64::from(argument(0)?), &vec![argument(1)? as u8; argument(2)? as usize]),
        CURRENT_TASK => answer(0x32),
        NOTE_TIME => { put(cpu, argument(0)?, &[0x1234])?; answer(0) }
        SINCE => answer(lens.ticks * 40),
        SAME_LENS => answer(u32::from(argument(0)? == RUNTIME + 0x120 && lens.ticks % 3 != 0)),
        // They take the request as their argument, so another one gives another answer.
        _ if let Some(which) = WANTS.iter().position(|want| *want == at) => answer(lens.wants[which] ^ (argument(0)? & 1) * u32::from(which == 1)),
        PHASE => answer(if lens.gone_after.is_some_and(|answers| state.answered > answers) { 0 } else { lens.phase }),
        FORGET => { state.events = 0; answer(0) }
        NOTIFY => {
            if argument(0)? != 0x32 { return Err("wakes another task".into()); }
            state.events |= argument(1)?;
            answer(0)
        }
        NEXT => {
            if state.pending.is_empty() && state.waits == PIN_FREE {
                let ends = if state.stuck { state.timers.pop_last().map_or(0, |(_, late)| late) } else { std::mem::take(&mut state.pin) };
                if ends == 0 { return Err("waits for a pin that nobody holds".into()); }
                return set(cpu, arm::CORE[12], ends);
            }
            let pending = state.pending.pop_front().ok_or("waits for what nothing brings")?;
            let value = match pending.value { Answer::Word(word) => word, _ => DATA };
            if let Answer::Words(data) = pending.value { put(cpu, DATA, &data)?; }
            for (register, value) in [(0, pending.status), (1, value), (12, pending.callback)] { set(cpu, arm::CORE[register], value)?; }
            Ok(())
        }
        CHECK => {
            let (bits, seen) = (argument(0)?, argument(1)?);
            state.waits = bits;
            let there = state.events & bits;
            if state.silent && there == 0 {
                if argument(2)? != 5000 { return Err("waits for another time".into()); }
                set(cpu, arm::CORE[12], 1)?;
                return answer(1);
            }
            if there != 0 && seen != 0 { put(cpu, seen, &[there])?; }
            set(cpu, arm::CORE[12], there)?;
            answer(0)
        }
        _ if (TOLD - 4..=TOLD + 12).contains(&at) => { let told = (0..(at + 8 - TOLD) / 4).map(|index| argument(index as usize)).collect::<Result<_>>()?; state.effects.push(Effect::AskerTold(told)); Ok(()) }
        ZOOM_FIRST => answer(lens.ticks & 1),
        RECEIVE => {
            if [argument(0)?, argument(2)?] != [0x32, u32::MAX] { return Err("receives otherwise".into()); }
            let Some((number, bytes, machines)) = state.message.take() else { state.finished = true; return cpu.stop(); };
            let header = argument(1)?;
            if words(cpu, MACHINES, 0x20)?.iter().any(|word| *word != 0) || words(cpu, MACHINES + 0x20, 4)?[0] & 0xffff != 0 { return Err("starts with machines at work".into()); }
            put(cpu, MACHINES, &machines)?;
            let to = words(cpu, header + 8, 4)?[0];
            if to != header + 12 { return Err(format!("wants the message's content at {to:x}")); }
            // The request's own room gives its content, and is spoiled until the task has filled it.
            let content = if number < 33 { words(cpu, JOBS + 44 * number + 8, 36)? } else { vec![0x5a5a_5a5a; 9] };
            put(cpu, to, &content)?;
            if number < 33 && words(cpu, JOBS + 44 * number, 4)?[0] == 0 { put(cpu, JOBS + 44 * number + 8, &vec![0xa5a5_a5a5; bytes as usize / 4])?; }
            put(cpu, header, &[0x4200 + number | 0x4400_0000, bytes, to])?;
            answer(0)
        }
        // Stock's own tables ask it too.
        GOOD_PLACES if !MINE.contains(&get(cpu, arm::CORE[14])?) => set(cpu, arm::CORE[15], NESTED),
        GOOD_PLACES => {
            let more = words(cpu, get(cpu, arm::CORE[13])?, 0x20)?;
            state.effects.push(Effect::Tables(at, vec![argument(0)?, argument(1)?, argument(2)?, argument(3)?, more[0], more[3], more[4], more[5], more[6], more[7]]));
            let (place, spread) = (words(cpu, PLACE, 4)?[0] as i32 as i16, (lens.ticks % 7) as i16);
            for (to, end) in [(more[1], place.wrapping_sub(spread).wrapping_add(lens.at_rest as i16 * 3)), (more[2], place.wrapping_add(spread))] { cpu.write_memory(u64::from(to), &end.to_le_bytes())?; }
            answer(0)
        }
        WAY_IN_LIMITS => {
            let more = words(cpu, get(cpu, arm::CORE[13])?, 0x10)?;
            state.effects.push(Effect::Tables(at, vec![argument(0)?, argument(1)?, argument(2)?, argument(3)?, more[0], more[1], more[2]]));
            put(cpu, more[3], &[lens.ticks % 3])?;
            answer(i32::from(lens.place as i16 >> 4) as u32)
        }
        ASKER => { state.effects.push(Effect::AskerCalled); Ok(()) }
        HOLD_PIN => { state.effects.push(Effect::HoldPin(argument(0)?)); Ok(()) }
        AWAIT_EDGE => {
            if argument(0)? != 1 { return Err("waits for the other edge".into()); }
            state.pin = argument(1)?;
            state.effects.push(Effect::AwaitRelease(state.pin != 0));
            // The service then runs the function itself, and the caller's return address is still in place.
            if state.pin != 0 && std::mem::take(&mut state.released) { set(cpu, arm::CORE[15], std::mem::take(&mut state.pin))?; }
            answer(0)
        }
        WATCH => {
            let given = [argument(0)?, argument(1)?, argument(2)?];
            if given == [2, 10, 1] { state.poll = argument(3)?; state.effects.push(Effect::WatchAperture(true)); } else { if given[0] == 31 { state.iris = argument(3)?; } state.effects.push(Effect::WatchOther(given.to_vec())); }
            answer(0)
        }
        UNWATCH => {
            if argument(0)? == 2 { state.poll = 0; state.effects.push(Effect::WatchAperture(false)); } else { state.effects.push(Effect::WatchOther(vec![argument(0)?])); }
            answer(0)
        }
        TIMER_START => {
            let (ticks, repeats, callback, handle) = (argument(0)?, argument(1)?, argument(2)?, argument(3)?);
            if repeats != 0 { return Err("a repeating timer".into()); }
            state.next_timer += 1;
            state.timers.insert(state.next_timer, callback);
            state.own.push(Own::TimerStarted(ticks));
            put(cpu, handle, &[state.next_timer])?;
            answer(0)
        }
        TIMER_CANCEL => {
            let handle = argument(0)?;
            state.timers.remove(&handle).ok_or("cancels no timer")?;
            state.own.push(Own::TimerCancelled);
            answer(0)
        }
        REST => { state.effects.push(Effect::WaitAtRest(argument(0)?)); answer(lens.at_rest) }
        ASK_UNKNOWN => { state.effects.push(Effect::Ask(at, [0; 3])); later(state, argument(0)?, Answer::Words(lens.unknown)); Ok(()) }
        ASK_ZOOM => { state.effects.push(Effect::Ask(at, [0; 3])); later(state, argument(0)?, Answer::Words([lens.zoom[0], lens.zoom[1], 0])); Ok(()) }
        ASK_SWITCHES => { state.effects.push(Effect::Ask(at, [0; 3])); later(state, argument(0)?, Answer::Words(lens.switches)); Ok(()) }
        ASK_IRIS => { state.effects.push(Effect::Ask(at, [0; 3])); later(state, argument(0)?, Answer::None); Ok(()) }
        ASK_PLACE | ASK_APERTURE => {
            state.effects.push(Effect::Ask(at, [argument(1)? & 0xff, argument(2)? & 0xff, argument(3)? & 0xff]));
            later(state, argument(0)?, if at == ASK_PLACE { Answer::Word(lens.place) } else { Answer::Words([lens.aperture[0], lens.aperture[1], 0]) });
            Ok(())
        }
        SEND => {
            let header = words(cpu, argument(1)?, 12)?;
            let request = header[0] as u16;
            let (asks, commands) = if header[1] == 0x30 {
                let payload = words(cpu, header[2], 0x30)?;
                if payload[0] != 0 { later(state, payload[0], Answer::Words([0; 3])); }
                let count = payload[11] & 0xff;
                if count > 10 { return Err(format!("{count} commands")); }
                (payload[0] != 0, payload[1..=count as usize].to_vec())
            } else if header[1] == 0 { (false, Vec::new()) } else if header[1] % 4 == 0 && header[1] < 0x30 { (false, words(cpu, header[2], header[1] as usize)?) } else { return Err(format!("posts {header:x?}")) };
            if drives(request).is_some() { state.own.push(Own::Drive(words(cpu, DEADLINE, 4)?[0])); }
            state.effects.push(Effect::Post { task: argument(0)?, request, sender: (header[0] >> 16) as u8, asks, commands });
            answer(u32::from(argument(0)? == 0x32 && lens.ticks % 8 == 7))
        }
        _ => Err(format!("no service at {at:#x}")),
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
/// What one step leaves: the result where stock gives one, the effects, the lens's state and its last answers.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Outcome { result: Option<u32>, effects: Vec<Effect>, runtime: Vec<u32>, answers: Vec<u32>, forgets: bool }

impl Guest {
    fn open(stock: &[u8], capture: &[u8], owned: Option<&[(u32, Vec<u8>)]>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, 0x4000_0000] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x20000, 7)?;
        cpu.write_memory(0, &capture[..RAM_BYTES])?;
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        let bank = words(&*cpu, BANK_POINTER, 4)?[0];
        let (page, inside) = (bank & !0xfff, (bank & 0xfff) as usize);
        let from = (page & 0x3fff_ffff) as usize;
        cpu.map_zeroed(u64::from(page), BANK_BYTES + 0x1000, 3)?;
        cpu.write_memory(u64::from(page), capture.get(from..from + BANK_BYTES + inside).ok_or("the capture lacks the settings")?)?;
        let state = Box::new(UnsafeCell::new(State::default()));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        if let Some(sections) = owned {
            for (start, end) in OWNED { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
            if mutation.is_none() {
                for (start, end) in OWNED {
                    let range = HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) };
                    unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range })? };
                }
            }
        }
        let first = words(&*cpu, GOOD_PLACES, 4)?[0];
        put(&*cpu, NESTED, &[first, 0xe51f_f004, GOOD_PLACES + 4])?;
        for at in SERVICES {
            put(&*cpu, at, &[RETURN])?;
            unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
        }
        for (at, _) in ASKED { unsafe { cpu.install_hook(Hook::Instruction { callback: asked, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? }; }
        let call = |from: u32, to: u32| 0xeb00_0000 | (to.wrapping_sub(from + 8) >> 2 & 0xff_ffff);
        put(&*cpu, WAIT, &[0xe51f_f004, WAITER])?;
        put(&*cpu, WAITER, &[
            0xe92d_4070, // push {r4, r5, r6, lr}
            0xe1a0_4000, // mov r4, r0
            0xe1a0_5001, // mov r5, r1
            0xe1a0_0004, // mov r0, r4
            0xe1a0_1005, // mov r1, r5
            call(WAITER + 20, CHECK),
            0xe35c_0000, // cmp r12, #0
            0x18bd_8070, // popne {r4, r5, r6, pc}
            call(WAITER + 32, NEXT),
            0xe12f_ff3c, // blx r12
            0xeaff_fff7, // b to mov r0, r4
        ])?;
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        let image = [(ALONE, 0x2c0), (RUNTIME, 0x150), (ANSWERS, 0x98), (MOVEMENTS, 0x28), (APERTURE_KIND, 4), (0x914e00, 0x100), (VERSION, 4), (CONTEXT, 4), (MACHINES, 0x24), (JOBS, 0x5ac), (SLEPT, 0x1c), (0x97430c, 0x10), (0x955e8c, 0x10), (0x95ca44, 0x10), (0x96e044, 0x10), (0x95b39c, 0x10), (bank + TABLES.0, TABLES.1)].into_iter().map(|(at, bytes)| Ok((at, words(&*cpu, at, bytes)?))).collect::<Result<_>>()?;
        Ok(Self { deepest: 0, cpu, state, _context: context, bank, image, _ram: ram })
    }
    fn run(&mut self, entry: u32, arguments: [u32; 8]) -> Result<u32> {
        let cpu = &*self.cpu;
        for (register, value) in arguments[..4].iter().enumerate() { set(cpu, arm::CORE[register], *value)?; }
        put(cpu, STACK, &arguments[4..])?;
        // Request `0x420f` has ten arguments.
        put(cpu, STACK + 16, &[arguments[7] ^ 1, arguments[6].wrapping_add(3)])?;
        for (register, value) in [(13, STACK), (14, END)] { set(cpu, arm::CORE[register], value)?; }
        set(cpu, arm::CPSR, 0x13)?;
        self.state.get_mut().finished = false;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(1_000_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if !state.finished { return Err(format!("{entry:x} does not return")); }
        if state.masked { return Err(format!("{entry:x} leaves interrupts masked")); }
        get(cpu, arm::CORE[0])
    }
    fn begin(&mut self, case: &Case) -> Result<()> {
        let executed = std::mem::take(&mut self.state.get_mut().executed);
        *self.state.get_mut() = State { executed, ..State::default() };
        for (at, words) in &self.image { put(&*self.cpu, *at, words)?; }
        put(&*self.cpu, MOVEMENTS, &[0; 10])?;
        put(&*self.cpu, DEADLINE, &[0])?;
        for (at, word) in &case.words { put(&*self.cpu, *at, &[*word])?; }
        for (key, value) in &case.settings { self.cpu.write_memory(u64::from(self.bank + key), &[*value])?; }
        Ok(())
    }
    /// `None` for a step that this guest has nothing to do for.
    fn step(&mut self, step: Step, lens: &Lens) -> Result<Option<Outcome>> {
        let state = self.state.get_mut();
        state.lens = Some(lens.clone());
        // Every event is there from before, so that a wait without a clean slate ends too early.
        (state.answered, state.pending, state.effects, state.own, state.events) = (0, VecDeque::new(), Vec::new(), Vec::new(), u32::MAX);
        let (entry, arguments) = match step {
            Step::Call { entry, arguments } => (entry, arguments),
            // The edge takes the function with it.
            Step::Released => (std::mem::take(&mut state.pin), [0; 8]),
            Step::Late => (state.timers.pop_last().map_or(0, |(_, late)| late), [0; 8]),
            Step::AtRest => (state.poll, [0; 8]),
            Step::IrisChanged => (state.iris, [0; 8]),
        };
        if entry == 0 { return Ok(None); }
        // A drive that comes at the wrong time is answered to the asker its message names first.
        if entry == CREATE { put(&*self.cpu, MESSAGE, &[0xa5a5_a5a5; 9])?; }
        if matches!(entry, GIVE_KEPT | ZOOM_NOW) { put(&*self.cpu, DATA, &[0xa5a5_a5a5; 8])?; }
        if entry == WHOLE { put(&*self.cpu, MESSAGE, &[TOLD + 4])?; }
        if entry == TASK {
            let machines = words(&*self.cpu, MACHINES, 0x24)?;
            // The number that stock looks at before it has any message.
            put(&*self.cpu, MESSAGE - 12, &[0x42ff, 0, 0])?;
            self.state.get_mut().message = Some((arguments[0], arguments[1], machines));
        }
        put(&*self.cpu, STACK - 0x800, &[0xa5a5_a5a5; 0x200])?;
        let result = self.run(entry, arguments)?;
        let untouched = words(&*self.cpu, STACK - 0x800, 0x800)?.iter().take_while(|word| **word == 0xa5a5_a5a5).count() as u32;
        self.deepest = self.deepest.max(0x800 - 4 * untouched);
        if entry == CREATE { let inbox = words(&*self.cpu, MESSAGE, 36)?; self.state.get_mut().effects.push(Effect::Tables(entry, inbox)); }
        if matches!(entry, GIVE_KEPT | ZOOM_NOW) { let given = words(&*self.cpu, DATA, 0x20)?; self.state.get_mut().effects.push(Effect::Tables(entry, given)); }
        let nothing = !matches!(step, Step::Call { .. }) || NOTHING.contains(&entry);
        let state = self.state.get_mut();
        if !state.pending.is_empty() { return Err(format!("{entry:x} leaves an answer unread")); }
        Ok(Some(Outcome { result: (!nothing).then_some(result), effects: std::mem::take(&mut state.effects), forgets: state.events & !PIN_FREE == 0, runtime: self.runtime()?, answers: self.answers()? }))
    }
    /// Without what only stock's own replaced code reads: what a request waits for, and two words of the zoom.
    fn runtime(&self) -> Result<Vec<u32>> {
        let mut runtime = words(&*self.cpu, RUNTIME, 0x150)?;
        runtime[0xa0 / 4..0xac / 4].fill(0);
        runtime[0x90 / 4..0x98 / 4].fill(0);
        Ok(runtime)
    }
    /// Without the failures of orders: stock has a word for each kind, ours one for all.
    fn answers(&self) -> Result<Vec<u32>> {
        let mut answers = words(&*self.cpu, ANSWERS, 0x98)?;
        for at in (0x24..0x54).chain(0x58..0x6c).step_by(4) { answers[at / 4] = 0; }
        answers.extend(words(&*self.cpu, APERTURE_KIND, 4)?);
        answers.extend(words(&*self.cpu, MACHINES, 0x24)?);
        answers.extend(words(&*self.cpu, ALONG, 4)?);
        answers.extend(words(&*self.cpu, JOBS, 0x5ac)?);
        answers.push(match words(&*self.cpu, TOLD_START, 4)?[0] & 0xffff { 2 => 1, told => told });
        Ok(answers)
    }
    /// The lens's travel as stock's own function gives it: the lowest and the highest place of its two halves, with margins.
    fn travel(&mut self) -> Result<Option<[i32; 2]>> {
        let context = self.run(FOCUS_CONTEXT, [0; 8])?;
        let zoom = self.run(ZOOM_INDEX, [0; 8])?;
        let iris = words(&*self.cpu, RUNTIME + 0x138, 4)?[0];
        let mut ends = Vec::new();
        for half in 0..2 {
            put(&*self.cpu, STACK, &[0, ENDS, ENDS + 2, iris, 0, 1, 0, context])?;
            let cpu = &*self.cpu;
            for (register, value) in [(0, 0), (1, half), (2, zoom), (3, 0), (13, STACK), (14, END)] { set(cpu, arm::CORE[register], value)?; }
            self.state.get_mut().finished = false;
            cpu.run(Run { begin: u64::from(TRAVEL), until: None, watchdog_us: 0, instructions: Some(200_000) }).map_err(|error| error.to_string())?;
            if !self.state.get_mut().finished { return Err("the travel's function does not return".into()); }
            let word = words(cpu, ENDS, 4)?[0];
            ends.extend([i32::from(word as i16), i32::from((word >> 16) as i16)]);
        }
        let (low, high) = (*ends.iter().min().unwrap(), *ends.iter().max().unwrap());
        Ok((low < high).then_some([low, high]))
    }
}

fn case(index: usize) -> Case {
    let mut random = Random((index as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let flag = |random: &mut Random, count: u64| u32::from(random.one_in(count));
    let place = if random.one_in(4) { random.below(0x3000) as i32 - 0x800 } else { random.below(0x300) as i32 };
    let mut words = vec![(PLACE, place as u32 & 0xffff), (RUNTIME + 0xd8, random.below(0x40))];
    for at in [0xdc, 0xe0, 0xe4] { words.push((RUNTIME + at, flag(&mut random, 8))); }
    for at in [0xe8, 0xec, 0xf0] { words.push((RUNTIME + at, random.below(3))); }
    for at in [0xf4, 0xf8, 0xfc] { words.push((RUNTIME + at, flag(&mut random, 6))); }
    words.push((RUNTIME + 0x100, 1 + random.below(2)));
    for at in [0x104, 0x108, 0x10c] { words.push((RUNTIME + at, random.below(2))); }
    words.push((APERTURE_KIND, random.pick(&[0, 1, 2, 10])));
    words.push((RUNTIME, if random.one_in(2) { 0 } else { random.below(8) }));
    for at in [4, 0x20] { words.push((RUNTIME + at, random.below(8) << 16 | random.below(3))); }
    words.push((RUNTIME + 0x1c, random.below(8)));
    // The goal before the last one, and the zoom since.
    words.extend([(RUNTIME + 0x24, random.below(0x1_0000)), (RUNTIME + 0x58, random.below(0x100)), (RUNTIME + 0x70, random.below(8)), (RUNTIME + 0x74, random.below(2)), (RUNTIME + 0x78, random.below(3)), (RUNTIME + 0x7c, random.below(3)), (RUNTIME + 0x98, random.below(0x100))]);
    for at in [0x80, 0x84] { words.push((RUNTIME + at, random.below(0x40).wrapping_sub(0x20) & 0xffff | random.below(0x40) << 16)); }
    words.extend([(JOBS + 0x588, random.below(8)), (JOBS + 0x58c, random.below(8) << 16 | random.below(3)), (JOBS + 0x590, random.below(2)), (JOBS + 0x530, random.below(3))]);
    words.push((CONTEXT, random.below(2) << 8));
    words.push((VERSION, random.pick(&[0, 0xc7, 0xc8, 0xa1a2, 0xffff, 0x2525]) << 16));
    words.push((NEW, random.below(3) | random.below(2) << 16));
    let maybe = |random: &mut Random, count: u64, value: u32| if random.one_in(count) { 0 } else { value };
    words.extend([(JOBS + 0x8c, maybe(&mut random, 4, ASKER)), (RUNTIME + 0x88, maybe(&mut random, 4, TOLD)), (JOBS + 0x74, maybe(&mut random, 4, TOLD)), (JOBS + 0x78, maybe(&mut random, 4, ASKER)), (RUNTIME + 0xc4, ASKER), (RUNTIME + 0xc8, ASKER), (JOBS + 0x90, random.below(2)), (RUNTIME + 0x148, if random.one_in(2) { 0x8000_0000 } else { random.below(0x2000) }), (RUNTIME + 0xb0, random.below(2))]);
    words.extend([(RUNTIME + 0x110, if random.one_in(3) { 0x8000 } else { random.below(0x300) }), (RUNTIME + 0x114, random.below(4)), (RUNTIME + 0x11c, random.below(4)), (SLEPT, u32::from(random.one_in(4))), (SLEPT + 0xc, random.below(0x300)), (SLEPT + 0x10, random.below(4)), (SLEPT + 0x18, random.below(4))]);
    // Request `0x420b` with its drive, and the aperture along with it.
    let distance = random.below(0x200).wrapping_sub(0x100);
    words.extend([(ALONG, random.below(2)), (RUNTIME + 0xb0, random.below(2)), (JOBS + 0x1ec, maybe(&mut random, 4, ASKER)), (JOBS + 0x1f0, distance & 0xffff), (JOBS + 0x1f4, random.below(3)),
        (JOBS + 0x1fc, random.below(3)), (JOBS + 0x200, random.pick(&[0, 1, 5, 6, 7, 9, 10, 11, 23])), (JOBS + 0x204, random.below(4)), (JOBS + 0x344, random.pick(&[0, 1, 1, ASKER])), (JOBS + 0x34c, maybe(&mut random, 3, ASKER)), (JOBS + 0x360, random.below(12))]);
    // The other focus requests with their drives.
    let mut states = [0; 17];
    for machine in &FOCUS_MACHINES { states[machine.slot] = if random.one_in(3) { 0 } else { random.pick(machine.states) }; }
    for (slot, all) in UPPER { states[slot] = random.pick(all); }
    if random.one_in(3) { states[0] = 8; } else if random.one_in(2) { states[0] = random.pick(&[2, 10, 10, 11, 12, 13]); }
    for slot in [1, 2, 13] { if random.one_in(3) { states[slot] = 0; } }
    // Pairs that chance rarely meets with the machines below in the states they have then.
    let directed = random.one_in(5).then(|| [(10, 3), (9, 0x33), (9, 0x38), (12, 0x40), (11, 0x40), (8, 0x33)][random.below(6) as usize]);
    if let Some((whole, _)) = directed {
        for (slot, state) in [(0, whole), (1, random.pick(&[1, 1, 3, 6, 11])), (2, 0), (3, 6), (4, 2), (5, 4), (7, 6), (9, 0), (10, 0), (13, u32::from(whole == 9)), (14, 2 * u32::from(whole == 9))] { states[slot] = state; }
    }
    for (at, pair) in [(0, 0), (4, 2), (8, 4), (0xc, 6), (0x14, 10), (0x18, 12), (0x1c, 14), (0x20, 16)] { words.push((MACHINES + at, states[pair] | states.get(pair + 1).unwrap_or(&0) << 16)); }
    let near = |random: &mut Random| (place + random.below(0x40) as i32 - 0x20) as u32 & 0xffff;
    for at in [0xb8, 0xe4, 0x110] { words.extend([(JOBS + at, maybe(&mut random, 4, TOLD + 4)), (JOBS + at + 4, random.below(0x21)), (JOBS + at + 8, random.below(0x2000).wrapping_sub(0x400))]); }
    // The rooms that hold a request, and the wanted places of the others.
    for room in 0..33 { words.extend([(JOBS + 44 * room, u32::from(random.one_in(4))), (JOBS + 44 * room + 4, u32::from(random.one_in(4)))]); }
    for at in [0x70, 0x150, 0x170, 0x300] { words.push((JOBS + at, random.below(0x21))); }
    words.push((RUNTIME + 0xbc, random.pick(&[33, 33, 0x50, 2, 4, 5, 6, 7, 0x11])));
    words.extend([(RUNTIME + 0xc4, maybe(&mut random, 4, TOLD - 4)), (RUNTIME + 0xc8, maybe(&mut random, 4, TOLD)), (RUNTIME + 0xcc, random.below(2)), (JOBS + 0x378, maybe(&mut random, 4, TOLD)), (JOBS + 0x37c, random.below(2)), (JOBS + 0x3fc, maybe(&mut random, 4, TOLD)), (JOBS + 0x400, random.below(0x100))]);
    words.extend([(JOBS + 0x13c, maybe(&mut random, 4, TOLD + 8)), (JOBS + 0x140, random.pick(&[0, 1, 5, 0x63, 0x64, u32::MAX])), (JOBS + 0x144, random.below(0x1000)), (JOBS + 0x14c, u32::from(random.one_in(3))), (RUNTIME + 0x2c, random.below(2)), (RUNTIME + 0x10, random.below(0x100)), (RUNTIME + 0x14, random.below(0x100)), (RUNTIME + 0x18, random.below(0x1000))]);
    words.extend([(JOBS + 0x2c8, maybe(&mut random, 4, ASKER)), (JOBS + 0x2cc, [0, random.below(0x80), random.below(0x80).wrapping_neg()][random.below(3) as usize] & 0xffff | near(&mut random) << 16), (JOBS + 0x2d0, near(&mut random)), (JOBS + 0x2d4, random.below(0x18))]);
    // The askers of what ours leaves out.
    for at in [0x3a4, 0x3d0, 0x428, 0x454, 0x480, 0x4d8, 0x504] { words.push((JOBS + at, maybe(&mut random, 4, ASKER))); }
    // The start's asker, the aperture along with a drive, and which drives go alone.
    words.extend([(JOBS + 0x60, maybe(&mut random, 4, TOLD + 8)), (JOBS + 0x68, random.below(0x100)), (JOBS + 0x90, random.below(4)), (JOBS + 0x2dc, random.below(0x40)), (JOBS + 0x350, random.below(0x40)), (JOBS + 0x354, random.below(3)), (JOBS + 0x35c, random.below(3)), (TOLD_START, random.below(4))]);
    for at in [8, 0x58, 0x5c, 0x60, 0x64, 0x68, 0x6c] { words.push((RUNTIME + at, random.below(0x100))); }
    for _ in 0..6 { words.push((ALONE + 4 * random.below(0xb0), random.pick(&[0, 1, 3]))); }
    words.extend([(JOBS + 0x210, random.below(2)), (JOBS + 0x218, maybe(&mut random, 4, ASKER)), (JOBS + 0x21c, random.below(0x200).wrapping_sub(0x100) & 0xffff), (JOBS + 0x220, random.below(0x1_0000)), (JOBS + 0x224, random.below(3)), (JOBS + 0x22c, random.below(3)),
        (JOBS + 0x230, random.pick(&[0, 1, 5, 6, 7, 9, 10, 11, 23])), (JOBS + 0x234, random.below(4)), (JOBS + 0x23c, random.below(2)), (JOBS + 0x244, random.below(0x1_0000))]);
    words.extend([(JOBS + 0x29c, maybe(&mut random, 4, ASKER)), (JOBS + 0x2a0, random.below(4)), (JOBS + 0x2a4, random.below(0x2000)), (JOBS + 0x2ac, near(&mut random) | near(&mut random) << 16), (JOBS + 0x2b0, random.below(3)), (JOBS + 0x2b4, random.below(0x18)), (JOBS + 0x2bc, random.below(0x100))]);
    words.extend([(JOBS + 0x2f4, maybe(&mut random, 4, TOLD + 4)), (JOBS + 0x2f8, random.below(0x2000)), (JOBS + 0x2fc, random.below(0x18))]);
    let tick = random.next() as u32;
    let mut settings = vec![(GEAR_PLAY, random.pick(&[0, 3, 9]) as u8), (0x88ef, if random.one_in(2) { 0xf1 } else { random.below(0x100) as u8 }), (RATE_SHIFT, random.below(5) as u8), (ZOOM_COUNT, random.pick(&[1, 1, 4, 100]) as u8)];
    settings.extend((0..0x40).map(|stop| (STOP_CLASS + stop, random.below(4) as u8)));
    // The bounds of the lens's warmth, the voltage, and what lets two groups move at once.
    settings.extend([(0x3e15a1, random.below(40).wrapping_sub(8) as u8), (0x3e15df, (10 + random.below(50)) as u8), (0x3e15a2, random.below(6) as u8), (0x3e00b0, random.pick(&[0, 1, 1]) as u8)]);
    for key in [0x4071, 0x4073] { settings.extend([(key, random.below(0x100) as u8), (key + 1, random.below(8) as u8)]); }
    for key in (0x3e00b2..0x3e00be).step_by(2) { settings.extend([(key, random.below(0x100) as u8), (key + 1, random.below(3) as u8)]); }
    settings.push((STOP_COUNT, random.pick(&[0, 1, 8, 31]) as u8));
    let without = random.one_in(20);
    if without || random.one_in(3) {
        for (tables, from, count) in [(LOW_ENDS, 0xff00, 0x140), (HIGH_ENDS, 0, 0x800), (MARGINS, 0, 0x80)] {
            for key in tables {
                for place in 0..4 { let end = if without { 0 } else { from + random.below(count) & 0xffff }; settings.extend([(key + 2 * place, end as u8), (key + 2 * place + 1, (end >> 8) as u8)]); }
            }
        }
    }
    words.extend([(RUNTIME + 0x134, random.pick(&[0, 1, 3])), (RUNTIME + 0x138, if random.one_in(2) { u32::MAX } else { random.below(0x100) })]);
    let steps = (0..2 + random.below(4)).map(|number| {
        let lens = Lens {
            phase: if random.one_in(12) { random.below(6) } else { 2 },
            unknown: std::array::from_fn(|_| u32::from(random.one_in(8))),
            zoom: [flag(&mut random, 8), if random.one_in(2) { random.below(5) } else { random.below(100) | random.below(0x100) << 8 }],
            place: if random.one_in(10) { 0xffff_8000 } else { i32::from(random.next() as i16 >> 2) as u32 },
            aperture: [flag(&mut random, 8), random.next() as u32 & 0xffff], switches: std::array::from_fn(|_| random.below(2)),
            failing: random.one_in(6).then(|| random.below(5) as usize), gone_after: random.one_in(8).then(|| random.below(4) as usize), at_rest: random.below(2), ticks: random.below(300), wants: [random.below(2), if random.one_in(2) { 1 + random.below(3) } else { random.below(0x100) }, random.below(2), random.below(0x40), random.below(3)],
        };
        let step = if let (Some((_, event)), 0) = (directed, number) { Step::Call { entry: WHOLE, arguments: [event, random.below(0x21), 0, 0, 0, 0, 0, 0] } } else if number > 0 && random.one_in(2) { [Step::Released, Step::Released, Step::AtRest, Step::IrisChanged][random.below(4) as usize] } else {
            let asker = if random.one_in(6) { 0 } else { ASKER };
            let distance = random.below(0x1800) as i32 - 0xc00;
            let distance = if random.one_in(12) { i32::from(random.next() as i16) } else if random.one_in(2) { distance / 16 } else { distance } as u32;
            let (side, last) = (random.below(3), random.below(3));
            let class = random.below(0x18);
            let argument = random.next() as u32;
            let approach = random.below(3);
            let other = random.below(0x60);
            let rate = if random.one_in(2) { random.below(0x1_0000) } else { argument };
            let (entry, arguments) = match random.below(140) {
                45..=74 => (WHOLE, [event(&mut random), random.below(0x21), argument, argument, argument, argument, argument, argument]),
                112.. => {
                    let entry = random.pick(&DOORS);
                    let small = |random: &mut Random| random.below(4);
                    match entry {
                        DRIVE_BY => (entry, [asker, distance, small(&mut random), argument, side, class, last, argument]),
                        // Class 13 is the load test's.
                        DRIVE_AT => (entry, [asker, distance, small(&mut random), rate, argument, side, if class == 13 { 12 } else { class }, last]),
                        DRIVE_INTO => (entry, [asker, small(&mut random), rate, distance, distance / 2, argument, side, class]),
                        GIVE_KEPT => (entry, [DATA, 0, 0, 0, 0, 0, 0, 0]),
                        ZOOM_NOW => (entry, [DATA, DATA + 8, 0, 0, 0, 0, 0, 0]),
                        SHOW_PLACE => (entry, [distance, random.below(8), small(&mut random), argument, small(&mut random), 0, 0, 0]),
                        0x76da28 => (entry, [random.below(8), 0, 0, 0, 0, 0, 0, 0]),
                        _ => (entry, [asker, distance, argument, rate, side, class, last, argument]),
                    }
                }
                105..=111 => (AIM_AT, [random.pick(&GOALS), random.below(0x21), argument, argument, argument, argument, argument, argument]),
                75..=104 => {
                    let number = event(&mut random);
                    (TASK, [if LEFT_OUT.contains(&number) { 2 } else { number }, 4 * random.pick(&[0, 1, 2, 5, 9, 9, 9]), argument, argument, argument, argument, argument, argument])
                }
                16..=19 | 21..=44 => {
                    let machine = &FOCUS_MACHINES[random.below(9) as usize];
                    let event = match random.below(12) { 0..3 => machine.events[0], 3 => other, 4 => NOT_MINE, _ => random.pick(machine.events) };
                    (machine.entry, [event, random.below(0x21), argument, argument, argument, argument, argument, argument])
                }
                20 => (ALONG_EVENT, [random.pick(&[0x55, 0x58, 0x13, 0x40, 0x45, other]), argument, argument, argument, argument, argument, argument, argument]),
                13..=15 => {
                    let start = random.pick(&[START_NEW, START_NEW, START_AGAIN]);
                    let asked = if start == START_NEW { 2 } else { 3 };
                    let other = random.below(0x51);
                    (start, [random.pick(&[asked, asked, 0x4c, 0x4c, 0x33, other]), random.below(0x21), argument, argument, argument, argument, argument, argument])
                }
                10 if random.one_in(2) => (random.pick(&REFUSED), [asker, argument, argument, argument, argument, argument, argument, argument]),
                0 | 1 => (FOCUS_BY, [asker, distance, approach, argument, side, class, last, argument]),
                2 | 3 => (FOCUS_AT_RATE, [asker, distance, approach, rate, argument, side, class, last]),
                4 | 5 => (APERTURE_TO, [asker, random.below(0x40), random.below(3), argument, side, random.pick(&[0, 1, 2, 10]), argument, argument]),
                6 => (BEGIN, [random.below(3), argument, argument, argument, argument, argument, argument, argument]),
                7 => (0x76b3cc, [rate, argument, argument, argument, argument, argument, argument, argument]),
                8 => (0x76ac60, [random.below(5), argument, argument, argument, argument, argument, argument, argument]),
                9 => (0x76c068, [random.below(2), (random.below(3) as i32 - 1) as u32, random.below(4), argument, argument, argument, argument, argument]),
                10 => (0x76b900, [random.below(0x40), random.below(3), random.below(3), argument, argument, argument, argument, argument]),
                11 => (random.pick(&PLAIN), [argument; 8]),
                _ => (random.pick(&READINGS), [argument; 8]),
            };
            Step::Call { entry, arguments }
        };
        (step, lens)
    }).collect();
    Case { tick, words, settings, steps }
}

/// What a step of stock's did, with the travel the lens had then.
struct Known { told: u16, outcome: Option<Outcome>, before: [Vec<u32>; 2], travel: Option<[i32; 2]>, place: i32, pin: bool, polled: bool }
impl Known {
    fn drives(&self) -> bool { self.outcome.iter().flat_map(|outcome| &outcome.effects).any(|effect| matches!(effect, Effect::Post { request, .. } if drives(*request).is_some())) }
    /// Stock moves the focus of a lens whose tables give no travel. Ours does not.
    fn travels_nowhere(&self, step: Step) -> bool { matches!(step, Step::Call { entry: FOCUS_BY | FOCUS_AT_RATE, .. }) && self.travel.is_none() && self.drives() }
}

fn focus_target(effect: &mut Effect) -> Option<&mut u32> {
    match effect { Effect::Post { request: 0x721d, commands, .. } => commands.get_mut(2), _ => None }
}

#[derive(Default, Serialize)]
struct Counts(BTreeMap<String, usize>);
impl Counts { fn add(&mut self, what: impl Into<String>) { *self.0.entry(what.into()).or_default() += 1; } }

/// Stock's outcome with what ours does otherwise on purpose: a target beyond the lens's travel becomes its nearest end.
fn expected(step: Step, known: &Known, counts: &mut Counts) -> Option<Outcome> {
    let mut outcome = known.outcome.clone()?;
    if let Step::Call { arguments, .. } = step && known.travels_nowhere(step) {
        let [runtime, answers] = known.before.clone();
        return Some(Outcome { effects: vec![Effect::AskerCalled; usize::from(arguments[0] != 0)], runtime, answers, forgets: false, ..outcome });
    }
    if let Step::Call { entry, arguments } = step && (matches!(entry, FOCUS_BY | FOCUS_AT_RATE) || by_machine(entry)) {
        for effect in &mut outcome.effects {
            let Some(word) = focus_target(effect) else { continue };
            let asked = if !matches!(entry, FOCUS_BY | FOCUS_AT_RATE) { i32::from((*word >> 16) as i16) } else { known.place + i32::from(arguments[1] as i16) };
            let [low, high] = known.travel?;
            let target = asked.clamp(low, high);
            counts.add(if target == asked { "focus within the travel" } else { "focus beyond the travel" });
            if target != asked { *word = *word & 0xffff | (target as u32) << 16; }
        }
    }
    if polled_fails(step, known) { outcome.effects.retain(|effect| *effect != Effect::AwaitRelease(false)); }
    Some(outcome)
}
fn polled_fails(step: Step, known: &Known) -> bool {
    let effects = known.outcome.iter().flat_map(|outcome| &outcome.effects);
    (matches!(step, Step::Call { entry: APERTURE_TO, .. }) || matches!(step, Step::Call { entry, .. } if by_machine(entry)) && known.outcome.as_ref().and_then(drive) == Some(1)) && !effects.clone().any(|effect| *effect == Effect::AwaitRelease(true)) && effects.clone().any(|effect| *effect == Effect::AwaitRelease(false))
}

/// The movement a request begins, as its place in `Open`.
fn drives(request: u16) -> Option<usize> { [0x721d, 0x7222, 0x7218].iter().position(|drive| *drive == request) }

/// The ticks at which the movements under way began, and which of them waits for the pin.
#[derive(Default)]
struct Open { began: [Option<u32>; 3], pin: Option<usize>, asks: [Asks; 3] }
/// Who hears of a movement's end: nobody, the test's asker, or lens control itself by a message.
#[derive(Clone, Copy, Default)]
enum Asks { #[default] Nobody, Asker, Machine(u16) }
fn told_machine(mover: usize, request: u16) -> Effect {
    if mover == START { told_start() } else { Effect::Post { task: 0x32, request, sender: 0x32, asks: false, commands: if request == 0x4240 { Vec::new() } else { vec![0] } } }
}
/// The event for a movement that waits for its turn at the pin.
const PIN_FREE: u32 = 0x80;
const START: usize = 2;
impl Open {
    /// The movement at the pin that has to end before this step's drive. Stock takes the pin from it.
    fn before(&self, outcome: &Outcome) -> Option<usize> {
        let drive = drive(outcome)?;
        self.pin.filter(|pin| *pin != drive && drive != START && outcome.effects.contains(&Effect::AwaitRelease(true)))
    }
}
/// What a session reads after a focus drive: where from and to, when, and how many went out or were refused.
const LAST_DRIVE: u32 = 0x955e68;
fn noted_drive(guest: &Guest, before: &[u32], tick: u32, step: Step, expected: &Outcome, counts: &mut Counts) -> Result<()> {
    let now = words(&*guest.cpu, LAST_DRIVE, 20)?;
    let direct = matches!(step, Step::Call { entry: FOCUS_BY | FOCUS_AT_RATE, .. });
    let sent = expected.effects.iter().find_map(|effect| match effect { Effect::Post { request: 0x721d, commands, .. } => Some(commands[2] >> 16), _ => None });
    match sent {
        Some(target) => {
            counts.add("a focus drive is noted");
            let wanted = [target << 16 | expected.runtime[0xd4 / 4] & 0xffff, tick, before[3].wrapping_add(1)];
            if [now[0], now[1], now[3]] != wanted { return Err(format!("notes the drive {now:x?}, not {wanted:x?}")); }
        }
        None => {
            if now[..2] != before[..2] || now[3] != before[3] { return Err(format!("notes a drive that is none: {now:x?} after {before:x?}")); }
            if direct && now[4] != before[4].wrapping_add(1) { return Err("does not count a refused drive".into()); }
        }
    }
    if now[2] != before[2] && now[2] != tick { return Err(format!("notes the end {:x} at {tick:x}", now[2])); }
    Ok(())
}
fn drive(outcome: &Outcome) -> Option<usize> { outcome.effects.iter().find_map(|effect| match effect { Effect::Post { request, .. } => drives(*request), _ => None }) }
/// Stock's functions that tell the task of a focus drive's end, with their messages.
const TELLERS: [(u32, u16); 7] = [(0x76f044, 0x4240), (0x76ed78, 0x4233), (0x76ee7c, 0x4234), (0x76ef04, 0x4235), (0x76fec8, 0x4236), (0x76ef74, 0x4237), (0x76ee0c, 0x4238)];
fn told_start() -> Effect { Effect::Post { task: 0x32, request: 0x424c, sender: 0x32, asks: false, commands: Vec::new() } }
/// The deadline: the fault path's word holds the earliest one under way, 300 ticks after its movement began, and each
/// movement has a timer of 3,200 ms. Which movements are under way comes from stock's effects.
fn guarded(guest: &mut Guest, own: &[Own], tick: u32, known: &Known, outcome: &Outcome, open: &mut Open, step: Step) -> Result<()> {
    let drive = drive(outcome);
    if let Some(before) = open.before(outcome) { open.began[before] = None; }
    if own.iter().filter(|own| matches!(own, Own::Drive(_))).count() != usize::from(drive.is_some()) { return Err("another number of drives".into()); }
    match step {
        Step::Released => if let Some(mover) = open.pin.take() { open.began[mover] = None; },
        Step::AtRest => open.began[1] = None,
        Step::Call { entry: 0x76a42c | 0x76aab8 | CREATE, .. } => (open.began, open.pin) = ([None; 3], None),
        // Only a new lens is waited for, and only then stock forgets the state.
        Step::Call { entry: START_NEW | TASK | WHOLE, .. } if outcome.effects.iter().any(|effect| matches!(effect, Effect::WaitAtRest(_))) => (open.began, open.pin) = ([None; 3], None),
        _ => {}
    }
    if let Some(mover) = drive {
        let takes_pin = outcome.effects.contains(&Effect::AwaitRelease(true));
        if mover == START { open.began = [None; 3]; }
        open.asks[mover] = match step { _ if mover == START => Asks::Machine(0), 
            Step::Call { entry, .. } if by_machine(entry) => Asks::Machine(known.told), Step::Call { arguments, .. } if arguments[0] != 0 => Asks::Asker, _ => Asks::Nobody };
        if takes_pin { open.pin = known.pin.then_some(mover); }
        open.began[mover] = (if takes_pin { known.pin } else { known.polled }).then_some(tick);
        for own in own { if let Own::Drive(word) = own { if word & 0xc000_0000 != 0x8000_0000 { return Err(format!("a drive with the deadline {word:x}")); } } }
    }
    if own.iter().any(|own| matches!(own, Own::TimerStarted(ticks) if *ticks != 3200)) { return Err("a timer of another length".into()); }
    let under_way = open.began.iter().flatten().count();
    let timers = guest.state.get_mut().timers.len();
    if timers != under_way { return Err(format!("{timers} timers for {under_way} movements")); }
    let word = words(&*guest.cpu, DEADLINE, 4)?[0];
    let earliest = open.began.iter().flatten().copied().max_by_key(|began| tick.wrapping_sub(*began));
    let right = match earliest { None => word == 0, Some(began) => word == 0x8000_0000 | began.wrapping_add(300) & 0x3fff_ffff };
    if right { Ok(()) } else { Err(format!("the deadline {word:x} at tick {tick:x} for {:x?}", open.began)) }
}

const DRIVES: [(u32, [u32; 8]); 4] = [
    (FOCUS_BY, [ASKER, 5, 0, 0, 0, 0, 0, 0]), (FOCUS_AT_RATE, [ASKER, 5, 0, 0x100, 0, 0, 0, 0]), (APERTURE_TO, [ASKER, 0x25, 0, 0, 1, 10, 0, 0]), (BEGIN, [0; 8]),
];
/// What ours does and stock does not: a movement that does not end in time ends all, and nothing moves after the fault
/// path's deadline, for a lens without a travel, or when the pin is let go of at once.
fn alone(guest: &mut Guest) -> Result<()> {
    let lens = Lens { phase: 2, unknown: [0; 3], zoom: [0, 1], place: 100, aperture: [0, 0x1200], switches: [0; 3], failing: None, gone_after: None, at_rest: 0, ticks: 0, wants: [0; 5] };
    let case = |together: u32| Case { tick: 0, words: [(0xd4, 100), (0xd8, 0x1f), (0xe0, 0), (0xe4, 0), (0xec, 0), (0xf0, 0), (0x10c, together)].map(|(at, word)| (RUNTIME + at, word)).into_iter().chain([(APERTURE_KIND, 0), (TICK, 0x3fff_ff80)]).collect(), settings: Vec::new(), steps: Vec::new() };
    let told = |entry: u32| if entry == BEGIN { told_start() } else { Effect::AskerCalled };
    let moves = |outcome: &Outcome| outcome.effects.iter().any(|effect| matches!(effect, Effect::Post { request, .. } if drives(*request).is_some()));
    let word = |guest: &Guest| -> Result<u32> { Ok(words(&*guest.cpu, DEADLINE, 4)?[0]) };
    for (entry, arguments) in DRIVES {
        let step = Step::Call { entry, arguments };
        for (polled, expired) in [(false, false), (false, true), (entry == APERTURE_TO, false)] {
            guest.begin(&case(u32::from(polled)))?;
            let outcome = guest.step(step, &lens)?.ok_or("no drive")?;
            if !moves(&outcome) || outcome.effects.contains(&Effect::WatchAperture(true)) != polled { return Err(format!("{entry:x} does not drive: {outcome:x?}")); }
            // 300 ticks later, over the end of the 30 bits.
            if word(guest)? != 0x8000_00ac { return Err(format!("{entry:x} arms {:x}", word(guest)?)); }
            let armed = word(guest)?;
            if expired { put(&*guest.cpu, DEADLINE, &[armed | 0x4000_0000])?; }
            let late = guest.step(Step::Late, &lens)?.ok_or("no timer")?;
            let mut ends = vec![Effect::AwaitRelease(false), told(entry)];
            if entry == APERTURE_TO { ends.insert(0, Effect::WatchAperture(false)); }
            if late.effects != ends { return Err(format!("{entry:x} late: {:x?}", late.effects)); }
            if word(guest)? != if expired { armed | 0x4000_0000 } else { 0 } { return Err(format!("{entry:x} late leaves {:x}", word(guest)?)); }
            put(&*guest.cpu, FOCUS_MOVES, &[0, 0])?;
            for (entry, arguments) in DRIVES {
                let refused = guest.step(Step::Call { entry, arguments }, &lens)?.ok_or("no call")?;
                if refused.effects != [told(entry)] { return Err(format!("{entry:x} after a movement that did not end: {:x?}", refused.effects)); }
            }
        }
        guest.begin(&case(0))?;
        put(&*guest.cpu, DEADLINE, &[0x4000_1234])?;
        let refused = guest.step(step, &lens)?.ok_or("no call")?;
        if refused.effects != [told(entry)] || word(guest)? != 0x4000_1234 { return Err(format!("{entry:x} after the deadline: {:x?}", refused.effects)); }

        guest.begin(&case(0))?;
        guest.state.get_mut().released = true;
        let over = guest.step(step, &lens)?.ok_or("no call")?;
        if over.effects != [Effect::HoldPin(0), Effect::AwaitRelease(true), Effect::AwaitRelease(false), told(entry)] || word(guest)? != 0 || !guest.state.get_mut().timers.is_empty() { return Err(format!("{entry:x} with the pin free: {:x?}", over.effects)); }

        guest.begin(&case(0))?;
        guest.state.get_mut().silent = true;
        let unanswered = guest.step(step, &lens)?.ok_or("no call")?;
        if !moves(&unanswered) || unanswered.effects[4..] != [Effect::AwaitRelease(false), told(entry)] || word(guest)? != 0 || !guest.state.get_mut().timers.is_empty() { return Err(format!("{entry:x} without an answer: {:x?}", unanswered.effects)); }

        // The movement before never ends: the next one goes out with neither its drive nor its report.
        if entry != BEGIN {
            let (other, given) = if entry == APERTURE_TO { DRIVES[0] } else { (APERTURE_TO, [ASKER, 0x25, 0, 0, 1, 1, 0, 0]) };
            guest.begin(&case(0))?;
            guest.step(Step::Call { entry: other, arguments: given }, &lens)?;
            guest.state.get_mut().stuck = true;
            let refused = guest.step(step, &lens)?.ok_or("no call")?;
            let mut ends = vec![Effect::AwaitRelease(false), Effect::AskerCalled, Effect::AskerCalled];
            if other == APERTURE_TO { ends.insert(0, Effect::WatchAperture(false)); }
            if refused.effects != ends || word(guest)? != 0 { return Err(format!("{entry:x} behind one that does not end: {:x?}", refused.effects)); }
        }

        // A second movement begins later: the first one's deadline stays, until it ends.
        if entry == FOCUS_BY {
            guest.begin(&case(1))?;
            guest.step(step, &lens)?;
            let first = word(guest)?;
            put(&*guest.cpu, TICK, &[0x3fff_ffc0])?;
            let second = guest.step(Step::Call { entry: DRIVES[2].0, arguments: DRIVES[2].1 }, &lens)?.ok_or("no call")?;
            if !moves(&second) { return Err(format!("no second drive: {second:x?}")); }
            if word(guest)? != first { return Err(format!("two movements: {:x}, not {first:x}", word(guest)?)); }
            guest.step(Step::Released, &lens)?;
            if word(guest)? != 0x8000_00ec { return Err(format!("the second movement alone: {:x}", word(guest)?)); }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Failure { case: usize, step: usize, what: String, given: Option<Step>, before: Vec<Step>, lens: Option<Lens> }
#[derive(Default, Serialize)]
struct Report { image4: String, elf: String, capture: String, cases: usize, steps: usize, did: Counts, not_done: Vec<String>, read: usize, never_varied: Vec<String>, never_ran: Vec<String>, failures: Vec<Failure>, failed: usize,
    /// The deepest stack of a step, stock's and ours.
    stack_bytes: [u32; 2],
    /// Calls of stock's that would land in the middle of ours.
    ways_in: Vec<String>, executed: usize, not_executed: Vec<u32>, faults: usize, missed: Vec<Mutation>, passed: bool }
const CASES: usize = 72_000;
/// What stock has to have done for the comparison to count.
const CONDITIONS: [&str; 37] = [
    "a focus drive is noted",
    "focus within the travel", "focus beyond the travel", "76cbf0 sends 721d", "76b564 sends 721d", "76c51c sends 7222", "76b2d8 sends 7218", "76b3cc sends 721e", "76af94 sends 721f", "76b00c sends 721f",
    "76c51c watches the aperture", "76c51c reports 80042800", "76c51c reports 80022800", "76cbf0 reports 80022800", "76b2d8 reports 80012800", "76c51c calls back", "76cbf0 calls back", "76b564 calls back", "76b2d8 sends 424c",
    "a movement waits for its turn", "a watched aperture fails", "a lens without a travel", "75f680 sends 7218", "75f680 sends 721d", "75f680 sends 424c", "75f728 sends 7218", "75f728 calls back", "76c8f4 calls back", "76ca68 calls back", "76c39c asks 1", "iris", "released calls back", "released sends 424c", "at rest calls back", "76be84 asks 5", "76bfb0 asks 3", "76c188 asks 3",
];

fn describe(step: Step, outcome: &Outcome, counts: &mut Counts) {
    let name = match step { Step::Call { entry, .. } => format!("{entry:x}"), Step::Released => "released".into(), Step::AtRest => "at rest".into(), Step::IrisChanged => "iris".into(), Step::Late => "late".into() };
    counts.add(name.clone());
    let mut asks = 0;
    for effect in &outcome.effects {
        match effect {
            Effect::Post { request: 0x722b, commands, .. } => counts.add(format!("{name} reports {}", report_of(commands))),
            Effect::Post { request, .. } => counts.add(format!("{name} sends {request:x}")),
            Effect::WatchAperture(true) => counts.add(format!("{name} watches the aperture")),
            Effect::AskerCalled => counts.add(format!("{name} calls back")),
            Effect::Ask(..) => asks += 1,
            _ => {}
        }
    }
    if asks > 0 { counts.add(format!("{name} asks {asks}")); }
}
fn report_of(commands: &[u32]) -> String { commands.iter().map(|word| format!("{word:x}")).collect::<Vec<_>>().join(", ") }

fn stock_run(guest: &mut Guest, case: &Case) -> Result<Vec<Known>> {
    guest.begin(case)?;
    let mut known = Vec::new();
    for (step, lens) in &case.steps {
        guest.state.get_mut().lens = Some(lens.clone());
        let travel = if matches!(step, Step::Call { entry: FOCUS_BY | FOCUS_AT_RATE, .. }) || matches!(step, Step::Call { entry, .. } if by_machine(*entry)) { guest.travel()? } else { None };
        let waiting = words(&*guest.cpu, MOVEMENTS, 40)?;
        let place = i32::from(words(&*guest.cpu, PLACE, 4)?[0] as i16);
        let before = [guest.runtime()?, guest.answers()?];
        let outcome = match step {
            Step::Call { entry, arguments } if REFUSED.contains(entry) => Some(Outcome { result: Some(0), effects: vec![Effect::AskerCalled; usize::from(arguments[0] != 0)], forgets: false, runtime: guest.runtime()?, answers: guest.answers()? }),
            Step::Call { entry: WHOLE, arguments } if LEFT_OUT.contains(&arguments[0]) => {
                let mut outcome = guest.step(Step::Call { entry: REJECT, arguments: *arguments }, lens)?;
                if let Some(outcome) = &mut outcome { outcome.result = Some(2); }
                outcome
            }
            _ => guest.step(*step, lens)?,
        };
        // The readings of a start come before its drive.
        let travel = if matches!(step, Step::Call { entry: START_NEW | START_AGAIN | TASK | WHOLE, .. }) { guest.travel()? } else { travel };
        let state = guest.state.get_mut();
        let told = words(&*guest.cpu, MOVEMENTS, 40)?.iter().zip(&waiting).filter(|(now, before)| now != before).find_map(|(now, _)| TELLERS.iter().find(|(teller, _)| teller == now)).map_or(0, |(_, told)| *told);
        known.push(Known { told, outcome, before, travel, place, pin: state.pin != 0, polled: state.poll != 0 });
    }
    Ok(known)
}

/// The step at which ours differs, and how.
fn compare(guest: &mut Guest, case: &Case, stock: &[Known], counts: &mut Counts) -> Option<(usize, String)> {
    if let Err(error) = guest.begin(case) { return Some((0, error)); }
    let mut open = Open::default();
    let mut tick = case.tick;
    for (index, ((step, lens), known)) in case.steps.iter().zip(stock).enumerate() {
        tick = tick.wrapping_add(lens.ticks);
        if let Err(error) = put(&*guest.cpu, TICK, &[tick]) { return Some((index, error)); }
        let expected = expected(*step, known, counts);
        let expected = expected.map(|mut expected| {
            if let Some(before) = open.before(&expected) {
                counts.add("a movement waits for its turn");
                let told = match open.asks[before] { Asks::Nobody => None, Asks::Asker => Some(Effect::AskerCalled), Asks::Machine(request) => Some(told_machine(before, request)) };
                let at = expected.effects.iter().position(|effect| *effect == Effect::HoldPin(0)).unwrap_or(0);
                expected.effects.splice(at..at, [Effect::AwaitRelease(false)].into_iter().chain(told));
            }
            expected
        });
        let noted = match words(&*guest.cpu, LAST_DRIVE, 20) { Ok(noted) => noted, Err(error) => return Some((index, error.to_string())) };
        let ours = match guest.step(*step, lens) { Ok(ours) => ours, Err(error) => return Some((index, error)) };
        if matches!(step, Step::Call { entry, .. } if *entry == START_AGAIN || by_machine(*entry)) && known.travel.is_none() && known.outcome.as_ref().and_then(drive) == Some(0) {
            counts.add("a start without a travel");
            return ours.is_some_and(|ours| drive(&ours).is_some()).then(|| (index, "drives without a travel".into()));
        }
        if let (Some(ours), Some(expected)) = (&ours, &expected) {
            if ours.result != expected.result { return Some((index, format!("result {:x?}, not {:x?}", ours.result, expected.result))); }
            if expected.forgets && !ours.forgets { return Some((index, format!("leaves events after {:x?}", expected.effects))); }
            if ours.effects != expected.effects { return Some((index, format!("effects {:x?}, not {:x?}", ours.effects, expected.effects))); }
            for (name, ours, expected) in [("state", &ours.runtime, &expected.runtime), ("answers", &ours.answers, &expected.answers)] {
                if let Some(at) = (0..ours.len()).find(|at| ours[*at] != expected[*at]) { return Some((index, format!("{name}+{:x}: {:x}, not {:x}", 4 * at, ours[at], expected[at]))); }
            }
            if let Err(error) = noted_drive(guest, &noted, tick, *step, expected, counts) { return Some((index, error)); }
            if known.travels_nowhere(*step) { counts.add("a lens without a travel"); return None; }
            let own = std::mem::take(&mut guest.state.get_mut().own);
            if let Err(error) = guarded(guest, &own, tick, known, expected, &mut open, *step) { return Some((index, error)); }
            // Stock gives up the pin here, for which the focus may wait. Ours does not, and the two part.
            if polled_fails(*step, known) { counts.add("a watched aperture fails"); return None; }
        } else if ours.is_some() != expected.is_some() { return Some((index, format!("{} what stock {}", if ours.is_some() { "does" } else { "lacks" }, if ours.is_some() { "does not" } else { "does" }))); }
    }
    None
}

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, elf, capture, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let elf = read(&PathBuf::from(elf))?;
    let capture = read(&PathBuf::from(capture))?;
    let owned = sections(&elf, &OWNED)?;
    let ways_in = ways_in(&stock, &elf)?;
    let mut report = Report { image4: sha256(&stock), elf: sha256(&elf), capture: sha256(&capture), cases: CASES, ..Report::default() };
    let mut guest = Guest::open(&stock, &capture, None, None)?;
    let coverage = Coverage::default();
    let watched = coverage.watch(&*guest.cpu, &OWNED)?;
    let cases: Vec<(Case, Vec<Known>)> = (0..CASES).map(|index| { let case = case(index); let known = stock_run(&mut guest, &case).map_err(|error| format!("stock: {error} in case {index}: {:x?}", case.steps))?; Ok((case, known)) }).collect::<Result<_>>()?;
    drop(watched);
    (report.read, report.never_varied) = coverage.never_varied();
    report.never_ran = coverage.never_ran(&OWNED);
    for (case, known) in &cases { for ((step, _), known) in case.steps.iter().zip(known) { if let Some(outcome) = &known.outcome { report.steps += 1; describe(*step, outcome, &mut report.did); } } }
    let mut unchanged = Guest::open(&stock, &capture, Some(&owned), None)?;
    if let Err(what) = alone(&mut unchanged) { report.failed += 1; report.failures.push(Failure { case: 0, step: 0, what, given: None, before: Vec::new(), lens: None }); }
    for (index, (case, known)) in cases.iter().enumerate() {
        if let Some((step, what)) = compare(&mut unchanged, case, known, &mut report.did) {
            report.failed += 1;
            if report.failures.len() < 400 { report.failures.push(Failure { case: index, step, what: format!("{what} with {:x?}", known[step].before[1].get(STATES..STATES + 9)), given: case.steps.get(step).map(|step| step.0), before: case.steps[..step].iter().map(|step| step.0).collect(), lens: case.steps.get(step).map(|step| step.1.clone()) }); }
        }
    }
    // Each event of each machine in each of its states.
    let asked: BTreeSet<(u32, u32, u32)> = cases.iter().flat_map(|(case, known)| case.steps.iter().zip(known)).filter_map(|((step, _), known)| match step {
        Step::Call { entry, arguments } if known.outcome.is_some() && let Some(machine) = focus_machine(*entry) => Some((*entry, arguments[0], known.before[1][STATES + machine.slot / 2] >> 16 * (machine.slot % 2) & 0xffff)),
        _ => None,
    }).collect();
    let all = FOCUS_MACHINES.iter().flat_map(|machine| machine.events.iter().chain([&NOT_MINE]).flat_map(move |event| machine.states.iter().map(move |state| (machine.entry, *event, *state))));
    // Each event with each state of the machine for the whole lens, and each with the other three where it reaches them.
    let whole: BTreeSet<(u32, u32, u32)> = cases.iter().flat_map(|(case, known)| case.steps.iter().zip(known)).filter_map(|((step, _), known)| match step {
        Step::Call { entry: WHOLE | TASK, arguments } if known.outcome.is_some() => Some((arguments[0], known.before[1][STATES])),
        _ => None,
    }).flat_map(|(event, words)| [(0, event, words & 0xffff), (if words & 0xffff == 8 { 1 } else { 9 }, event, words >> 16)]).collect();
    let upper = EVENTS.iter().filter(|event| **event != NOT_MINE).flat_map(|event| UPPER[0].1.iter().map(move |state| (0, *event, *state)).chain(DRIVING.contains(event).then_some(()).into_iter().flat_map(move |()| UPPER[1].1.iter().map(move |state| (1, *event, *state)))));
    report.not_done = CONDITIONS.iter().filter(|condition| !report.did.0.contains_key(**condition)).map(|condition| (*condition).to_owned())
        .chain(all.filter(|pair| !asked.contains(pair)).map(|(entry, event, state)| format!("event {event:x} in state {state} of {entry:x}")))
        .chain(upper.filter(|pair| !whole.contains(pair)).map(|(machine, event, state)| format!("event {event:x} in state {state} of machine {machine}"))).collect();
    let executed = std::mem::take(&mut unchanged.state.get_mut().executed);
    report.executed = executed.len();
    report.stack_bytes = [guest.deepest, unchanged.deepest];
    let instructions: Vec<(u32, u32)> = owned.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    report.not_executed = instructions.iter().map(|(at, _)| *at).filter(|at| !executed.contains(at)).collect();
    report.ways_in = ways_in;
    report.passed = report.failed == 0 && report.not_done.is_empty() && report.ways_in.is_empty();
    if report.passed && std::env::var_os("WITHOUT_FAULTS").is_none() {
        let only = std::env::var("ONLY").ok().and_then(|only| u32::from_str_radix(&only, 16).ok());
        let faults: Vec<Mutation> = instructions.iter().filter(|(address, _)| only.is_none_or(|only| only == *address)).filter(|(address, _)| executed.contains(address)).filter_map(|(address, word)| fault(*word).map(|word| Mutation { address: *address, word })).collect();
        report.faults = faults.len();
        report.missed = on_threads(faults.len(), |index| -> Result<Option<Mutation>> {
            let mut guest = Guest::open(&stock, &capture, Some(&owned), Some(faults[index]))?;
            let own = alone(&mut guest);
            if only.is_some() { eprintln!("{own:?}"); }
            if own.is_err() { return Ok(None); }
            for (case, known) in &cases { if compare(&mut guest, case, known, &mut Counts::default()).is_some() { return Ok(None); } }
            Ok(Some(faults[index]))
        }).into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("lens-control-replay: {error}"); ExitCode::from(2) }
    }
}
