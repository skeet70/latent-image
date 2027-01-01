//! Compares the owned lens supply with the five places of stock's lens watch that switch it: register reads and writes,
//! waits and interrupt masks in order, and the verdict on the contacts. Stock's other calls are answered and not compared.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-power-replay IMAGE4 POWER_ELF OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const WATCH: (u32, u32) = (0x6c1cc8, 0x6c5a7c);
const OWNED: (u32, u32) = (0x6c2f00, 0x6c5a7c);
const RAM_BYTES: usize = 0x1000000;
const END: u32 = 0x60000000;
const STACK: u32 = 0x60020000;
const RETURN: u32 = 0xe12fff1e;
const PINS: u32 = 0xfff89000;
const MASK: u32 = 0x42574;
const UNMASK: u32 = 0x4257c;
const DELAY: u32 = 0x723ce8;
const RECEIVE: u32 = 0x725318;
const LENS_INPUTS: [u32; 3] = [0x14, 0x94, 0x354];
const STATE: u32 = 0x96aff4;
const PUBLIC: u32 = 0x95e1d0;
const POWERED_AT_BOOT: u32 = 0x8e1f5c;
const POWERED_BY_LOADER: u32 = 0x400a0140;

/// What stock tells `0x6c2db0` about the contacts.
const CONTACTS_REFUSED: u32 = 5;
const CONTACTS_OTHER: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Place { Boot, On, Release, Confirm, Off }
impl Place {
    const ALL: [Place; 5] = [Place::Boot, Place::On, Place::Release, Place::Confirm, Place::Off];
    fn stock(self) -> u32 { match self { Place::Boot => 0x6c28f4, Place::On => 0x6c31f0, Place::Release => 0x6c2398, Place::Confirm => 0x6c2248, Place::Off => 0x6c1f18 } }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Load(u32, u32), Store(u32, u32), Mask(bool), Delay(u32) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Seen { effects: Vec<Effect>, verdict: Option<u32> }

struct Random(u64);
impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 24) as u32
    }
}

struct State { inputs: BTreeMap<u32, u32>, effects: Vec<Effect>, masked: bool, told: Option<u32>, finished: bool, traced: bool, executed: BTreeSet<u32>, lowest: u32, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
unsafe fn load(offset: u64, size: u32, data: *mut c_void) -> u64 {
    let (_, state) = unsafe { parts(data) };
    if size != 4 { state.failure.get_or_insert(format!("reads {size} bytes at {offset:#x}")); }
    let value = state.inputs.get(&(offset as u32)).copied().unwrap_or(0);
    state.effects.push(Effect::Load(PINS + offset as u32, value));
    u64::from(value)
}
unsafe fn store(offset: u64, size: u32, value: u64, data: *mut c_void) {
    let (_, state) = unsafe { parts(data) };
    if size != 4 { state.failure.get_or_insert(format!("stores {size} bytes at {offset:#x}")); }
    state.effects.push(Effect::Store(PINS + offset as u32, value as u32));
    if offset as u32 == 0x358 { state.inputs.insert(0x358, value as u32); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    if !state.traced { return; }
    state.executed.insert(address as u32);
    if let Ok(stack) = get(cpu, arm::CORE[13]) { state.lowest = state.lowest.min(stack); }
}
unsafe fn service(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let argument = get(cpu, arm::CORE[0]).unwrap_or(0);
    let mut answer = 0;
    match address as u32 {
        END | RECEIVE => { state.finished = true; let _ = cpu.stop(); return; }
        MASK => { state.effects.push(Effect::Mask(true)); state.masked = true; answer = 0x53; }
        UNMASK => {
            state.effects.push(Effect::Mask(false));
            if !std::mem::replace(&mut state.masked, false) || argument != 0x53 { state.failure.get_or_insert("unmasks without a mask".into()); }
        }
        DELAY => state.effects.push(Effect::Delay(argument)),
        TELL => { state.told = Some(argument); }
        _ => {}
    }
    let _ = set(cpu, arm::CORE[0], answer);
}
/// Where stock reports an attach's result. The report itself switches the supply off again, which is `Place::Off`.
const TELL: u32 = 0x6c2db0;

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }

impl Guest {
    fn open(stock: &[u8], owned: Option<&[(u32, Vec<u8>)]>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, 0x40000000u64] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        let state = Box::new(UnsafeCell::new(State { inputs: BTreeMap::new(), effects: Vec::new(), masked: false, told: None, finished: false, traced: false, executed: BTreeSet::new(), lowest: STACK, failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data: *mut c_void = (&raw mut *context).cast();
        unsafe { cpu.map_mmio(u64::from(PINS), 0x1000, Mmio { read: load, write: store, data })? };
        let mut called: BTreeSet<u32> = [END, MASK, UNMASK, DELAY, RECEIVE, TELL].into();
        if owned.is_none() {
            for (index, word) in stock[(WATCH.0 - IMAGE4) as usize..(WATCH.1 - IMAGE4) as usize].chunks_exact(4).enumerate() {
                let word = u32::from_le_bytes(word.try_into().unwrap());
                if word & 0x0f000000 != 0x0b000000 || word >> 28 == 15 { continue; }
                let target = (WATCH.0 + 4 * index as u32 + 8).wrapping_add((((word << 8) as i32) >> 6) as u32);
                if !(WATCH.0..WATCH.1).contains(&target) { called.insert(target); }
            }
        }
        for at in called {
            put(&*cpu, at, &[RETURN])?;
            unsafe { cpu.install_hook(Hook::Instruction { callback: service, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
        }
        if let Some(sections) = owned {
            for (address, bytes) in sections {
                cpu.write_memory(u64::from(*address), bytes)?;
                if mutation.is_none() {
                    unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(*address), end: u64::from(*address) + bytes.len() as u64 - 1 } })? };
                }
            }
        }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }

    fn call(&mut self, entry: u32, arguments: [u32; 2], inputs: &BTreeMap<u32, u32>) -> Result<Seen> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        state.effects.clear();
        (state.inputs, state.masked, state.told, state.finished) = (inputs.clone(), false, None, false);
        set(cpu, arm::CPSR, 0x13)?;
        for (index, value) in arguments.into_iter().enumerate() { set(cpu, arm::CORE[index], value)?; }
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(100_000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if !state.finished || state.masked { return Err(format!("does not end properly, at {:#x}", get(cpu, arm::PC)?)); }
        Ok(Seen { effects: state.effects.clone(), verdict: state.told })
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Case { place: Place, waits: bool, identifies: bool, refusals: u32, inputs: [u32; 4] }
impl Case {
    fn of(seed: u64) -> Self {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        for _ in 0..4 { random.next(); }
        let place = Place::ALL[seed as usize % 5];
        let (kind, waits, identifies) = (random.next() % 8, random.next() % 2 != 0, random.next() % 2 != 0);
        let mut inputs = [random.next(), random.next(), random.next(), random.next()];
        if kind > 2 {
            // Contacts as a fitting lens leaves them, some with one line wrong.
            inputs[0] = inputs[0] & !0x90 | 0x80;
            inputs[1] = inputs[1] & !0x1000 | if waits || identifies { 0 } else { 0x1000 };
            inputs[2] = inputs[2] & !0x124 | 0x120;
            if kind == 3 { inputs[2] ^= 0x104; }
            if kind == 4 { inputs[(random.next() % 3) as usize] ^= [0x10, 0x80, 0x1000, 0x100, 4, 0x20][(random.next() % 6) as usize]; }
        }
        Self { place, waits, identifies, refusals: random.next() % 4, inputs }
    }
    fn registers(&self) -> BTreeMap<u32, u32> { LENS_INPUTS.into_iter().chain([0x358]).zip(self.inputs).collect() }
}

fn stock(guest: &mut Guest, case: &Case) -> Result<Seen> {
    let cpu = &*guest.cpu;
    put(cpu, STATE, &vec![0; 0x408 / 4])?;
    put(cpu, PUBLIC, &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0])?;
    put(cpu, POWERED_AT_BOOT, &[0])?;
    put(cpu, POWERED_BY_LOADER, &[0])?;
    let (waits, identifies) = (u32::from(case.waits), u32::from(case.identifies));
    // The message's words, and the start's copy of them.
    if case.place == Place::On { put(cpu, STATE + 0x10, &[waits, 1, 0, identifies])?; } else { put(cpu, STATE + 0x3c, &[waits, identifies])?; }
    put(cpu, STATE + 0x48, &[case.refusals])?;
    put(cpu, STATE, &[1])?;
    if case.place == Place::Boot { put(cpu, STATE, &[0])?; }
    guest.call(case.place.stock(), [0; 2], &case.registers())
}
const ENTRIES: [u32; 5] = [0x6c2f00, 0x6c2f04, 0x6c2f08, 0x6c2f0c, 0x6c2f10];
fn owned(guest: &mut Guest, case: &Case) -> Result<Seen> {
    let mut seen = guest.call(ENTRIES[case.place as usize], [u32::from(case.waits), u32::from(case.identifies)], &case.registers())?;
    if case.place == Place::On { seen.verdict = match get(&*guest.cpu, arm::CORE[0])? { 0 => None, 1 => Some(CONTACTS_REFUSED), 2 => Some(CONTACTS_OTHER), other => return Err(format!("answers {other}")) }; }
    Ok(seen)
}

const CASES: u64 = 4000;
#[derive(Serialize)]
struct Failure { case: Case, stock: Seen, owned: Result<Seen> }
#[derive(Default, Serialize)]
struct Report { image4: String, power: String, cases: usize, verdicts: BTreeMap<String, usize>, failures: Vec<Failure>, different: usize, examples: Vec<(Case, Seen)>, stack: u32, executed: usize, words: usize, faults: usize, missed: Vec<Mutation>, passed: bool }

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, power, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let image = read(&PathBuf::from(image4))?;
    let mut report = Report { image4: sha256(&image), cases: CASES as usize, ..Report::default() };
    let mut guest = Guest::open(&image, None, None)?;
    let cases: Vec<(Case, Seen)> = (0..CASES).map(|seed| { let case = Case::of(seed); stock(&mut guest, &case).map(|seen| (case, seen)).map_err(|error| format!("stock, {case:?}: {error}")) }).collect::<Result<_>>()?;
    for (case, seen) in &cases {
        let count = report.verdicts.entry(format!("{:?} {:?}", case.place, seen.verdict)).or_default();
        *count += 1;
        if *count == 1 { report.examples.push((*case, seen.clone())); }
    }
    if power != "-" {
        let elf = read(&PathBuf::from(power))?;
        report.power = sha256(&elf);
        let sections = sections(&elf, &[OWNED])?;
        let mut guest = Guest::open(&image, Some(&sections), None)?;
        guest.state.get_mut().traced = true;
        for (case, expected) in &cases {
            let seen = owned(&mut guest, case);
            if seen.as_ref() != Ok(expected) {
                report.different += 1;
                if report.failures.len() < 5 { report.failures.push(Failure { case: *case, stock: expected.clone(), owned: seen }); }
            }
        }
        let state = guest.state.get_mut();
        (report.stack, report.executed) = (STACK - state.lowest, state.executed.len());
        report.words = sections.iter().map(|(_, bytes)| bytes.len() / 4).sum();
        report.passed = report.different == 0;
        if report.passed {
            let faults: Vec<Mutation> = sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
                .filter(|(address, _)| state.executed.contains(address)).filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word })).collect();
            report.faults = faults.len();
            report.missed = on_threads(faults.len(), |index| -> Result<Option<Mutation>> {
                let mut guest = Guest::open(&image, Some(&sections), Some(faults[index]))?;
                Ok(cases.iter().all(|(case, expected)| owned(&mut guest, case).as_ref() == Ok(expected)).then_some(faults[index]))
            }).into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
        }
    }
    let _ = words(&*guest.cpu, STATE, 4)?;
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("lens-power-replay: {error}"); ExitCode::from(2) }
    }
}
