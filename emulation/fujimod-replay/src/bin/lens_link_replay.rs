//! Runs the lens link's task and interrupts beside stock's: messages, callbacks, port, timer and pin calls, every sent
//! byte and the link's memory after each event. The lens is a model that also answers wrongly. A RAM capture of a camera
//! with a lens adds the words that lens exchanged. A second suite compares the port's DMA exchange by its registers.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{Coverage, UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-link-replay IMAGE4 LINK_ELF EXCHANGE_ELF CAPTURE|- OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const LINK: [(u32, u32); 3] = [(0x6b7e38, 0x6b92cc), (0x6b93a4, 0x6b9f30), (0x6bda74, 0x6bf944)];
const EXCHANGE: [(u32, u32); 1] = [(0x64c61c, 0x64d1f0)];
const TASK: u32 = 0x6b9c68;
const HOLD: u32 = 0x6b8194;
const WAIT: u32 = 0x6b8284;
const WATCH: u32 = 0x6b83b4;
const USE_TABLES: u32 = 0x6b94a0;

const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const END: u32 = 0x60000000;
const CALLBACKS: u32 = 0x60008000;
const STACK: u32 = 0x60020000;
const PAGE_SOURCE: u32 = 0x60024000;
const RETURN: u32 = 0xe12fff1e;
/// `bne` to the instruction before it.
const LOOP_BACK: u32 = 0x1afffffd;
const MOST_INSTRUCTIONS: usize = 200_000;

const SENT: u32 = 0x4096_d000;
const RECEIVED: u32 = 0x4096_d820;
const BUFFER: usize = 0x820;
const PAYLOAD: u32 = 0x91a554;

/// What must be equal after each event, with the bits stock leaves to chance or fills with its own functions' addresses.
const MEMORY: [(u32, usize); 9] = [(0x91a548, 0x174), (0x9737b8, 0x10c), (0x973760, 0x10), (0x957a1c, 0x84), (0x95d3c0, 0xa0), (0x955dd0, 0x10), (0x95b254, 0xac),
    (0x96c804, 0x204), (0x919a34, 0x108)];
const UNSPECIFIED: [(u32, u32); 6] = [(0x91a5a4, 0), (0x95d410, 0), (0x95d414, 0xffff), (0x95d41c, 0xffff), (0x95d424, 0), (0x95d434, 0)];
const LINK_STATE: u32 = 0x973760;
const DRIVER_STATE: u32 = 0x955dd0;
const COMMAND_SENT: u32 = 0x95d404;
const COMMAND_BEFORE: u32 = 0x95d408;
const NEXT_SEQUENCE: u32 = 0x95d44c;
const EXPECTED_SEQUENCE: u32 = 0x95d450;
const RING_COUNT: u32 = 0x9738c0;
const BUSY_REPLIES: u32 = 0x95d458;
const COMMANDS_WAITING: u32 = 0x95b2fc;
const MOST_WAITING: u32 = 18;

const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
const MASK: u32 = 0x42574;
const UNMASK: u32 = 0x4257c;
const CURRENT_TASK: u32 = 0x723cb8;
const SEND: u32 = 0x72503c;
const RECEIVE: u32 = 0x725318;
const SETTING: u32 = 0x69f8fc;
const VERSION: u32 = 0x6c65dc;
const LEVEL: u32 = 0x64982c;
const REGISTER: u32 = 0x64e918;
const RELEASE: u32 = 0x64eb20;
const PORT_OPEN: u32 = 0x64a65c;
const PORT_CLOSE: u32 = 0x64bd1c;
const PORT_START: u32 = 0x64bf40;
const PORT_STOP: u32 = 0x64c1cc;
const PORT_EXCHANGE: u32 = 0x64c61c;
const TIMER_OPEN: u32 = 0x64fbc4;
const TIMER_CLOSE: u32 = 0x64fcc0;
const TIMER_START: u32 = 0x64fd68;
const TIMER_STOP: u32 = 0x652b90;
const DMA_OPEN_CLOSE: u32 = 0x665424;
const DMA_PROGRAM: u32 = 0x665ac4;
const DMA_START: u32 = 0x665540;
const DMA_FINISH: u32 = 0x665760;
const DMA_STOP: u32 = 0x665880;
/// Stock's messages to its log. Ours writes none.
const LOGS: [u32; 3] = [0x6b92cc, 0x6bde9c, 0x6be7c8];
const SERVICES: [u32; 26] = [ENTER, LEAVE, MASK, UNMASK, CURRENT_TASK, SEND, RECEIVE, SETTING, VERSION, LEVEL, REGISTER, RELEASE, PORT_OPEN, PORT_CLOSE, PORT_START, PORT_STOP, PORT_EXCHANGE,
    TIMER_OPEN, TIMER_CLOSE, TIMER_START, TIMER_STOP, DMA_OPEN_CLOSE, DMA_PROGRAM, DMA_START, DMA_FINISH, DMA_STOP];
const TOKEN: u32 = 0x53;
const PORT: u32 = 0x7001;
const TIMER: u32 = 0x7002;
const PORTS: u32 = 0xfff84000;
const PINS: u32 = 0xfff89000;
const PIN_INPUT: u32 = 0x14;

/// Callbacks by number: the requests from `0x7200` on, and these.
const PAGE_WRITTEN: u32 = 0x60;
const PAGE_READ: u32 = 0x61;
const LIFECYCLE: u32 = 0x62;
const OBSERVER: u32 = 0x63;
const EDGE: u32 = 0x64;
const CALLBACK_COUNT: u32 = 0x68;
fn callback(number: u32) -> u32 { CALLBACKS + 4 * number }

/// The bytes stock fills of what it hands a callback, as a mask.
fn handed(number: u32) -> u32 {
    match number {
        0x09 | 0x12 | 0x10 => 0b111,
        0x0c => 0x3fff,
        0x0d | 0x13 | 0x14 | 0x16 | 0x39 | 0x3b..=0x3e | 0x56 | 0x11 | PAGE_WRITTEN => 0b11,
        0x0e | 0x0f => 0b1101,
        0x15 | 0x38 => 0xffff,
        0x17 | OBSERVER => 0x1ff,
        0x2e => 0b1111,
        0x3a => 0b111,
        PAGE_READ => 0b1111_0011,
        _ => 0,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Message { request: u16, sender: u8, payload: Vec<u32> }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect {
    Call { entry: u32, arguments: [u32; 3] },
    Sent(Vec<u8>),
    Timer { request: [u32; 6] },
    Post(Message),
    Callback { number: u32, status: Option<u32>, data: Vec<u8> },
    Load(u32, u32),
    Store(u32, u32),
    Mask(bool),
    Transfer(Vec<u32>),
}

/// One event of the link's world.
#[derive(Clone, Debug, Serialize)]
enum Step {
    /// A message the link's task gets, and what a page's callback answers.
    Message(Message, u32),
    Received(Vec<u8>),
    Waited,
    Edge { source: u32, high: bool },
    Enter { entry: u32, arguments: [u32; 2] },
    /// What an open has to set is noise.
    Stale(u64),
}
const SET_BY_OPEN: [(u32, usize); 5] = [(0x91a584, 0x60), (0x91a5fc, 0x2c), (0x91a668, 0x54), (0x9737b8, 0x10c), (0x95d3c0, 0xa0)];

#[derive(Clone, Default)]
struct Settings { seed: u64, bank: BTreeMap<u32, u8> }
impl Settings {
    fn read(&self, key: u32) -> u8 {
        if key == 0x4051 { return 0; }
        if let Some(value) = self.bank.get(&key) { return *value; }
        let value = Random(self.seed ^ u64::from(key).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1).next();
        match (key, value % 8) {
            (0x4000..0x4040 | 0x3e00bf..0x3e00ff, 0..=5) => 0xff,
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

struct State {
    settings: Settings,
    version: u16,
    message: Option<Message>,
    answer: u32,
    pin_high: bool,
    noise: u64,
    task: u32,
    locked: u32,
    masked: bool,
    effects: Vec<Effect>,
    exchanged: u32,
    waited: u32,
    edges: BTreeMap<u32, u32>,
    finished: bool,
    logs: usize,
    /// Instructions of the units, with a round of a pause's two-instruction loop as one, and their count before each store.
    paced: usize,
    stores: Vec<usize>,
    traced: bool,
    executed: BTreeSet<u32>,
    lowest: u32,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State>, base: u32 }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _contexts: Vec<Box<Context>>, _ram: Backing }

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
    if address == PINS + PIN_INPUT { return if state.pin_high { 0x80 } else { 0 }; }
    let mut noise = Random(state.noise);
    let value = noise.next() as u32;
    state.noise = noise.0;
    state.effects.push(Effect::Load(address, value));
    u64::from(value)
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (cpu, state, base) = unsafe { parts(data) };
    let address = base + offset as u32;
    if size != 4 { fail(cpu, state, format!("stores {size} bytes at {address:#x}")); }
    state.effects.push(Effect::Store(address, value as u32));
    state.stores.push(state.paced);
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state, _) = unsafe { parts(data) };
    if words(cpu, address as u32, 4).is_ok_and(|word| word[0] != LOOP_BACK) { state.paced += 1; }
    if !state.traced { return; }
    state.executed.insert(address as u32);
    if let Ok(stack) = get(cpu, arm::CORE[13]) { state.lowest = state.lowest.min(stack); }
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

fn serve(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let answer = |value: u32| set(cpu, arm::CORE[0], value);
    if (CALLBACKS..CALLBACKS + 4 * CALLBACK_COUNT).contains(&pc) {
        let number = (pc - CALLBACKS) / 4;
        let mask = handed(number);
        let data = if mask == 0 { Vec::new() } else {
            bytes(cpu, argument(1)?, 32 - mask.leading_zeros() as usize)?.into_iter().enumerate().map(|(index, byte)| if mask >> index & 1 != 0 { byte } else { 0 }).collect()
        };
        let status = if number == LIFECYCLE || number >= EDGE { None } else { Some(argument(0)?) };
        state.effects.push(Effect::Callback { number, status, data });
        return answer(state.answer);
    }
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
        CURRENT_TASK => return answer(state.task),
        SETTING => return answer(u32::from(state.settings.read(argument(0)?))),
        VERSION => { cpu.write_memory(u64::from(argument(0)?), &state.version.to_le_bytes())?; return answer(1); }
        RECEIVE => {
            let Some(message) = state.message.take() else { state.finished = true; return cpu.stop(); };
            if (argument(0)?, argument(2)?) != (0x62, u32::MAX) || words(cpu, argument(1)? + 8, 4)? != [PAYLOAD] { return Err("receives otherwise".into()); }
            put(cpu, argument(1)?, &[u32::from(message.request) | u32::from(message.sender) << 16 | 0x62 << 24, 4 * message.payload.len() as u32])?;
            put(cpu, PAYLOAD, &message.payload)?;
            return answer(0);
        }
        SEND => {
            let header = words(cpu, argument(1)?, 12)?;
            if argument(0)? != 0x62 || header[0] >> 24 != 0x62 || header[1] != 8 { return Err(format!("posts {header:x?}")); }
            let request = header[0] as u16;
            let mut payload = words(cpu, header[2], 8)?;
            if matches!(request, 0x7253 | 0x7255) { payload[0] &= 0xffff; }
            state.effects.push(Effect::Post(Message { request, sender: (header[0] >> 16) as u8, payload }));
            return answer(0);
        }
        PORT_EXCHANGE => {
            if [argument(0)?, argument(1)?, argument(2)?] != [PORT, SENT, RECEIVED] { return Err("exchanges elsewhere".into()); }
            let count = argument(3)?;
            if count as usize > BUFFER { return Err(format!("exchanges {count} bytes")); }
            state.effects.push(Effect::Sent(bytes(cpu, SENT, count as usize)?));
            state.exchanged = words(cpu, get(cpu, arm::CORE[13])?, 4)?[0];
            return answer(0);
        }
        TIMER_START => {
            let request = words(cpu, argument(1)?, 28)?;
            if argument(0)? != TIMER { return Err("starts another timer".into()); }
            state.waited = request[6];
            state.effects.push(Effect::Timer { request: request[..6].try_into().unwrap() });
            return answer(0);
        }
        REGISTER => {
            let source = argument(0)?;
            state.edges.insert(source, argument(1)?);
            put(cpu, argument(2)?, &[0x500 + source])?;
            state.effects.push(Effect::Call { entry: pc, arguments: [source, argument(2)?, 0] });
            return answer(0);
        }
        DMA_PROGRAM => { let mut transfer = words(cpu, argument(1)?, 44)?; transfer.insert(0, argument(0)?); state.effects.push(Effect::Transfer(transfer)); return answer(0); }
        DMA_START => {
            let completion = words(cpu, argument(1)?, 8)?;
            if completion[1] != 0 { state.exchanged = completion[1]; }
            state.effects.push(Effect::Call { entry: pc, arguments: [argument(0)?, if completion[1] != 0 { completion[0] } else { 0 }, u32::from(completion[1] != 0)] });
            return answer(0);
        }
        _ if LOGS.contains(&pc) => { state.logs += 1; return Ok(()); }
        _ => {}
    }
    let (count, result) = match pc {
        PORT_OPEN => { put(cpu, argument(2)?, &[PORT])?; (2, 0) }
        TIMER_OPEN => { put(cpu, argument(1)?, &[TIMER])?; (1, 0) }
        LEVEL => (3, 0),
        PORT_START => (2, 0),
        PORT_CLOSE | PORT_STOP | TIMER_CLOSE | TIMER_STOP | RELEASE | DMA_OPEN_CLOSE | DMA_FINISH | DMA_STOP => (1, 0),
        _ => return Err(format!("calls {pc:#x}")),
    };
    let mut arguments = [0; 3];
    for (index, value) in arguments.iter_mut().enumerate().take(count) { *value = argument(index)?; }
    state.effects.push(Effect::Call { entry: pc, arguments });
    answer(result)
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Sections = [(u32, Vec<u8>)];
#[derive(Clone, Copy)]
struct Unit<'a> { extents: &'a [(u32, u32)], link: Option<&'a Sections>, mutation: Option<Mutation>, stubs: &'a [u32], paced: bool }

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen { effects: Vec<Effect>, memory: Vec<u32>, result: u32, stores: Vec<usize> }

impl Guest {
    fn open(stock: &[u8], unit: Unit<'_>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { settings: Settings::default(), version: 0, message: None, answer: 0, pin_high: false, noise: 1, task: 0, locked: 0, masked: false,
            effects: Vec::new(), exchanged: 0, waited: 0, edges: BTreeMap::new(), finished: false, logs: 0, paced: 0, stores: Vec::new(), traced: false, executed: BTreeSet::new(), lowest: STACK, failure: None }));
        let mut contexts: Vec<Box<Context>> = [0, PORTS, PINS].into_iter().map(|base| Box::new(Context { cpu: &raw const *cpu, state: &raw const *state, base })).collect();
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        if let Some(sections) = unit.link {
            for (start, end) in unit.extents { put(&*cpu, *start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        for context in &mut contexts {
            let data = (&raw mut **context).cast();
            if context.base != 0 { unsafe { cpu.map_mmio(u64::from(context.base), 0x1000, Mmio { read: load, write: store, data })? }; continue; }
            for at in unit.stubs.iter().copied().chain([END]) {
                put(&*cpu, at, &[RETURN])?;
                unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
            }
            put(&*cpu, CALLBACKS, &[RETURN; CALLBACK_COUNT as usize])?;
            let range = HookRange::Inclusive { begin: u64::from(CALLBACKS), end: u64::from(CALLBACKS + 4 * CALLBACK_COUNT - 1) };
            unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range })? };
            if unit.paced || unit.link.is_some() && unit.mutation.is_none() {
                for (start, end) in unit.extents { unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(*start), end: u64::from(end - 1) } })? }; }
            }
        }
        if let Some(Mutation { address, word }) = unit.mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _contexts: contexts, _ram: ram })
    }

    fn reset(&mut self, settings: &Settings, version: u16) -> Result<()> {
        for (address, bytes) in MEMORY { put(&*self.cpu, address, &vec![0; bytes / 4])?; }
        put(&*self.cpu, LINK_STATE, &[1])?;
        put(&*self.cpu, SENT, &vec![0; 2 * BUFFER / 4])?;
        let state = self.state.get_mut();
        (state.settings, state.version, state.edges) = (settings.clone(), version, BTreeMap::new());
        (state.exchanged, state.waited) = (0, 0);
        Ok(())
    }

    fn word(&self, address: u32) -> Result<u32> { Ok(words(&*self.cpu, address, 4)?[0]) }

    fn run(&mut self, entry: u32, arguments: &[u32]) -> Result<u32> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        state.effects.clear();
        state.stores.clear();
        (state.finished, state.locked, state.masked) = (false, 0, false);
        set(cpu, arm::CPSR, 0x13)?;
        for (index, value) in arguments.iter().enumerate().take(4) { set(cpu, arm::CORE[index], *value)?; }
        if arguments.len() > 4 { put(cpu, STACK, &arguments[4..])?; }
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(MOST_INSTRUCTIONS) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if !state.finished { return Err(format!("stops at {:#x}", get(cpu, arm::PC)?)); }
        if state.locked != 0 || state.masked { return Err("ends inside a critical section".into()); }
        get(cpu, arm::CORE[0])
    }

    fn step(&mut self, step: &Step) -> Result<Seen> {
        let state = self.state.get_mut();
        (state.message, state.answer, state.task) = (None, 0, 0);
        let (entry, arguments) = match step {
            Step::Message(message, answer) => {
                (state.message, state.answer, state.task) = (Some(message.clone()), *answer, 0x62);
                (TASK, [0; 2])
            }
            Step::Received(bytes) => {
                self.cpu.write_memory(u64::from(RECEIVED), bytes)?;
                (self.state.get_mut().exchanged, [0; 2])
            }
            Step::Waited => (state.waited, [0; 2]),
            Step::Edge { source, high } => {
                state.pin_high = *high;
                (*state.edges.get(source).ok_or("no handler for the edge")?, [0; 2])
            }
            Step::Enter { entry, arguments } => { state.task = 0x63; (*entry, *arguments) }
            Step::Stale(seed) => {
                let mut random = Random(seed | 1);
                for (address, bytes) in SET_BY_OPEN { put(&*self.cpu, address, &(0..bytes / 4).map(|_| random.next() as u32).collect::<Vec<_>>())?; }
                state.effects.clear();
                (END, [0; 2])
            }
        };
        if entry == 0 { return Err(format!("nothing waits for {step:?}")); }
        if entry != END { self.run(entry, &arguments)?; }
        let mut memory = Vec::new();
        for (address, bytes) in MEMORY {
            for (index, word) in words(&*self.cpu, address, bytes)?.into_iter().enumerate() {
                let at = address + 4 * index as u32;
                memory.push(word & UNSPECIFIED.iter().find(|(address, _)| *address == at).map_or(u32::MAX, |(_, mask)| *mask));
            }
        }
        Ok(Seen { effects: self.state.get_mut().effects.clone(), memory, result: 0, stores: Vec::new() })
    }
}

fn difference(stock: &Seen, owned: &Seen) -> Option<String> {
    if stock.effects != owned.effects {
        let index = stock.effects.iter().zip(&owned.effects).position(|(stock, owned)| stock != owned).unwrap_or(stock.effects.len().min(owned.effects.len()));
        return Some(format!("effect {index}: {:x?}, not {:x?}", owned.effects.get(index), stock.effects.get(index)));
    }
    if stock.memory != owned.memory {
        let index = stock.memory.iter().zip(&owned.memory).position(|(stock, owned)| stock != owned)?;
        let mut left = index;
        let address = MEMORY.iter().find_map(|(address, bytes)| if left < bytes / 4 { Some(address + 4 * left as u32) } else { left -= bytes / 4; None })?;
        return Some(format!("{address:#x} holds {:#x}, not {:#x}", owned.memory[index], stock.memory[index]));
    }
    (stock.result != owned.result).then(|| format!("answers {:#x}, not {:#x}", owned.result, stock.result))
}

fn checksum(word: u32) -> u32 {
    let sum = [27, 22, 17, 12, 7].iter().fold(word >> 6 & 1, |sum, shift| sum + (word >> shift & 31));
    word & !0x3f | (sum & 31) << 1
}
const RESET: u32 = 0xa55a3cc3;
const RESET_ANSWER: u32 = 0xc33ca55a;

struct Scenario { settings: Settings, version: u16, steps: Vec<(Step, Seen)>, unasked: usize,
    /// Commands for which the queue to the lens has no room. Stock loses some of them, ours refuses them whole.
    refused: Option<Message> }

/// A lens that answers as the protocol asks, or in one of the ways the link has to survive.
fn answer(random: &mut Random, guest: &Guest, sent: &[u8], wrong: u64) -> Result<Vec<u8>> {
    if sent.len() != 4 {
        let mut page: Vec<u8> = sent.iter().map(|_| random.next() as u8).collect();
        let header = random.pick(&[0xffffu16, 0xff00, 0x1234]).to_be_bytes();
        page[..2].copy_from_slice(&header);
        let last = page.len() - 1;
        let sum = page[..last].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        page[last] = if random.one_in(6) { random.next() as u8 } else if random.one_in(2) { sum } else { 0x5a };
        return Ok(page);
    }
    let word = u32::from_be_bytes(sent.try_into().unwrap());
    let number = |word: u32| word & 0x7fc0;
    let good = if word == RESET { RESET_ANSWER } else if word & 0x8000 != 0 {
        0x08008000 | guest.word(EXPECTED_SEQUENCE)? << 24 | number(guest.word(COMMAND_SENT)?)
    } else {
        let before = number(guest.word(COMMAND_BEFORE)?);
        if before == 0 && !random.one_in(4) { 0 } else { before | (random.next() as u32) << 16 }
    };
    // A busy lens stays busy for a while.
    if word & 0x8000 != 0 && guest.word(BUSY_REPLIES)? != 0 && !random.one_in(4) { return Ok(checksum(good | 0x0010_0000).to_be_bytes().to_vec()); }
    if !random.one_in(wrong) { return Ok(checksum(good).to_be_bytes().to_vec()); }
    let word = match random.below(13) {
        0 => RESET,
        1 => RESET_ANSWER,
        2 => checksum(good) ^ 1 << random.below(32),
        3 => random.next() as u32,
        4 => checksum(good | 0x0010_0000),
        5 => checksum(good | 0x0001_0000 << random.below(4)),
        6 => checksum(good & !0x7fc0 | 0x3c0),
        7 => checksum(good & !0x7fc0 | (random.next() as u32 & 0x1ff) << 6),
        8 => checksum(good ^ 0x8000),
        9 => checksum(good ^ (random.next() as u32 & 7) << 24),
        10 => checksum(good ^ 0x1000_0000),
        11 => checksum(good & !0xffc0 | 0x3c0),
        _ => checksum(good) | 1,
    };
    Ok(word.to_be_bytes().to_vec())
}

const TIMED: [u32; 12] = [0x12, 0x13, 0x14, 0x15, 0x16, 0xc0, 0xc9, 0x111, 0x113, 0x114, 0x115, 0x125];
const REFRESHED: [u32; 7] = [0x40, 0x56, 0x58, 0x62, 0x80, 0xa8, 0xa9];

fn commands(random: &mut Random, room: u32) -> Option<Message> {
    let request = match random.below(6) { 0 => 0x722b, 1 => 0x722d, 2 => 0x7217, _ => 0x7202 + random.below(0x5b) as u16 };
    if (0x7251..=0x7255).contains(&request) { return None; }
    let count = (if random.one_in(12) { random.below(11) } else { random.below(4) }) as u32;
    if count + 1 > room { return None; }
    let mut payload = vec![0u32; 12];
    payload[0] = if random.one_in(5) { 0 } else { callback(u32::from(request) - 0x7200) };
    for word in &mut payload[1..1 + count as usize] {
        let number = match random.below(4) { 0 => random.pick(&TIMED), 1 => random.pick(&REFRESHED), _ => random.next() as u32 & 0x1ff };
        *word = number << 6 | (random.next() as u32 & random.pick(&[0x3, 0xf, 0xffff])) << 16 | if random.one_in(8) { random.next() as u32 & 0x3f } else { 0 };
    }
    payload[11] = count | (random.next() as u32) << 8;
    Some(Message { request, sender: 0x32, payload })
}

fn page(random: &mut Random) -> Message {
    let (first, exponent, checked) = (random.next() as u32, random.below(10) as u32, u32::from(!random.one_in(3)));
    if random.one_in(2) {
        Message { request: 0x7252, sender: 0x63, payload: vec![first, PAGE_SOURCE + random.below(4) as u32, exponent, checked, if random.one_in(5) { 0 } else { callback(PAGE_WRITTEN) }] }
    } else {
        Message { request: 0x7254, sender: 0x63, payload: vec![first, exponent, checked, u32::from(random.one_in(2)), if random.one_in(5) { 0 } else { callback(PAGE_READ) }] }
    }
}

/// Stock's run through a world its own state shapes. A page is asked for only where stock does not write it over a word
/// on its way, commands only while they fit, and a reply nobody waits for is taken away: stock answers it from a record
/// it never read.
fn scenario(stock: &mut Guest, seed: u64, length: usize) -> Result<Scenario> {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let settings = Settings { seed, bank: BTreeMap::new() };
    let version = random.pick(&[100, 101, 110, 199, 200, 230]);
    let wrong = random.pick(&[4, 12, 40, 1 << 40]);
    stock.reset(&settings, version)?;
    put(&*stock.cpu, PAGE_SOURCE, &page_source(seed))?;
    let mut queue: VecDeque<Message> = VecDeque::new();
    let (mut sent, mut timed, mut page_due) = (None, false, false);
    let (mut unasked, mut refused) = (0, None);
    let mut steps = Vec::new();
    let open = || Message { request: 0x7200, sender: 0x63, payload: vec![callback(LIFECYCLE), callback(OBSERVER)] };
    while steps.len() < length {
        let driver = stock.word(DRIVER_STATE)?;
        let is_open = stock.word(LINK_STATE)? == 2;
        if stock.word(RING_COUNT)? == 0 && queue.front().is_some_and(|message| message.request == 0x7251) {
            queue.pop_front();
            unasked += 1;
        }
        let step = match random.below(20) {
            0..=6 => queue.pop_front().map(|message| Step::Message(message, random.pick(&[1, 1, 1, 1, 1, 0, 0, 2, 3]))),
            7..=10 => sent.take().map(|sent: Vec<u8>| Ok::<_, String>(Step::Received(answer(&mut random, stock, &sent, wrong)?))).transpose()?,
            11..=14 => std::mem::take(&mut timed).then_some(Step::Waited),
            15 | 16 => {
                let waiting: u32 = queue.iter().map(|message| if (0x7202..=0x725c).contains(&message.request) { message.payload.last().map_or(0, |count| (count & 0xff) + 1) } else { 0 }).sum();
                if let Some(message) = commands(&mut random, 16u32.saturating_sub(stock.word(RING_COUNT)? + waiting)) { queue.push_back(message); }
                None
            }
            17 => {
                let quiet = matches!(driver, 2 | 6 | 16) || !is_open;
                if quiet && !page_due && queue.is_empty() {
                    page_due = is_open;
                    Some(Step::Message(page(&mut random), 1))
                } else { None }
            }
            18 => match random.below(24) {
                0 => { queue.push_back(Message { request: 0x7201, sender: 0x63, payload: vec![if random.one_in(3) { 0 } else { callback(LIFECYCLE) }, 0] }); None }
                1..=12 if !is_open && queue.is_empty() => { queue.push_back(open()); Some(Step::Stale(random.next())) }
                13 => Some(Step::Message(Message { request: random.pick(&[0x7100, 0x725d, 0x71ff]), sender: 1, payload: vec![0; 2] }, 0)),
                14..=18 => Some(Step::Enter { entry: USE_TABLES, arguments: [0; 2] }),
                _ => None,
            },
            _ => {
                let edge = [random.below(3) as u32, if random.one_in(5) { 0 } else { callback(EDGE + random.below(3) as u32) }];
                match random.below(6) {
                    0 => Some(Step::Enter { entry: HOLD, arguments: [random.below(2) as u32, 0] }),
                    1 => Some(Step::Enter { entry: WAIT, arguments: edge }),
                    2 => Some(Step::Enter { entry: WATCH, arguments: edge }),
                    _ => {
                        let sources: Vec<u32> = unsafe { &*stock.state.get() }.edges.keys().copied().collect();
                        (!sources.is_empty()).then(|| Step::Edge { source: random.pick(&sources), high: random.one_in(2) })
                    }
                }
            }
        };
        let Some(step) = step else { continue };
        if let Step::Message(message @ Message { request: 0x7202..=0x7250 | 0x7256..=0x725c, payload, .. }, _) = &step
            && is_open && stock.word(COMMANDS_WAITING)? + (payload[11] & 0xff) + 1 > MOST_WAITING { refused = Some(message.clone()); break; }
        let seen = stock.step(&step)?;
        for effect in &seen.effects {
            match effect {
                Effect::Post(message) => queue.push_back(message.clone()),
                Effect::Sent(bytes) => sent = Some(bytes.clone()),
                Effect::Timer { .. } => timed = true,
                Effect::Call { entry: TIMER_STOP | TIMER_CLOSE, .. } => timed = false,
                Effect::Call { entry: PORT_STOP | PORT_CLOSE, .. } => sent = None,
                Effect::Callback { number: PAGE_WRITTEN | PAGE_READ, .. } => page_due = false,
                _ => {}
            }
        }
        if matches!(step, Step::Message(Message { request: 0x7253 | 0x7255, .. }, _)) || stock.word(LINK_STATE)? != 2 { page_due = false; }
        steps.push((step, seen));
    }
    Ok(Scenario { settings, version, steps, unasked, refused })
}

fn page_source(seed: u64) -> Vec<u32> {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 3);
    (0..0x204).map(|_| random.next() as u32).collect()
}

fn compare(owned: &mut Guest, seed: u64, scenario: &Scenario) -> Result<Option<(usize, String)>> {
    owned.reset(&scenario.settings, scenario.version)?;
    put(&*owned.cpu, PAGE_SOURCE, &page_source(seed))?;
    for (index, (step, seen)) in scenario.steps.iter().enumerate() {
        match owned.step(step) {
            Err(error) => return Ok(Some((index, error))),
            Ok(owned) => if let Some(what) = difference(seen, &owned) { return Ok(Some((index, what))); }
        }
    }
    if let Some(message) = &scenario.refused {
        let waiting = owned.word(COMMANDS_WAITING)?;
        let seen = owned.step(&Step::Message(message.clone(), 1))?;
        let told = seen.effects.iter().all(|effect| matches!(effect, Effect::Callback { number, status: Some(1), .. } if *number == u32::from(message.request) - 0x7200));
        let asks = message.payload[0] != 0 && message.payload[11] & 0xff != 0;
        if !told || seen.effects.len() != usize::from(asks) || owned.word(COMMANDS_WAITING)? != waiting { return Ok(Some((scenario.steps.len(), format!("commands without room: {:x?}", seen.effects)))); }
    }
    Ok(None)
}

/// The port's exchange with registers of noise.
fn exchanges(guest: &mut Guest, seeds: std::ops::Range<u64>) -> Result<Vec<Seen>> {
    const TABLE: u32 = 0x409c2644;
    let mut all = Vec::new();
    for seed in seeds {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut table: Vec<u32> = (0..0x70).map(|_| random.next() as u32).collect();
        for port in 0..4 {
            table[port] = random.below(3) as u32;
            table[4 + port] = if port == 2 && !random.one_in(6) { 13 } else { random.pick(&[0, 1, 3, 9, 10, 11, 12]) };
            table[8 + port] = 0x7001 + port as u32;
        }
        put(&*guest.cpu, TABLE, &table)?;
        guest.state.get_mut().noise = seed << 8 | 1;
        let handle = if random.one_in(8) { random.pick(&[0, 0x7001, 0x7002, 0x7004, 0x1234]) } else { 0x7003 };
        let arguments = [handle, random.next() as u32, random.next() as u32, random.below(0x820) as u32, if random.one_in(8) { 0 } else { callback(LIFECYCLE) }];
        let result = guest.run(PORT_EXCHANGE, &arguments)?;
        let started = result == 0;
        all.push(Seen { effects: guest.state.get_mut().effects.clone(), memory: words(&*guest.cpu, TABLE, 0x1c0)?, result, stores: guest.state.get_mut().stores.clone() });
        if !started { continue; }
        let end = guest.state.get_mut().exchanged;
        guest.run(end, &[])?;
        all.push(Seen { effects: guest.state.get_mut().effects.clone(), memory: words(&*guest.cpu, TABLE, 0x1c0)?, result: 0, stores: guest.state.get_mut().stores.clone() });
    }
    Ok(all)
}
/// Stock ORs a stack word it never set into the acknowledgement. Two stores may stand further apart than stock's, never closer.
fn same_exchange(stock: &Seen, owned: &Seen) -> bool {
    let acknowledged = |stock: &Effect, owned: &Effect| match (stock, owned) {
        (Effect::Store(at, stock), Effect::Store(address, owned)) => at == address && address & 0x3f == 0xc && *owned as u16 == 0x3311 && stock & owned == *owned && (stock ^ owned) >> 16 == 0,
        _ => false,
    };
    let apart = |stores: &[usize]| stores.windows(2).map(|pair| pair[1] - pair[0]).collect::<Vec<_>>();
    apart(&stock.stores).iter().zip(&apart(&owned.stores)).all(|(stock, owned)| owned >= stock)
        && stock.memory == owned.memory && stock.result == owned.result && stock.effects.len() == owned.effects.len()
        && stock.effects.iter().zip(&owned.effects).all(|(stock, owned)| stock == owned || acknowledged(stock, owned))
}

/// A camera's RAM: its settings bank, and the last words between it and its lens, oldest first.
struct Capture { bank: BTreeMap<u32, u8>, version: u16, link: Vec<u32>, words: Vec<u32>, first_sequence: u32 }
fn capture(ram: &[u8]) -> Result<Capture> {
    let word = |at: u32| ram.get(at as usize & 0x3fff_ffff..).and_then(|ram| ram.first_chunk::<4>()).map(|word| u32::from_le_bytes(*word)).ok_or("the capture is short");
    let bank = word(0x96ca50)? & 0x3fff_ffff;
    let keys = (0x4000..0x4070).chain(0x3e0000..0x3e0100);
    let bank = keys.map(|key| ram.get((bank + key) as usize).map(|byte| (key, *byte)).ok_or("the capture has no settings".to_string())).collect::<Result<_>>()?;
    let next = word(0x919b34)?;
    let mut words: Vec<u32> = (0..64).map(|index| word(0x919a34 + 4 * ((next + index) % 64))).collect::<Result<_, _>>()?;
    while words.len() > 1 && (words[0] & 0x8000 != 0 || words[0] & 0x7fc0 == 0) { words.drain(..2); }
    let digits = |byte: u8| u16::from(byte >> 4) * 10 + u16::from(byte & 15);
    let version = digits(ram[0x93c544 + 0x62]) * 100 + digits(ram[0x93c544 + 0x63]);
    let first_sequence = words.get(2).ok_or("no words")? >> 24 & 7;
    Ok(Capture { bank, version, link: (0..0x5d).map(|index| word(0x91a548 + 4 * index)).collect::<Result<_, _>>()?, words, first_sequence })
}

#[derive(Serialize)]
struct Recorded { words: usize, transfers: usize, lens_version: u16, waits_and_commands_equal_the_capture: bool, sent_as_recorded: bool, differences: Vec<String> }

/// Opens the link with the camera's settings, takes the lens's tables as at the end of an attach, and repeats the dialogue.
fn recorded(guests: [&mut Guest; 2], capture: &Capture) -> Result<Recorded> {
    let settings = Settings { seed: 1, bank: capture.bank.clone() };
    let mut report = Recorded { words: capture.words.len(), transfers: 0, lens_version: capture.version, waits_and_commands_equal_the_capture: true, sent_as_recorded: true, differences: Vec::new() };
    let mut runs: Vec<Vec<Seen>> = Vec::new();
    for guest in guests {
        guest.reset(&settings, capture.version)?;
        let mut seen = vec![guest.step(&Step::Message(Message { request: 0x7200, sender: 0x63, payload: vec![callback(LIFECYCLE), callback(OBSERVER)] }, 0))?,
            guest.step(&Step::Enter { entry: USE_TABLES, arguments: [0; 2] })?];
        // The waits and limits, and the commands the lens knows.
        for index in (0x3c / 4..0x9c / 4).chain(0x12c / 4..0x174 / 4) {
            report.waits_and_commands_equal_the_capture &= guest.word(0x91a548 + 4 * index as u32)? == capture.link[index];
        }
        for address in [NEXT_SEQUENCE, EXPECTED_SEQUENCE] { put(&*guest.cpu, address, &[capture.first_sequence])?; }
        let mut transfers = 0;
        let mut index = 0;
        let mut queue: VecDeque<Message> = VecDeque::new();
        let (mut sent, mut timed) = (None, false);
        while index + 1 < capture.words.len() {
            let step = if let Some(message) = queue.pop_front() { Step::Message(message, 0) }
                else if let Some(bytes) = sent.take() {
                    report.sent_as_recorded &= bytes == capture.words[index].to_be_bytes();
                    let step = Step::Received(capture.words[index + 1].to_be_bytes().to_vec());
                    (index, transfers) = (index + 2, transfers + 1);
                    step
                }
                else if std::mem::take(&mut timed) { Step::Waited }
                else {
                    // The reply's transfer carries the next command.
                    for word in [capture.words[index], *capture.words.get(index + 4).unwrap_or(&0)] {
                        let request = match word & 0x7fc0 { 0 => continue, 0x800 => 0x720c, 0x980 => 0x7211, other => return Err(format!("the capture asks {other:#x}")) };
                        let mut payload = vec![0; 12];
                        (payload[0], payload[1], payload[11]) = (callback(request - 0x7200), word & 0x7fc0, 1);
                        queue.push_back(Message { request: request as u16, sender: 0x63, payload });
                    }
                    let Some(message) = queue.pop_front() else { return Err(format!("nothing is asked at word {index}")) };
                    Step::Message(message, 0)
                };
            let now = guest.step(&step)?;
            for effect in &now.effects {
                match effect {
                    Effect::Post(message) => queue.push_back(message.clone()),
                    Effect::Sent(bytes) => sent = Some(bytes.clone()),
                    Effect::Timer { .. } => timed = true,
                    _ => {}
                }
            }
            seen.push(now);
        }
        report.transfers = transfers;
        runs.push(seen);
    }
    if runs[0].len() != runs[1].len() { report.differences.push("another number of events".into()); }
    report.differences.extend(runs[0].iter().zip(&runs[1]).filter_map(|(stock, owned)| difference(stock, owned)));
    Ok(report)
}

#[derive(Serialize)]
struct Failure { seed: u64, step: usize, what: String, event: String, before: Vec<String> }
#[derive(Default, Serialize)]
struct Report {
    /// The variables stock's functions read, and those that had one value in all runs.
    read: usize, never_varied: Vec<String>, never_ran: Vec<String>,
    image4: String, link: String, exchange: String,
    scenarios: usize, events: usize, effects: usize, stock_logs: usize, unasked_replies: usize, refused: usize, sent: usize, callbacks: usize, driver_states: BTreeSet<u32>, driver_pairs: usize, link_pairs: usize, failures: Vec<Failure>,
    recorded: Option<Recorded>,
    exchanges: usize, exchange_differences: Vec<usize>,
    /// The fewest instructions between two stores of an exchange, stock's and ours, by the first store's number.
    closest: BTreeMap<usize, (usize, usize)>,
    stack: u32, executed: usize, words: usize,
    faults: usize, missed: Vec<Mutation>, exchange_faults: usize, exchange_missed: Vec<Mutation>,
    passed: bool,
}

const SCENARIOS: u64 = 600;
const EVENTS: usize = 400;
const EXCHANGES: std::ops::Range<u64> = 1..400;

fn faults(sections: &Sections, executed: &BTreeSet<u32>) -> Vec<Mutation> {
    sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
        .filter(|(address, _)| executed.contains(address))
        .filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word })).collect()
}

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, link, exchange, captured, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let (link, exchange) = (read(&PathBuf::from(link))?, read(&PathBuf::from(exchange))?);
    let (link_sections, exchange_sections) = (sections(&link, &LINK)?, sections(&exchange, &EXCHANGE)?);
    let stubs: Vec<u32> = SERVICES.into_iter().chain(LOGS).collect();
    let mut owned_stubs = SERVICES.to_vec();
    owned_stubs.push(LOGS[0]);
    let stock_link = Unit { extents: &LINK, link: None, mutation: None, stubs: &stubs, paced: false };
    let owned_link = Unit { extents: &LINK, link: Some(&link_sections), mutation: None, stubs: &owned_stubs, paced: false };
    let below: Vec<u32> = SERVICES.into_iter().filter(|entry| *entry != PORT_EXCHANGE).collect();
    let stock_exchange = Unit { extents: &EXCHANGE, link: None, mutation: None, stubs: &below, paced: true };
    let owned_exchange = Unit { extents: &EXCHANGE, link: Some(&exchange_sections), mutation: None, stubs: &below, paced: true };
    let mut report = Report { image4: sha256(&stock), link: sha256(&link), exchange: sha256(&exchange), scenarios: SCENARIOS as usize, ..Report::default() };

    let coverage = Coverage::default();
    let runs = on_threads(SCENARIOS as usize, |index| -> Result<_> {
        let seed = index as u64 + 1;
        let mut guest = Guest::open(&stock, stock_link)?;
        let _watched = coverage.watch(&*guest.cpu, &LINK)?;
        let scenario = scenario(&mut guest, seed, EVENTS).map_err(|error| format!("stock, seed {seed}: {error}"))?;
        let mut owned = Guest::open(&stock, owned_link)?;
        owned.state.get_mut().traced = true;
        let found = compare(&mut owned, seed, &scenario)?;
        let state = owned.state.get_mut();
        Ok((scenario, found, std::mem::take(&mut state.executed), STACK - state.lowest, guest.state.get_mut().logs))
    }).into_iter().collect::<Result<Vec<_>>>()?;
    let mut executed = BTreeSet::new();
    let (mut driver_pairs, mut link_pairs) = (BTreeSet::new(), BTreeSet::new());
    let steps_at = |address: u32| MEMORY.iter().take_while(|(start, _)| *start != address).map(|(_, bytes)| bytes / 4).sum::<usize>();
    let (link_steps, driver_steps) = (steps_at(0x957a1c), steps_at(0x96c804));
    for (index, (scenario, found, ran, stack, logs)) in runs.iter().enumerate() {
        report.events += scenario.steps.len();
        report.stock_logs += logs;
        report.unasked_replies += scenario.unasked;
        report.refused += usize::from(scenario.refused.is_some());
        for (_, seen) in &scenario.steps {
            report.effects += seen.effects.len();
            report.sent += seen.effects.iter().filter(|effect| matches!(effect, Effect::Sent(_))).count();
            report.callbacks += seen.effects.iter().filter(|effect| matches!(effect, Effect::Callback { .. })).count();
            for pair in seen.memory[driver_steps..driver_steps + 128].chunks_exact(2) { driver_pairs.insert((pair[0], pair[1])); }
            for pair in seen.memory[link_steps..link_steps + 32].chunks_exact(2) { link_pairs.insert((pair[0], pair[1])); }
        }
        executed.extend(ran);
        report.stack = report.stack.max(*stack);
        if let Some((step, what)) = found {
            let before = scenario.steps[step.saturating_sub(4)..*step].iter().map(|(step, seen)| format!("{step:x?} -> {:x?}", seen.effects)).collect();
            report.failures.push(Failure { seed: index as u64 + 1, step: *step, what: what.clone(), event: format!("{:x?}", scenario.steps[*step].0), before });
        }
    }
    report.driver_states = driver_pairs.iter().map(|(state, _)| *state).collect();
    (report.driver_pairs, report.link_pairs) = (driver_pairs.len(), link_pairs.len());
    report.executed = executed.len();
    (report.read, report.never_varied) = coverage.never_varied();
    report.never_ran = coverage.never_ran(&LINK);
    report.words = link_sections.iter().map(|(_, bytes)| bytes.len() / 4).sum();

    if captured != "-" {
        let capture = capture(&read(&PathBuf::from(captured))?)?;
        let (mut stock_guest, mut owned) = (Guest::open(&stock, stock_link)?, Guest::open(&stock, owned_link)?);
        report.recorded = Some(recorded([&mut stock_guest, &mut owned], &capture)?);
    }

    let expected = exchanges(&mut Guest::open(&stock, stock_exchange)?, EXCHANGES)?;
    let mut owned = Guest::open(&stock, owned_exchange)?;
    owned.state.get_mut().traced = true;
    let found = exchanges(&mut owned, EXCHANGES)?;
    report.exchanges = expected.len();
    for (stock, owned) in expected.iter().zip(&found) {
        for (index, (stock, owned)) in stock.stores.windows(2).zip(owned.stores.windows(2)).enumerate() {
            let entry = report.closest.entry(index).or_insert((usize::MAX, usize::MAX));
            *entry = (entry.0.min(stock[1] - stock[0]), entry.1.min(owned[1] - owned[0]));
        }
    }
    report.exchange_differences = (0..expected.len().max(found.len())).filter(|index| !matches!((expected.get(*index), found.get(*index)), (Some(stock), Some(owned)) if same_exchange(stock, owned))).collect();

    let recorded_well = report.recorded.as_ref().is_none_or(|recorded| recorded.differences.is_empty() && recorded.sent_as_recorded && recorded.waits_and_commands_equal_the_capture);
    report.passed = report.failures.is_empty() && report.refused != 0 && report.exchange_differences.is_empty() && recorded_well;
    if report.passed {
        let link_faults = faults(&link_sections, &executed);
        report.faults = link_faults.len();
        report.missed = on_threads(link_faults.len(), |index| -> Result<Option<Mutation>> {
            let mutation = link_faults[index];
            let mut guest = Guest::open(&stock, Unit { mutation: Some(mutation), ..owned_link })?;
            for (seed, (scenario, ..)) in runs.iter().enumerate() { if compare(&mut guest, seed as u64 + 1, scenario)?.is_some() { return Ok(None); } }
            Ok(Some(mutation))
        }).into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
        let exchange_faults = faults(&exchange_sections, &owned.state.get_mut().executed);
        report.exchange_faults = exchange_faults.len();
        report.exchange_missed = on_threads(exchange_faults.len(), |index| -> Result<Option<Mutation>> {
            let mutation = exchange_faults[index];
            let mut guest = Guest::open(&stock, Unit { mutation: Some(mutation), ..owned_exchange })?;
            let same = exchanges(&mut guest, EXCHANGES).is_ok_and(|found| found.len() == expected.len() && expected.iter().zip(&found).all(|(stock, owned)| same_exchange(stock, owned)));
            Ok(same.then_some(mutation))
        }).into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("lens-link-replay: {error}"); ExitCode::from(2) }
    }
}
