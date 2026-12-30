//! Compares the in-place time services and task creation with stock, one call at a time, over a parent image's bytes.
//! The kernel slots are stubs whose results this program supplies.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::bridge::{read, sha256, write};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "time-oracle PARENT_FFBOOT IMAGE4 TIME_ELF SUBMISSION_BIN OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const CODE: (u32, u32) = (0x40000, 0xbf1a00);
const START_UP_CLEAR: (u32, u32) = (0x89ec00, 0xaca400);
const TIME: [(u32, u32); 2] = [(0x64e918, 0x64ebd0), (0x69b1a0, 0x69c77c)];
const SUBMISSION: (u32, u32) = (0x725dd8, 0x72612c);
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const RETURN: u32 = 0xe12fff1e;

/// Pages of `bx lr`: the kernel slots, the hooks image 4 calls through a word, and the callbacks the rows register.
const STUBS: u32 = 0x60000000;
const RECEIVE: u32 = STUBS + 0xc8;
const HOOKS: u32 = STUBS + 0x2000;
const CALLBACKS: u32 = STUBS + 0x3000;
const END: u32 = STUBS + 0x4000;
const ROOT: u32 = 0x60010000;
const BLOCK: u32 = 0x60020000;
const OUTPUTS: u32 = 0x60021000;
const DESCRIPTOR: u32 = 0x60022000;
const STACK: u32 = 0x60040000;
const SECOND_STACK: u32 = 0x60050000;

const TIMER_STATE: (u32, usize) = (0x95aa9c, 0x304);
const INTERRUPT_STATE: (u32, usize) = (0x940e9c, 1024);
const TICKS: u32 = 0x96e97c;
/// Stock's delay control: the timer handle, then a semaphore, ticks and done word for each task number from 0.
const DELAY_CONTROL: (u32, u32) = (0x954de4, 0x9552d4);
/// Stock and owned publish their own delay tick as the delay timer's callback.
const DELAY_TICK: u32 = 0x69c03c;
/// Retained services both roles call, their results, and the words behind the last argument register given.
const SERVICES: [(u32, u32, Option<(usize, usize)>); 9] = [(0x7247ac, 5, None), (0x724cdc, 0, Some((1, 2))), (0x724f08, 0, None), (0x725dd8, 0, Some((0, 7))),
    (0x72612c, 0, None), (0x655b28, 0, None), (0x655ccc, 0, Some((1, 4))), (0x655fe8, 0, None), (0x655c24, 0, None)];
/// Retained code both roles run, and how many arguments of each are compared: the error log, the device log, the
/// copy, the fill, the cache clean, and the claim and release of a lock word.
const OBSERVED: [(u32, usize); 8] = [(0x726c74, 2), (0x7221c8, 3), (COPIES[0], 3), (COPIES[1], 3), (0x41a34, 3), (0x42634, 2), (CLAIM, 2), (0x427fc, 1)];
const CLAIM: u32 = 0x427d4;
/// Two copies with the same arguments: the kernel wrappers call the first, ours the second.
const COPIES: [u32; 2] = [0x722054, 0x89d908];
/// The unit's code addresses that leave it, stock's and ours.
const CODE_WORDS: [(u32, &str); 6] = [(0x69bde4, "xm1_time_tick"), (DELAY_TICK, "xm1_time_delay_tick"), (0x69c2b0, "xm1_time_delay_task"),
    (0x69c304, "xm1_time_notify_delay"), (0x69c4d8, "xm1_time_notify_timer"), (0x69c5d4, "xm1_time_timer_task")];
/// Words of stock's that both roles keep: the service views, the task arguments and the last kernel error.
const SHARED: [(u32, usize); 4] = [(0x95dc08, 6), (0x96bd40, 6), (0x89f76c, 5), (0x40a0f82c, 1)];
const MESSAGES: u32 = 4;
/// The shared panic's svc, and the unit of the services' start.
const PANIC: u32 = 0xef57544e;
const TIME_START: u32 = 0x21;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }

struct Elf { sections: Vec<(u32, Vec<u8>)>, symbols: BTreeMap<String, u32> }
impl Elf {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or("short ELF");
        if bytes.get(..6) != Some(b"\x7fELF\x01\x01".as_slice()) { return Err("not a 32-bit little-endian ELF".into()); }
        let count = u32::from(u16::from_le_bytes(bytes[48..50].try_into().unwrap()));
        let table = word(32)?;
        let mut headers = Vec::new();
        for index in 0..count {
            let mut header = [0u32; 10];
            for (field, value) in header.iter_mut().enumerate() { *value = word((table + 40 * index) as usize + 4 * field)?; }
            headers.push(header);
        }
        let body = |header: &[u32; 10]| bytes.get(header[4] as usize..(header[4] + header[5]) as usize).ok_or("section leaves the ELF");
        let (mut sections, mut symbols) = (Vec::new(), BTreeMap::new());
        for header in &headers {
            match header[1] {
                1 if header[2] & 2 != 0 => sections.push((header[3], body(header)?.to_vec())),
                2 => {
                    let names = body(&headers[header[6] as usize])?;
                    for entry in body(header)?.chunks_exact(16) {
                        let at = |o: usize| u32::from_le_bytes(entry[o..o + 4].try_into().unwrap());
                        let name = names[at(0) as usize..].split(|byte| *byte == 0).next().unwrap();
                        symbols.insert(String::from_utf8_lossy(name).into_owned(), at(4));
                    }
                }
                _ => {}
            }
        }
        Ok(Self { sections, symbols })
    }
    fn symbol(&self, name: &str) -> Result<u32> { self.symbols.get(name).copied().ok_or_else(|| format!("missing symbol {name}")) }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Slot { offset: u32, arguments: [u32; 3], message: Vec<u32> }, Service { entry: u32, argument: u32, words: Vec<u32> }, Hook { entry: u32, word: u32 }, Callback(u32) }

#[derive(Clone, Copy)]
struct Actor { handler: bool, task: u32 }

/// Where the second caller runs: before an instruction, before one with dispatch enabled, or as a registered callback.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Preempt { Never, Before(usize), Dispatched(usize), Callback(u32) }
const DISPATCH_DISABLE: u32 = 0x140;
const DISPATCH_ENABLE: u32 = 0x144;

struct State {
    actor: Actor,
    core_masked: bool,
    dispatch_disabled: bool,
    lock: u32,
    entered: usize,
    since: Option<usize>,
    holds: Vec<usize>,
    lowest: u32,
    effects: Vec<Effect>,
    executed: BTreeSet<u32>,
    preempt: Preempt,
    preempted: bool,
    /// The slot or service whose next call fails.
    refuse: Option<u32>,
    /// The unit and line of the shared panic the call ended in.
    halted: Option<(u32, u32)>,
    /// Receives left before a service task's loop is stopped.
    messages: u32,
    codes: Vec<(u32, u32)>,
    stores: Vec<(u32, u32)>,
    /// Cache lines of the unit's state, each with whether the uncached alias reached it.
    lines: BTreeSet<(u32, bool)>,
    failure: Option<String>,
}
/// The CPU drops first: its hook and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

fn set(cpu: &dyn Cpu, register: Register, value: u32) -> Result<()> { cpu.write_register(register, &value.to_le_bytes()) }
fn get(cpu: &dyn Cpu, register: Register) -> Result<u32> {
    let mut bytes = [0; 4];
    cpu.read_register(register, &mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.failure = Some(error); let _ = cpu.stop(); }
}

unsafe fn memory(access: Access, address: u64, _: i32, value: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let state = unsafe { &mut *(*context.state).get() };
    let (address, alias) = (address as u32 & !ALIAS, address as u32 & ALIAS != 0);
    let timers = (TIMER_STATE.0..TIMER_STATE.0 + TIMER_STATE.1 as u32).contains(&address);
    if access == Access::Write && timers { state.stores.push((address, value as u32)); }
    if timers || (DELAY_CONTROL.0..DELAY_CONTROL.1).contains(&address) { state.lines.insert((address & !31, alias)); }
}

fn words(cpu: &dyn Cpu, address: u32, count: usize) -> Result<Vec<u32>> {
    let mut bytes = vec![0; 4 * count];
    cpu.read_memory(u64::from(address), &mut bytes)?;
    Ok(bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect())
}
impl State {
    /// `words` with the unit's code addresses given as stock's.
    fn stock(&self, mut words: Vec<u32>) -> Vec<u32> {
        for word in &mut words { if let Some((_, stock)) = self.codes.iter().find(|(owned, _)| owned == word) { *word = *stock; } }
        words
    }
    fn answer(&mut self, call: u32, result: u32) -> u32 {
        if self.refuse != Some(call) { return result; }
        self.refuse = None;
        // The signal slot, 0x6c, has its own code so its report shows in the error word.
        (if call == 0x6c { -28i32 } else { -50 }) as u32
    }
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    if pc == END { return cpu.stop(); }
    let here = match state.preempt { Preempt::Never => false, Preempt::Before(at) => at == state.entered, Preempt::Dispatched(at) => at == state.entered && !state.dispatch_disabled, Preempt::Callback(at) => at == pc };
    if here && !state.core_masked && !state.preempted {
        state.preempted = true;
        return cpu.stop();
    }
    state.entered += 1;
    state.lowest = state.lowest.min(get(cpu, arm::CORE[13])?);
    if !(STUBS..END).contains(&pc) {
        state.executed.insert(pc);
        if words(cpu, pc, 1)? == [PANIC] {
            state.halted = Some((get(cpu, arm::CORE[0])?, get(cpu, arm::CORE[1])?));
            return cpu.stop();
        }
        if let Some((_, result, block)) = SERVICES.iter().find(|(service, _, _)| *service == pc) {
            if words(cpu, pc, 1)? == [RETURN] {
                let block = match block { Some((register, count)) => state.stock(words(cpu, get(cpu, arm::CORE[*register])?, *count)?), None => Vec::new() };
                // Each role has its own name string. Stock leaves the flags word unset, and only one value of it counts.
                let block = if pc == 0x725dd8 { [&block[..1], &block[2..6], &[u32::from(block[6] == 0xa5f0a5f0)]].concat() } else { block };
                let argument = if matches!(pc, 0x725dd8 | 0x7247ac) { 0 } else { get(cpu, arm::CORE[0])? };
                state.effects.push(Effect::Service { entry: pc, argument, words: block });
                let result = state.answer(pc, *result);
                return set(cpu, arm::CORE[0], result);
            }
        }
        if let Some((_, count)) = OBSERVED.iter().find(|(entry, _)| *entry == pc) {
            if pc == CLAIM && !state.core_masked { return Err("lock claimed with IRQ unmasked".into()); }
            let words = (1..*count).map(|index| get(cpu, arm::CORE[index])).collect::<Result<_>>()?;
            let entry = if pc == COPIES[0] { COPIES[1] } else { pc };
            state.effects.push(Effect::Service { entry, argument: get(cpu, arm::CORE[0])?, words });
        }
        return Ok(());
    }
    if pc >= CALLBACKS { state.effects.push(Effect::Callback(pc)); return Ok(()); }
    if pc >= HOOKS {
        let argument = get(cpu, arm::CORE[0])?;
        // The first hook takes a message header, the second an error.
        let word = if pc == HOOKS { words(cpu, argument, 1)?[0] } else { argument };
        state.effects.push(Effect::Hook { entry: pc, word });
        return Ok(());
    }
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let mut result = 0;
    match pc - STUBS { DISPATCH_DISABLE => state.dispatch_disabled = true, DISPATCH_ENABLE => state.dispatch_disabled = false, _ => {} }
    match pc - STUBS {
        0x148 => result = u32::from(state.actor.handler),
        0x16c => result = if state.actor.handler { 0 } else { state.actor.task },
        0x164 => { result = if state.core_masked { 0xd3 } else { 0x53 }; state.core_masked = true; }
        0x168 => state.core_masked = argument(0)? & 0x80 != 0,
        0x1624 => result = state.lock,
        0x161c => {
            if state.lock != 0 { return Err(format!("try-lock with {:#x} held", state.lock)); }
            if !state.core_masked { return Err("lock claimed with IRQ unmasked".into()); }
            state.lock = argument(1)?;
            state.since = Some(state.entered);
        }
        0x1620 => {
            state.lock = 0;
            state.holds.push(state.entered - state.since.take().ok_or("release without a claim")?);
        }
        0x170 => {
            cpu.write_memory(u64::from(BLOCK), &[0xa5; 16])?;
            cpu.write_memory(u64::from(argument(1)?), &BLOCK.to_le_bytes())?;
        }
        0xc8 => {
            if state.messages == 0 { return cpu.stop(); }
            state.messages -= 1;
            if state.refuse == Some(0xc8) { return set(cpu, arm::CORE[0], state.answer(0xc8, 0)); }
            // One tick, one operation neither service knows, which carries a payload.
            let header = if state.messages % 2 == 1 { 0x06000000 | if state.actor.task == 6 { 0x1600 } else { 0x1900 } } else { 0x0600ffff };
            cpu.write_memory(u64::from(BLOCK), &[0u32, header, if header == 0x0600ffff { 4 } else { 0 }, 0x11223344].iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?;
            cpu.write_memory(u64::from(argument(1)?), &BLOCK.to_le_bytes())?;
        }
        0x1618 => {}
        offset => {
            let mut message = Vec::new();
            if matches!(offset, 0xac | 0xb0) { message = words(cpu, BLOCK + 4, 2)?; }
            if let Some(count) = match offset { 0 => Some(6), 0x80 => Some(2), 0x160 => Some(3), _ => None } { message = words(cpu, argument(1)?, count)?; }
            let mut arguments = [0; 3];
            for (index, value) in arguments.iter_mut().enumerate().take(read_arguments(offset)) { *value = argument(index)?; }
            state.effects.push(Effect::Slot { offset, arguments, message });
        }
    }
    let result = state.answer(pc - STUBS, result);
    set(cpu, arm::CORE[0], result)
}

/// How many registers the slot's service reads, without the pointer to a block the effect holds as its message.
fn read_arguments(offset: u32) -> usize {
    match offset {
        0x140 | 0x144 => 0,
        0x6c | 0x70 | 0x158 | 0x15c | 0x160 => 1,
        0x7c | 0xac | 0xb0 | 0xf8 => 2,
        _ => 3,
    }
}

#[derive(Clone, Copy)]
struct Call { entry: u32, arguments: [u32; 4], actor: Actor }

#[derive(Clone, Serialize)]
struct Measure { result: u32, instructions: usize, holds: Vec<usize>, stack: u32 }

#[derive(Clone, PartialEq, Eq)]
struct Seen { result: Option<u32>, effects: Vec<Effect>, timers: Vec<u8>, interrupts: Vec<u8>, outputs: Vec<u32>, ticks: u32, waiting: Vec<u32>, shared: Vec<u32>, halted: Option<(u32, u32)>, released: bool, stores: Vec<(u32, u32)> }

struct Images<'a> { parent: &'a [u8], time: &'a Elf, submission: &'a [u8] }
#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }

impl Guest {
    fn open(images: &Images<'_>, role: Role, tasks: bool, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(STUBS), 0x60000, 7)?;
        let at = |address: u32, bytes: &[u8]| cpu.write_memory(u64::from(address), bytes);
        let words = |address: u32, words: &[u32]| at(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        at(CODE.0, &images.parent[CODE.0 as usize..CODE.1 as usize])?;
        at(START_UP_CLEAR.0, &vec![0; (START_UP_CLEAR.1 - START_UP_CLEAR.0) as usize])?;
        if role == Role::Owned && !tasks {
            for (start, end) in TIME { words(start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in &images.time.sections { at(*address, bytes)?; }
        }
        if role == Role::Owned && tasks { at(SUBMISSION.0, images.submission)?; }
        if !tasks { for (service, _, _) in SERVICES { words(service, &[RETURN])?; } }
        if let Some(mutation) = mutation { words(mutation.address, &[mutation.word])?; }
        words(STUBS, &vec![RETURN; 0x4000 / 4])?;
        words(ROOT, &(0..0x1628 / 4).map(|slot| STUBS + 4 * slot).collect::<Vec<_>>())?;
        words(0x96bd20, &[ROOT, ROOT])?;
        for (index, word) in [0x4089ea94, 0x4089ea8c].into_iter().enumerate() { words(word, &[HOOKS + 4 * index as u32])?; }
        words(0x40a0fa50, &[20; 120])?;
        // The storage cursor start-up sets, at the pool's base.
        words(0x4089ea98, &[0x40a10200])?;
        let actor = Actor { handler: false, task: 9 };
        let codes = if role == Role::Owned && !tasks { CODE_WORDS.iter().map(|(stock, symbol)| Ok((images.time.symbol(symbol)?, *stock))).collect::<Result<_>>()? } else { Vec::new() };
        let state = Box::new(UnsafeCell::new(State { actor, core_masked: false, dispatch_disabled: false, lock: 0, entered: 0, since: None, holds: Vec::new(), lowest: u32::MAX,
            effects: Vec::new(), executed: BTreeSet::new(), preempt: Preempt::Never, preempted: false, refuse: None, halted: None, messages: 0, codes, stores: Vec::new(), lines: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        unsafe { cpu.install_hooks(&[Hook::Instruction { callback: instruction, data: (&raw mut *context).cast(), range: HookRange::All },
            Hook::Memory { callback: memory, data: (&raw mut *context).cast(), read: true, write: true, range: HookRange::All }])? };
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
    fn state(&mut self) -> &mut State { self.state.get_mut() }
    fn bytes(&self, address: u32, len: usize) -> Result<Vec<u8>> {
        let mut bytes = vec![0; len];
        self.cpu.read_memory(u64::from(address), &mut bytes)?;
        Ok(bytes)
    }
    fn word(&self, address: u32) -> Result<u32> { Ok(u32::from_le_bytes(self.bytes(address, 4)?.try_into().unwrap())) }

    fn resume(&mut self, pc: u32) -> Result<()> {
        let exit = self.cpu.run(Run { begin: u64::from(pc), until: None, watchdog_us: 10_000_000, instructions: Some(400_000) });
        if let Some(failure) = self.state().failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        Ok(())
    }
    fn begin(&mut self, call: Call, stack: u32) -> Result<()> {
        self.state().actor = call.actor;
        set(&*self.cpu, arm::CPSR, 0x13)?;
        for (index, value) in call.arguments.into_iter().enumerate() { set(&*self.cpu, arm::CORE[index], value)?; }
        self.cpu.write_memory(u64::from(stack - 0x1000), &[0xa5; 0x1000])?;
        set(&*self.cpu, arm::CORE[13], stack)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        self.resume(call.entry)
    }
    fn finished(&self) -> Result<bool> { Ok(unsafe { &*self.state.get() }.halted.is_some() || matches!(get(&*self.cpu, arm::PC)?, END | RECEIVE)) }

    /// Runs `call`, and `others` to their end where `preempt` says if IRQ is unmasked there.
    fn call(&mut self, call: Call, preempt: Preempt, others: &[Call]) -> Result<(Measure, bool)> {
        let handler = call.actor.handler;
        let state = self.state();
        (state.entered, state.since, state.lowest, state.preempted, state.halted) = (0, None, u32::MAX, false, None);
        state.holds.clear();
        state.effects.clear();
        state.stores.clear();
        state.preempt = preempt;
        // A handler runs under the vector's lock.
        state.lock = if handler { 0x11 } else { 0 };
        self.begin(call, STACK)?;
        let preempted = self.state().preempted;
        if preempted {
            let mut saved = [0; 16];
            for (index, value) in saved.iter_mut().enumerate() { *value = get(&*self.cpu, arm::CORE[index])?; }
            let flags = get(&*self.cpu, arm::CPSR)?;
            for other in others {
                self.begin(*other, SECOND_STACK)?;
                if !self.finished()? { return Err("the second caller did not return".into()); }
            }
            self.state().actor = call.actor;
            set(&*self.cpu, arm::CPSR, flags)?;
            for (index, value) in saved.into_iter().take(15).enumerate() { set(&*self.cpu, arm::CORE[index], value)?; }
            self.resume(saved[15])?;
        }
        if !self.finished()? { return Err(format!("the call stopped at {:#x}", get(&*self.cpu, arm::PC)?)); }
        let result = get(&*self.cpu, arm::CORE[0])?;
        let state = self.state();
        Ok((Measure { result, instructions: state.entered, holds: state.holds.clone(), stack: STACK.saturating_sub(state.lowest) }, preempted))
    }
}

struct Observed {
    name: &'static str,
    measure: Measure,
    seen: Seen,
    counters: [u32; 4],
    /// The panic's line where ours stops and stock returns a failure or goes on without the services.
    stops: Option<u32>,
}
struct Suite<'a> { guest: Guest, images: &'a Images<'a>, role: Role, rows: Vec<Observed> }
const TASK: Actor = Actor { handler: false, task: 1 };
const TIMER_TASK: Actor = Actor { handler: false, task: 9 };
const HANDLER: Actor = Actor { handler: true, task: 0 };

impl Suite<'_> {
    fn push(&mut self, name: &'static str, measure: Measure, seen: Seen) -> Result<()> {
        let counters = telemetry(self)?;
        self.rows.push(Observed { stops: None, name, measure, seen, counters });
        Ok(())
    }
    fn entry(&self, stock: u32, symbol: &str) -> Result<u32> { if self.role == Role::Owned { self.images.time.symbol(symbol) } else { Ok(stock) } }
    fn waiting(&mut self) -> Result<Vec<u32>> {
        if self.role == Role::Owned {
            let at = *self.images.time.symbols.iter().find(|(name, _)| name.contains("6DELAYS")).ok_or("missing delay state")?.1;
            return words(&*self.guest.cpu, at, 104);
        }
        let control = words(&*self.guest.cpu, DELAY_CONTROL.0 + 16, 3 * 104)?;
        Ok(control.chunks_exact(3).map(|task| if task[0] == 0 || task[2] != 0 { 0 } else { task[1] }).collect())
    }
    fn seen(&mut self, result: Option<u32>, handler: bool) -> Result<Seen> {
        let mut timers = self.guest.bytes(TIMER_STATE.0, TIMER_STATE.1)?;
        for word in timers.chunks_exact_mut(4) {
            let stock = self.guest.state().stock(vec![u32::from_le_bytes((&*word).try_into().unwrap())]);
            word.copy_from_slice(&stock[0].to_le_bytes());
        }
        let interrupts = self.guest.bytes(INTERRUPT_STATE.0, INTERRUPT_STATE.1)?;
        let outputs = words(&*self.guest.cpu, OUTPUTS, 2)?;
        let ticks = self.guest.word(TICKS)?;
        let waiting = self.waiting()?;
        let mut shared = Vec::new();
        for (address, count) in SHARED { shared.extend(words(&*self.guest.cpu, address, count)?); }
        // A failed creation leaves the delay task's argument unread, and stock leaves it unwritten.
        let state = self.guest.state();
        if result.is_none_or(|result| (result as i32) < 0) || state.halted.is_some() { shared[12] = 0; }
        let stores = state.stores.clone();
        Ok(Seen { result, effects: state.effects.clone(), timers, interrupts, outputs, ticks, waiting, shared: state.stock(shared), halted: state.halted, stores, released: !state.core_masked && state.lock == if handler { 0x11 } else { 0 } })
    }
    /// `returns` is whether stock's callers read r0.
    fn row(&mut self, name: &'static str, entry: u32, arguments: [u32; 4], actor: Actor, returns: bool) -> Result<u32> {
        let (measure, _) = self.guest.call(Call { entry, arguments, actor }, Preempt::Never, &[])?;
        let result = measure.result;
        let seen = self.seen(returns.then_some(result), actor.handler)?;
        self.push(name, measure, seen)?;
        Ok(result)
    }
    /// A start that stock lets fail and ours ends in the panic of `line`.
    fn stops(&mut self, name: &'static str, entry: u32, argument: u32, actor: Actor, returns: bool, line: u32) -> Result<()> {
        self.row(name, entry, [argument, 0, 0, 0], actor, returns)?;
        self.rows.last_mut().ok_or("no row")?.stops = Some(line);
        Ok(())
    }
    /// One interrupt line's post: accepted, without a block, and refused.
    fn posts(&mut self, names: [&'static str; 3], entry: u32) -> Result<()> {
        for (name, refuse) in names.into_iter().zip([None, Some(0x170), Some(0xb0)]) {
            self.guest.state().refuse = refuse;
            self.row(name, entry, [0; 4], HANDLER, false)?;
        }
        Ok(())
    }

    fn time(&mut self) -> Result<()> {
        let (tick, delay_tick) = (self.entry(0x69bde4, "xm1_time_tick")?, self.entry(DELAY_TICK, "xm1_time_delay_tick")?);
        let (timer_post, delay_post) = (self.entry(0x69c4d8, "xm1_time_notify_timer")?, self.entry(0x69c304, "xm1_time_notify_delay")?);
        self.row("start before initialize", 0x69b328, [1, 1, CALLBACKS, OUTPUTS], TASK, true)?;
        self.row("initialize", 0x69b1a0, [CALLBACKS, 0, 0, 0], TASK, true)?;
        self.posts(["line 34 posts", "line 34 posts, no block", "line 34 posts, refused"], timer_post)?;
        self.posts(["line 33 posts", "line 33 posts, no block", "line 33 posts, refused"], delay_post)?;
        self.row("tick, none active", tick, [0; 4], TIMER_TASK, false)?;
        for (name, index, period) in [("start 0 ms", 0, 0), ("start 1 ms", 1, 1), ("start 7 ms", 2, 7), ("start 1,000 ms", 3, 1000)] {
            self.row(name, 0x69b328, [period, u32::from(index != 1), CALLBACKS + 4 * index, OUTPUTS + 4 * index], TASK, true)?;
        }
        for index in 4..32 { self.row("start until full", 0x69b328, [100, 1, CALLBACKS + 4 * index, OUTPUTS + 4 * index], TASK, true)?; }
        self.row("start with no free slot", 0x69b328, [1, 1, CALLBACKS, OUTPUTS + 0x80], TASK, true)?;
        for _ in 0..6 { self.row("tick, 32 active", tick, [0; 4], TIMER_TASK, false)?; }
        let handles = self.guest.bytes(OUTPUTS, 128)?;
        let handle = |index: usize| u32::from_le_bytes(handles[4 * index..4 * index + 4].try_into().unwrap());
        self.row("cancel", 0x69b7a4, [handle(31), 0, 0, 0], TASK, true)?;
        self.row("cancel a stale handle", 0x69b7a4, [handle(31), 0, 0, 0], TASK, true)?;
        self.row("cancel 0", 0x69b7a4, [0; 4], TASK, true)?;
        for index in 4..31 { self.row("cancel the rest", 0x69b7a4, [handle(index), 0, 0, 0], TASK, true)?; }
        self.row("start without a callback", 0x69b328, [1, 0, 0, OUTPUTS + 0x84], TASK, true)?;
        for _ in 0..3 { self.row("tick, few active", tick, [0; 4], TIMER_TASK, false)?; }
        self.row("clock", 0x69bdc0, [0; 4], TASK, true)?;
        self.row("ticks", 0x69c628, [0; 4], TASK, true)?;
        self.row("delay 10 ms, first", 0x69b9c4, [10, 0, 0, 0], Actor { task: 5, ..TASK }, true)?;
        for task in [1, 32, 33, 64, 65, 103, 104] { self.row("delay, more tasks", 0x69b9c4, [task % 3 * 4, 0, 0, 0], Actor { task, ..TASK }, true)?; }
        for _ in 0..7 { self.row("delay tick", delay_tick, [0; 4], TIMER_TASK, false)?; }
        for (name, slot) in [("delay, wait refused", 0x7c), ("delay, dispatch disable refused", 0x140), ("delay, no semaphore", 0x7247ac)] {
            self.guest.state().refuse = Some(slot);
            self.row(name, 0x69b9c4, [5, 0, 0, 0], Actor { task: if slot == 0x7247ac { 77 } else { 5 }, ..TASK }, true)?;
        }
        self.row("delay without its semaphore, again", 0x69b9c4, [5, 0, 0, 0], Actor { task: 77, ..TASK }, true)?;
        for _ in 0..2 {
            self.guest.state().refuse = Some(0x6c);
            self.row("delay tick, signal refused", delay_tick, [0; 4], TIMER_TASK, false)?;
        }
        for _ in 0..3 { self.row("delay tick", delay_tick, [0; 4], TIMER_TASK, false)?; }
        self.row("delay 0 ms, again", 0x69b9c4, [0; 4], Actor { task: 5, ..TASK }, true)?;
        for _ in 0..2 { self.row("delay tick", delay_tick, [0; 4], TIMER_TASK, false)?; }
        for (name, source, index) in [("attach", 7, 0x88), ("attach, second line", 8, 0x8c), ("attach a taken line", 7, 0x90), ("attach source 200", 200, 0x94)] {
            self.row(name, 0x64e918, [source, CALLBACKS, OUTPUTS + index, 0], TASK, true)?;
        }
        self.row("attach without a handler", 0x64e918, [9, 0, OUTPUTS + 0x98, 0], TASK, true)?;
        self.row("attach in a handler", 0x64e918, [9, CALLBACKS, OUTPUTS + 0x98, 0], HANDLER, true)?;
        let line = self.guest.word(OUTPUTS + 0x88)?;
        self.row("release", 0x64eb20, [line, 0, 0, 0], TASK, true)?;
        self.row("release a stale handle", 0x64eb20, [line, 0, 0, 0], TASK, true)?;
        self.row("release 0", 0x64eb20, [0; 4], TASK, true)?;
        self.row("create the delay task", 0x69c364, [CALLBACKS, 0, 0, 0], TASK, true)?;
        self.row("arm the delay device", 0x69c430, [1, CALLBACKS + 8, 0, 0], TASK, true)?;
        let (delay_task, timer_task) = (self.entry(0x69c2b0, "xm1_time_delay_task")?, self.entry(0x69c5d4, "xm1_time_timer_task")?);
        for (names, entry, argument, task) in [(["delay task", "delay task, first receive fails"], delay_task, 0x89f76c, 6), (["timer task", "timer task, first receive fails"], timer_task, 0x89f770, 9)] {
            for (name, refuse) in names.into_iter().zip([None, Some(0xc8)]) {
                self.guest.state().messages = MESSAGES;
                self.guest.state().refuse = refuse;
                self.row(name, entry, [argument, 0, 0, 0], Actor { task, ..TASK }, false)?;
            }
        }
        self.posts(["line 34 posts, fault callback set", "line 34 posts, no block, fault callback set", "line 34 posts, refused, fault callback set"], timer_post)?;
        self.posts(["line 33 posts, fault callback set", "line 33 posts, no block, fault callback set", "line 33 posts, refused, fault callback set"], delay_post)?;
        for (name, entry, refuse) in [("arm, device busy", 0x69c430, 0x655b28), ("arm, device refuses", 0x69c430, 0x655ccc), ("disarm, device refuses", 0x69c4a4, 0x655fe8),
            ("delete, queue refused", 0x69c3f8, 0x724f08), ("shutdown, device refuses", 0x69b228, 0x655fe8)] {
            self.guest.state().refuse = Some(refuse);
            self.row(name, entry, [1, CALLBACKS + 8, 0, 0], TASK, true)?;
        }
        for (name, refuse, line) in [("create, queue refused", 0x724cdc, 4050), ("create, task refused", 0x725dd8, 2050)] {
            self.guest.state().refuse = Some(refuse);
            self.stops(name, 0x69c364, CALLBACKS, TASK, true, line)?;
        }
        // The kernel refuses a queue's creation in a handler.
        self.guest.state().refuse = Some(0x724cdc);
        self.stops("create in a handler", 0x69c364, CALLBACKS, HANDLER, true, 8000)?;
        self.guest.state().refuse = None;
        for (name, refuse, line) in [("timer task, device busy", 0x655b28, 5050), ("timer task, device refuses", 0x655ccc, 6050)] {
            (self.guest.state().refuse, self.guest.state().messages) = (Some(refuse), 0);
            self.stops(name, timer_task, 0x89f770, TIMER_TASK, false, line)?;
        }
        self.row("initialize again", 0x69b1a0, [CALLBACKS, 0, 0, 0], TASK, true)?;
        self.stops("initialize twice", 0x69b1a0, CALLBACKS, TASK, true, 7000)?;
        self.row("disarm the delay device", 0x69c4a4, [0; 4], TASK, true)?;
        self.row("delete the delay task", 0x69c3f8, [0; 4], TASK, true)?;
        self.row("shutdown", 0x69b228, [0; 4], TASK, true)?;
        self.row("start after shutdown", 0x69b328, [1, 1, CALLBACKS, OUTPUTS], TASK, true)?;
        for (name, refuse, line) in [("initialize, queue refused", 0x724cdc, 3050), ("initialize, task refused", 0x725dd8, 1050)] {
            self.guest.state().refuse = Some(refuse);
            self.stops(name, 0x69b1a0, CALLBACKS, TASK, true, line)?;
            self.row("shutdown after a refused start", 0x69b228, [0; 4], TASK, true)?;
        }
        Ok(())
    }

    fn tasks(&mut self) -> Result<()> {
        // Task 43 has its 32 KiB stack before the call, as in ROOT1.
        self.guest.cpu.write_memory(0x40a5b354, &[0xb36000u32, 0x8000].iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?;
        for (name, task, bytes, flags, refuse) in [("create, 3,072 B", 6, 3072, 0, None), ("create Task 43, 32 KiB", 43, 4096, 0, None), ("create, flags kept", 9, 5120, 0xa5f0a5f0, None),
            ("create for core 1", 103, 1024, 0, None), ("create, no pool room", 11, 0x7f000000, 0, None), ("create, flag refused", 12, 1024, 0, Some(0x80)),
            ("create, record refused", 13, 1024, 0, Some(0)), ("create, activation refused", 14, 1024, 0, Some(0xc))] {
            self.guest.state().refuse = refuse;
            let words = [task, 0x781938, 3, bytes, CALLBACKS, 7, flags];
            self.guest.cpu.write_memory(u64::from(DESCRIPTOR), &words.iter().flat_map(|word: &u32| word.to_le_bytes()).collect::<Vec<_>>())?;
            let (measure, _) = self.guest.call(Call { entry: SUBMISSION.0, arguments: [DESCRIPTOR, 0, 0, 0], actor: TASK }, Preempt::Never, &[])?;
            let mut seen = self.seen(Some(measure.result), false)?;
            seen.effects = seen.effects.into_iter().map(|effect| match effect {
                // The parameter blocks lie on each role's own stack.
                Effect::Slot { offset, arguments, message } => Effect::Slot { offset, arguments: [arguments[0], 0, 0], message },
                effect => effect,
            }).collect();
            seen.interrupts = self.guest.bytes(0x40a0f3d0, 0x4c200)?;
            self.push(name, measure, seen)?;
        }
        for (name, entry, argument) in [("release storage", 0x726098, 5), ("delete a task", 0x72612c, 9)] {
            let (measure, _) = self.guest.call(Call { entry, arguments: [argument, 0, 0, 0], actor: TASK }, Preempt::Never, &[])?;
            let mut seen = self.seen(Some(measure.result), false)?;
            seen.interrupts = self.guest.bytes(0x40a0f3d0, 0x4c200)?;
            self.push(name, measure, seen)?;
        }
        Ok(())
    }
}

/// The unit's counters; 0 in stock, which has none.
fn telemetry(suite: &Suite<'_>) -> Result<[u32; 4]> {
    if suite.role == Role::Stock { return Ok([0; 4]); }
    let at = suite.images.time.symbols.iter().find(|(name, _)| name.contains("TELEMETRY")).ok_or("missing telemetry")?.1 | ALIAS;
    words(&*suite.guest.cpu, at, 4)?.try_into().map_err(|_| "short telemetry".into())
}

fn suite<'a>(images: &'a Images<'a>, role: Role, tasks: bool, mutation: Option<Mutation>) -> Result<Suite<'a>> {
    let mut suite = Suite { guest: Guest::open(images, role, tasks, mutation)?, images, role, rows: Vec::new() };
    if tasks { suite.tasks()? } else { suite.time()? }
    Ok(suite)
}

#[derive(Serialize)]
struct Row { name: &'static str, stock: Measure, owned: Measure, equal: bool, stores_equal: bool, differs: Vec<&'static str>, first_effects: Option<(Option<Effect>, Option<Effect>)> }
/// Every row compares the end state and the stores to the slots' state words; the tick's rows compare each store to the
/// timer state.
fn compare(stock: &[Observed], owned: &[Observed]) -> Vec<Row> {
    stock.iter().zip(owned).map(|(Observed { name, stops, measure: stock, seen: before, .. }, Observed { measure: owned, seen: after, .. })| {
        let stores_equal = before.stores == after.stores;
        let states = |seen: &Seen| seen.stores.iter().copied().filter(|(address, _)| *address >= TIMER_STATE.0 + 0x84 && (address - TIMER_STATE.0 - 0x84) % 20 == 0).collect::<Vec<_>>();
        let end = Seen { stores: before.stores.clone(), ..after.clone() };
        let equal = match stops {
            Some(line) => after.halted == Some((TIME_START, *line)) && before.result != Some(0) && before.effects.starts_with(&after.effects) && after.released
                && Seen { result: None, halted: None, effects: Vec::new(), ..before.clone() } == Seen { result: None, halted: None, effects: Vec::new(), ..end },
            None => *before == end && after.released && (stores_equal || !name.starts_with("tick") && states(before) == states(after)),
        };
        let fields = [("result", before.result == after.result), ("effects", before.effects == after.effects), ("timers", before.timers == after.timers),
            ("interrupts", before.interrupts == after.interrupts), ("outputs", before.outputs == after.outputs), ("ticks", before.ticks == after.ticks), ("waiting", before.waiting == after.waiting), ("shared", before.shared == after.shared), ("released", after.released)];
        let differs = fields.into_iter().filter(|(_, same)| !same).map(|(field, _)| field).collect();
        let first_effects = (0..before.effects.len().max(after.effects.len())).map(|index| (before.effects.get(index).cloned(), after.effects.get(index).cloned())).find(|(stock, owned)| stock != owned);
        Row { name, stock: stock.clone(), owned: owned.clone(), equal, stores_equal, differs, first_effects }
    }).collect()
}

const NOP: u32 = 0xe320f000;
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum Fault { BranchInverted, StoreDropped, CallDropped }
/// The fault an A32 word takes: a conditional branch, a store other than a push, or a call.
fn fault(word: u32) -> Option<(Fault, u32)> {
    let (condition, base) = (word >> 28, word >> 16 & 15);
    if condition == 15 { return None; }
    let single = word & 0x0c100000 == 0x04000000 && word & 0x02000010 != 0x02000010;
    let half_or_double = word & 0x0e1000f0 == 0x000000b0 || word & 0x0e1000f0 == 0x000000f0;
    let multiple = word & 0x0e100000 == 0x08000000;
    if (single || half_or_double || multiple) && base != 13 { return Some((Fault::StoreDropped, NOP)); }
    if word & 0x0f000000 == 0x0b000000 || word & 0x0ffffff0 == 0x012fff30 { return Some((Fault::CallDropped, NOP)); }
    if word & 0x0f000000 == 0x0a000000 && condition != 14 { return Some((Fault::BranchInverted, word ^ 1 << 28)); }
    None
}
fn mutations(suite: &Suite<'_>, images: &Images<'_>, tasks: bool) -> Vec<(Fault, Mutation)> {
    let sections: Vec<(u32, &[u8])> = if tasks { vec![(SUBMISSION.0, images.submission)] } else { images.time.sections.iter().map(|(at, bytes)| (*at, bytes.as_slice())).collect() };
    let executed = unsafe { &(*suite.guest.state.get()).executed };
    sections.into_iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
        .filter(|(address, _)| executed.contains(address))
        .filter_map(|(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word })))
        .collect()
}
/// Those of `faults` under which no row differs from stock, and no counter or number of lock holds from the unaltered unit's.
fn survivors(images: &Images<'_>, tasks: bool, stock: &[Observed], owned: &[Observed], faults: &[(Fault, Mutation)]) -> Vec<(Fault, Mutation)> {
    let survives = |mutation| suite(images, Role::Owned, tasks, Some(mutation)).is_ok_and(|mutant| {
        compare(stock, &mutant.rows).iter().all(|row| row.equal) && mutant.rows.iter().zip(owned).all(|(mutant, owned)| mutant.counters == owned.counters && mutant.measure.holds.len() == owned.measure.holds.len())
    });
    let share = faults.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    std::thread::scope(|scope| {
        let threads: Vec<_> = faults.chunks(share).map(|faults| scope.spawn(|| faults.iter().copied().filter(|(_, mutation)| survives(*mutation)).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    })
}

/// A callback that clears the handle word of the timer it runs for: `ldr r1, =OUTPUTS`, `mov r0, #0`, `str r0, [r1]`, `bx lr`.
const CLEARING_CALLBACK: (u32, [u32; 5]) = (CALLBACKS + 0x40, [0xe59f1008, 0xe3a00000, 0xe5810000, RETURN, OUTPUTS]);

/// The call that is interrupted. `due`: the timer in slot 0 expires at the next tick; for a delay, whether another task already waits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Main { Tick, DelayTick, Start, Cancel, FirstDelay, LaterDelay, Attach }
#[derive(Clone, Copy)]
struct Scene { name: &'static str, main: Main, due: bool, periodic: bool, others: &'static [Other] }
#[derive(Clone, Copy)]
enum Other { Cancel, StartOnce, StartPeriodic, Delay, Tick }
const SCENES: [Scene; 21] = {
    use Other::*;
    [
        Scene { name: "not due, cancelled", main: Main::Tick, due: false, periodic: true, others: &[Cancel] },
        Scene { name: "not due, replaced", main: Main::Tick, due: false, periodic: true, others: &[Cancel, StartPeriodic] },
        Scene { name: "not due, another starts", main: Main::Tick, due: false, periodic: true, others: &[StartPeriodic] },
        Scene { name: "once and due, cancelled", main: Main::Tick, due: true, periodic: false, others: &[Cancel] },
        Scene { name: "once and due, replaced by once", main: Main::Tick, due: true, periodic: false, others: &[Cancel, StartOnce] },
        Scene { name: "once and due, replaced by periodic", main: Main::Tick, due: true, periodic: false, others: &[Cancel, StartPeriodic] },
        Scene { name: "once and due, another starts", main: Main::Tick, due: true, periodic: false, others: &[StartOnce] },
        Scene { name: "periodic and due, cancelled", main: Main::Tick, due: true, periodic: true, others: &[Cancel] },
        Scene { name: "periodic and due, replaced by once", main: Main::Tick, due: true, periodic: true, others: &[Cancel, StartOnce] },
        Scene { name: "periodic and due, replaced by periodic", main: Main::Tick, due: true, periodic: true, others: &[Cancel, StartPeriodic] },
        Scene { name: "delay ending, another task delays", main: Main::DelayTick, due: true, periodic: true, others: &[Delay] },
        Scene { name: "no delay left, another task delays", main: Main::DelayTick, due: false, periodic: true, others: &[Delay] },
        Scene { name: "starting once, expires", main: Main::Start, due: true, periodic: false, others: &[Tick] },
        Scene { name: "starting periodic, expires", main: Main::Start, due: true, periodic: true, others: &[Tick] },
        Scene { name: "cancelling once, expires", main: Main::Cancel, due: true, periodic: false, others: &[Tick] },
        Scene { name: "cancelling periodic, expires", main: Main::Cancel, due: true, periodic: true, others: &[Tick] },
        Scene { name: "cancelling, expires and its slot is taken", main: Main::Cancel, due: true, periodic: false, others: &[Tick, StartOnce] },
        Scene { name: "a task's first delay, expires", main: Main::FirstDelay, due: false, periodic: true, others: &[Tick] },
        Scene { name: "a task's first delay, another waits, expires", main: Main::FirstDelay, due: true, periodic: true, others: &[Tick] },
        Scene { name: "a task's later delay, another waits, expires", main: Main::LaterDelay, due: true, periodic: true, others: &[Tick] },
        Scene { name: "attaching, a timer expires", main: Main::Attach, due: true, periodic: false, others: &[Tick] },
    ]
};

/// The end states one scene reaches as the second caller moves through the main call, in order and without repeats.
fn outcomes<'a>(images: &'a Images<'a>, role: Role, scene: Scene, callback: bool) -> Result<(usize, Vec<Seen>)> {
    let (mut boundary, mut places, mut ends) = (0, 0, Vec::<Seen>::new());
    loop {
        let mut suite = Suite { guest: Guest::open(images, role, false, None)?, images, role, rows: Vec::new() };
        suite.row("", 0x69b1a0, [CALLBACKS, 0, 0, 0], TASK, true)?;
        let tick = suite.entry(0x69bde4, "xm1_time_tick")?;
        suite.guest.cpu.write_memory(u64::from(CLEARING_CALLBACK.0), &CLEARING_CALLBACK.1.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?;
        let waiter = Actor { task: 5, ..TASK };
        let start = |callback| [if scene.due { 0 } else { 100 }, u32::from(scene.periodic), callback, OUTPUTS];
        let started = |suite: &mut Suite<'_>, callback| suite.row("", 0x69b328, start(callback), TASK, true);
        let main = match scene.main {
            Main::Tick => { started(&mut suite, CALLBACKS)?; Call { entry: tick, arguments: [0; 4], actor: TIMER_TASK } }
            Main::DelayTick => {
                let entry = suite.entry(DELAY_TICK, "xm1_time_delay_tick")?;
                suite.row("", 0x69b9c4, [0; 4], waiter, true)?;
                if !scene.due { suite.row("", entry, [0; 4], TIMER_TASK, false)?; }
                Call { entry, arguments: [0; 4], actor: TIMER_TASK }
            }
            Main::Start => Call { entry: 0x69b328, arguments: start(CLEARING_CALLBACK.0), actor: TASK },
            Main::Cancel => {
                started(&mut suite, CLEARING_CALLBACK.0)?;
                Call { entry: 0x69b7a4, arguments: [suite.guest.word(OUTPUTS)?, 0, 0, 0], actor: TASK }
            }
            Main::FirstDelay | Main::LaterDelay => {
                if scene.main == Main::LaterDelay {
                    let entry = suite.entry(DELAY_TICK, "xm1_time_delay_tick")?;
                    suite.row("", 0x69b9c4, [0; 4], waiter, true)?;
                    for _ in 0..2 { suite.row("", entry, [0; 4], TIMER_TASK, false)?; }
                }
                if scene.due { suite.row("", 0x69b9c4, [0; 4], Actor { task: 6, ..TASK }, true)?; }
                Call { entry: 0x69b9c4, arguments: [0; 4], actor: waiter }
            }
            Main::Attach => { started(&mut suite, CALLBACKS)?; Call { entry: 0x64e918, arguments: [7, CALLBACKS, OUTPUTS + 4, 0], actor: TASK } }
        };
        let handle = suite.guest.word(OUTPUTS)?;
        let actor = if callback { TIMER_TASK } else { Actor { task: 95, ..TASK } };
        let others: Vec<Call> = scene.others.iter().map(|other| match other {
            Other::Cancel => Call { entry: 0x69b7a4, arguments: [handle, 0, 0, 0], actor },
            Other::StartOnce => Call { entry: 0x69b328, arguments: [1000, 0, CALLBACKS + 4, OUTPUTS + 4], actor },
            Other::StartPeriodic => Call { entry: 0x69b328, arguments: [1000, 1, CALLBACKS + 4, OUTPUTS + 4], actor },
            Other::Delay => Call { entry: 0x69b9c4, arguments: [1000, 0, 0, 0], actor },
            Other::Tick => Call { entry: tick, arguments: [0; 4], actor: TIMER_TASK },
        }).collect();
        // Task 9 runs the tick on the main call's own core.
        let ticks = scene.others.iter().any(|other| matches!(other, Other::Tick));
        let place = if callback { Preempt::Callback(CALLBACKS) } else if ticks { Preempt::Dispatched(boundary) } else { Preempt::Before(boundary) };
        let (_, preempted) = suite.guest.call(main, place, &others)?;
        let entered = suite.guest.state().entered;
        if preempted {
            places += 1;
            let mut seen = suite.seen(None, false)?;
            seen.stores.clear();
            if ends.last() != Some(&seen) { ends.push(seen); }
        }
        if callback || (!preempted && boundary >= entered) { return Ok((places, ends)); }
        boundary += 1;
    }
}

/// Stock's delay tick also signals a task whose first delay has a semaphore but no count yet; its wait then ends at once.
fn without_a_signal(end: &Seen) -> impl Iterator<Item = Seen> + '_ {
    end.effects.iter().enumerate().filter(|(_, effect)| matches!(effect, Effect::Slot { offset: 0x6c, .. })).map(|(at, _)| {
        let mut end = end.clone();
        end.effects.remove(at);
        end
    })
}

#[derive(Serialize)]
struct Race { name: &'static str, callback: bool, places_stock: usize, places_owned: usize, ends_stock: usize, ends_owned: usize, only_owned: usize }
fn races(images: &Images<'_>) -> Result<Vec<Race>> {
    let mut races = Vec::new();
    for scene in SCENES {
        for callback in [false, true] {
            if callback && (!scene.due || scene.main != Main::Tick) { continue; }
            let (places_stock, stock) = outcomes(images, Role::Stock, scene, callback)?;
            let (places_owned, owned) = outcomes(images, Role::Owned, scene, callback)?;
            let expected = |end: &Seen| stock.contains(end) || scene.main == Main::FirstDelay && stock.iter().any(|stock| without_a_signal(stock).any(|stock| stock == *end));
            let only_owned = owned.iter().filter(|end| !expected(end)).count();
            races.push(Race { name: scene.name, callback, places_stock, places_owned, ends_stock: stock.len(), ends_owned: owned.len(), only_owned });
        }
    }
    Ok(races)
}

#[derive(Serialize)]
struct Report { parent: String, time: String, submission: String, rows: Vec<Row>, races: Vec<Race>, shared_lines: Vec<u32>, telemetry: [u32; 4], faults: [(Fault, usize); 3], missed: Vec<(Fault, Mutation)>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("time-oracle: {error}"); ExitCode::from(2) }
    }
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [parent, image4, time, submission, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (parent, image4, time_bytes, submission) = (read(parent)?, read(image4)?, read(time)?, read(submission)?);
    if parent.len() < CODE.1 as usize { return Err("the parent does not reach image 5".into()); }
    if submission.len() != (SUBMISSION.1 - SUBMISSION.0) as usize { return Err("task submission has another size".into()); }
    for (start, end) in TIME.into_iter().chain([SUBMISSION]) {
        if parent[start as usize..end as usize] != image4[(start - IMAGE4) as usize..(end - IMAGE4) as usize] { return Err(format!("the parent is not stock at {start:#x}")); }
    }
    let time = Elf::parse(&time_bytes)?;
    if time.sections.iter().any(|(at, bytes)| !TIME.iter().any(|(start, end)| start <= at && at + bytes.len() as u32 <= *end)) { return Err("the time services leave their extents".into()); }
    let images = Images { parent: &parent, time: &time, submission: &submission };
    let (mut rows, mut missed, mut faults) = (Vec::new(), Vec::new(), [Fault::BranchInverted, Fault::StoreDropped, Fault::CallDropped].map(|fault| (fault, 0)));
    let (mut counters, mut shared_lines) = ([0; 4], Vec::new());
    for tasks in [false, true] {
        let (stock, owned) = (suite(&images, Role::Stock, tasks, None)?, suite(&images, Role::Owned, tasks, None)?);
        let trials = mutations(&owned, &images, tasks);
        for (fault, count) in &mut faults { *count += trials.iter().filter(|(trial, _)| trial == fault).count(); }
        missed.extend(survivors(&images, tasks, &stock.rows, &owned.rows, &trials));
        if !tasks {
            let lines = unsafe { &(*owned.guest.state.get()).lines };
            shared_lines = lines.iter().filter(|(line, alias)| *alias && lines.contains(&(*line, false))).map(|(line, _)| *line).collect();
            counters = telemetry(&owned)?;
        }
        rows.extend(compare(&stock.rows, &owned.rows));
    }
    let races = races(&images)?;
    let passed = rows.iter().all(|row| row.equal) && races.iter().all(|race| race.only_owned == 0) && shared_lines.is_empty();
    let report = Report { parent: sha256(&parent), time: sha256(&time_bytes), submission: sha256(&submission), rows, races, shared_lines, telemetry: counters, faults, missed, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
