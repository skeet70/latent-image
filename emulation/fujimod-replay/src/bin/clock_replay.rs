//! Runs stock's clock unit and, given a link, the owned one over the same calls: every register store, result and handle
//! must be stock's. Without an answer from the AV clock the owned one runs alone. `faults` breaks one word at a time of the owned link.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, state_differences, words}};
use serde::{Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "clock-replay IMAGE4 LINK_ELF|- RECORDING_DIR|- OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const UNIT: [(u32, u32); 1] = [(0x649624, 0x64a614)];
const RETURN: u32 = 0xe12fff1e;
const HALT: u32 = 0xef57544e;
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const CLOCKS: u32 = 0xfff88000;
const AV_CLOCK: usize = 0x48 / 4;
const TIMER: u32 = 0xfff91000;
const TIMER_RELOAD: u32 = 30_000;
const TIMER_STEP: u32 = 211;
/// The owned unit's limit, 100 ms.
const AV_WAIT: u32 = 300_000;
/// The handle allocator's counter, which other drivers advance too.
const LAST_HANDLE: u32 = 0x9c2804;
const KEEP_GATES_OPEN: (u32, u32) = (0x89e810, 0x19790515);
const STATE: (u32, usize) = (0x9c1e30, 0x814);
const END: u32 = 0x60000000;
const OUTPUT: u32 = 0x60001000;
const STACK: u32 = 0x60020000;

const START: u32 = 0x649624;
const PERFORMANCE: u32 = 0x64982c;
const PERFORMANCE_LIMIT: u32 = 0x649988;
const LEVEL: u32 = 0x6499d0;
const AV: u32 = 0x649ab0;
const OPEN: u32 = 0x649c4c;
const CLOSE: u32 = 0x649ddc;
const LIMIT: u32 = 0x64a010;
/// Where stock's open gate has its new handle in r2.
const OPENED: u32 = 0x649cd8;
const NOT_READY: u32 = -255i32 as u32;
const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
const MASK: u32 = 0x42574;
const UNMASK: u32 = 0x4257c;

/// Polls of the AV clock's register from its request to its answer.
#[derive(Clone, Copy, Debug, Serialize)]
enum Ready { After(u32), Never }
#[derive(Clone, Copy, Debug, Serialize)]
enum Step { Call { entry: u32, arguments: [u32; 3] }, CloseGate(usize), Foreign { word: usize, value: u32 }, KeepGatesOpen, LastHandle(u32), Ready(Ready), StopTimer }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Seen { result: u32, output: u32, stores: Vec<(u32, u32)>, halted: bool }

struct State { registers: [u32; 0x400], ready: Ready, polls: u32, clock: u32, clock_step: u32, stores: Vec<(u32, u32)>, depth: u32, instructions: usize, lowest: u32, executed: BTreeSet<u32>, halted: bool, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State>, base: u32 }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _contexts: Vec<Box<Context>>, _ram: Backing, handles: [u32; 47] }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State, u32) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get(), context.base) }
}
fn fail(cpu: &dyn Cpu, state: &mut State, what: String) { state.failure.get_or_insert(what); let _ = cpu.stop(); }

unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let (cpu, state, base) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("reads {size} bytes of {:#x}", base + offset as u32)); }
    let word = offset as usize / 4;
    if base == TIMER {
        if word == 0 { state.clock = (state.clock + state.clock_step) % TIMER_RELOAD; }
        return u64::from(if word == 0 { state.clock } else { TIMER_RELOAD });
    }
    if state.depth == 0 { fail(cpu, state, format!("reads register {offset:#x} outside the critical section")); }
    if word == AV_CLOCK && state.registers[word] >> 28 & 1 != 0 {
        state.polls += 1;
        if matches!(state.ready, Ready::After(polls) if state.polls > polls) { state.registers[word] |= 1 << 24; }
    }
    u64::from(state.registers[word])
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (cpu, state, base) = unsafe { parts(data) };
    if size != 4 || base != CLOCKS || state.depth == 0 { return fail(cpu, state, format!("stores {size} bytes to {:#x} at depth {}", base + offset as u32, state.depth)); }
    let (word, mut value) = (offset as usize / 4, value as u32);
    if word == AV_CLOCK {
        value &= !(1 << 24);
        if value >> 28 & 1 == 0 || state.registers[word] >> 28 & 1 == 0 { state.polls = 0; } else { value |= state.registers[word] & 1 << 24; }
    }
    state.registers[word] = value;
    state.stores.push((base + offset as u32, value));
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state, _) = unsafe { parts(data) };
    let done = match address as u32 {
        END => cpu.stop(),
        ENTER => { state.depth += 1; set(cpu, arm::CORE[0], 0x50 + state.depth) }
        LEAVE => match get(cpu, arm::CORE[0]) {
            Ok(saved) if state.depth != 0 && saved == 0x50 + state.depth => { state.depth -= 1; Ok(()) }
            _ => Err("leaves a critical section it did not enter last".into()),
        },
        _ => Ok(()),
    };
    if let Err(error) = done { fail(cpu, state, error); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state, _) = unsafe { parts(data) };
    let mut word = [0; 4];
    if cpu.read_memory(address, &mut word).is_ok() && u32::from_le_bytes(word) == HALT { state.halted = true; let _ = cpu.stop(); return; }
    state.instructions += 1;
    state.executed.insert(address as u32);
    match get(cpu, arm::CORE[13]) { Ok(stack) => state.lowest = state.lowest.min(stack), Err(error) => fail(cpu, state, error) }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
#[derive(Clone, Copy)]
struct Images<'a> { stock: &'a [u8], link: Option<&'a [(u32, Vec<u8>)]> }

impl Guest {
    fn open(images: &Images<'_>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { registers: [0; 0x400], ready: Ready::After(0), polls: 0, clock: 0, clock_step: TIMER_STEP, stores: Vec::new(), depth: 0, instructions: 0, lowest: STACK,
            executed: BTreeSet::new(), halted: false, failure: None }));
        let mut contexts: Vec<Box<Context>> = [0, CLOCKS, TIMER].into_iter().map(|base| Box::new(Context { cpu: &raw const *cpu, state: &raw const *state, base })).collect();
        let stubs = [ENTER, LEAVE, MASK, UNMASK, END];
        for context in &mut contexts {
            let data = (&raw mut **context).cast();
            unsafe {
                if context.base != 0 { cpu.map_mmio(u64::from(context.base), 0x1000, Mmio { read: load, write: store, data })?; continue; }
                for at in stubs.map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
                for (start, end) in UNIT { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?; }
            }
        }
        cpu.write_memory(u64::from(IMAGE4), images.stock)?;
        if let Some(sections) = images.link {
            for (start, end) in UNIT { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        for at in stubs { put(&*cpu, at, &[RETURN])?; }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _contexts: contexts, _ram: ram, handles: [0; 47] })
    }

    /// What the state's RAM holds before the start is not the unit's to rely on.
    fn reset(&mut self) -> Result<()> {
        put(&*self.cpu, STATE.0, &vec![0xa5a5a5a5; STATE.1 / 4])?;
        put(&*self.cpu, KEEP_GATES_OPEN.0, &[0])?;
        put(&*self.cpu, LAST_HANDLE, &[0])?;
        let state = self.state.get_mut();
        for (index, register) in state.registers.iter_mut().enumerate() { *register = if index == AV_CLOCK { 0x0023_0000 } else { 0x9e37_79b9u32.wrapping_mul(index as u32 + 1) }; }
        (state.ready, state.polls, state.clock, state.clock_step) = (Ready::After(3), 0, 29_500, TIMER_STEP);
        self.handles = [0; 47];
        Ok(())
    }

    fn run(&mut self, step: Step) -> Result<Seen> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        state.stores.clear();
        (state.halted, state.depth) = (false, 0);
        let nothing = Seen { result: 0, output: 0, stores: Vec::new(), halted: false };
        let (entry, arguments) = match step {
            Step::Call { entry, arguments } => (entry, arguments),
            Step::CloseGate(gate) => (CLOSE, [self.handles[gate], 0, 0]),
            Step::Foreign { word, value } => { state.registers[word] ^= value; return Ok(nothing); }
            Step::KeepGatesOpen => { put(cpu, KEEP_GATES_OPEN.0, &[KEEP_GATES_OPEN.1])?; return Ok(nothing); }
            Step::LastHandle(handle) => { put(cpu, LAST_HANDLE, &[handle])?; return Ok(nothing); }
            Step::Ready(ready) => { state.ready = ready; return Ok(nothing); }
            Step::StopTimer => { state.clock_step = 0; return Ok(nothing); }
        };
        put(cpu, OUTPUT, &[0x5a5a5a5a])?;
        set(cpu, arm::CPSR, 0x13)?;
        for (index, value) in arguments.into_iter().enumerate() { set(cpu, arm::CORE[index], value)?; }
        for register in 4..12 { set(cpu, arm::CORE[register], 0x4b00 + register as u32)?; }
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(400_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        let at = get(cpu, arm::PC)?;
        if !state.halted && at != END { return Err(format!("stops at {at:#x}")); }
        if state.depth != 0 { return Err("ends inside a critical section".into()); }
        if !state.halted {
            for register in 4..12 { if get(cpu, arm::CORE[register])? != 0x4b00 + register as u32 { return Err(format!("changes r{register}")); } }
            if get(cpu, arm::CORE[13])? != STACK { return Err("moves the stack".into()); }
        }
        // Stock's start leaves a loop counter in r0.
        let result = if entry == START { 0 } else { get(cpu, arm::CORE[0])? };
        let seen = Seen { result: if state.halted { 0 } else { result }, output: words(cpu, OUTPUT, 4)?[0], stores: std::mem::take(&mut state.stores), halted: state.halted };
        if entry == OPEN && seen.result == 0 { self.handles[arguments[0] as usize] = seen.output; }
        Ok(seen)
    }
}

struct Scenario { name: String, steps: Vec<Step> }
fn call(entry: u32, arguments: [u32; 3]) -> Step { Step::Call { entry, arguments } }
fn random(seed: &mut u64) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 16) as u32
}
fn walk(seed: u64) -> Scenario {
    let mut state = seed.wrapping_mul(0x9e3779b97f4a7c15) | 1;
    let mut next = |bound: u32| random(&mut state) % bound;
    let mut steps = vec![call(START, [0; 3])];
    for _ in 0..400 {
        steps.push(match next(24) {
            0..=5 => { let clock = next(10); call(LEVEL, [clock << 8 | next(20), next(38), next(13)]) }
            6 => { let clock = next(3); call(LEVEL, [clock << 8, next(3), next(12)]) }
            7..=11 => call(OPEN, [next(48), OUTPUT, 0]),
            12..=16 => Step::CloseGate(next(47) as usize),
            17 => call(CLOSE, [next(60), 0, 0]),
            18 => call(PERFORMANCE, [next(20), next(10), 0]),
            19 => call(LIMIT, [next(11), next(13), 0]),
            20 | 21 => call(AV, [next(2), next(3), 0]),
            22 => Step::Foreign { word: [8, 9, 10, 11, 12][next(5) as usize], value: next(u32::MAX) },
            _ => match next(8) { 0 => Step::LastHandle([0, 5, u32::MAX - 1, u32::MAX][next(4) as usize]), 1 if next(4) == 0 => Step::KeepGatesOpen, 2 => call(PERFORMANCE_LIMIT, [OUTPUT, 0, 0]), 3 => call(START, [0; 3]), _ => Step::Ready(Ready::After(next(9))) },
        });
    }
    Scenario { name: format!("walk {seed}"), steps }
}
fn scenarios() -> Vec<Scenario> {
    let started = |name: String, rest: Vec<Step>| Scenario { name, steps: std::iter::once(call(START, [0; 3])).chain(rest).collect() };
    let mut all: Vec<_> = (1..=100).map(walk).collect();
    for clock in 0..10 {
        let mut steps = Vec::new();
        for requester in 0..37 { for level in (0..12).chain([0]) { steps.push(call(LEVEL, [clock << 8 | requester % 19, requester, level])); } }
        for limit in 0..12 { for level in 0..12 { steps.push(call(LIMIT, [clock, limit, 0])); steps.push(call(LEVEL, [clock << 8, 5, level])); } }
        all.push(started(format!("every level of clock {clock}"), steps));
    }
    let pairs = (0..47).map(|first| {
        let steps = (0..47).flat_map(|second| [call(OPEN, [first, OUTPUT, 0]), call(OPEN, [second, OUTPUT, 0]), Step::CloseGate(first as usize), Step::CloseGate(second as usize), Step::CloseGate(second as usize)]);
        started(format!("gate {first} with every other"), steps.collect())
    });
    all.extend(pairs);
    for polls in [0, 1, 3, 40] {
        let steps = (0..256u32).flat_map(|moves| (0..4).map(move |place| { let bits = moves >> (2 * place) & 3; call(AV, [bits & 1, bits >> 1, 0]) }));
        all.push(started(format!("the AV clock's users, ready after {polls} polls"), std::iter::once(Step::Ready(Ready::After(polls))).chain(steps).collect()));
    }
    let performance = (0..20).flat_map(|user| (0..10).chain([0, 3]).map(move |level| call(PERFORMANCE, [user, level, 0]))).chain((0..19).map(|user| call(PERFORMANCE, [user, 0, 0])));
    all.push(started("every performance request".into(), performance.collect()));
    all
}

/// The owned unit alone: stock would wait here for ever. The steps, what each must do, and the telemetry after it.
fn not_ready() -> Vec<Vec<(Step, Seen, [u32; 6])>> {
    let seen = |result, stores: &[u32], halted| Seen { result, output: 0x5a5a5a5a, stores: stores.iter().map(|value| (CLOCKS + 4 * AV_CLOCK as u32, *value)).collect(), halted };
    let nothing = || Seen { result: 0, output: 0, stores: Vec::new(), halted: false };
    let (on, off) = (0x1023_0000, 0x0023_0000);
    // A wait's last poll is the first after `AV_WAIT` counts, of which each look at the timer gains `TIMER_STEP`.
    let looks = AV_WAIT.div_ceil(TIMER_STEP);
    let telemetry = |waits, failed: bool, sensor, display| [0x314b4c43, waits, if failed { looks * TIMER_STEP } else { 0 }, if failed { looks + 1 } else { u32::from(waits != 0) }, sensor, display];
    let start = || (call(START, [0; 3]), seen(0, &[], false), telemetry(0, false, 0, 0));
    let refused = vec![start(), (call(AV, [2, 1, 0]), seen(0, &[], true), telemetry(0, false, 0, 0))];
    let stopped = vec![
        start(),
        (Step::Ready(Ready::Never), nothing(), telemetry(0, false, 0, 0)),
        (Step::StopTimer, nothing(), telemetry(0, false, 0, 0)),
        (call(AV, [0, 1, 0]), seen(NOT_READY, &[on, off], false), [0x314b4c43, 1, 0, 1_001, 1, 0]),
    ];
    let never = vec![
        start(),
        (Step::Ready(Ready::After(0)), nothing(), telemetry(0, false, 0, 0)),
        (call(AV, [1, 1, 0]), seen(0, &[on], false), telemetry(1, false, 0, 0)),
        (call(AV, [1, 0, 0]), seen(0, &[off], false), telemetry(1, false, 0, 0)),
        (Step::Ready(Ready::Never), nothing(), telemetry(1, false, 0, 0)),
        (call(AV, [0, 1, 0]), seen(NOT_READY, &[on, off], false), telemetry(2, true, 1, 0)),
        (call(AV, [0, 1, 0]), seen(NOT_READY, &[on, off], false), telemetry(3, true, 2, 0)),
        (Step::Ready(Ready::After(5)), nothing(), telemetry(3, true, 2, 0)),
        // The sensor's request is gone, so the display's is the last.
        (call(AV, [1, 1, 0]), seen(0, &[on], false), telemetry(4, true, 2, 0)),
        (call(AV, [1, 0, 0]), seen(0, &[off], false), telemetry(4, true, 2, 0)),
        (Step::Ready(Ready::Never), nothing(), telemetry(4, true, 2, 0)),
        (call(AV, [1, 1, 0]), seen(0, &[on, off], true), telemetry(5, true, 2, 1)),
    ];
    vec![never, stopped, refused]
}

#[derive(Default, Serialize)]
struct Cost { calls: usize, instructions: usize, longest: usize, stack: u32 }
#[derive(Default, Serialize)]
struct Costs(std::collections::BTreeMap<u32, Cost>);
impl Costs {
    fn charge(&mut self, guest: &mut Guest, step: Step) {
        let entry = match step { Step::Call { entry, .. } => entry, Step::CloseGate(_) => CLOSE, _ => return };
        let state = guest.state.get_mut();
        let cost = self.0.entry(entry).or_default();
        cost.calls += 1;
        cost.instructions += state.instructions;
        cost.longest = cost.longest.max(state.instructions);
        cost.stack = cost.stack.max(STACK - state.lowest);
        (state.instructions, state.lowest) = (0, STACK);
    }
}

#[derive(Deserialize)]
struct Row { cpu: usize, pc: u32, address: u32, write: bool, value: u32 }
#[derive(Deserialize)]
struct Hit { pc: u32, core: usize, registers: [u32; 4], extra_rows: usize }
/// A recorded call, the handle it was given, and stock's register stores in it.
struct Recorded { step: Step, handle: Option<u32>, stores: Vec<(u32, u32)>, before: [Option<u32>; 0x20] }
fn recorded(rows: &[Row], hits: &[Hit]) -> Result<Vec<Recorded>> {
    let mut calls: Vec<Recorded> = Vec::new();
    let mut taken = 0;
    for hit in hits.iter().map(Some).chain([None]) {
        for row in &rows[taken..hit.map_or(rows.len(), |hit| hit.extra_rows)] {
            let Some(call) = calls.last_mut().filter(|_| UNIT.iter().any(|(start, end)| (*start..*end).contains(&(row.pc & !ALIAS))) && (CLOCKS..CLOCKS + 0x80).contains(&row.address)) else { continue };
            if row.cpu != 0 { return Err(format!("core {} runs {:#x}", row.cpu, row.pc)); }
            if row.write { call.stores.push((row.address, row.value)); } else { call.before[(row.address - CLOCKS) as usize / 4].get_or_insert(row.value); }
        }
        let Some(hit) = hit else { break };
        taken = hit.extra_rows;
        let entry = hit.pc & !ALIAS;
        // A recording may watch other units too.
        if !UNIT.iter().any(|(start, end)| (*start..*end).contains(&entry)) { continue; }
        if hit.core != 0 { return Err(format!("core {} calls {entry:#x}", hit.core)); }
        if entry == OPENED { calls.last_mut().ok_or("a handle before the first call")?.handle = Some(hit.registers[2]); continue; }
        // A level that performance requests is a call of its own inside the unit.
        if entry == LEVEL && calls.last().is_some_and(|last| matches!(last.step, Step::Call { entry: PERFORMANCE, .. })) && hit.registers[1] == 0 { continue; }
        let mut arguments = [hit.registers[0], hit.registers[1], hit.registers[2]];
        if entry == OPEN { arguments[1] = OUTPUT; }
        calls.push(Recorded { step: call(entry, arguments), handle: None, stores: Vec::new(), before: [None; 0x20] });
    }
    if !matches!(calls.first(), Some(Recorded { step: Step::Call { entry: START, .. }, .. })) { return Err("the recording does not begin with the unit's start".into()); }
    Ok(calls)
}
fn replay(guest: &mut Guest, calls: &[Recorded]) -> Result<Option<String>> {
    guest.reset()?;
    for (index, call) in calls.iter().enumerate() {
        for (word, value) in call.before.iter().enumerate() { if let Some(value) = value { guest.state.get_mut().registers[word] = *value & !(u32::from(word == AV_CLOCK) << 24); } }
        if let Some(handle) = call.handle { guest.run(Step::LastHandle(handle.wrapping_sub(1)))?; }
        let failed = match guest.run(call.step) {
            Err(error) => error,
            Ok(seen) if call.handle.is_some_and(|handle| seen.output != handle) => "another handle".into(),
            Ok(seen) if seen.stores != call.stores => format!("stores {:x?}, recorded {:x?}", seen.stores, call.stores),
            Ok(_) => continue,
        };
        return Ok(Some(format!("call {index}, {:x?}: {failed}", call.step)));
    }
    Ok(None)
}

#[derive(Default, Serialize)]
struct Report { image4: String, link: Option<String>, scenarios: usize, calls: usize, stores: usize, recorded_calls: usize, recording: Vec<Option<String>>,
    /// Words of stock's state after the recording that differ from the emulator's: address, native, emulator.
    state_differences: Option<Vec<[u32; 3]>>, failures: Vec<String>, stock: Costs, owned: Costs,
    faults: usize, missed: Vec<Mutation>, passed: bool }

fn run_all(guest: &mut Guest, scenario: &Scenario, costs: &mut Costs) -> Result<Vec<Seen>> {
    guest.reset()?;
    scenario.steps.iter().enumerate().map(|(index, step)| {
        let seen = guest.run(*step).map_err(|error| format!("{}, step {index}, {step:x?}: {error}", scenario.name))?;
        costs.charge(guest, *step);
        Ok(seen)
    }).collect()
}
fn fails_not_ready(guest: &mut Guest) -> Result<Option<String>> {
    for (case, steps) in not_ready().into_iter().enumerate() {
        guest.reset()?;
        for (index, (step, expected, telemetry)) in steps.into_iter().enumerate() {
            let place = format!("not ready, case {case}, step {index}");
            match guest.run(step) {
                Err(error) => return Ok(Some(format!("{place}: {error}"))),
                Ok(seen) if seen != expected => return Ok(Some(format!("{place}: {seen:x?} for {expected:x?}"))),
                Ok(_) => {}
            }
            let found = words(&*guest.cpu, STATE.0, 24)?;
            if found != telemetry { return Ok(Some(format!("{place}: telemetry {found:x?} for {telemetry:x?}"))); }
        }
    }
    Ok(None)
}
fn survives(images: &Images<'_>, mutation: Mutation, all: &[Scenario], reference: &[Vec<Seen>]) -> Result<bool> {
    let mut guest = Guest::open(images, Some(mutation))?;
    if fails_not_ready(&mut guest)?.is_some() { return Ok(false); }
    for (scenario, reference) in all.iter().zip(reference) {
        guest.reset()?;
        for (step, reference) in scenario.steps.iter().zip(reference) { if guest.run(*step).as_ref() != Ok(reference) { return Ok(false); } }
    }
    Ok(true)
}

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, link, recording, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let link = if link == "-" { None } else { Some(read(&PathBuf::from(link))?) };
    let link_sections = link.as_deref().map(|link| sections(link, &UNIT)).transpose()?;
    let stock_images = Images { stock: &stock, link: None };
    let owned_images = Images { link: link_sections.as_deref(), ..stock_images };
    let mut report = Report { image4: sha256(&stock), link: link.as_deref().map(sha256), ..Report::default() };
    let mut stock_guest = Guest::open(&stock_images, None)?;
    let mut owned_guest = link.as_ref().map(|_| Guest::open(&owned_images, None)).transpose()?;

    if recording != "-" {
        let directory = PathBuf::from(recording);
        let rows: Vec<Row> = serde_json::from_slice(&read(&directory.join("extra-banks.json"))?).map_err(|error| error.to_string())?;
        let hits: Vec<Hit> = serde_json::from_slice(&read(&directory.join("store-hits.json"))?).map_err(|error| error.to_string())?;
        let calls = recorded(&rows, &hits)?;
        report.recorded_calls = calls.len();
        for guest in std::iter::once(&mut stock_guest).chain(owned_guest.as_mut()) { report.recording.push(replay(guest, &calls)?); }
        report.state_differences = state_differences(&*stock_guest.cpu, &directory, &[STATE])?;
    }

    let all = scenarios();
    let mut reference = Vec::with_capacity(all.len());
    for scenario in &all {
        let seen = run_all(&mut stock_guest, scenario, &mut report.stock)?;
        report.scenarios += 1;
        report.calls += seen.len();
        report.stores += seen.iter().map(|seen| seen.stores.len()).sum::<usize>();
        if let Some(owned) = &mut owned_guest {
            match run_all(owned, scenario, &mut report.owned) {
                Err(error) => report.failures.push(error),
                Ok(owned) => if let Some(index) = (0..seen.len()).find(|index| seen[*index] != owned[*index]) {
                    report.failures.push(format!("{}, step {index}, {:x?}: {:x?}, stock {:x?}", scenario.name, scenario.steps[index], owned[index], seen[index]));
                },
            }
        }
        reference.push(seen);
    }
    if let Some(owned) = &mut owned_guest { report.failures.extend(fails_not_ready(owned)?); }
    report.passed = report.failures.is_empty() && report.recording.iter().all(Option::is_none);
    if let Some(owned) = owned_guest.as_mut().filter(|_| report.passed) {
        let executed = std::mem::take(&mut owned.state.get_mut().executed);
        let faults: Vec<Mutation> = link_sections.iter().flatten().flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)))
            .filter(|(_, address)| executed.contains(address)).filter_map(|(word, address)| fault(u32::from_le_bytes(word.try_into().unwrap())).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        let survivors = on_threads(faults.len(), |index| survives(&owned_images, faults[index], &all, &reference));
        for (fault, survives) in faults.iter().zip(survivors) { if survives? { report.missed.push(*fault); } }
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("clock-replay: {error}"); ExitCode::from(2) }
    }
}
