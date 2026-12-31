//! Runs stock's functions of an image block and the owned ones over the same requests, with every request field over what
//! stock accepts and beyond: register stores, kernel calls, callbacks, results and answers must be stock's. What the owned
//! unit does otherwise is checked alone. `faults` breaks one word at a time of the owned link. Given recorded calls, both
//! run those, and stock's state must be the emulator's before each. The cases of a block are in its own file.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::{Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

mod development_drivers;
mod input;
mod levels;
mod outputs;
mod page_11;
mod parameters;
mod sensor_clocks;
mod sensor_supply;
mod statistics;
mod timer_channels;
mod window_converter;

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "image-blocks-replay input|statistics|levels|outputs|parameters|page_11|sensor_clocks|sensor_supply|window_converter|development_drivers|timer_pulses|timer_periodic IMAGE4 IMAGE5 LINK_ELF OUTPUT_JSON [RECORDED_CALLS_JSON]";
const IMAGE4: u32 = 0x61c400;
const IMAGE5: u32 = 0xbf1a00;
const RETURN: u32 = 0xe12fff1e;
const HALT: u32 = 0xef57544e;
const RAM_BYTES: usize = 0x200_0000;
const ALIAS: u32 = 0x4000_0000;
const TIMER: u32 = 0xfff9_1000;
const TIMER_RELOAD: u32 = 30_000;
/// Where stock's handle allocator counts.
const HANDLE_COUNT: u32 = 0x409c_2804;

const END: u32 = 0x6000_0000;
const CALLBACKS: [u32; 3] = [END + 0x10, END + 0x20, END + 0x30];
const BLOCK: u32 = END + 0x4000;
const SESSION: u32 = END + 0x2000;
const STACK: u32 = END + 0x2_0000;
const STACK_FILL: usize = 0x400;
/// The numbers that `Block::open` takes.
const HANDLES: usize = 41;
const HANDLES_END: u32 = HANDLES as u32;

const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
const ATTACH: u32 = 0x64e918;
const DETACH: u32 = 0x64eb20;
/// Writes a range of the cache back: its start and its bytes.
const CLEAN: u32 = 0x74_0e3c;
/// Configures planes, from their set, six settings of four words each and their geometry.
const CONFIGURE_PLANES: u32 = 0xef_1300;
/// What the last answers to `Block::routes`.
const PLANES_CONFIGURED: u32 = 0x7a;
const ENTERED: u32 = 0x7b;
/// The next step of the timer list that a unit has started, 0 for none.
const LIST: u32 = END + 0x3800;
/// A word that the other core writes while an interrupt is detached, and its address, 0 for none.
const OTHER_CORE: u32 = END + 0x3810;
fn entered(_: &dyn Cpu, _: u32) -> Result<u32> { Ok(ENTERED) }

/// A block and its unit.
struct Block {
    unit: &'static [(u32, u32)],
    registers: u32,
    size: usize,
    /// Stock's state and the owned one's, which hold anything before the owned start-up and zeros before stock's.
    state: &'static [(u32, usize)],
    /// The session record that the owned unit shares with Root, in stock's form. Its second word, the last operation, only
    /// stock's log reads.
    record: Option<u32>,
    /// Stock's functions that the unit calls and the words each takes, with what they do and answer.
    calls: &'static [(u32, usize)],
    reply: fn(&dyn Cpu, u32) -> Result<u32>,
    /// What the owned unit counts for a result, where stock reports no refusal of its own.
    counts: Option<fn(u32) -> u32>,
    /// Stock's functions that only stock calls and that change nothing the comparison sees.
    silent: &'static [u32],
    /// Memory besides `state` where the unit works, which starts with anything and must end as stock leaves it.
    memory: &'static [(u32, usize)],
    /// What the image itself holds: address and words.
    held: &'static [(u32, &'static [u32])],
    start_up: u32,
    /// Opens the channel of its number and answers with a handle.
    open: u32,
    start: u32,
    /// These give no result; stock leaves its last value in r0.
    without_result: &'static [u32],
    /// These give no result in stock, and 0 in the owned unit for a request that stock carries out.
    answers_alone: &'static [u32],
    /// These also report a request that they carry out with a value moved to its limit.
    reports_and_goes_on: &'static [u32],
    /// These answer a refused request with `NOT_TAKEN`, which stock does not report and partly carries out.
    routes: &'static [u32],
    /// For these the owned unit reads fewer registers than stock, which has no use for the others.
    reads_less: &'static [u32],
    /// Of a refused request the owned unit stores nothing, except for these, whose first parts it stores as stock does.
    stops_halfway: &'static [u32],
    /// Registers that only one task changes. The owned unit reads and writes any other in one critical section.
    one_writer: fn(u32) -> bool,
    /// The bits of a store that are not left over from stock's stack.
    shown: fn(u32) -> u32,
    /// What a store sets off: the word of a register the device will change, and what it changes it to in the end.
    stored: fn(&mut State, usize, u32),
    settle: fn(&mut [u32], usize),
    /// The registers that show the device's progress, at rest.
    resting: &'static [usize],
    /// The planes or parts of a recorded call whose setting the device has not taken.
    pending: fn(&mut [u32], u32),
    /// Of the owned unit: the refused requests, the lost waits, and the longest wait in counts and in polls.
    telemetry: u32,
    /// Whether every linked word that does not run is a table's, whose faults must be noticed too.
    tables: bool,
    scenarios: fn() -> Vec<Vec<Step>>,
    different: fn(&mut Guest) -> Result<()>,
    /// What the unit stores in registers that stock fills from its stack, for one filling, and what the owned unit must.
    leftovers: (fn(&mut Guest) -> Result<Vec<u32>>, &'static [u32]),
}

/// The copy of r2 bytes from r1 to r0 that stock's image 4 calls outside itself, in our own instructions.
const COPY: (u32, [u32; 6]) = (0x4_357c, [0xe1a0_c000, 0xe252_2001, 0x412f_ff1e, 0xe4d1_3001, 0xe4cc_3001, 0xeaff_fffa]);
/// The two divisions of r0 by r1 that stock's 64-bit division calls outside image 4, in our own instructions: the quotient, and
/// the quotient with the remainder in r1.
const DIVISIONS: [(u32, &[u32]); 2] = [(0x4_d978, &[0xe730_f110, RETURN]), (0x4_da6c, &[0xe732_f110, 0xe061_0192, 0xe1a0_0002, RETURN])];
/// Stock's reports of a refused request, of kind 1, and of a session that is held.
const REPORTS: [u32; 2] = [0x684908, 0x684948];

const REFUSED: u32 = -30i32 as u32;
const FAILED: u32 = -255i32 as u32;
const NOT_TAKEN: u32 = 0x86;
/// The kernel's answer for an interrupt it does not know.
const NO_INTERRUPT: u32 = -20i32 as u32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Argument { Word(u32), Block(Vec<u32>), Handle(usize), Session, SessionHandle }
/// `ready` loads of the register before the device answers, and the timer's counts per look.
#[derive(Clone, Copy, Debug, Serialize)]
struct Answers { ready: Option<u32>, timer_step: u32, attach: bool, detach: bool }
const PROMPT: Answers = Answers { ready: Some(0), timer_step: 7, attach: true, detach: true };
#[derive(Clone, Debug, Serialize)]
enum Step { Call(u32, Vec<Argument>), Registers(u32), Device(Answers), Recorded(Recorded), /** Up to so many steps of the timer list with their waits. */ Nodes(usize) }

/// A call of the emulator, the first stock's start-up: its registers, memory it was given and stock's state, as hexadecimal bytes by address, and the
/// handle its interrupt attachment got. `pending` has a bit for each part whose setting the device has not taken.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Recorded { entry: u32, registers: [u32; 4], memory: Vec<(u32, String)>, state: Vec<(u32, String)>, attached: u32, pending: u32 }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Store(u32, u32), Attach(u32, u32), Detach(u32), Called(u32), Cleaned(u32, Vec<u32>), PlanesConfigured(u32, Vec<u32>, u32), Entered(u32, Vec<u32>), Waited(u32), Halt }
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct Seen { result: u32, answer: Vec<u32>, session: Vec<u32>, loads: BTreeSet<u32>, effects: Vec<Effect> }

struct State { block: &'static Block, registers: Vec<u32>, leftovers: Vec<u32>, answers: Answers, waiting: BTreeMap<usize, u32>, polls: usize, timer: u32, handles: u32, attached: u32, callbacks: Vec<u32>, critical: i32, owned: bool, section: u32, read_in: BTreeMap<u32, Option<u32>>, reported: u32, loads: BTreeSet<u32>, effects: Vec<Effect>, instructions: usize, lowest: u32, executed: BTreeSet<u32>, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
/// `unset` is what the unit's state holds before its start-up: stock counts on the image's zeros.
struct Guest { block: &'static Block, loaded: Vec<(u32, Vec<u8>)>, cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, unset: u32, handles: [u32; HANDLES], _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
fn fail(cpu: &dyn Cpu, state: &mut State, what: String) { state.failure.get_or_insert(what); let _ = cpu.stop(); }

unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let (cpu, state) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("reads {size} bytes at {offset:#x}")); }
    let word = offset as usize / 4;
    state.polls += 1;
    state.loads.insert(offset as u32);
    state.read_in.insert(offset as u32, (state.critical > 0).then_some(state.section));
    match (state.waiting.get(&word).copied(), state.answers.ready) {
        (Some(polls), Some(ready)) if polls >= ready => { state.waiting.remove(&word); (state.block.settle)(&mut state.registers, word); }
        (Some(polls), _) => { state.waiting.insert(word, polls + 1); }
        (None, _) => {}
    }
    u64::from(state.registers[word])
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("stores {size} bytes at {offset:#x}")); }
    let (word, value) = (offset as usize / 4, value as u32);
    let own_section = (state.critical > 0).then_some(state.section);
    let read_elsewhere = state.read_in.get(&(offset as u32)).is_some_and(|read| read.is_none() || *read != own_section);
    if state.owned && read_elsewhere && !(state.block.one_writer)(offset as u32) { fail(cpu, state, format!("changes {offset:#x} with room for another writer")); }
    let shown = (state.block.shown)(offset as u32);
    if shown != u32::MAX { state.leftovers.push(value); }
    state.effects.push(Effect::Store(offset as u32, value & shown));
    state.registers[word] = value & shown;
    (state.block.stored)(state, word, value & shown);
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let register = |index: usize| get(cpu, arm::CORE[index]);
    let done = (|| -> Result<()> {
        match address as u32 {
            ENTER => {
                if state.owned && state.critical > 0 { return Err("takes the lock twice".into()); }
                state.critical += 1;
                state.section += 1;
                set(cpu, arm::CORE[0], 0x600d)
            }
            LEAVE => { state.critical -= 1; if register(0)? == 0x600d { Ok(()) } else { Err("leaves the lock with another word".into()) } }
            CLEAN => { state.effects.push(Effect::Cleaned(register(0)?, words(cpu, register(0)?, register(1)? as usize)?)); Ok(()) }
            CONFIGURE_PLANES => {
                state.effects.push(Effect::PlanesConfigured(register(0)?, words(cpu, register(1)?, 96)?, register(2)?));
                set(cpu, arm::CORE[0], PLANES_CONFIGURED)
            }
            at if state.block.calls.iter().any(|(call, _)| *call == at) => {
                let taken = state.block.calls.iter().find(|(call, _)| *call == at).map_or(0, |(_, words)| *words);
                let mut given = (0..taken.min(4)).map(register).collect::<Result<Vec<_>>>()?;
                given.extend(words(cpu, register(13)?, 4 * taken.saturating_sub(4))?);
                state.effects.push(Effect::Entered(at, given));
                set(cpu, arm::CORE[0], (state.block.reply)(cpu, at)?)
            }
            ATTACH => {
                state.effects.push(Effect::Attach(register(0)?, register(1)?));
                if !state.answers.attach { return set(cpu, arm::CORE[0], REFUSED); }
                state.handles = if state.attached != 0 { state.attached } else { state.handles + 1 };
                put(cpu, register(2)?, &[state.handles])?;
                set(cpu, arm::CORE[0], 0)
            }
            DETACH => {
                state.effects.push(Effect::Detach(register(0)?));
                let other = words(cpu, OTHER_CORE, 8)?;
                if other[0] != 0 { put(cpu, other[0], &other[1..])?; put(cpu, OTHER_CORE, &[0])?; }
                set(cpu, arm::CORE[0], if state.answers.detach { 0 } else { NO_INTERRUPT })
            }
            at if at == REPORTS[1] || state.block.silent.contains(&at) => Ok(()),
            at if at == REPORTS[0] => { state.reported += u32::from(register(3)? == 1); Ok(()) }
            at if state.callbacks.contains(&at) => { state.effects.push(Effect::Called(at)); Ok(()) }
            _ => cpu.stop(),
        }
    })();
    if state.critical < 0 { fail(cpu, state, "leaves the lock twice".into()); }
    if let Err(error) = done { fail(cpu, state, error); }
}
unsafe fn timer(offset: u64, _: u32, data: *mut c_void) -> u64 {
    let (_, state) = unsafe { parts(data) };
    if offset != 0 { return u64::from(TIMER_RELOAD); }
    state.timer = (state.timer + state.answers.timer_step) % TIMER_RELOAD;
    u64::from(state.timer)
}
unsafe fn no_store(offset: u64, _: u32, _: u64, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    fail(cpu, state, format!("stores to the timer at {offset:#x}"));
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let mut word = [0; 4];
    if cpu.read_memory(address, &mut word).is_ok() && u32::from_le_bytes(word) == HALT { state.effects.push(Effect::Halt); let _ = cpu.stop(); return; }
    state.instructions += 1;
    state.executed.insert(address as u32);
    match get(cpu, arm::CORE[13]) { Ok(stack) => state.lowest = state.lowest.min(stack), Err(error) => fail(cpu, state, error) }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Link = [(u32, Vec<u8>)];
/// Stock's image 4 and image 5.
type Stock = [(u32, Vec<u8>); 2];

fn bytes_of(text: &str) -> Result<Vec<u8>> {
    (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).map_err(|error| error.to_string())).collect()
}

impl Guest {
    fn open(block: &'static Block, stock: &Stock, link: Option<&Link>, mutation: Option<Mutation>, callbacks: &[u32]) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        for base in [0, ALIAS] { unsafe { cpu.map_backing(u64::from(base), RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { block, registers: vec![0; block.size / 4], leftovers: Vec::new(), answers: PROMPT, waiting: BTreeMap::new(), polls: 0, timer: 0, handles: 0, attached: 0, callbacks: callbacks.to_vec(), critical: 0, owned: link.is_some(), section: 0, read_in: BTreeMap::new(), reported: 0, loads: BTreeSet::new(), effects: Vec::new(), instructions: 0, lowest: STACK, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        let stubs: Vec<u32> = [ENTER, LEAVE, ATTACH, DETACH, CLEAN, CONFIGURE_PLANES, REPORTS[0], REPORTS[1], END].iter().chain(callbacks).copied().chain(block.calls.iter().map(|(at, _)| *at)).chain(block.silent.iter().copied()).collect();
        unsafe {
            cpu.map_mmio(u64::from(block.registers), block.size, Mmio { read: load, write: store, data })?;
            if block.registers != TIMER { cpu.map_mmio(u64::from(TIMER), 0x1000, Mmio { read: timer, write: no_store, data })?; }
            for at in stubs.iter().copied().map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
            for &(start, end) in block.unit { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?; }
        }
        for (base, image) in stock { cpu.write_memory(u64::from(*base), image)?; }
        let mut loaded = Vec::new();
        if let Some(sections) = link {
            for &(start, end) in block.unit { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
            loaded.extend(sections.iter().filter(|(address, _)| block.state.iter().any(|(state, _)| state == address)).cloned());
        }
        put(&*cpu, COPY.0, &COPY.1)?;
        for (at, instructions) in DIVISIONS { put(&*cpu, at, instructions)?; }
        for at in stubs { put(&*cpu, at, &[RETURN])?; }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { block, loaded, cpu, state, unset: if link.is_some() { 0x0101_0101 } else { 0 }, handles: [0; HANDLES], _context: context, _ram: ram })
    }
    /// As the image is loaded.
    fn reset(&mut self) -> Result<()> {
        // The owned telemetry lies in stock's code.
        let own = |address: u32| self.loaded.is_empty() && self.block.unit.iter().any(|(start, end)| (start..end).contains(&&address));
        for (address, bytes) in self.block.state.iter().filter(|(address, _)| !own(*address)) { put(&*self.cpu, *address, &vec![self.unset; bytes / 4])?; }
        for (address, words) in self.block.held { put(&*self.cpu, *address, words)?; }
        for (address, bytes) in &self.loaded { self.cpu.write_memory(u64::from(*address), bytes)?; }
        put(&*self.cpu, HANDLE_COUNT, &[0])?;
        put(&*self.cpu, LIST, &[0])?;
        put(&*self.cpu, OTHER_CORE, &[0])?;
        put(&*self.cpu, SESSION, &[2, 0])?;
        self.handles = [0; HANDLES];
        let state = self.state.get_mut();
        (state.answers, state.timer, state.handles, state.attached, state.critical) = (PROMPT, 29_000, 0x100, 0, 0);
        state.waiting.clear();
        self.seed(1)
    }
    fn seed(&mut self, seed: u32) -> Result<()> {
        let state = self.state.get_mut();
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ u64::from(seed) << 20);
        for register in &mut state.registers { *register = match seed { 0 => 0, u32::MAX => u32::MAX, _ => dice.word() }; }
        for word in self.block.resting { (self.block.settle)(&mut state.registers, *word); }
        for (address, bytes) in self.block.memory { put(&*self.cpu, *address, &(0..bytes / 4).map(|_| dice.word()).collect::<Vec<_>>())?; }
        Ok(())
    }
    /// Runs steps of the timer list, those without a wait with the one before them.
    fn run_list(&mut self, mut count: usize) -> Result<Seen> {
        let mut all = Seen::default();
        loop {
            let node = words(&*self.cpu, LIST, 4)?[0];
            if node == 0 { break; }
            let node = words(&*self.cpu, node, 12)?;
            if node[0] > 0 || all.effects.is_empty() {
                if count == 0 { break; }
                count -= 1;
            }
            put(&*self.cpu, LIST, &[node[2]])?;
            if node[0] > 0 { all.effects.push(Effect::Waited(node[0])); }
            let seen = self.run(&Step::Call(node[1], Vec::new()))?;
            all.effects.extend(seen.effects);
            all.loads.extend(seen.loads);
        }
        Ok(all)
    }
    fn run(&mut self, step: &Step) -> Result<Seen> {
        self.state.get_mut().reported = 0;
        let cpu = &*self.cpu;
        let (entry, registers) = match step {
            Step::Registers(seed) => { self.seed(*seed)?; return Ok(Seen::default()); }
            Step::Device(answers) => { self.state.get_mut().answers = *answers; return Ok(Seen::default()); }
            Step::Nodes(count) => return self.run_list(*count),
            Step::Recorded(call) => {
                let state = self.state.get_mut();
                state.attached = call.attached;
                (self.block.pending)(&mut state.registers, call.pending);
                for (address, text) in &call.memory { cpu.write_memory(u64::from(*address), &bytes_of(text)?)?; }
                (call.entry, call.registers)
            }
            Step::Call(entry, arguments) => {
                let mut registers = [0x5c5c_0000, 0x5c5c_0001, 0x5c5c_0002, 0x5c5c_0003];
                let passed: Vec<u32> = arguments.iter().skip(4).filter_map(|argument| if let Argument::Word(word) = argument { Some(*word) } else { None }).collect();
                put(cpu, STACK, &passed)?;
                for argument in arguments.iter().skip(4) { if let Argument::Block(block) = argument { put(cpu, BLOCK, block)?; } }
                for (register, argument) in registers.iter_mut().zip(arguments) {
                    *register = match argument {
                        Argument::Word(word) => *word,
                        Argument::Block(block) => { put(cpu, BLOCK, block)?; BLOCK }
                        Argument::Handle(channel) => self.handles[*channel],
                        Argument::Session => SESSION,
                        Argument::SessionHandle => words(cpu, SESSION + 4, 4)?[0],
                    };
                }
                (*entry, registers)
            }
        };
        let state = self.state.get_mut();
        state.effects.clear();
        state.loads.clear();
        state.read_in.clear();
        state.polls = 0;
        put(cpu, STACK - 4 * STACK_FILL as u32, &[0xa5a5_a5a4; STACK_FILL])?;
        set(cpu, arm::CPSR, 0x13)?;
        for register in 4..12 { set(cpu, arm::CORE[register], 0x4b00 + register as u32)?; }
        for (register, value) in registers.into_iter().enumerate().chain([(13, STACK), (14, END)]) { set(cpu, arm::CORE[register], value)?; }
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(2_000_000) });
        let state = self.state.get_mut();
        let (loads, effects) = (std::mem::take(&mut state.loads), std::mem::take(&mut state.effects));
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if effects.last() == Some(&Effect::Halt) { return Ok(Seen { effects, ..Seen::default() }); }
        if get(cpu, arm::PC)? != END { return Err("does not return".into()); }
        for register in 4..12 { if get(cpu, arm::CORE[register])? != 0x4b00 + register as u32 { return Err(format!("changes r{register}")); } }
        if get(cpu, arm::CORE[13])? != STACK { return Err("moves the stack".into()); }
        if state.critical != 0 { return Err("keeps the lock".into()); }
        for word in std::mem::take(&mut state.waiting).into_keys() { (self.block.settle)(&mut state.registers, word); }
        let mut answer = Vec::new();
        match step {
            Step::Call(_, arguments) => for argument in arguments { if let Argument::Block(block) = argument { answer = words(cpu, BLOCK, 4 * block.len())?; } },
            Step::Recorded(call) => for (address, text) in &call.memory { answer.extend(words(cpu, *address, text.len() / 2)?); },
            _ => {}
        }
        for (address, bytes) in self.block.memory { answer.extend(words(cpu, *address, *bytes)?); }
        let silent = self.block.without_result.contains(&entry) || !self.state.get_mut().owned && self.block.answers_alone.contains(&entry);
        let result = if silent { 0 } else { get(cpu, arm::CORE[0])? };
        if let (true, Step::Call(_, arguments), 0) = (entry == self.block.open, step, result) {
            if let Some(Argument::Word(channel @ 0..HANDLES_END)) = arguments.iter().find(|argument| matches!(argument, Argument::Word(_))) { self.handles[*channel as usize] = answer[0]; }
        }
        Ok(Seen { result, answer, session: [words(cpu, SESSION, 8)?, self.block.record.map_or(Ok(Vec::new()), |record| words(cpu, record, 16).map(|record| [record[0], record[2], record[3]].to_vec()))?].concat(), loads, effects })
    }
}

struct Dice(u64);
impl Dice {
    fn word(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, end: usize) -> usize { self.word() as usize % end }
    fn once_in(&mut self, chances: usize) -> bool { self.below(chances) == 0 }
    fn of<T: Copy>(&mut self, choices: &[T]) -> T { choices[self.below(choices.len())] }
}

/// A field of a request: its bytes, values to try among what stock takes, and values around what it refuses. The device's
/// answer tells which are which; the split only keeps most made-up requests acceptable.
#[derive(Clone)]
struct Field { bytes: usize, taken: Vec<u32>, refused: Vec<u32> }
fn to(last: u32) -> Field { Field { bytes: 4, taken: (0..=last).collect(), refused: vec![last + 1, 0x100, u32::MAX] } }
fn choice(first: u32, last: u32) -> Field { Field { bytes: 4, taken: (first..=last).collect(), refused: vec![first.wrapping_sub(1), last + 1] } }
fn any(bytes: usize) -> Field { Field { bytes, taken: vec![0, 1, 2, 3, 0x55aa_33ce, 0xaa55_cc31, u32::MAX], refused: Vec::new() } }
fn half(first: u32, last: u32) -> Field {
    Field { bytes: 2, taken: vec![first, first + 1, first + 2, last / 2, last / 3, last - 1, last], refused: vec![first.wrapping_sub(1), last + 1, 0x8000, 0xffff].into_iter().filter(|value| *value <= 0xffff && !(first..=last).contains(value)).collect() }
}
fn byte(last: u32) -> Field { Field { bytes: 1, taken: (0..=last).collect(), refused: (last + 1..0x100).step_by(17).collect() } }

enum Lead { Session, Handle(usize), Choice(Field) }
struct Shape { entry: u32, lead: Vec<Lead>, fields: Vec<Field> }

fn packed(values: &[(usize, u32)]) -> Vec<u32> {
    let mut bytes = Vec::new();
    for (size, value) in values {
        while bytes.len() % size != 0 { bytes.push(0); }
        bytes.extend_from_slice(&value.to_le_bytes()[..*size]);
    }
    while bytes.len() % 4 != 0 { bytes.push(0); }
    bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}
impl Shape {
    fn choices(&self) -> Vec<&Field> { self.lead.iter().filter_map(|lead| if let Lead::Choice(field) = lead { Some(field) } else { None }).chain(&self.fields).collect() }
    fn step(&self, values: &[u32]) -> Step {
        let mut values = values.iter().copied();
        let mut arguments: Vec<Argument> = self.lead.iter().map(|lead| match lead {
            Lead::Session => Argument::Session,
            Lead::Handle(channel) => Argument::Handle(*channel),
            Lead::Choice(_) => Argument::Word(values.next().unwrap()),
        }).collect();
        if !self.fields.is_empty() { arguments.push(Argument::Block(packed(&self.fields.iter().map(|field| (field.bytes, values.next().unwrap())).collect::<Vec<_>>()))); }
        Step::Call(self.entry, arguments)
    }
    /// All requests where they are few; otherwise each field over all its values, then `samples` made-up ones.
    fn steps(&self, samples: usize, dice: &mut Dice) -> Vec<Step> {
        let choices = self.choices();
        let all: Vec<Vec<u32>> = choices.iter().map(|field| field.taken.iter().chain(&field.refused).copied().collect()).collect();
        let count = all.iter().map(Vec::len).product::<usize>();
        if count <= samples {
            return (0..count).map(|mut number| self.step(&all.iter().map(|values| { let value = values[number % values.len()]; number /= values.len(); value }).collect::<Vec<_>>())).collect();
        }
        let mut steps = Vec::new();
        for (index, values) in all.iter().enumerate() {
            for value in values {
                let request: Vec<u32> = choices.iter().enumerate().map(|(other, field)| if other == index { *value } else { dice.of(&field.taken) }).collect();
                steps.push(self.step(&request));
            }
        }
        for _ in 0..samples {
            let request: Vec<u32> = choices.iter().map(|field| if !field.refused.is_empty() && dice.once_in(6 * choices.len()) { dice.of(&field.refused) } else { dice.of(&field.taken) }).collect();
            steps.push(self.step(&request));
        }
        steps
    }
}

impl Step {
    fn entry(&self) -> Option<u32> {
        match self { Step::Call(entry, _) => Some(*entry), Step::Recorded(call) => Some(call.entry), _ => None }
    }
}

/// Stock's outcome of a step, the same for the owned unit to have. A refused request, of which stock may have written a part,
/// leaves the owned unit's device as stock's.
struct Reference { seen: Seen, reported: u32, registers: Option<Vec<u32>> }

fn stock_run(guest: &mut Guest, steps: &[Step], checked: &mut usize) -> Result<Vec<Reference>> {
    guest.reset()?;
    steps.iter().enumerate().map(|(index, step)| {
        let at = |error: String| format!("step {index}, {step:x?}: {error}");
        if let Step::Recorded(call) = step {
            for (address, text) in &call.state {
                let recorded = bytes_of(text)?;
                let mut ours = vec![0; recorded.len()];
                guest.cpu.read_memory(u64::from(*address), &mut ours)?;
                if ours != recorded { return Err(at(format!("stock's state at {address:#x} is {ours:x?}, recorded {recorded:x?}"))); }
                *checked += 1;
            }
        }
        let mut seen = guest.run(step).map_err(at)?;
        let state = guest.state.get_mut();
        let route_refused = seen.result == NOT_TAKEN && step.entry().is_some_and(|entry| guest.block.routes.contains(&entry));
        if route_refused { state.reported = 1; }
        let refused = seen.result == REFUSED || route_refused;
        let goes_on = step.entry().is_some_and(|entry| guest.block.reports_and_goes_on.contains(&entry));
        if let Some(counts) = guest.block.counts { state.reported = counts(seen.result); }
        else if state.reported != u32::from(refused) && !(state.reported > 0 && goes_on) { return Err(at("stock reports a refusal it does not answer".into())); }
        if refused && !step.entry().is_some_and(|entry| guest.block.stops_halfway.contains(&entry)) { seen.effects.clear(); seen.loads.clear(); }
        Ok(Reference { seen, reported: state.reported, registers: refused.then(|| state.registers.clone()) })
    }).collect()
}

fn telemetry(guest: &Guest) -> Result<[u32; 4]> {
    let [counts, longest, polls]: [u32; 3] = words(&*guest.cpu, guest.block.telemetry, 12)?.try_into().map_err(|_| "short telemetry")?;
    Ok([counts & 0xffff, counts >> 16, longest, polls])
}
fn refusals(guest: &Guest) -> u32 { telemetry(guest).map_or(0, |words| words[0]) }

fn owned_run(guest: &mut Guest, steps: &[Step], reference: &[Reference]) -> Result<()> {
    guest.reset()?;
    for (index, (step, stock)) in steps.iter().zip(reference).enumerate() {
        let before = refusals(guest);
        let mut seen = guest.run(step).map_err(|error| format!("step {index}, {step:x?}: {error}"))?;
        if stock.registers.is_some() && stock.seen.loads.is_empty() { seen.loads.clear(); }
        if step.entry().is_some_and(|entry| guest.block.reads_less.contains(&entry)) && seen.loads.is_subset(&stock.seen.loads) { seen.loads.clone_from(&stock.seen.loads); }
        if seen != stock.seen { return Err(format!("step {index}, {step:x?}: {seen:x?}, stock {:x?}", stock.seen)); }
        let begins = step.entry() == Some(guest.block.start_up);
        if begins && telemetry(guest)? != [0; 4] { return Err(format!("step {index}: telemetry {:x?} after the start-up", telemetry(guest)?)); }
        if !begins && refusals(guest) != before + stock.reported { return Err(format!("step {index}, {step:x?}: counts {} refusals after {before}", refusals(guest))); }
        if let Some(registers) = &stock.registers { guest.state.get_mut().registers.clone_from(registers); }
    }
    Ok(())
}

/// Runs the owned unit alone from cleared registers: `results` are those of the last calls, with their effects, and
/// `counted` the refusals and lost waits.
fn expect(guest: &mut Guest, name: &str, steps: Vec<Step>, results: &[(u32, Vec<Effect>)], counted: [u32; 2]) -> Result<()> {
    guest.reset()?;
    guest.seed(0)?;
    let mut seen = Vec::new();
    for step in &steps { seen.push(guest.run(step).map_err(|error| format!("{name}: {error}"))?); }
    let calls: Vec<_> = seen.into_iter().zip(&steps).filter(|(_, step)| matches!(step, Step::Call(..) | Step::Nodes(_))).map(|(seen, _)| (seen.result, seen.effects)).collect();
    if calls.len() < results.len() || calls[calls.len() - results.len()..] != *results { return Err(format!("{name}: {calls:x?}, expected {results:x?}")); }
    let [refused, lost, counts, polls] = telemetry(guest)?;
    if [refused, lost] != counted || (lost > 0 && (counts < TIMER_RELOAD || polls < 10)) { return Err(format!("{name}: telemetry {:x?}", [refused, lost, counts, polls])); }
    Ok(())
}
/// Runs the owned unit alone from cleared registers.
fn begun(guest: &mut Guest, steps: Vec<Step>) -> Result<Vec<Seen>> {
    guest.reset()?;
    guest.seed(0)?;
    steps.iter().map(|step| guest.run(step)).collect()
}
fn stores(list: &[(u32, u32)]) -> Vec<Effect> { list.iter().map(|(at, value)| Effect::Store(*at, *value)).collect() }
fn call(entry: u32, arguments: &[u32]) -> Step { Step::Call(entry, arguments.iter().map(|word| Argument::Word(*word)).collect()) }
fn on_channel(entry: u32, channel: usize, more: &[u32]) -> Step { Step::Call(entry, [Argument::Handle(channel)].into_iter().chain(more.iter().map(|word| Argument::Word(*word))).collect()) }
/// A device that never answers.
const NEVER: Answers = Answers { ready: None, timer_step: 211, attach: true, detach: true };
const SAMPLES: usize = 600;
/// Each shape's requests after `begun`, on registers that are all clear, all set or made up.
fn over_shapes(shapes: Vec<Shape>, begun: impl Fn() -> Vec<Step>, dice: &mut Dice) -> Vec<Vec<Step>> {
    let mut all = Vec::new();
    for shape in shapes {
        for made_up in [false, true] {
            let mut steps = begun();
            for (index, step) in shape.steps(SAMPLES, dice).into_iter().enumerate() {
                steps.push(Step::Registers(match (made_up, index % 2) { (false, 0) => 0, (false, _) => u32::MAX, (true, _) => index as u32 + 2 }));
                steps.push(step);
            }
            all.push(steps);
        }
    }
    all
}

#[derive(Default, Serialize)]
struct Report { images: [String; 2], link: String, scenarios: usize, calls: usize, accepted: usize, recorded: usize, recorded_states: usize, recorded_stores: Vec<(u32, u32)>, registers: BTreeSet<u32>, leftovers: [Vec<u32>; 2], failures: Vec<String>, instructions: [usize; 2], stack: [u32; 2], unexecuted: Vec<u32>, stock_unexecuted: Vec<u32>, faults: usize, missed: Vec<Mutation>, passed: bool }

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (block, images, link, output, recorded) = match arguments.as_slice() {
        [block, image4, image5, link, output] => (block, [image4, image5], link, output, None),
        [block, image4, image5, link, output, recorded] => (block, [image4, image5], link, output, Some(recorded)),
        _ => return Err(USAGE.into()),
    };
    let block = match block.as_str() { "input" => &input::BLOCK, "statistics" => &statistics::BLOCK, "levels" => &levels::UNIT, "outputs" => &outputs::UNIT, "parameters" => &parameters::UNIT, "page_11" => &page_11::UNIT, "sensor_clocks" => &sensor_clocks::UNIT, "sensor_supply" => &sensor_supply::UNIT, "window_converter" => &window_converter::UNIT, "development_drivers" => &development_drivers::UNIT, "timer_pulses" => &timer_channels::PULSES, "timer_periodic" => &timer_channels::PERIODIC, _ => return Err(USAGE.into()) };
    let stock: Stock = [(IMAGE4, read(&PathBuf::from(images[0]))?), (IMAGE5, read(&PathBuf::from(images[1]))?)];
    let link = read(&PathBuf::from(link))?;
    let state = block.state.iter().map(|(address, bytes)| (*address, address + *bytes as u32));
    let link_sections = sections(&link, &block.unit.iter().copied().chain(state).collect::<Vec<_>>())?;
    let linked: Vec<_> = link_sections.iter().filter(|(address, _)| block.unit.iter().any(|(start, end)| (start..end).contains(&address))).cloned().collect();
    let mut report = Report { images: [sha256(&stock[0].1), sha256(&stock[1].1)], link: sha256(&link), ..Report::default() };
    let mut all = match recorded {
        None => (block.scenarios)(),
        Some(path) => vec![serde_json::from_slice::<Vec<Recorded>>(&read(&PathBuf::from(path))?).map_err(|error| error.to_string())?.into_iter().map(Step::Recorded).collect()],
    };
    if recorded.is_some() { report.recorded = all[0].len(); all[0].insert(0, Step::Registers(0)); }
    let callbacks: BTreeSet<u32> = all.iter().flatten().filter_map(|step| if let Step::Recorded(call) = step { (call.entry == block.start && call.registers[1] != 0).then_some(call.registers[1]) } else { None }).chain(CALLBACKS).collect();
    let callbacks: Vec<u32> = callbacks.into_iter().collect();
    let mut guests = [Guest::open(block, &stock, None, None, &callbacks)?, Guest::open(block, &stock, Some(&link_sections), None, &callbacks)?];
    let mut references = Vec::new();
    for (index, steps) in all.iter().enumerate() {
        report.scenarios += 1;
        report.calls += steps.iter().filter(|step| !matches!(step, Step::Registers(_) | Step::Device(_))).count();
        let reference = stock_run(&mut guests[0], steps, &mut report.recorded_states).map_err(|error| format!("stock, case {index}: {error}"))?;
        report.accepted += reference.iter().filter(|step| !step.seen.effects.is_empty()).count();
        report.registers.extend(reference.iter().flat_map(|step| &step.seen.effects).filter_map(|effect| if let Effect::Store(at, _) = effect { Some(*at) } else { None }));
        if recorded.is_some() { report.recorded_stores = reference.iter().flat_map(|step| &step.seen.effects).filter_map(|effect| if let Effect::Store(at, value) = effect { Some((*at, *value)) } else { None }).collect(); }
        if let Err(error) = owned_run(&mut guests[1], steps, &reference) { report.failures.push(format!("case {index}, {error}")); }
        references.push(reference);
    }
    if let Err(error) = (block.different)(&mut guests[1]) { report.failures.push(error); }
    for (role, guest) in guests.iter_mut().enumerate() {
        report.leftovers[role] = (block.leftovers.0)(guest)?;
        let state = guest.state.get_mut();
        (report.instructions[role], report.stack[role]) = (state.instructions, STACK - state.lowest);
    }
    if report.leftovers[1] != block.leftovers.1 { report.failures.push(format!("owned stores {:x?} where stock leaves its stack", report.leftovers[1])); }
    let executed = std::mem::take(&mut guests[1].state.get_mut().executed);
    // Of the replaced extents: what no call reached is not compared.
    let reached = std::mem::take(&mut guests[0].state.get_mut().executed);
    report.stock_unexecuted = block.unit.iter().flat_map(|(start, end)| (*start..*end).step_by(4)).filter(|address| !reached.contains(address)).collect();
    let code = || linked.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)));
    report.unexecuted = code().map(|(_, address)| address).filter(|address| !executed.contains(address)).collect();
    report.passed = report.failures.is_empty();
    if report.passed && recorded.is_none() {
        let mut faults: Vec<Mutation> = code().filter(|(_, address)| executed.contains(address)).filter_map(|(word, address)| fault(u32::from_le_bytes(word.try_into().unwrap())).map(|word| Mutation { address, word })).collect();
        // A table's fault is a changed lowest bit.
        faults.extend(code().filter(|(_, address)| block.tables && !executed.contains(address)).map(|(word, address)| Mutation { address, word: u32::from_le_bytes(word.try_into().unwrap()) ^ 1 }));
        report.faults = faults.len();
        let survives = |mutation: Option<Mutation>| -> Result<bool> {
            let mut guest = Guest::open(block, &stock, Some(&link_sections), mutation, &callbacks)?;
            Ok((block.different)(&mut guest).is_ok() && (block.leftovers.0)(&mut guest).is_ok_and(|stored| stored == block.leftovers.1) && all.iter().zip(&references).rev().all(|(steps, reference)| owned_run(&mut guest, steps, reference).is_ok()))
        };
        if !survives(None)? { report.failures.push("the comparison refuses the link without a fault".into()); report.passed = false; }
        let survivors = on_threads(faults.len(), |index| survives(Some(faults[index])));
        for (fault, survives) in faults.iter().zip(survivors) { if survives? { report.missed.push(*fault); } }
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}
fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("image-blocks-replay: {error}"); ExitCode::from(2) }
    }
}
