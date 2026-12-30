//! Runs stock's ADC start and reader and the owned ones over the same calls: every register store, delay, report and result
//! must be stock's. `faults` breaks one word at a time of the owned link.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::{bridge::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "adc-replay IMAGE4 LINK_ELF OUTPUT_JSON";
const IMAGE4: u32 = 0x61c400;
const UNIT: [(u32, u32); 1] = [(0x649070, 0x649624)];
const RETURN: u32 = 0xe12fff1e;
const RAM_BYTES: usize = 0x1000000;
const REGISTERS: u32 = 0xfff8a000;
const DONE: usize = 0x24 / 4;
const RESULTS: usize = 0x30 / 4;
const STATE: u32 = 0x943248;
const END: u32 = 0x60000000;
const OUTPUT: u32 = 0x60001000;
const STACK: u32 = 0x60020000;
const CLEAR: u32 = 0x649070;
const START: u32 = 0x6490dc;
const READ: u32 = 0x6495b8;
const DELAY: u32 = 0x723ffc;
const MILLISECONDS: u32 = 0x69bdc0;
const REPORT: u32 = 0x726c74;

/// The done bits at each poll, the last for all later ones, and the milliseconds that pass at each question.
#[derive(Clone, Debug, Serialize)]
struct Converter { done: Vec<u32>, milliseconds: Vec<i32>, begins: i32 }
#[derive(Clone, Debug, Serialize)]
enum Step { Call(u32, u32), Converter(Converter) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Store(u32, u32), Delay(u32), Report(u32, u32) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Seen { result: u32, output: u32, effects: Vec<Effect> }

struct State { registers: [u32; 0x400], converter: Converter, polls: usize, questions: usize, now: i32, effects: Vec<Effect>, instructions: usize, lowest: u32, executed: BTreeSet<u32>, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
fn fail(cpu: &dyn Cpu, state: &mut State, what: String) { state.failure.get_or_insert(what); let _ = cpu.stop(); }
unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let (cpu, state) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("reads {size} bytes at {offset:#x}")); }
    let word = offset as usize / 4;
    if word != DONE { return u64::from(state.registers[word]); }
    let done = &state.converter.done;
    let value = done[state.polls.min(done.len() - 1)];
    state.polls += 1;
    u64::from(value)
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("stores {size} bytes at {offset:#x}")); }
    state.effects.push(Effect::Store(REGISTERS + offset as u32, value as u32));
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let done = match address as u32 {
        DELAY => argument(0).map(|microseconds| state.effects.push(Effect::Delay(microseconds))),
        REPORT => argument(0).and_then(|kind| argument(1).map(|code| state.effects.push(Effect::Report(kind, code)))),
        MILLISECONDS => {
            let steps = &state.converter.milliseconds;
            if state.questions > 0 { state.now = state.now.wrapping_add(steps[(state.questions - 1).min(steps.len() - 1)]); }
            state.questions += 1;
            set(cpu, arm::CORE[0], state.now as u32)
        }
        _ => cpu.stop(),
    };
    if let Err(error) = done { fail(cpu, state, error); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    state.instructions += 1;
    state.executed.insert(address as u32);
    match get(cpu, arm::CORE[13]) { Ok(stack) => state.lowest = state.lowest.min(stack), Err(error) => fail(cpu, state, error) }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Link = [(u32, Vec<u8>)];

impl Guest {
    fn open(stock: &[u8], link: Option<&Link>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        unsafe { cpu.map_backing(0, RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? };
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let converter = Converter { done: vec![0x3ff], milliseconds: vec![0], begins: 0 };
        let state = Box::new(UnsafeCell::new(State { registers: [0; 0x400], converter, polls: 0, questions: 0, now: 0, effects: Vec::new(), instructions: 0, lowest: STACK, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        let stubs = [DELAY, MILLISECONDS, REPORT, END];
        unsafe {
            cpu.map_mmio(u64::from(REGISTERS), 0x1000, Mmio { read: load, write: store, data })?;
            for at in stubs.map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
            for (start, end) in UNIT { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?; }
        }
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        if let Some(sections) = link {
            for (start, end) in UNIT { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        for at in stubs { put(&*cpu, at, &[RETURN])?; }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
    fn reset(&mut self) -> Result<()> {
        put(&*self.cpu, STATE, &[0xa5a5a5a5; 2])?;
        let registers = &mut self.state.get_mut().registers;
        for (index, register) in registers.iter_mut().enumerate() { *register = 0x9e37_79b9u32.wrapping_mul(index as u32 + 1); }
        Ok(())
    }
    fn run(&mut self, step: &Step) -> Result<Seen> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        state.effects.clear();
        let (entry, argument) = match step {
            Step::Converter(converter) => {
                state.converter = converter.clone();
                return Ok(Seen { result: 0, output: 0, effects: Vec::new() });
            }
            Step::Call(entry, argument) => (*entry, *argument),
        };
        (state.polls, state.questions, state.now) = (0, 0, state.converter.begins);
        put(cpu, OUTPUT, &[0x5a5a5a5a])?;
        set(cpu, arm::CPSR, 0x13)?;
        for register in 4..12 { set(cpu, arm::CORE[register], 0x4b00 + register as u32)?; }
        for (register, value) in [(0, argument), (1, OUTPUT), (13, STACK), (14, END)] { set(cpu, arm::CORE[register], value)?; }
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(100_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if get(cpu, arm::PC)? != END { return Err("does not return".into()); }
        for register in 4..12 { if get(cpu, arm::CORE[register])? != 0x4b00 + register as u32 { return Err(format!("changes r{register}")); } }
        if get(cpu, arm::CORE[13])? != STACK { return Err("moves the stack".into()); }
        // Stock's clear leaves a loop counter in r0.
        Ok(Seen { result: if entry == CLEAR { 0 } else { get(cpu, arm::CORE[0])? }, output: words(cpu, OUTPUT, 4)?[0], effects: std::mem::take(&mut state.effects) })
    }
}

fn scenarios() -> Vec<Vec<Step>> {
    let mut all = Vec::new();
    let reads = || (0..14).chain([u32::MAX]).map(|channel| Step::Call(READ, channel));
    let dones: [&[u32]; 7] = [&[0x3ff], &[0xffff_ffff], &[0, 0x3ff], &[0x1ff, 0x3fe, 0x200, 0, 0x7ff], &[0], &[0x1ff], &[0xfffffc00]];
    for done in dones {
        for milliseconds in [&[0][..], &[1], &[10], &[39, 1, 1], &[40, 1], &[41], &[-1], &[0, 0, 50]] {
            // A converter and a clock that both stand still never end stock's wait.
            if milliseconds == [0] && done.last().is_some_and(|last| last & 0x3ff != 0x3ff) { continue; }
            for begins in [0, 1234, i32::MAX - 5] {
                let mut steps = vec![Step::Converter(Converter { done: done.to_vec(), milliseconds: milliseconds.to_vec(), begins }), Step::Call(CLEAR, 0)];
                steps.extend([0, 2, 1, 1, 0, 0, u32::MAX, 1].map(|mode| Step::Call(START, mode)));
                steps.extend(reads());
                steps.extend([Step::Call(CLEAR, 0), Step::Call(START, 0), Step::Call(START, 1)]);
                all.push(steps);
            }
        }
    }
    all
}

#[derive(Default, Serialize)]
struct Report { image4: String, link: String, scenarios: usize, calls: usize, failures: Vec<String>, instructions: [usize; 2], stack: [u32; 2], faults: usize, missed: Vec<Mutation>, passed: bool }

/// What the calls did, and the unit's first word after each: the owned one keeps the time to the first round there.
fn run_all(guest: &mut Guest, steps: &[Step]) -> Result<Vec<(Seen, u32)>> {
    guest.reset()?;
    steps.iter().map(|step| { let seen = guest.run(step)?; Ok((seen, words(&*guest.cpu, STATE, 4)?[0])) }).collect()
}
fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, link, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (stock, link) = (read(&PathBuf::from(image4))?, read(&PathBuf::from(link))?);
    let linked = sections(&link, &UNIT)?;
    let mut report = Report { image4: sha256(&stock), link: sha256(&link), ..Report::default() };
    let mut guests = [Guest::open(&stock, None, None)?, Guest::open(&stock, Some(&linked), None)?];
    let all = scenarios();
    let mut reference = Vec::new();
    for (index, steps) in all.iter().enumerate() {
        report.scenarios += 1;
        report.calls += steps.len();
        let [stock_seen, owned_seen] = guests.each_mut().map(|guest| run_all(guest, steps));
        let stock_seen = stock_seen.map_err(|error| format!("stock, case {index}: {error}"))?;
        match owned_seen {
            Err(error) => report.failures.push(format!("case {index}: {error}")),
            Ok(owned_seen) => {
                if let Some(step) = (0..steps.len()).find(|step| stock_seen[*step].0 != owned_seen[*step].0) {
                    report.failures.push(format!("case {index}, step {step}, {:x?}: {:x?}, stock {:x?}", steps[step], owned_seen[step].0, stock_seen[step].0));
                }
                reference.push(owned_seen);
            }
        }
    }
    for (role, guest) in guests.iter_mut().enumerate() { let state = guest.state.get_mut(); (report.instructions[role], report.stack[role]) = (state.instructions, STACK - state.lowest); }
    report.passed = report.failures.is_empty();
    if report.passed {
        let executed = std::mem::take(&mut guests[1].state.get_mut().executed);
        let faults: Vec<Mutation> = linked.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4))).filter(|(_, address)| executed.contains(address))
            .filter_map(|(word, address)| fault(u32::from_le_bytes(word.try_into().unwrap())).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        let survivors = on_threads(faults.len(), |index| -> Result<bool> {
            let mut guest = Guest::open(&stock, Some(&linked), Some(faults[index]))?;
            Ok(all.iter().zip(&reference).all(|(steps, reference)| run_all(&mut guest, steps).as_ref() == Ok(reference)))
        });
        for (fault, survives) in faults.iter().zip(survivors) { if survives? { report.missed.push(*fault); } }
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}
fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("adc-replay: {error}"); ExitCode::from(2) }
    }
}
