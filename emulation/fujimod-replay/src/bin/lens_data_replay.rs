//! Runs the load of a lens's profile beside stock's, with the link, the watch and the flash memory modelled at their entries.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{Coverage, UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-data-replay IMAGE4 ELF CAPTURE OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const OWNED: [(u32, u32); 6] = [(0x6bf944, 0x6c0948), (0x6c09bc, 0x6c0b48), (0x6c1444, 0x6c149c), (0x6c1630, 0x6c176c), (0x6c6abc, 0x6c6b08), (0x6c0c98, 0x6c13f0)];
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const BANK: u32 = 0x50000000;
const BANK_BYTES: usize = 0x430000;
const PROFILE: u32 = 0x3e0000;
const PROFILE_BYTES: usize = 0x40000;
const PAGE: usize = 0x800;
const END: u32 = 0x60000000;
const CALLBACK: u32 = 0x60008000;
const TASK_STACK: u32 = 0x60018000;
const LINK_STACK: u32 = 0x60020000;
const STACK: u32 = 0x60024000;
const DATA: u32 = 0x60025000;
const RETURN: u32 = 0xe12fff1e;
const MOST_INSTRUCTIONS: usize = 4_000_000;

const CREATE: u32 = 0x6c08ac;
const LOAD: u32 = 0x6c1444;
const TITLE: u32 = 0x6c1630;
const NUMBER: u32 = 0x6c16bc;
const KNOWN: u32 = 0x6c6abc;

const LOADING: u32 = 0x956774;
const DIRECTORY: u32 = 0x919b40;
const DIRECTORY_BYTES: usize = 0xa08;
const BANK_POINTER: u32 = 0x96ca50;
const READY: u32 = 0x95e1d0;
const IDENTIFIED: u32 = 0x95e1d8;
const DESCRIPTION: u32 = 0x93c544;
/// The end of the watch's memory, with the flag for a profile that cannot be read.
const FLAGS: u32 = 0x96b3f8;
const PAGE_DATA: u32 = 0x4096_d822;
/// The state behind the message, without the words only stock's own functions keep.
const MEMORY: [(u32, usize); 6] = [(LOADING + 0xc, 0xc), (LOADING + 0x1c, 8), (LOADING + 0x30, 4), (LOADING + 0x3c, 0x84), (DIRECTORY, DIRECTORY_BYTES), (FLAGS, 4)];

const COPY: u32 = 0x4357c;
const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
const CURRENT_TASK: u32 = 0x723cb8;
const DELAY: u32 = 0x723ce8;
const SLEEP: u32 = 0x7240c8;
const WAKE: u32 = 0x724144;
const WAIT: u32 = 0x7243a8;
const NOTIFY: u32 = 0x724558;
const FORGET: u32 = 0x724638;
const OPEN_QUEUE: u32 = 0x724cdc;
const SEND: u32 = 0x72503c;
const RECEIVE: u32 = 0x725318;
const START_TASK: u32 = 0x725dd8;
const LOG: u32 = 0x726658;
const REFRESH: u32 = 0x72c844;
const PREPARE: u32 = 0x772e70;
const READ_DEFAULT: u32 = 0x6aa1fc;
const READ_STORED: u32 = 0x6ac16c;
const READ_DIRECTORY: u32 = 0x6ac1c4;
const ASK_PAGE: u32 = 0x6ba3d8;
const ASK_COUNT: u32 = 0x6bbdc0;
const PAUSE: u32 = 0x6c5a7c;
const RESUME: u32 = 0x6c5aa4;
const USE_TABLES: u32 = 0x6c5b20;
const SERVICES: [u32; 25] = [COPY, ENTER, LEAVE, CURRENT_TASK, DELAY, SLEEP, WAKE, WAIT, NOTIFY, FORGET, OPEN_QUEUE, SEND, RECEIVE, START_TASK, LOG, REFRESH, PREPARE, READ_DEFAULT, READ_STORED, READ_DIRECTORY, ASK_PAGE, ASK_COUNT, PAUSE, RESUME, USE_TABLES];
const TASK: u32 = 0x64;
const TOKEN: u32 = 0x53;
const TIMED_OUT: u32 = -50i32 as u32;
const REFUSED: u32 = -255i32 as u32;
const UNDER_WAY: u32 = -12i32 as u32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Call(u32, Vec<u32>), Post(Vec<u32>), Answer(u32), Returned(u32), Callback(u32) }

/// What the lens does with the questions of one load, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Answer { Silent, Failed(u16), Counted(u16), Page { number: u16, seed: u64, signed: bool } }

#[derive(Clone, Debug, Serialize)]
enum Event {
    Create,
    Load { answers: Vec<Answer>, rounds: u32, identified: u32, stored: bool },
    Read(u32),
    Known,
    Set(Vec<(u32, Vec<u8>)>),
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }
    fn below(&mut self, count: u64) -> u64 { self.next() % count }
    fn one_in(&mut self, count: u64) -> bool { self.below(count) == 0 }
    fn pick<T: Copy>(&mut self, from: &[T]) -> T { from[self.below(from.len() as u64) as usize] }
    fn bytes(&mut self, count: usize) -> Vec<u8> { (0..count).map(|_| self.next() as u8).collect() }
}

struct State {
    directory: Vec<u8>,
    kept: Option<Vec<u8>>,
    answers: std::vec::IntoIter<Answer>,
    rounds: u32,
    identified: u32,
    stored: bool,
    message: Option<Vec<u32>>,
    parked: Vec<u32>,
    entry: u32,
    events: u32,
    woken: bool,
    /// Who hears of the question under way.
    asker: Option<(u32, bool)>,
    /// A wait to go on with after the lens or the watch has called back.
    waits: Option<u32>,
    paused: Option<u32>,
    locked: u32,
    effects: Vec<Effect>,
    finished: bool,
    executed: BTreeSet<u32>,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) { unsafe { parts(data) }.1.executed.insert(address as u32); }
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if let Err(error) = serve(cpu, state, address as u32) {
        state.failure.get_or_insert(error);
        let _ = cpu.stop();
    }
}
fn bytes(cpu: &dyn Cpu, address: u32, count: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; count];
    cpu.read_memory(u64::from(address), &mut bytes)?;
    Ok(bytes)
}

fn serve(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let answer = |value: u32| set(cpu, arm::CORE[0], value);
    match pc {
        END => { state.finished = true; return cpu.stop(); }
        CALLBACK => { state.effects.push(Effect::Callback(argument(0)?)); return Ok(()); }
        ENTER => { state.locked += 1; return answer(TOKEN); }
        LEAVE => { state.locked = state.locked.checked_sub(1).ok_or("leaves a section it is not in")?; return Ok(()); }
        COPY => { let moved = bytes(cpu, argument(1)?, argument(2)? as usize)?; return cpu.write_memory(u64::from(argument(0)?), &moved); }
        CURRENT_TASK => return answer(TASK),
        LOG => return Ok(()),
        OPEN_QUEUE => {
            let shape = words(cpu, argument(1)?, 8)?;
            state.effects.push(Effect::Call(pc, vec![argument(0)?, shape[0], shape[1]]));
            return answer(0);
        }
        START_TASK => {
            let task = words(cpu, argument(0)?, 24)?;
            state.entry = task[4];
            let name = words(cpu, task[1], 8)?;
            state.effects.push(Effect::Call(pc, vec![task[0], name[0], name[1], task[2], task[3], task[5]]));
            return answer(0);
        }
        RECEIVE => {
            let Some(message) = state.message.take() else {
                state.parked = arm::CORE.iter().map(|register| get(cpu, *register)).collect::<Result<_>>()?;
                state.finished = true;
                return cpu.stop();
            };
            let payload = words(cpu, argument(1)? + 8, 4)?[0];
            put(cpu, argument(1)?, &message[..2])?;
            put(cpu, payload, &message[2..])?;
            return answer(0);
        }
        SEND => {
            let header = words(cpu, argument(1)?, 12)?;
            let message = [&header[..2], &words(cpu, header[2], header[1] as usize)?].concat();
            state.effects.push(Effect::Post([&[argument(0)?], &message[..]].concat()));
            state.message = Some(message);
            return answer(0);
        }
        NOTIFY => { if argument(0)? != TASK { return Err("notifies another task".into()); } state.events |= argument(1)?; return answer(0); }
        WAKE => { state.woken = true; return answer(0); }
        FORGET => { state.events = 0; return answer(0); }
        WAIT | SLEEP => {
            if pc == WAIT && argument(2)? != 5000 { return Err(format!("waits {}", argument(2)?)); }
            state.waits = Some(if pc == SLEEP { 0 } else { argument(0)? });
            return cpu.stop();
        }
        PAUSE => { state.paused = Some(argument(0)?); state.effects.push(Effect::Call(pc, Vec::new())); return Ok(()); }
        ASK_COUNT => {
            state.asker = Some((argument(1)?, false));
            state.effects.push(Effect::Call(pc, vec![words(cpu, argument(0)? & !3, 4)?[0] >> (8 * (argument(0)? & 3)) & 0xf]));
            return Ok(());
        }
        ASK_PAGE => {
            state.asker = Some((argument(1)?, true));
            let mut request = words(cpu, argument(0)?, 16)?;
            request[0] &= 0xffff;
            state.effects.push(Effect::Call(pc, request));
            return Ok(());
        }
        DELAY => {
            state.rounds = state.rounds.saturating_sub(1);
            if state.rounds == 0 { put(cpu, IDENTIFIED, &[state.identified])?; }
        }
        READ_DIRECTORY => cpu.write_memory(u64::from(argument(0)?), &state.directory)?,
        READ_STORED => {
            let profile = state.kept.clone().unwrap_or_else(|| Random(u64::from(argument(1).unwrap_or(0)) << 8 | 7).bytes(PROFILE_BYTES));
            cpu.write_memory(u64::from(argument(0)?), &profile)?;
        }
        READ_DEFAULT => {
            let profile = Random(u64::from(argument(0)?) << 8 | 3).bytes(argument(2)? as usize);
            cpu.write_memory(u64::from(argument(1)?), &profile)?;
        }
        PREPARE | REFRESH | RESUME | USE_TABLES => {}
        _ => return Err(format!("calls {pc:#x}")),
    }
    let count = match pc { DELAY | PREPARE => 1, READ_DIRECTORY | READ_STORED => 2, READ_DEFAULT => 3, _ => 0 };
    let arguments = (0..count).map(argument).collect::<Result<_>>()?;
    state.effects.push(Effect::Call(pc, arguments));
    answer(if pc == READ_STORED && !state.stored { 1 } else { 0 })
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
type Sections = Vec<(u32, Vec<u8>)>;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen { effects: Vec<Effect>, memory: Vec<u32>, profile: String }

impl Guest {
    fn open(stock: &[u8], owned: Option<&Sections>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        cpu.map_zeroed(u64::from(BANK), BANK_BYTES, 7)?;
        let state = Box::new(UnsafeCell::new(State { directory: Vec::new(), kept: None, answers: Vec::new().into_iter(), rounds: 0, identified: 0, stored: false, message: None, parked: Vec::new(), entry: 0, events: 0, woken: false,
            asker: None, waits: None, paused: None, locked: 0, effects: Vec::new(), finished: false, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        if let Some(sections) = owned {
            for (start, end) in OWNED { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
            if mutation.is_none() {
                for (start, end) in OWNED { unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })? }; }
            }
        }
        for at in SERVICES.into_iter().chain([END, CALLBACK]) {
            put(&*cpu, at, &[RETURN])?;
            unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
        }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }

    fn reset(&mut self, case: &Case) -> Result<()> {
        let mut noise = Random(case.steps.len() as u64 | 1);
        for (address, bytes) in MEMORY { self.cpu.write_memory(u64::from(address), &noise.bytes(bytes))?; }
        for address in [READY, IDENTIFIED] { put(&*self.cpu, address, &[0])?; }
        put(&*self.cpu, BANK_POINTER, &[BANK])?;
        self.cpu.write_memory(u64::from(BANK), &vec![0; BANK_BYTES])?;
        self.cpu.write_memory(u64::from(DESCRIPTION), &[0; 0x80])?;
        let state = self.state.get_mut();
        (state.directory, state.kept, state.message, state.events, state.woken, state.asker, state.paused) = (case.directory.clone(), case.kept.clone(), None, 0, false, None, None);
        Ok(())
    }

    fn call(&mut self, entry: u32, arguments: &[u32], stack: u32) -> Result<u32> {
        for (index, value) in arguments.iter().enumerate() { set(&*self.cpu, arm::CORE[index], *value)?; }
        set(&*self.cpu, arm::CORE[13], stack)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        self.go(entry)?;
        get(&*self.cpu, arm::CORE[0])
    }
    fn go(&mut self, entry: u32) -> Result<()> {
        let mut entry = entry;
        self.state.get_mut().finished = false;
        loop {
            if entry == 0 { return Err("runs nothing".into()); }
            set(&*self.cpu, arm::CPSR, 0x13)?;
            let exit = self.cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(MOST_INSTRUCTIONS) });
            let state = self.state.get_mut();
            if let Some(failure) = state.failure.take() { return Err(failure); }
            exit.map_err(|error| error.to_string())?;
            if state.finished { return if state.locked == 0 { Ok(()) } else { Err("ends inside a critical section".into()) }; }
            let Some(mask) = state.waits.take() else { return Err(format!("stops at {:#x}", get(&*self.cpu, arm::PC)?)) };
            let registers: Vec<u32> = arm::CORE.iter().map(|register| get(&*self.cpu, *register)).collect::<Result<_>>()?;
            self.answer()?;
            for (register, value) in arm::CORE.iter().zip(&registers) { set(&*self.cpu, *register, *value)?; }
            let state = self.state.get_mut();
            state.finished = false;
            let over = if mask == 0 { std::mem::take(&mut state.woken) } else { state.events & mask != 0 };
            if mask == 0 && !over { return Err("sleeps for good".into()); }
            if over { state.events &= !mask; }
            set(&*self.cpu, arm::CORE[0], if over { 0 } else { TIMED_OUT })?;
            entry = registers[14];
        }
    }
    /// The link's task or the watch's calls back while the load waits.
    fn answer(&mut self) -> Result<()> {
        let state = self.state.get_mut();
        if let Some(paused) = state.paused.take() { return self.call(paused, &[], LINK_STACK).map(|_| ()); }
        let Some((asker, page)) = state.asker.take() else { return Ok(()) };
        let answer = state.answers.next().unwrap_or(Answer::Silent);
        let (status, reply) = match answer {
            Answer::Silent => return Ok(()),
            Answer::Failed(number) => (REFUSED, [u32::from(number), 0]),
            Answer::Counted(pages) => (0, [u32::from(pages) | 0x10000, 0]),
            Answer::Page { number, seed, signed } => {
                let mut data = Random(seed | 1).bytes(PAGE);
                if signed { data[0x47..0x49].copy_from_slice(&[0x55, 0xaa]); }
                self.cpu.write_memory(u64::from(PAGE_DATA), &data)?;
                (0, [u32::from(number), PAGE_DATA])
            }
        };
        put(&*self.cpu, DATA, &reply)?;
        let returned = self.call(asker, &[status, DATA], LINK_STACK)?;
        if page { self.state.get_mut().effects.push(Effect::Returned(returned)); }
        Ok(())
    }

    fn step(&mut self, event: &Event) -> Result<Seen> {
        self.state.get_mut().effects.clear();
        match event {
            Event::Create => {
                let created = self.call(CREATE, &[], STACK)?;
                self.state.get_mut().effects.push(Effect::Answer(created));
                let entry = self.state.get_mut().entry;
                self.call(entry, &[], TASK_STACK)?;
            }
            Event::Load { answers, rounds, identified, stored } => {
                let state = self.state.get_mut();
                (state.answers, state.rounds, state.identified, state.stored) = (answers.clone().into_iter(), *rounds, *identified, *stored);
                put(&*self.cpu, IDENTIFIED, &[if *rounds == 0 { *identified } else { UNDER_WAY }])?;
                let sent = self.call(LOAD, &[0, CALLBACK], STACK)?;
                let state = self.state.get_mut();
                state.effects.push(Effect::Answer(sent));
                let registers = std::mem::take(&mut state.parked);
                for (register, value) in arm::CORE.iter().zip(&registers) { set(&*self.cpu, *register, *value)?; }
                self.go(RECEIVE)?;
            }
            Event::Read(entry) => {
                put(&*self.cpu, DATA, &[0; 4])?;
                self.call(*entry, &[DATA], STACK)?;
                let read = words(&*self.cpu, DATA, 16)?;
                self.state.get_mut().effects.push(Effect::Call(*entry, read));
            }
            Event::Known => { let known = self.call(KNOWN, &[], STACK)?; self.state.get_mut().effects.push(Effect::Answer(known)); }
            Event::Set(values) => for (address, bytes) in values { self.cpu.write_memory(u64::from(*address), bytes)?; },
        }
        let memory = MEMORY.iter().map(|(address, count)| words(&*self.cpu, *address, *count)).collect::<Result<Vec<_>>>()?.concat();
        let profile = if matches!(event, Event::Load { .. }) { sha256(&bytes(&*self.cpu, BANK + PROFILE, PROFILE_BYTES)?) } else { String::new() };
        Ok(Seen { effects: self.state.get_mut().effects.clone(), memory, profile })
    }
}

fn difference(stock: &Seen, owned: &Seen) -> Option<String> {
    if stock.effects != owned.effects {
        let index = stock.effects.iter().zip(&owned.effects).position(|(stock, owned)| stock != owned).unwrap_or(stock.effects.len().min(owned.effects.len()));
        return Some(format!("effect {index}: {:x?}, not {:x?}", owned.effects.get(index), stock.effects.get(index)));
    }
    let addresses = MEMORY.iter().flat_map(|(address, bytes)| (0..*bytes as u32).step_by(4).map(move |at| address + at));
    if let Some((address, (stock, owned))) = addresses.zip(stock.memory.iter().zip(&owned.memory)).find(|(_, (stock, owned))| stock != owned) { return Some(format!("{address:#x} is {owned:#x}, not {stock:#x}")); }
    (stock.profile != owned.profile).then(|| "another profile in the bank".into())
}

struct Case { directory: Vec<u8>, kept: Option<Vec<u8>>, steps: Vec<Event> }

fn lens(random: &mut Random) -> Vec<u8> {
    let mut lens = random.bytes(0x80);
    lens[8..16].copy_from_slice(random.pick(&[b"FLSNW036", b"FLSNW037", b"FLSN____"]));
    lens[0x50..0x5a].copy_from_slice(random.pick(&[b"0@@0044500", b"0@@0044501", b"1@@0044500"]));
    for at in [0x5a, 0x5b] { lens[at] = random.below(2) as u8; }
    lens
}
fn directory(random: &mut Random, lenses: &[Vec<u8>]) -> Vec<u8> {
    let mut directory = random.bytes(DIRECTORY_BYTES);
    directory[..3].copy_from_slice(&[random.below(20) as u8, random.below(20) as u8, random.pick(&[0, 1, 3, 8, 20])]);
    directory[4..8].copy_from_slice(&0xabc1_23f9u32.to_le_bytes());
    for entry in directory[8..].chunks_exact_mut(0x80) {
        let lens = &lenses[random.below(lenses.len() as u64) as usize];
        entry[0x10..0x18].copy_from_slice(&lens[8..16]);
        entry[0x18..0x22].copy_from_slice(&lens[0x50..0x5a]);
        entry[0x2a..0x2c].copy_from_slice(&lens[0x5a..0x5c]);
        for at in [0x48, 0x49] { entry[at] = u8::from(random.one_in(3)); }
        if random.one_in(3) { let at = random.pick(&[0x10, 0x17, 0x18, 0x21, 0x2a, 0x2b]); entry[at] ^= 0x80; }
    }
    match random.below(12) {
        0 => directory[random.below(3) as usize] = random.pick(&[19, 20, 21, 0xff]),
        1 => directory[4 + random.below(4) as usize] ^= 1,
        2 => directory.fill(0),
        // Stock reads nothing before the flash memory is ready.
        3 => directory.clear(),
        _ => {}
    }
    directory
}
/// The pages in the order of the requests, one behind.
fn pages(random: &mut Random) -> Vec<Answer> {
    let count = if random.one_in(8) { 4 + random.below(125) as u16 } else { random.pick(&[4, 5, 6, 9, 14]) };
    let mut answers = vec![Answer::Counted(count)];
    answers.extend((0..count).map(|number| Answer::Page { number, seed: random.next(), signed: number == count - 4 }));
    answers.push(if random.one_in(2) { Answer::Page { number: 0xffff, seed: 0, signed: false } } else { Answer::Failed(0xff00) });
    if random.one_in(2) {
        let at = random.below(answers.len() as u64) as usize;
        answers[at] = match (random.below(6), answers[at]) {
            (0, _) => Answer::Silent,
            (1, _) => Answer::Failed(random.pick(&[0, 3, 0xffff, 0xff00])),
            (2, Answer::Page { seed, .. }) => Answer::Page { number: random.pick(&[count, count - 1, count + 1, 0xffff, 0]), seed, signed: true },
            (3, _) => Answer::Page { number: count - 4, seed: 1, signed: false },
            (_, answer) => answer,
        };
        if at == 0 && matches!(answers[0], Answer::Page { .. }) { answers[0] = Answer::Silent; }
    }
    answers
}
fn case(seed: u64) -> Case {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let random = &mut random;
    let lenses: Vec<Vec<u8>> = (0..4).map(|_| lens(random)).collect();
    let mut steps = vec![Event::Create, Event::Set(vec![(READY, 1u32.to_le_bytes().to_vec()), (DESCRIPTION, lenses[0].clone())])];
    for _ in 0..12 {
        steps.push(match random.below(8) {
            0 => Event::Set(vec![(BANK + 0x204, vec![random.below(2) as u8, random.below(2) as u8])]),
            1 => Event::Set(vec![(READY, u32::from(!random.one_in(3)).to_le_bytes().to_vec())]),
            2 => Event::Set(vec![(DESCRIPTION, lenses[random.below(4) as usize].clone())]),
            3 => Event::Known,
            4 => Event::Read(random.pick(&[TITLE, NUMBER])),
            _ => Event::Load { answers: pages(random), rounds: if random.one_in(4) { random.below(20) as u32 } else { 0 }, identified: if random.one_in(6) { REFUSED } else { 0 }, stored: !random.one_in(4) },
        });
    }
    Case { directory: directory(random, &lenses), kept: None, steps }
}

/// The capture's lens is one the camera keeps, so both sides end in the capture's own profile and memory.
fn recorded(ram: &[u8]) -> Result<(Case, Vec<(u32, Vec<u8>)>)> {
    let bytes = |address: u32, count: usize| ram.get((address & 0x3fff_ffff) as usize..).and_then(|ram| ram.get(..count)).map(<[u8]>::to_vec).ok_or("the capture is short");
    let bank = u32::from_le_bytes(bytes(BANK_POINTER, 4)?.try_into().unwrap());
    let steps = vec![Event::Create,
        Event::Set(vec![(READY, 1u32.to_le_bytes().to_vec()), (DESCRIPTION, bytes(DESCRIPTION, 0x80)?), (BANK + 0x204, bytes(bank + 0x204, 2)?)]),
        Event::Known, Event::Load { answers: Vec::new(), rounds: 3, identified: 0, stored: true }, Event::Read(TITLE), Event::Read(NUMBER)];
    let ends = vec![(LOADING + 0x3c, bytes(LOADING + 0x3c, 0x84)?), (DIRECTORY, bytes(DIRECTORY, DIRECTORY_BYTES)?)];
    Ok((Case { directory: bytes(DIRECTORY, DIRECTORY_BYTES)?, kept: Some(bytes(bank + PROFILE, PROFILE_BYTES)?), steps }, ends))
}

fn run(guest: &mut Guest, case: &Case) -> Result<Vec<Seen>> {
    guest.reset(case)?;
    case.steps.iter().enumerate().map(|(index, step)| guest.step(step).map_err(|error| format!("{error} at step {index} {step:x?}"))).collect()
}
fn compare(owned: &mut Guest, case: &Case, stock: &[Seen]) -> Result<Option<(usize, String)>> {
    owned.reset(case)?;
    for (index, (step, seen)) in case.steps.iter().zip(stock).enumerate() {
        match owned.step(step) {
            Err(error) => return Ok(Some((index, error))),
            Ok(owned) => if let Some(what) = difference(seen, &owned) { return Ok(Some((index, what))); }
        }
    }
    Ok(None)
}

#[derive(Serialize)]
struct Failure { seed: u64, step: usize, what: String, event: String, effects: String }
#[derive(Default, Serialize)]
struct Report {
    /// The variables stock's functions read, and those that had one value in all runs.
    read: usize, never_varied: Vec<String>, never_ran: Vec<String>,
    image4: String, elf: String, cases: usize, loads: usize, effects: usize, pages: usize, ways: BTreeMap<String, usize>, known: [usize; 2],
    recorded: Option<Vec<String>>, failures: Vec<Failure>, executed: usize, faults: usize, missed: Vec<Mutation>, passed: bool,
}
const CASES: u64 = 1500;

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, elf, captured, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let elf = read(&PathBuf::from(elf))?;
    let owned = sections(&elf, &OWNED)?;
    let mut report = Report { image4: sha256(&stock), elf: sha256(&elf), cases: CASES as usize, ..Report::default() };

    let (case_recorded, ends) = recorded(&read(&PathBuf::from(captured))?)?;
    let mut guest = Guest::open(&stock, None, None)?;
    let seen = run(&mut guest, &case_recorded)?;
    let mut recorded: Vec<String> = Vec::new();
    for (address, end) in ends { if bytes(&*guest.cpu, address, end.len())? != end { recorded.push(format!("stock leaves {address:#x} unlike the capture")); } }
    if let Some((step, what)) = compare(&mut Guest::open(&stock, Some(&owned), None)?, &case_recorded, &seen)? { recorded.push(format!("step {step}: {what}")); }
    report.recorded = Some(recorded);

    let coverage = Coverage::default();
    let mut runs: Vec<(Case, Vec<Seen>)> = on_threads(CASES as usize, |index| {
        let case = case(index as u64 + 1);
        let mut guest = Guest::open(&stock, None, None)?;
        let _watched = coverage.watch(&*guest.cpu, &OWNED)?;
        let seen = run(&mut guest, &case).map_err(|error| format!("stock, seed {}: {error}", index + 1))?;
        Ok((case, seen))
    }).into_iter().collect::<Result<_>>()?;
    runs.push((case_recorded, seen));
    // One guest for all cases, as the faults have it.
    let mut unchanged = Guest::open(&stock, Some(&owned), None)?;
    for (index, (case, seen)) in runs.iter().enumerate() {
        for seen in seen {
            report.effects += seen.effects.len();
            report.pages += seen.effects.iter().filter(|effect| matches!(effect, Effect::Returned(_))).count();
            if seen.effects.iter().any(|effect| matches!(effect, Effect::Callback(_))) {
                report.loads += 1;
                let way: Vec<String> = seen.effects.iter().filter_map(|effect| match effect {
                    Effect::Call(READ_STORED, _) => Some("stored".into()),
                    Effect::Call(ASK_COUNT, _) => Some("lens".into()),
                    Effect::Call(PREPARE, origin) => Some(format!("prepared {}", origin[0])),
                    Effect::Call(READ_DEFAULT, part) if part[0] == 1 => Some("default".into()),
                    _ => None,
                }).collect();
                *report.ways.entry(way.join(", ")).or_default() += 1;
            }
        }
        for (event, seen) in case.steps.iter().zip(seen) { if matches!(event, Event::Known) && let Some(Effect::Answer(known)) = seen.effects.last() { report.known[*known as usize] += 1; } }
        if let Some((step, what)) = compare(&mut unchanged, case, seen)? {
            report.failures.push(Failure { seed: index as u64 + 1, step, what, event: format!("{:x?}", case.steps[step]), effects: format!("{:x?}", seen[step].effects) });
        }
    }
    let executed = std::mem::take(&mut unchanged.state.get_mut().executed);
    report.executed = executed.len();
    (report.read, report.never_varied) = coverage.never_varied();
    report.never_ran = coverage.never_ran(&OWNED);
    report.passed = report.failures.is_empty() && report.recorded.as_ref().is_some_and(Vec::is_empty);
    if report.failures.is_empty() {
        let faults: Vec<Mutation> = owned.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
            .filter(|(address, _)| executed.contains(address)).filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        report.missed = on_threads(faults.len(), |index| -> Result<Option<Mutation>> {
            let mut guest = Guest::open(&stock, Some(&owned), Some(faults[index]))?;
            for (case, seen) in &runs { if compare(&mut guest, case, seen)?.is_some() { return Ok(None); } }
            Ok(Some(faults[index]))
        }).into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("lens-data-replay: {error}"); ExitCode::from(2) }
    }
}
