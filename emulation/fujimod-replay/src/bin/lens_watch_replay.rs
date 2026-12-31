//! Runs the lens watch beside stock's: messages, callbacks, keys, timers, questions to the lens, every access to the pin
//! controller and the watch's memory after each event. Events come in random order, and the lens also answers wrongly.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{Coverage, UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-watch-replay IMAGE4 WATCH_ELF OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const WATCH: [(u32, u32); 1] = [(0x6c1858, 0x6c5a7c)];
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const END: u32 = 0x60000000;
const CALLBACKS: u32 = 0x60008000;
const TASK_STACK: u32 = 0x60020000;
const STACK: u32 = 0x60024000;
const DATA: u32 = 0x60025000;
const PAGE_SOURCE: u32 = 0x60026000;
const PAGE: usize = 0x80;
const DATA_BYTES: usize = 0x40;
const RETURN: u32 = 0xe12fff1e;
const MOST_INSTRUCTIONS: usize = 400_000;
const TASK_NUMBER: u32 = 0x63;

const STATE: u32 = 0x96aff4;
const PAYLOAD: u32 = STATE + 0x10;
const PUBLIC: u32 = 0x95e1d0;
const BOOT_POWER: u32 = 0xa0140;
const CAMERA_PAGE: u32 = 0x8e1f5c;
/// What must be equal after each event.
const MEMORY: [(u32, usize); 8] = [(STATE, 0x408), (PUBLIC, 0x28), (CAMERA_PAGE, 0x98), (0x93c544, 0x80), (0x95ca68, 0x80), (0x93ade8, 0x10), (0x955970, 0x54), (BOOT_POWER, 4)];

/// Noise before the task's start.
const SET_BY_THE_TASK: [(u32, usize); 4] = [(STATE, 0x408), (PUBLIC, 0x10), (CAMERA_PAGE, 0x84), (0x955970, 0x50)];

const CREATE: u32 = 0x6c5924;
const LOOK: u32 = 0x6c59ac;
const ATTACH: u32 = 0x6c59ec;
const STOP: u32 = 0x6c5a54;
const PAUSE: u32 = 0x6c5a7c;
const POLL: u32 = 0x6c5aa4;
const RESUME: u32 = 0x6c5ad0;
const SUSPEND: u32 = 0x6c5af8;
const TABLES: u32 = 0x6c5b20;
const ORDER: u32 = 0x6c4ba4;
const STATUS: u32 = 0x6c4bec;
const ONCE: [(u32, u32, usize); 3] = [(0x6c5768, 4, 3), (0x6c5808, 0, 9), (0x6c5870, 8, 2)];
/// Entries whose answer their callers use.
const ANSWERING: [u32; 6] = [0x6c2c08, STATUS, 0x6c4c24, 0x6c4c68, 0x6c58d8, CREATE];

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
const TIMER_START: u32 = 0x69b328;
const TIMER_CANCEL: u32 = 0x69b7a4;
const REGISTER: u32 = 0x64e918;
const RELEASE: u32 = 0x64eb20;
const HOLD: u32 = 0x6b8194;
const EDGE: u32 = 0x6b8284;
const STABILIZER: u32 = 0x6b7850;
const USE_TABLES: u32 = 0x6b94a0;
const ACCEPTED: u32 = 0x6c6abc;
const NAMED: u32 = 0x6a2cf0;
/// Stock takes the outputs of all ports away when the lens leaves before anyone asked for it. Ours does not.
const RESET_PORTS: u32 = 0x6568ec;

const OPEN: u32 = 0x6bd934;
const ASK_PAGE: u32 = 0x6ba3d8;
const GIVE_PAGE: u32 = 0x6ba44c;
const VERDICT: u32 = 0x6bd45c;
const STATUS_QUESTION: u32 = 0x6bd2a8;
/// The questions whose only argument is a function.
const PLAIN: [u32; 11] = [0x6bd8d0, 0x6ba648, 0x6bd680, 0x6bd71c, VERDICT, STATUS_QUESTION, 0x6bcf44, 0x6bcd90, 0x6bcd04, 0x6bcc78, 0x6bcbec];
/// With a request before it, and the words stock sets there.
const WITH_REQUEST: [(u32, usize); 5] = [(0x6bd5b4, 2), (0x6b9f30, 2), (0x6bd4e8, 2), (ASK_PAGE, 3), (GIVE_PAGE, 3)];
const WITH_QUESTION: [u32; 4] = [0x6bd1f8, 0x6bd140, 0x6bd088, 0x6bcfd0];
const SERVICES: [u32; 26] = [MASK, UNMASK, COPY, ENTER, LEAVE, CURRENT_TASK, DELAY, NOTIFY, OPEN_QUEUE, SEND, RECEIVE, START_TASK, ERROR_EVENT, KEY, SETTING, TIMER_START, TIMER_CANCEL, REGISTER, RELEASE,
    HOLD, EDGE, STABILIZER, USE_TABLES, ACCEPTED, NAMED, RESET_PORTS];
const TOKEN: u32 = 0x53;
const PINS: u32 = 0xfff89000;
const INTERRUPTS: u32 = 0xfffb3000;

/// Callbacks by number. Those below `STATUS_LESS` get a status, those below `WITH_DATA` nothing, the rest a status and bytes.
const STATUS_LESS: u32 = 0x20;
const WITH_DATA: u32 = 0x60;
const CALLBACK_COUNT: u32 = 0x68;
fn callback(number: u32) -> u32 { CALLBACKS + 4 * number }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Message { request: u16, sender: u8, payload: Vec<u32> }
/// How many words of a payload its sender sets.
fn set_words(request: u16) -> usize { match request { 0x7300 => 2, 0x7301 => 5, 0x7302..=0x7304 | 0x7308 | 0x7309 => 1, 0x730a => 0, _ => 6 } }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect {
    /// `given` is the number of the function that goes along.
    Call { entry: u32, arguments: Vec<u32>, given: Vec<usize> },
    Post(Message),
    Callback { number: u32, status: Option<u32>, data: Vec<u8> },
    Load(u32, u32),
    Store(u32, u32),
    Mask(bool),
    Data(Vec<u8>),
}

#[derive(Clone, Debug, Serialize)]
enum Event {
    Message(Message),
    /// One of the functions handed out before is called.
    Given { number: usize, arguments: [u32; 2], data: Vec<u8>, page: Vec<u8> },
    Enter { entry: u32, arguments: [u32; 4], data: Vec<u8> },
    /// Others write these words.
    Set(Vec<(u32, u32)>),
}
/// What the camera shows during an event.
#[derive(Clone, Copy, Debug, Serialize)]
struct World { inputs: [u32; 3], waiting_interrupts: u32, accepted: bool, refuses: bool, noise: u64 }
type Step = (Event, World);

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

struct State {
    settings: u64,
    version: [u8; 2],
    world: World,
    message: Option<Message>,
    /// The task's registers where it waits for a message.
    task: Option<Vec<u32>>,
    given: Vec<(u32, u32)>,
    timers: u32,
    locked: u32,
    masked: bool,
    effects: Vec<Effect>,
    finished: bool,
    port_resets: usize,
    traced: bool,
    executed: BTreeSet<u32>,
    deepest: u32,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State>, base: u32 }
/// The CPU drops first: its hooks and mappings point into the other fields.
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
        0xfffb3040 => state.world.waiting_interrupts,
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
    let (cpu, state, _) = unsafe { parts(data) };
    if !state.traced { return; }
    state.executed.insert(address as u32);
    if let Ok(stack) = get(cpu, arm::CORE[13]) { state.deepest = state.deepest.max(if stack > TASK_STACK { STACK } else { TASK_STACK }.saturating_sub(stack)); }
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
/// A word in the stack's memory has another place in ours.
fn place(address: u32) -> u32 { if (END..END + 0x30000).contains(&address) { 0 } else { address } }

fn serve(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let answer = |value: u32| set(cpu, arm::CORE[0], value);
    if (CALLBACKS..CALLBACKS + 4 * CALLBACK_COUNT).contains(&pc) {
        let number = (pc - CALLBACKS) / 4;
        let status = if (STATUS_LESS..WITH_DATA).contains(&number) { None } else { Some(argument(0)?) };
        let data = if number < WITH_DATA { Vec::new() } else { bytes(cpu, argument(1)?, ONCE[(number - WITH_DATA) as usize].2)? };
        state.effects.push(Effect::Callback { number, status, data });
        return answer(0x5a5a_5a5a);
    }
    let given = |state: &mut State, function: u32| -> Vec<usize> {
        if function == 0 { return Vec::new(); }
        state.given.push((pc, function));
        vec![state.given.len() - 1]
    };
    match pc {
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
        CURRENT_TASK => return answer(0x32),
        ACCEPTED => return answer(u32::from(state.world.accepted)),
        SETTING => {
            let key = argument(0)?;
            return answer(match key { 0x406d => u32::from(state.version[0]), 0x406e => u32::from(state.version[1]), _ => Random(state.settings ^ u64::from(key) << 8 | 1).next() as u32 & 0xff });
        }
        RECEIVE => {
            let Some(message) = state.message.take() else {
                state.task = Some(arm::CORE.iter().map(|register| get(cpu, *register)).collect::<Result<_>>()?);
                state.finished = true;
                return cpu.stop();
            };
            if (argument(0)?, argument(2)?) != (TASK_NUMBER, u32::MAX) || words(cpu, argument(1)? + 8, 4)? != [PAYLOAD] { return Err("receives otherwise".into()); }
            put(cpu, argument(1)?, &[u32::from(message.request) | u32::from(message.sender) << 16 | TASK_NUMBER << 24, 4 * message.payload.len() as u32])?;
            put(cpu, PAYLOAD, &message.payload)?;
            return answer(0);
        }
        SEND => {
            let header = words(cpu, argument(1)?, 12)?;
            if argument(0)? != TASK_NUMBER || header[0] >> 24 != TASK_NUMBER || !matches!(header[1], 0 | 24) || (header[1] == 0) != (header[2] == 0) { return Err(format!("posts {header:x?}")); }
            let request = header[0] as u16;
            let mut payload = if header[1] == 0 { Vec::new() } else { words(cpu, header[2], 24)? };
            for word in payload.iter_mut().skip(set_words(request)) { *word = 0; }
            state.effects.push(Effect::Post(Message { request, sender: (header[0] >> 16) as u8, payload }));
            return answer(u32::from(state.world.refuses));
        }
        RESET_PORTS => { state.port_resets += 1; return Ok(()); }
        TIMER_START => {
            state.timers += 1;
            put(cpu, argument(3)?, &[0x9000 + state.timers])?;
            let given = given(state, argument(2)?);
            state.effects.push(Effect::Call { entry: pc, arguments: vec![argument(0)?, argument(1)?, place(argument(3)?)], given });
            return answer(0);
        }
        REGISTER => {
            state.timers += 1;
            put(cpu, argument(2)?, &[0x9000 + state.timers])?;
            let given = given(state, argument(1)?);
            state.effects.push(Effect::Call { entry: pc, arguments: vec![argument(0)?, argument(2)?], given });
            return answer(0);
        }
        EDGE => { let given = given(state, argument(1)?); state.effects.push(Effect::Call { entry: pc, arguments: vec![argument(0)?], given }); return answer(0); }
        OPEN => {
            let mut functions = given(state, argument(0)?);
            functions.extend(given(state, argument(1)?));
            state.effects.push(Effect::Call { entry: pc, arguments: Vec::new(), given: functions });
            return answer(0);
        }
        OPEN_QUEUE => { state.effects.push(Effect::Call { entry: pc, arguments: [vec![argument(0)?], words(cpu, argument(1)?, 8)?].concat(), given: Vec::new() }); return answer(u32::from(state.world.refuses)); }
        START_TASK => {
            let shape = words(cpu, argument(0)?, 24)?;
            state.effects.push(Effect::Data(bytes(cpu, shape[1], 8)?));
            let given = given(state, shape[4]);
            state.effects.push(Effect::Call { entry: pc, arguments: vec![shape[0], shape[2], shape[3], shape[5]], given });
            return answer(u32::from(state.world.refuses));
        }
        _ => {}
    }
    if PLAIN.contains(&pc) {
        let given = given(state, argument(0)?);
        state.effects.push(Effect::Call { entry: pc, arguments: Vec::new(), given });
        return answer(0);
    }
    if let Some((_, count)) = WITH_REQUEST.iter().find(|(entry, _)| *entry == pc) {
        let mut request = words(cpu, argument(0)?, 4 + 4 * count)?;
        request[0] &= 0xffff;
        let given = given(state, argument(1)?);
        state.effects.push(Effect::Call { entry: pc, arguments: request, given });
        return answer(0);
    }
    if WITH_QUESTION.contains(&pc) {
        state.effects.push(Effect::Data(bytes(cpu, argument(0)?, 3)?));
        let given = given(state, argument(1)?);
        state.effects.push(Effect::Call { entry: pc, arguments: Vec::new(), given });
        return answer(0);
    }
    let count = match pc { KEY | ERROR_EVENT | NOTIFY => 2, DELAY | TIMER_CANCEL | RELEASE | HOLD => 1, STABILIZER | USE_TABLES | NAMED => 0, _ => return Err(format!("calls {pc:#x}")) };
    let arguments = (0..count).map(argument).collect::<Result<_>>()?;
    state.effects.push(Effect::Call { entry: pc, arguments, given: Vec::new() });
    answer(0)
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Sections = [(u32, Vec<u8>)];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen { effects: Vec<Effect>, changed: Vec<(u32, u32)>, result: Option<u32> }

impl Guest {
    fn open(stock: &[u8], owned: Option<&Sections>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let world = World { inputs: [0; 3], waiting_interrupts: 0, accepted: false, refuses: false, noise: 1 };
        let state = Box::new(UnsafeCell::new(State { settings: 0, version: [2, 0x50], world, message: None, task: None, given: Vec::new(), timers: 0, locked: 0, masked: false, effects: Vec::new(),
            finished: false, port_resets: 0, traced: false, executed: BTreeSet::new(), deepest: 0, failure: None }));
        let mut contexts: Vec<Box<Context>> = [0, PINS, INTERRUPTS].into_iter().map(|base| Box::new(Context { cpu: &raw const *cpu, state: &raw const *state, base })).collect();
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        if let Some(sections) = owned {
            for (start, end) in WATCH { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        let stubs = SERVICES.into_iter().chain(PLAIN).chain(WITH_REQUEST.map(|(entry, _)| entry)).chain(WITH_QUESTION).chain([OPEN, END]);
        for context in &mut contexts {
            let data = (&raw mut **context).cast();
            if context.base != 0 { unsafe { cpu.map_mmio(u64::from(context.base), 0x1000, Mmio { read: load, write: store, data })? }; continue; }
            for at in stubs.clone() {
                put(&*cpu, at, &[RETURN])?;
                unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
            }
            put(&*cpu, CALLBACKS, &[RETURN; CALLBACK_COUNT as usize])?;
            let range = HookRange::Inclusive { begin: u64::from(CALLBACKS), end: u64::from(CALLBACKS + 4 * CALLBACK_COUNT - 1) };
            unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range })? };
            if owned.is_some() && mutation.is_none() {
                for (start, end) in WATCH { unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })? }; }
            }
        }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, memory: Vec::new(), _contexts: contexts, _ram: ram })
    }

    fn reset(&mut self, seed: u64, version: [u8; 2]) -> Result<()> {
        let mut noise = Random(seed << 8 | 1);
        for (address, bytes) in MEMORY { put(&*self.cpu, address, &vec![0; bytes / 4])?; }
        for (address, bytes) in SET_BY_THE_TASK { put(&*self.cpu, address, &(0..bytes / 4).map(|_| noise.next() as u32).collect::<Vec<_>>())?; }
        let state = self.state.get_mut();
        (state.settings, state.version, state.task, state.timers) = (seed, version, None, 0);
        state.given.clear();
        self.memory = self.compared()?;
        Ok(())
    }
    fn compared(&self) -> Result<Vec<u32>> {
        let mut memory = Vec::new();
        for (address, bytes) in MEMORY { memory.extend(words(&*self.cpu, address, bytes)?); }
        Ok(memory)
    }
    fn word(&self, address: u32) -> Result<u32> { Ok(words(&*self.cpu, address, 4)?[0]) }

    fn step(&mut self, (event, world): &Step) -> Result<Seen> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        state.effects.clear();
        (state.world, state.finished, state.locked, state.masked, state.message) = (*world, false, 0, false, None);
        set(cpu, arm::CPSR, 0x13)?;
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let mut answers = false;
        let mut data_out = false;
        let entry = match event {
            Event::Message(message) => {
                let task = state.task.take().ok_or("the task does not wait")?;
                state.message = Some(message.clone());
                for (register, value) in arm::CORE.iter().zip(&task) { set(cpu, *register, *value)?; }
                RECEIVE
            }
            Event::Given { number, arguments, data, page } => {
                let (from, function) = *state.given.get(*number).ok_or("nothing was given")?;
                cpu.write_memory(u64::from(DATA), data)?;
                if !page.is_empty() { cpu.write_memory(u64::from(PAGE_SOURCE), page)?; }
                for (index, value) in arguments.iter().enumerate() { set(cpu, arm::CORE[index], *value)?; }
                if from == START_TASK { set(cpu, arm::CORE[13], TASK_STACK)?; }
                answers = matches!(from, ASK_PAGE | GIVE_PAGE);
                function
            }
            Event::Enter { entry, arguments, data } => {
                cpu.write_memory(u64::from(DATA), data)?;
                for (index, value) in arguments.iter().enumerate() { set(cpu, arm::CORE[index], *value)?; }
                answers = ANSWERING.contains(entry) && *entry != 0x6c4c68;
                data_out = matches!(*entry, STATUS | 0x6c4c68);
                *entry
            }
            Event::Set(set) => { for (address, value) in set { put(cpu, *address, &[*value])?; } END }
        };
        if entry != END {
            let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(MOST_INSTRUCTIONS) });
            let state = self.state.get_mut();
            if let Some(failure) = state.failure.take() { return Err(failure); }
            exit.map_err(|error| error.to_string())?;
            if !state.finished { return Err(format!("stops at {:#x}", get(cpu, arm::PC)?)); }
            if state.locked != 0 || state.masked { return Err("ends inside a critical section".into()); }
        }
        if data_out { let out = bytes(cpu, DATA, DATA_BYTES)?; self.state.get_mut().effects.push(Effect::Data(out)); }
        let result = if answers { Some(get(cpu, arm::CORE[0])?) } else { None };
        let now = self.compared()?;
        let addresses = MEMORY.iter().flat_map(|(address, bytes)| (0..*bytes as u32).step_by(4).map(move |at| address + at));
        let changed = addresses.zip(self.memory.iter().zip(&now)).filter(|(_, (before, now))| before != now).map(|(address, (_, now))| (address, *now)).collect();
        self.memory = now;
        Ok(Seen { effects: self.state.get_mut().effects.clone(), changed, result })
    }
}

fn difference(stock: &Seen, owned: &Seen) -> Option<String> {
    if stock.effects != owned.effects {
        let index = stock.effects.iter().zip(&owned.effects).position(|(stock, owned)| stock != owned).unwrap_or(stock.effects.len().min(owned.effects.len()));
        return Some(format!("effect {index}: {:x?}, not {:x?}", owned.effects.get(index), stock.effects.get(index)));
    }
    if stock.changed != owned.changed {
        let index = stock.changed.iter().zip(&owned.changed).position(|(stock, owned)| stock != owned).unwrap_or(stock.changed.len().min(owned.changed.len()));
        return Some(format!("sets {:x?}, not {:x?}", owned.changed.get(index), stock.changed.get(index)));
    }
    (stock.result != owned.result).then(|| format!("answers {:x?}, not {:x?}", owned.result, stock.result))
}

const FITTING: [u32; 3] = [1 << 7, 1 << 12, 1 << 8 | 1 << 5];
fn inputs(random: &mut Random, calm: u64) -> [u32; 3] {
    let mut levels = FITTING;
    match random.below(4 * calm) {
        0 | 1 => { let (port, bit) = random.pick(&[(0, 4), (0, 7), (1, 12), (2, 8), (2, 2), (2, 5)]); levels[port] ^= 1 << bit; }
        2 | 3 => levels[2] = 1 << 2 | 1 << 5,
        4 => { levels[2] = 1 << 2 | 1 << 5; let (port, bit) = random.pick(&[(0, 4), (0, 7), (1, 12), (2, 8), (2, 2), (2, 5)]); levels[port] ^= 1 << bit; }
        5 => levels[1] = 0,
        _ => {}
    }
    let used = [1 << 4 | 1 << 7, 1 << 12, 1 << 2 | 1 << 5 | 1 << 8];
    for (level, used) in levels.iter_mut().zip(used) { *level |= random.next() as u32 & !used; }
    levels
}
fn description(random: &mut Random) -> Vec<u8> {
    let mut page: Vec<u8> = (0..PAGE).map(|_| random.next() as u8).collect();
    if !random.one_in(6) {
        let number = random.pick(&["LX201B", "LX202A", "LX204A", "LX206A", "LX207A", "LX208A", "LX209A", "LX210A", "LX211A", "LX212A", "LX213A", "LX215B", "LX216A", "LX221A", "LX201A", "LY050A"]);
        page[..8].fill(0);
        page[..6].copy_from_slice(number.as_bytes());
    }
    if random.one_in(12) { page[8..16].fill(0xff); if random.one_in(3) { page[8 + random.below(8) as usize] = 0; } }
    else {
        page[8] = random.pick(b"cCXF\xff");
        for (at, letters) in [(9, "L"), (10, "SZP"), (11, "NGS"), (12, "AFW")] { page[at] = if random.one_in(24) { random.next() as u8 } else { random.pick(letters.as_bytes()) }; }
    }
    page[0x62] = random.pick(&[1, 1, 2, 2, 3, 3, 0]);
    page[0x63] = random.pick(&[0, 0, 1, 1, 0x10, 0x12, 0x13, 0x20, 0x21, 0x30, 0x31, 0x32, 0x40, 0x50, 0x51, 0x99, 0x09]);
    page
}

struct Scenario { version: [u8; 2], steps: Vec<(Step, Seen)> }

/// Stock's run through a world its own state shapes. A second stop waits for the first, and a refusable request has a
/// caller: there stock calls a word nobody set.
fn scenario(stock: &mut Guest, seed: u64, length: usize) -> Result<Scenario> {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let version = random.pick(&[[2, 0x50], [2, 0x50], [2, 0x32], [1, 0x10], [3, 0x10], [3, 0x60]]);
    stock.reset(seed, version)?;
    let calm = random.pick(&[3, 12, 60]);
    let mut queue: VecDeque<Message> = VecDeque::new();
    let (mut asked, mut timers): (VecDeque<usize>, BTreeMap<u32, (usize, bool)>) = (VecDeque::new(), BTreeMap::new());
    let (mut removal, mut edges, mut handed): (Option<usize>, Vec<usize>, Vec<(u32, usize)>) = (None, Vec::new(), Vec::new());
    let mut handles = 0;
    let mut steps: Vec<(Step, Seen)> = Vec::new();
    let mut opening = VecDeque::from([Event::Set(vec![(BOOT_POWER, u32::from(random.one_in(3)))]), Event::Enter { entry: CREATE, arguments: [0; 4], data: Vec::new() }]);
    while steps.len() < length {
        let mut world = World { inputs: inputs(&mut random, calm), waiting_interrupts: random.next() as u32, accepted: random.one_in(2), refuses: random.one_in(40), noise: random.next() };
        if steps.len() < 4 { world.refuses = false; }
        let none = Vec::new;
        let state = stock.word(STATE)?;
        let event = if let Some(event) = opening.pop_front() { Some(event) } else {
            match random.below(26) {
                0..=7 => queue.pop_front().map(Event::Message),
                8..=14 => asked.pop_front().map(|number| {
                    let from = handed.iter().find(|(_, given)| *given == number).map_or(0, |(from, _)| *from);
                    let failing = if from == STATUS_QUESTION { calm } else { 5 * calm };
                    let status = if random.one_in(failing) { random.pick(&[1, 4, 4, 9]) } else { 0 };
                    let mut data: Vec<u8> = (0..DATA_BYTES).map(|_| if random.one_in(2) { random.next() as u8 } else { u8::from(random.one_in(3)) }).collect();
                    let mut page = Vec::new();
                    match from {
                        ASK_PAGE | GIVE_PAGE => {
                            data[..2].copy_from_slice(&random.pick(&[0u16, 0, 0xffff, 0xff00, 0x1234]).to_le_bytes());
                            data[4..8].copy_from_slice(&PAGE_SOURCE.to_le_bytes());
                            page = description(&mut random);
                        }
                        VERDICT => for byte in &mut data[..3] { *byte = if random.one_in(2) { random.pick(&[1, 1, 2]) } else { 0 }; },
                        STATUS_QUESTION if status != 0 => for byte in &mut data[..9] { *byte = random.below(2) as u8; },
                        _ => {}
                    }
                    Event::Given { number, arguments: [status, DATA], data, page }
                }),
                15 | 16 => if timers.is_empty() { None } else {
                    let keys: Vec<u32> = timers.keys().copied().collect();
                    let key = random.pick(&keys);
                    let (number, repeats) = timers[&key];
                    if !repeats { timers.remove(&key); }
                    Some(Event::Given { number, arguments: [0; 2], data: none(), page: none() })
                },
                17 | 18 => edges.pop().map(|number| Event::Given { number, arguments: [0; 2], data: none(), page: none() }),
                19 => if random.one_in(if state == 5 { 2 } else { calm }) { removal.map(|number| Event::Given { number, arguments: [0; 2], data: none(), page: none() }) } else { None },
                20 | 21 => {
                    let caller = |random: &mut Random, number: u32| if random.one_in(6) { 0 } else { callback(number) };
                    let (entry, arguments) = match random.below(13) {
                        0 if random.one_in(4) => (LOOK, [random.below(2) as u32, caller(&mut random, 1), 0, 0]),
                        1..=5 if state == 0 || random.one_in(12) => (ATTACH, [caller(&mut random, 2), random.pick(&[0, 0, 1, 2]), u32::from(!random.one_in(4)), u32::from(random.one_in(4))]),
                        6 if random.one_in(calm) && stock.word(STATE + 0x4c)? == 0 && !queue.iter().any(|message| message.request == 0x7302) => (STOP, [callback(3), 0, 0, 0]),
                        7 | 11 if state != 0 => (PAUSE, [callback(STATUS_LESS), 0, 0, 0]),
                        8 => (POLL, [0; 4]),
                        9 => (RESUME, [callback(4), 0, 0, 0]),
                        10 => (SUSPEND, [callback(5), 0, 0, 0]),
                        12 => (TABLES, [0; 4]),
                        _ => (0, [0; 4]),
                    };
                    (entry != 0).then(|| Event::Enter { entry, arguments, data: none() })
                }
                22 => {
                    let place = if random.one_in(3) { random.pick(&[4, 5, 6]) } else { random.below(33) as u32 };
                    let interval = random.below(4) as u32;
                    let order = [interval | interval << 16, random.pick(&[0, 1, 2, 4, 8, 10, 15, 16, 0x11]), 0, if random.one_in(5) { 0 } else { callback(STATUS_LESS + 1 + place) }, 0];
                    let data = order.iter().flat_map(|word: &u32| word.to_le_bytes()).collect();
                    Some(match random.below(8) {
                        0..=4 => Event::Enter { entry: ORDER, arguments: [place, DATA, 0, 0], data },
                        5 => Event::Enter { entry: random.pick(&ANSWERING[..3]), arguments: [DATA, 0, 0, 0], data: vec![0xa5; DATA_BYTES] },
                        6 => Event::Enter { entry: 0x6c4c68, arguments: [DATA, DATA + 1, 0, 0], data: vec![0xa5; DATA_BYTES] },
                        _ => Event::Enter { entry: 0x6c4c44, arguments: [random.below(2) as u32, 0, 0, 0], data: none() },
                    })
                }
                23 => {
                    let (entry, _, _) = random.pick(&ONCE);
                    let data = (0..DATA_BYTES).map(|_| random.below(3) as u8).collect();
                    Some(Event::Enter { entry, arguments: [if random.one_in(5) { 7 } else { 0 }, DATA, 0, 0], data })
                }
                24 => {
                    let index = random.below(3) as usize;
                    Some(Event::Set(match random.below(8) {
                        5 => vec![(PUBLIC + 0x24, 0), (STATE + 0x3cc, 1)],
                        6 => vec![(PUBLIC + 0x24, 0), (PUBLIC + 8, -0xffi32 as u32), (STATE + 0x3f8, 0), (STATE + 0x3f0, stock.word(STATE + 0x3f0)? & 0xffff | random.pick(&[0, 1 << 16, 1 << 24])), (STATE + 0x3f4, 1)],
                        7 => { queue.push_back(Message { request: 0x7304, sender: 0x32, payload: vec![callback(STATUS_LESS + 0x31), 0, 0, 0, 0, 0] }); Vec::new() }
                        0 => vec![(PUBLIC + 0x18, 1), (PUBLIC + 0x1c, random.next() as u32), (PUBLIC + 0x20, random.next() as u32)],
                        1 => vec![(STATE + 0x3c8, callback(STATUS_LESS + 0x30))],
                        2 | 3 => vec![(CAMERA_PAGE + 0x8c + ONCE[index].1, callback(WITH_DATA + index as u32))],
                        _ => vec![(STATE + 0x3f0, stock.word(STATE + 0x3f0)? & 0xffff_0000 | random.below(2) as u32)],
                    }))
                }
                _ => if random.one_in(4) && !handed.is_empty() {
                    // An answer the watch no longer expects.
                    let (from, number) = random.pick(&handed);
                    let late = PLAIN.contains(&from) || WITH_QUESTION.contains(&from);
                    late.then(|| Event::Given { number, arguments: [0, DATA], data: vec![1; DATA_BYTES], page: none() })
                } else { None },
            }
        };
        let Some(event) = event else { continue };
        let step = (event, world);
        let seen = stock.step(&step)?;
        for effect in &seen.effects {
            match effect {
                Effect::Post(message) => if queue.len() < 24 { queue.push_back(message.clone()) },
                Effect::Call { entry: TIMER_START, arguments, given } => { handles += 1; timers.insert(0x9000 + handles, (given[0], arguments[1] != 0)); }
                Effect::Call { entry: TIMER_CANCEL, arguments, .. } => { timers.remove(&arguments[0]); }
                Effect::Call { entry: REGISTER, given, .. } => { handles += 1; removal = given.first().copied(); }
                Effect::Call { entry: RELEASE, .. } => removal = None,
                Effect::Call { entry: EDGE, given, .. } => { edges.clear(); edges.extend(given); }
                Effect::Call { entry: START_TASK, given, .. } => opening.extend(given.first().map(|number| Event::Given { number: *number, arguments: [0; 2], data: Vec::new(), page: Vec::new() })),
                Effect::Call { entry: OPEN, given, .. } => { let number = given[usize::from(random.one_in(12))]; handed.push((OPEN, number)); asked.push_back(number); }
                Effect::Call { entry, given, .. } if !given.is_empty() => { handed.push((*entry, given[0])); asked.push_back(given[0]); }
                _ => {}
            }
        }
        steps.push((step, seen));
    }
    Ok(Scenario { version, steps })
}

fn compare(owned: &mut Guest, seed: u64, scenario: &Scenario) -> Result<Option<(usize, String)>> {
    owned.reset(seed, scenario.version)?;
    for (index, (step, seen)) in scenario.steps.iter().enumerate() {
        match owned.step(step) {
            Err(error) => return Ok(Some((index, error))),
            Ok(owned) => if let Some(what) = difference(seen, &owned) { return Ok(Some((index, what))); }
        }
    }
    Ok(None)
}

const DEADLINE: u32 = 0x40b20fc4;
/// What ours does and stock does not: once a movement has missed its deadline, the lens counts as taken off, gets no supply
/// and is not reported when it is put on again.
fn cut_off(owned: &mut Guest) -> Result<()> {
    let world = World { inputs: FITTING, waiting_interrupts: 0, accepted: false, refuses: false, noise: 1 };
    let message = |request: u16, payload: [u32; 6]| Event::Message(Message { request, sender: 0x32, payload: payload.to_vec() });
    let key = |key: u32| Effect::Call { entry: KEY, arguments: vec![key, 0], given: Vec::new() };
    let keys = |seen: &Seen| seen.effects.iter().filter(|effect| matches!(effect, Effect::Call { entry: KEY, .. })).cloned().collect::<Vec<_>>();
    let attach = message(0x7301, [0, 1, 1, 0, callback(2), 0]);
    let refused = Effect::Callback { number: 2, status: Some(-10i32 as u32), data: Vec::new() };
    let asleep = |guest: &mut Guest| -> Result<()> {
        guest.reset(1, [2, 0x50])?;
        guest.step(&(Event::Set(vec![(BOOT_POWER, 0)]), world))?;
        let created = guest.step(&(Event::Enter { entry: CREATE, arguments: [0; 4], data: Vec::new() }, world))?;
        let task = created.effects.iter().find_map(|effect| match effect { Effect::Call { entry: START_TASK, given, .. } => given.first().copied(), _ => None }).ok_or("no task")?;
        guest.step(&(Event::Given { number: task, arguments: [0; 2], data: Vec::new(), page: Vec::new() }, world))?;
        Ok(())
    };
    let public = |guest: &Guest| words(&*guest.cpu, PUBLIC, 16);

    asleep(owned)?;
    owned.step(&(Event::Set(vec![(STATE, 2), (PUBLIC, 1), (PUBLIC + 4, 1), (PUBLIC + 8, 0), (PUBLIC + 12, 2), (DEADLINE, 0xc000_033e)]), world))?;
    let stopped = owned.step(&(message(0x7302, [callback(3), 0, 0, 0, 0, 0]), world))?;
    if keys(&stopped) != [key(0xb8), key(0x421)] { return Err(format!("stops with {:x?}", keys(&stopped))); }
    if public(owned)? != [0, 0, -0xffi32 as u32, 0] { return Err(format!("leaves {:x?}", public(owned)?)); }
    owned.step(&(message(0x7310, [14, 0, 0, 0, 0, 0]), world))?;
    let asked = owned.step(&(attach.clone(), world))?;
    if asked.effects != [refused.clone()] || owned.word(STATE)? != 1 { return Err(format!("an attach after it: {:x?}", asked.effects)); }
    let present = owned.step(&(message(0x730c, [0; 6]), world))?;
    if !present.effects.is_empty() || owned.word(PUBLIC + 4)? != 0 { return Err(format!("a lens put on after it: {:x?}", present.effects)); }

    asleep(owned)?;
    owned.step(&(Event::Set(vec![(STATE, 0), (PUBLIC + 4, 1), (DEADLINE, 0x4000_0000)]), world))?;
    let asked = owned.step(&(attach, world))?;
    if asked.effects != [key(0xb8), refused] || owned.word(PUBLIC + 4)? != 0 { return Err(format!("an attach with the lens on: {:x?}", asked.effects)); }
    owned.step(&(Event::Set(vec![(DEADLINE, 0)]), world))?;
    Ok(())
}

#[derive(Serialize)]
struct Failure { seed: u64, step: usize, what: String, event: String, before: Vec<String> }
#[derive(Default, Serialize)]
struct Report {
    /// The variables stock's functions read, and those that had one value in all runs.
    read: usize, never_varied: Vec<String>, never_ran: Vec<String>,
    image4: String, watch: String, scenarios: usize, events: usize, effects: usize, callbacks: usize,
    /// Messages handled in each state, and answers by their number.
    handled: BTreeMap<String, usize>, answers: BTreeMap<String, usize>, keys: BTreeMap<String, usize>, questions: BTreeMap<String, usize>, supplies: usize,
    /// Resets of all ports, stock's only.
    port_resets: usize,
    failures: Vec<Failure>, stack: u32, executed: usize, words: usize, unexecuted: Vec<u32>, faults: usize, missed: Vec<Mutation>,
    /// Bits turned in every word that no scenario executes: tables, and code for other sizes.
    turned: usize, turned_missed: Vec<u32>, passed: bool,
}
const SCENARIOS: u64 = 900;
const EVENTS: usize = 800;

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, watch, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let watch = read(&PathBuf::from(watch))?;
    let owned_sections = sections(&watch, &WATCH)?;
    let mut report = Report { image4: sha256(&stock), watch: sha256(&watch), scenarios: SCENARIOS as usize, ..Report::default() };
    let coverage = Coverage::default();
    let runs = on_threads(SCENARIOS as usize, |index| -> Result<_> {
        let seed = index as u64 + 1;
        let mut guest = Guest::open(&stock, None, None)?;
        let _watched = coverage.watch(&*guest.cpu, &WATCH)?;
        let scenario = scenario(&mut guest, seed, EVENTS).map_err(|error| format!("stock, seed {seed}: {error}"))?;
        let mut owned = Guest::open(&stock, Some(&owned_sections), None)?;
        owned.state.get_mut().traced = true;
        let found = compare(&mut owned, seed, &scenario)?;
        let state = owned.state.get_mut();
        Ok((scenario, found, std::mem::take(&mut state.executed), state.deepest, guest.state.get_mut().port_resets))
    }).into_iter().collect::<Result<Vec<_>>>()?;
    let mut executed: BTreeSet<u32> = BTreeSet::new();
    for (index, (scenario, found, ran, stack, resets)) in runs.iter().enumerate() {
        report.events += scenario.steps.len();
        report.port_resets += resets;
        let mut state = 0;
        for ((event, _), seen) in &scenario.steps {
            if let Event::Message(message) = event {
                *report.handled.entry(format!("{:x} in {state}", message.request)).or_default() += 1;
                if message.request == 0x730b { *report.answers.entry(format!("{:x} in {state}", message.payload[0])).or_default() += 1; }
            }
            state = seen.changed.iter().find(|(address, _)| *address == STATE).map_or(state, |(_, now)| *now);
            report.effects += seen.effects.len();
            for effect in &seen.effects {
                match effect {
                    Effect::Callback { .. } => report.callbacks += 1,
                    Effect::Call { entry: KEY, arguments, .. } => *report.keys.entry(format!("{:x}", arguments[0])).or_default() += 1,
                    Effect::Call { entry, given, .. } if !given.is_empty() => *report.questions.entry(format!("{entry:x}")).or_default() += 1,
                    Effect::Store(0xfff89080, 0x4000_4000) => report.supplies += 1,
                    _ => {}
                }
            }
        }
        executed.extend(ran);
        report.stack = report.stack.max(*stack);
        if let Some((step, what)) = found {
            let before = scenario.steps[step.saturating_sub(3)..*step].iter().map(|(step, seen)| format!("{:x?} -> {:x?}", step.0, seen.effects)).collect();
            report.failures.push(Failure { seed: index as u64 + 1, step: *step, what: what.clone(), event: format!("{:x?} {:x?}", scenario.steps[*step].0, scenario.steps[*step].1.effects), before });
        }
    }
    let code: Vec<(u32, u32)> = owned_sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    (report.executed, report.words) = (executed.len(), code.len());
    report.unexecuted = code.iter().map(|(address, _)| *address).filter(|address| !executed.contains(address)).collect();
    (report.read, report.never_varied) = coverage.never_varied();
    report.never_ran = coverage.never_ran(&WATCH);
    if let Err(what) = cut_off(&mut Guest::open(&stock, Some(&owned_sections), None)?) { report.failures.push(Failure { seed: 0, step: 0, what, event: String::new(), before: Vec::new() }); }
    report.passed = report.failures.is_empty();
    if report.passed && std::env::var_os("WITHOUT_FAULTS").is_none() {
        let turned: Vec<Mutation> = code.iter().filter(|(address, _)| !executed.contains(address)).map(|(address, word)| Mutation { address: *address, word: word ^ 0x0101_0101 }).collect();
        let faults: Vec<Mutation> = code.into_iter().filter(|(address, _)| executed.contains(address)).filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        let unnoticed = |faults: &[Mutation]| on_threads(faults.len(), |index| -> Result<Option<Mutation>> {
            let mut guest = Guest::open(&stock, Some(&owned_sections), Some(faults[index]))?;
            if cut_off(&mut guest).is_err() { return Ok(None); }
            for (seed, (scenario, ..)) in runs.iter().enumerate() { if compare(&mut guest, seed as u64 + 1, scenario)?.is_some() { return Ok(None); } }
            Ok(Some(faults[index]))
        }).into_iter().collect::<Result<Vec<_>>>().map(|missed| missed.into_iter().flatten().collect::<Vec<_>>());
        report.missed = unnoticed(&faults)?;
        report.turned = turned.len();
        report.turned_missed = unnoticed(&turned)?.iter().map(|mutation| mutation.address).collect();
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("lens-watch-replay: {error}"); ExitCode::from(2) }
    }
}
