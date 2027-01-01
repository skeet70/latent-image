//! Runs the lens watch, the lens link, the load of the lens's profile, the requests between them and what moves the lens
//! beside stock's.
//! Each side keeps its own message queues. A RAM capture of a camera with a lens gives that lens's description, settings,
//! profile and answers, the words on the wire to repeat and the memory to end in.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{Coverage, UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::{Cell, UnsafeCell}, collections::{BTreeMap, BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-pair-replay IMAGE4 LINK_ELF WATCH_ELF DATA_ELF REQUESTS_ELF CONTROL_ELF CAPTURE OUTPUT_JSON [SWITCH_OFF_JSON]";

const IMAGE4: u32 = 0x61c400;
/// The compiler's divisions, which the lens's tables call.
const LIBRARY: u32 = 0x4d000;
const LIBRARY_BYTES: usize = 0x2000;
#[derive(Clone, Copy)]
struct Stock<'a> { image: &'a [u8], library: &'a [u8] }
const LINK: [(u32, u32); 3] = [(0x6b7e38, 0x6b92cc), (0x6b93a4, 0x6b9f30), (0x6bda74, 0x6bf944)];
const WATCH: [(u32, u32); 1] = [(0x6c1858, 0x6c5a7c)];
const LOAD: [(u32, u32); 5] = [(0x6bf944, 0x6c0948), (0x6c09bc, 0x6c0b48), (0x6c0c98, 0x6c149c), (0x6c1630, 0x6c176c), (0x6c6abc, 0x6c6b08)];
/// The builders ours takes, and the room of those it does without.
const REQUESTS: [(u32, u32); 23] = [(0x6b9f30, 0x6b9ffc), (0x6ba1b4, 0x6ba4c0), (0x6ba648, 0x6ba6d4), (0x6bad28, 0x6badc8), (0x6bafa0, 0x6bb1c8), (0x6bb53c, 0x6bb5c8), (0x6bb9e8, 0x6bbb14), (0x6bbdc0, 0x6bbf00),
    (0x6bbfa0, 0x6bc224), (0x6bc538, 0x6bc6a8), (0x6bc798, 0x6bcaa4), (0x6bcb44, 0x6bcbec), (0x6bcbec, 0x6bcc78), (0x6bcc78, 0x6bcd04), (0x6bcd04, 0x6bcd90), (0x6bcd90, 0x6bce18), (0x6bceb8, 0x6bcf44),
    (0x6bcf44, 0x6bcfd0), (0x6bcfd0, 0x6bd334), (0x6bd45c, 0x6bd680), (0x6bd680, 0x6bd71c), (0x6bd71c, 0x6bd7b8), (0x6bd8d0, 0x6bd9a0)];
const CONTROL: [(u32, u32); 23] = [(0x75e71c, 0x76610c), (0x766228, 0x766494), (0x7680f4, 0x768170), (0x768188, 0x768584), (0x768b9c, 0x768bbc), (0x768cd0, 0x769318), (0x769e84, 0x76ceb4), (0x76d8f8, 0x76d9fc), (0x76da28, 0x76da94), (0x76dac4, 0x76db18), (0x76dba4, 0x76dbd4), (0x76e1ac, 0x76e270), (0x76e2d0, 0x76e5b0), (0x76e654, 0x76e7ac), (0x76f1a0, 0x76f210), (0x76f2ec, 0x76f304), (0x76f32c, 0x76f46c), (0x76f5dc, 0x76f6d8), (0x76fb00, 0x76fb94), (0x76fbac, 0x76fc0c), (0x76fc4c, 0x76fc6c), (0x76fce4, 0x76fec8), (0x76ffd4, 0x76ffec)];
const OWNED: [&[(u32, u32)]; 5] = [&LINK, &WATCH, &LOAD, &REQUESTS, &CONTROL];
/// Stock's lens service, whose functions take the lens's answers, up to the end of lens control's part.
const ANSWERED: (u32, u32) = (0x743000, 0x76ceb4);
const CONTROL_STACK: u32 = 0x6002c000;
const RUNTIME: u32 = 0x942ab0;
/// The states of the machines, the one of a start the ninth.
const MACHINES: u32 = 0x957060;
const START_NEW: u32 = 0x75f680;
const START_AGAIN: u32 = 0x75f728;
/// The machine of request `0x420b`, and what the request gave: its asker, the distance, the approach and three words more.
/// A machine that drives the focus: its entry, its place among the 17, its request, its job's address, whether the wanted place comes with the request, the message at a drive's end, and its other events.
struct Machine { entry: u32, slot: u32, request: u32, job: u32, wanted: bool, moved: u32, events: &'static [u32] }
const FOCUS_MACHINES: [Machine; 7] = [
    Machine { entry: 0x75f078, slot: 3, request: 0xb, job: 0x95de10, wanted: false, moved: 0x33, events: &[0x5c, 0x46, 0x39, 0x45] },
    Machine { entry: 0x75f1e4, slot: 4, request: 0xf, job: 0x95dec0, wanted: false, moved: 0x35, events: &[0x45] },
    Machine { entry: 0x75f300, slot: 5, request: 5, job: 0x95dd08, wanted: true, moved: 0x33, events: &[0x45] },
    Machine { entry: 0x75f3f4, slot: 6, request: 6, job: 0x95dd34, wanted: true, moved: 0x33, events: &[0x45] },
    Machine { entry: 0x75f4ec, slot: 7, request: 0xc, job: 0x95de3c, wanted: false, moved: 0x34, events: &[0x5c, 0xd, 0xe, 0x39, 0x45] },
    Machine { entry: 0x75f7a8, slot: 10, request: 4, job: 0x95dcdc, wanted: true, moved: 0x33, events: &[0x2a, 0x45] },
    Machine { entry: 0x75fcd0, slot: 16, request: 0x11, job: 0x95df18, wanted: false, moved: 0x37, events: &[0x12, 0x45] },
];
const JOBS: (u32, usize) = (0x95dc24, 0x5ac);
const ALONG: u32 = 0x95b39c;
const ANSWERS: u32 = 0x95b304;
const APERTURE_KIND: u32 = 0x829d10;
const MOVEMENTS: u32 = 0x9160c8;
/// The function that waits for pin 0.7, and the pin's state, 1 when it can be waited for.
const PIN_WAITS: u32 = 0x91a5e8;
const PIN_STATE: u32 = 0x91a5e4;
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const END: u32 = 0x60000000;
const CALLBACKS: u32 = 0x60008000;
/// Lens control's task, its stack, the rooms of its requests and its last message.
const CONTROL_TASK: u32 = 0x75fe54;
const CONTROL_TASK_STACK: u32 = 0x6002b000;
const ROOMS: u32 = 0x95dc24;
const ROOM_BYTES: usize = 0x5ac;
const INBOX: u32 = 0x972e94;
const LINK_STACK: u32 = 0x60018000;
const WATCH_STACK: u32 = 0x60020000;
const STACK: u32 = 0x60024000;
const DATA: u32 = 0x60025000;
const LOAD_STACK: u32 = 0x60010000;
const BANK: u32 = 0x50000000;
const BANK_BYTES: usize = 0x430000;
const PROFILE: u32 = 0x3e0000;
const PROFILE_BYTES: usize = 0x40000;
const PAGE: usize = 0x800;
/// The default profile's pages, and what a lens of this maker is taken to have.
const TABLE_PAGES: u16 = 44;
const BANK_POINTER: u32 = 0x96ca50;
const RETURN: u32 = 0xe12fff1e;
const MOST_INSTRUCTIONS: usize = 400_000;

const LINK_TASK: u32 = 0x62;
const WATCH_TASK: u32 = 0x63;
const LOAD_TASK: u32 = 0x64;
const OTHER_TASK: u32 = 0x32;
const LINK_ENTRY: u32 = 0x6b9c68;
const CREATE: u32 = 0x6c5924;
const CREATE_LOAD: u32 = 0x6c08ac;
const ASK_LOAD: u32 = 0x6c1444;
const LOOK: u32 = 0x6c59ac;
const ATTACH: u32 = 0x6c59ec;
const STOP: u32 = 0x6c5a54;
const PAUSE: u32 = 0x6c5a7c;
const POLL: u32 = 0x6c5aa4;
const RESUME: u32 = 0x6c5ad0;
const SUSPEND: u32 = 0x6c5af8;
const TABLES: u32 = 0x6c5b20;
const ORDER: u32 = 0x6c4ba4;

const WATCH_STATE: u32 = 0x96aff4;
const VALUES: u32 = WATCH_STATE + 0x70;
const STATUS: u32 = WATCH_STATE + 0x388;
const PUBLIC: u32 = 0x95e1d0;
const BOOT_POWER: u32 = 0xa0140;
const DESCRIPTION: u32 = 0x93c544;
const LINK_PAYLOAD: u32 = 0x91a554;
const LINK_STATE: u32 = 0x973760;
const COMMAND_SENT: u32 = 0x95d404;
const COMMAND_BEFORE: u32 = 0x95d408;
const EXPECTED_SEQUENCE: u32 = 0x95d450;
const RING_COUNT: u32 = 0x9738c0;
const COMMANDS_WAITING: u32 = 0x95b2fc;
const MOST_WAITING: u32 = 18;
const LOADING: u32 = 0x956774;
const DIRECTORY: u32 = 0x919b40;
const DIRECTORY_BYTES: usize = 0xa08;
const SENT: u32 = 0x4096_d000;
const RECEIVED: u32 = 0x4096_d820;
const BUFFER: usize = 0x820;

/// What must be equal after each event, with the bits stock leaves to chance or fills with its own functions' addresses.
const MEMORY: [(u32, usize); 27] = [(ROOMS, ROOM_BYTES), (0x95b39c, 4), (MACHINES, 0x24), (RUNTIME, 0x150), (ANSWERS, 0x98), (0x91a548, 0x174), (0x9737b8, 0x10c), (LINK_STATE, 0x10), (0x957a1c, 0x84), (0x95d3c0, 0xa0), (0x955dd0, 0x10), (0x95b254, 0xac), (0x96c804, 0x204), (0x919a34, 0x108),
    (WATCH_STATE, 0x408), (PUBLIC, 0x28), (0x8e1f5c, 0x98), (DESCRIPTION, 0x80), (0x95ca68, 0x80), (0x93ade8, 0x10), (0x955970, 0x54), (BOOT_POWER, 4),
    (LOADING + 0xc, 0xc), (LOADING + 0x1c, 8), (LOADING + 0x30, 4), (LOADING + 0x3c, 0x84), (DIRECTORY, DIRECTORY_BYTES)];
///
/// The first is what stock notes of answers that failed, byte 1 of answers 4 and 5 among them.
const UNSPECIFIED: [(u32, u32); 14] = [
    // What a request waits for: stock counts it, and nothing of stock's reads it.
    (RUNTIME + 0xa0, 0), (RUNTIME + 0xa4, 0), (RUNTIME + 0xa8, 0),
    (WATCH_STATE + 0x3fc, 0xffff_00ff), (STATUS + 0x24, 0xffff_00ff), (STATUS + 0x28, 0xffff_00ff), (0x91a5a4, 0), (0x95d410, 0), (0x95d414, 0xffff), (0x95d41c, 0xffff), (0x95d424, 0), (0x95d434, 0),
    // Of the zoom and the aperture the lens gives two bytes, and stock keeps what lay on its stack beside them.
    (ANSWERS + 4, 0xffff), (ANSWERS + 0x10, 0xffff)];

const MASK: u32 = 0x42574;
const UNMASK: u32 = 0x4257c;
const COPY: u32 = 0x4357c;
const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
const CURRENT_TASK: u32 = 0x723cb8;
const DELAY: u32 = 0x723ce8;
const NOTIFY: u32 = 0x724558;
const OPEN_QUEUE: u32 = 0x724cdc;
const SEND: u32 = 0x72503c;
const RECEIVE: u32 = 0x725318;
const START_TASK: u32 = 0x725dd8;
const ERROR_EVENT: u32 = 0x726c74;
const KEY: u32 = 0x6a1b40;
const SETTING: u32 = 0x69f8fc;
const TICKS_START: u32 = 0x69b328;
const TICKS_CANCEL: u32 = 0x69b7a4;
const REGISTER: u32 = 0x64e918;
const RELEASE: u32 = 0x64eb20;
const STABILIZER: u32 = 0x6b7850;
const SLEEP: u32 = 0x7240c8;
const WAKE: u32 = 0x724144;
const WAIT: u32 = 0x7243a8;
const WAIT_FOR_REST: u32 = 0x724480;
const FORGET: u32 = 0x724638;
const LOG: u32 = 0x726658;
const REFRESH: u32 = 0x72c844;
const PREPARE: u32 = 0x772e70;
const READ_DEFAULT: u32 = 0x6aa1fc;
const READ_STORED: u32 = 0x6ac16c;
const READ_DIRECTORY: u32 = 0x6ac1c4;
/// Our event for a paused watch, where stock sleeps and is woken.
const PAUSED: u32 = 0x80;
const NAMED: u32 = 0x6a2cf0;
const LEVEL: u32 = 0x64982c;
const PORT_OPEN: u32 = 0x64a65c;
const PORT_CLOSE: u32 = 0x64bd1c;
const PORT_START: u32 = 0x64bf40;
const PORT_STOP: u32 = 0x64c1cc;
const PORT_EXCHANGE: u32 = 0x64c61c;
const TIMER_OPEN: u32 = 0x64fbc4;
const TIMER_CLOSE: u32 = 0x64fcc0;
const TIMER_START: u32 = 0x64fd68;
const TIMER_STOP: u32 = 0x652b90;
const RESET_PORTS: u32 = 0x6568ec;
/// Stock's messages to its log, and the reset of all ports. Ours makes neither.
const UNCOUNTED: [u32; 5] = [0x6b92cc, 0x6bde9c, 0x6be7c8, RESET_PORTS, EVENT_LOG];
/// Of the image below stock's main one, which is not loaded: a call into it anywhere else ends the run.
const EVENT_LOG: u32 = 0x42188;
const NOT_LOADED: (u32, u32) = (0x40000, 0x44000);
/// Two of the kernel's calls on a semaphore, by its number.
const SEMAPHORES: [u32; 2] = [0x724b68, 0x724c00];
/// Notes the time in the word it is given, and tells how long ago a noted time was.
const NOTE_TIME: u32 = 0x7257a8;
const SINCE: u32 = 0x7257e0;
const SERVICES: [u32; 46] = [NOTE_TIME, SINCE, WAIT_FOR_REST, SEMAPHORES[0], SEMAPHORES[1], MASK, UNMASK, COPY, ENTER, LEAVE, CURRENT_TASK, DELAY, NOTIFY, OPEN_QUEUE, SEND, RECEIVE, START_TASK, ERROR_EVENT, KEY, SETTING, TICKS_START, TICKS_CANCEL, REGISTER, RELEASE,
    STABILIZER, SLEEP, WAKE, WAIT, FORGET, LOG, REFRESH, PREPARE, READ_DEFAULT, READ_STORED, READ_DIRECTORY, NAMED, LEVEL, PORT_OPEN, PORT_CLOSE, PORT_START, PORT_STOP, PORT_EXCHANGE, TIMER_OPEN, TIMER_CLOSE, TIMER_START, TIMER_STOP];
const TOKEN: u32 = 0x53;
const PORT: u32 = 0x7001;
const TIMER: u32 = 0x7002;
const PINS: u32 = 0xfff89000;
const HOLD: u32 = 0xfff88000;
/// The fault path: its tick of core 0, stock's code behind it, its state, and lens control's word there.
const TICK_ENTRY: u32 = 0xb28604;
const TICK_REST: u32 = 0xb2a040;
const OFF_STATE: u32 = 0x40b20fc0;
const OFF_LOG: u32 = 0x40b20cc0;
const DEADLINE: u32 = OFF_STATE + 4;
const TICK: u32 = 0x400c0800;
/// Stock's words the path reads of motors, a shot and a switch-off.
const FAR_WORDS: (u32, usize) = (0x1500000, 0x200000);
/// Stock's lens stop from the supply to the last pin.
const LENS_STOP: (u32, u32) = (0x6c1f80, 0x6c203c);
const INTERRUPTS: u32 = 0xfffb3000;
const REMOVAL: u32 = 0x78;

/// Callbacks by number: those of requests from `0x7200` on, then those of the watch with a status, then those without.
const WITH_STATUS: u32 = 0x80;
const WITHOUT: u32 = 0x90;
const CALLBACK_COUNT: u32 = 0xd0;
/// Those of the movements.
const MOVED: u32 = 0xc0;
const LOADED: u32 = WITH_STATUS + 5;
fn callback(number: u32) -> u32 { CALLBACKS + 4 * number }
/// The bytes stock fills of what it hands a request's callback, as a mask.
fn handed(number: u32) -> u32 {
    match number {
        0x09 | 0x12 | 0x10 => 0b111,
        0x0c => 0x3fff,
        0x0d | 0x13 | 0x14 | 0x16 | 0x39 | 0x3b..=0x3e | 0x56 | 0x11 => 0b11,
        0x0e | 0x0f => 0b1101,
        0x15 | 0x38 => 0xffff,
        0x17 => 0x1ff,
        0x2e => 0b1111,
        0x3a => 0b111,
        _ => 0,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect {
    Call { entry: u32, arguments: Vec<u32> },
    Post { task: u32, request: u16, sender: u8, payload: Vec<u32> },
    Sent(Vec<u8>),
    Callback { number: u32, status: Option<u32>, data: Vec<u8> },
    Load(u32, u32),
    Store(u32, u32),
    Mask(bool),
}

#[derive(Clone, Debug, Serialize)]
enum Event {
    /// A task takes its oldest message.
    Task(u32),
    /// A reply that no command waits for is lost: stock answers it from a record it never read.
    Drop,
    /// The load has waited too long.
    Expired,
    Exchanged(Vec<u8>),
    /// An order or a question of lens control.
    Control { entry: u32, arguments: [u32; 8] },
    Waited,
    /// The end of a tick timer, or an interrupt, by its handle.
    Handle(u32),
    Enter { entry: u32, arguments: [u32; 4], data: Vec<u8> },
    /// A message to lens control.
    Order { request: u16, payload: Vec<u32> },
    /// Another task's request to the link.
    Request { request: u16, payload: Vec<u32> },
}
#[derive(Clone, Copy, Debug, Serialize)]
struct World { inputs: [u32; 3], fell: bool, stored: bool, noise: u64 }
type Step = (Event, World);

#[derive(Clone, Default)]
struct Settings { seed: u64, version: [u8; 2], bank: BTreeMap<u32, u8> }
impl Settings {
    fn read(&self, key: u32) -> u8 {
        // The second lets a focus drive end at a place set for tests, which ours leaves out.
        if matches!(key, 0x4051 | 0xa8) { return 0; }
        if let Some(value) = self.bank.get(&key) { return *value; }
        let value = Random(self.seed ^ u64::from(key).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1).next();
        match (key, value % 8) {
            (0x406d, _) => self.version[0],
            (0x406e, _) => self.version[1],
            (0x4000..0x4040 | 0x3e00bf..0x3e00ff, 0..=6) => 0xff,
            (_, 0) => 0,
            (_, 1) => 0xff,
            _ => (value >> 8) as u8,
        }
    }
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }
    fn below(&mut self, count: u64) -> u64 { self.next() % count }
    fn one_in(&mut self, count: u64) -> bool { self.below(count) == 0 }
    fn pick<T: Copy>(&mut self, from: &[T]) -> T { from[self.below(from.len() as u64) as usize] }
}

#[derive(Clone)]
struct Queued { request: u16, sender: u8, payload: Vec<u8> }

struct State {
    settings: Settings,
    world: World,
    running: u32,
    delivers: bool,
    queues: BTreeMap<u32, VecDeque<Queued>>,
    /// The registers of a task where it waits for a message.
    tasks: BTreeMap<u32, Vec<u32>>,
    /// The watch's and the load's functions in the order in which they were first seen.
    functions: Vec<u32>,
    handles: BTreeMap<u32, u32>,
    next_handle: u32,
    /// The events the load waits for. None of them for a delay.
    waits: Option<u32>,
    events: u32,
    /// The same for lens control, which goes on as soon as an event is there.
    control_waits: Option<u32>,
    control_events: u32,
    /// Milliseconds and the function to call.
    own_timers: BTreeMap<u32, [u32; 2]>,
    /// The deadline word when a focus drive goes to the link.
    armed: Vec<u32>,
    directory: Vec<u8>,
    kept: Option<Vec<u8>>,
    created: u32,
    exchanged: u32,
    waited: u32,
    locked: u32,
    masked: bool,
    effects: Vec<Effect>,
    finished: bool,
    traced: bool,
    executed: BTreeSet<u32>,
    failure: Option<String>,
}
impl State {
    /// The events lens control waits for, once there. It no longer waits then.
    fn arrived(&mut self) -> Option<u32> {
        let there = self.control_events & self.control_waits?;
        if there == 0 { return None; }
        self.control_waits = None;
        Some(there)
    }
    /// The two watches' functions have other addresses and the same order.
    fn named(&mut self, value: u32) -> u32 {
        if (ANSWERED.0..ANSWERED.1).contains(&value) { return 0xf100_0000; }
        if !(LOAD[0].0..WATCH[0].1).contains(&value) { return value; }
        let index = self.functions.iter().position(|function| *function == value).unwrap_or_else(|| { self.functions.push(value); self.functions.len() - 1 });
        0xf000_0000 | index as u32
    }
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State>, base: u32 }
/// The CPU drops first: its hooks and mappings point into the other fields.
/// What the camera starts with.
struct Start { settings: Settings,
    /// Lens control runs as the task it is and gets its orders as messages. Else its functions are called one by one.
    by_messages: bool,
    powered: bool, directory: Vec<u8>, kept: Option<Vec<u8>> }
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, memory: Vec<u32>, _contexts: Vec<Box<Context>>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State, u32) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get(), context.base) }
}
fn fail(cpu: &dyn Cpu, state: &mut State, error: String) {
    state.failure.get_or_insert(error);
    let _ = cpu.stop();
}
unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let (cpu, state, base) = unsafe { parts(data) };
    let address = base + offset as u32;
    if size != 4 { fail(cpu, state, format!("reads {size} bytes at {address:#x}")); }
    let value = match address {
        0xfff89014 => state.world.inputs[0],
        0xfff89094 => state.world.inputs[1],
        0xfff89354 => state.world.inputs[2],
        0xfffb3040 => u32::from(state.world.fell) << 15,
        // Every bit set, for a comparison of stores that keep what was read.
        _ if state.world.noise == 0 => u32::MAX,
        _ => {
            let mut noise = Random(state.world.noise | 1);
            let value = noise.next() as u32;
            state.world.noise = noise.0;
            value
        }
    };
    state.effects.push(Effect::Load(address, value));
    u64::from(value)
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (cpu, state, base) = unsafe { parts(data) };
    let address = base + offset as u32;
    if size != 4 { fail(cpu, state, format!("stores {size} bytes at {address:#x}")); }
    state.effects.push(Effect::Store(address, value as u32));
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (_, state, _) = unsafe { parts(data) };
    if state.traced { state.executed.insert(address as u32); }
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state, _) = unsafe { parts(data) };
    if let Err(error) = serve(cpu, state, address as u32) { fail(cpu, state, error); }
}
fn bytes(cpu: &dyn Cpu, address: u32, count: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; count];
    cpu.read_memory(u64::from(address), &mut bytes)?;
    Ok(bytes)
}
/// A word on the stack has another place in ours.
fn place(address: u32) -> u32 { if (END..END + 0x30000).contains(&address) { 0 } else { address } }

/// The words of a payload its sender sets. The rest is what lay on its stack.
fn said(request: u16, payload: &[u32]) -> Vec<u32> {
    let word = |index: usize| payload.get(index).copied().unwrap_or(0);
    match request {
        0x7201 => vec![word(0)],
        0x7253 | 0x7255 => vec![word(0) & 0xffff, word(1)],
        0x7252 | 0x7254 => vec![word(0) & 0xffff, word(1), word(2), word(3), word(4)],
        0x7202..=0x7250 | 0x7256..=0x725c => {
            let count = word(11) & 0xff;
            [vec![word(0), count], (1..=count.min(10) as usize).map(|index| word(index) & 0xffff_7fc0).collect()].concat()
        }
        0x7300..=0x7304 | 0x7308..=0x730a => payload.iter().take(match request { 0x7300 => 2, 0x7301 => 5, 0x730a => 0, _ => 1 }).copied().collect(),
        // Of answers 4 and 5 stock fills all but byte 1.
        0x730b if matches!(word(0), 4 | 5) => vec![word(0), word(1), word(2) & 0xffff_00ff, word(3), word(4), word(5)],
        // The page number has two bytes.
        0x730b if matches!(word(0), 0x13 | 0x15) => vec![word(0), word(1), word(2) & 0xffff, word(3), word(4), word(5)],
        _ => payload.to_vec(),
    }
}

fn serve(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let answer = |value: u32| set(cpu, arm::CORE[0], value);
    if (CALLBACKS..CALLBACKS + 4 * CALLBACK_COUNT).contains(&pc) {
        let number = (pc - CALLBACKS) / 4;
        let mask = if number < WITH_STATUS { handed(number) } else { 0 };
        let data = if mask == 0 { Vec::new() } else {
            bytes(cpu, argument(1)?, 32 - mask.leading_zeros() as usize)?.into_iter().enumerate().map(|(index, byte)| if mask >> index & 1 != 0 { byte } else { 0 }).collect()
        };
        state.effects.push(Effect::Callback { number, status: if number < WITHOUT { Some(argument(0)?) } else { None }, data });
        return answer(1);
    }
    let hand_over = |state: &mut State, function: u32, word: u32| -> Result<u32> {
        state.next_handle += 1;
        state.handles.insert(state.next_handle, function);
        put(cpu, word, &[state.next_handle])?;
        Ok(state.next_handle)
    };
    // Its deadlines are ours alone.
    let caller = get(cpu, arm::CORE[14])?;
    let of_control = CONTROL.iter().any(|(start, end)| (*start..*end).contains(&caller));
    match pc {
        MASK if of_control => { if std::mem::replace(&mut state.masked, true) { return Err("masks twice".into()); } return answer(TOKEN); }
        UNMASK if of_control => { if !std::mem::replace(&mut state.masked, false) { return Err("unmasks without a mask".into()); } return Ok(()); }
        TICKS_START if of_control => {
            let handle = (0xa000..).find(|handle| !state.own_timers.contains_key(handle)).ok_or("no timer left")?;
            state.own_timers.insert(handle, [argument(0)?, argument(2)?]);
            put(cpu, argument(3)?, &[handle])?;
            return answer(0);
        }
        TICKS_CANCEL if of_control => { if state.own_timers.remove(&argument(0)?).is_none() { return Err("cancels no timer".into()); } return answer(0); }
        NOTIFY if argument(0)? == OTHER_TASK => { state.control_events |= argument(1)?; return answer(0); }
        FORGET if state.running == OTHER_TASK => { state.control_events = 0; return answer(0); }
        WAIT | WAIT_FOR_REST if state.running == OTHER_TASK => {
            state.control_waits = Some(argument(0)?);
            state.tasks.insert(OTHER_TASK, arm::CORE.iter().map(|register| get(cpu, *register)).collect::<Result<_>>()?);
            state.finished = true;
            return cpu.stop();
        }
        END => { state.finished = true; return cpu.stop(); }
        ENTER => { state.locked += 1; return answer(TOKEN); }
        LEAVE => { state.locked = state.locked.checked_sub(1).ok_or("leaves a section it is not in")?; return Ok(()); }
        MASK => { state.effects.push(Effect::Mask(true)); if std::mem::replace(&mut state.masked, true) { return Err("masks twice".into()); } return answer(TOKEN); }
        UNMASK => {
            state.effects.push(Effect::Mask(false));
            if !std::mem::replace(&mut state.masked, false) || argument(0)? != TOKEN { return Err("unmasks without a mask".into()); }
            return Ok(());
        }
        COPY => { let moved = bytes(cpu, argument(1)?, argument(2)? as usize)?; cpu.write_memory(u64::from(argument(0)?), &moved)?; return Ok(()); }
        CURRENT_TASK => return answer(state.running),
        NOTE_TIME => { put(cpu, argument(0)?, &[0])?; return answer(0); }
        SINCE => return answer(40),
        LOG => return Ok(()),
        FORGET => { state.events = 0; return answer(0); }
        NOTIFY | WAKE if argument(0)? == LOAD_TASK || pc == WAKE => {
            let bits = if pc == WAKE { PAUSED } else { argument(1)? };
            state.events |= bits & state.waits.unwrap_or(0);
            return answer(0);
        }
        DELAY | WAIT | SLEEP if state.running == LOAD_TASK => {
            state.waits = Some(match pc { DELAY => 0, SLEEP => PAUSED, _ => argument(0)? });
            state.tasks.insert(LOAD_TASK, arm::CORE.iter().map(|register| get(cpu, *register)).collect::<Result<_>>()?);
            state.finished = true;
            return cpu.stop();
        }
        READ_DIRECTORY => return cpu.write_memory(u64::from(argument(0)?), &state.directory),
        READ_STORED => {
            let place = argument(1)?;
            let profile = state.kept.clone().unwrap_or_else(|| { let mut random = Random(u64::from(place) << 8 | 7); (0..PROFILE_BYTES).map(|_| random.next() as u8).collect() });
            cpu.write_memory(u64::from(argument(0)?), &profile)?;
            state.effects.push(Effect::Call { entry: pc, arguments: vec![argument(0)?, place] });
            return answer(u32::from(!state.world.stored));
        }
        SETTING => return answer(u32::from(state.settings.read(argument(0)?))),
        OPEN_QUEUE => return answer(0),
        START_TASK => { state.created = words(cpu, argument(0)?, 24)?[4]; return answer(0); }
        RECEIVE => {
            let task = argument(0)?;
            let message = if std::mem::take(&mut state.delivers) { state.queues.entry(task).or_default().pop_front() } else { None };
            let Some(message) = message else {
                state.tasks.insert(task, arm::CORE.iter().map(|register| get(cpu, *register)).collect::<Result<_>>()?);
                state.finished = true;
                return cpu.stop();
            };
            let payload = words(cpu, argument(1)? + 8, 4)?[0];
            put(cpu, argument(1)?, &[u32::from(message.request) | u32::from(message.sender) << 16 | task << 24, message.payload.len() as u32])?;
            cpu.write_memory(u64::from(payload), &message.payload)?;
            return answer(0);
        }
        SEND => {
            let task = argument(0)?;
            let header = words(cpu, argument(1)?, 12)?;
            if header[0] >> 24 != task || header[1] > 0x30 { return Err(format!("posts {header:x?} to {task:#x}")); }
            let (request, sender) = (header[0] as u16, (header[0] >> 16) as u8);
            let payload = if header[1] == 0 { Vec::new() } else { bytes(cpu, header[2], header[1] as usize)? };
            let shown: Vec<u32> = payload.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
            let payload_words = said(request, &shown).into_iter().map(|word| state.named(word)).collect();
            state.effects.push(Effect::Post { task, request, sender, payload: payload_words });
            state.queues.entry(task).or_default().push_back(Queued { request, sender, payload });
            if request == 0x721d { state.armed.push(words(cpu, DEADLINE, 4)?[0]); }
            return answer(0);
        }
        PORT_EXCHANGE => {
            if [argument(0)?, argument(1)?, argument(2)?] != [PORT, SENT, RECEIVED] || argument(3)? as usize > BUFFER { return Err("exchanges elsewhere".into()); }
            state.effects.push(Effect::Sent(bytes(cpu, SENT, argument(3)? as usize)?));
            state.exchanged = words(cpu, get(cpu, arm::CORE[13])?, 4)?[0];
            return answer(0);
        }
        TIMER_START => {
            let request = words(cpu, argument(1)?, 28)?;
            state.waited = request[6];
            state.effects.push(Effect::Call { entry: pc, arguments: request[..6].to_vec() });
            return answer(0);
        }
        TICKS_START => {
            let handle = hand_over(state, argument(2)?, argument(3)?)?;
            let function = state.named(argument(2)?);
            state.effects.push(Effect::Call { entry: pc, arguments: vec![argument(0)?, argument(1)?, function, place(argument(3)?), handle] });
            return answer(0);
        }
        REGISTER => {
            let handle = hand_over(state, argument(1)?, argument(2)?)?;
            state.effects.push(Effect::Call { entry: pc, arguments: vec![argument(0)?, argument(2)?, handle] });
            return answer(0);
        }
        _ if UNCOUNTED.contains(&pc) => return Ok(()),
        _ => {}
    }
    let count = match pc {
        PORT_OPEN => { put(cpu, argument(2)?, &[PORT])?; 2 }
        TIMER_OPEN => { put(cpu, argument(1)?, &[TIMER])?; 1 }
        LEVEL => 3,
        READ_DEFAULT => 3,
        PREPARE => 1,
        REFRESH => 0,
        PORT_START | KEY | ERROR_EVENT | NOTIFY => 2,
        _ if SEMAPHORES.contains(&pc) => 1,
        PORT_CLOSE | PORT_STOP | TIMER_CLOSE | TIMER_STOP | RELEASE | DELAY | TICKS_CANCEL => 1,
        STABILIZER | NAMED => 0,
        _ => return Err(format!("calls {pc:#x}")),
    };
    let arguments = (0..count).map(argument).collect::<Result<_>>()?;
    state.effects.push(Effect::Call { entry: pc, arguments });
    answer(0)
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Sections = Vec<(u32, Vec<u8>)>;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen { effects: Vec<Effect>, changed: Vec<(u32, u32)>, profile: Option<String> }

impl Guest {
    fn open(stock: Stock<'_>, owned: Option<&Sections>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        cpu.map_zeroed(u64::from(BANK), BANK_BYTES, 7)?;
        cpu.map_zeroed(u64::from(FAR_WORDS.0), FAR_WORDS.1, 7)?;
        let world = World { inputs: [0; 3], fell: false, stored: true, noise: 1 };
        let state = Box::new(UnsafeCell::new(State { settings: Settings::default(), world, running: 0, delivers: false, queues: BTreeMap::new(), tasks: BTreeMap::new(), functions: Vec::new(), handles: BTreeMap::new(),
            next_handle: 0x9000, waits: None, events: 0, control_waits: None, control_events: 0, own_timers: BTreeMap::new(), armed: Vec::new(), directory: Vec::new(), kept: None, created: 0, exchanged: 0, waited: 0, locked: 0, masked: false, effects: Vec::new(), finished: false, traced: false, executed: BTreeSet::new(), failure: None }));
        let mut contexts: Vec<Box<Context>> = [0, PINS, INTERRUPTS, HOLD].into_iter().map(|base| Box::new(Context { cpu: &raw const *cpu, state: &raw const *state, base })).collect();
        cpu.write_memory(u64::from(IMAGE4), stock.image)?;
        cpu.write_memory(u64::from(LIBRARY), stock.library)?;
        put(&*cpu, NOT_LOADED.0, &vec![UNDEFINED; ((NOT_LOADED.1 - NOT_LOADED.0) / 4) as usize])?;
        if let Some(sections) = owned {
            for (start, end) in OWNED.concat() { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        let logs = if owned.is_some() { vec![UNCOUNTED[0], RESET_PORTS, EVENT_LOG] } else { UNCOUNTED.to_vec() };
        for context in &mut contexts {
            let data = (&raw mut **context).cast();
            if context.base != 0 { unsafe { cpu.map_mmio(u64::from(context.base), 0x1000, Mmio { read: load, write: store, data })? }; continue; }
            for at in SERVICES.into_iter().chain(logs.iter().copied()).chain([END]) {
                put(&*cpu, at, &[RETURN])?;
                unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
            }
            put(&*cpu, CALLBACKS, &[RETURN; CALLBACK_COUNT as usize])?;
            let range = HookRange::Inclusive { begin: u64::from(CALLBACKS), end: u64::from(CALLBACKS + 4 * CALLBACK_COUNT - 1) };
            unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range })? };
            if owned.is_some() && mutation.is_none() {
                for (start, end) in OWNED.concat() { unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })? }; }
            }
        }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, memory: Vec::new(), _contexts: contexts, _ram: ram })
    }

    /// Both tasks run up to their first wait.
    fn boot(&mut self, start: &Start) -> Result<Seen> {
        for (address, bytes) in MEMORY { put(&*self.cpu, address, &vec![0; bytes / 4])?; }
        for (address, bytes) in [(MOVEMENTS, 0x28), (APERTURE_KIND, 4), (0x914e00, 0x100), JOBS, (ALONG, 4)] { put(&*self.cpu, address, &vec![0; bytes / 4])?; }
        put(&*self.cpu, LINK_STATE, &[1])?;
        put(&*self.cpu, BOOT_POWER, &[u32::from(start.powered)])?;
        put(&*self.cpu, BANK_POINTER, &[BANK])?;
        self.cpu.write_memory(u64::from(BANK + PROFILE), &vec![0; PROFILE_BYTES])?;
        put(&*self.cpu, SENT, &vec![0; 2 * BUFFER / 4])?;
        let state = self.state.get_mut();
        state.world = World { inputs: [0; 3], fell: false, stored: true, noise: 1 };
        (state.settings, state.next_handle, state.created, state.exchanged, state.waited) = (start.settings.clone(), 0x9000, 0, 0, 0);
        (state.waits, state.events, state.directory, state.kept) = (None, 0, start.directory.clone(), start.kept.clone());
        (state.control_waits, state.control_events) = (None, 0);
        state.own_timers.clear();
        state.queues.clear();
        state.tasks.clear();
        state.functions.clear();
        state.handles.clear();
        state.effects.clear();
        self.run(CREATE, &[], STACK, OTHER_TASK)?;
        let entry = self.state.get_mut().created;
        self.run(entry, &[], WATCH_STACK, WATCH_TASK)?;
        self.run(LINK_ENTRY, &[], LINK_STACK, LINK_TASK)?;
        self.run(CREATE_LOAD, &[], STACK, OTHER_TASK)?;
        let entry = self.state.get_mut().created;
        self.run(entry, &[], LOAD_STACK, LOAD_TASK)?;
        put(&*self.cpu, ROOMS, &[0; ROOM_BYTES / 4])?;
        put(&*self.cpu, INBOX, &[0; 16])?;
        if start.by_messages { self.run(CONTROL_TASK, &[], CONTROL_TASK_STACK, OTHER_TASK)?; }
        self.memory = vec![0; MEMORY.iter().map(|(_, bytes)| bytes / 4).sum()];
        self.seen()
    }
    fn load(&mut self) -> Load {
        let state = self.state.get_mut();
        match state.waits {
            Some(0) => Load::Ready,
            Some(bits) if state.events & bits != 0 => Load::Ready,
            Some(PAUSED) => Load::Pausing,
            Some(_) => Load::Expirable,
            None if state.queues.get(&LOAD_TASK).is_some_and(|queue| !queue.is_empty()) => Load::Ready,
            None => Load::Idle,
        }
    }
    fn word(&self, address: u32) -> Result<u32> { Ok(words(&*self.cpu, address, 4)?[0]) }

    fn run(&mut self, entry: u32, arguments: &[u32], stack: u32, task: u32) -> Result<()> {
        let cpu = &*self.cpu;
        for (index, value) in arguments.iter().enumerate() { set(cpu, arm::CORE[index], *value)?; }
        set(cpu, arm::CORE[13], stack)?;
        set(cpu, arm::CORE[14], END)?;
        self.go(entry, task)
    }
    fn go(&mut self, entry: u32, task: u32) -> Result<()> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        if entry == 0 { return Err("nothing waits for it".into()); }
        (state.finished, state.locked, state.masked, state.running) = (false, 0, false, task);
        set(cpu, arm::CPSR, 0x13)?;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(MOST_INSTRUCTIONS) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        if let Err(error) = exit { return Err(format!("{error}, last called from {:#x}", get(cpu, arm::CORE[14])?)); }
        if !state.finished { return Err(format!("stops at {:#x}, last called from {:#x}, on the stack {:x?}", get(cpu, arm::PC)?, get(cpu, arm::CORE[14])?, words(cpu, get(cpu, arm::CORE[13])?, 0x80)?)); }
        if state.locked != 0 || state.masked { return Err("ends inside a critical section".into()); }
        Ok(())
    }
    fn seen(&mut self) -> Result<Seen> {
        // The words of an answer, beside the word that says it failed or gives no value. Stock then keeps what lay on its stack.
        let failed: Vec<(u32, u32)> = [(0x18, 8, 0xc), (0x1c, 0xc, 0x14), (0x20, 0, 8), (0x70, 0x80, 0x8c), (0, 4, 8), (0xc, 0x10, 0x14)].into_iter().map(|(failed, from, to)| Ok((self.word(ANSWERS + failed)? != 0, from, to))).collect::<Result<Vec<_>>>()?.into_iter().filter(|(failed, ..)| *failed).map(|(_, from, to)| (ANSWERS + from, ANSWERS + to)).collect();
        let mut now = Vec::with_capacity(self.memory.len());
        let state = self.state.get_mut();
        for (address, bytes) in MEMORY {
            for (index, word) in words(&*self.cpu, address, bytes)?.into_iter().enumerate() {
                let at = address + 4 * index as u32;
                // Stock has a word for the failure of each kind of order, ours one for all.
                let of_orders = (ANSWERS + 0x24..ANSWERS + 0x54).contains(&at) || (ANSWERS + 0x58..ANSWERS + 0x6c).contains(&at);
                let word = if of_orders || failed.iter().any(|(from, to)| (*from..*to).contains(&at)) || (LINK_PAYLOAD..LINK_PAYLOAD + 0x30).contains(&at) { 0 } else { word };
                now.push(state.named(word & UNSPECIFIED.iter().find(|(address, _)| *address == at).map_or(u32::MAX, |(_, mask)| *mask)));
            }
        }
        let addresses = MEMORY.iter().flat_map(|(address, bytes)| (0..*bytes as u32).step_by(4).map(move |at| address + at));
        let changed = addresses.zip(self.memory.iter().zip(&now)).filter(|(_, (before, now))| before != now).map(|(address, (_, now))| (address, *now)).collect();
        self.memory = now;
        let effects = self.state.get_mut().effects.clone();
        let loaded = effects.iter().any(|effect| matches!(effect, Effect::Callback { number: LOADED, .. }));
        let profile = if loaded { Some(sha256(&bytes(&*self.cpu, BANK + PROFILE, PROFILE_BYTES)?)) } else { None };
        Ok(Seen { effects, changed, profile })
    }

    fn step(&mut self, (event, world): &Step) -> Result<Seen> {
        let state = self.state.get_mut();
        state.effects.clear();
        state.world = *world;
        match event {
            Event::Task(task) => {
                let registers = state.tasks.remove(task).ok_or("the task does not wait")?;
                for (register, value) in arm::CORE.iter().zip(&registers) { set(&*self.cpu, *register, *value)?; }
                if *task == LOAD_TASK && state.waits.take().is_some() {
                    state.events = 0;
                    set(&*self.cpu, arm::CORE[0], 0)?;
                    self.go(registers[14], *task)?;
                } else {
                    state.delivers = true;
                    self.go(RECEIVE, *task)?;
                }
            }
            Event::Expired => {
                let registers = state.tasks.remove(&LOAD_TASK).ok_or("the load does not wait")?;
                (state.waits, state.events) = (None, 0);
                for (register, value) in arm::CORE.iter().zip(&registers) { set(&*self.cpu, *register, *value)?; }
                set(&*self.cpu, arm::CORE[0], -50i32 as u32)?;
                self.go(registers[14], LOAD_TASK)?;
            }
            Event::Drop => { state.queues.entry(LINK_TASK).or_default().pop_front(); }
            Event::Exchanged(bytes) => {
                let end = std::mem::take(&mut state.exchanged);
                self.cpu.write_memory(u64::from(RECEIVED), bytes)?;
                self.run(end, &[], STACK, 0)?;
            }
            Event::Waited => { let end = std::mem::take(&mut state.waited); self.run(end, &[], STACK, 0)?; }
            Event::Handle(handle) => {
                let function = *state.handles.get(handle).ok_or("no such handle")?;
                self.run(function, &[0, 0], STACK, 0)?;
            }
            Event::Enter { entry, arguments, data } => {
                self.cpu.write_memory(u64::from(DATA), data)?;
                self.run(*entry, arguments, STACK, OTHER_TASK)?;
            }
            Event::Control { entry, arguments } => {
                put(&*self.cpu, CONTROL_STACK, &arguments[4..])?;
                if let Some(machine) = FOCUS_MACHINES.iter().find(|machine| (machine.entry, machine.request) == (*entry, arguments[0])) { put(&*self.cpu, machine.job, &arguments[if machine.wanted { 2..5 } else if machine.slot == 16 { 1..4 } else { 1..8 }])?; }
                self.run(*entry, &arguments[..4], CONTROL_STACK, OTHER_TASK)?;
            }
            Event::Order { request, payload } => {
                let payload = payload.iter().flat_map(|word| word.to_le_bytes()).collect();
                state.queues.entry(OTHER_TASK).or_default().push_back(Queued { request: *request, sender: OTHER_TASK as u8, payload });
            }
            Event::Request { request, payload } => {
                let payload = payload.iter().flat_map(|word| word.to_le_bytes()).collect();
                state.queues.entry(LINK_TASK).or_default().push_back(Queued { request: *request, sender: OTHER_TASK as u8, payload });
            }
        }
        while let Some(there) = self.state.get_mut().arrived() {
            let registers = self.state.get_mut().tasks.remove(&OTHER_TASK).ok_or("lens control does not wait")?;
            for (register, value) in arm::CORE.iter().zip(&registers) { set(&*self.cpu, *register, *value)?; }
            put(&*self.cpu, registers[1], &[there])?;
            set(&*self.cpu, arm::CORE[0], 0)?;
            self.go(registers[14], OTHER_TASK)?;
        }
        self.seen()
    }
    fn ready(&mut self) -> bool { self.state.get_mut().control_waits.is_none() }
    /// The lens's travel as stock's own function gives it with margins, over both of its halves.
    fn travel(&mut self) -> Result<Option<[i16; 2]>> {
        self.run(0x746054, &[], STACK, OTHER_TASK)?;
        let context = get(&*self.cpu, arm::CORE[0])?;
        self.run(0x76d9c8, &[], STACK, OTHER_TASK)?;
        let zoom = get(&*self.cpu, arm::CORE[0])?;
        let iris = self.word(RUNTIME + 0x138)?;
        let mut ends = Vec::new();
        for half in 0..2 {
            put(&*self.cpu, STACK, &[0, DATA, DATA + 2, iris, 0, 1, 0, context])?;
            self.run(0x74b05c, &[0, half, zoom, 0], STACK, OTHER_TASK)?;
            let word = self.word(DATA)?;
            ends.extend([word as i16, (word >> 16) as i16]);
        }
        let (low, high) = (*ends.iter().min().unwrap(), *ends.iter().max().unwrap());
        Ok((low < high).then_some([low, high]))
    }
}

fn difference(stock: &Seen, owned: &Seen) -> Option<String> {
    if stock.effects != owned.effects {
        let index = stock.effects.iter().zip(&owned.effects).position(|(stock, owned)| stock != owned).unwrap_or(stock.effects.len().min(owned.effects.len()));
        return Some(format!("effect {index}: {:x?}, not {:x?}", owned.effects.get(index), stock.effects.get(index)));
    }
    if stock.changed == owned.changed { return (stock.profile != owned.profile).then(|| "another profile in the bank".into()); }
    let index = stock.changed.iter().zip(&owned.changed).position(|(stock, owned)| stock != owned).unwrap_or(stock.changed.len().min(owned.changed.len()));
    Some(format!("sets {:x?}, not {:x?}", owned.changed.get(index), stock.changed.get(index)))
}

fn checksum(word: u32) -> u32 {
    let sum = [27, 22, 17, 12, 7].iter().fold(word >> 6 & 1, |sum, shift| sum + (word >> shift & 31));
    word & !0x3f | (sum & 31) << 1
}
const RESET: u32 = 0xa55a3cc3;
const RESET_ANSWER: u32 = 0xc33ca55a;
const NUMBER: u32 = 0x7fc0;
const STATUS_COMMAND: u32 = 0x800;
/// Of request `0x7211`.
const OTHER_COMMAND: u32 = 0x980;
const FAULTS_COMMAND: u32 = 0xfc0;
const VERDICT_COMMAND: u32 = 0x580;
/// Of request `0x722e`.
const PAGES_COMMAND: u32 = 0x3000;

/// The lens: a page comes with the header the camera sent before, the first with 0, and the camera's own page is taken
/// with `0xff00`. That order is an assumption: no record holds an attach or a profile.
struct Lens { description: Vec<u8>, status: Option<u16>, other: u16, wrong: u64, profile_pages: u16, profile: Option<Vec<u8>>, before: Cell<u16> }
impl Lens {
    fn value(&self, random: &mut Random, number: u32) -> u16 {
        match (number, self.status) {
            (STATUS_COMMAND, Some(status)) => status,
            (OTHER_COMMAND, Some(_)) => self.other,
            (PAGES_COMMAND, _) => self.profile_pages,
            (_, Some(_)) => 0,
            (FAULTS_COMMAND, None) => if random.one_in(2 * self.wrong) { random.next() as u16 } else { 0 },
            (VERDICT_COMMAND, None) => if random.one_in(2) { random.below(8) as u16 } else { 0 },
            _ => random.next() as u16,
        }
    }
    fn answer(&self, random: &mut Random, guest: &Guest, sent: &[u8]) -> Result<Vec<u8>> {
        if sent.len() != 4 {
            let last = sent.len() - 1;
            let asked = sent[2..last].iter().all(|byte| *byte == 0);
            let word = u16::from_be_bytes([sent[0], sent[1]]);
            let header = if asked { self.before.replace(if word == 0xff00 { 0 } else { word }) } else { 0xff00 };
            let mut page = vec![0; sent.len()];
            page[..2].copy_from_slice(&header.to_be_bytes());
            if last <= 0x82 { for (byte, own) in page[2..last].iter_mut().zip(&self.description) { *byte = *own; } } else {
                let tables = self.profile_pages - 4;
                match &self.profile {
                    Some(profile) if header < self.profile_pages => {
                        let at = if header < tables { 0x2000 + usize::from(header) * PAGE } else { usize::from(header - tables) * PAGE };
                        page[2..last].copy_from_slice(&profile[at..at + PAGE]);
                    }
                    _ => for byte in &mut page[2..last] { *byte = random.next() as u8; },
                }
                if self.profile.is_none() && header == tables && !random.one_in(self.wrong) { page[2 + 0x47..2 + 0x49].copy_from_slice(&[0x55, 0xaa]); }
            }
            page[last] = if asked { page[..last].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) } else { 0x5a };
            if random.one_in(self.wrong) { page[last] ^= 1; }
            if random.one_in(self.wrong) { page[..2].copy_from_slice(&random.pick(&[0u16, 0xffff, 0xff00, 0x1234]).to_be_bytes()); }
            return Ok(page);
        }
        let word = u32::from_be_bytes(sent.try_into().unwrap());
        let good = if word == RESET { RESET_ANSWER } else if word & 0x8000 != 0 {
            let sequence = if word & 0x0010_0000 != 0 && (self.status.is_some() || random.one_in(2)) { 0 } else { guest.word(EXPECTED_SEQUENCE)? };
            0x08008000 | sequence << 24 | guest.word(COMMAND_SENT)? & NUMBER
        } else {
            let before = guest.word(COMMAND_BEFORE)? & NUMBER;
            if before == 0 { 0 } else { before | u32::from(self.value(random, before)) << 16 }
        };
        let good = checksum(good);
        if !random.one_in(self.wrong) { return Ok(good.to_be_bytes().to_vec()); }
        let word = match random.below(6) {
            0 => RESET,
            1 => good ^ 1 << random.below(32),
            2 => random.next() as u32,
            3 => checksum(good | 0x0010_0000),
            4 => checksum(good ^ (random.next() as u32 & 7) << 24),
            _ => good | 1,
        };
        Ok(word.to_be_bytes().to_vec())
    }
}

const FITTING: [u32; 3] = [1 << 7, 1 << 12, 1 << 8 | 1 << 5];
fn world(random: &mut Random, wrong: u64) -> World {
    let mut inputs = FITTING;
    if random.one_in(4 * wrong) { inputs[2] = if random.one_in(2) { 1 << 2 | 1 << 5 } else { 0 }; }
    World { inputs, fell: random.one_in(2), stored: !random.one_in(4), noise: random.next() }
}
fn description(random: &mut Random) -> Vec<u8> {
    let mut page: Vec<u8> = (0..0x80).map(|_| random.next() as u8).collect();
    let number = random.pick(&["LX201B", "LX204A", "LX207A", "LX210A", "LX213A", "LX216A", "LY050A"]);
    page[..8].fill(0);
    page[..6].copy_from_slice(number.as_bytes());
    page[8] = random.pick(b"CFX\xff");
    for (at, letters) in [(9, "L"), (10, "SZP"), (11, "NGS"), (12, "AFW")] { page[at] = if random.one_in(40) { 0x20 } else { random.pick(letters.as_bytes()) }; }
    [page[0x62], page[0x63]] = random.pick(&[[1, 0], [1, 1], [1, 0x10], [2, 0x01], [2, 0x20], [2, 0x30], [2, 0x50], [2, 0x51], [3, 0], [2, 0x33]]);
    page
}
/// The first two places hold the lens or not quite.
fn directory(random: &mut Random, lens: &[u8], settings: &Settings) -> Vec<u8> {
    let mut directory: Vec<u8> = (0..DIRECTORY_BYTES).map(|_| random.next() as u8).collect();
    directory[..3].copy_from_slice(&[0, 0, random.pick(&[0, 1, 2, 2])]);
    directory[4..8].copy_from_slice(&0xabc1_23f9u32.to_le_bytes());
    for entry in directory[8..].chunks_exact_mut(0x80).take(2) {
        entry[0x10..0x18].copy_from_slice(&lens[8..16]);
        entry[0x18..0x22].copy_from_slice(&lens[0x50..0x5a]);
        entry[0x2a..0x2c].copy_from_slice(&lens[0x5a..0x5c]);
        entry[0x48..0x4a].copy_from_slice(&[settings.read(0x204), settings.read(0x205)]);
        if random.one_in(2) { let at = random.pick(&[0x10, 0x1a, 0x2a, 0x48]); entry[at] ^= 1; }
    }
    directory
}
fn commands(random: &mut Random, room: u32) -> Option<Event> {
    let request = 0x7202 + random.below(0x5b) as u16;
    if (0x7251..=0x7255).contains(&request) { return None; }
    let count = random.below(4) as u32;
    if count + 1 > room { return None; }
    let mut payload = vec![0u32; 12];
    payload[0] = if random.one_in(5) { 0 } else { callback(u32::from(request) - 0x7200) };
    for word in &mut payload[1..1 + count as usize] { *word = (random.next() as u32 & 0x1ff) << 6 | (random.next() as u32 & 0xf) << 16; }
    payload[11] = count;
    Some(Event::Request { request, payload })
}

/// Where stock sends the focus of a start, and the travel. Ours stops at the travel's ends, and stays without a travel.
fn sent_beyond(stock: &mut Guest, seen: &Seen) -> Result<bool> {
    let Some(target) = seen.effects.iter().find_map(|effect| match effect { Effect::Post { request: 0x721d, payload, .. } => payload.get(4).map(|word| (word >> 16) as i16), _ => None }) else { return Ok(false) };
    Ok(!stock.travel()?.is_some_and(|[low, high]| (low..=high).contains(&target)))
}
/// The lens let go of the pin before the movement's order went out. Stock tells the asker of an end and sends the order all the same, ours sends none.
fn over_before_it_began(effects: &[Effect]) -> bool {
    let orders = effects.iter().position(|effect| matches!(effect, Effect::Post { request: 0x722b, .. }));
    let ends = effects.iter().position(|effect| matches!(effect, Effect::Post { task: OTHER_TASK, request: 0x4233..=0x4238 | 0x424c, .. }));
    matches!((ends, orders), (Some(end), Some(order)) if end < order)
}
/// Orders whose way ours changes stay out: a target beyond the travel, and a movement that needs the pin before the last
/// one is over.
fn control(random: &mut Random, stock: &mut Guest, calm: bool) -> Result<Option<Event>> {
    let free = stock.word(PIN_WAITS)? == 0 && stock.word(PIN_STATE)? == 1;
    let together = stock.word(RUNTIME + 0x10c)? != 0;
    let asker = callback(MOVED + random.below(4) as u32);
    let given = |arguments: &[u32]| { let mut all = [0; 8]; all[..arguments.len()].copy_from_slice(arguments); all };
    let (side, class) = (random.below(3) as u32, random.below(0x18) as u32);
    let started = [stock.word(MACHINES + 16)? & 0xffff, stock.word(MACHINES + 16)? >> 16];
    let wanted = random.below(0x21) as u32;
    let machine = &FOCUS_MACHINES[random.below(7) as usize];
    let state = stock.word(MACHINES + 2 * (machine.slot & !1))? >> 16 * (machine.slot & 1) & 0xffff;
    let (entry, arguments) = match random.below(30) {
        22..=26 if free && state == 0 => {
            let place = stock.word(RUNTIME + 0xd4)? & 0xffff;
            let scale = random.below(0x1000) as u32;
            let distance = random.below(0x80) as u32;
            (machine.entry, match machine.request {
                0xc => [0xc, asker, distance, random.below(0x8000) as u32, random.below(3) as u32, 0, side, class],
                0xf => [0xf, asker, random.below(3) as u32, scale, 0, place.wrapping_sub(distance) & 0xffff | place.wrapping_add(random.below(0x40) as u32) << 16, side, class],
                0x11 => given(&[0x11, asker, scale, class]),
                request if machine.wanted => given(&[request, wanted, asker, 0, scale]),
                request => [request, asker, distance, random.below(3) as u32, 1, side, class, random.below(4) as u32],
            })
        }
        22..=26 if free => (machine.entry, given(&[machine.moved, wanted])),
        27..=29 if state != 0 => (machine.entry, given(&[random.pick(machine.events), wanted])),
        16 | 17 if free && started == [0; 2] => if random.one_in(3) { (START_AGAIN, given(&[3, wanted])) } else { (START_NEW, given(&[2, wanted])) },
        18..=20 if free && started != [0; 2] => if started[0] != 0 { (START_NEW, given(&[if started[0] == 1 { 0x4c } else { 0x33 }, wanted])) } else { (START_AGAIN, given(&[0x4c, wanted])) },
        21 if free => (random.pick(&[START_NEW, START_AGAIN]), given(&[random.pick(&[2, 3, 0x4c, 0x33, 0x20]), wanted])),
        kind @ 0..=4 if free => {
            let Some([low, high]) = stock.travel()? else { return Ok(None) };
            let target = i32::from(low) + random.below((i32::from(high) - i32::from(low)) as u64 + 1) as i32;
            let distance = target - i32::from(stock.word(RUNTIME + 0xd4)? as i16);
            if i16::try_from(distance).is_err() { return Ok(None); }
            if kind < 3 { (0x76cbf0, given(&[asker, distance as u32, side, 0, side, class, 1])) } else { (0x76b564, given(&[asker, distance as u32, side, random.below(0x8000) as u32, 0, side, class, 1])) }
        }
        5 | 6 => {
            // A watched aperture that fails gives up the pin in stock alone.
            let kind = random.pick(&[1, 2, 4, 10]);
            if !free && (kind == 1 || !together || !calm) { return Ok(None); }
            (0x76c51c, given(&[asker, random.below(0x40) as u32, random.below(2) as u32, 0, side, kind]))
        }
        7 if free => (0x76b2d8, given(&[random.below(2) as u32])),
        8 => (0x76b3cc, given(&[random.below(0x8000) as u32])),
        9 => (0x76be84, [0; 8]),
        10 => (0x76bfb0, [0; 8]),
        11 => (0x76c068, given(&[random.below(2) as u32, random.below(3) as u32, random.below(4) as u32])),
        12 => (0x76c188, [0; 8]),
        13 => (0x76ac60, given(&[random.below(4) as u32])),
        14 => (random.pick(&[0x76af94, 0x76a768, 0x76c39c, 0x76c338]), [0; 8]),
        _ => return Ok(None),
    };
    Ok(Some(Event::Control { entry, arguments }))
}

/// A message to lens control that fits the state its task is in more often than not.
fn order(random: &mut Random, stock: &mut Guest) -> Result<Option<Event>> {
    let whole = stock.word(MACHINES)? & 0xffff;
    let asker = callback(MOVED + random.below(8) as u32);
    let wanted = random.below(0x21) as u32;
    let (side, class, scale) = (random.below(3) as u32, random.below(0x18) as u32, random.below(0x1000) as u32);
    let distance = random.below(0x100) as u32;
    let distance = if random.one_in(2) { distance } else { distance.wrapping_neg() & 0xffff };
    let place = stock.word(RUNTIME + 0xd4)? & 0xffff;
    let [low, high] = [place.wrapping_sub(random.below(0x80) as u32) & 0xffff, place.wrapping_add(random.below(0x80) as u32) & 0xffff];
    let approach = random.below(3) as u32;
    let last = random.below(4) as u32;
    let number = if whole < 2 && !random.one_in(4) { 2 } else { random.pick(&[2, 3, 4, 5, 6, 7, 8, 9, 0xb, 0xb, 0xb, 0xc, 0xc, 0xd, 0xe, 0xf, 0x10, 0x11, 0x12, 0x13, 0x13, 0x13, 0x14, 0x17, 0x20, 0x45, 0x46]) };
    let payload = match number {
        2 => vec![0, 0, 0, 0, wanted, asker, callback(MOVED + 8)],
        3 => vec![asker, random.below(2) as u32],
        4..=6 => vec![asker, wanted, scale],
        7 => vec![asker, random.below(2) as u32, 0, 0, u32::from(random.one_in(4)), wanted],
        8 => vec![0, 0, wanted],
        0xb => vec![asker, distance, approach, 1, side, class, last],
        0xc => vec![asker, distance, random.below(0x8000) as u32, approach, 0, side, class, last],
        0xd => vec![random.below(0x8000) as u32],
        0xf => vec![asker, random.below(3) as u32, scale, 0, low | high << 16, side, class, 0, random.below(3) as u32],
        0x10 => vec![asker, distance | low << 16, high, class],
        0x11 => vec![asker, scale, class, wanted],
        0x13 => vec![asker, random.below(0x40) as u32, random.below(2) as u32, 0, side, random.pick(&[1, 2, 4, 10])],
        0x14 => vec![callback(MOVED + 9), random.below(2) as u32],
        0x17 => vec![callback(MOVED + 10), random.below(5) as u32],
        _ => Vec::new(),
    };
    Ok(Some(Event::Order { request: 0x4200 + number as u16, payload }))
}

/// What stock's side has under way.
#[derive(Default)]
struct Under { sent: Option<Vec<u8>>, waits: bool, ticks: BTreeMap<u32, bool>, interrupts: BTreeMap<u32, u32> }
impl Under {
    fn note(&mut self, effects: &[Effect]) {
        for effect in effects {
            match effect {
                Effect::Sent(bytes) => self.sent = Some(bytes.clone()),
                Effect::Call { entry: TIMER_START, .. } => self.waits = true,
                Effect::Call { entry: TIMER_STOP | TIMER_CLOSE, .. } => self.waits = false,
                Effect::Call { entry: PORT_STOP | PORT_CLOSE, .. } => self.sent = None,
                Effect::Call { entry: TICKS_START, arguments } => { self.ticks.insert(arguments[4], arguments[1] != 0); }
                Effect::Call { entry: TICKS_CANCEL, arguments } => { self.ticks.remove(&arguments[0]); }
                Effect::Call { entry: REGISTER, arguments } => { self.interrupts.insert(arguments[2], arguments[0]); }
                Effect::Call { entry: RELEASE, arguments } => { self.interrupts.remove(&arguments[0]); }
                _ => {}
            }
        }
    }
    fn tick(&mut self, handle: u32) -> Event { if !self.ticks[&handle] { self.ticks.remove(&handle); } Event::Handle(handle) }
}

/// Stock puts a page into the buffer when it is asked for, and a word sent before it takes the first four bytes.
fn overwritten(effects: &[Effect]) -> bool {
    effects.iter().any(|effect| matches!(effect, Effect::Sent(bytes) if bytes.len() > 4 && !matches!(bytes[..4], [0xff, 0xff | 0, ..] | [0, 0, ..] | [0, 1..=128, 0, 0])))
}

/// Stock asks for pages whatever count the lens gave.
fn unbounded(stock: &Guest, effects: &[Effect]) -> Result<bool> {
    let asks = effects.iter().any(|effect| matches!(effect, Effect::Post { task: LINK_TASK, request: 0x7254, payload, .. } if payload[1] == 11));
    Ok(asks && !(4..=128).contains(&(stock.word(LOADING + 0x30)? & 0xffff)))
}

struct Scenario { start: Start, boot: Seen, steps: Vec<(Step, Seen)> }

/// Commands only while the reply queue has room for them. A second stop waits for the first.
fn scenario(stock: &mut Guest, seed: u64, length: usize) -> Result<Scenario> {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let settings = Settings { seed, version: random.pick(&[[2, 0x50], [2, 0x50], [2, 0x32]]), bank: BTreeMap::new() };
    let powered = random.one_in(4);
    let calm = seed % 4 == 0;
    let wrong = if calm { 1 << 40 } else { random.pick(&[15, 60, 300, 1 << 40]) };
    let lens = Lens { description: description(&mut random), status: None, other: 0, wrong, profile_pages: random.pick(&[4, 5, 7]), profile: None, before: Cell::new(0) };
    let mut directory = directory(&mut random, &lens.description, &settings);
    if calm { directory[2] = u8::from(random.one_in(2)); }
    let by_messages = seed % 2 == 0;
    let start = Start { settings, by_messages, powered, directory, kept: None };
    let boot = stock.boot(&start)?;
    let mut under = Under::default();
    let mut steps: Vec<(Step, Seen)> = Vec::new();
    let clear = Event::Control { entry: 0x76aab8, arguments: [0; 8] };
    let mut opening = VecDeque::from([clear, Event::Enter { entry: LOOK, arguments: [1, callback(WITH_STATUS), 0, 0], data: Vec::new() }, Event::Task(WATCH_TASK)]);
    if by_messages { opening.extend([Event::Order { request: 0x4200, payload: Vec::new() }, Event::Task(OTHER_TASK)]); }
    let mut idle = 0;
    while steps.len() < length {
        let mut world = world(&mut random, lens.wrong);
        let state = stock.word(WATCH_STATE)?;
        let count = |stock: &mut Guest, task: u32| stock.state.get_mut().queues.get(&task).map_or(0, VecDeque::len);
        let queued = [count(stock, LINK_TASK), count(stock, WATCH_TASK)];
        let load = stock.load();
        if stock.word(RING_COUNT)? == 0 && stock.state.get_mut().queues.get(&LINK_TASK).and_then(VecDeque::front).is_some_and(|message| message.request == 0x7251) {
            let step = (Event::Drop, world);
            let seen = stock.step(&step)?;
            steps.push((step, seen));
            continue;
        }
        let event = if let Some(event) = opening.pop_front() { Some(event) } else {
            match random.below(27) {
                24..=26 if by_messages => {
                    let waiting = count(stock, OTHER_TASK);
                    let free = stock.word(PIN_WAITS)? == 0 && stock.word(PIN_STATE)? == 1;
                    if stock.ready() && free && waiting != 0 && random.one_in(2) { Some(Event::Task(OTHER_TASK)) } else if waiting < 3 && (state == 4 || random.one_in(20)) { order(&mut random, stock)? } else { None }
                }
                24..=26 if stock.ready() && (state == 4 || random.one_in(20)) => control(&mut random, stock, calm)?,
                20 | 21 if load == Load::Ready => Some(Event::Task(LOAD_TASK)),
                22 if load == Load::Idle && random.one_in(if state >= 3 { 1 } else { 20 }) => Some(Event::Enter { entry: ASK_LOAD, arguments: [0, callback(LOADED), 0, 0], data: Vec::new() }),
                23 if load == Load::Expirable && random.one_in(lens.wrong) => Some(Event::Expired),
                0..=3 if queued[0] != 0 => Some(Event::Task(LINK_TASK)),
                4..=7 if queued[1] != 0 => Some(Event::Task(WATCH_TASK)),
                8..=11 => under.sent.take().map(|sent| lens.answer(&mut random, stock, &sent).map(Event::Exchanged)).transpose()?,
                12 | 13 if !calm || under.sent.is_none() => std::mem::take(&mut under.waits).then_some(Event::Waited),
                14 if idle > 3 && !under.ticks.is_empty() => { let handles: Vec<u32> = under.ticks.keys().copied().collect(); Some(under.tick(random.pick(&handles))) }
                15 | 16 if !under.interrupts.is_empty() => {
                    let (handle, source) = under.interrupts.iter().nth(random.below(under.interrupts.len() as u64) as usize).map(|(handle, source)| (*handle, *source)).ok_or("no interrupt")?;
                    // The attention pin has the level its edge leads to, now and then not.
                    if (source == 0x75) != random.one_in(lens.wrong) { world.inputs[0] &= !(1 << 7); }
                    if source == REMOVAL && !random.one_in(2 * lens.wrong) { None } else { Some(Event::Handle(handle)) }
                }
                17 if !calm || state == 0 => match random.below(12) {
                    0..=3 if state == 0 => Some(Event::Enter { entry: ATTACH, arguments: [callback(WITH_STATUS + 1), random.pick(&[0, 0, 0, 1]), u32::from(!random.one_in(5)), 0], data: Vec::new() }),
                    4 if random.one_in(8) && state != 0 && stock.word(WATCH_STATE + 0x4c)? == 0 && stock.state.get_mut().queues.get(&WATCH_TASK).is_none_or(|queue| queue.iter().all(|message| message.request != 0x7302)) =>
                        Some(Event::Enter { entry: STOP, arguments: [callback(WITH_STATUS + 2), 0, 0, 0], data: Vec::new() }),
                    5 => Some(Event::Enter { entry: PAUSE, arguments: [callback(WITHOUT), 0, 0, 0], data: Vec::new() }),
                    6 | 7 => Some(Event::Enter { entry: POLL, arguments: [0; 4], data: Vec::new() }),
                    8 => Some(Event::Enter { entry: RESUME, arguments: [callback(WITH_STATUS + 3), 0, 0, 0], data: Vec::new() }),
                    9 => Some(Event::Enter { entry: SUSPEND, arguments: [callback(WITH_STATUS + 4), 0, 0, 0], data: Vec::new() }),
                    10 => Some(Event::Enter { entry: TABLES, arguments: [0; 4], data: Vec::new() }),
                    _ => None,
                },
                18 => {
                    let place = random.below(33) as u32;
                    let interval = random.below(3) as u32;
                    let order = [interval | interval << 16, random.pick(&[2, 8, 10, 14, 15]), 0, callback(WITHOUT + 1 + place), 0];
                    Some(Event::Enter { entry: ORDER, arguments: [place, DATA, 0, 0], data: order.iter().flat_map(|word: &u32| word.to_le_bytes()).collect() })
                }
                19 if !calm => {
                    let waiting: usize = stock.state.get_mut().queues.get(&LINK_TASK).map_or(0, |queue| queue.iter().filter(|message| message.payload.len() == 0x30).map(|message| usize::from(message.payload[0x2c]) + 1).sum());
                    let room = 8u32.saturating_sub(stock.word(RING_COUNT)? + waiting as u32);
                    // Its answer would come between those lens control waits for.
                    if stock.word(LINK_STATE)? == 2 && stock.ready() && random.one_in(3) { commands(&mut random, room) } else { None }
                }
                _ => None,
            }
        };
        let Some(event) = event else { idle += 1; continue };
        idle = 0;
        // Without room in the queue to the lens ours refuses commands whole, and stock loses some.
        if matches!(event, Event::Task(LINK_TASK)) && stock.word(LINK_STATE)? == 2 {
            let waiting = stock.word(COMMANDS_WAITING)?;
            let count = stock.state.get_mut().queues.get(&LINK_TASK).and_then(VecDeque::front).filter(|message| message.payload.len() == 0x30).map(|message| u32::from(message.payload[0x2c]));
            if count.is_some_and(|count| waiting + count + 1 > MOST_WAITING) { break; }
        }
        let step = (event, world);
        let seen = stock.step(&step).map_err(|error| format!("{error} at step {} {:x?}", steps.len(), step.0))?;
        if overwritten(&seen.effects) || unbounded(stock, &seen.effects)? { break; }
        if sent_beyond(stock, &seen)? || over_before_it_began(&seen.effects) { break; }
        under.note(&seen.effects);
        steps.push((step, seen));
    }
    Ok(Scenario { start, boot, steps })
}

fn compare(owned: &mut Guest, scenario: &Scenario) -> Result<Option<(usize, String)>> {
    match owned.boot(&scenario.start) {
        Err(error) => return Ok(Some((0, format!("start: {error}")))),
        Ok(boot) => if let Some(what) = difference(&scenario.boot, &boot) { return Ok(Some((0, format!("start: {what}")))); }
    }
    for (index, (step, seen)) in scenario.steps.iter().enumerate() {
        match owned.step(step) {
            Err(error) => return Ok(Some((index, error))),
            Ok(owned) => if let Some(what) = difference(seen, &owned) { return Ok(Some((index, what))); }
        }
    }
    Ok(None)
}

/// A camera's RAM with its lens ready.
struct Capture<'a> { ram: &'a [u8] }
impl Capture<'_> {
    fn bytes(&self, address: u32, count: usize) -> Result<&[u8]> { self.ram.get((address & 0x3fff_ffff) as usize..).and_then(|ram| ram.get(..count)).ok_or("the capture is short".to_string()) }
    fn word(&self, address: u32) -> Result<u32> { Ok(u32::from_le_bytes(self.bytes(address, 4)?.try_into().unwrap())) }
    fn profile(&self) -> Result<Vec<u8>> { Ok(self.bytes(self.word(BANK_POINTER)? + PROFILE, PROFILE_BYTES)?.to_vec()) }
    fn settings(&self) -> Result<Settings> {
        let bank = self.word(0x96ca50)?;
        let keys = (0..0x300).chain(0x4000..0x4070).chain(0x3e0000..0x3e3000);
        Ok(Settings { seed: 1, version: [0; 2], bank: keys.map(|key| Ok((key, self.bytes(bank + key, 1)?[0]))).collect::<Result<_>>()? })
    }
    /// The last words on the wire, the oldest first, from a request on.
    fn words(&self) -> Result<Vec<u32>> {
        let next = self.word(0x919b34)?;
        let mut words: Vec<u32> = (0..64).map(|index| self.word(0x919a34 + 4 * ((next + index) % 64))).collect::<Result<_>>()?;
        while words.len() > 1 && (words[0] & 0x8000 != 0 || words[0] & NUMBER == 0) { words.drain(..2); }
        Ok(words)
    }
}

/// Where the captured lens's profile comes from in a run.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum Source { Store, Lens, Driven }

/// What the load is at. Stock's wait for a paused watch has no end of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Load { Idle, Ready, Pausing, Expirable }

#[derive(Serialize)]
struct Recorded { from: Source, prepared: Vec<u32>, profile_like_the_capture: bool, steps: usize, wire_words: usize, recorded_words: usize, recorded_words_found_at: Option<usize>, memory_unlike_the_capture: Vec<String>, watch_state: u32, driven: Vec<u32>, difference: Option<(usize, String)> }

/// The camera of the capture attaches its lens and polls it: tasks first, then the wire, and a tick only when nothing else is under way.
fn recorded(stock: &mut Guest, owned: &mut Guest, capture: &Capture<'_>, from: Source) -> Result<(Recorded, Scenario)> {
    let mut random = Random(1);
    let recorded_words = capture.words()?;
    let said = |command: u32| recorded_words.iter().find(|word| **word & (NUMBER | 0x8000) == command && **word >> 16 != 0).map(|word| (word >> 16) as u16).ok_or(format!("the capture answers no {command:#x}"));
    let lens = Lens { description: capture.bytes(DESCRIPTION, 0x80)?.to_vec(), status: Some(said(STATUS_COMMAND)?), other: said(OTHER_COMMAND)?, wrong: 1 << 60, profile_pages: TABLE_PAGES + 4, profile: Some(capture.profile()?), before: Cell::new(0) };
    let mut directory = capture.bytes(DIRECTORY, DIRECTORY_BYTES)?.to_vec();
    if from == Source::Lens { directory[2] = 0; }
    let start = Start { settings: capture.settings()?, by_messages: false, powered: false, directory, kept: Some(capture.profile()?) };
    let boot = stock.boot(&start)?;
    let mut scenario = Scenario { start, boot, steps: Vec::new() };
    let mut opening = VecDeque::from([Event::Enter { entry: LOOK, arguments: [1, 0, 0, 0], data: Vec::new() }, Event::Task(WATCH_TASK),
        Event::Enter { entry: ATTACH, arguments: [callback(WITH_STATUS + 1), 0, 1, 0], data: Vec::new() }]);
    let mut under = Under::default();
    let mut wire = Vec::new();
    let (mut ordered, mut ticks) = (false, 0);
    let mut closing: VecDeque<Event> = if from != Source::Driven { VecDeque::new() } else {
        let call = |entry: u32, given: &[u32]| { let mut arguments = [0; 8]; arguments[..given.len()].copy_from_slice(given); Event::Control { entry, arguments } };
        [call(0x76aab8, &[]), call(0x76b2d8, &[0]), call(START_NEW, &[2, 0]), call(START_NEW, &[0x4c, 0]), call(START_NEW, &[0x33, 0]), call(0x76be84, &[]), call(0x76cbf0, &[callback(MOVED), 40, 0, 0, 0, 5, 1]), call(0x76bfb0, &[]), call(0x76b564, &[callback(MOVED), 25, 1, 0x200, 0, 1, 5, 1]), call(0x76c068, &[1, 0, 2]),
            call(0x76c51c, &[callback(MOVED + 1), 0x25, 0, 0, 1, 4]), call(0x76c188, &[])].into()
    };
    let world = World { inputs: FITTING, fell: false, stored: true, noise: 1 };
    loop {
        let mut now = world;
        let waits = |guest: &mut Guest, task: u32| guest.state.get_mut().queues.get(&task).is_some_and(|queue| !queue.is_empty());
        let event = if let Some(event) = opening.pop_front() { event }
            else if waits(stock, LINK_TASK) { Event::Task(LINK_TASK) }
            else if waits(stock, WATCH_TASK) { Event::Task(WATCH_TASK) }
            else if stock.load() == Load::Ready { Event::Task(LOAD_TASK) }
            else if let Some((handle, source)) = under.interrupts.iter().find(|(_, source)| **source != REMOVAL).map(|(handle, source)| (*handle, *source)) {
                if source == 0x75 { now.inputs[0] &= !(1 << 7); }
                under.interrupts.remove(&handle);
                Event::Handle(handle)
            }
            else if let Some(sent) = under.sent.take() {
                let received = lens.answer(&mut random, stock, &sent)?;
                if sent.len() == 4 { for bytes in [&sent, &received] { wire.push(u32::from_be_bytes(bytes[..].try_into().unwrap())); } } else { wire.clear(); }
                Event::Exchanged(received)
            }
            else if std::mem::take(&mut under.waits) { Event::Waited }
            else if !ordered && stock.word(WATCH_STATE)? == 2 {
                ordered = true;
                // One status command more puts the sequence numbers where the capture has them.
                let mut payload = vec![0; 12];
                [payload[0], payload[1], payload[11]] = [callback(0x0c), STATUS_COMMAND, 1];
                opening.push_back(Event::Request { request: 0x720c, payload });
                opening.push_back(Event::Enter { entry: ASK_LOAD, arguments: [0, callback(LOADED), 0, 0], data: Vec::new() });
                for place in 0..33 {
                    let order = capture.bytes(VALUES + 20 * place, 20)?;
                    if order[4..8] != [0; 4] {
                        let mut data = order.to_vec();
                        data[12..16].copy_from_slice(&(if order[12..16] == [0; 4] { 0 } else { callback(WITHOUT + 1 + place) }).to_le_bytes());
                        opening.push_back(Event::Enter { entry: ORDER, arguments: [place, DATA, 0, 0], data });
                    }
                }
                opening.push_back(Event::Enter { entry: TABLES, arguments: [0; 4], data: Vec::new() });
                opening.push_back(Event::Task(WATCH_TASK));
                opening.push_back(Event::Enter { entry: POLL, arguments: [0; 4], data: Vec::new() });
                continue;
            }
            else if let Some(event) = if ticks == 60 && stock.ready() { closing.pop_front() } else { None } { event }
            else if ticks == 60 { break; }
            else if let Some(handle) = under.ticks.iter().filter(|_| ordered).map(|(handle, _)| *handle).max() { ticks += 1; under.tick(handle) }
            else { return Err(format!("nothing is left to do in state {}", stock.word(WATCH_STATE)?)) };
        let step = (event, now);
        let seen = stock.step(&step).map_err(|error| format!("{error} at step {} {:x?}", scenario.steps.len(), step.0))?;
        under.note(&seen.effects);
        scenario.steps.push((step, seen));
    }
    let found = wire.windows(recorded_words.len()).position(|window| window == recorded_words);
    if std::env::var_os("SHOW").is_some() { eprintln!("{:08x?}\n{:08x?}", &wire[wire.len() - 96..], recorded_words); }
    let mut unlike = Vec::new();
    for (name, address, count) in [("camera page", 0x8e1f60, 0x80), ("description", DESCRIPTION, 0x80), ("class", 0x93ade8, 0x10), ("last lens", 0x955970, 0x54), ("status", STATUS, 0x3c), ("questions under way", WATCH_STATE + 0x304, 0x84),
        ("version verdict", WATCH_STATE + 0x3f2, 6), ("result", PUBLIC + 8, 4), ("waits and known commands", 0x91a584, 0x60), ("supported commands", 0x91a674, 0x48), ("load", LOADING + 0x3c, 0x84), ("directory", DIRECTORY, DIRECTORY_BYTES)] {
        let ours = bytes(&*stock.cpu, address, count)?;
        let theirs = capture.bytes(address, count)?;
        let wrong: Vec<String> = ours.iter().zip(theirs).enumerate().filter(|(_, (ours, theirs))| ours != theirs).map(|(at, (ours, theirs))| format!("+{at:#x} {ours:02x} not {theirs:02x}")).take(6).collect();
        if !wrong.is_empty() { unlike.push(format!("{name}: {}", wrong.join(", "))); }
    }
    let pages = if from == Source::Store { PROFILE_BYTES } else { 0x2000 + usize::from(TABLE_PAGES) * PAGE };
    let profile_like_the_capture = bytes(&*stock.cpu, BANK + PROFILE, pages)? == capture.profile()?[..pages];
    let prepared = scenario.steps.iter().flat_map(|(_, seen)| &seen.effects).filter_map(|effect| match effect { Effect::Call { entry: PREPARE, arguments } => Some(arguments[0]), _ => None }).collect();
    let driven = scenario.steps.iter().flat_map(|(_, seen)| &seen.effects).filter_map(|effect| match effect {
        Effect::Post { request: request @ (0x7218 | 0x721d | 0x7222 | 0x424c | 0x4233..=0x4235 | 0x4237), .. } => Some(u32::from(*request)),
        Effect::Callback { number: number @ MOVED.., .. } => Some(*number),
        _ => None,
    }).collect();
    let difference = compare(owned, &scenario)?;
    let recorded = Recorded { from, prepared, profile_like_the_capture, steps: scenario.steps.len(), wire_words: wire.len(), recorded_words: recorded_words.len(), recorded_words_found_at: found, memory_unlike_the_capture: unlike, watch_state: stock.word(WATCH_STATE)?, driven, difference };
    Ok((recorded, scenario))
}

/// The stores of stock's own lens stop. Those that set a level are its latches for the next start, and the path makes none.
fn lens_stop(stock: &mut Guest) -> Result<Vec<Effect>> {
    stock.state.get_mut().effects.clear();
    stock.state.get_mut().world.noise = 0;
    let cpu = &*stock.cpu;
    /// `ldr pc, [pc, #-4]`.
    const GO: u32 = 0xe51f_f004;
    put(cpu, LENS_STOP.1, &[GO, END])?;
    stock.run(LENS_STOP.0, &[0; 7], STACK, WATCH_TASK)?;
    let level = |at: u32| at % 0x40 == 0;
    Ok(stock.state.get_mut().effects.drain(..).filter(|effect| matches!(effect, Effect::Store(at, value) if !level(*at) || value & 0xffff == 0)).collect())
}

/// A lens that never lets go of pin 0.7 after a focus drive, lens control and the fault path in one guest. What it has to do
/// is written here, beside the control that the lens does let go.
#[derive(Serialize)]
struct Deadline { begins: u32, lets_go: bool, armed: Vec<String>, cut_after: Option<u32>, cut: Vec<String>, not_done: Vec<&'static str> }
fn deadline(stock: &mut Guest, owned: &mut Guest, path: &[(u32, u32)], scenario: &Scenario, begins: u32, lets_go: bool) -> Result<Deadline> {
    const LIMIT: u32 = 300;
    const ARMED: u32 = 1 << 31;
    const EXPIRED: u32 = 1 << 30;
    const TICKS: u32 = EXPIRED - 1;
    const DRIVE: u32 = 0x76cbf0;
    const RELEASED: u32 = 0x74;
    let stop = lens_stop(stock)?;
    owned.boot(&scenario.start)?;
    for (address, word) in path { put(&*owned.cpu, *address, &[*word])?; }
    put(&*owned.cpu, TICK_REST, &[RETURN])?;
    put(&*owned.cpu, OFF_STATE, &[0; 16])?;
    put(&*owned.cpu, OFF_LOG, &[0; 128])?;
    owned.state.get_mut().armed.clear();
    let mut now = begins;
    let mut tick = |owned: &mut Guest| -> Result<Vec<Effect>> {
        now = now.wrapping_add(1);
        put(&*owned.cpu, TICK, &[now])?;
        owned.state.get_mut().effects.clear();
        owned.state.get_mut().world.noise = 0;
        owned.run(TICK_ENTRY, &[0], STACK, 0)?;
        Ok(owned.state.get_mut().effects.drain(..).filter(|effect| matches!(effect, Effect::Store(..))).collect())
    };
    let mut sources = BTreeMap::new();
    let (mut stores, mut driven_at, mut due, mut exact) = (Vec::new(), None, 0, true);
    put(&*owned.cpu, TICK, &[begins])?;
    let mut passed = 0;
    for (step, _) in &scenario.steps {
        let drives = matches!(step.0, Event::Control { entry: DRIVE, .. });
        if !lets_go && driven_at.is_some() && matches!(&step.0, Event::Handle(handle) if sources.get(handle) == Some(&RELEASED)) { break; }
        let before = owned.state.get_mut().armed.len();
        let seen = owned.step(step)?;
        for effect in &seen.effects { if let Effect::Call { entry: REGISTER, arguments } = effect { sources.insert(arguments[2], arguments[0]); } }
        exact &= owned.state.get_mut().armed[before..].iter().all(|word| *word == ARMED | begins.wrapping_add(passed + LIMIT) & TICKS);
        if drives { (driven_at, due) = (Some(passed), passed + LIMIT); }
        stores.extend(tick(owned)?);
        passed += 1;
    }
    let armed: Vec<String> = owned.state.get_mut().armed.iter().map(|word| format!("{word:08x}")).collect();
    let mut done = vec![("each focus drive arms its tick and 300 more before it goes to the link", exact && !armed.is_empty()), ("the path stores nothing before a deadline", stores.is_empty())];
    let mut cut_after = None;
    if lets_go {
        for _ in 0..2 * LIMIT { stores.extend(tick(owned)?); }
        done.push(("every movement ends, the word is 0 and the path stores nothing", armed.len() >= 3 && owned.word(DEADLINE)? == 0 && stores.is_empty()));
    } else {
        let word = owned.word(DEADLINE)?;
        while passed < due + 20 {
            let found = tick(owned)?;
            passed += 1;
            if !found.is_empty() && cut_after.is_none() { cut_after = Some(passed - (due - LIMIT)); }
            stores.extend(found);
        }
        done.push(("the path stops the lens once, 300 ticks after the drive, with the stores of stock's own stop", cut_after == Some(LIMIT) && stores == stop && stop.len() == 14));
        done.push(("the power hold is left alone", !stores.iter().any(|store| matches!(store, Effect::Store(at, _) if *at & !0xfff == HOLD))));
        done.push(("the word stays, with the mark that it is over", word & ARMED != 0 && owned.word(DEADLINE)? == word | EXPIRED));
        let timers: Vec<[u32; 2]> = owned.state.get_mut().own_timers.values().copied().collect();
        let &[[3200, end]] = timers.as_slice() else { return Err(format!("lens control has the timers {timers:x?}")) };
        let told = |effects: &[Effect], asker: u32| effects.iter().filter(|effect| matches!(effect, Effect::Callback { number, .. } if *number == asker)).count() == 1;
        owned.state.get_mut().effects.clear();
        owned.run(end, &[0, 0], STACK, 0)?;
        done.push(("lens control lets the asker go", told(&owned.state.get_mut().effects, MOVED)));
        owned.state.get_mut().effects.clear();
        put(&*owned.cpu, CONTROL_STACK, &[0, 5, 1, 0])?;
        owned.run(DRIVE, &[callback(MOVED + 2), 40, 0, 0], CONTROL_STACK, OTHER_TASK)?;
        let effects = std::mem::take(&mut owned.state.get_mut().effects);
        done.push(("the next drive is refused and its asker told at once", told(&effects, MOVED + 2) && !effects.iter().any(|effect| matches!(effect, Effect::Post { .. })) && owned.word(DEADLINE)? == word | EXPIRED));
        let mut later = Vec::new();
        for _ in 0..2 * LIMIT { later.extend(tick(owned)?); }
        done.push(("nothing is stored after that", later.is_empty()));
    }
    let cut = stores.iter().map(|store| match store { Effect::Store(at, value) => format!("{at:08x}={value:08x}"), _ => String::new() }).collect();
    Ok(Deadline { begins, lets_go, armed, cut_after, cut, not_done: done.into_iter().filter(|(_, done)| !done).map(|(what, _)| what).collect() })
}
/// The words an update of the fault path stores. One for an image that has a path already names the whole path beside its own changes.
fn switch_off(json: &[u8]) -> Result<Vec<(u32, u32)>> {
    let json: serde_json::Value = serde_json::from_slice(json).map_err(|error| error.to_string())?;
    let number = |word: &serde_json::Value, key: &str| word[key].as_u64().and_then(|value| u32::try_from(value).ok()).ok_or(format!("a word without {key}"));
    let patches = if json["path"]["patches"].is_array() { &json["path"]["patches"] } else { &json["patches"] };
    patches.as_array().ok_or("no words")?.iter().map(|word| Ok((number(word, "address")?, number(word, "new")?))).filter(|word| !matches!(word, Ok((..0x61c400, _)))).collect()
}

#[derive(Serialize)]
struct Failure { seed: u64, step: usize, what: String, event: String, before: Vec<String> }
#[derive(Default, Serialize)]
struct Report {
    /// The variables stock's functions read, and those that had one value in all runs.
    read: usize, never_varied: Vec<String>, never_ran: Vec<String>,
    image4: String, link: String, watch: String, load: String, asked_by: String, moved_by: String, scenarios: usize, events: usize, effects: usize, sent_words: usize, sent_pages: usize,
    /// Events by the watch's state after them, and the requests between the two units.
    states: BTreeMap<u32, usize>, requests: BTreeMap<String, usize>, attached: usize, dropped: usize, loads: BTreeMap<String, usize>, control: BTreeMap<String, usize>,
    recorded: Vec<Recorded>, deadline: Vec<Deadline>, not_done: Vec<&'static str>, failures: Vec<Failure>, executed: usize, faults: usize, missed: Vec<Mutation>, passed: bool,
}
const SCENARIOS: u64 = 1280;
const EVENTS: usize = 2500;
/// How many of them look for a fault.
const FAULT_SCENARIOS: usize = 320;

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, link, watch, load, requests, control, captured, output, path @ ..] = arguments.as_slice() else { return Err(USAGE.into()) };
    let image = read(&PathBuf::from(image4))?;
    let [link, watch, load, requests, control] = [link, watch, load, requests, control].map(|path| read(&PathBuf::from(path)));
    let (link, watch, load, requests, control) = (link?, watch?, load?, requests?, control?);
    let owned_sections: Sections = [sections(&link, &LINK)?, sections(&watch, &WATCH)?, sections(&load, &LOAD)?, sections(&requests, &REQUESTS)?, sections(&control, &CONTROL)?].concat();
    let mut report = Report { image4: sha256(&image), link: sha256(&link), watch: sha256(&watch), load: sha256(&load), asked_by: sha256(&requests), moved_by: sha256(&control), scenarios: SCENARIOS as usize, ..Report::default() };

    let ram = read(&PathBuf::from(captured))?;
    let library = Capture { ram: &ram }.bytes(LIBRARY, LIBRARY_BYTES)?.to_vec();
    let stock = Stock { image: &image, library: &library };
    for from in [Source::Store, Source::Lens, Source::Driven] {
        let (recorded, scenario) = recorded(&mut Guest::open(stock, None, None)?, &mut Guest::open(stock, Some(&owned_sections), None)?, &Capture { ram: &ram }, from)?;
        report.recorded.push(recorded);
        if let (Source::Driven, [path]) = (from, path) {
            let path = switch_off(&read(&PathBuf::from(path))?)?;
            // The second and third begin where the word's 30 bits and the tick's 32 run over.
            for (begins, lets_go) in [1000, 0x3fff_fff0, 0xffff_fff0].into_iter().flat_map(|begins| [(begins, false), (begins, true)]) {
                report.deadline.push(deadline(&mut Guest::open(stock, None, None)?, &mut Guest::open(stock, Some(&owned_sections), None)?, &path, &scenario, begins, lets_go)?);
            }
        }
    }
    drop(ram);

    let (coverage, replaced) = (Coverage::default(), OWNED.concat());
    let runs = on_threads(SCENARIOS as usize, |index| -> Result<_> {
        let seed = index as u64 + 1;
        let mut guest = Guest::open(stock, None, None)?;
        let _watched = coverage.watch(&*guest.cpu, &replaced)?;
        let scenario = scenario(&mut guest, seed, EVENTS).map_err(|error| format!("stock, seed {seed}: {error}"))?;
        let mut owned = Guest::open(stock, Some(&owned_sections), None)?;
        owned.state.get_mut().traced = true;
        let found = compare(&mut owned, &scenario)?;
        Ok((scenario, found, std::mem::take(&mut owned.state.get_mut().executed)))
    }).into_iter().collect::<Result<Vec<_>>>()?;
    // The faults are looked for in one guest that runs all cases, so an unchanged one has to pass them the same way.
    let mut unchanged = Guest::open(stock, Some(&owned_sections), None)?;
    for (scenario, ..) in &runs {
        if let Some((step, what)) = compare(&mut unchanged, scenario)? && runs.iter().all(|(_, found, _)| found.is_none()) { return Err(format!("a guest used again differs at step {step}: {what}")); }
    }
    let mut executed: BTreeSet<u32> = BTreeSet::new();
    for (index, (scenario, found, ran)) in runs.iter().enumerate() {
        report.events += scenario.steps.len();
        let mut state = 0;
        for ((event, _), seen) in &scenario.steps {
            state = seen.changed.iter().find(|(address, _)| *address == WATCH_STATE).map_or(state, |(_, now)| *now);
            *report.states.entry(state).or_default() += 1;
            report.dropped += usize::from(matches!(event, Event::Drop));
            if let Event::Order { request, .. } = event { *report.control.entry(format!("{request:x}")).or_default() += 1; }
            if let Event::Control { entry, .. } = event { *report.control.entry(format!("{entry:x}")).or_default() += 1; }
            report.effects += seen.effects.len();
            for effect in &seen.effects {
                match effect {
                    Effect::Post { task: LINK_TASK, request, .. } => *report.requests.entry(format!("{request:x}")).or_default() += 1,
                    Effect::Call { entry: PREPARE, arguments } => *report.loads.entry(format!("prepared {}", arguments[0])).or_default() += 1,
                    Effect::Call { entry: READ_DEFAULT, arguments } if arguments[0] == 1 => *report.loads.entry("default".into()).or_default() += 1,
                    Effect::Call { entry: READ_STORED, .. } => *report.loads.entry("stored".into()).or_default() += 1,
                    Effect::Callback { number: MOVED.., .. } => *report.control.entry(if matches!(event, Event::Control { .. }) { "ended at once" } else { "ended later" }.into()).or_default() += 1,
                    Effect::Post { task: OTHER_TASK, .. } if !matches!(event, Event::Control { .. }) => *report.control.entry("started".into()).or_default() += 1,
                    Effect::Callback { number: LOADED, .. } => *report.loads.entry("done".into()).or_default() += 1,
                    Effect::Sent(bytes) => if bytes.len() == 4 { report.sent_words += 1 } else { report.sent_pages += 1 },
                    Effect::Call { entry: KEY, arguments } if arguments[0] == 0x420 => report.attached += 1,
                    _ => {}
                }
            }
        }
        executed.extend(ran);
        if let Some((step, what)) = found {
            let before = scenario.steps[step.saturating_sub(4)..*step].iter().map(|(step, seen)| format!("{:x?} -> {:x?}", step.0, seen.effects)).collect();
            report.failures.push(Failure { seed: index as u64 + 1, step: *step, what: what.clone(), event: format!("{:x?} {:x?}", scenario.steps[*step].0, scenario.steps[*step].1.effects), before });
        }
    }
    report.executed = executed.len();
    (report.read, report.never_varied) = coverage.never_varied();
    report.never_ran = coverage.never_ran(&replaced);
        // What stock has to have done for an equal run to count.
    let loads = |way: &str| report.loads.get(way).copied().unwrap_or(0);
    let polled = |recorded: &Recorded| recorded.watch_state == 4 && recorded.profile_like_the_capture;
    let done = [
        ("the captured lens attaches, is polled and gets its own profile from the store", report.recorded.iter().any(|recorded| recorded.from == Source::Store && polled(recorded) && recorded.prepared == [0] && recorded.memory_unlike_the_capture.is_empty())),
        ("the wire repeats the 64 captured words", report.recorded.iter().any(|recorded| recorded.recorded_words_found_at.is_some())),
        ("the captured lens gives its own profile page by page", report.recorded.iter().any(|recorded| recorded.from == Source::Lens && polled(recorded) && recorded.prepared == [1])),
        ("the captured lens starts, goes to its first place, moves its focus twice more and its aperture, and each end is reported", report.recorded.iter().any(|recorded| recorded.from == Source::Driven && recorded.driven == [0x7218, 0x424c, 0x424c, 0x721d, 0x4233, 0x721d, MOVED, 0x721d, MOVED, 0x7222, MOVED + 1])),
        ("random lenses start and move, and the ends come later", ["7218", "721d", "7222"].iter().all(|request| report.requests.get(*request).is_some_and(|sent| *sent >= 60)) && report.control.get("ended later").is_some_and(|ends| *ends >= 200) && report.control.get("started").is_some_and(|ends| *ends >= 100)),
        ("random lenses start by stock's machines", [START_NEW, START_AGAIN].iter().all(|start| report.control.get(&format!("{start:x}")).is_some_and(|asked| *asked >= 150))),
        ("random lenses are asked for each kind of focus drive", FOCUS_MACHINES.iter().all(|machine| report.control.get(&format!("{:x}", machine.entry)).is_some_and(|asked| *asked >= 80))),
        ("lens control's task gets each request", [2, 3, 4, 5, 6, 7, 8, 9, 0xb, 0xc, 0xd, 0xe, 0xf, 0x10, 0x11, 0x12, 0x13, 0x14, 0x17, 0x20, 0x45, 0x46].iter().all(|number| report.control.get(&format!("{:x}", 0x4200 + number)).is_some_and(|asked| *asked >= 100))),
        ("random lenses attach and are polled", report.attached >= 50 && report.states.get(&4).is_some_and(|events| *events > 1000)),
        ("random lenses get a profile from the store, from the lens and by default", loads("stored") >= 20 && loads("prepared 1") >= 20 && loads("default") >= 20),
    ];
    report.not_done = done.into_iter().filter(|(_, done)| !done).map(|(what, _)| what).collect();
    report.passed = report.failures.is_empty() && report.not_done.is_empty() && report.recorded.iter().all(|recorded| recorded.difference.is_none()) && report.deadline.iter().all(|deadline| deadline.not_done.is_empty());
    if report.passed && std::env::var_os("WITHOUT_FAULTS").is_none() {
        let faults: Vec<Mutation> = owned_sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
            .filter(|(address, _)| executed.contains(address)).filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        report.missed = on_threads(faults.len(), |index| -> Result<Option<Mutation>> {
            let mut guest = Guest::open(stock, Some(&owned_sections), Some(faults[index]))?;
            for (scenario, ..) in runs.iter().take(FAULT_SCENARIOS) { if compare(&mut guest, scenario)?.is_some() { return Ok(None); } }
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
        Err(error) => { eprintln!("lens-pair-replay: {error}"); ExitCode::from(2) }
    }
}
