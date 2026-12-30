//! Compares the in-place start-up phases and kernel wrappers with stock, one call at a time, over a parent image's
//! bytes. The kernel slots are stubs whose results this program supplies.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::bridge::{read, sha256, write};
use linked_unit::{fault, Elf, Fault};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

#[path = "linked_unit.rs"]
mod linked_unit;

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "startup-oracle PARENT_FFBOOT IMAGE4 WRAPPERS_ELF START_ELF OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const CODE: (u32, u32) = (0x40000, 0xbf1a00);
const EXTENTS: [(u32, u32); 8] = [(0x65722c, 0x657384), (0x657384, 0x65744c), (0x65744c, 0x6574b4), (0x69cdf8, 0x69cf84), (0x723ffc, 0x7240c8),
    (0x72503c, 0x725214), (0x725318, 0x725424), (0x725a04, 0x725b54)];
/// The start-up clear's length, which the parent sets.
const CLEAR_LENGTH: (u32, u32) = (0x69ce18, 0x69ce20);
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const RETURN: u32 = 0xe12fff1e;
const PANIC: u32 = 0xef57544e;
const START_UNIT: u32 = 0x24;
const WRAPPER_UNIT: u32 = 0x25;
const TELEMETRY: (u32, u32) = (0x955180, 0x9551a0);

/// Pages of `bx lr`: each core's kernel slots, then the hooks image 4 calls through a word.
const STUBS: u32 = 0x60000000;
const PER_CORE: u32 = 0x2000;
const HOOKS: u32 = STUBS + 2 * PER_CORE;
const END: u32 = HOOKS + 0x1000;
const ROOTS: u32 = 0x60010000;
const STACK: u32 = 0x60040000;
const STUB_BYTES: usize = 0x50000;
const BLOCK: u32 = 0x500000;
const MESSAGE: u32 = 0x501000;
const PAYLOAD: u32 = 0x502000;
const HANDLES: u32 = 0x503000;
const FOUND: u32 = 0x504000;
const SERIAL: u32 = 0x9c2804;
const CAPACITIES: u32 = 0xa0fa50;
const PRELOADED: u32 = 0x657184;
const CREATE: u32 = 0x725dd8;
const CLEAN: u32 = 0x42634;
/// Retained services both roles call, replaced by a return, and how many arguments each reads.
const SERVICES: [(u32, usize); 4] = [(PRELOADED, 0), (CREATE, 0), (CLEAN, 2), (0x41a34, 3)];

/// Loader A's fatal stop, where stock's division by zero ends.
const FATAL_STOP: u32 = 0x43604;

const TICK_TIMER: u32 = 0xfff91000;
const RELOAD: u32 = 30_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect {
    Slot { core: u32, offset: u32, arguments: Vec<u32> },
    Service { entry: u32, arguments: Vec<u32> },
    /// A task's number, name, priority, stack, entry and argument. Stock leaves the seventh word unset.
    Create([u32; 6]),
    Hook { entry: u32, argument: u32 },
}

/// The tick timer, driven by the cycles that instructions and device reads cost.
#[derive(Clone, Copy, Default)]
struct Timer { start: u32, cycles: u64, per_count: u64, per_read: u64, held: Option<(u32, u64)>, reads: u32, still: bool }
impl Timer {
    fn count(&self) -> u32 {
        if self.still { return self.start; }
        ((u64::from(self.start) + self.cycles / self.per_count) % u64::from(RELOAD + 1)) as u32
    }
}

struct State {
    core: u32,
    handler: bool,
    preloaded: bool,
    entered: usize,
    lowest: u32,
    effects: Vec<Effect>,
    executed: BTreeSet<u32>,
    /// The slot whose next call answers with this status.
    answer: Option<(u32, i32)>,
    /// The task whose creation is refused, with the status.
    refused: Option<(u32, i32)>,
    halted: Option<(u32, u32)>,
    timer: Timer,
    reload: u32,
    /// Written RAM as ranges, in the order of the stores.
    written: Vec<(u32, u32)>,
    failure: Option<String>,
}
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

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.failure = Some(error); let _ = cpu.stop(); }
}

unsafe fn memory(access: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let address = address as u32;
    if access == Access::Read {
        if address & !7 != TICK_TIMER { return; }
        let timer = &mut state.timer;
        timer.reads += 1;
        if let Some((_, cycles)) = timer.held.filter(|(read, _)| *read == timer.reads) { timer.cycles += cycles; }
        timer.cycles += timer.per_read;
        if let Err(error) = cpu.write_memory(u64::from(TICK_TIMER), &timer.count().to_le_bytes()) { state.failure = Some(error.to_string()); }
        return;
    }
    let (from, to) = (address & !ALIAS, (address & !ALIAS) + bytes as u32);
    if to as usize > RAM_BYTES || (from >= TELEMETRY.0 && to <= TELEMETRY.1) { return; }
    match state.written.last_mut() {
        Some(last) if last.1 == from => last.1 = to,
        Some(last) if last.0 <= from && to <= last.1 => {}
        _ => state.written.push((from, to)),
    }
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    if matches!(pc, END | FATAL_STOP) { return cpu.stop(); }
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    state.entered += 1;
    state.timer.cycles += 1;
    state.lowest = state.lowest.min(argument(13)?);
    if pc >= HOOKS && pc < END {
        state.effects.push(Effect::Hook { entry: pc, argument: argument(0)? });
        return Ok(());
    }
    if (STUBS..HOOKS).contains(&pc) {
        let (core, offset) = ((pc - STUBS) / PER_CORE, (pc - STUBS) % PER_CORE);
        let result = match offset {
            0x1618 => state.core,
            0x148 => u32::from(state.handler),
            _ => match state.answer.take_if(|(slot, _)| *slot == offset) { Some((_, status)) => status as u32, None => 0 },
        };
        let arguments = match offset {
            0x1618 | 0x148 => Vec::new(),
            0x170 | 0xc8 => {
                if result == 0 { cpu.write_memory(u64::from(argument(1)?), &(BLOCK | ALIAS).to_le_bytes())?; }
                // The second argument is a word on the caller's own stack.
                if offset == 0xc8 { vec![argument(0)?, argument(2)?] } else { vec![argument(0)?] }
            }
            0xac | 0xb0 => [vec![argument(0)?, argument(1)?], words(cpu, BLOCK + 4, 6)?].concat(),
            _ => vec![argument(0)?, argument(1)?],
        };
        state.effects.push(Effect::Slot { core, offset, arguments });
        return set(cpu, arm::CORE[0], result);
    }
    state.executed.insert(pc);
    if words(cpu, pc, 1)? == [PANIC] {
        state.halted = Some((argument(0)?, argument(1)?));
        return cpu.stop();
    }
    if let Some((_, count)) = SERVICES.iter().find(|(entry, _)| *entry == pc) {
        let mut result = 0;
        if pc == CREATE {
            let task: [u32; 6] = words(cpu, argument(0)?, 6)?.try_into().unwrap();
            // Before a kernel runs, its start call answers -25 for a task it created.
            result = state.refused.filter(|(refused, _)| *refused == task[0]).map_or(-25, |(_, status)| status) as u32;
            state.effects.push(Effect::Create(task));
        } else {
            if pc == PRELOADED { result = u32::from(state.preloaded); }
            state.effects.push(Effect::Service { entry: pc, arguments: (0..*count).map(argument).collect::<Result<_>>()? });
        }
        return set(cpu, arm::CORE[0], result);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
struct Images<'a> { parent: &'a [u8], units: [&'a Elf; 2] }

#[derive(Clone, Serialize)]
struct Measure { result: u32, instructions: usize, stack: u32 }
#[derive(Clone, PartialEq, Eq)]
struct Seen { result: Option<u32>, effects: Vec<Effect>, memory: Vec<(u32, Vec<u8>)>, halted: Option<(u32, u32)> }

fn merged(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (from, to) in ranges {
        match merged.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    merged
}

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(STUBS), STUB_BYTES, 7)?;
        cpu.map_zeroed(u64::from(TICK_TIMER), 0x1000, 3)?;
        let at = |address: u32, bytes: &[u8]| cpu.write_memory(u64::from(address), bytes);
        let put = |address: u32, words: &[u32]| at(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        at(CODE.0, &images.parent[CODE.0 as usize..CODE.1 as usize])?;
        if role == Role::Owned {
            for (from, to) in EXTENTS { put(from, &vec![UNDEFINED; ((to - from) / 4) as usize])?; }
            for (address, bytes) in images.units.iter().flat_map(|unit| &unit.sections) { at(*address, bytes)?; }
        }
        for (service, _) in SERVICES { put(service, &[RETURN])?; }
        if let Some(mutation) = mutation { put(mutation.address, &[mutation.word])?; }
        put(STUBS, &vec![RETURN; ((END - STUBS) / 4) as usize])?;
        for core in 0..2 { put(ROOTS + PER_CORE * core, &(0..0x1628 / 4).map(|slot| STUBS + PER_CORE * core + 4 * slot).collect::<Vec<_>>())?; }
        for (index, word) in [0x89ea94, 0x89ea8c].into_iter().enumerate() { put(word, &[HOOKS + 4 * index as u32])?; }
        put(0x96bd20, &[ROOTS, ROOTS + PER_CORE])?;
        // Where each loader publishes its interface table.
        put(0x40010, &[ROOTS])?;
        put(0xd0010, &[ROOTS + PER_CORE])?;
        put(CAPACITIES, &[32; 120])?;
        let state = Box::new(UnsafeCell::new(State { core: 0, handler: false, preloaded: false, entered: 0, lowest: u32::MAX, effects: Vec::new(), executed: BTreeSet::new(),
            answer: None, refused: None, halted: None, timer: Timer { per_count: 100, ..Timer::default() }, reload: RELOAD, written: Vec::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data: *mut c_void = (&raw mut *context).cast();
        unsafe { cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: memory, data, read: true, write: true, range: HookRange::All }])? };
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
    fn state(&mut self) -> &mut State { self.state.get_mut() }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> {
        Ok(self.cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?)
    }

    /// `None` when the call does not return within `LIMIT` instructions.
    fn call(&mut self, entry: u32, arguments: [u32; 4]) -> Result<Option<Measure>> {
        let state = self.state();
        (state.entered, state.lowest, state.halted) = (0, u32::MAX, None);
        state.effects.clear();
        state.written.clear();
        (state.timer.cycles, state.timer.reads) = (0, 0);
        let (count, reload) = (state.timer.count(), state.reload);
        self.put(TICK_TIMER, &[count, reload])?;
        set(&*self.cpu, arm::CPSR, 0x13)?;
        for (index, value) in arguments.into_iter().enumerate() { set(&*self.cpu, arm::CORE[index], value)?; }
        self.put(STACK - 0x1000, &[0xa5a5a5a5; 0x400])?;
        set(&*self.cpu, arm::CORE[13], STACK)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        let exit = self.cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 60_000_000, instructions: Some(LIMIT) });
        if let Some(failure) = self.state().failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if self.state().halted.is_none() && get(&*self.cpu, arm::PC)? != END { return Ok(None); }
        let result = get(&*self.cpu, arm::CORE[0])?;
        let state = self.state();
        Ok(Some(Measure { result, instructions: state.entered, stack: STACK.saturating_sub(state.lowest) }))
    }
    fn seen(&mut self, result: Option<u32>) -> Result<Seen> {
        let ranges = merged(self.state().written.clone());
        let mut memory = Vec::new();
        for (from, to) in ranges {
            let mut bytes = vec![0; (to - from) as usize];
            self.cpu.read_memory(u64::from(from), &mut bytes)?;
            memory.push((from, bytes));
        }
        let state = self.state();
        Ok(Seen { result, effects: state.effects.clone(), memory, halted: state.halted })
    }
}

struct Observed { name: String, measure: Option<Measure>, seen: Seen, telemetry: Vec<u32>, ends: Ends }
/// How our end differs from stock's by design.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends { Same, Stops { unit: u32, line: u32 } }

struct Suite<'a> { guest: Guest, images: &'a Images<'a>, role: Role, rows: Vec<Observed> }
const LIMIT: usize = 4_000_000;
/// Its callers do not read r0.
const DELAY: u32 = 0x723ffc;

impl Suite<'_> {
    fn row(&mut self, name: impl Into<String>, entry: u32, arguments: [u32; 4]) -> Result<()> { self.ends(name, entry, arguments, Ends::Same) }
    fn ends(&mut self, name: impl Into<String>, entry: u32, arguments: [u32; 4], ends: Ends) -> Result<()> {
        let measure = self.guest.call(entry, arguments)?;
        let seen = self.guest.seen(measure.as_ref().filter(|_| entry != DELAY).map(|measure| measure.result))?;
        let telemetry = words(&*self.guest.cpu, TELEMETRY.0, 8)?;
        self.rows.push(Observed { name: name.into(), measure, seen, telemetry, ends });
        Ok(())
    }

    fn messages(&mut self) -> Result<()> {
        const SEND: u32 = 0x72503c;
        const RECEIVE: u32 = 0x725318;
        let payload: Vec<u32> = (0..8).map(|word| 0x11223344 + word).collect();
        for core in 0..2 {
            for handler in [false, true] {
                (self.guest.state().core, self.guest.state().handler) = (core, handler);
                for bytes in [0, 4, 7, 24, 25, 0xffff_ffff] {
                    self.guest.put(MESSAGE, &[0x0b2b_1612, bytes, PAYLOAD])?;
                    self.guest.put(PAYLOAD, &payload)?;
                    self.row(format!("send {bytes} B, core {core}, handler {handler}"), SEND, [43, MESSAGE, 0, 0])?;
                }
                self.guest.put(MESSAGE, &[0x0b2b_1612, 8, PAYLOAD])?;
                for (slot, status) in [(0x170, -50), (0x170, -28), (if handler { 0xb0 } else { 0xac }, -50), (if handler { 0xb0 } else { 0xac }, -35)] {
                    self.guest.state().answer = Some((slot, status));
                    self.row(format!("send, slot {slot:#x} answers {status}, core {core}"), SEND, [98, MESSAGE, 0, 0])?;
                }
            }
            self.guest.state().handler = false;
            for bytes in [0, 4, 24] {
                self.guest.put(BLOCK, &[[0, 0x0c62_7208, bytes].as_slice(), &payload].concat())?;
                self.guest.put(MESSAGE, &[0xffff_ffff, 0xffff_ffff, PAYLOAD])?;
                self.row(format!("receive {bytes} B, core {core}"), RECEIVE, [1, MESSAGE, 0xffff_ffff, 0])?;
            }
            for status in [-50, -28] {
                self.guest.state().answer = Some((0xc8, status));
                self.row(format!("receive answers {status}, core {core}"), RECEIVE, [98, MESSAGE, 25, 0])?;
            }
        }
        self.guest.state().core = 0;
        Ok(())
    }

    fn handles(&mut self) -> Result<()> {
        const ALLOCATE: u32 = 0x65722c;
        const FIND: u32 = 0x657384;
        const RELEASE: u32 = 0x65744c;
        for (name, serial, table, index) in [("first", 0, [0, 0, 0, 0], 0), ("taken entry", 5, [0, 9, 0, 0], 1), ("index at the end", 5, [0; 4], 4), ("index past the end", 5, [0; 4], 0xffff_ffff),
            ("serial in use", 6, [7, 8, 0, 9], 2), ("serial wraps", 0xffff_ffff, [0; 4], 3), ("serial wraps onto one in use", 0xffff_ffff, [1, 0, 0, 0], 3), ("last entry holds the serial", 1, [0, 0, 0, 2], 0)] {
            self.guest.put(SERIAL, &[serial])?;
            self.guest.put(HANDLES, &table)?;
            self.row(format!("allocate, {name}"), ALLOCATE, [index, 4, HANDLES, 0])?;
        }
        self.guest.put(HANDLES, &[7, 0, 9, 0xffff_ffff])?;
        for (handle, length) in [(7, 4), (9, 4), (0xffff_ffff, 4), (8, 4), (0, 4), (9, 2), (7, 0)] {
            self.guest.put(FOUND, &[0x5555_5555])?;
            self.row(format!("find {handle:#x} in {length}"), FIND, [handle, length, HANDLES, FOUND])?;
        }
        for (index, length) in [(0, 4), (1, 4), (3, 4), (4, 4), (0xffff_ffff, 4), (0, 0)] { self.row(format!("release {index:#x} in {length}"), RELEASE, [index, length, HANDLES, 0])?; }
        Ok(())
    }

    fn delay_ends(&mut self) -> Result<()> {
        for (microseconds, start) in [(0, 5), (3, 5), (3, RELOAD - 4), (250, RELOAD - 300)] {
            self.guest.state().timer.start = start;
            self.row(format!("delay {microseconds} us from {start}"), DELAY, [microseconds, 0, 0, 0])?;
        }
        self.guest.state().timer.still = true;
        self.ends("delay, timer still", DELAY, [1, 0, 0, 0], Ends::Stops { unit: WRAPPER_UNIT, line: 1000 })?;
        self.guest.state().timer.still = false;
        self.guest.state().reload = 0;
        self.ends("delay, timer not set", DELAY, [1, 0, 0, 0], Ends::Stops { unit: WRAPPER_UNIT, line: 2000 })?;
        self.guest.state().reload = RELOAD;
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        const PHASE: u32 = 0x69cdf8;
        for (name, preloaded) in [("the loader already cleared", false), ("the clear is ours", true)] {
            self.guest.state().preloaded = preloaded;
            let pattern = vec![0xa5a5_a5a5; (0x1000000 - 0x8a0000) / 4];
            let held = [(0x89ea8c, 3), (0x96bd20, 2)].map(|(at, count)| words(&*self.guest.cpu, at, count).map(|words| (at, words)));
            let code = 0xaca400..CODE.1;
            self.guest.put(0x8a0000, &pattern[..((code.start - 0x8a0000) / 4) as usize])?;
            for held in held { let (at, words) = held?; self.guest.put(at, &words)?; }
            self.row(format!("phase 0, {name}"), PHASE, [0; 4])?;
        }
        self.guest.state().preloaded = false;
        for phase in 1..=5 { self.row(format!("phase {phase}"), PHASE, [phase, 0, 0, 0])?; }
        let counters = words(&*self.guest.cpu, TELEMETRY.0, 3)?;
        if self.role == Role::Owned && counters != [3, 1, 0] { return Err(format!("the start counters are {counters:x?}")); }
        // Every other answer of `create` before a kernel runs: no room for the stack, the stack in use, the task exists.
        for status in [-33, -18, -41] {
            for (task, phase) in [(104, 1), (102, 3), (103, 4), (93, 4)] {
                self.guest.state().refused = Some((task, status));
                self.row(format!("phase {phase}, Task {task} answers {status}"), PHASE, [phase, 0, 0, 0])?;
            }
        }
        self.guest.state().refused = None;
        self.guest.put(0x7caf3c, &[2])?;
        self.ends("phase 0, interface version 2", PHASE, [0; 4], Ends::Stops { unit: START_UNIT, line: 5002 })?;
        self.guest.put(0x7caf3c, &[3])
    }
}

fn suite<'a>(images: &'a Images<'a>, role: Role, mutation: Option<Mutation>) -> Result<Suite<'a>> {
    let mut suite = Suite { guest: Guest::open(images, role, mutation)?, images, role, rows: Vec::new() };
    suite.messages()?;
    suite.handles()?;
    suite.delay_ends()?;
    suite.start()?;
    Ok(suite)
}

#[derive(Serialize)]
struct Row { name: String, stock: Option<Measure>, owned: Option<Measure>, equal: bool, differs: Vec<&'static str>, first_effects: Option<(Option<Effect>, Option<Effect>)>, first_memory: Option<(u32, u32)>, telemetry: Vec<u32> }

/// Stock's effects with the whole-cache clean our phase 0 adds before the install.
fn with_clean(name: &str, mut effects: Vec<Effect>) -> Vec<Effect> {
    if name.starts_with("phase 0") && let Some(at) = effects.iter().position(|effect| matches!(effect, Effect::Service { entry: CLEAN, .. })) {
        effects.insert(at, Effect::Service { entry: CLEAN, arguments: vec![0, 0] });
    }
    effects
}

fn compare(stock: &[Observed], owned: &[Observed]) -> Vec<Row> {
    stock.iter().zip(owned).map(|(before, after)| {
        let (stock_effects, effects) = (with_clean(&before.name, before.seen.effects.clone()), &after.seen.effects);
        let fields = [("result", before.seen.result == after.seen.result), ("effects", stock_effects == *effects), ("memory", before.seen.memory == after.seen.memory), ("halted", after.seen.halted.is_none())];
        let equal = match before.ends {
            Ends::Same => before.measure.is_some() && fields.iter().all(|(_, same)| *same),
            Ends::Stops { unit, line } => after.seen.halted == Some((unit, line)) && stock_effects.starts_with(effects),
        };
        let first_effects = (0..stock_effects.len().max(effects.len())).map(|index| (stock_effects.get(index).cloned(), effects.get(index).cloned())).find(|(stock, owned)| stock != owned);
        let first_memory = before.seen.memory.iter().zip(&after.seen.memory).find(|(stock, owned)| stock != owned).map(|(stock, owned)| {
            if (stock.0, stock.1.len()) != (owned.0, owned.1.len()) { return (stock.0, owned.0); }
            let at = stock.0 + stock.1.iter().zip(&owned.1).position(|(stock, owned)| stock != owned).unwrap_or(0) as u32;
            (at, at)
        });
        Row { name: before.name.clone(), stock: before.measure.clone(), owned: after.measure.clone(), equal, differs: fields.into_iter().filter(|(_, same)| !same).map(|(field, _)| field).collect(),
            first_effects, first_memory, telemetry: after.telemetry.clone() }
    }).collect()
}

/// What a device read costs, in CPU cycles, against one cycle for an instruction. The body's figure is not known.
const READ_COSTS: [u64; 4] = [0, 20, 60, 150];
/// CPU cycles in one timer count.
const PER_COUNT: u64 = 100;

#[derive(Serialize)]
struct Delays { read_cost: u64, calls: usize, shorter: usize, least_margin: i64, greatest_margin: i64, first_shorter: Option<(u32, u32, bool)> }
/// Our delays from entry to return against stock's undisturbed ones, from every timer position near its wrap and four
/// elsewhere.
fn delays(images: &Images<'_>) -> Result<Vec<Delays>> {
    let mut guests = [Guest::open(images, Role::Stock, None)?, Guest::open(images, Role::Owned, None)?];
    let positions: Vec<u32> = (RELOAD - 40..=RELOAD).chain(0..8).chain([100, 7_500, 15_000, 29_000]).collect();
    let mut reports = Vec::new();
    for read_cost in READ_COSTS {
        let mut report = Delays { read_cost, calls: 0, shorter: 0, least_margin: i64::MAX, greatest_margin: i64::MIN, first_shorter: None };
        for microseconds in [0, 1, 2, 3, 5, 10, 25, 100, 250] {
            for start in &positions {
                let mut lasts = |role: usize, held| -> Result<i64> {
                    let guest = &mut guests[role];
                    guest.state().timer = Timer { start: *start, per_count: PER_COUNT, per_read: read_cost, held, ..Timer::default() };
                    guest.call(DELAY, [microseconds, 0, 0, 0])?.ok_or("a delay did not return")?;
                    Ok(guest.state().timer.cycles as i64)
                };
                let stock = lasts(0, None)?;
                // The task runs on, or is held off for 5 ms at its third read.
                for held in [false, true] {
                    let margin = lasts(1, held.then_some((3, 15_000 * PER_COUNT)))? - stock;
                    report.calls += 1;
                    report.least_margin = report.least_margin.min(margin);
                    report.greatest_margin = report.greatest_margin.max(margin);
                    if margin < 0 {
                        report.shorter += 1;
                        report.first_shorter.get_or_insert((microseconds, *start, held));
                    }
                }
            }
        }
        reports.push(report);
    }
    Ok(reports)
}

fn mutations(suite: &Suite<'_>) -> Vec<(Fault, Mutation)> {
    let executed = unsafe { &(*suite.guest.state.get()).executed };
    suite.images.units.iter().flat_map(|unit| &unit.sections)
        .flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
        .filter(|(address, _)| executed.contains(address))
        .filter_map(|(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word })))
        .collect()
}
/// Those of `faults` under which no row differs from stock and no telemetry word from the unaltered units'.
fn survivors(images: &Images<'_>, stock: &[Observed], owned: &[Observed], faults: &[(Fault, Mutation)]) -> Vec<(Fault, Mutation)> {
    let survives = |mutation| suite(images, Role::Owned, Some(mutation)).is_ok_and(|mutant| {
        compare(stock, &mutant.rows).iter().all(|row| row.equal) && mutant.rows.iter().zip(owned).all(|(mutant, owned)| mutant.telemetry == owned.telemetry)
    });
    let share = faults.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    std::thread::scope(|scope| {
        let threads: Vec<_> = faults.chunks(share).map(|faults| scope.spawn(|| faults.iter().copied().filter(|(_, mutation)| survives(*mutation)).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    })
}

#[derive(Serialize)]
struct Report { parent: String, wrappers: String, start: String, rows: Vec<Row>, delays: Vec<Delays>, deepest: BTreeMap<String, (u32, u32)>, faults: usize, missed: Vec<(Fault, Mutation)>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("startup-oracle: {error}"); ExitCode::from(2) }
    }
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [parent, image4, wrappers, start, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (parent, image4, wrappers_bytes, start_bytes) = (read(parent)?, read(image4)?, read(wrappers)?, read(start)?);
    if parent.len() < CODE.1 as usize { return Err("the parent does not reach image 5".into()); }
    for (from, to) in EXTENTS {
        for at in (from..to).filter(|at| !(CLEAR_LENGTH.0..CLEAR_LENGTH.1).contains(at)) {
            if parent[at as usize] != image4[(at - IMAGE4) as usize] { return Err(format!("the parent is not stock at {at:#x}")); }
        }
    }
    let units = [Elf::parse(&wrappers_bytes)?, Elf::parse(&start_bytes)?];
    let mut spans: Vec<_> = units.iter().flat_map(|unit| &unit.sections).map(|(at, bytes)| (*at, at + bytes.len() as u32)).collect();
    spans.sort_unstable();
    if let Some((at, _)) = spans.iter().find(|(from, to)| !EXTENTS.iter().any(|(start, end)| start <= from && to <= end)) { return Err(format!("a unit leaves its extents at {at:#x}")); }
    if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) { return Err("the units overlap".into()); }
    let images = Images { parent: &parent, units: [&units[0], &units[1]] };
    let (stock, owned) = (suite(&images, Role::Stock, None)?, suite(&images, Role::Owned, None)?);
    let trials = mutations(&owned);
    let missed = survivors(&images, &stock.rows, &owned.rows, &trials);
    let rows = compare(&stock.rows, &owned.rows);
    let delays = delays(&images)?;
    let mut deepest: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for row in &rows {
        let entry = deepest.entry(row.name.split([',', ' ']).next().unwrap_or_default().to_owned()).or_default();
        *entry = (entry.0.max(row.stock.as_ref().map_or(0, |measure| measure.stack)), entry.1.max(row.owned.as_ref().map_or(0, |measure| measure.stack)));
    }
    let passed = rows.iter().all(|row| row.equal) && delays.iter().all(|delays| delays.shorter == 0);
    let report = Report { parent: sha256(&parent), wrappers: sha256(&wrappers_bytes), start: sha256(&start_bytes), rows, delays, deepest, faults: trials.len(), missed, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
