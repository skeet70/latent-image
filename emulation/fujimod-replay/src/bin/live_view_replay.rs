//! Replays the live view callbacks and messages of a `native-run` trace through stock's code and, given a link, through
//! the owned code: the recorded memory after each call, every word written, register access and outward call must agree.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{Elf, Fault, fault}, replay::{get, on_threads, put, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, btree_map}, ffi::c_void, path::Path, process::ExitCode, ptr::NonNull};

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
const DEVICES: (u32, usize) = (0xff000000, 0x1000000);
/// A boot ROM routine that stock's overlay drawing calls; here it returns at once.
const ROM_CALL: u32 = 0xfeb00020;
/// The controls of the picture transform's channels, whose bit 0 says that a channel is at rest.
const TRANSFORM_CONTROLS: [u32; 3] = [0xfff12000, 0xfff13000, 0xfff14000];
const OWNED: (u32, usize) = (0x7000000, 0x40000);
const END: u32 = 0x60000000;
const CALLBACK: u32 = 0x60000100;
const STACK: u32 = 0x60020000;
const STACK_BYTES: u32 = 0x10000;
const STATE: u32 = 0x16fec34;
/// The task's received message, which a woken task fills before `Shown` returns.
const MAILBOX: u32 = 0x16fea2c;
/// Where stock marks a leaving display buffer when none was shown: index `0xffff` of a pool of seven.
const OUTSIDE_POOL: u32 = 0x187ed14;
const VARIATIONS: u64 = 200;
const RETURN: u32 = 0xe12fff1e;
/// Grants coprocessors 10 and 11 and sets FPEXC.EN, for stock's copies through the VFP registers.
const ENABLE_VFP: [u32; 5] = [0xe3a0060f, 0xee010f50, 0xe3a00101, 0xeee80a10, RETURN];
/// Stock's fatal stop and a wait for a device end here.
const INSTRUCTIONS: usize = 400_000;
const START: u32 = 0x60000200;
const TOKEN: u32 = 0x53;
/// The task that shows a frame.
const SENDER: u32 = 0x31;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Service { EnterCritical, LeaveCritical, CurrentTask, Send, ReduceFrame, ReducePlane, StartDisplaySignals, Callback }
impl Service {
    const ALL: [(u32, Self); 8] = [(0x7235d8, Self::EnterCritical), (0x7236b0, Self::LeaveCritical), (0x723cb8, Self::CurrentTask), (0x72503c, Self::Send),
        (0x10547b8, Self::ReduceFrame), (0x10547ec, Self::ReducePlane), (0xeeb7c0, Self::StartDisplaySignals), (CALLBACK, Self::Callback)];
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
        match self { Self::Send | Self::ReduceFrame | Self::ReducePlane | Self::StartDisplaySignals | Self::Callback => 1, _ => 0 }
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
#[derive(Clone)]
struct Event { entry: Entry, arguments: [u32; 2], aperture: u16, before: Vec<Vec<u8>>, after: Vec<Vec<u8>> }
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
        events.push(Event { entry, arguments: [number(&row[3])?, number(&row[4])?], aperture: 0, before: state(row)?, after: state(end)? });
    }
    Ok(Recording { digest: sha256(&bytes), memory, pieces, events })
}

/// A deterministic source of choices.
struct Dice(u64);
impl Dice {
    fn new(seed: u64) -> Self { Self(0x9e37_79b9_7f4a_7c15 ^ (seed + 1).wrapping_mul(0x2545_f491_4f6c_dd1d)) }
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % end as u64) as usize
    }
    fn of(&mut self, choices: &[u32]) -> u32 { choices[self.below(choices.len())] }
}

/// Words of the state block with the values that decide a branch.
const WORDS: [(u32, &[u32]); 41] = [
    (0x8, &[0, 1, 2, 5]), (0xc, &[0, 1, 2]), (0x10, &[0, 1]), (0x18, &[2, 3, 3, 4, 7, 14]), (0x4438, &[0, 1]), (0x4460, &[0, 1]), (0x446c, &[0, 7]), (0x4470, &[0, 9]), (0x4480, &[0, 2]),
    (0x449c, &[0, 1, 2]), (0x44a8, &[0x40003, 0x100009, 0x30002, 0x10001, 0]), (0x44b0, &[0, 1, 2, 3, 10]), (0x44b8, &[0, 1, 2]), (0x44d0, &[0, 1, 2]), (0x44dc, &[0, 1, 3]),
    (0x44e0, &[0, 1]), (0x4524, &[0, 1]), (0x4568, &[0, 1]), (0x4570, &[0, 1, 2, 3, 4]), (0x4590, &[0, 1, 2]), (0x4630, &[0, 1]), (0x4640, &[0, 1]), (0x4644, &[0, 1]), (0x4648, &[0, 1]),
    (0x4668, &[0, 1]), (0x466c, &[0, 1, 2]), (0x46fc, &[0, 1]), (0x4b9c, &[0, 1]), (0x4bb4, &[0, 1, 2]), (0x4bb8, &[0, 1]), (0x4bd0, &[0, 3, 9, 12, 15, 16, 20, 29, 30]), (0x4cc8, &[0, 1]),
    (0x4d94, &[0, 1]), (0x4da0, &[0, 1]), (0x4ef0, &[0, 1]), (0x4670, &[0, 1]),
    (0x4cd4, &[0, 1, 2, 3]), (0x44d8, &[0, 1, 3]), (0x44ac, &[0, 1]), (0x4528, &[0, 1, 45]), (0x46e8, &[0, 1]),
];
const BYTES: [(u32, &[u8]); 6] = [(0x44bc, &[0, 1, 2]), (0x44d4, &[0, 1, 2]), (0x4521, &[0, 0, 4, 5, 6, 14]), (0x4546, &[0, 1]), (0x4545, &[0, 1]), (0x4547, &[0, 1])];
/// The controller's sensor mode. It varies over modes that have a frame time: for the others stock keeps a stack word
/// as the time and ours the last one.
const MODE: u32 = 0x169953c;
/// Its display size, its aperture and the stamp on its readout settings.
const CONTROLLER: [u32; 8] = [0x16995b8, 0x16995bc, 0x1699548, 0x1699558, 0x1699610, 0x1699614, 0x1699618, 0x169961c];
/// The callbacks of the start and of the three delayed changes, the overlay's hold and the face search's head.
const CALLBACKS: [u32; 4] = [0x16fe9bc, 0x16fe9f8, 0x16fe9fc, 0x16fea04];
/// The aperture position that the lens last reported. Without a lens it is 0.
const APERTURE: u32 = 0x942b84;
const HELD: u32 = 0x1703734;
const FACE_SEARCH: (u32, u32) = (0x170332c, 0x1703336);
const BUFFER_STATES: [u32; 8] = [0, 1, 2, 3, 5, 6, 13, 27];
const REDUCTION_STATES: [u32; 4] = [0, 13, 21, 23];

/// The recorded call with some of the state's switches and buffers at other values.
fn varied(event: &Event, pieces: &[(u32, usize)], seed: u64) -> Event {
    let (mut event, mut dice) = (event.clone(), Dice::new(seed));
    let mut before = std::mem::take(&mut event.before);
    let mut poke = |address: u32, bytes: &[u8]| {
        let piece = pieces.iter().position(|(start, size)| (*start..*start + *size as u32).contains(&address)).expect("a varied word outside the recorded ranges");
        let at = (address - pieces[piece].0) as usize;
        before[piece][at..at + bytes.len()].copy_from_slice(bytes);
    };
    for (offset, choices) in WORDS { if dice.below(4) == 0 { poke(STATE + offset, &dice.of(choices).to_le_bytes()); } }
    for (offset, choices) in BYTES { if dice.below(4) == 0 { poke(STATE + offset, &[choices[dice.below(choices.len())]]); } }
    for word in CONTROLLER { if dice.below(3) == 0 { poke(word, &dice.of(&[0, 2, 5]).to_le_bytes()); } }
    if dice.below(4) == 0 { poke(MODE, &dice.of(&[0, 12, 15, 18, 21, 31, 34]).to_le_bytes()); }
    if dice.below(2) == 0 {
        for (index, buffer) in (0..4).map(|index| (index, STATE + 0x94 + 0x18 * index)) {
            for (offset, value) in [(0, 0x4300_0000 + 0x2_0000 * index), (8, 640), (12, 426)] { poke(buffer + offset, &value.to_le_bytes()); }
        }
    }
    for (first, count) in [(0xf4, 7), (0x19c, 5)] {
        if dice.below(2) == 0 { continue; }
        for buffer in (0..count).map(|index| STATE + first + 0x18 * index) {
            poke(buffer + 4, &dice.of(&BUFFER_STATES).to_le_bytes());
            poke(buffer + 0x10, &dice.of(&[0, 0, 0x10, 0x20, 0x200, 0x210, 0x40000, 0x40010]).to_le_bytes());
        }
        if dice.below(4) == 0 { poke(STATE + first, &[0; 4]); }
    }
    if dice.below(2) == 0 {
        for reduction in (0..5).map(|index| STATE + 0x42c4 + 0x1c * index) {
            poke(reduction, &dice.of(&REDUCTION_STATES).to_le_bytes());
            poke(reduction + 4, &dice.of(&[0, 0x20, 0x100, 0x400, 0x500]).to_le_bytes());
        }
    }
    if dice.below(2) == 0 {
        let second = dice.below(1000) as u32;
        poke(STATE + 0x4450, &second.to_le_bytes());
        poke(STATE + 0x444c, &(second + dice.below(4) as u32).to_le_bytes());
    }
    if dice.below(3) == 0 { poke(STATE + 0x4bb0, &(dice.of(&[0, 1, 0x800, 0x801]) as u16).to_le_bytes()); }
    for callback in CALLBACKS { poke(callback, &dice.of(&[0, CALLBACK, CALLBACK]).to_le_bytes()); }
    poke(CALLBACKS[0], &CALLBACK.to_le_bytes());
    if dice.below(3) == 0 { poke(HELD, &dice.of(&[0, 1]).to_le_bytes()); }
    poke(FACE_SEARCH.0, &dice.of(&[0, 1, 2]).to_le_bytes());
    poke(FACE_SEARCH.1, &[dice.below(2) as u8]);
    event.before = before;
    event.aperture = [0, 0x123, 0x7ff][dice.below(3)];
    event
}

#[derive(Default)]
struct State { effects: Vec<Effect>, /// Each word written, with what it held before.
    written: BTreeMap<u32, u32>, executed: BTreeSet<u32>, critical: i32, failure: Option<String> }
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
    let address = DEVICES.0 + offset as u32;
    let value = u32::from(TRANSFORM_CONTROLS.contains(&address));
    state.effects.push(Effect::Register { address, write: false, value });
    u64::from(value)
}
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) {
    let (_, state, _) = unsafe { Context::of(data) };
    state.effects.push(Effect::Register { address: DEVICES.0 + offset as u32, write: true, value: value as u32 });
}
unsafe fn written(_: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let (cpu, state, _) = unsafe { Context::of(data) };
    let address = address as u32;
    if address >= END { return; }
    let address = if address >= SHARED.0 { address } else { address & !ALIAS };
    for word in (address & !3..address + bytes as u32).step_by(4) {
        if let btree_map::Entry::Vacant(first) = state.written.entry(word) { first.insert(words(cpu, word, 4).map_or(0, |words| words[0])); }
    }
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
            let mut described: Vec<u32> = described;
            if *service == Service::Send && (STACK - STACK_BYTES..STACK).contains(&described[2]) {
                // Only stock's own code sends one; it leaves some of the payload unset.
                described[2] = STACK;
            }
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
struct Guest<'a> { cpu: Box<dyn Cpu>, context: Box<Context>, _ram: Backing, inputs: &'a Inputs, clean: BTreeMap<u32, u32> }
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
        cpu.map_zeroed(u64::from(ROM_CALL & !0xfff), 0x1000, 7)?;
        for (address, bytes) in inputs.stock.iter().chain(&inputs.recording.memory) { cpu.write_memory(u64::from(*address), bytes)?; }
        if owned {
            let link = inputs.link.as_ref().ok_or("no owned link")?;
            for (address, bytes) in &link.sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        if let Some(Mutation { address, word, .. }) = mutation { put(&*cpu, address, &[word])?; }
        let services = Service::ALL.into_iter().collect::<BTreeMap<_, _>>();
        for entry in services.keys().chain([&END, &ROM_CALL]) { put(&*cpu, *entry, &[RETURN])?; }
        let context = Box::new(Context { cpu: &raw const *cpu, state: UnsafeCell::default(), services });
        let data = (&raw const *context).cast_mut().cast::<c_void>();
        unsafe {
            cpu.map_mmio(u64::from(DEVICES.0), DEVICES.1, Mmio { read: load, write: store, data })?;
            cpu.install_hook(Hook::Instruction { callback: instruction, data, range: HookRange::All })?;
            cpu.install_hook(Hook::Memory { callback: written, data, read: false, write: true, range: HookRange::All })?;
        }
        put(&*cpu, START, &ENABLE_VFP)?;
        set(&*cpu, arm::CPSR, 0x13)?;
        set(&*cpu, arm::CORE[14], END)?;
        cpu.run(Run { begin: u64::from(START), until: Some(u64::from(END)), watchdog_us: 1_000_000, instructions: None }).map_err(|error| format!("VFP: {error:?}"))?;
        Ok(Self { cpu, context, _ram: ram, inputs, clean: BTreeMap::new() })
    }

    /// Runs from the recorded memory. What earlier calls wrote is taken back first.
    fn call(&mut self, event: &Event, entry: u32) -> Result<Left> {
        let cpu = &*self.cpu;
        for (address, word) in std::mem::take(&mut self.clean) { put(cpu, address, &[word])?; }
        for ((address, _), bytes) in self.inputs.recording.pieces.iter().zip(&event.before) { cpu.write_memory(u64::from(*address), bytes)?; }
        cpu.write_memory(u64::from(APERTURE), &event.aperture.to_le_bytes())?;
        let state = self.context.state.get_mut();
        *state = State { executed: std::mem::take(&mut state.executed), ..State::default() };
        for index in 0..13 { set(cpu, arm::CORE[index], event.arguments.get(index).copied().unwrap_or(0))?; }
        set(cpu, arm::CPSR, 0x13)?;
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let ran = cpu.run(Run { begin: u64::from(entry), until: Some(u64::from(END)), watchdog_us: 60_000_000, instructions: Some(INSTRUCTIONS) });
        let state = self.context.state.get_mut();
        self.clean = std::mem::take(&mut state.written);
        if let Some(failure) = state.failure.take() { return Err(failure); }
        ran.map_err(|error| format!("{error:?} at {:#x}", get(cpu, arm::PC).unwrap_or(0)))?;
        let at = get(cpu, arm::PC)?;
        if at != END { return Err(format!("stops at {at:#x}")); }
        if state.critical != 0 { return Err("returns inside a critical section".into()); }
        if get(cpu, arm::CORE[13])? != STACK { return Err("returns with another stack pointer".into()); }
        let effects = std::mem::take(&mut state.effects);
        let memory = self.clean.keys().map(|address| Ok((*address, words(cpu, *address, 4)?[0]))).collect::<Result<Vec<_>>>()?;
        Ok(Left { memory, effects })
    }

    /// What `address` held when `event` began.
    fn before(&self, address: u32, event: &Event) -> Option<u32> {
        let recorded = self.inputs.recording.pieces.iter().zip(&event.before).find(|((start, size), _)| (*start..*start + *size as u32).contains(&address));
        match recorded {
            Some(((start, _), bytes)) => bytes.get((address - start) as usize..)?.first_chunk::<4>().map(|word| u32::from_le_bytes(*word)),
            None => self.clean.get(&address).copied(),
        }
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
struct Difference { event: usize, seed: Option<u64>, entry: Entry, what: String }
#[derive(Default, Serialize)]
struct Report {
    recording: String, events: BTreeMap<String, usize>, changed_words: usize,
    /// Words of stock's result that are not the recorded ones, by address.
    stock_differs: BTreeMap<String, usize>, stock_failures: Vec<Difference>,
    varied: usize,
    /// Varied calls that stock's own code does not finish on this memory, by entry and reason.
    unfinished: BTreeMap<String, usize>,
    /// Calls in which stock marks a buffer outside its pool.
    outside_pool: usize,
    services: BTreeMap<String, usize>, registers: BTreeMap<String, usize>, messages: Vec<(usize, u32)>,
    owned_differences: Vec<Difference>, unexecuted: Vec<u32>, faults: usize, noticed_on_the_recording: usize, unnoticed: Vec<Mutation>, passed: bool,
}

/// Stock's stage callback `0x1031a88` has no effect and no owned form.
const ENTRY_SYMBOLS: [(&str, u32); 8] = [("xm1_live_first_field", 0x1031ad4), ("xm1_live_second_field", 0x1031b78), ("xm1_live_display", 0x1031c54),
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
    let (events, pieces) = (&inputs.recording.events, &inputs.recording.pieces);
    let mut guest = Guest::open(&inputs, false, None)?;
    let mut cases: Vec<(Option<u64>, usize, Event, Left)> = Vec::new();
    for (index, event) in events.iter().enumerate() {
        *report.events.entry(format!("{:x?}", event.entry)).or_default() += 1;
        match guest.call(event, event.entry.address()) {
            Err(what) => report.stock_failures.push(Difference { event: index, seed: None, entry: event.entry, what }),
            Ok(left) => {
                for [address, ..] in guest.against_recording(event)? {
                    if event.entry != Entry::Shown || address != MAILBOX { *report.stock_differs.entry(format!("{:x?} {address:#x}", event.entry)).or_default() += 1; }
                }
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
                cases.push((None, index, event.clone(), left));
            }
        }
    }
    let originals = cases.len();
    for seed in 0..VARIATIONS * events.len() as u64 {
        let index = seed as usize % events.len();
        let event = varied(&events[index], pieces, seed);
        match guest.call(&event, event.entry.address()) {
            Err(what) => *report.unfinished.entry(format!("{:x?} {}", event.entry, what.split(':').next().unwrap_or_default())).or_default() += 1,
            Ok(left) => {
                report.varied += 1;
                report.outside_pool += usize::from(left.memory.iter().any(|(address, _)| *address == OUTSIDE_POOL));
                cases.push((Some(seed), index, event, left));
            }
        }
    }
    if inputs.link.is_some() {
        let stock_name = |address: u32| entries.iter().find(|(_, owned)| **owned == address).map_or(address, |(stock, _)| *stock);
        let compare = |guest: &mut Guest<'_>, event: &Event, expected: &Left| -> Option<String> {
            let Some(entry) = entries.get(&event.entry.address()) else {
                return (!expected.effects.is_empty() || !expected.memory.is_empty()).then(|| "stock's call has an effect".into());
            };
            match guest.call(event, *entry) {
                Err(what) => Some(what),
                Ok(mut left) => {
                    for effect in &mut left.effects {
                        if let Effect::Service { service: Service::ReduceFrame | Service::StartDisplaySignals, arguments, .. } = effect { arguments[0] = stock_name(arguments[0]); }
                    }
                    if left.effects != expected.effects {
                        let at = left.effects.iter().zip(&expected.effects).take_while(|(ours, theirs)| ours == theirs).count();
                        return Some(format!("effect {at}: ours {:x?}, stock's {:x?}", left.effects.get(at), expected.effects.get(at)));
                    }
                    let theirs: BTreeMap<_, _> = expected.memory.iter().copied().filter(|(address, _)| *address != OUTSIDE_POOL).collect();
                    let read = |address: u32| words(&*guest.cpu, address, 4).map_or(0, |words| words[0]);
                    theirs.iter().find(|(address, value)| read(**address) != **value).map(|(address, value)| format!("{address:#x}: ours {:#x}, stock's {value:#x}", read(*address)))
                        .or_else(|| left.memory.iter().find(|(address, value)| !theirs.contains_key(address) && guest.before(*address, event) != Some(*value)).map(|(address, value)| format!("{address:#x}: only ours writes it, {value:#x}")))
                }
            }
        };
        let mut owned = Guest::open(&inputs, true, None)?;
        for (seed, index, event, expected) in &cases {
            if let Some(what) = compare(&mut owned, event, expected) { report.owned_differences.push(Difference { event: *index, seed: *seed, entry: event.entry, what }); }
        }
        if report.owned_differences.is_empty() {
            let executed = &owned.context.state.get_mut().executed;
            let link: Vec<(u32, u32)> = inputs.link.iter().flat_map(|link| &link.sections)
                .flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)).map(|(word, address)| (address, u32::from_le_bytes(word.try_into().unwrap())))).collect();
            report.unexecuted = link.iter().map(|(address, _)| *address).filter(|address| !executed.contains(address)).collect();
            let faults: Vec<Mutation> = link.iter().filter(|(address, _)| executed.contains(address))
                .filter_map(|(address, word)| fault(*word).map(|(fault, word)| Mutation { address: *address, word, fault })).collect();
            report.faults = faults.len();
            let noticed = on_threads(faults.len(), |index| {
                let mut guest = Guest::open(&inputs, true, Some(faults[index])).ok()?;
                cases.iter().position(|(_, _, event, expected)| compare(&mut guest, event, expected).is_some())
            });
            report.noticed_on_the_recording = noticed.iter().flatten().filter(|case| **case < originals).count();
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
