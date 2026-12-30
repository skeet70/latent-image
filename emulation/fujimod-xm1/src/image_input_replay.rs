//! Runs stock's functions of the image input block and the owned ones over the same requests, with every request field over
//! what stock accepts and beyond: register stores, kernel calls, callbacks, results and answers must be stock's. What the
//! owned unit does otherwise is checked alone. `faults` breaks one word at a time of the owned link. Given recorded calls,
//! both run those, and stock's state must be the emulator's before each.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::{bridge::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::{Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "image-input-replay IMAGE4 LINK_ELF OUTPUT_JSON [RECORDED_CALLS_JSON]";
const IMAGE4: u32 = 0x61c400;
const UNIT: [(u32, u32); 1] = [(0x65df68, 0x665224)];
const RETURN: u32 = 0xe12fff1e;
const HALT: u32 = 0xef57544e;
const RAM_BYTES: usize = 0x200_0000;
const ALIAS: u32 = 0x4000_0000;
const REGISTERS: u32 = 0xfff1_0000;
const TIMER: u32 = 0xfff9_1000;
const TIMER_RELOAD: u32 = 30_000;
const STATE: (u32, usize) = (0x94_31f8, 80);
/// Where stock's handle allocator counts.
const HANDLE_COUNT: u32 = 0x409c_2804;
/// Stock's session words and its mark that raw frames are kept back.
const SESSION_WORDS: (u32, [u32; 4]) = (0x82_0f20, [6, 0x5b, 0xffff, 1]);
const KEPT_BACK: u32 = 0x89_f6e0;

const END: u32 = 0x6000_0000;
const CALLBACKS: [u32; 3] = [END + 0x10, END + 0x20, END + 0x30];
const BLOCK: u32 = END + 0x1000;
const SESSION: u32 = END + 0x2000;
const STACK: u32 = END + 0x2_0000;
const STACK_FILL: usize = 0x400;

const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
const ATTACH: u32 = 0x64e918;
const DETACH: u32 = 0x64eb20;
/// Stock's reports of a refused request and of a refused handle.
const REPORTS: [u32; 2] = [0x684908, 0x684948];
const SATURATED: u32 = u32::MAX;

const ACQUIRE: u32 = 0x65df68;
const RELEASE: u32 = 0x65e0c8;
const RESET: u32 = 0x66049c;
const READ_REPLY: u32 = 0x661d70;
const START_UP: u32 = 0x662e48;
const OPEN: u32 = 0x662f10;
const CLOSE: u32 = 0x662fcc;
const START: u32 = 0x663040;
const STOP: u32 = 0x663204;
const COMMAND_MEMORY: u32 = 0x663394;
const RAW_MEMORY: u32 = 0x66382c;
const READ_RAW_MEMORY: u32 = 0x663ad0;
const OUTPUT: u32 = 0x663d38;
const REDIRECT: u32 = 0x6644c8;
const INTERRUPTS: [u32; 3] = [0x664c28, 0x664c80, 0x664cd8];
const PAUSE: u32 = 0x6651a4;
const RESUME: u32 = 0x6651c8;
/// These give no result; stock leaves its last value in r0.
const WITHOUT_RESULT: [u32; 6] = [START_UP, INTERRUPTS[0], INTERRUPTS[1], INTERRUPTS[2], PAUSE, RESUME];

const REFUSED: u32 = -30i32 as u32;
const FAILED: u32 = -255i32 as u32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Argument { Word(u32), Block(Vec<u32>), Handle(usize), Session, SessionHandle }
/// `ready` loads of the register before the device answers, and the timer's counts per look.
#[derive(Clone, Copy, Debug, Serialize)]
struct Answers { ready: Option<u32>, timer_step: u32, attach: bool }
const PROMPT: Answers = Answers { ready: Some(0), timer_step: 7, attach: true };
#[derive(Clone, Debug, Serialize)]
enum Step { Call(u32, Vec<Argument>), Registers(u32), Device(Answers), Recorded(Recorded) }

/// A call of the emulator, the first stock's start-up: its registers, memory it was given and stock's state, as hexadecimal bytes by address, and the
/// handle its interrupt attachment got. `pending` has a bit for each plane whose setting the device has not taken.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Recorded { entry: u32, registers: [u32; 4], memory: Vec<(u32, String)>, state: Vec<(u32, String)>, attached: u32, pending: u32 }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Store(u32, u32), Attach(u32, u32), Detach(u32), Called(u32), Halt }
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct Seen { result: u32, answer: Vec<u32>, session: Vec<u32>, effects: Vec<Effect> }

struct State { registers: Vec<u32>, answers: Answers, waiting: BTreeMap<usize, u32>, polls: usize, timer: u32, handles: u32, attached: u32, callbacks: Vec<u32>, critical: i32, reported: bool, effects: Vec<Effect>, instructions: usize, lowest: u32, executed: BTreeSet<u32>, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
/// `unset` is what the unit's state holds before its start-up: stock counts on the image's zeros.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, unset: u32, handles: [u32; 5], _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
fn fail(cpu: &dyn Cpu, state: &mut State, what: String) { state.failure.get_or_insert(what); let _ = cpu.stop(); }

/// The words that show the device's progress: the two done bits of the first, and what the command channels still have.
const CONTROL: usize = 0;
const REMAINING: [usize; 2] = [0x160 / 4, 0x260 / 4];
const RUNS: [usize; 2] = [0x154 / 4, 0x254 / 4];
/// The planes' controls, whose bit 16 the device clears when it takes a setting.
const PLANES: [usize; 6] = [0xc4 / 4, 0xd8 / 4, 0xec / 4, 0x100 / 4, 0x114 / 4, 0x128 / 4];
impl State {
    /// The device is done with what `word` shows.
    fn settle(&mut self, word: usize) { self.registers[word] = if word == CONTROL { self.registers[CONTROL] | 3 } else { 0 }; }
}
unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let (cpu, state) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("reads {size} bytes at {offset:#x}")); }
    let word = offset as usize / 4;
    state.polls += 1;
    match (state.waiting.get(&word).copied(), state.answers.ready) {
        (Some(polls), Some(ready)) if polls >= ready => { state.waiting.remove(&word); state.settle(word); }
        (Some(polls), _) => { state.waiting.insert(word, polls + 1); }
        (None, _) => {}
    }
    u64::from(state.registers[word])
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if size != 4 { fail(cpu, state, format!("stores {size} bytes at {offset:#x}")); }
    let (word, value) = (offset as usize / 4, value as u32);
    // Stock stores what its stack held in the other 31 bits of these two, see `Report::unset_bits`.
    let shown = if [0x35c, 0x378].contains(&offset) { value & 1 } else { value };
    state.effects.push(Effect::Store(offset as u32, shown));
    state.registers[word] = shown;
    if word == CONTROL && value & 3 != 3 { state.waiting.insert(CONTROL, 0); }
    if let Some(link) = RUNS.iter().position(|run| *run == word) {
        state.registers[REMAINING[link]] = 0x40;
        if value == 0 { state.waiting.insert(REMAINING[link], 0); }
    }
    if [0x35c, 0x378].contains(&offset) { state.registers[0xffc / 4] = value; }
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let register = |index: usize| get(cpu, arm::CORE[index]);
    let done = (|| -> Result<()> {
        match address as u32 {
            ENTER => { state.critical += 1; set(cpu, arm::CORE[0], 0x600d) }
            LEAVE => { state.critical -= 1; if register(0)? == 0x600d { Ok(()) } else { Err("leaves the lock with another word".into()) } }
            ATTACH => {
                state.effects.push(Effect::Attach(register(0)?, register(1)?));
                if !state.answers.attach { return set(cpu, arm::CORE[0], REFUSED); }
                state.handles = if state.attached != 0 { state.attached } else { state.handles + 1 };
                put(cpu, register(2)?, &[state.handles])?;
                set(cpu, arm::CORE[0], 0)
            }
            DETACH => { state.effects.push(Effect::Detach(register(0)?)); set(cpu, arm::CORE[0], 0) }
            at if REPORTS.contains(&at) => { state.reported |= register(3)? == 1; Ok(()) }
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

fn bytes_of(text: &str) -> Result<Vec<u8>> {
    (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..2 * at + 2], 16).map_err(|error| error.to_string())).collect()
}

impl Guest {
    fn open(stock: &[u8], link: Option<&Link>, mutation: Option<Mutation>, callbacks: &[u32]) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        for base in [0, ALIAS] { unsafe { cpu.map_backing(u64::from(base), RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { registers: vec![0; 0x400], answers: PROMPT, waiting: BTreeMap::new(), polls: 0, timer: 0, handles: 0, attached: 0, callbacks: callbacks.to_vec(), critical: 0, reported: false, effects: Vec::new(), instructions: 0, lowest: STACK, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        let stubs: Vec<u32> = [ENTER, LEAVE, ATTACH, DETACH, REPORTS[0], REPORTS[1], END].iter().chain(callbacks).copied().collect();
        unsafe {
            cpu.map_mmio(u64::from(REGISTERS), 0x1000, Mmio { read: load, write: store, data })?;
            cpu.map_mmio(u64::from(TIMER), 0x1000, Mmio { read: timer, write: no_store, data })?;
            for at in stubs.iter().copied().map(u64::from) { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: at, end: at } })?; }
            for (start, end) in UNIT { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?; }
        }
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        if let Some(sections) = link {
            for (start, end) in UNIT { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        for at in stubs { put(&*cpu, at, &[RETURN])?; }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, unset: if link.is_some() { 0x0101_0101 } else { 0 }, handles: [0; 5], _context: context, _ram: ram })
    }
    /// As the image is loaded.
    fn reset(&mut self) -> Result<()> {
        put(&*self.cpu, STATE.0, &[self.unset; STATE.1 / 4])?;
        put(&*self.cpu, SESSION_WORDS.0, &SESSION_WORDS.1)?;
        put(&*self.cpu, KEPT_BACK, &[0])?;
        put(&*self.cpu, HANDLE_COUNT, &[0])?;
        put(&*self.cpu, SESSION, &[6, 0])?;
        self.handles = [0; 5];
        let state = self.state.get_mut();
        (state.answers, state.timer, state.handles, state.attached, state.critical) = (PROMPT, 29_000, 0x100, 0, 0);
        state.waiting.clear();
        self.seed(1);
        Ok(())
    }
    fn seed(&mut self, seed: u32) {
        let state = self.state.get_mut();
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ u64::from(seed) << 20);
        for register in &mut state.registers { *register = match seed { 0 => 0, u32::MAX => u32::MAX, _ => dice.word() }; }
        state.settle(CONTROL);
        for word in REMAINING { state.settle(word); }
    }
    fn state_words(&self) -> Result<Vec<u32>> { words(&*self.cpu, STATE.0, STATE.1) }

    fn run(&mut self, step: &Step) -> Result<Seen> {
        self.state.get_mut().reported = false;
        let cpu = &*self.cpu;
        let (entry, registers) = match step {
            Step::Registers(seed) => { self.seed(*seed); return Ok(Seen::default()); }
            Step::Device(answers) => { self.state.get_mut().answers = *answers; return Ok(Seen::default()); }
            Step::Recorded(call) => {
                let state = self.state.get_mut();
                state.attached = call.attached;
                for (plane, word) in PLANES.into_iter().enumerate() { state.registers[word] = state.registers[word] & !(1 << 16) | (call.pending >> plane & 1) << 16; }
                for (address, text) in &call.memory { cpu.write_memory(u64::from(*address), &bytes_of(text)?)?; }
                (call.entry, call.registers)
            }
            Step::Call(entry, arguments) => {
                let mut registers = [0x5c5c_0000, 0x5c5c_0001, 0x5c5c_0002, 0x5c5c_0003];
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
        state.polls = 0;
        put(cpu, STACK - 4 * STACK_FILL as u32, &[0xa5a5_a5a4; STACK_FILL])?;
        set(cpu, arm::CPSR, 0x13)?;
        for register in 4..12 { set(cpu, arm::CORE[register], 0x4b00 + register as u32)?; }
        for (register, value) in registers.into_iter().enumerate().chain([(13, STACK), (14, END)]) { set(cpu, arm::CORE[register], value)?; }
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(200_000) });
        let state = self.state.get_mut();
        let effects = std::mem::take(&mut state.effects);
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if effects.last() == Some(&Effect::Halt) { return Ok(Seen { effects, ..Seen::default() }); }
        if get(cpu, arm::PC)? != END { return Err("does not return".into()); }
        for register in 4..12 { if get(cpu, arm::CORE[register])? != 0x4b00 + register as u32 { return Err(format!("changes r{register}")); } }
        if get(cpu, arm::CORE[13])? != STACK { return Err("moves the stack".into()); }
        if state.critical != 0 { return Err("keeps the lock".into()); }
        for word in std::mem::take(&mut state.waiting).into_keys() { state.settle(word); }
        let mut answer = Vec::new();
        match step {
            Step::Call(_, arguments) => for argument in arguments { if let Argument::Block(block) = argument { answer = words(cpu, BLOCK, 4 * block.len())?; } },
            Step::Recorded(call) => for (address, text) in &call.memory { answer.extend(words(cpu, *address, text.len() / 2)?); },
            _ => {}
        }
        let result = if WITHOUT_RESULT.contains(&entry) { 0 } else { get(cpu, arm::CORE[0])? };
        if let (OPEN, Step::Call(_, arguments), 0) = (entry, step, result) {
            if let [Argument::Word(channel @ 0..5), ..] = arguments.as_slice() { self.handles[*channel as usize] = answer[0]; }
        }
        Ok(Seen { result, answer, session: words(cpu, SESSION, 8)?, effects })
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

fn shapes() -> Vec<Shape> {
    use Lead::{Choice, Handle, Session};
    let session = |entry: u32, fields: Vec<Field>| Shape { entry, lead: vec![Session], fields };
    let window = |width: u32| vec![half(0, 0x3fff), half(1, width), half(0, 0x3fff), half(1, 0x4000)];
    let period = || vec![half(1, 0x4000), half(1, 0x4000), half(1, 0x4000), half(1, 0x4000), to(1), byte(15)];
    let which = || Choice(to(1));
    let mut shapes = vec![
        session(0x65e1c4, vec![]),
        session(0x65e2c4, vec![to(1), to(1), to(1)]),
        session(0x65e398, [vec![to(1); 8], vec![to(2)]].concat()),
        session(0x65e7fc, vec![any(4); 9]),
        session(0x65e950, vec![to(2), to(1), to(1), to(1), to(1)]),
        session(0x65ed4c, vec![to(6), to(1), to(1)]),
        session(0x65ef74, vec![any(4); 3]),
        session(0x65f0c8, vec![to(6), to(2)]),
        Shape { entry: 0x65f3d8, lead: vec![Session, which()], fields: vec![] },
        Shape { entry: 0x65f51c, lead: vec![Session, which()], fields: window(0x2000) },
        Shape { entry: 0x65f7a4, lead: vec![Session, which()], fields: vec![any(4); 2] },
        Shape { entry: 0x65f8bc, lead: vec![Session, Choice(half(0, 0x3000))], fields: vec![] },
        session(0x65f9c8, window(0x1000)),
        session(0x65fbf4, vec![any(4); 2]),
        Shape { entry: 0x65fcb4, lead: vec![Session, which()], fields: vec![] },
        session(0x65fd70, vec![to(1), to(1), to(2)]),
        session(0x660040, window(0x1000)),
        session(0x66026c, vec![any(4); 2]),
        session(0x66032c, vec![half(0, 0x1fff)]),
        Shape { entry: 0x660440, lead: vec![], fields: vec![] },
        Shape { entry: RESET, lead: vec![], fields: vec![] },
        Shape { entry: 0x66079c, lead: vec![which()], fields: vec![any(4)] },
        Shape { entry: 0x660860, lead: vec![Session, which()], fields: vec![to(2), to(2), to(1), to(1)] },
        Shape { entry: 0x660ca0, lead: vec![which()], fields: period() },
        Shape { entry: 0x6611c4, lead: vec![which()], fields: period() },
        Shape { entry: 0x661798, lead: vec![which()], fields: vec![to(1), to(3), to(7), half(1, 0x200), half(1, 8)] },
        Shape { entry: 0x661e78, lead: vec![which()], fields: vec![any(4)] },
        Shape { entry: 0x661f3c, lead: vec![Session, Choice(to(5))], fields: vec![] },
        Shape { entry: 0x662030, lead: vec![Session, Choice(to(5)), Choice(choice(1, 3))], fields: vec![] },
        Shape { entry: 0x6621a4, lead: vec![Session, Choice(to(5))], fields: [vec![any(4), any(4), to(1), to(3), to(1), to(1), to(1)], vec![half(0, 0x3fff); 8]].concat() },
        Shape { entry: 0x662748, lead: vec![Session, Choice(to(5))], fields: vec![any(4); 11] },
        session(0x662b60, vec![to(1), to(1), to(3)]),
        Shape { entry: 0x663cdc, lead: vec![], fields: vec![] },
        Shape { entry: 0x664e14, lead: vec![], fields: vec![any(4), any(4), any(4), any(4), to(2)] },
        Shape { entry: 0x664ea8, lead: vec![], fields: vec![to(2); 5] },
        Shape { entry: 0x665088, lead: vec![], fields: vec![any(4); 5] },
    ];
    shapes.extend([0x660528, 0x6605cc, 0x6606d4, 0x661650, 0x6616f4].map(|entry| Shape { entry, lead: vec![which()], fields: vec![] }));
    for channel in 0..5 {
        shapes.push(Shape { entry: COMMAND_MEMORY, lead: vec![Handle(channel)], fields: vec![to(3), to(4), any(4), any(4), any(4), any(1)] });
        shapes.push(Shape { entry: RAW_MEMORY, lead: vec![Handle(channel)], fields: vec![choice(1, 2), to(4), any(4), any(4), any(4), any(1)] });
        shapes.push(Shape { entry: READ_RAW_MEMORY, lead: vec![Handle(channel)], fields: vec![any(4); 6] });
        shapes.push(Shape { entry: OUTPUT, lead: vec![Handle(channel)], fields: vec![to(1), to(1), to(1), any(1), half(0, 0x2000), half(0, 0x1fff), half(0, 0x1fff), half(0, 0x1fff), any(2), any(4), to(4), byte(31)] });
    }
    shapes
}

fn call(entry: u32, arguments: &[u32]) -> Step { Step::Call(entry, arguments.iter().map(|word| Argument::Word(*word)).collect()) }
fn on_channel(entry: u32, channel: usize, more: &[u32]) -> Step { Step::Call(entry, [Argument::Handle(channel)].into_iter().chain(more.iter().map(|word| Argument::Word(*word))).collect()) }
fn open(channel: u32) -> Step { Step::Call(OPEN, vec![Argument::Word(channel), Argument::Block(vec![0x5a5a_5a5a])]) }
fn opened() -> Vec<Step> { [call(START_UP, &[])].into_iter().chain((0..5).map(open)).collect() }

const SAMPLES: usize = 600;
fn scenarios() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x1234_5678_9abc_def1);
    let mut all = Vec::new();
    for shape in shapes() {
        for seeds in [[0, u32::MAX], [2, 3]] {
            let mut steps = opened();
            for (index, step) in shape.steps(SAMPLES, &mut dice).into_iter().enumerate() {
                steps.push(Step::Registers(if index % 2 == 0 { seeds[0].wrapping_add(if seeds[0] == 2 { index as u32 } else { 0 }) } else { seeds[1] }));
                steps.push(step);
            }
            all.push(steps);
        }
    }
    all.push(sessions());
    for ready in [0, 1, 5] { all.push(channels(ready)); }
    for _ in 0..12 { all.push(walk(&mut dice)); }
    for channel in 2..5 {
        let mut steps = opened();
        steps.extend([Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]])]);
        all.push(steps);
    }
    all
}
fn sessions() -> Vec<Step> {
    let acquire = || Step::Call(ACQUIRE, vec![Argument::Session]);
    let release = || Step::Call(RELEASE, vec![Argument::Word(6), Argument::SessionHandle]);
    let mut steps = vec![call(START_UP, &[]), call(RELEASE, &[6, 1]), acquire(), call(RELEASE, &[6, 2]), call(RELEASE, &[6, 0xffff]), acquire(), release(), call(RELEASE, &[6, 1]), acquire(), release(), release()];
    for _ in 0..0x1002 { steps.extend([acquire(), release()]); }
    steps.extend([acquire(), acquire(), acquire()]);
    steps
}
/// Each channel through its life, with and without a callback, and every refusal of a handle.
fn channels(ready: u32) -> Vec<Step> {
    let mut steps = vec![Step::Device(Answers { ready: Some(ready), ..PROMPT }), call(START_UP, &[]), open(5), open(u32::MAX), Step::Call(RESET, vec![])];
    for channel in 0..5usize {
        let interrupts = || INTERRUPTS.map(|entry| call(entry, &[]));
        steps.extend([on_channel(START, channel, &[0]), on_channel(STOP, channel, &[]), on_channel(CLOSE, channel, &[]), open(channel as u32), open(channel as u32), on_channel(STOP, channel, &[])]);
        for callback in [0, CALLBACKS[channel % 3], CALLBACKS[1]] {
            for paused in [false, true] {
                steps.push(Step::Registers(channel as u32 + callback));
                if paused { steps.push(call(PAUSE, &[])); }
                steps.push(on_channel(START, channel, &[callback]));
                steps.extend(interrupts());
                steps.extend([on_channel(START, channel, &[callback]), on_channel(REDIRECT, channel, &[0x0123_4560]), call(RESUME, &[])]);
                steps.extend(interrupts());
                steps.extend([call(PAUSE, &[]), call(PAUSE, &[])]);
                steps.extend(interrupts());
                steps.extend([call(RESUME, &[]), on_channel(STOP, channel, &[]), on_channel(STOP, channel, &[])]);
                steps.extend(interrupts());
            }
        }
        steps.extend([on_channel(REDIRECT, channel, &[0x0123_4560]), on_channel(CLOSE, channel, &[]), on_channel(CLOSE, channel, &[]), on_channel(START, channel, &[0]), open(channel as u32)]);
    }
    for unknown in [0, 1, u32::MAX] { steps.extend([CLOSE, STOP].map(|entry| call(entry, &[unknown]))); steps.extend([START, REDIRECT].map(|entry| call(entry, &[unknown, CALLBACKS[0]]))); }
    steps
}
fn walk(dice: &mut Dice) -> Vec<Step> {
    let mut steps = opened();
    let shapes = shapes();
    for _ in 0..600 {
        let channel = dice.below(5);
        steps.push(match dice.below(14) {
            0 => open(channel as u32),
            1 if dice.once_in(4) => on_channel(CLOSE, channel, &[]),
            2 | 3 => on_channel(START, channel, &[dice.of(&[0, CALLBACKS[0], CALLBACKS[1], CALLBACKS[2]])]),
            4 | 5 => on_channel(STOP, channel, &[]),
            6 => call(dice.of(&INTERRUPTS), &[]),
            7 => call(dice.of(&[PAUSE, RESUME, RESUME]), &[]),
            8 => on_channel(REDIRECT, 4, &[dice.word()]),
            9 => Step::Call(ACQUIRE, vec![Argument::Session]),
            10 => Step::Call(RELEASE, vec![Argument::Word(6), Argument::SessionHandle]),
            _ => {
                let shape = &shapes[dice.below(shapes.len())];
                let request: Vec<u32> = shape.choices().iter().map(|field| dice.of(&field.taken)).collect();
                shape.step(&request)
            }
        });
    }
    steps
}

/// Stock's outcome of a step, the same for the owned unit to have. A refused request, of which stock may have written a part,
/// leaves the owned unit's device as stock's.
struct Reference { seen: Seen, reported: bool, registers: Option<Vec<u32>> }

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
        let refused = seen.result == REFUSED;
        if state.reported != refused { return Err(at("stock reports a refusal it does not answer".into())); }
        if refused { seen.effects.clear(); }
        Ok(Reference { seen, reported: state.reported, registers: refused.then(|| state.registers.clone()) })
    }).collect()
}

/// "IMI1", then the refused requests, the lost waits, and the longest wait in ticks and in polls.
const MAGIC: u32 = 0x3149_4d49;
fn telemetry(guest: &Guest) -> Result<[u32; 4]> {
    let state = guest.state_words()?;
    let at = state.iter().position(|word| *word == MAGIC).ok_or("no telemetry")?;
    state.get(at + 1..at + 5).and_then(|words| words.try_into().ok()).ok_or("short telemetry".into())
}
fn refusals(guest: &Guest) -> u32 { telemetry(guest).map_or(0, |words| words[0]) }

fn owned_run(guest: &mut Guest, steps: &[Step], reference: &[Reference]) -> Result<()> {
    guest.reset()?;
    for (index, (step, stock)) in steps.iter().zip(reference).enumerate() {
        let before = refusals(guest);
        let seen = guest.run(step).map_err(|error| format!("step {index}, {step:x?}: {error}"))?;
        if seen != stock.seen { return Err(format!("step {index}, {step:x?}: {seen:x?}, stock {:x?}", stock.seen)); }
        if !matches!(step, Step::Call(START_UP, _)) && refusals(guest) != before + u32::from(stock.reported) { return Err(format!("step {index}, {step:x?}: counts {} refusals after {before}", refusals(guest))); }
        if let Some(registers) = &stock.registers { guest.state.get_mut().registers.clone_from(registers); }
    }
    Ok(())
}

/// Where the owned unit differs from stock: each case with its steps, and for its last calls the result and the effects.
fn different(guest: &mut Guest) -> Result<()> {
    let never = Step::Device(Answers { ready: None, timer_step: 211, attach: true });
    let prompt = || Step::Device(PROMPT);
    let mut expect = |name: &str, steps: Vec<Step>, results: &[(u32, Vec<Effect>)], counted: [u32; 2]| -> Result<()> {
        guest.reset()?;
        guest.seed(0);
        let mut seen = Vec::new();
        for step in &steps { seen.push(guest.run(step).map_err(|error| format!("{name}: {error}"))?); }
        let calls: Vec<_> = seen.into_iter().zip(&steps).filter(|(_, step)| matches!(step, Step::Call(..))).map(|(seen, _)| (seen.result, seen.effects)).collect();
        if calls.len() < results.len() || calls[calls.len() - results.len()..] != *results { return Err(format!("{name}: {calls:x?}, expected {results:x?}")); }
        let [refused, lost, ticks, polls] = telemetry(guest)?;
        if [refused, lost] != counted || (lost > 0) != (ticks >= 10 && ticks != SATURATED) || (lost > 0 && polls < 10) { return Err(format!("{name}: telemetry {:x?}", [refused, lost, ticks, polls])); }
        Ok(())
    };
    let stores = |list: &[(u32, u32)]| list.iter().map(|(at, value)| Effect::Store(*at, *value)).collect::<Vec<_>>();
    let from_opened = |more: Vec<Step>| opened().into_iter().chain(more).collect::<Vec<_>>();

    expect("a reset that never ends", vec![call(START_UP, &[]), never.clone(), call(RESET, &[])], &[(FAILED, stores(&[(0, 2)]))], [0, 1])?;
    let begun = |channel: usize| vec![on_channel(START, channel, &[CALLBACKS[0]]), never.clone(), on_channel(STOP, channel, &[]), prompt(), on_channel(STOP, channel, &[])];
    expect("a command channel that never rests", from_opened(begun(0)), &[(FAILED, stores(&[(0x15c, 7), (0x154, 0), (0x170, 0)])), (-11i32 as u32, vec![])], [0, 1])?;
    let stopped = [stores(&[(0x3b4, 0x1000_0003), (0, 1), (0x3ac, 0)]), vec![Effect::Detach(0x101)]].concat();
    expect("an output channel that never rests", from_opened(begun(4)), &[(FAILED, stopped), (-11i32 as u32, vec![])], [0, 1])?;
    expect("an output channel that never rests for a new address", from_opened(vec![on_channel(START, 4, &[0]), never.clone(), on_channel(REDIRECT, 4, &[0x100])]), &[(FAILED, stores(&[(0x3b4, 0x1000_0003), (0, 1)]))], [0, 1])?;
    let restarted = |channel: usize| vec![Step::Device(Answers { attach: false, ..PROMPT }), on_channel(START, channel, &[CALLBACKS[0]]), on_channel(STOP, channel, &[]), prompt(), on_channel(START, channel, &[CALLBACKS[0]])];
    let attached = |pad: u32| Effect::Attach(pad, INTERRUPTS[pad as usize - 0x27]);
    for (channel, acknowledged, pad, run) in [(2, vec![(0x350, 7)], 0x27, vec![(0x354, 1 << 28)]), (3, vec![(0x36c, 7)], 0x28, vec![(0x370, 1 << 28)]), (4, vec![(0x3b4, 0x1000_0003)], 0x29, vec![(0x3ac, 0x8000), (0x3ac, 0xc000), (0x390, 1)])] {
        let failed = [stores(&acknowledged), vec![attached(pad)]].concat();
        let begun = [failed.clone(), stores(&run)].concat();
        expect("a channel whose interrupt was refused starts again", from_opened(restarted(channel)), &[(FAILED, failed), (-11i32 as u32, vec![]), (0, begun)], [0, 0])?;
    }
    guest.reset()?;
    guest.run(&call(START_UP, &[]))?;
    let reply = guest.run(&Step::Call(READ_REPLY, vec![Argument::Word(0), Argument::Block(vec![0x5a5a_5a5a; 3])]))?;
    if reply.result != REFUSED || reply.answer != [0, 0x5a5a_0000, 0x5a5a_5a5a] || !reply.effects.is_empty() { return Err(format!("the closed reading: {reply:x?}")); }
    Ok(())
}

/// What the emulator's stock stores at a raw channel's start: the setting's bit below the return address of its handle's
/// allocation.
const STARTED_WITH: [u32; 2] = [0x662f90, 0x662f91];
/// The other 31 bits stock stores with the bit of the raw channel's setting, for two fillings of its stack.
fn unset_bits(guest: &mut Guest) -> Result<[u32; 2]> {
    let settle = |guest: &mut Guest, kind: u32| -> Result<u32> {
        guest.run(&Step::Call(RAW_MEMORY, vec![Argument::Handle(2), Argument::Block(vec![kind, 0, 0, 0, 0, 0])]))?;
        Ok(guest.state.get_mut().registers[0xffc / 4])
    };
    guest.reset()?;
    for step in opened() { guest.run(&step)?; }
    Ok([settle(guest, 1)?, settle(guest, 2)?])
}

#[derive(Default, Serialize)]
struct Report { image4: String, link: String, scenarios: usize, calls: usize, accepted: usize, recorded: usize, recorded_states: usize, recorded_stores: Vec<(u32, u32)>, registers: BTreeSet<u32>, unset_bits: [[u32; 2]; 2], failures: Vec<String>, instructions: [usize; 2], stack: [u32; 2], unexecuted: Vec<u32>, faults: usize, missed: Vec<Mutation>, passed: bool }

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (image4, link, output, recorded) = match arguments.as_slice() {
        [image4, link, output] => (image4, link, output, None),
        [image4, link, output, recorded] => (image4, link, output, Some(recorded)),
        _ => return Err(USAGE.into()),
    };
    let (stock, link) = (read(&PathBuf::from(image4))?, read(&PathBuf::from(link))?);
    let linked = sections(&link, &UNIT)?;
    let mut report = Report { image4: sha256(&stock), link: sha256(&link), ..Report::default() };
    let mut all = match recorded {
        None => scenarios(),
        Some(path) => vec![serde_json::from_slice::<Vec<Recorded>>(&read(&PathBuf::from(path))?).map_err(|error| error.to_string())?.into_iter().map(Step::Recorded).collect()],
    };
    if recorded.is_some() { report.recorded = all[0].len(); all[0].insert(0, Step::Registers(0)); }
    let callbacks: BTreeSet<u32> = all.iter().flatten().filter_map(|step| if let Step::Recorded(call) = step { (call.entry == START && call.registers[1] != 0).then_some(call.registers[1]) } else { None }).chain(CALLBACKS).collect();
    let callbacks: Vec<u32> = callbacks.into_iter().collect();
    let mut guests = [Guest::open(&stock, None, None, &callbacks)?, Guest::open(&stock, Some(&linked), None, &callbacks)?];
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
    if let Err(error) = different(&mut guests[1]) { report.failures.push(error); }
    for (role, guest) in guests.iter_mut().enumerate() {
        report.unset_bits[role] = unset_bits(guest)?;
        let state = guest.state.get_mut();
        (report.instructions[role], report.stack[role]) = (state.instructions, STACK - state.lowest);
    }
    if report.unset_bits[1] != STARTED_WITH { report.failures.push(format!("owned stores {:x?} for the raw channel's bit", report.unset_bits[1])); }
    let executed = std::mem::take(&mut guests[1].state.get_mut().executed);
    let code = || linked.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)));
    report.unexecuted = code().map(|(_, address)| address).filter(|address| !executed.contains(address)).collect();
    report.passed = report.failures.is_empty();
    if report.passed && recorded.is_none() {
        let faults: Vec<Mutation> = code().filter(|(_, address)| executed.contains(address)).filter_map(|(word, address)| fault(u32::from_le_bytes(word.try_into().unwrap())).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        let survives = |mutation: Option<Mutation>| -> Result<bool> {
            let mut guest = Guest::open(&stock, Some(&linked), mutation, &callbacks)?;
            Ok(different(&mut guest).is_ok() && unset_bits(&mut guest).is_ok_and(|bits| bits == STARTED_WITH) && all.iter().zip(&references).rev().all(|(steps, reference)| owned_run(&mut guest, steps, reference).is_ok()))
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
        Err(error) => { eprintln!("image-input-replay: {error}"); ExitCode::from(2) }
    }
}
