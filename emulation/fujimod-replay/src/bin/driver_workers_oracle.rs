//! Compares the in-place driver workers with stock, one call at a time, over a parent image's bytes. Every service outside
//! the unit is a stub whose results this program supplies.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{fault, Elf, Fault}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "driver-workers-oracle PARENT_FFBOOT UNIT_ELF OUTPUT_JSON";

const EXTENTS: [(u32, u32); 8] = [
    (0x64dc9c, 0x64e4ac), (0x69ca24, 0x69cbf0), (0x69cc18, 0x69cdf8), (0x69cf84, 0x69cfa4), (0x6b0650, 0x6b0e74), (0x6b7a0c, 0x6b7b4c), (0x6b7b60, 0x6b7db8),
    (0x6c6b5c, 0x6c6c3c),
];
const IMAGE4: (u32, u32) = (0x61c400, 0x89ec00);
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const RETURN: u32 = 0xe12fff1e;
const WAIT_FOR_INTERRUPT: u32 = 0xe320f003;
const NOTHING: u32 = 0xe320f000;
const LOOP: u32 = 0xeafffffe;
const PANIC: u32 = 0xef57544e;

const WORKERS: u32 = 0x4089e9f8;
const BUFFERS: u32 = 0x409c2f5c;
const INTERVALS: u32 = 0x9552f8;
const TIMERS: u32 = 0x93ad58;
const CHECKED: u32 = 0x828094;
const EXCEPTION_CALLBACK: u32 = 0x89f794;
/// Stock's message of Task 37 and the parameter of the worker tasks, which the unit does not keep.
const STOCK_ONLY: [(u32, u32); 2] = [(0x93ad40, 0x93ad58), (0x8e1f28, 0x8e1f2c)];

const PAGE: u32 = 0x60000000;
/// A callback, and the place a call returns to.
const HANDLER: u32 = PAGE;
const END: u32 = PAGE + 4;
const OUTPUT: u32 = PAGE + 0x1000;
const DATA: u32 = PAGE + 0x2000;
const STACK: u32 = PAGE + 0x20000;
const STACK_BYTES: u32 = 0x4000;
const DEVICES: u32 = 0xfffb4000;
const RUNNING: u32 = 17;
const TOKEN: u32 = 0x7531;
const SVC: u32 = 0x13;

/// How a service uses the memory its arguments point to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Memory { None, Form { argument: usize, words: usize }, Text, Send, Receive, Flags, Copy, Number, Token, Sleep }
/// Stock's copies inside one function: of a length, and of a text.
const OWN_COPIES: [u32; 2] = [0x4357c, 0x721b04];
struct Service { address: u32, arguments: usize, memory: Memory }
const fn plain(address: u32, arguments: usize) -> Service { Service { address, arguments, memory: Memory::None } }
const fn with(address: u32, arguments: usize, memory: Memory) -> Service { Service { address, arguments, memory } }
const CURRENT_TASK: u32 = 0x723cb8;
const TAKE_SEMAPHORE: u32 = 0x724b68;
const CREATE_SEMAPHORE: u32 = 0x7247ac;
const CREATE_QUEUE: u32 = 0x724cdc;
const CREATE_TASK: u32 = 0x725dd8;
const SEND: u32 = 0x72503c;
const RECEIVE: u32 = 0x725318;
const CHECK_STACK: u32 = 0x725b74;
const TAKE_NUMBER: u32 = 0x65722c;
const START_TICKS: u32 = 0x69c430;
const REGISTER_CYCLIC: u32 = 0x725424;
const UNREGISTER_CYCLIC: u32 = 0x7256c4;
const START_TIMER: u32 = 0x69b328;
const STOP_TIMER: u32 = 0x69b7a4;
const STACK_OVERRUN: u32 = 0x4b41c;
const DRIVERS: [(u32, usize); 21] = [
    (0x69b1a0, 1), (0x64dc00, 1), (0x69d2e8, 1), (0x6b789c, 0), (0x6c6c6c, 0), (0x71fd40, 0), (0x6b7028, 1), (0x73bf64, 0), (0x73ac74, 1), (0x6ce82c, 1), (0x6bd9a0, 0),
    (0x6c5924, 0), (0x6c08ac, 0), (0x772ccc, 2), (0x892334, 0), (0x6cf398, 1), (0x6d7f88, 0), (0x6c6d00, 0), (0x6aff94, 1), (0x73afe0, 0), (0x6e2f10, 0),
];
const SERVICES: [Service; 34] = [
    plain(0x7235d8, 0), plain(0x7236b0, 1), plain(CURRENT_TASK, 0), with(0x7240c8, 0, Memory::Sleep), plain(0x724144, 1), plain(0x723a14, 2), plain(TAKE_SEMAPHORE, 2), plain(0x724c00, 1),
    plain(CREATE_SEMAPHORE, 2), with(CREATE_QUEUE, 1, Memory::Form { argument: 1, words: 2 }), with(CREATE_TASK, 0, Memory::Form { argument: 0, words: 5 }), with(SEND, 1, Memory::Send),
    with(RECEIVE, 1, Memory::Receive), with(0x724480, 1, Memory::Flags), plain(CHECK_STACK, 1), with(0x722054, 3, Memory::Copy), plain(0x726c74, 2), plain(0x72872c, 1), with(0x726658, 1, Memory::Text),
    with(TAKE_NUMBER, 3, Memory::Number), plain(0x65744c, 3), plain(START_TICKS, 1), plain(0x69c4a4, 0), with(REGISTER_CYCLIC, 3, Memory::Token), plain(UNREGISTER_CYCLIC, 1),
    with(START_TIMER, 3, Memory::Token), plain(STOP_TIMER, 1), plain(0x42634, 2), plain(0x42574, 0), plain(0x4257c, 1), plain(0x425e0, 0), plain(0x425d8, 0), plain(0x425c8, 0), plain(0x425d0, 0),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Service { address: u32, arguments: Vec<u32>, memory: Vec<u32> }, Handler(Vec<u32>), Device { address: u32, value: u32 }, Interrupt }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Outcome { Returned, Halted, Waiting }

/// `results` holds what services answer, each used once in order, 0 after the last. `messages` are received in order; the
/// call ends when none is left. `sleeping` and `handled` are words stored at the first sleep and the first callback, and
/// `takes` is the number of arguments of each callback, 0 after the last.
#[derive(Clone, Default)]
struct Script { results: Vec<(u32, i32)>, messages: VecDeque<(i32, Vec<u32>, u32)>, flags: VecDeque<u32>, sleeping: Vec<(u32, u32)>, handled: Vec<(u32, u32)>, handler: u32, takes: VecDeque<usize> }

/// Addresses in the unit that a call gave away: a job's function and its end, and the tick.
#[derive(Clone, Copy, Default)]
struct Given { function: u32, done: u32, tick: u32 }

/// `written` maps each byte stored to since the call to what it held before.
#[derive(Default)]
struct State { script: Script, given: Given, waits: BTreeSet<u32>, lowest: u32, entered: usize, effects: Vec<Effect>, written: BTreeMap<u32, u8>, executed: BTreeSet<u32>, outcome: Option<Outcome>, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hook and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

fn set(cpu: &dyn Cpu, register: Register, value: u32) -> Result<()> { cpu.write_register(register, &value.to_le_bytes()) }
fn get(cpu: &dyn Cpu, register: Register) -> Result<u32> {
    let mut bytes = [0; 4];
    cpu.read_register(register, &mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
fn words(cpu: &dyn Cpu, address: u32, count: usize) -> Result<Vec<u32>> {
    let mut bytes = vec![0; 4 * count];
    cpu.read_memory(u64::from(address), &mut bytes)?;
    Ok(bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect())
}
fn note(cpu: &dyn Cpu, state: &mut State, address: u32, bytes: usize) -> Result<()> {
    let mut held = vec![0; bytes];
    cpu.read_memory(u64::from(address), &mut held)?;
    let address = if (ALIAS..ALIAS + RAM_BYTES as u32).contains(&address) { address - ALIAS } else { address };
    for (address, byte) in (address..).zip(held) { state.written.entry(address).or_insert(byte); }
    Ok(())
}

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.failure = Some(error); let _ = cpu.stop(); }
}

fn inside(address: u32) -> bool { EXTENTS.iter().any(|(from, to)| (*from..*to).contains(&address)) }
fn store(cpu: &dyn Cpu, state: &mut State, address: u32, words: &[u32]) -> Result<()> {
    note(cpu, state, address, 4 * words.len())?;
    Ok(cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?)
}
fn end(cpu: &dyn Cpu, state: &mut State, outcome: Outcome) -> Result<()> {
    state.outcome = Some(outcome);
    Ok(cpu.stop()?)
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    if pc == END { return end(cpu, state, Outcome::Returned); }
    if pc == STACK_OVERRUN { return end(cpu, state, Outcome::Halted); }
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let give = |result: u32| -> Result<()> {
        set(cpu, arm::CORE[0], result)?;
        for index in [1, 2, 3, 12] { set(cpu, arm::CORE[index], 0xdead_0000 + index as u32)?; }
        Ok(())
    };
    if pc == HANDLER {
        let takes = state.script.takes.pop_front().unwrap_or(0);
        state.effects.push(Effect::Handler((0..takes).map(argument).collect::<Result<_>>()?));
        for (address, value) in std::mem::take(&mut state.script.handled) { store(cpu, state, address, &[value])?; }
        return give(state.script.handler);
    }
    if let Some(text) = OWN_COPIES.iter().position(|address| *address == pc) {
        let (to, from) = (argument(0)?, argument(1)?);
        let mut held = vec![0; if text == 1 { 64 } else { argument(2)? as usize }];
        cpu.read_memory(u64::from(from), &mut held)?;
        if text == 1 { held.truncate(held.iter().position(|byte| *byte == 0).ok_or("a text without an end")? + 1); }
        cpu.write_memory(u64::from(to), &held)?;
        return give(to);
    }
    let driver = DRIVERS.iter().find(|driver| driver.0 == pc).map(|(address, arguments)| plain(*address, *arguments));
    if let Some(service) = driver.as_ref().or_else(|| SERVICES.iter().find(|service| service.address == pc)) {
        let mut arguments = (0..service.arguments).map(argument).collect::<Result<Vec<_>>>()?;
        let mut result = state.script.results.iter().position(|(address, _)| *address == pc).map_or(0, |at| state.script.results.remove(at).1) as u32;
        let mut memory = Vec::new();
        match service.memory {
            Memory::None => {}
            Memory::Form { argument: index, words: count } => memory = words(cpu, argument(index)?, count)?,
            Memory::Text => memory = words(cpu, argument(1)?, 6)?.into_iter().enumerate().map(|(index, word)| if index == 5 { word & 0xffff } else { word }).collect(),
            Memory::Send => {
                memory = words(cpu, argument(1)?, 3)?;
                let mut payload = words(cpu, memory[2], memory[1] as usize / 4)?;
                if let [_, _, function, argument, bytes, done, _] = &mut payload[..] {
                    (state.given.function, state.given.done) = (*function, *done);
                    if inside(*function) { *function = 0; }
                    if (STACK - STACK_BYTES..STACK).contains(argument) { *argument = STACK; }
                    *bytes &= 0xff;
                    *done = u32::from(*done != 0);
                }
                memory.truncate(2);
                memory.extend(payload);
            }
            Memory::Receive => {
                let Some((status, payload, header)) = state.script.messages.pop_front() else { return end(cpu, state, Outcome::Waiting) };
                arguments.push(argument(2)?);
                let message = argument(1)?;
                let to = words(cpu, message, 3)?[2];
                store(cpu, state, message, &[header, 4 * payload.len() as u32])?;
                store(cpu, state, to, &payload)?;
                result = status as u32;
            }
            Memory::Flags => {
                let Some(found) = state.script.flags.pop_front() else { return end(cpu, state, Outcome::Waiting) };
                arguments.push(argument(2)?);
                store(cpu, state, argument(1)?, &[found])?;
            }
            Memory::Copy => {
                let bytes = argument(2)?;
                note(cpu, state, argument(0)?, bytes as usize)?;
                let mut held = vec![0; bytes as usize];
                cpu.read_memory(u64::from(argument(1)?), &mut held)?;
                cpu.write_memory(u64::from(argument(0)?), &held)?;
                if (STACK - STACK_BYTES..STACK).contains(&arguments[1]) { arguments[1] = STACK; }
            }
            Memory::Number => if result == 0 { store(cpu, state, argument(2)? + 4 * argument(0)?, &[0x100 + argument(0)?])?; },
            Memory::Token => {
                arguments[2] = match arguments[2] { due @ 0x6b7a0c..0x6b7b4c => due, _ => return Err("a timer with another callback".into()) };
                if result == 0 { store(cpu, state, argument(3)?, &[TOKEN])?; }
            }
            Memory::Sleep => for (address, value) in std::mem::take(&mut state.script.sleeping) { store(cpu, state, address, &[value])?; },
        }
        if pc == START_TICKS { state.given.tick = argument(1)?; }
        if pc == CURRENT_TASK { return give(RUNNING); }
        state.effects.push(Effect::Service { address: pc, arguments, memory });
        return give(result);
    }
    if state.waits.contains(&pc) { state.effects.push(Effect::Interrupt); }
    state.entered += 1;
    state.lowest = state.lowest.min(get(cpu, arm::CORE[13])?);
    state.executed.insert(pc);
    if matches!(words(cpu, pc, 1)?[0], LOOP | PANIC) { return end(cpu, state, Outcome::Halted); }
    Ok(())
}

unsafe fn memory(access: Access, address: u64, bytes: i32, value: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let address = address as u32;
    if access == Access::Read || (STACK - STACK_BYTES..STACK).contains(&address) { return; }
    if address >= DEVICES { state.effects.push(Effect::Device { address, value: value as u32 }); return; }
    if let Err(error) = note(cpu, state, address, bytes as usize) { state.failure = Some(error); }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
struct Images<'a> { parent: &'a [u8], unit: &'a Elf }

#[derive(Clone, Serialize)]
struct Measure { instructions: usize, stack: u32 }
/// `memory` holds the bytes a call changed.
struct Observed { name: String, measure: Measure, outcome: Option<Outcome>, registers: Vec<u32>, effects: Vec<Effect>, memory: BTreeMap<u32, u8> }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Returns { Nothing, Result }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(PAGE), 0x21000, 7)?;
        cpu.map_zeroed(u64::from(DEVICES), 0x1000, 7)?;
        let put = |address: u32, words: &[u32]| cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        cpu.write_memory(u64::from(IMAGE4.0), &images.parent[IMAGE4.0 as usize..IMAGE4.1 as usize])?;
        if role == Role::Owned {
            for (from, to) in EXTENTS { put(from, &vec![UNDEFINED; (to - from) as usize / 4])?; }
            for (address, bytes) in &images.unit.sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        let mut state = State::default();
        for (from, to) in EXTENTS {
            for (index, word) in words(&*cpu, from, (to - from) as usize / 4)?.into_iter().enumerate().filter(|(_, word)| *word == WAIT_FOR_INTERRUPT) {
                let _ = word;
                let address = from + 4 * index as u32;
                put(address, &[NOTHING])?;
                state.waits.insert(address);
            }
        }
        put(HANDLER, &[RETURN; 2])?;
        for address in SERVICES.iter().map(|service| service.address).chain(DRIVERS.map(|driver| driver.0)).chain([STACK_OVERRUN]).chain(OWN_COPIES) { put(address, &[RETURN])?; }
        if let Some(mutation) = mutation { put(mutation.address, &[mutation.word])?; }
        let state = Box::new(UnsafeCell::new(state));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data: *mut c_void = (&raw mut *context).cast();
        unsafe { cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: memory, data, read: false, write: true, range: HookRange::All }])? };
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
}

struct Suite { guest: Guest, rows: Vec<Observed> }

impl Suite {
    fn call(&mut self, name: String, entry: u32, arguments: &[u32], script: Script, returns: Returns) -> Result<()> {
        let cpu = &*self.guest.cpu;
        let state = self.guest.state.get_mut();
        *state = State { script, given: state.given, waits: std::mem::take(&mut state.waits), executed: std::mem::take(&mut state.executed), lowest: STACK, ..State::default() };
        set(cpu, arm::CPSR, SVC)?;
        for (index, register) in arm::CORE.iter().enumerate().take(13) { set(cpu, *register, arguments.get(index).copied().unwrap_or(0x1111_1111 * index as u32))?; }
        let stack = STACK - 16;
        for (index, word) in arguments.iter().skip(4).enumerate() { cpu.write_memory(u64::from(stack) + 4 * index as u64, &word.to_le_bytes())?; }
        set(cpu, arm::CORE[13], stack)?;
        set(cpu, arm::CORE[14], END)?;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(200_000) });
        let state = self.guest.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(format!("{name}: {failure}")); }
        if let Err(error) = exit { return Err(format!("{name}: {error} at {:#x}", get(cpu, arm::PC)?)); }
        let mut registers = Vec::new();
        if state.outcome == Some(Outcome::Returned) {
            registers = (4..12).chain([13]).map(|index| get(cpu, arm::CORE[index])).collect::<Result<_>>()?;
            if returns == Returns::Result { registers.push(get(cpu, arm::CORE[0])?); }
        }
        let mut memory = BTreeMap::new();
        for (address, before) in std::mem::take(&mut state.written) {
            let mut byte = [0];
            cpu.read_memory(u64::from(address), &mut byte)?;
            let kept = !(STACK - STACK_BYTES..STACK).contains(&address) && STOCK_ONLY.iter().all(|(from, to)| !(*from..*to).contains(&address));
            if kept && byte[0] != before { memory.insert(address, byte[0]); }
        }
        self.rows.push(Observed { name, measure: Measure { instructions: state.entered, stack: stack - state.lowest }, outcome: state.outcome, registers, effects: std::mem::take(&mut state.effects), memory });
        Ok(())
    }

    fn put(&self, address: u32, words: &[u32]) -> Result<()> { Ok(self.guest.cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?) }
    fn given(&mut self) -> Given { self.guest.state.get_mut().given }

    /// The five workers, with `busy` the use of each.
    fn workers(&self, busy: [u32; 5]) -> Result<()> {
        const LANES: [u32; 5] = [1, 1, 1, 0, 0];
        for (index, (lane, used)) in LANES.into_iter().zip(busy).enumerate() { self.put(WORKERS + 20 * index as u32, &[88 + index as u32, lane, 0x55, used, if used == 0 { 0 } else { 9 }])?; }
        self.put(BUFFERS, &[0; 335])
    }

    fn jobs(&mut self) -> Result<()> {
        const TABLES: [[u32; 5]; 4] = [[0; 5], [1, 2, 0, 1, 0], [1; 5], [0, 0, 0, 1, 1]];
        self.put(DATA, &(0..64).map(|word| word * 0x0123_4567 + 5).collect::<Vec<_>>())?;
        for busy in TABLES {
            for lane in [0, 1] {
                for (argument, bytes) in [(DATA, 8), (DATA, 255), (DATA, 0), (0, 12), (DATA, 0x1_0004)] {
                    for (kind, entry) in [("submit", 0x6b090c), ("post", 0x6b0ae0)] {
                        // Stock copies from address 0 here.
                        if kind == "submit" && argument == 0 { continue; }
                        for refused in [0, TAKE_SEMAPHORE, SEND] {
                            self.workers(busy)?;
                            let slot = busy.iter().enumerate().position(|(index, used)| *used == 0 && (index < 3) == (lane == 1)).unwrap_or(0) as u32;
                            let script = Script { results: vec![(refused, -34)], sleeping: vec![(WORKERS + 20 * slot + 8, 0x1234)], ..Script::default() };
                            self.call(format!("{kind} on lane {lane}, {bytes} bytes at {argument:#x}, workers {busy:?}, refused {refused:#x}"), entry, &[lane, 6, HANDLER, argument, bytes], script, Returns::Result)?;
                        }
                    }
                    let done = self.given().done;
                    if done != 0 {
                        for slot in [0, 2, 4] {
                            self.workers(busy)?;
                            self.call(format!("end of a posted job on worker {slot}, workers {busy:?}"), done, &[slot, 33, 0x77], Script::default(), Returns::Result)?;
                        }
                    }
                }
            }
            self.workers(busy)?;
            self.call(format!("call, workers {busy:?}"), 0x6b0aa8, &[4, HANDLER, DATA, 16], Script::default(), Returns::Result)?;
            let done = self.given().done;
            if done != 0 { self.call("end of a called job".into(), done, &[1, 33, 0x77], Script::default(), Returns::Result)?; }
            self.workers(busy)?;
            self.call(format!("clean the cache on core 1, workers {busy:?}"), 0x6b0c3c, &[6, 0x4123_4560, 0x800], Script::default(), Returns::Result)?;
            let function = self.given().function;
            if inside(function) {
                self.put(OUTPUT, &[0x4123_4560, 0x800])?;
                self.call("the cleaning job".into(), function, &[OUTPUT, 8], Script::default(), Returns::Result)?;
            }
            for refused in [0, TAKE_SEMAPHORE, SEND] {
                self.workers(busy)?;
                self.call(format!("begin a wait, workers {busy:?}, refused {refused:#x}"), 0x6b0c6c, &[], Script { results: vec![(refused, -34)], ..Script::default() }, Returns::Result)?;
            }
            for slot in 0..5 {
                self.workers(busy)?;
                self.put(BUFFERS + 268 * slot, &[BUFFERS + 268 * slot + 8, 9, 1, if slot == 1 { 0 } else { 0x1000 }])?;
                self.call(format!("complete the wait of {slot} with a function, workers {busy:?}"), 0x6b0e1c, &[slot, HANDLER], Script::default(), Returns::Nothing)?;
                self.call(format!("end the wait of {slot}, workers {busy:?}"), 0x6b0da8, &[slot], Script::default(), Returns::Nothing)?;
            }
        }
        self.workers([2, 2, 2, 2, 2])?;
        self.put(BUFFERS + 268, &[BUFFERS + 268 + 8, 9, 1, 0x1000])?;
        self.call("a second completion".into(), 0x6b0e1c, &[1, HANDLER], Script::default(), Returns::Nothing)?;
        self.workers([0; 5])?;
        self.call("begin a wait".into(), 0x6b0c6c, &[], Script::default(), Returns::Result)?;
        let hold = self.given().function;
        for (pending, completion) in [(0, 0), (0, HANDLER), (1, HANDLER)] {
            self.put(OUTPUT, &[OUTPUT + 8, 33, pending, completion])?;
            self.call(format!("hold with {pending} pending and {completion:#x}"), hold, &[OUTPUT, 8], Script { handled: vec![(OUTPUT + 8, 0)], ..Script::default() }, Returns::Result)?;
        }
        Ok(())
    }

    fn worker_tasks(&mut self) -> Result<()> {
        let job = |function: u32, done: u32| vec![33, 6, function, DATA, 0x5555_5510, done, 3];
        let cases = [
            ("two jobs", vec![(0, job(HANDLER, HANDLER), 0x5821_6800), (0, job(HANDLER, 0), 0x5821_6800)]),
            ("a refused receive", vec![(-18, job(HANDLER, HANDLER), 0x5821_6800), (0, job(HANDLER, HANDLER), 0x5821_6800)]),
            ("another message", vec![(0, job(HANDLER, HANDLER), 0x5821_6801)]),
        ];
        for (name, messages) in cases {
            self.put(OUTPUT, &[0])?;
            self.call(format!("worker: {name}"), 0x6c6b5c, &[OUTPUT], Script { messages: messages.into(), handler: 0x4321, takes: if name == "two jobs" { [2, 3, 2].into() } else { [2, 3].into() }, ..Script::default() }, Returns::Nothing)?;
        }
        for entry in [0x6b0764, 0x69ca24] {
            for (refused, before) in [(0, 0), (CREATE_QUEUE, 0), (CREATE_QUEUE, 3), (CREATE_TASK, 1), (CREATE_SEMAPHORE, 0), (CREATE_SEMAPHORE, 1)] {
                self.workers([0; 5])?;
                let results = (0..before).map(|_| (refused, 0)).chain([(refused, -34)]).collect();
                self.call(format!("{entry:#x}: create the workers, {refused:#x} refused after {before}"), entry, &[0x69c9f8], Script { results, ..Script::default() }, Returns::Nothing)?;
            }
        }
        Ok(())
    }

    fn start_and_idle(&mut self) -> Result<()> {
        for refused in std::iter::once(0).chain(DRIVERS.map(|driver| driver.0)) {
            self.call(format!("start the drivers, {refused:#x} refused"), 0x69ca44, &[], Script { results: vec![(refused, -1)], ..Script::default() }, Returns::Nothing)?;
        }
        for task in [1, 50, 103, 104, 105, u32::MAX] {
            for result in [0, -64, -18] {
                self.put(CHECKED, &[task])?;
                self.call(format!("check the stack of {task:#x}: {result}"), 0x69cc18, &[], Script { results: vec![(CHECK_STACK, result)], ..Script::default() }, Returns::Nothing)?;
            }
        }
        for callback in [0, HANDLER] {
            self.call(format!("set the exception callback {callback:#x}"), 0x69cf84, &[callback], Script::default(), Returns::Nothing)?;
            for address in [0, 0x0123_4567, 0x89ab_cdef, u32::MAX] { self.call(format!("report an exception at {address:#x}, callback {callback:#x}"), 0x69cc6c, &[3, address], Script { takes: [2].into(), ..Script::default() }, Returns::Nothing)?; }
        }
        self.put(EXCEPTION_CALLBACK, &[0])?;
        self.put(DEVICES + 0x80, &[0x11, 0x22, 0x33, 0x44])?;
        self.call("core 1's standby, on the second request".into(), 0x69cd58, &[], Script { flags: [2, 1].into(), ..Script::default() }, Returns::Nothing)
    }

    fn intervals(&mut self) -> Result<()> {
        // Three chains: one step, three steps with one that is due at once, and two without callbacks.
        const CHAINS: [&[(u32, u32)]; 3] = [&[(2, HANDLER)], &[(1, HANDLER), (0, HANDLER), (3, HANDLER)], &[(0, 0), (2, 0)]];
        let chain = |at: u32, steps: &[(u32, u32)]| -> Vec<u32> {
            steps.iter().enumerate().flat_map(|(index, (ticks, callback))| [*ticks, *callback, if index + 1 == steps.len() { 0 } else { at + 12 * (index as u32 + 1) }]).collect()
        };
        for source in [0, 1, 2] {
            for (taken, refused) in [(0, 0), (4, 0), (10, 0), (0, TAKE_NUMBER), (0, START_TICKS)] {
                self.put(INTERVALS, &[0; 41])?;
                self.put(INTERVALS, &[source])?;
                for slot in 0..taken { self.put(INTERVALS + 4 + 12 * slot, &[2])?; }
                self.put(DATA, &chain(DATA, CHAINS[0]))?;
                self.put(OUTPUT, &[0])?;
                self.call(format!("start an interval, source {source}, {taken} taken, {refused:#x} refused"), 0x64dc9c, &[DATA, OUTPUT], Script { results: vec![(refused, -20)], ..Script::default() }, Returns::Result)?;
            }
        }
        self.put(INTERVALS, &[0; 41])?;
        self.put(INTERVALS, &[1])?;
        for (index, steps) in CHAINS.iter().enumerate() {
            let at = DATA + 0x100 * index as u32;
            self.put(at, &chain(at, steps))?;
            self.call(format!("start chain {index}"), 0x64dc9c, &[at, OUTPUT], Script::default(), Returns::Result)?;
        }
        let tick = self.given().tick;
        for count in 0..7 { self.call(format!("tick {count}"), tick, &[], Script::default(), Returns::Nothing)?; }
        Ok(())
    }

    fn timers(&mut self) -> Result<()> {
        for (index, entry) in [0x6b7b0c, 0x6b7acc, 0x6b7a8c, 0x6b7a4c, 0x6b7a0c].into_iter().enumerate() {
            for result in [0, -34] { self.call(format!("timer {index} is due: {result}"), entry, &[], Script { results: vec![(SEND, result)], ..Script::default() }, Returns::Result)?; }
        }
        let header = |code: u32| code | 0x2521_0000;
        for (held, name) in [([0; 5], "none"), ([1, 2, 0, 3, 4], "all but one"), ([9; 5], "all")] {
            for timer in [0, 1, 2, 3, 4, 5, u32::MAX] {
                for milliseconds in [0, 10, 25, 1000, 4_294_967_290, u32::MAX] {
                    for (kind, code, payload) in [("start", 0x3500, vec![timer, milliseconds, HANDLER]), ("start without a handler", 0x3500, vec![timer, milliseconds, 0]), ("stop", 0x3501, vec![timer])] {
                        for refused in [0, -34] {
                            self.put(TIMERS, &[milliseconds; 5])?;
                            self.put(TIMERS + 20, &held)?;
                            self.put(TIMERS + 40, &[0x99; 5])?;
                            let results = [REGISTER_CYCLIC, UNREGISTER_CYCLIC, START_TIMER, STOP_TIMER].map(|service| (service, refused)).to_vec();
                            self.call(format!("{kind} timer {timer} with {milliseconds}, held {name}: {refused}"), 0x6b7d7c, &[], Script { results, messages: [(0, payload.clone(), header(code))].into(), ..Script::default() }, Returns::Nothing)?;
                        }
                    }
                }
            }
        }
        self.put(TIMERS + 40, &[HANDLER, HANDLER, 0, HANDLER, HANDLER])?;
        for code in [0x3502, 0x3503, 0x3504, 0x3506, 0x3507, 0x34ff, 0] {
            self.call(format!("message {code:#x}"), 0x6b7d7c, &[], Script { messages: [(0, Vec::new(), header(code)), (-18, Vec::new(), header(0x3502))].into(), ..Script::default() }, Returns::Nothing)?;
        }
        Ok(())
    }
}

fn suite(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Suite> {
    let mut suite = Suite { guest: Guest::open(images, role, mutation)?, rows: Vec::new() };
    suite.jobs()?;
    suite.worker_tasks()?;
    suite.start_and_idle()?;
    suite.intervals()?;
    suite.timers()?;
    Ok(suite)
}

#[derive(Serialize)]
struct Row { name: String, stock: Measure, owned: Measure, failed: Vec<&'static str>, first_effects: Option<(Option<Effect>, Option<Effect>)>, first_memory: Option<(u32, Option<u8>, Option<u8>)> }

fn compare(stock: &[Observed], owned: &[Observed]) -> Vec<Row> {
    stock.iter().zip(owned).map(|(stock, owned)| {
        let failed = [("end", stock.outcome.is_some() && stock.outcome == owned.outcome), ("registers", stock.registers == owned.registers), ("effects", stock.effects == owned.effects), ("memory", stock.memory == owned.memory)]
            .into_iter().filter(|(_, holds)| !holds).map(|(name, _)| name).collect();
        let first_effects = (0..stock.effects.len().max(owned.effects.len())).map(|index| (stock.effects.get(index).cloned(), owned.effects.get(index).cloned())).find(|(stock, owned)| stock != owned);
        let first_memory = stock.memory.keys().chain(owned.memory.keys()).map(|address| (*address, stock.memory.get(address).copied(), owned.memory.get(address).copied())).find(|(_, stock, owned)| stock != owned);
        Row { name: owned.name.clone(), stock: stock.measure.clone(), owned: owned.measure.clone(), failed, first_effects, first_memory }
    }).collect()
}

/// Every fault of the unit's executed words that no row notices, and the words no row executes.
fn faults(images: &Images<'_>, stock: &[Observed], executed: &BTreeSet<u32>) -> (usize, Vec<(Fault, Mutation)>, Vec<u32>) {
    let all = images.unit.sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))));
    let (ran, idle): (Vec<_>, Vec<_>) = all.filter_map(|(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).partition(|(_, mutation)| executed.contains(&mutation.address));
    let survives = |mutation| suite(images, Role::Owned, Some(mutation)).is_ok_and(|mutant| compare(stock, &mutant.rows).iter().all(|row| row.failed.is_empty()));
    let missed = std::thread::scope(|scope| {
        let threads: Vec<_> = ran.chunks(ran.len().div_ceil(4).max(1)).map(|faults| scope.spawn(|| faults.iter().copied().filter(|(_, mutation)| survives(*mutation)).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    (ran.len(), missed, idle.into_iter().map(|(_, mutation)| mutation.address).collect())
}

#[derive(Serialize)]
struct Report { parent: String, unit: String, rows: Vec<Row>, stock_not_run: Vec<u32>, faults: usize, missed: Vec<(Fault, Mutation)>, not_run: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("driver-workers-oracle: {error}"); ExitCode::from(2) }
    }
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [parent, unit, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (parent, unit_bytes) = (read(parent)?, read(unit)?);
    if parent.len() < IMAGE4.1 as usize { return Err("the parent is too short".into()); }
    let unit = Elf::parse(&unit_bytes)?;
    if let Some((address, _)) = unit.sections.iter().find(|(from, bytes)| !EXTENTS.iter().any(|(start, end)| from >= start && from + bytes.len() as u32 <= *end)) { return Err(format!("the section at {address:#x} leaves the extents")); }
    let images = Images { parent: &parent, unit: &unit };
    let mut stock = suite(&images, Role::Stock, None).map_err(|error| format!("stock: {error}"))?;
    let mut owned = suite(&images, Role::Owned, None).map_err(|error| format!("owned: {error}"))?;
    let rows = compare(&stock.rows, &owned.rows);
    let passed = rows.len() == stock.rows.len() && rows.iter().all(|row| row.failed.is_empty());
    let ran = &stock.guest.state.get_mut().executed;
    let stock_not_run = EXTENTS.iter().flat_map(|(from, to)| (*from..*to).step_by(4)).filter(|address| !ran.contains(address)).collect();
    let (faults, missed, not_run) = if passed { faults(&images, &stock.rows, &owned.guest.state.get_mut().executed) } else { Default::default() };
    let report = Report { parent: sha256(&parent), unit: sha256(&unit_bytes), rows, stock_not_run, faults, missed, not_run, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
