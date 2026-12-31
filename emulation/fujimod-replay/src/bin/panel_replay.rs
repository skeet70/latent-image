//! Runs Task 34, the panel, as stock's code and as the owned link through the same random requests, events, timer
//! expiries and settings. Every call to a driver or the kernel and every register store must be stock's, in order, and
//! the task's block must hold the same. Where stock copies without a limit or stops for good, only ours goes on.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, VecDeque}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "panel-replay STOCK_FFBOOT LINK_ELF SCENARIOS OUTPUT_JSON";

const UNIT: [(u32, u32); 2] = [(0x6d28a8, 0x6d3e64), (0x6d3f38, 0x6d4834)];
const TASK_ENTRY: u32 = 0x6d35e0;
/// Stock's list builder and its loop for a format without a level.
const BUILD_LIST: u32 = 0x6d3d24;
const BUILD_LIST_WORD: u32 = 0xe92d49f8;
const STUCK: u32 = 0x6d3c20;
const BLOCK: u32 = 0x96bd58;
const BLOCK_BYTES: usize = 0x250;
const STEPS: std::ops::Range<usize> = 0x13..0x73;
const DESTINATION: usize = 0x3c / 4;
const ARGUMENT: u32 = 0x8e208c;
const RAM_BYTES: usize = 0x1000000;
const RETURN: u32 = 0xe12fff1e;
const END: u32 = 0x60000000;
const COMPLETION: u32 = 0x60000100;
const ERROR: u32 = 0x60000200;
const TASK_STACK: u32 = 0x60010000;
const CALL_STACK: u32 = 0x60020000;
const INTERFACE: u32 = 0xfff89000;
const LIMIT: usize = 400_000;

const QUEUE_CREATE: u32 = 0x724cdc;
const TASK_CREATE: u32 = 0x725dd8;
const CURRENT: u32 = 0x723cb8;
const SEND: u32 = 0x72503c;
const RECEIVE: u32 = 0x725318;
const WAIT: u32 = 0x7243a8;
const SET_FLAGS: u32 = 0x724558;
const SUBMIT: u32 = 0x64dc9c;
const CONFIGURATION: u32 = 0x69f8fc;
const TIMER_START: u32 = 0x69b328;
/// Services whose arguments are all there is to compare, with how many each reads.
const PLAIN: [(u32, usize); 9] =
    [(0x723a14, 2), (0x69b9c4, 1), (0x69b7a4, 1), (0x6d3e64, 2), (0x64e860, 2), (0x6cfcac, 1), (0x6ce860, 0), (0x6ce84c, 0), (0x6e4c84, 1)];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Entry { Create, Request, Source, Channel, Alternate, Timing, Enabled, Configure, SecondFlag, OutputClass, Transition, SourceNow, AlternateNow, EnabledNow, Reset, Write, HoldRefresh, AllowRefresh }
impl Entry {
    /// Its address, how many arguments it takes and the largest value to try for each.
    fn shape(self) -> (u32, &'static [u32]) {
        match self {
            Self::Create => (0x6d28a8, &[]),
            Self::Request => (0x6d293c, &[7]),
            Self::Source => (0x6d29bc, &[10]),
            Self::Channel => (0x6d2a1c, &[2, 11]),
            Self::Alternate => (0x6d2abc, &[2]),
            Self::Timing => (0x6d2b18, &[12]),
            Self::Enabled => (0x6d2b90, &[2]),
            Self::Configure => (0x6d2bec, &[14, 4, 2, 4, 3, 2]),
            Self::SecondFlag => (0x6d2d80, &[2]),
            Self::OutputClass => (0x6d2e24, &[]),
            Self::Transition => (0x6d2f28, &[2]),
            Self::SourceNow => (0x6d29ec, &[]),
            Self::AlternateNow => (0x6d2ae8, &[]),
            Self::EnabledNow => (0x6d2bbc, &[]),
            Self::Reset => (0x6d2de0, &[]),
            Self::Write => (0x6d2df0, &[86, 256]),
            Self::HoldRefresh => (0x6d2ee0, &[]),
            Self::AllowRefresh => (0x6d2f04, &[]),
        }
    }
    const SETTINGS: [Self; 16] = [Self::SourceNow, Self::AlternateNow, Self::EnabledNow, Self::Reset, Self::Write, Self::HoldRefresh, Self::AllowRefresh, Self::Source, Self::Channel, Self::Alternate, Self::Timing, Self::Enabled, Self::Configure, Self::SecondFlag, Self::OutputClass, Self::Transition];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Call(u32, Vec<u32>), Interface(u32, u32), Completion, Error, Wait(u32), Answer(Entry, i32, u32), Arrived(Vec<u32>) }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
enum Halt { Returned, Receiving, Waiting, Unbounded, Stuck }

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
    submitted: Option<u32>,
    refresh: Option<u32>,
    flags: u32,
    seed: u32,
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

fn word(cpu: &dyn Cpu, address: u32) -> Result<u32> { Ok(words(cpu, address, 4)?[0]) }

/// The pairs of states for which stock's table has no list but a length out of bounds.
fn unbounded(cpu: &dyn Cpu, current: u32, target: u32) -> Result<bool> {
    let row = words(cpu, 0x7cbea0 + 16 * (14 * current + target), 16)?;
    Ok(row[1] > 32 || row[3] > 32)
}

unsafe fn load(_: u64, _: u32, data: *mut c_void) -> u64 {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    state.failure.get_or_insert("reads the interface".into());
    let _ = cpu.stop();
    0
}
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { &mut *(*context.state).get() }.effects.push(Effect::Interface(INTERFACE + offset as u32, value as u32));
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
    match pc {
        END => return halt(cpu, state, Halt::Returned),
        RECEIVE => return halt(cpu, state, Halt::Receiving),
        WAIT => {
            if (argument(0)?, argument(1)?) != (7, BLOCK + 0x14) { return Err("waits for other flags".into()); }
            return halt(cpu, state, Halt::Waiting);
        }
        STUCK if word(cpu, pc)? == 0xeafffffe => return halt(cpu, state, Halt::Stuck),
        BUILD_LIST if word(cpu, pc)? == BUILD_LIST_WORD && unbounded(cpu, argument(0)?, argument(1)?)? => return halt(cpu, state, Halt::Unbounded),
        COMPLETION => { state.effects.push(Effect::Completion); return Ok(()); }
        ERROR => { state.effects.push(Effect::Error); return Ok(()); }
        CURRENT => return answer(0x21),
        CONFIGURATION => {
            let key = argument(0)?;
            state.effects.push(Effect::Call(pc, vec![key]));
            return answer(if key == 0xfb2 { u32::from(state.seed & 3 != 0) } else { (key ^ state.seed).wrapping_mul(0x9e3779b1) >> 24 });
        }
        SUBMIT => {
            if argument(1)? != BLOCK + 0x48 || state.submitted.replace(argument(0)?).is_some() { return Err("submits twice or with another token".into()); }
            put(cpu, argument(1)?, &[0x77])?;
            return answer(0);
        }
        _ => {}
    }
    let refused = |state: &mut State| state.refuses && state.refusals.one_in(12);
    match pc {
        SEND => {
            let message = words(cpu, argument(1)?, 12)?;
            let payload = words(cpu, message[2], message[1] as usize)?;
            state.effects.push(Effect::Call(pc, [vec![argument(0)?, message[0], message[1]], payload.clone()].concat()));
            if refused(state) { return answer(-1i32 as u32); }
            state.messages.push_back((message[0] as u16, payload));
            return answer(0);
        }
        SET_FLAGS => {
            let (task, flags) = (argument(0)?, argument(1)?);
            state.effects.push(Effect::Call(pc, vec![task, flags]));
            state.flags |= flags;
            // The flag arrives all the same: a refused one would end both runs.
            return answer(if refused(state) { -1i32 as u32 } else { 0 });
        }
        TIMER_START => {
            state.effects.push(Effect::Call(pc, vec![argument(0)?, argument(1)?, argument(3)?]));
            if refused(state) { return answer(-1i32 as u32); }
            state.refresh = Some(argument(2)?);
            put(cpu, argument(3)?, &[0x99])?;
            return answer(0);
        }
        QUEUE_CREATE => {
            let sizes = words(cpu, argument(1)?, 8)?;
            state.effects.push(Effect::Call(pc, [vec![argument(0)?], sizes].concat()));
            return answer(if refused(state) { -1i32 as u32 } else { 0 });
        }
        TASK_CREATE => {
            let mut record = words(cpu, argument(0)?, 24)?;
            record[4] = 0;
            state.effects.push(Effect::Call(pc, record));
            return answer(if refused(state) { -1i32 as u32 } else { 0 });
        }
        _ => {}
    }
    if let Some((_, count)) = PLAIN.iter().find(|(entry, _)| *entry == pc) {
        let arguments = (0..*count).map(argument).collect::<Result<_>>()?;
        state.effects.push(Effect::Call(pc, arguments));
        return answer(0);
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
        let services = [QUEUE_CREATE, TASK_CREATE, CURRENT, SEND, RECEIVE, WAIT, SET_FLAGS, SUBMIT, CONFIGURATION, TIMER_START, COMPLETION, ERROR, END];
        put(&*cpu, BLOCK, &[0xa5a5_a5a5; BLOCK_BYTES / 4])?;
        for service in services.into_iter().chain(PLAIN.map(|(entry, _)| entry)) { put(&*cpu, service, &[RETURN])?; }
        let state = Box::new(UnsafeCell::new(State { effects: Vec::new(), messages: VecDeque::new(), submitted: None, refresh: None, flags: 0, seed: 0,
            refusals: Random(1), refuses: false, halt: None, lowest: u32::MAX, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        unsafe {
            cpu.install_hook(Hook::Instruction { callback: instruction, data, range: HookRange::All })?;
            cpu.map_mmio(u64::from(INTERFACE), 0x1000, Mmio { read: load, write: store, data })?;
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
        if arguments.len() > 4 { put(&*self.cpu, CALL_STACK, &arguments[4..])?; }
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

    fn start(&mut self, seed: u32, refuses: bool) -> Result<Halt> {
        let state = self.state.get_mut();
        (state.seed, state.refuses, state.refusals) = (seed, refuses, Random(u64::from(seed) << 8 | 1));
        put(&*self.cpu, ARGUMENT, &[if seed & 4 == 0 { ERROR } else { 0 }])?;
        for (register, value) in [(0, ARGUMENT), (13, TASK_STACK), (14, END)] { set(&*self.cpu, arm::CORE[register], value)?; }
        let halt = self.run(self.entry)?;
        self.keep()?;
        Ok(halt)
    }

    /// The operation service: the steps from `node` on, each after its wait.
    fn serve(&mut self, mut node: u32) -> Result<()> {
        while node != 0 {
            let [ticks, action, next] = words(&*self.cpu, node, 12)?[..] else { return Err("short node".into()) };
            self.state.get_mut().effects.push(Effect::Wait(ticks));
            if action != 0 && self.call(action, &[])? != Halt::Returned { return Err("an action does not return".into()); }
            node = next;
        }
        Ok(())
    }

    fn setting(&mut self, entry: Entry, arguments: &[u32]) -> Result<Halt> {
        const OUTPUT: u32 = 0x60002000;
        put(&*self.cpu, OUTPUT, &[0])?;
        let (address, _) = entry.shape();
        let halt = self.call(address, if matches!(entry, Entry::OutputClass | Entry::SourceNow | Entry::AlternateNow | Entry::EnabledNow) { &[OUTPUT] } else { arguments })?;
        if halt == Halt::Returned {
            // These three answer nothing that a caller reads.
            let result = if matches!(entry, Entry::Reset | Entry::HoldRefresh | Entry::AllowRefresh) { 0 } else { get(&*self.cpu, arm::CORE[0])? };
            let answer = Effect::Answer(entry, result as i32, word(&*self.cpu, OUTPUT)?);
            self.state.get_mut().effects.push(answer);
        }
        Ok(halt)
    }

    /// The task's block without the actions' addresses and the word only ours uses.
    fn block(&self) -> Result<Vec<u32>> {
        let mut block = words(&*self.cpu, BLOCK, BLOCK_BYTES)?;
        block[DESTINATION] = 0;
        for step in block[STEPS].chunks_exact_mut(3) { step[1] = u32::from(step[1] != 0); }
        Ok(block)
    }
}

#[derive(Clone, Debug, Serialize)]
enum Act { Request(u32, bool), Expire, Set(Entry, Vec<u32>), Polarity(u32), Unknown(u16) }

fn act(random: &mut Random) -> Act {
    // Nothing in stock sends these messages or changes the polarity, but its code branches on both.
    if random.one_in(12) { return Act::Polarity(random.below(3)); }
    if random.one_in(30) { return Act::Unknown(0x3202 + random.below(3) as u16); }
    match random.below(8) {
        0..=2 => Act::Request(if random.one_in(12) { 7 } else { [0, 1, 1, 2, 2, 3, 3, 4, 5, 6][random.below(10) as usize] }, !random.one_in(4)),
        3 => Act::Expire,
        _ => setting(random),
    }
}
fn setting(random: &mut Random) -> Act {
    let entry = Entry::SETTINGS[random.below(Entry::SETTINGS.len() as u32) as usize];
    // The alternate states lead to lists stock does not have.
    if entry == Entry::Alternate && !random.one_in(6) { return Act::Set(entry, vec![0]); }
    let mut arguments: Vec<u32> = entry.shape().1.iter().map(|largest| if random.one_in(10) { *largest } else { random.below(*largest) }).collect();
    // Three timings and format 1 choose the levels of their own.
    match entry {
        Entry::Timing if random.one_in(2) => arguments[0] = [2, 4, 9][random.below(3) as usize],
        Entry::Configure if random.one_in(3) => arguments = vec![random.below(13), random.below(4), random.below(2), 0, 0, 0],
        Entry::Configure if random.one_in(2) => arguments = vec![0, 0, random.below(2), 0, 0, 0],
        _ => {}
    }
    Act::Set(entry, arguments)
}

/// Does `act`, then lets the task work until it waits for a message. `None` where the guest cannot go on.
fn perform(guest: &mut Guest, act: &Act, during: &mut Random) -> Result<Option<Halt>> {
    match act {
        Act::Request(command, completes) => {
            if guest.setting(Entry::Request, &[*command, if *completes { COMPLETION } else { 0 }])? != Halt::Returned { return Err("a request does not return".into()); }
        }
        Act::Expire => if let Some(action) = guest.state.get_mut().refresh { guest.call(action, &[])?; },
        Act::Set(entry, arguments) => { let halt = guest.setting(*entry, arguments)?; if halt != Halt::Returned { return Ok(Some(halt)); } }
        Act::Polarity(value) => put(&*guest.cpu, BLOCK + 0x24c, &[*value])?,
        Act::Unknown(operation) => guest.state.get_mut().messages.push_back((*operation, Vec::new())),
    }
    let mut waiting = guest.state.get_mut().messages.is_empty();
    let mut halted = Halt::Receiving;
    while !waiting {
        if halted == Halt::Receiving {
            let Some((operation, payload)) = guest.state.get_mut().messages.pop_front() else { break };
            put(&*guest.cpu, BLOCK, &[u32::from(operation) | 0x2221_0000, 4 * payload.len() as u32])?;
            let at = word(&*guest.cpu, BLOCK + 8)?;
            put(&*guest.cpu, at, &payload)?;
        } else {
            if during.one_in(5) {
                if let Act::Set(entry, arguments) = setting(during) { let halt = guest.setting(entry, &arguments)?; if halt != Halt::Returned { return Ok(Some(halt)); } }
            }
            if let Some(node) = guest.state.get_mut().submitted.take() { guest.serve(node)?; }
            let mut flags = std::mem::take(&mut guest.state.get_mut().flags);
            if flags != 0 && during.one_in(40) { flags |= 2; }
            if flags == 0 { return Err("waits for an event nobody sends".into()); }
            put(&*guest.cpu, BLOCK + 0x14, &[flags])?;
        }
        halted = guest.resume()?;
        if matches!(halted, Halt::Unbounded | Halt::Stuck) { return Ok(Some(halted)); }
        waiting = halted == Halt::Receiving && guest.state.get_mut().messages.is_empty();
    }
    let block = guest.block()?;
    guest.state.get_mut().effects.push(Effect::Arrived(block));
    Ok(None)
}

#[derive(Default, Serialize)]
struct Outcome { acts: usize, effects: usize, stack: u32, ends: BTreeMap<String, usize>, targets: BTreeSet<u32>, difference: Option<String>, #[serde(skip)] executed: BTreeSet<u32>, #[serde(skip)] stock_executed: BTreeSet<u32> }

fn scenario(stock: &Images<'_>, owned: &Images<'_>, seed: u32) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    let mut random = Random(u64::from(seed) * 0x9e37_79b9 + 77);
    let mut guests = [Guest::open(stock)?, Guest::open(owned)?];
    let mut during = [Random(u64::from(seed) + 5), Random(u64::from(seed) + 5)];
    let refuses = seed % 3 == 0;
    for guest in &mut guests {
        guest.state.get_mut().refuses = refuses;
        guest.setting(Entry::Create, &[ERROR])?;
        guest.start(seed, refuses)?;
    }
    let mut acts = VecDeque::from([Act::Set(Entry::OutputClass, Vec::new())]);
    acts.extend((0..24).map(|_| act(&mut random)));
    let mut stock_ended = false;
    for (index, act) in acts.iter().enumerate() {
        outcome.acts += 1;
        if !stock_ended {
            let end = perform(&mut guests[0], act, &mut during[0]).map_err(|error| format!("stock, act {index} {act:?}: {error}"))?;
            if let Some(end) = end {
                *outcome.ends.entry(format!("{end:?}")).or_default() += 1;
                stock_ended = true;
            }
        }
        let owned = perform(&mut guests[1], act, &mut during[1]);
        let owned_end = match owned { Ok(end) => end, Err(error) => { outcome.difference = Some(format!("act {index} {act:?}: ours {error}")); break } };
        if owned_end.is_some() { outcome.difference = Some(format!("act {index} {act:?}: ours halts")); break; }
        let [stock, owned] = guests.each_mut().map(|guest| std::mem::take(&mut guest.state.get_mut().effects));
        outcome.effects += owned.len();
        if let Some(Effect::Arrived(block)) = owned.last() { outcome.targets.insert(block[7]); if block[6] != 0 { outcome.difference = Some(format!("act {index} {act:?}: ours stays busy")); break; } }
        if !stock_ended && stock != owned {
            let at = stock.iter().zip(&owned).position(|(stock, owned)| stock != owned).unwrap_or(stock.len().min(owned.len()));
            outcome.difference = Some(format!("act {index} {act:?}, effect {at}: stock {:x?}, ours {:x?}", stock.get(at), owned.get(at)));
            break;
        }
    }
    outcome.stock_executed = std::mem::take(&mut guests[0].state.get_mut().executed);
    let state = guests[1].state.get_mut();
    outcome.stack = TASK_STACK - state.lowest.min(TASK_STACK);
    outcome.executed = std::mem::take(&mut state.executed);
    Ok(outcome)
}

#[derive(Serialize)]
struct Report { stock: String, link: String, scenarios: usize, acts: usize, effects: usize, stack: u32, stock_ends: BTreeMap<String, usize>, targets: BTreeSet<u32>,
    differences: Vec<(usize, String)>, faults: usize, unnoticed: Vec<u32>, unexecuted: Vec<u32>, stock_unexecuted: Vec<u32>, passed: bool }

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
    let task = symbol(&elf, "xm1_panel_task")?;
    let stock = Images { stock: &stock_bytes, link: None, mutation: None };
    let owned = Images { stock: &stock_bytes, link: Some((&sections, task)), mutation: None };
    let outcomes = on_threads(count, |seed| scenario(&stock, &owned, seed as u32));
    let mut report = Report { stock: sha256(&stock_bytes), link: sha256(&elf), scenarios: count, acts: 0, effects: 0, stack: 0, stock_ends: BTreeMap::new(), targets: BTreeSet::new(),
        differences: Vec::new(), faults: 0, unnoticed: Vec::new(), unexecuted: Vec::new(), stock_unexecuted: Vec::new(), passed: false };
    let (mut executed, mut stock_executed) = (BTreeSet::new(), BTreeSet::new());
    for (seed, outcome) in outcomes.into_iter().enumerate() {
        let outcome = outcome?;
        report.acts += outcome.acts;
        report.effects += outcome.effects;
        report.stack = report.stack.max(outcome.stack);
        report.targets.extend(outcome.targets);
        for (end, count) in outcome.ends { *report.stock_ends.entry(end).or_default() += count; }
        if let Some(difference) = outcome.difference { report.differences.push((seed, difference)); }
        executed.extend(outcome.executed);
        stock_executed.extend(outcome.stock_executed);
    }
    let code: Vec<(u32, u32)> = sections.iter().flat_map(|(address, bytes)| (*address..).step_by(4).zip(bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let mutations: Vec<(u32, u32)> = code.iter().filter(|(address, _)| executed.contains(address)).filter_map(|(address, word)| fault(*word).map(|word| (*address, word))).collect();
    report.faults = mutations.len();
    if report.differences.is_empty() {
        let noticed = on_threads(mutations.len(), |index| {
            let owned = Images { stock: &stock_bytes, link: Some((&sections, task)), mutation: Some(mutations[index]) };
            (0..count.min(200)).any(|seed| !matches!(scenario(&stock, &owned, seed as u32), Ok(Outcome { difference: None, .. })))
        });
        report.unnoticed = mutations.iter().zip(noticed).filter(|(_, noticed)| !noticed).map(|((address, _), _)| *address).collect();
    }
    report.unexecuted = code.iter().filter(|(address, word)| *address < UNIT[1].0 && !executed.contains(address) && *word != UNDEFINED).map(|(address, _)| *address).collect();
    // Stock's words of the unit that no step ran, data included.
    report.stock_unexecuted = UNIT.iter().flat_map(|(start, end)| (*start..*end).step_by(4)).filter(|address| !stock_executed.contains(address)).collect();
    report.passed = report.differences.is_empty();
    write(output, &serde_json::to_vec(&report).map_err(|error| error.to_string())?)?;
    println!("{}", serde_json::json!({"passed": report.passed, "acts": report.acts, "effects": report.effects, "stack": report.stack, "stock_ends": report.stock_ends, "targets": report.targets,
        "differences": report.differences.len(), "first": report.differences.iter().take(6).collect::<Vec<_>>(), "faults": report.faults, "unnoticed": report.unnoticed.len(), "unexecuted": report.unexecuted.len(), "stock_unexecuted": report.stock_unexecuted.len()}));
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("panel-replay: {error}"); ExitCode::from(2) }
    }
}
