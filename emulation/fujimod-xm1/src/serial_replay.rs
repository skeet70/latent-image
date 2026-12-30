//! Replays the SPI1 transfers a `scanout-pair` role recorded through stock's serial port driver and, given a link,
//! through the owned one: every register access must be the recorded one, in order. Written cases on noise registers
//! cover the ports, errors and refusals no recording holds.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::bridge::{read, sha256, write};
use serde::{Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "serial-replay IMAGE4 LINK_ELF|- RECORDING_DIR FROM_CHECKPOINT TO_CHECKPOINT OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const UNIT: [(u32, u32); 2] = [(0x64a65c, 0x64c61c), (0x64d1f0, 0x64d430)];
/// Functions no stock code refers to, which the image fills.
const DEAD: [(u32, u32); 2] = [(0x64a614, 0x64a65c), (0x64d430, 0x64dc00)];
const UNDEFINED: u32 = 0xe7f0def0;
const RETURN: u32 = 0xe12fff1e;
const NOP: u32 = 0xe320f000;
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
/// The port table and the drivers' handle counter behind it.
const STATE: (u32, usize) = (0x409c2644, 0x1c4);
/// Ours alone: each port's longest wait, as words of `STATE`.
const LONGEST_WAITS: std::ops::Range<usize> = 0x14..0x18;
const PROGRAMS: std::ops::Range<usize> = 0x18..0x70;
const PORTS: u32 = 0xfff84000;
const LATCHES: u32 = 0xfff89000;
const SPI1: (u32, u32) = (0xfff84040, 0xfff84080);
/// SPI1's selects are bit 3 of their latches.
const SPI1_SELECT: u32 = 0x80000;
const END: u32 = 0x60000000;
const OUTPUT: u32 = 0x60001000;
const STACK: u32 = 0x60020000;
const STACK_BYTES: usize = 0x400;
const FIFO: u32 = 0x0c;
const ACKNOWLEDGE: u32 = 0x3311;
/// `bne` to the instruction before it.
const LOOP_BACK: u32 = 0x1afffffd;
const NOISE_STACK: u32 = 0xa5a5a5a5;
const REFUSAL: i32 = -50;
/// The kernel has semaphores 1 to 97.
const SEMAPHORES: u32 = 97;

const WAIT: u32 = 0x724b68;
const SIGNAL: u32 = 0x724c00;
const DMA_OPEN: u32 = 0x665304;
const DMA_CLOSE: u32 = 0x665424;
/// Retained services, how many arguments each reads, and its answer.
const SERVICES: [(u32, usize, u32); 8] =
    [(0x7235d8, 0, 0x53), (0x7236b0, 1, 0), (WAIT, 2, 0), (SIGNAL, 1, 0), (0x723ffc, 1, 0), (DMA_OPEN, 2, 0), (DMA_CLOSE, 1, 0), (0x665880, 1, 0)];
const MASK: u32 = 0x42574;
const UNMASK: u32 = 0x4257c;
const MASK_TOKEN: u32 = 0x40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Kind { Open, Close, Start, Stop, Send, Receive, Status }
impl Kind {
    const ALL: [Self; 7] = [Self::Open, Self::Close, Self::Start, Self::Stop, Self::Send, Self::Receive, Self::Status];
    fn entry(self) -> u32 { self.extent().0 }
    fn extent(self) -> (u32, u32) {
        match self {
            Self::Open => (0x64a65c, 0x64bd1c),
            Self::Close => (0x64bd1c, 0x64bf40),
            Self::Start => (0x64bf40, 0x64c1cc),
            Self::Stop => (0x64c1cc, 0x64c4e0),
            Self::Send => (0x64c4e0, 0x64c61c),
            Self::Receive => (0x64d1f0, 0x64d29c),
            Self::Status => (0x64d29c, 0x64d430),
        }
    }
    /// Stock's first register access on a port with a select.
    fn first_access(self) -> u32 {
        match self {
            Self::Open => 0x64a7f0,
            Self::Close => 0x64bd98,
            Self::Start => 0x64c154,
            Self::Stop => 0x64c288,
            Self::Send => 0x64c5d0,
            Self::Receive => 0x64d278,
            Self::Status => 0x64d324,
        }
    }
    fn at(pc: u32) -> Option<Self> { Self::ALL.into_iter().find(|kind| (kind.extent().0..kind.extent().1).contains(&pc)) }
}

#[derive(Clone, Copy, Debug, Serialize)]
enum Handle { Zero, Latest, Nth(usize) }
#[derive(Clone, Copy, Debug, Serialize)]
struct Step { kind: Kind, handle: Handle, argument: u32, mode: u32, refuse: Option<(u32, usize)> }
impl Step {
    fn new(kind: Kind, handle: Handle, argument: u32) -> Self { Self { kind, handle, argument, mode: 0, refuse: None } }
    fn open(descriptor: u32, mode: u32) -> Self { Self { mode, ..Self::new(Kind::Open, Handle::Zero, descriptor) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct Access { address: u32, write: bool, value: u32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Effect { Device(Access), Service { entry: u32, arguments: [u32; 2] }, Mask, Unmask }

enum Registers { Recorded(std::vec::IntoIter<Access>), Noise(u64) }

struct State {
    registers: Registers,
    effects: Vec<Effect>,
    refuse: Option<(u32, usize)>,
    masked: bool,
    masks: usize,
    instructions: usize,
    /// The instructions, with a round of a pause's two-instruction loop as one.
    paced: usize,
    /// `paced` before each register store.
    stores: Vec<usize>,
    lowest: u32,
    executed: BTreeSet<u32>,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State>, base: u32 }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _contexts: Vec<Box<Context>>, _ram: Backing, handles: Vec<u32>, longest_waits: Option<Vec<u32>> }

fn set(cpu: &dyn Cpu, register: Register, value: u32) -> Result<()> { cpu.write_register(register, &value.to_le_bytes()) }
fn get(cpu: &dyn Cpu, register: Register) -> Result<u32> {
    let mut bytes = [0; 4];
    cpu.read_register(register, &mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
fn word(cpu: &dyn Cpu, address: u32) -> Result<u32> {
    let mut bytes = [0; 4];
    cpu.read_memory(u64::from(address), &mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
fn words(cpu: &dyn Cpu, address: u32, bytes: usize) -> Result<Vec<u32>> {
    let mut buffer = vec![0; bytes];
    cpu.read_memory(u64::from(address), &mut buffer)?;
    Ok(buffer.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect())
}
fn put(cpu: &dyn Cpu, address: u32, words: &[u32]) -> Result<()> {
    cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())
}

impl State {
    fn fail(&mut self, cpu: &dyn Cpu, error: String) {
        self.failure.get_or_insert(error);
        let _ = cpu.stop();
    }
    fn load(&mut self, address: u32) -> Result<u32> {
        let value = match &mut self.registers {
            Registers::Recorded(rows) => match rows.next() {
                Some(Access { address: recorded, write: false, value }) if recorded == address => value,
                other => return Err(format!("reads {address:#x} where the recording has {other:x?}")),
            },
            Registers::Noise(seed) => {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                (*seed >> 16) as u32
            }
        };
        self.effects.push(Effect::Device(Access { address, write: false, value }));
        Ok(value)
    }
    fn store(&mut self, address: u32, value: u32) -> Result<()> {
        let access = Access { address, write: true, value };
        if let Registers::Recorded(rows) = &mut self.registers {
            let recorded = rows.next();
            if recorded != Some(access) { return Err(format!("does {access:x?} where the recording has {recorded:x?}")); }
        }
        self.effects.push(Effect::Device(access));
        self.stores.push(self.paced);
        Ok(())
    }
}

unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let address = context.base + offset as u32;
    let value = if size == 4 { state.load(address) } else { Err(format!("a {size}-byte read of {address:#x}")) };
    value.map_or_else(|error| { state.fail(cpu, error); 0 }, u64::from)
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let address = context.base + offset as u32;
    let done = if size == 4 { state.store(address, value as u32) } else { Err(format!("a {size}-byte store to {address:#x}")) };
    if let Err(error) = done { state.fail(cpu, error); }
}
unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.fail(cpu, error); }
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    if pc == END { return cpu.stop(); }
    if pc == MASK {
        if std::mem::replace(&mut state.masked, true) { return Err("IRQ masked twice".into()); }
        state.masks += 1;
        state.effects.push(Effect::Mask);
        return set(cpu, arm::CORE[0], MASK_TOKEN);
    }
    if pc == UNMASK {
        if !std::mem::replace(&mut state.masked, false) || get(cpu, arm::CORE[0])? != MASK_TOKEN { return Err("IRQ restored without its mask".into()); }
        state.effects.push(Effect::Unmask);
        return Ok(());
    }
    if let Some((entry, count, answer)) = SERVICES.iter().find(|(entry, _, _)| *entry == pc).copied() {
        let mut arguments = [0; 2];
        for (index, value) in arguments.iter_mut().enumerate().take(count) { *value = get(cpu, arm::CORE[index])?; }
        state.effects.push(Effect::Service { entry, arguments });
        let refused = match &mut state.refuse {
            Some((service, after)) if *service == entry => { let now = *after == 0; *after = after.wrapping_sub(1); now }
            _ => entry == WAIT && !(1..=SEMAPHORES).contains(&arguments[0]),
        };
        if entry == DMA_OPEN && !refused { put(cpu, arguments[1], &[0x7700 + arguments[0]])?; }
        return set(cpu, arm::CORE[0], if refused { REFUSAL as u32 } else { answer });
    }
    state.instructions += 1;
    if word(cpu, pc)? != LOOP_BACK { state.paced += 1; }
    state.lowest = state.lowest.min(get(cpu, arm::CORE[13])?);
    state.executed.insert(pc);
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
struct Images<'a> { stock: &'a [u8], link: Option<&'a [(u32, Vec<u8>)]> }

struct Seen { result: u32, output: Vec<u32>, state: Vec<u32>, longest_waits: Vec<u32>, effects: Vec<Effect>, instructions: usize, paced: usize, masks: usize, stack: u32,
    /// `paced` before each register store.
    stores: Vec<usize> }

impl Guest {
    /// Stock's driver where the images hold no link.
    fn open(images: &Images<'_>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        cpu.write_memory(u64::from(IMAGE4), images.stock)?;
        if let Some(sections) = images.link {
            for (start, end) in UNIT.into_iter().chain(DEAD) { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        for entry in SERVICES.map(|(entry, _, _)| entry).into_iter().chain([MASK, UNMASK, END]) { put(&*cpu, entry, &[RETURN])?; }
        let state = Box::new(UnsafeCell::new(State { registers: Registers::Noise(1), effects: Vec::new(), refuse: None, masked: false, masks: 0,
            instructions: 0, paced: 0, stores: Vec::new(), lowest: u32::MAX, executed: BTreeSet::new(), failure: None }));
        let mut contexts: Vec<Box<Context>> = [0, PORTS, LATCHES].into_iter().map(|base| Box::new(Context { cpu: &raw const *cpu, state: &raw const *state, base })).collect();
        for context in &mut contexts {
            let data = (&raw mut **context).cast();
            unsafe {
                if context.base == 0 { cpu.install_hook(Hook::Instruction { callback: instruction, data, range: HookRange::All })?; }
                else { cpu.map_mmio(u64::from(context.base), 0x1000, Mmio { read: load, write: store, data })?; }
            }
        }
        Ok(Self { cpu, state, _contexts: contexts, _ram: ram, handles: Vec::new(), longest_waits: images.link.map(|_| vec![0; LONGEST_WAITS.len()]) })
    }

    /// `programs` is what the DMA programs and completions hold, which only an open for DMA writes.
    fn reset(&mut self, programs: u32) -> Result<()> {
        self.handles.clear();
        if let Some(longest) = &mut self.longest_waits { longest.fill(0); }
        let mut table = [0; STATE.1 / 4];
        table[PROGRAMS].fill(programs);
        put(&*self.cpu, STATE.0, &table)
    }

    /// Fails unless the telemetry holds the longest run of busy reads of each port so far.
    fn check_waits(&mut self, effects: &[Effect], found: &[u32]) -> Result<()> {
        let Some(longest) = &mut self.longest_waits else { return Ok(()) };
        let control = |effect: &Effect| match effect {
            Effect::Device(Access { address, write: false, value }) if address & 0xfffff03f == PORTS => Some(((address >> 6 & 3) as usize, *value)),
            _ => None,
        };
        // The first read belongs to the update that disables the port.
        let polls: Vec<(usize, u32)> = effects.iter().filter_map(control).skip(1).collect();
        if let Some((port, _)) = polls.first() { longest[*port] = longest[*port].max(polls.iter().filter(|(_, value)| value & 1 != 0).count() as u32); }
        if longest == found { Ok(()) } else { Err(format!("longest waits {found:?}, not {longest:?}")) }
    }

    /// `stack` is what the words below the caller's stack pointer hold.
    fn call(&mut self, step: Step, registers: Registers, stack: u32) -> Result<Seen> {
        let handle = match step.handle { Handle::Zero => 0, Handle::Latest => self.handles.last().copied().unwrap_or(0), Handle::Nth(index) => self.handles.get(index).copied().unwrap_or(0) };
        let arguments = match step.kind {
            Kind::Open => [step.argument, step.mode, OUTPUT],
            Kind::Receive | Kind::Status => [handle, OUTPUT, 0],
            _ => [handle, step.argument, 0],
        };
        let state = self.state.get_mut();
        *state = State { registers, effects: Vec::new(), refuse: step.refuse, masked: false, masks: 0, instructions: 0, paced: 0, stores: Vec::new(), lowest: u32::MAX,
            executed: std::mem::take(&mut state.executed), failure: None };
        let cpu = &*self.cpu;
        put(cpu, OUTPUT, &[0x5a5a5a5a; 8])?;
        put(cpu, STACK - STACK_BYTES as u32, &vec![stack; STACK_BYTES / 4])?;
        set(cpu, arm::CPSR, 0x13)?;
        for (index, value) in arguments.into_iter().enumerate() { set(cpu, arm::CORE[index], value)?; }
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let exit = cpu.run(Run { begin: u64::from(step.kind.entry()), until: None, watchdog_us: 10_000_000, instructions: Some(20_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        let at = get(cpu, arm::PC)?;
        if at != END { return Err(format!("stops at {at:#x}")); }
        if state.masked { return Err("returns with IRQ masked".into()); }
        if let Registers::Recorded(rows) = &mut state.registers {
            if let Some(row) = rows.next() { return Err(format!("returns before the recorded {row:x?}")); }
        }
        let output = words(cpu, OUTPUT, 32)?;
        let mut table = words(cpu, STATE.0, STATE.1)?;
        let longest_waits = table[LONGEST_WAITS].to_vec();
        table[LONGEST_WAITS].fill(0);
        if step.kind == Kind::Open && output[0] != 0x5a5a5a5a { self.handles.push(output[0]); }
        let seen = Seen { stores: std::mem::take(&mut state.stores), result: get(cpu, arm::CORE[0])?, output, state: table, longest_waits, effects: std::mem::take(&mut state.effects),
            instructions: state.instructions, paced: state.paced, masks: state.masks, stack: STACK - state.lowest.min(STACK) };
        if matches!(step.kind, Kind::Stop | Kind::Close) { self.check_waits(&seen.effects, &seen.longest_waits)?; }
        Ok(seen)
    }
}

/// Stock ORs a stack word it never set into a send's acknowledgement; ours stores the known flags alone.
fn acknowledgement(before: &Effect, stock: &Effect, owned: &Effect) -> bool {
    match (before, stock, owned) {
        (Effect::Device(Access { write: false, value: old, .. }), Effect::Device(stock), Effect::Device(owned)) =>
            stock.write && owned.write && stock.address == owned.address && owned.address & 0x3f == FIFO
                && owned.value == old & 0xffff0000 | ACKNOWLEDGE && stock.value & owned.value == owned.value,
        _ => false,
    }
}

#[derive(Default, Serialize)]
struct Allowed { acknowledgements: usize }

fn difference(step: Step, stock: &Seen, owned: &Seen, allowed: &mut Allowed) -> Option<&'static str> {
    if stock.result != owned.result { return Some("result"); }
    if stock.output != owned.output { return Some("output"); }
    if stock.state != owned.state { return Some("port table"); }
    if stock.effects.len() != owned.effects.len() { return Some("number of effects"); }
    for (index, (before, after)) in stock.effects.iter().zip(&owned.effects).enumerate() {
        if before == after { continue; }
        if step.kind != Kind::Send || index == 0 || !acknowledgement(&stock.effects[index - 1], before, after) { return Some("effects"); }
        allowed.acknowledgements += 1;
    }
    None
}

/// The words one device was sent and gave back, in order.
#[derive(Default, PartialEq, Serialize)]
struct Stream { sent: Vec<u32>, received: Vec<u32> }
/// By descriptor number.
type Streams = BTreeMap<u32, Stream>;
fn record(streams: &mut Streams, device: u32, seen: &Seen) {
    let stream = streams.entry(device).or_default();
    for effect in &seen.effects {
        match effect {
            Effect::Device(Access { address, write: true, value }) if address & 0xfffff03f == PORTS + 0x1c => stream.sent.push(*value),
            Effect::Device(Access { address, write: false, value }) if address & 0xfffff03f == PORTS + 0x18 => stream.received.push(*value),
            _ => {}
        }
    }
}

#[derive(Default, Serialize)]
struct Cost { calls: usize, instructions: usize, longest: usize, masks: usize, stack: u32 }
impl Cost {
    fn add(&mut self, seen: &Seen) {
        self.calls += 1;
        self.instructions += seen.instructions;
        self.longest = self.longest.max(seen.instructions);
        self.masks += seen.masks;
        self.stack = self.stack.max(seen.stack);
    }
}
type Costs = BTreeMap<Kind, Cost>;

/// A register store by its number in its call.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Store { call: Kind, number: usize }
/// The fewest paced instructions between two stores, without those of the mask and delay services, and ours' largest shortfall.
#[derive(Clone, Copy, Serialize)]
struct Space { from: Store, to: Store, stock: usize, owned: usize, shortfall: usize }
#[derive(Default, Serialize)]
struct Spacing { within_calls: Vec<Space>, across_calls: Vec<Space>,
    /// The last store, with stock's and our instructions since.
    #[serde(skip)] last: Option<(Store, usize, usize)> }
impl Spacing {
    fn note(spaces: &mut Vec<Space>, from: Store, to: Store, stock: usize, owned: usize) {
        let shortfall = stock.saturating_sub(owned);
        match spaces.iter_mut().find(|space| space.from == from && space.to == to) {
            Some(space) => (space.stock, space.owned, space.shortfall) = (space.stock.min(stock), space.owned.min(owned), space.shortfall.max(shortfall)),
            None => spaces.push(Space { from, to, stock, owned, shortfall }),
        }
    }
    /// The registers' noise decides how long a case's stop polls, so there only a recorded stop is compared.
    fn add(&mut self, suite: Suite, call: Kind, stock: &Seen, owned: &Seen) {
        if matches!(suite, Suite::Cases) && call == Kind::Stop { return; }
        let mut before = None;
        for (number, (&stock, &owned)) in stock.stores.iter().zip(&owned.stores).enumerate() {
            let to = Store { call, number };
            if let Some((from, stock_before, owned_before)) = before.replace((to, stock, owned)) {
                Self::note(&mut self.within_calls, from, to, stock - stock_before, owned - owned_before);
            } else if let (Suite::Recording, Some((from, stock_since, owned_since))) = (suite, self.last) {
                Self::note(&mut self.across_calls, from, to, stock_since + stock, owned_since + owned);
            }
        }
        self.last = match (before, self.last) {
            (Some((store, stock_at, owned_at)), _) => Some((store, stock.paced - stock_at, owned.paced - owned_at)),
            (None, last) => last.map(|(store, stock_since, owned_since)| (store, stock_since + stock.paced, owned_since + owned.paced)),
        };
    }
    fn never_closer(&self) -> bool { self.within_calls.iter().chain(&self.across_calls).all(|space| space.shortfall == 0) }
}

struct Recorded { step: Step, rows: Vec<Access> }

#[derive(Deserialize)]
struct Row { cpu: usize, pc: u32, address: u32, write: bool, value: u32 }
#[derive(Deserialize)]
struct Checkpoint { label: String, extra_rows: usize }
#[derive(Deserialize)]
struct Receipt { checkpoints: Vec<Checkpoint> }

/// The complete transfers between two checkpoints, as the calls that made them. A call's argument comes from what it stored.
fn recorded(rows: &[Row], from: usize, to: usize) -> Result<Vec<Recorded>> {
    let mut calls: Vec<Recorded> = Vec::new();
    for row in rows.get(from..to).ok_or("the checkpoints leave the recording")? {
        let Some(kind) = Kind::at(row.pc).filter(|_| row.cpu == 0) else { continue };
        let port = (SPI1.0..SPI1.1).contains(&row.address);
        if !port && (row.address < LATCHES || row.value & SPI1_SELECT == 0) { continue; }
        if row.pc == kind.first_access() && !(kind == Kind::Open && row.write) { calls.push(Recorded { step: Step::new(kind, Handle::Latest, 0), rows: Vec::new() }); }
        let Some(call) = calls.last_mut() else { continue };
        if call.step.kind != kind { return Err(format!("{kind:?} continues at {:#x} inside {:?}", row.pc, call.step.kind)); }
        call.rows.push(Access { address: row.address, write: row.write, value: row.value });
    }
    let first = calls.iter().position(|call| call.step.kind == Kind::Open).ok_or("no transfer starts between the checkpoints")?;
    let last = calls.iter().rposition(|call| call.step.kind == Kind::Close).ok_or("no transfer ends between the checkpoints")?;
    calls.truncate(last + 1);
    calls.drain(..first);
    for index in 0..calls.len() {
        let latest = |offset: u32| calls[index].rows.iter().rev().find(|row| row.write && row.address == SPI1.0 + offset).map(|row| row.value);
        let (argument, mode) = match calls[index].step.kind {
            Kind::Open => {
                let select = calls[index..].iter().find(|call| call.step.kind == Kind::Start).and_then(|call| call.rows.first()).ok_or("an open without a start")?.address;
                let descriptor = match (select, latest(4).ok_or("an open without a clock")? & 0xffff) {
                    (0xfff892c0, 6) => 1,
                    (0xfff89300, 4) => 0,
                    (0xfff89300, 6) => 9,
                    other => return Err(format!("no descriptor for {other:x?}")),
                };
                (descriptor, u32::from(latest(0).ok_or("an open without a format")? & 0x40 == 0))
            }
            Kind::Send => (latest(0x1c).ok_or("a send without a word")?, 0),
            Kind::Start => (1, 0),
            _ => (0, 0),
        };
        (calls[index].step.argument, calls[index].step.mode) = (argument, mode);
    }
    Ok(calls)
}

fn scenarios() -> Vec<Vec<Step>> {
    use {Handle::*, Kind::*};
    let step = Step::new;
    let refusing = |step: Step, service: u32, after: usize| Step { refuse: Some((service, after)), ..step };
    let mut all: Vec<Vec<Step>> = Vec::new();
    for descriptor in (0..15).chain([u32::MAX]) {
        for mode in 0..3 {
            all.push(vec![Step::open(descriptor, mode), step(Status, Latest, 0), step(Receive, Latest, 0), step(Send, Latest, 0x1a5a5), step(Stop, Latest, 0),
                step(Start, Latest, 0x101), step(Start, Latest, 1), step(Status, Latest, 0), step(Send, Latest, 0x23), step(Receive, Latest, 0), step(Stop, Latest, 0),
                step(Start, Latest, 0x100), step(Close, Latest, 0), step(Close, Latest, 0), step(Send, Latest, 1), step(Start, Latest, 1), step(Stop, Latest, 0),
                step(Receive, Latest, 0), step(Status, Latest, 0), Step::open(descriptor, mode), Step::open(descriptor, mode), step(Status, Nth(0), 0), step(Close, Nth(1), 0)]);
        }
    }
    all.push([Close, Start, Stop, Send, Receive, Status].map(|kind| step(kind, Zero, 1)).to_vec());
    for descriptor in [1, 13] {
        let open = Step::open(descriptor, 2);
        all.push(vec![refusing(open, WAIT, 0), open, refusing(step(Close, Latest, 0), SIGNAL, 0), open]);
    }
    for after in [0, 1] { all.push(vec![refusing(Step::open(13, 2), DMA_OPEN, after), step(Start, Latest, 1), step(Stop, Latest, 0), refusing(step(Close, Latest, 0), DMA_CLOSE, after)]); }
    all.push(vec![Step::open(10, 2), Step::open(1, 0), Step::open(13, 2), Step::open(11, 0), step(Start, Nth(2), 9), step(Start, Nth(0), 2), step(Start, Nth(1), 1),
        step(Send, Nth(3), 7), step(Send, Nth(1), 8), step(Stop, Nth(2), 0), step(Close, Nth(2), 0), step(Stop, Nth(0), 0), step(Status, Nth(1), 0),
        step(Close, Nth(0), 0), step(Close, Nth(1), 0), step(Close, Nth(3), 0)]);
    all
}

#[derive(Clone, Copy, Serialize)]
enum Suite { Recording, Cases }
#[derive(Clone, Copy, Serialize)]
enum Role { Stock, Owned }
#[derive(Serialize)]
struct Failure { suite: Suite, index: usize, step: Step, role: Role, what: String }
#[derive(Default, Serialize)]
struct Report { image4: String, link: Option<String>, recording: String, transfers: usize, recorded_calls: usize, recorded_accesses: usize, cases: usize,
    failures: Vec<Failure>, allowed: Allowed, spacing: Spacing, stock: Costs, owned: Costs, longest_waits: Vec<u32>, stock_streams: Streams, owned_streams: Streams, faults: usize, missed: Vec<Mutation>, passed: bool }

/// The stock role alone answers to the recording where there is no link.
fn both(guests: &mut (Guest, Option<Guest>), report: &mut Report, suite: Suite, index: usize, step: Step, registers: &dyn Fn() -> Registers, stack: u32, device: Option<u32>) -> bool {
    let known = report.failures.len();
    let mut failed = |role, what: String| report.failures.push(Failure { suite, index, step, role, what });
    let stock = guests.0.call(step, registers(), stack);
    let owned = guests.1.as_mut().map(|guest| guest.call(step, registers(), stack));
    match (&stock, &owned) {
        (Err(error), _) => failed(Role::Stock, error.clone()),
        (_, Some(Err(error))) => failed(Role::Owned, error.clone()),
        (Ok(stock), Some(Ok(owned))) => {
            if let Some(what) = difference(step, stock, owned, &mut report.allowed) { failed(Role::Owned, what.into()); }
            report.spacing.add(suite, step.kind, stock, owned);
            report.owned.entry(step.kind).or_default().add(owned);
            if let Some(device) = device {
                record(&mut report.owned_streams, device, owned);
                report.longest_waits.clone_from(&owned.longest_waits);
            }
        }
        (Ok(_), None) => {}
    }
    if let Ok(stock) = &stock {
        report.stock.entry(step.kind).or_default().add(stock);
        if let Some(device) = device { record(&mut report.stock_streams, device, stock); }
    }
    report.failures.len() == known
}

/// Stops a suite at its first failure.
fn replay(guests: &mut (Guest, Option<Guest>), report: &mut Report, calls: &[Recorded]) -> Result<bool> {
    guests.0.reset(0)?;
    if let Some(owned) = &mut guests.1 { owned.reset(0)?; }
    let mut device = 0;
    for (index, Recorded { step, rows }) in calls.iter().enumerate() {
        if step.kind == Kind::Open { device = step.argument; }
        // Stock's stack word is whatever makes its recorded acknowledgement.
        let stack = if step.kind == Kind::Send { rows.iter().find(|row| row.write).map_or(0, |row| row.value & 0xffff) } else { 0 };
        if !both(guests, report, Suite::Recording, index, *step, &|| Registers::Recorded(rows.clone().into_iter()), stack, Some(device)) { return Ok(false); }
    }
    Ok(true)
}
fn cases(guests: &mut (Guest, Option<Guest>), report: &mut Report) -> Result<bool> {
    for (scenario, steps) in scenarios().into_iter().enumerate() {
        for seed in 1..=3u64 {
            guests.0.reset(NOISE_STACK)?;
            if let Some(owned) = &mut guests.1 { owned.reset(NOISE_STACK)?; }
            for (index, step) in steps.iter().enumerate() {
                let noise = (seed << 32 | (scenario * 64 + index) as u64).wrapping_mul(0x9e3779b97f4a7c15) | 1;
                report.cases += 1;
                if !both(guests, report, Suite::Cases, scenario * 64 + index, *step, &|| Registers::Noise(noise), NOISE_STACK, None) { return Ok(false); }
            }
        }
    }
    Ok(true)
}

/// The word with its conditional branch inverted, or its store or call dropped.
fn fault(word: u32) -> Option<u32> {
    let (condition, base) = (word >> 28, word >> 16 & 15);
    if condition == 15 { return None; }
    let single = word & 0x0c100000 == 0x04000000 && word & 0x02000010 != 0x02000010;
    let half_or_double = word & 0x0e1000f0 == 0x000000b0 || word & 0x0e1000f0 == 0x000000f0;
    let multiple = word & 0x0e100000 == 0x08000000;
    if (single || half_or_double || multiple) && base != 13 { return Some(NOP); }
    if word & 0x0f000000 == 0x0b000000 || word & 0x0ffffff0 == 0x012fff30 { return Some(NOP); }
    (word & 0x0f000000 == 0x0a000000 && condition != 14).then_some(word ^ 1 << 28)
}

/// The faults in executed words that neither the cases nor `sample` show.
fn missed(images: &Images<'_>, executed: &BTreeSet<u32>, sample: &[Recorded]) -> Result<(usize, Vec<Mutation>)> {
    let sections = images.link.ok_or("faults need a link")?;
    let faults: Vec<Mutation> = sections.iter()
        .flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
        .filter(|(address, _)| executed.contains(address))
        .filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word }))
        .collect();
    let survives = |mutation: Mutation| -> Result<bool> {
        let mut guests = (Guest::open(&Images { link: None, ..*images }, None)?, Some(Guest::open(images, Some(mutation))?));
        let mut report = Report::default();
        Ok(cases(&mut guests, &mut report)? && replay(&mut guests, &mut report, sample)? && report.spacing.never_closer())
    };
    let share = faults.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    let missed = std::thread::scope(|scope| {
        let threads: Vec<_> = faults.chunks(share).map(|faults| scope.spawn(|| {
            faults.iter().filter_map(|fault| survives(*fault).map(|survived| survived.then_some(*fault)).transpose()).collect::<Result<Vec<_>>>()
        })).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Result<Vec<_>>>()
    })?;
    Ok((faults.len(), missed.concat()))
}

/// The allocated program sections of a 32-bit little-endian ELF.
fn sections(bytes: &[u8]) -> Result<Vec<(u32, Vec<u8>)>> {
    let word = |at: usize| bytes.get(at..at + 4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).ok_or("short ELF");
    if bytes.get(..6) != Some(b"\x7fELF\x01\x01".as_slice()) { return Err("not a 32-bit little-endian ELF".into()); }
    let (table, count) = (word(32)? as usize, (word(48)? & 0xffff) as usize);
    let mut found = Vec::new();
    for header in (0..count).map(|index| table + 40 * index) {
        if word(header + 4)? == 1 && word(header + 8)? & 2 != 0 {
            let (address, offset, size) = (word(header + 12)?, word(header + 16)? as usize, word(header + 20)? as usize);
            if size == 0 { continue; }
            if !UNIT.iter().any(|(start, end)| *start <= address && address + size as u32 <= *end) { return Err(format!("the link leaves its extents at {address:#x}")); }
            found.push((address, bytes.get(offset..offset + size).ok_or("section leaves the ELF")?.to_vec()));
        }
    }
    Ok(found)
}

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, link, recording, from, to, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let recording = PathBuf::from(recording);
    let stock = read(&PathBuf::from(image4))?;
    let link = if link == "-" { None } else { Some(read(&PathBuf::from(link))?) };
    let link_sections = link.as_deref().map(sections).transpose()?;
    let json = |error: serde_json::Error| error.to_string();
    let receipt: Receipt = serde_json::from_slice(&read(&recording.join("receipt.json"))?).map_err(json)?;
    let mark = |label: &str| receipt.checkpoints.iter().find(|checkpoint| checkpoint.label == label).map(|checkpoint| checkpoint.extra_rows).ok_or_else(|| format!("no checkpoint {label}"));
    let bytes = read(&recording.join("extra-banks.json"))?;
    let rows: Vec<Row> = serde_json::from_slice(&bytes).map_err(json)?;
    let calls = recorded(&rows, mark(from)?, mark(to)?)?;
    drop(rows);
    let images = Images { stock: &stock, link: link_sections.as_deref() };
    let mut guests = (Guest::open(&Images { link: None, ..images }, None)?, images.link.map(|_| Guest::open(&images, None)).transpose()?);
    let mut report = Report { image4: sha256(&stock), link: link.as_deref().map(sha256), recording: sha256(&bytes),
        transfers: calls.iter().filter(|call| call.step.kind == Kind::Open).count(), recorded_calls: calls.len(),
        recorded_accesses: calls.iter().map(|call| call.rows.len()).sum(), ..Report::default() };
    drop(bytes);
    let replayed = replay(&mut guests, &mut report, &calls)?;
    let costs = (std::mem::take(&mut report.stock), std::mem::take(&mut report.owned));
    let equal = cases(&mut guests, &mut report)?;
    (report.stock, report.owned) = costs;
    if let Some(owned) = guests.1.as_mut().filter(|_| replayed && equal) {
        let executed = std::mem::take(&mut owned.state.get_mut().executed);
        let sample = calls.iter().enumerate().filter(|(_, call)| call.step.kind == Kind::Close).nth(7).map_or(calls.len(), |(index, _)| index + 1);
        (report.faults, report.missed) = missed(&images, &executed, &calls[..sample])?;
    }
    report.passed = replayed && equal && report.spacing.never_closer();
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(json)?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("serial-replay: {error}"); ExitCode::from(2) }
    }
}
