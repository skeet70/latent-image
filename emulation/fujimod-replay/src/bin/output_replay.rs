//! Runs Task 40, the output modes, as stock's code and as the owned link through the same random switches, commits,
//! selections, late answers and messages nobody expects. Every call and every access to the clock register must be
//! stock's, in order.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "output-replay STOCK_FFBOOT LINK_ELF SCENARIOS OUTPUT_JSON";

const UNIT: [(u32, u32); 1] = [(0x6d1b3c, 0x6d28a8)];
const TASK_ENTRY: u32 = 0x6d2700;
const RAM_BYTES: usize = 0x1000000;
const RETURN: u32 = 0xe12fff1e;
const END: u32 = 0x60000000;
const COMPLETION: u32 = 0x60000100;
const CONFIGURATION: u32 = 0x60002000;
const TASK_STACK: u32 = 0x60010000;
const CALL_STACK: u32 = 0x60020000;
const PAGE: u32 = 0xfff88000;
const LIMIT: usize = 100_000;

const QUEUE_CREATE: u32 = 0x724cdc;
const TASK_CREATE: u32 = 0x725dd8;
const CURRENT: u32 = 0x723cb8;
const SEND: u32 = 0x72503c;
const RECEIVE: u32 = 0x725318;
const SUBMIT: u32 = 0x6c7318;
const PANEL: u32 = 0x6d15d4;
const FORMAT: u32 = 0x6cf4e4;
const COMMIT: u32 = 0x6d16c8;
const LOCK: u32 = 0x42574;
/// Services whose arguments are all there is to compare, with how many each reads.
const PLAIN: [(u32, usize); 9] =
    [(0x724f08, 1), (0x72612c, 1), (0x4257c, 1), (0x649ab0, 2), (0x6dcb60, 2), (0x6d1300, 1), (0x6d136c, 1), (0x6d1134, 1), (0x6d1294, 1)];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Entry { Create, Delete, Switch, Commit, Reply, Configure, Choose, Renew, Mode, Nothing }
impl Entry {
    fn address(self) -> u32 {
        match self {
            Self::Create => 0x6d2230,
            Self::Delete => 0x6d22b8,
            Self::Switch => 0x6d22f0,
            Self::Commit => 0x6d23f0,
            Self::Reply => 0x6d23bc,
            Self::Configure => 0x6d202c,
            Self::Choose => 0x6d2088,
            Self::Renew => 0x6d20a4,
            Self::Mode => 0x6d20dc,
            Self::Nothing => 0x6d20fc,
        }
    }
    /// Whether a caller reads the result (B, the callers named in `Panel/panel2.md`).
    fn answers(self) -> bool { !matches!(self, Self::Configure | Self::Renew | Self::Nothing | Self::Reply) }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Call(u32, Vec<u32>), Load(u32), Store(u32, u32), Completion(u32), Answer(Entry, i32) }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Halt { Returned, Receiving }

struct Random(u64);
impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as u32
    }
    fn below(&mut self, limit: u32) -> u32 { self.next() % limit }
    fn one_in(&mut self, count: u32) -> bool { self.below(count) == 0 }
}

struct State {
    effects: Vec<Effect>,
    messages: VecDeque<(u16, Vec<u32>)>,
    /// The functions that drivers call when they are done.
    callbacks: VecDeque<u32>,
    received: u32,
    clock: u32,
    refusals: Random,
    refuses: bool,
    halt: Option<Halt>,
    lowest: u32,
    executed: BTreeSet<u32>,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing, task: Vec<u32>, entry: u32 }

unsafe fn load(offset: u64, _: u32, data: *mut c_void) -> u64 {
    let context = unsafe { &*data.cast::<Context>() };
    let state = unsafe { &mut *(*context.state).get() };
    state.effects.push(Effect::Load(PAGE + offset as u32));
    u64::from(state.clock)
}
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let state = unsafe { &mut *(*context.state).get() };
    state.effects.push(Effect::Store(PAGE + offset as u32, value as u32));
    state.clock = value as u32;
}
unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) {
        state.failure.get_or_insert(error);
        let _ = cpu.stop();
    }
}

fn halt(cpu: &dyn Cpu, state: &mut State, reason: Halt) -> Result<()> {
    state.halt = Some(reason);
    cpu.stop()
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let answer = |value: u32| set(cpu, arm::CORE[0], value);
    let refused = |state: &mut State| if state.refuses && state.refusals.one_in(12) { -1i32 as u32 } else { 0 };
    match pc {
        END => return halt(cpu, state, Halt::Returned),
        RECEIVE => {
            if (argument(0)?, argument(2)?) != (40, u32::MAX) { return Err("receives elsewhere".into()); }
            state.received = argument(1)?;
            return halt(cpu, state, Halt::Receiving);
        }
        COMPLETION => { state.effects.push(Effect::Completion(argument(0)?)); return Ok(()); }
        CURRENT => return answer(0x21),
        LOCK => {
            state.effects.push(Effect::Call(pc, Vec::new()));
            return answer(state.clock.wrapping_mul(0x9e37_79b1) ^ state.effects.len() as u32);
        }
        SEND => {
            let message = words(cpu, argument(1)?, 12)?;
            let mut payload = words(cpu, message[2], message[1] as usize)?;
            // Stock sends a word of its stack here, which nothing reads.
            if payload.len() == 9 { payload[6] = 0; }
            state.effects.push(Effect::Call(pc, [vec![argument(0)?, message[0], message[1]], payload.clone()].concat()));
            let result = refused(state);
            if result == 0 { state.messages.push_back((message[0] as u16, payload)); }
            return answer(result);
        }
        QUEUE_CREATE => {
            let sizes = words(cpu, argument(1)?, 8)?;
            state.effects.push(Effect::Call(pc, [vec![argument(0)?], sizes].concat()));
            return answer(refused(state));
        }
        TASK_CREATE => {
            let mut record = words(cpu, argument(0)?, 24)?;
            record[4] = 0;
            state.effects.push(Effect::Call(pc, record));
            return answer(refused(state));
        }
        SUBMIT => {
            let operation = words(cpu, argument(0)?, 16)?;
            state.effects.push(Effect::Call(pc, operation[1..].to_vec()));
            state.callbacks.push_back(operation[0]);
            put(cpu, argument(1)?, &[0x77])?;
            return answer(0);
        }
        PANEL => {
            state.effects.push(Effect::Call(pc, vec![argument(0)?]));
            state.callbacks.push_back(argument(1)?);
            return answer(0);
        }
        FORMAT => {
            state.effects.push(Effect::Call(pc, words(cpu, argument(0)?, 28)?));
            state.callbacks.push_back(argument(1)?);
            return answer(0);
        }
        COMMIT => {
            let value = argument(0)?;
            state.effects.push(Effect::Call(pc, vec![value]));
            return answer(value.wrapping_mul(7).wrapping_sub(3));
        }
        _ => {}
    }
    if let Some((_, count)) = PLAIN.iter().find(|(entry, _)| *entry == pc) {
        let arguments = (0..*count).map(argument).collect::<Result<_>>()?;
        state.effects.push(Effect::Call(pc, arguments));
        return answer(refused(state));
    }
    if UNIT.iter().any(|(start, end)| (*start..*end).contains(&pc)) {
        state.lowest = state.lowest.min(get(cpu, arm::CORE[13])?);
        state.executed.insert(pc);
    }
    Ok(())
}

struct Images<'a> { stock: &'a [u8], link: Option<(&'a [(u32, Vec<u8>)], u32)>, mutation: Option<(u32, u32)> }

impl Guest {
    fn open(images: &Images<'_>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, 0x40000000] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        cpu.write_memory(0, &images.stock[..RAM_BYTES])?;
        let mut entry = TASK_ENTRY;
        if let Some((sections, task)) = images.link {
            for (start, end) in UNIT { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
            entry = task;
        }
        if let Some((address, word)) = images.mutation { put(&*cpu, address, &[word])?; }
        let services = [QUEUE_CREATE, TASK_CREATE, CURRENT, SEND, RECEIVE, SUBMIT, PANEL, FORMAT, COMMIT, LOCK, COMPLETION, END];
        for service in services.into_iter().chain(PLAIN.map(|(entry, _)| entry)) { put(&*cpu, service, &[RETURN])?; }
        let state = Box::new(UnsafeCell::new(State { effects: Vec::new(), messages: VecDeque::new(), callbacks: VecDeque::new(), received: 0, clock: 0,
            refusals: Random(1), refuses: false, halt: None, lowest: u32::MAX, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        unsafe {
            cpu.install_hook(Hook::Instruction { callback: instruction, data, range: HookRange::All })?;
            cpu.map_mmio(u64::from(PAGE), 0x1000, Mmio { read: load, write: store, data })?;
        }
        Ok(Self { cpu, state, _context: context, _ram: ram, task: Vec::new(), entry })
    }

    fn run(&mut self, begin: u32) -> Result<Halt> {
        self.state.get_mut().halt = None;
        let exit = self.cpu.run(Run { begin: u64::from(begin), until: None, watchdog_us: 0, instructions: Some(LIMIT) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        if let Err(error) = exit { return Err(format!("{error} at {:#x}, from {:#x}", get(&*self.cpu, arm::PC)?, get(&*self.cpu, arm::CORE[14])?)); }
        match state.halt { Some(halt) => Ok(halt), None => Err(format!("stops at {:#x}", get(&*self.cpu, arm::PC)?)) }
    }

    /// Calls a function on the callers' stack, as an interrupt or another task would.
    fn call(&mut self, entry: u32, arguments: &[u32]) -> Result<Halt> {
        for register in &arm::CORE[4..12] { set(&*self.cpu, *register, 0x5a5a5a5a)?; }
        for (register, value) in arm::CORE.iter().zip(arguments) { set(&*self.cpu, *register, *value)?; }
        set(&*self.cpu, arm::CORE[13], CALL_STACK)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        let halt = self.run(entry)?;
        if halt == Halt::Returned && get(&*self.cpu, arm::CORE[13])? != CALL_STACK { return Err("returns with another stack".into()); }
        Ok(halt)
    }

    /// Lets the task run on from its last stop, with `answer` from the service it waits in.
    fn resume(&mut self) -> Result<Halt> {
        for (register, value) in arm::CORE.iter().zip(&self.task) { set(&*self.cpu, *register, *value)?; }
        let halt = self.run(self.task[14])?;
        self.keep()?;
        Ok(halt)
    }
    fn keep(&mut self) -> Result<()> {
        self.task = arm::CORE.iter().take(15).map(|register| get(&*self.cpu, *register)).collect::<Result<_>>()?;
        self.task[0] = 0;
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        for (register, value) in [(13, TASK_STACK), (14, END)] { set(&*self.cpu, arm::CORE[register], value)?; }
        if self.run(self.entry)? != Halt::Receiving { return Err("the task ends".into()); }
        self.keep()
    }

    fn call_entry(&mut self, entry: Entry, arguments: &[u32]) -> Result<()> {
        if self.call(entry.address(), arguments)? != Halt::Returned { return Err(format!("{entry:?} does not return")); }
        let result = if entry.answers() { get(&*self.cpu, arm::CORE[0])? } else { 0 };
        self.state.get_mut().effects.push(Effect::Answer(entry, result as i32));
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
enum Act { Switch([u32; 6], u32, bool), Commit(u32, bool), Reply(u32), Configure([u32; 5]), Choose([u32; 5]), Renew(u32), Mode, Nothing, Finish, Message(u16, Vec<u32>), Clock(u32), Delete }

fn configuration(random: &mut Random) -> [u32; 5] {
    let largest = |random: &mut Random, usual: u32| if random.one_in(25) { u32::MAX - random.below(2) } else { random.below(usual) };
    [if random.one_in(6) { 0 } else { largest(random, 14) }, largest(random, 12), if random.one_in(2) { 1 } else { largest(random, 4) }, largest(random, 3), largest(random, 3)]
}

fn act(random: &mut Random) -> Act {
    match random.below(20) {
        0..=2 => { let [a, b, c, d, e] = configuration(random); Act::Switch([a, b, c, d, e, random.next()], random.below(4), !random.one_in(4)) }
        3 | 4 => Act::Commit(random.next(), !random.one_in(4)),
        5 => Act::Reply(random.next()),
        6 | 7 => Act::Configure(configuration(random)),
        8 => Act::Choose(configuration(random)),
        9 => Act::Renew(random.below(3)),
        10 => Act::Mode,
        11 if random.one_in(4) => Act::Nothing,
        11 if random.one_in(4) => Act::Delete,
        12 => Act::Clock(random.next()),
        13 => {
            let mut payload: Vec<u32> = (0..9).map(|_| random.below(4)).collect();
            payload[8] = if random.one_in(2) { COMPLETION } else { 0 };
            let operation = 0x3800 + random.below(8) as u16;
            if operation == 0x3805 { payload[1] = payload[8]; }
            Act::Message(operation, payload)
        }
        _ => Act::Finish,
    }
}

/// Does `act`, then lets the task work until it waits for a message.
fn perform(guest: &mut Guest, act: &Act) -> Result<()> {
    let completion = |completes: bool| if completes { COMPLETION } else { 0 };
    let configured = |guest: &Guest, configuration: &[u32]| put(&*guest.cpu, CONFIGURATION, configuration);
    match act {
        Act::Switch(configuration, kind, completes) => { configured(guest, configuration)?; guest.call_entry(Entry::Switch, &[CONFIGURATION, *kind, completion(*completes)])?; }
        Act::Commit(value, completes) => guest.call_entry(Entry::Commit, &[*value, completion(*completes)])?,
        Act::Reply(value) => guest.call_entry(Entry::Reply, &[*value])?,
        Act::Configure(configuration) => { configured(guest, configuration)?; guest.call_entry(Entry::Configure, &[CONFIGURATION])?; }
        Act::Choose(configuration) => { configured(guest, configuration)?; guest.call_entry(Entry::Choose, &[CONFIGURATION])?; }
        Act::Renew(option) => guest.call_entry(Entry::Renew, &[*option])?,
        Act::Mode => guest.call_entry(Entry::Mode, &[])?,
        Act::Nothing => guest.call_entry(Entry::Nothing, &[])?,
        Act::Delete => guest.call_entry(Entry::Delete, &[])?,
        Act::Clock(value) => guest.state.get_mut().clock = *value,
        Act::Message(operation, payload) => guest.state.get_mut().messages.push_back((*operation, payload.clone())),
        Act::Finish => if let Some(callback) = guest.state.get_mut().callbacks.pop_front() {
            if guest.call(callback, &[])? != Halt::Returned { return Err("a callback does not return".into()); }
        },
    }
    while let Some((operation, payload)) = guest.state.get_mut().messages.pop_front() {
        let message = guest.state.get_mut().received;
        let [capacity, at] = words(&*guest.cpu, message + 4, 8)?[..] else { return Err("short descriptor".into()) };
        if capacity != 36 { return Err(format!("takes {capacity} bytes")); }
        put(&*guest.cpu, message, &[u32::from(operation) | 0x2821_0000])?;
        put(&*guest.cpu, at, &payload)?;
        if guest.resume()? != Halt::Receiving { return Err("the task ends".into()); }
    }
    Ok(())
}

#[derive(Default)]
struct Outcome { acts: usize, effects: usize, stacks: [u32; 2], completions: usize, difference: Option<String>, executed: [BTreeSet<u32>; 2] }

fn scenario(stock: &Images<'_>, owned: &Images<'_>, seed: u32) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    let mut random = Random(u64::from(seed) * 0x9e37_79b9 + 77);
    let mut guests = [Guest::open(stock)?, Guest::open(owned)?];
    // Some sequences select a mode before the task runs, others begin with none.
    let acts: Vec<Act> = (0..60).map(|_| act(&mut random)).collect();
    for (index, guest) in guests.iter_mut().enumerate() {
        let state = guest.state.get_mut();
        (state.refuses, state.refusals) = (seed % 3 == 0, Random(u64::from(seed) << 8 | 1));
        let begun = guest.call_entry(Entry::Create, &[]).and_then(|()| guest.start());
        if let Err(error) = begun { if index == 0 { return Err(error); } outcome.difference = Some(format!("start: ours {error}")); return Ok(outcome); }
    }
    for (index, act) in acts.iter().enumerate() {
        outcome.acts += 1;
        perform(&mut guests[0], act).map_err(|error| format!("stock, act {index} {act:?}: {error}"))?;
        if let Err(error) = perform(&mut guests[1], act) { outcome.difference = Some(format!("act {index} {act:?}: ours {error}")); break; }
        let [stock, owned] = guests.each_mut().map(|guest| std::mem::take(&mut guest.state.get_mut().effects));
        outcome.effects += owned.len();
        outcome.completions += owned.iter().filter(|effect| matches!(effect, Effect::Completion(_))).count();
        if stock != owned {
            let at = stock.iter().zip(&owned).position(|(stock, owned)| stock != owned).unwrap_or(stock.len().min(owned.len()));
            outcome.difference = Some(format!("act {index} {act:?}, effect {at}: stock {:x?}, ours {:x?}", stock.get(at), owned.get(at)));
            break;
        }
    }
    for (index, guest) in guests.iter_mut().enumerate() {
        let state = guest.state.get_mut();
        outcome.stacks[index] = TASK_STACK.saturating_sub(state.lowest);
        outcome.executed[index] = std::mem::take(&mut state.executed);
    }
    Ok(outcome)
}

#[derive(Serialize)]
struct Report { stock: String, link: String, scenarios: usize, acts: usize, effects: usize, completions: usize, stacks: [u32; 2], differences: Vec<(usize, String)>, faults: usize, unnoticed: Vec<u32>,
    unexecuted: Vec<u32>, stock_unexecuted: Vec<u32>, passed: bool }

fn symbol(elf: &[u8], name: &str) -> Result<u32> {
    let word = |at: usize| elf.get(at..at + 4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).ok_or("short ELF");
    let (table, count) = (word(32)? as usize, (word(48)? & 0xffff) as usize);
    for header in (0..count).map(|index| table + 40 * index) {
        if word(header + 4)? != 2 { continue; }
        let strings = word(table + 40 * word(header + 24)? as usize + 16)? as usize;
        let (offset, size) = (word(header + 16)? as usize, word(header + 20)? as usize);
        for at in (offset..offset + size).step_by(16) {
            let start = strings + word(at)? as usize;
            if elf[start..].starts_with(name.as_bytes()) && elf[start + name.len()] == 0 { return word(at + 4).map_err(Into::into); }
        }
    }
    Err(format!("the link has no {name}"))
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [stock_path, link_path, count, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let count: usize = count.to_str().and_then(|count| count.parse().ok()).ok_or(USAGE)?;
    let (stock_bytes, elf) = (read(stock_path)?, read(link_path)?);
    let sections = sections(&elf, &UNIT)?;
    let task = symbol(&elf, "xm1_output_task")?;
    let stock = Images { stock: &stock_bytes, link: None, mutation: None };
    let owned = Images { stock: &stock_bytes, link: Some((&sections, task)), mutation: None };
    let mut report = Report { stock: sha256(&stock_bytes), link: sha256(&elf), scenarios: count, acts: 0, effects: 0, completions: 0, stacks: [0; 2], differences: Vec::new(), faults: 0,
        unnoticed: Vec::new(), unexecuted: Vec::new(), stock_unexecuted: Vec::new(), passed: false };
    let mut executed = [BTreeSet::new(), BTreeSet::new()];
    for (seed, outcome) in on_threads(count, |seed| scenario(&stock, &owned, seed as u32)).into_iter().enumerate() {
        let outcome = outcome?;
        report.acts += outcome.acts;
        report.effects += outcome.effects;
        report.completions += outcome.completions;
        for (index, seen) in outcome.executed.into_iter().enumerate() {
            report.stacks[index] = report.stacks[index].max(outcome.stacks[index]);
            executed[index].extend(seen);
        }
        if let Some(difference) = outcome.difference { report.differences.push((seed, difference)); }
    }
    let code: Vec<(u32, u32)> = sections.iter().flat_map(|(address, bytes)| (*address..).step_by(4).zip(bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let mutations: Vec<(u32, u32)> = code.iter().filter(|(address, _)| executed[1].contains(address)).filter_map(|(address, word)| fault(*word).map(|word| (*address, word))).collect();
    report.faults = mutations.len();
    if report.differences.is_empty() {
        let noticed = on_threads(mutations.len(), |index| {
            let owned = Images { stock: &stock_bytes, link: Some((&sections, task)), mutation: Some(mutations[index]) };
            (0..count.min(200)).any(|seed| !matches!(scenario(&stock, &owned, seed as u32), Ok(Outcome { difference: None, .. })))
        });
        report.unnoticed = mutations.iter().zip(noticed).filter(|(_, noticed)| !noticed).map(|((address, _), _)| *address).collect();
    }
    report.unexecuted = code.iter().filter(|(address, word)| !executed[1].contains(address) && *word != UNDEFINED).map(|(address, _)| *address).collect();
    // Stock's words that no step ran, data included.
    report.stock_unexecuted = UNIT.iter().flat_map(|(start, end)| (*start..*end).step_by(4)).filter(|address| !executed[0].contains(address)).collect();
    report.passed = report.differences.is_empty() && report.completions != 0;
    write(output, &serde_json::to_vec(&report).map_err(|error| error.to_string())?)?;
    println!("{}", serde_json::json!({"passed": report.passed, "acts": report.acts, "effects": report.effects, "completions": report.completions, "stacks": report.stacks, "differences": report.differences.len(),
        "first": report.differences.iter().take(6).collect::<Vec<_>>(), "faults": report.faults, "unnoticed": report.unnoticed.len(), "unexecuted": report.unexecuted.len(), "stock_unexecuted": report.stock_unexecuted.len()}));
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("output-replay: {error}"); ExitCode::from(2) }
    }
}
