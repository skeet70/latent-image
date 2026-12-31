//! Replays the live view callbacks and messages of a `native-run` trace through stock's code and, given a link, through
//! the owned code: the recorded memory after each call, every word written, register access and outward call must agree.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{Elf, Fault, fault}, replay::{get, on_threads, put, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::Path, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "live-view-replay KERNEL0 IMAGE4 IMAGE5 PLAIN PLAN_JSON RUN_JSON LINK_ELF|- OUTPUT_JSON";

const IMAGES: [(u32, &str); 4] = [
    (0x40000, "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882"),
    (0x61c400, "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"),
    (0xbf1a00, "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a"),
    (0x1100000, "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d"),
];
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const SHARED: (u32, usize) = (0x5ff00000, 0x100000);
const DEVICES: (u32, usize) = (0xfe000000, 0x2000000);
const OWNED: (u32, usize) = (0x7000000, 0x40000);
const END: u32 = 0x60000000;
const STACK: u32 = 0x60020000;
const RETURN: u32 = 0xe12fff1e;
const TOKEN: u32 = 0x53;
/// The task that shows a frame.
const SENDER: u32 = 0x31;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Service { EnterCritical, LeaveCritical, CurrentTask, Send, ReduceFrame, ReducePlane }
impl Service {
    const ALL: [(u32, Self); 6] = [(0x7235d8, Self::EnterCritical), (0x7236b0, Self::LeaveCritical), (0x723cb8, Self::CurrentTask), (0x72503c, Self::Send),
        (0x10547b8, Self::ReduceFrame), (0x10547ec, Self::ReducePlane)];
    /// The words behind the pointer in the second argument, with the bits the caller sets.
    fn described(self) -> &'static [u32] {
        const ALL: u32 = u32::MAX;
        const HALF: u32 = 0xffff;
        match self {
            Self::Send => &[ALL; 3],
            Self::ReduceFrame => &[ALL, HALF, 0, ALL, HALF, 0, ALL, HALF, 0, ALL, HALF, 0, ALL, HALF, 0, ALL, HALF],
            Self::ReducePlane => &[ALL, ALL, HALF, 0, ALL, HALF, ALL, 0xff_ffff],
            _ => &[],
        }
    }
    fn arguments(self) -> usize {
        match self { Self::Send | Self::ReduceFrame | Self::ReducePlane => 1, _ => 0 }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Service { service: Service, arguments: Vec<u32>, described: Vec<u32> }, Register { address: u32, write: bool, value: u32 } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Entry { FirstField, FieldStage, SecondField, Display, Shown, Message(u32) }
impl Entry {
    fn address(self) -> u32 {
        match self { Self::FirstField => 0x1031ad4, Self::FieldStage => 0x1031a88, Self::SecondField => 0x1031b78, Self::Display => 0x1031c54, Self::Shown => 0x102dec8, Self::Message(handler) => handler }
    }
}
struct Event { entry: Entry, arguments: [u32; 2], before: Vec<Vec<u8>>, after: Vec<Vec<u8>> }
struct Recording { digest: String, memory: Vec<(u32, Vec<u8>)>, pieces: Vec<(u32, usize)>, events: Vec<Event> }

fn number(value: &serde_json::Value) -> Result<u32> {
    let text = value.as_str().ok_or_else(|| format!("{value} is no number"))?;
    u32::from_str_radix(text.trim_start_matches("0x"), 16).map_err(|error| format!("{text}: {error}"))
}
fn unhex(value: &serde_json::Value) -> Result<Vec<u8>> {
    let text = value.as_str().ok_or("a read without bytes")?.as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8).ok_or("a byte that is not hexadecimal");
    text.chunks_exact(2).map(|pair| Ok(digit(pair[0])? << 4 | digit(pair[1])?)).collect()
}

/// The run's trace, with the ranges its plan names for every site.
fn recording(plan: &Path, run: &Path) -> Result<Recording> {
    let bytes = read(run)?;
    let parse = |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).map_err(|error| error.to_string());
    let (document, plan) = (parse(&bytes)?, parse(&read(plan)?)?);
    let traces = |sample: &&serde_json::Value| !sample["action"]["trace"].is_null();
    let traced = plan["samples"].as_array().and_then(|samples| samples.iter().find(traces)).ok_or("no trace in the plan")?;
    let sample = document["samples"].as_array().and_then(|samples| samples.iter().find(|sample| sample["label"] == traced["label"])).ok_or("the run has no sample of the plan's trace")?;
    let memory = sample["reads"].as_array().ok_or("no memory in the trace's sample")?.iter()
        .map(|part| Ok((number(&part["address"])?, unhex(&part["bytes"])?))).collect::<Result<Vec<_>>>()?;
    let reads = traced["action"]["trace"]["reads"].as_object().and_then(|reads| reads.values().next()).and_then(|reads| reads.as_array()).ok_or("a trace without reads")?;
    let pieces: Vec<(u32, usize)> = reads.iter().map(|read| Some((read[0].as_u64()? as u32, read[1].as_u64()? as usize))).collect::<Option<_>>().ok_or("a read without a fixed address")?;
    let rows = document["sites"].as_array().ok_or("no trace rows")?;
    let state = |row: &serde_json::Value| row[5].as_array().ok_or("a row without reads")?.iter().map(unhex).collect::<Result<Vec<_>>>();
    let label = |row: &serde_json::Value| row[2].as_str().unwrap_or_default().to_owned();
    let mut events = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let name = label(row);
        let entry = match name.as_str() {
            "first" => Entry::FirstField, "stage" => Entry::FieldStage, "second" => Entry::SecondField, "display" => Entry::Display, "shown" => Entry::Shown,
            "message" => Entry::Message(0),
            _ => continue,
        };
        // The post that ends a shown frame wakes the task before the call returns.
        let ends = rows[index + 1..].iter().take_while(|row| label(row) == format!("{name}-done")).last()
            .or_else(|| rows.get(index + 1).filter(|_| entry == Entry::Shown));
        let Some(end) = ends else { continue };
        events.push(Event { entry, arguments: [number(&row[3])?, number(&row[4])?], before: state(row)?, after: state(end)? });
    }
    Ok(Recording { digest: sha256(&bytes), memory, pieces, events })
}

#[derive(Default)]
struct State { effects: Vec<Effect>, written: BTreeSet<u32>, executed: BTreeSet<u32>, critical: i32, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: UnsafeCell<State>, services: BTreeMap<u32, Service> }
impl Context {
    /// # Safety
    /// `data` is the context the hook was installed with, and no other borrow of its state is alive.
    unsafe fn of<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State, &'a BTreeMap<u32, Service>) {
        let context = unsafe { &*data.cast::<Context>() };
        unsafe { (&*context.cpu, &mut *context.state.get(), &context.services) }
    }
}

unsafe fn load(offset: u64, _: u32, data: *mut c_void) -> u64 {
    let (_, state, _) = unsafe { Context::of(data) };
    state.effects.push(Effect::Register { address: DEVICES.0 + offset as u32, write: false, value: 0 });
    0
}
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) {
    let (_, state, _) = unsafe { Context::of(data) };
    state.effects.push(Effect::Register { address: DEVICES.0 + offset as u32, write: true, value: value as u32 });
}
unsafe fn written(_: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let (_, state, _) = unsafe { Context::of(data) };
    let address = address as u32;
    if address >= END { return; }
    let address = if address >= SHARED.0 { address } else { address & !ALIAS };
    state.written.extend((address & !3..address + bytes as u32).step_by(4));
}
unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state, services) = unsafe { Context::of(data) };
    let pc = address as u32;
    state.executed.insert(pc);
    let Some(service) = services.get(&pc) else { return };
    let mut answer = || -> Result<()> {
        let registers = [get(cpu, arm::CORE[0])?, get(cpu, arm::CORE[1])?, get(cpu, arm::CORE[2])?];
        let result = match service {
            Service::EnterCritical => { state.critical += 1; TOKEN }
            Service::LeaveCritical => { state.critical -= 1; 0 }
            Service::CurrentTask => SENDER,
            _ => 0,
        };
        if service.arguments() > 0 {
            let described = words(cpu, registers[1], 4 * service.described().len())?.into_iter().zip(service.described()).map(|(word, set)| word & set).collect();
            state.effects.push(Effect::Service { service: *service, arguments: registers[..service.arguments()].to_vec(), described });
        }
        set(cpu, arm::CORE[0], result)
    };
    if let Err(error) = answer() { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32, fault: Fault }
struct Inputs { stock: Vec<(u32, Vec<u8>)>, recording: Recording, link: Option<Elf> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest<'a> { cpu: Box<dyn Cpu>, context: Box<Context>, _ram: Backing, inputs: &'a Inputs, dirty: BTreeSet<u32>, clean: BTreeMap<u32, u32> }
#[derive(PartialEq)]
struct Left { memory: Vec<(u32, u32)>, effects: Vec<Effect> }

impl<'a> Guest<'a> {
    fn open(inputs: &'a Inputs, owned: bool, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(SHARED.0), SHARED.1, 7)?;
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        cpu.map_zeroed(u64::from(OWNED.0), OWNED.1, 7)?;
        for (address, bytes) in inputs.stock.iter().chain(&inputs.recording.memory) { cpu.write_memory(u64::from(*address), bytes)?; }
        if owned {
            let link = inputs.link.as_ref().ok_or("no owned link")?;
            for (address, bytes) in &link.sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        if let Some(Mutation { address, word, .. }) = mutation { put(&*cpu, address, &[word])?; }
        let services = Service::ALL.into_iter().collect::<BTreeMap<_, _>>();
        for entry in services.keys().chain([&END]) { put(&*cpu, *entry, &[RETURN])?; }
        let context = Box::new(Context { cpu: &raw const *cpu, state: UnsafeCell::default(), services });
        let data = (&raw const *context).cast_mut().cast::<c_void>();
        unsafe {
            cpu.map_mmio(u64::from(DEVICES.0), DEVICES.1, Mmio { read: load, write: store, data })?;
            cpu.install_hook(Hook::Instruction { callback: instruction, data, range: HookRange::All })?;
            cpu.install_hook(Hook::Memory { callback: written, data, read: false, write: true, range: HookRange::All })?;
        }
        Ok(Self { cpu, context, _ram: ram, inputs, dirty: BTreeSet::new(), clean: BTreeMap::new() })
    }

    /// Runs from the recorded memory. What earlier calls wrote is taken back first.
    fn call(&mut self, event: &Event, entry: u32) -> Result<Left> {
        let cpu = &*self.cpu;
        for (address, word) in std::mem::take(&mut self.clean) { put(cpu, address, &[word])?; }
        for ((address, _), bytes) in self.inputs.recording.pieces.iter().zip(&event.before) { cpu.write_memory(u64::from(*address), bytes)?; }
        let snapshot = self.dirty.iter().map(|address| Ok((*address, words(cpu, *address, 4)?[0]))).collect::<Result<BTreeMap<_, _>>>()?;
        let state = self.context.state.get_mut();
        *state = State { executed: std::mem::take(&mut state.executed), ..State::default() };
        for index in 0..13 { set(cpu, arm::CORE[index], event.arguments.get(index).copied().unwrap_or(0))?; }
        set(cpu, arm::CPSR, 0x13)?;
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let ran = cpu.run(Run { begin: u64::from(entry), until: Some(u64::from(END)), watchdog_us: 5_000_000, instructions: None });
        let state = self.context.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        ran.map_err(|error| format!("{error:?} at {:#x}", get(cpu, arm::PC).unwrap_or(0)))?;
        let at = get(cpu, arm::PC)?;
        if at != END { return Err(format!("stops at {at:#x}")); }
        if state.critical != 0 { return Err("returns inside a critical section".into()); }
        if get(cpu, arm::CORE[13])? != STACK { return Err("returns with another stack pointer".into()); }
        let written = std::mem::take(&mut state.written);
        let effects = std::mem::take(&mut state.effects);
        let memory = written.iter().map(|address| Ok((*address, words(cpu, *address, 4)?[0]))).collect::<Result<Vec<_>>>()?;
        self.clean = snapshot;
        self.dirty.extend(written);
        Ok(Left { memory, effects })
    }

    /// The words that differ from the recording: address, ours, recorded.
    fn against_recording(&self, event: &Event) -> Result<Vec<[u32; 3]>> {
        let mut found = Vec::new();
        for ((address, bytes), after) in self.inputs.recording.pieces.iter().zip(&event.after) {
            let recorded = after.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap()));
            found.extend(words(&*self.cpu, *address, *bytes)?.into_iter().zip(recorded).zip((*address..).step_by(4)).filter(|((ours, theirs), _)| ours != theirs).map(|((ours, theirs), at)| [at, ours, theirs]));
        }
        Ok(found)
    }
}

#[derive(Serialize)]
struct Difference { event: usize, entry: Entry, what: String }
#[derive(Default, Serialize)]
struct Report {
    recording: String, events: BTreeMap<String, usize>, changed_words: usize,
    /// Words of stock's result that are not the recorded ones, by address.
    stock_differs: BTreeMap<String, usize>, stock_failures: Vec<Difference>,
    services: BTreeMap<String, usize>, registers: BTreeMap<String, usize>, messages: Vec<(usize, u32)>,
    owned_differences: Vec<Difference>, faults: usize, unnoticed: Vec<Mutation>, passed: bool,
}

const ENTRY_SYMBOLS: [(&str, u32); 9] = [("xm1_live_first_field", 0x1031ad4), ("xm1_live_field_stage", 0x1031a88), ("xm1_live_second_field", 0x1031b78), ("xm1_live_display", 0x1031c54),
    ("xm1_live_shown", 0x102dec8), ("xm1_live_on_first_field", 0x103243c), ("xm1_live_on_second_field", 0x1031ca8), ("xm1_live_on_display", 0x1031dc0), ("xm1_live_on_shown", 0x1031928)];

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [kernel0, image4, image5, plain, plan, run, link, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let mut stock = Vec::new();
    for ((base, digest), path) in IMAGES.into_iter().zip([kernel0, image4, image5, plain]) {
        let bytes = read(Path::new(path))?;
        if sha256(&bytes) != digest { return Err(format!("{path} is not the pinned image")); }
        stock.push((base, bytes));
    }
    let mut recording = recording(Path::new(plan), Path::new(run))?;
    let link = if link == "-" { None } else { Some(Elf::parse(&read(Path::new(link))?)?) };
    let entries: BTreeMap<u32, u32> = match &link {
        Some(link) => ENTRY_SYMBOLS.iter().map(|(name, stock)| link.symbols.get(*name).map(|at| (*stock, *at)).ok_or_else(|| format!("no {name} in the link"))).collect::<Result<_>>()?,
        None => BTreeMap::new(),
    };
    // A message's row in the state's table gives its handler.
    let word = |address: u32| stock.iter().find_map(|(base, bytes)| bytes.get(address.wrapping_sub(*base) as usize..)?.first_chunk::<4>()).map(|word| u32::from_le_bytes(*word));
    for event in &mut recording.events {
        if event.entry == Entry::Message(0) { event.entry = Entry::Message(word(event.arguments[0] + 4).ok_or("a message row outside the images")?); }
    }
    let inputs = Inputs { stock, recording, link };
    let mut report = Report { recording: inputs.recording.digest.clone(), ..Report::default() };
    let mut guest = Guest::open(&inputs, false, None)?;
    let mut expected = Vec::new();
    for (index, event) in inputs.recording.events.iter().enumerate() {
        *report.events.entry(format!("{:x?}", event.entry)).or_default() += 1;
        match guest.call(event, event.entry.address()) {
            Err(what) => { report.stock_failures.push(Difference { event: index, entry: event.entry, what }); expected.push(None); }
            Ok(left) => {
                for [address, ..] in guest.against_recording(event)? { *report.stock_differs.entry(format!("{:x?} {address:#x}", event.entry)).or_default() += 1; }
                report.changed_words += left.memory.len();
                for effect in &left.effects {
                    match effect {
                        Effect::Service { service, described, .. } => {
                            *report.services.entry(format!("{:x?} {service:?}", event.entry)).or_default() += 1;
                            if *service == Service::Send { report.messages.push((index, described[0] & 0xffff)); }
                        }
                        Effect::Register { address, write, .. } => *report.registers.entry(format!("{:x?} {} {address:#x}", event.entry, if *write { "write" } else { "read" })).or_default() += 1,
                    }
                }
                expected.push(Some(left));
            }
        }
    }
    if inputs.link.is_some() {
        let compare = |guest: &mut Guest<'_>, index: usize| -> Option<String> {
            let (event, expected) = (&inputs.recording.events[index], expected[index].as_ref()?);
            match guest.call(event, entries[&event.entry.address()]) {
                Err(what) => Some(what),
                Ok(left) if left.effects != expected.effects => {
                    let at = left.effects.iter().zip(&expected.effects).take_while(|(ours, theirs)| ours == theirs).count();
                    Some(format!("effect {at}: ours {:x?}, stock's {:x?}", left.effects.get(at), expected.effects.get(at)))
                }
                Ok(left) => {
                    let ours: BTreeMap<_, _> = left.memory.iter().copied().collect();
                    let theirs: BTreeMap<_, _> = expected.memory.iter().copied().collect();
                    let read = |address: u32| words(&*guest.cpu, address, 4).map_or(0, |words| words[0]);
                    theirs.iter().find(|(address, value)| read(**address) != **value).map(|(address, value)| format!("{address:#x}: ours {:#x}, stock's {value:#x}", read(*address)))
                        .or_else(|| ours.iter().find(|(address, value)| !theirs.contains_key(address) && guest.clean.get(address).is_none_or(|before| before != *value)).map(|(address, value)| format!("{address:#x}: only ours writes it, {value:#x}")))
                }
            }
        };
        let mut owned = Guest::open(&inputs, true, None)?;
        for index in 0..inputs.recording.events.len() {
            if let Some(what) = compare(&mut owned, index) { report.owned_differences.push(Difference { event: index, entry: inputs.recording.events[index].entry, what }); }
        }
        if report.owned_differences.is_empty() {
            let executed = &owned.context.state.get_mut().executed;
            let faults: Vec<Mutation> = inputs.link.iter().flat_map(|link| &link.sections)
                .flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)).map(|(word, address)| (address, u32::from_le_bytes(word.try_into().unwrap()))))
                .filter(|(address, _)| executed.contains(address))
                .filter_map(|(address, word)| fault(word).map(|(fault, word)| Mutation { address, word, fault })).collect();
            report.faults = faults.len();
            let noticed = on_threads(faults.len(), |index| {
                let mut guest = Guest::open(&inputs, true, Some(faults[index])).ok()?;
                (0..inputs.recording.events.len()).find(|event| compare(&mut guest, *event).is_some())
            });
            report.unnoticed = faults.iter().zip(noticed).filter(|(_, noticed)| noticed.is_none()).map(|(fault, _)| *fault).collect();
        }
    }
    report.passed = report.stock_differs.is_empty() && report.stock_failures.is_empty() && report.owned_differences.is_empty();
    write(Path::new(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("live-view-replay: {error}"); ExitCode::from(2) }
    }
}
