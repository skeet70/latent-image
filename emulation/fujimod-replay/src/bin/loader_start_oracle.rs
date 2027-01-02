//! Compares a loader's owned start with stock from the boot record's entry to the first dispatch, and its exception and
//! interrupt entries one call at a time.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::files::{read, sha256, write};
use fujimod_replay::linked_unit::{fault, with_identity, Elf, Fault};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::{Path, PathBuf}, process::ExitCode, ptr::NonNull};


type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "loader-start-oracle a|b PARENT_FFBOOT LOADER_ELF INTERRUPT_ELF OUTPUT_JSON\n       loader-start-oracle installed-handoffs STAGED_FFBOOT OUTPUT_JSON";

/// The parts of a loader the unit replaces, and the addresses that differ between the two.
struct Loader {
    core: u32,
    code: (u32, u32),
    extents: &'static [(u32, u32)],
    data: u32,
    vectors: u32,
}
const IMAGE: u32 = 0xc00000;
const EXTENTS_A: [(u32, u32); 24] = [(0x40000, 0x40100), (0x40128, 0x40168), (0x40368, 0x40b00), (0x40b24, 0x40c8c), (0x40cac, 0x40de4), (0x424f8, 0x4252c),
    (0x42574, 0x42588), (0x4259c, 0x425c8), (0x427b8, 0x427d4), (0x42830, 0x42a98), (0x42b00, 0x42eb0), (0x434f0, 0x43550), (0x43810, 0x439d8), (0x43a3c, 0x43c48),
    (0x43e18, 0x43f70), (0x43f9c, 0x44018), (0x47580, 0x47604), (0x48044, 0x480cc), (0x48e38, 0x48edc), (0x4a9bc, 0x4aa44), (0x4b38c, 0x4b41c), (0x4ccbc, 0x4cd24),
    (0x4ce38, 0x4d094), (0x4daa0, 0x4dae0)];
const EXTENTS_B: [(u32, u32); 26] = [(0xd0000, 0xd0100), (0xd0128, 0xd0168), (0xd0368, 0xd0b00), (0xd0b24, 0xd0c8c), (0xd0cac, 0xd0de4), (0xd24f8, 0xd252c),
    (0xd2574, 0xd2588), (0xd259c, 0xd25c8), (0xd27b8, 0xd27d4), (0xd2830, 0xd2a98), (0xd2b00, 0xd2eb0), (0xd34f0, 0xd3550), (0xd3810, 0xd398c), (0xd39f0, 0xd3c04),
    (0xd3d8c, 0xd3dd4), (0xd3dd4, 0xd3f2c), (0xd3f58, 0xd3fd4), (0xd7540, 0xd75c4), (0xd8004, 0xd808c), (0xd8df8, 0xd8e9c), (0xda97c, 0xdaa04), (0xdb34c, 0xdb3dc),
    (0xdbdfc, 0xdbe44), (0xdcc7c, 0xdcce4), (0xdcdf8, 0xdd054), (0xdda64, 0xddaa0)];
const LOADERS: [Loader; 2] = [Loader { core: 0, code: (0x40000, 0x4dae0), extents: &EXTENTS_A, data: 0x4dae0, vectors: 0 },
    Loader { core: 1, code: (0xd0000, 0xddaa0), extents: &EXTENTS_B, data: 0xddaa0, vectors: 0xffff0000 }];
impl Loader {
    fn stack(&self) -> (u32, u32) { (self.data + 0x15174, self.data + 0x15980) }
    fn service(&self, entry: u32) -> u32 { self.code.0 + entry - 0x40000 }
}
const HOOK_WORDS: [(u32, u32); 2] = [(0x40b58, 0xe8bd8800), (0x40cf4, 0xeb00025b)];
const RAM_BYTES: usize = 0x1000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f000f0;
const RETURN: u32 = 0xe12fff1e;
const RESUME: u32 = 0xe1b0f00e;
const DEVICES: (u32, usize) = (0xfff80000, 0x40000);
const TIMER: u32 = 0xfff91000;
const TICK_RELOAD: u32 = 30_000;
const LAMP: u32 = 0xfff893c0;

const ENTRY: u32 = 0x40020;
const LOG_START: u32 = 0x41354;
const LOG: u32 = 0x41668;
const POWER_SWITCH: u32 = 0x40df8;
const HALT: u32 = 0x410fc;
const DISPATCH: u32 = 0x43688;
const FAULT: u32 = 0x40cac;
const MEETING_MISSED: u32 = 0x6018;
const FIRST_TASK_MISSING: u32 = 0x601c;
const SERVICES: [(u32, usize); 3] = [(LOG_START, 1), (LOG, 2), (POWER_SWITCH, 0)];

/// The answer of a service whose caller must not depend on it.
const UNUSED: u32 = 0x5a5a_5a5a;
const STUBS: u32 = 0x60000000;
const PHASE: u32 = STUBS;
const TICK: u32 = STUBS + 4;
const EXCEPTION: u32 = STUBS + 8;
const END: u32 = STUBS + 12;
const STACK: u32 = 0x60008000;
const FRAME: u32 = 0x60006000;
const REPORT: u32 = 0x69cc6c;

const RELEASE: u32 = 0xa00c4;
const MEETING: u32 = 0xc0808;
const PAGE: u32 = 0xa0600;
const LENS_POWER: u32 = 0xa0140;
const OWNER: u32 = 0xb20634;
/// The witness's owner numbers.
const HELD_BY_CORE1: u32 = 1;
const HELD_BY_CORE0: u32 = 2;
const PEER_STEP: u32 = 0xb20730;
const HALF_BIT: u32 = 0xb20608;
/// The blocks both cores share, undefined at the hand-over like the loader's data and stack.
const SHARED: (u32, u32) = (0xa0000, 0xc1000);
const SLOTS: u32 = 0x24;
/// How far below the start-up stack's end neither start reaches.
const STACK_USED: u32 = 0x460;
const LAMP_LEVEL: u32 = 0xb20618;
/// The core's own memory, which holds the exception stacks, and the words the interrupt stack takes from it.
const FAST: (u32, usize) = (0x7000_0000, 0x2000);
const INTERRUPT_STACK: (u32, u32) = (0x7000_0c00, 0x7000_1ffc);
const PAINT: u32 = 0x5051_5249;
const SYS: u32 = 0x1f;
/// From the loader's data.
const TASK_DEFINITIONS: u32 = 0xe3cc;
const TASK_DEFINITION_BYTES: u32 = 40;
/// Task slots the first phase marks for the autostart.
const AUTOSTARTED: [u32; 3] = [0, 41, 119];
const FIRST_TASK_EXISTS: u32 = TASK_DEFINITIONS + 103 * TASK_DEFINITION_BYTES + 0x24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Device { address: u32, value: u32 }, Call { entry: u32, arguments: Vec<u32> } }

/// Core 1, which arrives `after` instructions once it is released and the meeting is open.
#[derive(Clone, Copy)]
struct Peer { after: Option<usize>, open: Option<usize> }

/// Core 0 as loader B sees it: it lets core 1 go, opens the meeting, and lets core 1 go on. It stops after `ends` of them.
#[derive(Clone, Copy)]
struct Primary { done: u8, ends: u8, quiet: bool }

struct TimerCounts(u32);

struct State {
    loader: &'static Loader,
    entered: usize,
    lowest: u32,
    effects: Vec<Effect>,
    lamp: Vec<(usize, u32)>,
    shared: Vec<(u32, u32)>,
    steps: Vec<u32>,
    executed: BTreeSet<u32>,
    peer: Peer,
    primary: Primary,
    limit: usize,
    count: u32,
    per_read: u32,
    after_tick: Option<TimerCounts>,
    switch_polls: u32,
    first_task: bool,
    /// Counts after the wait began at which core 1 gives the lamp back.
    gives_back: Option<u32>,
    ended: Option<u32>,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hook and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, ram: Backing }

fn set(cpu: &dyn Cpu, register: Register, value: u32) -> Result<()> { cpu.write_register(register, &value.to_le_bytes()) }
fn get(cpu: &dyn Cpu, register: Register) -> Result<u32> {
    let mut bytes = [0; 4];
    cpu.read_register(register, &mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
fn words(cpu: &dyn Cpu, address: u32, count: usize) -> Result<Vec<u32>> {
    let mut bytes = vec![0; 4 * count];
    cpu.read_memory(u64::from(address), &mut bytes)?;
    Ok(bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect())
}

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.failure = Some(error); let _ = cpu.stop(); }
}

unsafe fn memory(access: Access, address: u64, _: i32, value: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let (address, value) = (address as u32, value as u32);
    if access == Access::Read {
        if address == TIMER {
            state.count = state.count.wrapping_add(state.per_read);
            if let Some(TimerCounts(elapsed)) = &mut state.after_tick {
                *elapsed += state.per_read;
                state.count %= TICK_RELOAD;
            }
            if let Err(error) = cpu.write_memory(u64::from(TIMER), &state.count.to_le_bytes()) { state.failure = Some(error.to_string()); }
            if state.gives_back.is_some_and(|counts| state.count.wrapping_sub(0xffff_0000) >= counts) {
                state.gives_back = None;
                if let Err(error) = cpu.write_memory(u64::from(OWNER), &0u32.to_le_bytes()) { state.failure = Some(error.to_string()); }
            }
        }
        return;
    }
    match address {
        LAMP => state.lamp.push((state.effects.len(), value)),
        0xfff80000..0xffff0000 => state.effects.push(Effect::Device { address, value }),
        // Core 1's vector slots.
        0xffff0000.. => {}
        _ => {
            let at = address & !ALIAS;
            if at == RELEASE || (MEETING..MEETING + 16).contains(&at) { state.shared.push((at, value)); }
            if at == MEETING + 4 && value == 0x87654321 { state.peer.open = Some(state.entered); }
            if at == PAGE + 4 * state.loader.core { state.steps.push(value); }
        }
    }
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    let argument = |index: usize| get(cpu, arm::CORE[index]);
    let loader = state.loader;
    let place = if (loader.code.0..loader.code.1).contains(&pc) { pc - loader.code.0 + 0x40000 } else { pc };
    if [END, HALT, DISPATCH, MEETING_MISSED, FIRST_TASK_MISSING].contains(&place) {
        state.ended = Some(place);
        if place == DISPATCH { state.effects.push(Effect::Call { entry: place, arguments: vec![argument(0)?] }); }
        return cpu.stop();
    }
    state.entered += 1;
    let stack = argument(13)?;
    if get(cpu, arm::CPSR)? & 0x1f != SYS && !(ALIAS..STUBS).contains(&stack) || (loader.stack().0..=loader.stack().1).contains(&(stack & !ALIAS)) { state.lowest = state.lowest.min(stack); }
    if let Peer { after: Some(after), open: Some(open) } = state.peer && state.entered >= open + after && words(cpu, RELEASE, 1)? == [1] {
        state.peer.open = None;
        cpu.write_memory(u64::from(MEETING + 12), &1u32.to_le_bytes())?;
    }
    if let (1, Some(after)) = (loader.core, state.peer.after) && state.primary.done < state.primary.ends {
        let put = |address: u32, words: &[u32]| cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        let due = match state.primary.done {
            0 => state.entered >= after,
            1 => state.entered >= 2 * after + 200,
            _ => state.entered % 97 == 0 && words(cpu, MEETING + 12, 1)? == [1],
        };
        if due {
            match state.primary.done {
                0 => { state.primary.quiet = state.effects.is_empty(); put(MEETING, &[0; 4])?; put(RELEASE, &[1])?; }
                1 => put(MEETING + 4, &[0x87654321])?,
                _ => put(MEETING, &[0x87654321, 0])?,
            }
            state.primary.done += 1;
        }
    }
    if (STUBS..END).contains(&pc) {
        let arguments = if pc == TICK { Vec::new() } else { vec![argument(0)?] };
        let phase = argument(0)?;
        state.effects.push(Effect::Call { entry: pc, arguments });
        if (pc, phase, loader.core) == (PHASE, 1, 0) {
            if state.first_task {
                cpu.write_memory(u64::from(loader.data + FIRST_TASK_EXISTS), &1u32.to_le_bytes())?;
            } else {
                state.count = TICK_RELOAD - state.per_read;
                state.after_tick = Some(TimerCounts(0));
            }
        }
        if pc == PHASE && phase == [1, 4][loader.core as usize] {
            for slot in AUTOSTARTED { cpu.write_memory(u64::from(loader.data + TASK_DEFINITIONS + slot * TASK_DEFINITION_BYTES), &2u32.to_le_bytes())?; }
        }
        return set(cpu, arm::CORE[0], if pc == PHASE && phase == 2 { REPORT } else { UNUSED });
    }
    if let Some((_, count)) = SERVICES.iter().find(|(entry, _)| *entry == place) {
        state.effects.push(Effect::Call { entry: place, arguments: (0..*count).map(argument).collect::<Result<_>>()? });
        let mut result = UNUSED;
        if place == POWER_SWITCH { state.switch_polls += 1; result = u32::from(state.switch_polls == 3); }
        return set(cpu, arm::CORE[0], result);
    }
    state.executed.insert(pc);
    if words(cpu, pc, 1)? == [RESUME] { state.ended = Some(RESUME); return cpu.stop(); }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
struct Images<'a> { loader: &'static Loader, parent: &'a [u8], unit: &'a Elf, interrupts: &'a Elf }
struct Overlay<'a> { unit: &'a Elf, interrupts: &'a Elf }
enum LoaderInput<'a> { Installed, Reference(Option<Overlay<'a>>) }

#[derive(Clone, Serialize)]
struct Measure { instructions: usize, stack: u32 }
#[derive(Clone, PartialEq, Eq)]
struct Seen { ended: Option<u32>, registers: Vec<u32>, effects: Vec<Effect>, memory: Vec<(u32, Vec<u8>)> }
struct Observed { name: String, measure: Measure, seen: Seen, checks: Vec<(&'static str, bool)> }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Self> { Self::on(images, role, mutation, images.loader.core) }
    fn on(images: &Images<'_>, role: Role, mutation: Option<Mutation>, core: u32) -> Result<Self> {
        let overlay = (role == Role::Owned).then_some(Overlay { unit: images.unit, interrupts: images.interrupts });
        Self::from_image(images.loader, images.parent, core, LoaderInput::Reference(overlay), mutation)
    }

    fn from_image(loader: &'static Loader, image: &[u8], core: u32, input: LoaderInput<'_>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(STUBS), 0x10000, 7)?;
        cpu.map_zeroed(u64::from(DEVICES.0), DEVICES.1, 3)?;
        cpu.map_zeroed(0xffff0000, 0x1000, 3)?;
        cpu.map_zeroed(u64::from(FAST.0), FAST.1, 3)?;
        let at = |address: u32, bytes: &[u8]| cpu.write_memory(u64::from(address), bytes);
        let put = |address: u32, words: &[u32]| at(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        at(loader.code.0, &with_identity(&image[loader.code.0 as usize..loader.code.1 as usize], core))?;
        at(0x100000, &image[0x100000..IMAGE as usize])?;
        if let LoaderInput::Reference(overlay) = input {
            for (address, word) in HOOK_WORDS { put(loader.service(address), &[word])?; }
            if let Some(Overlay { unit, interrupts }) = overlay {
                for (from, to) in loader.extents { put(*from, &vec![UNDEFINED; ((to - from) / 4) as usize])?; }
                for (address, bytes) in interrupts.sections.iter().chain(&unit.sections) { at(*address, &with_identity(bytes, core))?; }
            }
        }
        for (service, _) in SERVICES { put(loader.service(service), &[RETURN])?; }
        put(STUBS, &[RETURN; 4])?;
        if let Some(mutation) = mutation { put(mutation.address, &[mutation.word])?; }
        let state = Box::new(UnsafeCell::new(State { loader, entered: 0, lowest: u32::MAX, effects: Vec::new(), lamp: Vec::new(), shared: Vec::new(), steps: Vec::new(), executed: BTreeSet::new(),
            peer: Peer { after: Some(5_000), open: None }, primary: Primary { done: 0, ends: 3, quiet: false },
            limit: LIMIT, count: 0, per_read: 0, after_tick: None, switch_polls: 0, first_task: true, gives_back: None, ended: None, failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data: *mut c_void = (&raw mut *context).cast();
        unsafe { cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: memory, data, read: true, write: true, range: HookRange::All }])? };
        Ok(Self { cpu, state, _context: context, ram })
    }
    fn state(&mut self) -> &mut State { self.state.get_mut() }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> {
        Ok(self.cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?)
    }

    fn call(&mut self, entry: u32, arguments: [u32; 4], cpsr: u32) -> Result<Measure> {
        let state = self.state();
        (state.entered, state.lowest, state.ended, state.switch_polls, state.peer.open) = (0, u32::MAX, None, 0, None);
        (state.effects, state.lamp, state.shared, state.steps) = Default::default();
        (state.primary.done, state.primary.quiet) = (0, false);
        let (count, limit) = (state.count, state.limit);
        self.put(TIMER, &[count])?;
        set(&*self.cpu, arm::CPSR, cpsr)?;
        for (index, register) in arm::CORE.iter().enumerate().take(13) { set(&*self.cpu, *register, arguments.get(index).copied().unwrap_or(0x1111_1111 * index as u32))?; }
        set(&*self.cpu, arm::CORE[13], STACK)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        let exit = self.cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(limit) });
        if let Some(failure) = self.state().failure.take() { return Err(failure); }
        if let Err(error) = exit { return Err(format!("{error} at {:#x}", get(&*self.cpu, arm::PC)?)); }
        let state = self.state();
        let top = if state.lowest < STUBS { state.loader.stack().1 | ALIAS } else { STACK };
        Ok(Measure { instructions: state.entered, stack: top.saturating_sub(state.lowest) })
    }

    fn memory(&self, ranges: &[(u32, u32)]) -> Vec<(u32, Vec<u8>)> {
        ranges.iter().map(|(from, to)| (*from, unsafe { std::slice::from_raw_parts(self.ram.as_ptr().add(*from as usize), (to - from) as usize) }.to_vec())).collect()
    }
}

struct Suite<'a> { guest: Guest, images: &'a Images<'a>, role: Role, flipped: bool, rows: Vec<Observed> }
const LIMIT: usize = 3_000_000;
const SVC: u32 = 0x13;

impl Suite<'_> {
    fn symbol(&self, name: &str) -> Result<u32> { self.images.unit.symbols.get(name).copied().ok_or(format!("the unit has no {name}")) }

    fn start(&mut self) -> Result<()> {
        // Without the entry's clears every store of 0 behind them shows.
        for (name, cleared, residue, count, after, lens, cpsr) in [("RAM full of a5", true, 0xa5a5_a5a5u32, 1_874, 5_000, 1, SVC), ("RAM full of ones, core 1 at once", true, 0xffff_ffff, 0xffff_fc00, 0, 0, SVC),
            ("RAM of zeros, core 1 late", true, 0, 1_875_000_123, 60_000, 1, 0x93), ("RAM not cleared", false, 0xa5a5_a5a5, 7, 5_000, 1, SVC)] {
            let loader = self.images.loader;
            for (from, to) in [(loader.data, loader.data + 0x16000), SHARED] { self.guest.put(from, &vec![residue; ((to - from) / 4) as usize])?; }
            self.guest.put(loader.vectors + SLOTS, &[0; 7])?;
            self.guest.put(FAST.0, &vec![residue; FAST.1 / 4])?;
            // Record 1 clears word 3 before it lets core 1 go.
            self.guest.put(RELEASE, &[0])?;
            self.guest.put(LENS_POWER, &[lens])?;
            for register in (0xfffb3000..0xfffb5000).step_by(4) { self.guest.put(register, &[register.wrapping_mul(0x9e37_79b1)])?; }
            (self.guest.state().count, self.guest.state().peer.after) = (count, Some(after));
            if self.role == Role::Owned { self.guest.put(LAMP_LEVEL, &[9, 1])?; }
            let entry = match (cleared, self.role) { (true, _) => loader.service(ENTRY), (false, Role::Stock) => loader.service(0x409ac), (false, Role::Owned) => self.symbol("xm1_loader_start")? };
            let measure = self.guest.call(entry, [PHASE; 4], cpsr)?;
            let status = get(&*self.guest.cpu, arm::CPSR)? & 0xff;
            let fast = words(&*self.guest.cpu, FAST.0, FAST.1 / 4)?;
            set(&*self.guest.cpu, arm::CPSR, SYS | 0xc0)?;
            let system_stack = get(&*self.guest.cpu, arm::CORE[13])?;
            let slots = words(&*self.guest.cpu, loader.vectors + SLOTS, 7)?;
            let lamp = words(&*self.guest.cpu, LAMP_LEVEL, 2)?;
            let page = words(&*self.guest.cpu, PAGE, 5)?;
            let expected = if self.role == Role::Stock { [0x40100, 0x401b4, 0x40128, 0x40148, 0x40168, 0x40204, 0x40184].map(|entry| loader.service(entry)).to_vec() } else {
                ["xm1_vector_undefined", "xm1_vector_svc", "xm1_loader_prefetch", "xm1_loader_data", "xm1_vector_reserved", "xm1_vector_irq", "xm1_vector_fiq"].map(|name| self.symbol(name)).into_iter().collect::<Result<_>>()?
            };
            let mut checks = if cleared { vec![("vector slots", slots == expected)] } else { Vec::new() };
            if self.role == Role::Owned {
                let state = self.guest.state();
                let first = if cleared { 1 } else { 2 };
                checks.push(("the interrupt stack is painted and nothing beside it", fast.iter().zip((FAST.0..).step_by(4)).all(|(word, at)| *word == if (INTERRUPT_STACK.0..INTERRUPT_STACK.1).contains(&at) { PAINT } else { residue })));
                checks.push(("SYS mode's stack faults", system_stack == 0xc000_0002));
                if loader.core == 1 {
                    let steps = [1, 0x10, 2, 3, 0x11, 6, 7, 8, 9, 10, 11, 12];
                    checks.push(("steps", state.steps == steps[first - 1..]));
                    checks.push(("the lamp is left alone", state.lamp.is_empty() && lamp == [9, 1]));
                    checks.push(("no device before the release", state.primary.quiet));
                } else {
                    let timer = state.effects.iter().position(|effect| matches!(effect, Effect::Device { address, .. } if *address & !0xf == TIMER));
                    let dark = |store: &(usize, u32)| store.1 == 0x40004 && timer.is_some_and(|timer| store.0 <= timer);
                    checks.push(("lamp lit first, dark before the tick timer", match state.lamp.as_slice() { [lit, last] => cleared && *lit == (0, 0x40000) && dark(last), [last] => !cleared && dark(last), _ => false }));
                    checks.push(("the witness's lamp words", lamp == [0, 2]));
                    checks.push(("steps", state.steps == (first as u32..=12).collect::<Vec<_>>()));
                    let at = |word: (u32, u32)| state.shared.iter().position(|store| *store == word);
                    checks.push(("core 1 released once the meeting is open", at((RELEASE, 1)) > at((MEETING + 4, 0x87654321))));
                    checks.push(("start page", (!cleared || page[2] == lens) && page[3] == count && page[4] == count));
                }
            }
            // Not compared: core 0's vector slots, the code, the stack in use, the start page and the witness's pages.
            let mut holes = [(SLOTS, 0x40), loader.code, (loader.stack().1 - STACK_USED, loader.stack().1), (PAGE, PAGE + 0x40), (0xb20000, 0xb25000), (RAM_BYTES as u32, 0)];
            holes.sort_unstable();
            let compared: Vec<_> = std::iter::once(0).chain(holes.iter().map(|hole| hole.1)).zip(holes.iter().map(|hole| hole.0)).collect();
            let memory = self.guest.memory(&compared);
            let state = self.guest.state();
            let seen = Seen { ended: state.ended, registers: vec![status], effects: state.effects.clone(), memory };
            self.rows.push(Observed { name: format!("start, {name}"), measure, seen, checks });
        }
        Ok(())
    }

    fn row(&mut self, name: impl Into<String>, entry: u32, arguments: [u32; 4], cpsr: u32, results: &[usize], ranges: &[(u32, u32)]) -> Result<()> {
        let measure = self.guest.call(entry, arguments, cpsr)?;
        let name = if self.flipped { format!("{}, on the other core", name.into()) } else { name.into() };
        let mut registers = results.iter().map(|index| get(&*self.guest.cpu, arm::CORE[*index])).collect::<Result<Vec<_>>>()?;
        registers.push(get(&*self.guest.cpu, arm::CPSR)? & 0xff);
        let memory = self.guest.memory(ranges);
        let state = self.guest.state();
        let seen = Seen { ended: state.ended, registers, effects: state.effects.clone(), memory };
        self.rows.push(Observed { name, measure, seen, checks: Vec::new() });
        Ok(())
    }

    fn entries(&mut self) -> Result<()> {
        let loader = self.images.loader;
        let record = (loader.data + 0x1610, loader.data + 0x1680);
        for cpsr in [0x13, 0x53, 0x93, 0xd3] {
            self.row(format!("mask I, status {cpsr:#x}"), loader.service(0x42574), [0; 4], cpsr, &[0], &[])?;
            for saved in [0, 0x80, 0xffff_ffff] { self.row(format!("restore I from {saved:#x}, status {cpsr:#x}"), loader.service(0x4257c), [saved, 0, 0, 0], cpsr, &[], &[])?; }
        }
        self.row("identity", loader.service(0x427b8), [0; 4], SVC, &[0], &[])?;
        self.row("empty handler", loader.service(0x42840), [7, 0, 0, 0], SVC, &[], &[])?;
        for bytes in [0x80c, 0x20, 0x24, 0x15174, 4, 0] {
            self.guest.put(0x200000, &vec![0x5a5a_5a5a; 0x6000])?;
            self.row(format!("clear {bytes:#x} B"), loader.service(0x434f0), [0x200010, bytes, 0, 0], SVC, &[], &[(0x200000, 0x218000)])?;
        }
        self.guest.put(loader.data + 0x104, &[TICK])?;
        self.guest.put(0xc0800, &[0xffff_ffff])?;
        // A loader's tick runs on its own core only.
        for _ in 0..if self.flipped { 0 } else { 2 } { self.row("tick", loader.service(0x40b24), [32, 0, 0, 0], 0x93, &[0], &[(0xc0800, 0xc0804)])?; }
        if loader.core == 1 {
            const TASK: u32 = 0x200000;
            for (priority, flags) in [(9, 0xff), (0x10f, 0xf9), (0, 6)] {
                self.guest.put(TASK, &[0x5a5a_5a5a; 32])?;
                self.guest.put(TASK + 8, &[TASK + 0x40, 0x5a00_5a5a | flags << 16])?;
                self.guest.put(TASK + 0x4c, &[priority])?;
                self.row(format!("reset a task of priority {priority:#x}, flags {flags:#x}"), 0xd3d8c, [TASK, 0, 0, 0], SVC, &[], &[(TASK, TASK + 0x80)])?;
            }
        }
        self.guest.put(FRAME, &(0..16).map(|word| 0xf00d_0000 + word).collect::<Vec<_>>())?;
        for (name, hook, gate) in [("no hook", 0, 0), ("hook", EXCEPTION, 0), ("hook, resumed", EXCEPTION, 1)] {
            self.guest.put(record.0, &[0; 28])?;
            self.guest.put(loader.data + 0x162c, &[gate, 0, hook])?;
            for kind in 1..=5 {
                let saved: Vec<usize> = if gate == 1 { (0..15).collect() } else { Vec::new() };
                self.row(format!("fault {kind}, {name}"), loader.service(FAULT), [kind, FRAME, 0, 0], 0xd3, &saved, &[record])?;
            }
        }
        Ok(())
    }

    /// The abort entries, stopped where they reach the fault dispatcher.
    fn aborts(&mut self) -> Result<()> {
        for (name, stock, owned) in [("prefetch", 0x40128, "xm1_loader_prefetch"), ("data", 0x40148, "xm1_loader_data")] {
            let loader = self.images.loader;
            let entry = if self.role == Role::Stock { loader.service(stock) } else { self.symbol(owned)? };
            self.guest.put(loader.data + 0x162c, &[1, 0, 0])?;
            self.row(format!("{name} abort"), entry, [1, 2, 3, 4], 0xd3, &(0..15).collect::<Vec<_>>(), &[(loader.data + 0x1638, loader.data + 0x167c)])?;
        }
        Ok(())
    }
}

/// Core 0 stops before each of its three steps.
fn waits(images: &Images<'_>, mutation: Option<Mutation>, executed: &mut BTreeSet<u32>) -> Result<Vec<(&'static str, bool)>> {
    let mut checks = Vec::new();
    for (name, ends, step) in [("core 1 waits for its release", 0, 0x10), ("core 1 waits for the meeting to open", 1, 0x11), ("core 1 waits to go on", 2, 7)] {
        let mut guest = Guest::open(images, Role::Owned, mutation)?;
        guest.put(RELEASE, &[0])?;
        guest.put(MEETING, &[1; 4])?;
        (guest.state().primary.ends, guest.state().limit) = (ends, 250_000);
        guest.call(images.loader.service(ENTRY), [PHASE; 4], SVC)?;
        let state = guest.state();
        executed.append(&mut state.executed);
        checks.push((name, state.ended.is_none() && state.steps.last() == Some(&step) && state.lamp.is_empty() && (ends > 0 || state.effects.is_empty())));
    }
    Ok(checks)
}

fn missing(images: &Images<'_>, mutation: Option<Mutation>, executed: &mut BTreeSet<u32>) -> Result<Vec<(&'static str, bool)>> {
    if images.loader.core == 1 { return waits(images, mutation, executed); }
    primary_missing(|| Guest::open(images, Role::Owned, mutation), executed)
}

/// The owned start alone: core 1 never comes, or phase 1 leaves no first task. Core 0 waits on a running timer.
fn primary_missing(open: impl Fn() -> Result<Guest>, executed: &mut BTreeSet<u32>) -> Result<Vec<(&'static str, bool)>> {
    let mut checks = Vec::new();
    for (name, holds, half_bit) in [("core 1 missing: code 6 after 10 s", false, 10), ("core 1 missing: a still fault frame loses the lamp after 2 s", true, 10),
        ("core 1 missing: a still fault frame with half-bits of 1 s", true, 100), ("core 1 missing: the longest half-bit, the lamp given back after 30 s", true, 0xffff_ffff)] {
        let mut guest = open()?;
        guest.put(HALF_BIT, &[half_bit])?;
        guest.put(PAGE, &[0xa5a5_a5a5; 5])?;
        guest.put(RELEASE, &[0])?;
        guest.put(MEETING, &[1; 4])?;
        guest.put(OWNER, &[if holds { HELD_BY_CORE1 } else { 0 }])?;
        guest.put(PEER_STEP, &[7])?;
        (guest.state().peer.after, guest.state().per_read, guest.state().count) = (None, 750, 0xffff_0000);
        guest.state().gives_back = (half_bit == 0xffff_ffff).then_some(30 * 187_500);
        guest.call(ENTRY, [PHASE; 4], SVC)?;
        let page = words(&*guest.cpu, PAGE, 5)?;
        let (released, owner) = (words(&*guest.cpu, MEETING, 1)?[0], words(&*guest.cpu, OWNER, 1)?[0]);
        let lamp = words(&*guest.cpu, LAMP_LEVEL, 2)?;
        let state = guest.state();
        let waited = state.count.wrapping_sub(page[3]);
        let expected = match (holds, half_bit) { (false, _) => 1_875_000, (_, 10) => 2_250_000, (_, 100) => 2_625_000, _ => 5_625_000 };
        executed.append(&mut state.executed);
        checks.push((name, state.ended == Some(MEETING_MISSED) && lamp == [1, 1] && page[0] == 0x80 && page[4] == 0 && released == 0 && owner == if holds && half_bit != 0xffff_ffff { HELD_BY_CORE1 } else { HELD_BY_CORE0 } && (expected - 5_000..expected + 5_000).contains(&waited)));
    }
    for (name, holds) in [("no first task: code 8", false), ("no first task: handoff after a stalled frame's 200 tick periods", true)] {
        let mut guest = open()?;
        guest.put(HALF_BIT, &[10])?;
        guest.put(RELEASE, &[0])?;
        guest.put(OWNER, &[if holds { HELD_BY_CORE1 } else { 0 }])?;
        (guest.state().first_task, guest.state().per_read) = (false, 750);
        guest.call(ENTRY, [PHASE; 4], SVC)?;
        let (step, owner) = (words(&*guest.cpu, PAGE, 1)?[0], words(&*guest.cpu, OWNER, 1)?[0]);
        let state = guest.state();
        let phases: Vec<_> = state.effects.iter().filter_map(|effect| match effect { Effect::Call { entry: PHASE, arguments } => Some(arguments[0]), _ => None }).collect();
        let expected = if holds { 200 * TICK_RELOAD } else { 0 };
        let timed = state.after_tick.as_ref().is_some_and(|TimerCounts(elapsed)|
            (expected..=expected + 2 * state.per_read).contains(elapsed));
        executed.append(&mut state.executed);
        checks.push((name, state.ended == Some(FIRST_TASK_MISSING) && step == 0x81 && phases == [0, 1] && timed && owner == if holds { HELD_BY_CORE1 } else { HELD_BY_CORE0 }));
    }
    Ok(checks)
}

fn suite<'a>(images: &'a Images<'a>, role: Role, mutation: Option<Mutation>) -> Result<Suite<'a>> {
    let mut suite = Suite { guest: Guest::open(images, role, mutation)?, images, role, flipped: false, rows: Vec::new() };
    suite.start()?;
    suite.entries()?;
    suite.aborts()?;
    // Both cores enter the masks, the identity and the fault dispatcher of either loader.
    let own = std::mem::replace(&mut suite.guest, Guest::on(images, role, mutation, 1 - images.loader.core)?);
    suite.flipped = true;
    suite.entries()?;
    suite.guest = own;
    Ok(suite)
}

#[derive(Serialize)]
struct Row { name: String, stock: Measure, owned: Measure, equal: bool, failed: Vec<&'static str>, first_effects: Option<(Option<Effect>, Option<Effect>)>, first_memory: Option<u32> }

fn compare(stock: &[Observed], owned: &[Observed]) -> Vec<Row> {
    stock.iter().zip(owned).map(|(before, after)| {
        let (stock, owned) = (&before.seen, &after.seen);
        let failed: Vec<_> = [("end", stock.ended == owned.ended && stock.ended.is_some()), ("registers", stock.registers == owned.registers), ("effects", stock.effects == owned.effects), ("memory", stock.memory == owned.memory)]
            .iter().chain(&before.checks).chain(&after.checks).filter(|(_, holds)| !holds).map(|(name, _)| *name).collect();
        let first_effects = (0..stock.effects.len().max(owned.effects.len())).map(|index| (stock.effects.get(index).cloned(), owned.effects.get(index).cloned())).find(|(stock, owned)| stock != owned);
        let first_memory = stock.memory.iter().zip(&owned.memory).find_map(|((from, stock), (_, owned))| stock.iter().zip(owned).position(|(stock, owned)| stock != owned).map(|at| from + at as u32));
        Row { name: before.name.clone(), stock: before.measure.clone(), owned: after.measure.clone(), equal: failed.is_empty(), failed, first_effects, first_memory }
    }).collect()
}

/// Every fault of the unit's executed words that no row notices, and the words no row executes.
fn faults(images: &Images<'_>, stock: &[Observed], owned: &Suite<'_>, waited: &BTreeSet<u32>) -> (usize, Vec<(Fault, Mutation)>, Vec<u32>) {
    let executed: BTreeSet<u32> = unsafe { &(*owned.guest.state.get()).executed }.union(waited).copied().collect();
    let all: Vec<(u32, u32)> = images.unit.sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let (ran, idle): (Vec<_>, Vec<_>) = all.into_iter().filter_map(|(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).partition(|(_, mutation)| executed.contains(&mutation.address));
    let survives = |mutation| suite(images, Role::Owned, Some(mutation)).is_ok_and(|mutant| compare(stock, &mutant.rows).iter().all(|row| row.equal))
        && missing(images, Some(mutation), &mut BTreeSet::new()).is_ok_and(|checks| checks.iter().all(|(_, holds)| *holds));
    let share = ran.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    let missed = std::thread::scope(|scope| {
        let threads: Vec<_> = ran.chunks(share).map(|faults| scope.spawn(|| faults.iter().copied().filter(|(_, mutation)| survives(*mutation)).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    (ran.len(), missed, idle.into_iter().map(|(_, mutation)| mutation.address).collect())
}

#[derive(Serialize)]
struct Report { parent: String, unit: String, interrupts: String, rows: Vec<Row>, other_core_missing: Vec<(&'static str, bool)>, faults: usize, missed: Vec<(Fault, Mutation)>, not_run: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("loader-start-oracle: {error}"); ExitCode::from(2) }
    }
}

#[derive(Serialize)]
struct InstalledHandoffs { ffboot: String, checks: Vec<(&'static str, bool)>, passed: bool }

fn installed_handoffs(boot: &Path, output: &Path) -> Result<bool> {
    let image = read(boot)?;
    if image.len() < IMAGE as usize { return Err("the staged image is too short".into()); }
    let checks = primary_missing(|| Guest::from_image(&LOADERS[0], &image, 0, LoaderInput::Installed, None),
        &mut BTreeSet::new())?;
    let passed = checks.iter().all(|(_, holds)| *holds);
    let report = InstalledHandoffs { ffboot: sha256(&image), checks, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if let [mode, boot, output] = arguments.as_slice() && mode.as_os_str() == "installed-handoffs" {
        return installed_handoffs(boot, output);
    }
    let [which, parent, unit, interrupts, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let loader = match which.to_str() { Some("a") => &LOADERS[0], Some("b") => &LOADERS[1], _ => return Err(USAGE.into()) };
    let (parent, unit_bytes, interrupt_bytes) = (read(parent)?, read(unit)?, read(interrupts)?);
    if parent.len() < IMAGE as usize { return Err("the parent is too short".into()); }
    let (unit, interrupts) = (Elf::parse(&unit_bytes)?, Elf::parse(&interrupt_bytes)?);
    if let Some((at, _)) = unit.sections.iter().find(|(from, bytes)| !loader.extents.iter().any(|(start, end)| start <= from && from + bytes.len() as u32 <= *end)) { return Err(format!("the unit leaves its extents at {at:#x}")); }
    let images = Images { loader, parent: &parent, unit: &unit, interrupts: &interrupts };
    let stock = suite(&images, Role::Stock, None).map_err(|error| format!("stock: {error}"))?;
    let owned = suite(&images, Role::Owned, None).map_err(|error| format!("owned: {error}"))?;
    let rows = compare(&stock.rows, &owned.rows);
    let mut waited = BTreeSet::new();
    let other_core_missing = missing(&images, None, &mut waited)?;
    let passed = rows.iter().all(|row| row.equal) && other_core_missing.iter().all(|(_, holds)| *holds);
    let (faults, missed, not_run) = if passed { faults(&images, &stock.rows, &owned, &waited) } else { Default::default() };
    let report = Report { parent: sha256(&parent), unit: sha256(&unit_bytes), interrupts: sha256(&interrupt_bytes), rows, other_core_missing, faults, missed, not_run, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
