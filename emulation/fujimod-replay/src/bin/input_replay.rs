//! Runs stock's key and dial driver and, given a link, the owned one over written cases and a `scanout-pair` recording:
//! every register read, posted code, service call and critical section must be stock's, in order.
//! `faults` breaks one word at a time of the link, or of stock where there is no link.
use fujimod_emulator_cpu::{Cpu, Exit, Hook, HookRange, Mmio, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, state_differences, words}};
use serde::{Deserialize, Serialize};
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, HashMap, VecDeque}, ffi::c_void, path::{Path, PathBuf}, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "input-replay IMAGE4 LINK_ELF|- CONFIGURATION_WINDOWS RECORDING_DIR|- OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const UNIT: [(u32, u32); 5] = [(0x6a03f0, 0x6a1b40), (0x6a1c50, 0x6a299c), (0x6a2d00, 0x6a3698), (0x6a3b4c, 0x6a3f1c), (0x6a406c, 0x6a4310)];
const RETURN: u32 = 0xe12fff1e;
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const PORTS: u32 = 0xfff89000;
const PORT_INPUT: u32 = 0x14;
/// The tick timer's page. Only the owned driver's telemetry reads it.
const TIMER: u32 = 0xfff91000;
const TIMER_RELOAD: u32 = 30_000;
/// The owned driver's telemetry, in the start's private copy of the early codes.
const TELEMETRY: (u32, usize) = (0x91690c, 412);
const ANALOG: u32 = 0xfff8a000;
const ANALOG_RESULTS: u32 = 0xfff8a030;
/// Stock's reader of an analog result, which tasks outside the driver call too.
const ANALOG_READER: std::ops::Range<u32> = 0x6495b8..0x649624;
/// The clock unit, whose calls a recording may hold too.
const CLOCK_UNIT: std::ops::Range<u32> = 0x649624..0x64a614;
/// The ports as the first boot record sampled them.
const PORT_MIRROR: u32 = 0xa0000;
const CONFIGURATION_POINTER: u32 = 0x96ca50;
const CONFIGURATION: u32 = 0x1acd800;
const CONFIGURATION_BYTES: usize = 0x10000;
/// What was posted before Task 1 took posts: 76-byte entries, and their count.
const EARLY_POSTS: (u32, u32) = (0x913520, 0x914820);
const LENS_STATE: u32 = 0x96aff4;
const HANDLERS: u32 = 0x82810c;
const END: u32 = 0x60000000;
/// Stands for the diagnostic that the held DISP/BACK, UP and half press call.
const DIAGNOSTIC: u32 = 0x60000100;
const OUTPUT: u32 = 0x60001000;
const STACK: u32 = 0x60020000;
const INTERRUPT_STACK: u32 = 0x60028000;

/// The power word, the key table, the scan's timer flag and power countdown, the interrupt handles, the start's callback
/// and the supply sample: what stock outside the unit reads or writes.
const STATE: [(u32, usize); 7] = [(0x8280b8, 4), (KEY_TABLE, 0x3f0), (0x89f7c8, 4), (0x89f7d4, 4), (0x93c4f0, 0x28), (0x95b074, 4), (0x96cfec, 4)];
const KEY_TABLE: u32 = 0x828120;
const HALF_SETTLED: u32 = KEY_TABLE + 5 * 28 + 0x15;

const EARLY_START: u32 = 0x6a1e5c;
const START: u32 = 0x6a282c;
const STOP: u32 = 0x6a0210;
const SCAN: u32 = 0x6a33f0;
const DIAL_SCAN: u32 = 0x6a3b4c;
const DELIVER: u32 = 0x6a1c50;
const REPEAT: u32 = 0x6a0d40;
const PROFILE: u32 = 0x6a1ad0;
const SET_SETTLED: u32 = 0x6a0cc4;
const IS_SETTLED: u32 = 0x6a0d00;
const SUPPLY: u32 = 0x6a0bb0;
const RELEASE_ALL: u32 = 0x6a27a8;
const COMBINATION: u32 = 0x6a2d00;
const SHUTTER_HANDLER: u32 = 0x6a2e00;
const RESULTS: [u32; 8] = [EARLY_START, START, STOP, DELIVER, REPEAT, PROFILE, IS_SETTLED, RELEASE_ALL];

const POST: u32 = 0x6a1b40;
const POWER: u32 = 0x6a5920;
/// Where the early start's helper and the scan take the power register's value from r0.
const POWER_RESULTS: [u32; 2] = [0x6a0118, 0x6a3138];
const ATTACH: u32 = 0x64e918;
const DETACH: u32 = 0x64eb20;
const ENTER: u32 = 0x7235d8;
const LEAVE: u32 = 0x7236b0;
/// Stock's answer to an attach of an attached pad and to a detach of an unknown handle.
const REFUSED: u32 = -20i32 as u32;
/// Retained services and how many arguments of each are compared.
const SERVICES: [(u32, usize); 17] = [(POST, 2), (POWER, 1), (ATTACH, 1), (DETACH, 1), (ENTER, 0), (LEAVE, 1), (0x64982c, 3), (0x71f68c, 0), (0x6fae5c, 0),
    (0x7257e0, 1), (0x73ac0c, 0), (0x6a5ff0, 1), (0x6b795c, 3), (0x6b79b8, 1), (0x6c5b54, 3), (0x723efc, 0), (0x723f7c, 0)];
const DEVICE_START: u32 = 0x6a454c;

const HALF_PAD: u32 = 31;
const FULL_PAD: u32 = 33;
const POWER_PAD: u32 = 80;
const HALF_CODE: u32 = 0x07;
const HALF_RELEASE_CODE: u32 = 0x87;

#[derive(Clone, Copy, Debug, Serialize)]
struct Pads { ports: [u32; 16], analog: [u16; 12], power: u32 }
impl Pads {
    /// Nothing held, no lens, no card, the dial on AUTO.
    fn idle() -> Self {
        let mut ports = [0; 16];
        ports[0] = 0xc3c;
        ports[2] = 0x200;
        ports[3] = 0x300;
        ports[12] = 0x80;
        Self { ports, analog: [1023, 1023, 1023, 320, 300, 700, 1023, 1023, 1023, 1023, 1023, 1023], power: 0 }
    }
    fn set(&mut self, (port, pin): (usize, u32), high: bool) { self.ports[port] = self.ports[port] & !(1 << pin) | u32::from(high) << pin; }
    fn high(&self, (port, pin): (usize, u32)) -> bool { self.ports[port] >> pin & 1 != 0 }
}
const HALF: (usize, u32) = (0, 2);
const FULL: (usize, u32) = (0, 3);
const LENS: (usize, u32) = (0, 4);
const POWER_LINE: (usize, u32) = (0, 5);
const LENS_READY: (usize, u32) = (0, 7);
const SUB_DIAL: (usize, u32) = (0, 10);
const FN: (usize, u32) = (0, 11);
const PLAY: (usize, u32) = (2, 9);
const FLASH_LEVER: (usize, u32) = (3, 2);
const CARD: (usize, u32) = (12, 7);
const FLASH_CONTACT: (usize, u32) = (11, 2);
const MODE: usize = 3;
const MAIN_DIAL: usize = 4;
const REMOTE: usize = 2;
const BATTERY: usize = 5;
const ARROWS: usize = 8;
const KEYS: usize = 9;

#[derive(Clone, Copy, Debug, Serialize)]
enum Action {
    Call { entry: u32, arguments: [u32; 3] },
    /// Runs the handler attached to this pad, if one is.
    Interrupt(u32),
    /// Runs the handler of this slot of stock's handler table.
    Slot(u32),
    Poke { address: u32, value: u32 },
    /// Hands what the early start posted to the start.
    KeepPosts,
}
#[derive(Clone, Copy, Debug, Serialize)]
struct Step { pads: Pads, action: Action }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
enum Effect { Read { address: u32, value: u32 }, Service { entry: u32, arguments: [u32; 3] }, Diagnostic(u32) }

enum Registers { Pads, Recorded { rows: VecDeque<Row>, power: VecDeque<u32> } }
struct State {
    pads: Pads,
    registers: Registers,
    effects: Vec<Effect>,
    /// Handle and handler by pad.
    attached: BTreeMap<u32, (u32, u32)>,
    handles: u32,
    depth: usize,
    /// The tick timer's counter, new for each step.
    clock: u32,
    /// The count of the unit's instructions at which the next one waits for an interrupt.
    interrupt_at: Option<usize>,
    foreign_reads: usize,
    instructions: usize,
    lowest: u32,
    executed: BTreeSet<u32>,
    failure: Option<String>,
}
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State>, base: u32 }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _contexts: Vec<Box<Context>>, _ram: Backing, early: Vec<(u32, u32)> }

#[derive(Clone, PartialEq, Eq, Hash)]
struct Seen { ran: bool, result: u32, output: u32, effects: Vec<Effect>, state: Vec<u32>, half: bool, telemetry: Vec<u32> }
impl Seen {
    fn posts(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.effects.iter().filter_map(|effect| match effect { Effect::Service { entry: POST, arguments } => Some((arguments[0], arguments[1])), _ => None })
    }
}


impl State {
    fn fail(&mut self, cpu: &dyn Cpu, error: String) {
        self.failure.get_or_insert(error);
        let _ = cpu.stop();
    }
    fn load(&mut self, address: u32) -> Result<u32> {
        if address == TIMER { return Ok(self.clock); }
        let value = match &mut self.registers {
            Registers::Pads => {
                let offset = address.wrapping_sub(PORTS);
                if offset < 0x400 && offset & 0x3f == PORT_INPUT { self.pads.ports[(offset >> 6) as usize] }
                else if let Some(value) = address.checked_sub(ANALOG_RESULTS).and_then(|offset| self.pads.analog.get((offset / 4) as usize)) { u32::from(*value) }
                else { return Err(format!("reads {address:#x}")); }
            }
            Registers::Recorded { rows, .. } => loop {
                match rows.pop_front() {
                    Some(row) if row.address == address => break row.value,
                    Some(row) if ANALOG_READER.contains(&row.pc) => self.foreign_reads += 1,
                    other => return Err(format!("reads {address:#x} where the recording has {other:x?}")),
                }
            },
        };
        self.effects.push(Effect::Read { address, value });
        Ok(value)
    }
    fn service(&mut self, cpu: &dyn Cpu, entry: u32, count: usize) -> Result<()> {
        let mut arguments = [0; 3];
        for (index, value) in arguments.iter_mut().enumerate().take(count) { *value = get(cpu, arm::CORE[index])?; }
        self.effects.push(Effect::Service { entry, arguments });
        let answer = match entry {
            ENTER => { self.depth += 1; 0x52 + self.depth as u32 }
            LEAVE => {
                if self.depth == 0 || arguments[0] != 0x52 + self.depth as u32 { return Err("leaves a critical section it did not enter last".into()); }
                self.depth -= 1;
                0
            }
            POWER => match &mut self.registers {
                Registers::Pads => self.pads.power,
                Registers::Recorded { power, .. } => power.pop_front().ok_or("reads the power register where the recording does not")?,
            },
            ATTACH => {
                let (handler, output) = (get(cpu, arm::CORE[1])?, get(cpu, arm::CORE[2])?);
                if self.attached.contains_key(&arguments[0]) { REFUSED } else {
                    self.handles += 1;
                    self.attached.insert(arguments[0], (self.handles, handler));
                    put(cpu, output, &[self.handles])?;
                    0
                }
            }
            DETACH => {
                let before = self.attached.len();
                self.attached.retain(|_, (handle, _)| *handle != arguments[0]);
                if self.attached.len() == before { REFUSED } else { 0 }
            }
            _ => 0,
        };
        set(cpu, arm::CORE[0], answer)
    }
}

unsafe fn load(offset: u64, _: u32, data: *mut c_void) -> u64 {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    state.load(context.base + offset as u32).map_or_else(|error| { state.fail(cpu, error); 0 }, u64::from)
}
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    state.fail(cpu, format!("stores {value:#x} to {:#x}", context.base + offset as u32));
}
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let pc = address as u32;
    let done = match pc {
        END => cpu.stop(),
        DIAGNOSTIC => get(cpu, arm::CORE[0]).map(|argument| state.effects.push(Effect::Diagnostic(argument))),
        DEVICE_START => Ok(()),
        _ => match SERVICES.iter().find(|(entry, _)| *entry == pc) {
            Some((entry, count)) => state.service(cpu, *entry, *count),
            None => Err(format!("no service at {pc:#x}")),
        },
    };
    if let Err(error) = done { state.fail(cpu, error); }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if state.interrupt_at == Some(state.instructions) {
        if let Err(error) = cpu.stop() { state.fail(cpu, error); }
        return;
    }
    state.instructions += 1;
    state.executed.insert(address as u32);
    match get(cpu, arm::CORE[13]) { Ok(stack) => state.lowest = state.lowest.min(stack), Err(error) => state.fail(cpu, error) }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
#[derive(Clone, Copy)]
struct Images<'a> { stock: &'a [u8], link: Option<&'a [(u32, Vec<u8>)]>, configuration: &'a [u8] }

impl Guest {
    fn open(images: &Images<'_>, mutation: Option<Mutation>, traced: bool) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        let state = Box::new(UnsafeCell::new(State { pads: Pads::idle(), registers: Registers::Pads, effects: Vec::new(), attached: BTreeMap::new(), handles: 0, depth: 0, clock: 0, interrupt_at: None, foreign_reads: 0,
            instructions: 0, lowest: STACK, executed: BTreeSet::new(), failure: None }));
        let mut contexts: Vec<Box<Context>> = [0, PORTS, ANALOG, TIMER].into_iter().map(|base| Box::new(Context { cpu: &raw const *cpu, state: &raw const *state, base })).collect();
        for context in &mut contexts {
            let data = (&raw mut **context).cast();
            unsafe {
                if context.base != 0 { cpu.map_mmio(u64::from(context.base), 0x1000, Mmio { read: load, write: store, data })?; continue; }
                for entry in SERVICES.map(|(entry, _)| entry).into_iter().chain([END, DIAGNOSTIC, DEVICE_START]) {
                    let at = u64::from(entry);
                    cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: at, end: at } })?;
                }
                for (start, end) in UNIT.into_iter().filter(|_| traced) {
                    cpu.install_hook(Hook::Instruction { callback: trace, data, range: HookRange::Inclusive { begin: u64::from(start), end: u64::from(end - 1) } })?;
                }
            }
        }
        let guest = Self { cpu, state, _contexts: contexts, _ram: ram, early: Vec::new() };
        guest.load(images)?;
        if let Some(Mutation { address, word }) = mutation { put(&*guest.cpu, address, &[word])?; }
        Ok(guest)
    }

    fn load(&self, images: &Images<'_>) -> Result<()> {
        let cpu = &*self.cpu;
        cpu.write_memory(u64::from(IMAGE4), images.stock)?;
        if let Some(sections) = images.link {
            for (start, end) in UNIT { put(cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        for entry in SERVICES.map(|(entry, _)| entry).into_iter().chain([END, DIAGNOSTIC, DEVICE_START]) { put(cpu, entry, &[RETURN])?; }
        Ok(())
    }

    /// Stock's data and cleared BSS, as the loader leaves them, and the configuration.
    fn reset(&mut self, images: &Images<'_>) -> Result<()> {
        let (cpu, data) = (&*self.cpu, images.stock);
        let bss = IMAGE4 + data.len() as u32;
        cpu.write_memory(u64::from(CONFIGURATION), images.configuration)?;
        cpu.write_memory(u64::from(DATA), &data[(DATA - IMAGE4) as usize..])?;
        cpu.write_memory(u64::from(bss), &vec![0; (BSS_END - bss) as usize])?;
        put(cpu, CONFIGURATION_POINTER, &[CONFIGURATION])?;
        let state = self.state.get_mut();
        state.attached.clear();
        (state.handles, state.depth, state.clock) = (0, 0, 0);
        self.early.clear();
        Ok(())
    }

    /// Runs the code at `entry` to its return, or to the instruction that waits for an interrupt.
    fn execute(&mut self, entry: u32) -> Result<Exit> {
        let exit = self.cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(400_000) });
        if let Some(failure) = self.state.get_mut().failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())
    }
    fn serve(&mut self, pad: u32) -> Result<bool> {
        let Some((_, handler)) = self.state.get_mut().attached.get(&pad).copied() else { return Ok(false) };
        set(&*self.cpu, arm::CPSR, 0x13)?;
        set(&*self.cpu, arm::CORE[13], INTERRUPT_STACK)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        self.execute(handler)?;
        if get(&*self.cpu, arm::PC)? != END { return Err("the interrupt does not return".into()); }
        Ok(true)
    }
    /// Serves the interrupts attached at each point, goes on, and serves the rest once the call has returned.
    /// The number of points the call reached.
    fn interrupt(&mut self, points: &[Point]) -> Result<usize> {
        let mut waiting = Vec::new();
        let mut reached = 0;
        for (index, point) in points.iter().enumerate() {
            reached += 1;
            self.serve_inside(point, points.get(index + 1), &mut waiting)?;
            if get(&*self.cpu, arm::PC)? == END { break; }
            if reached == points.len() { return Err("the interrupted call does not return".into()); }
        }
        self.state.get_mut().interrupt_at = None;
        let result = get(&*self.cpu, arm::CORE[0])?;
        for pad in waiting { self.serve(pad)?; }
        set(&*self.cpu, arm::CORE[0], result)?;
        Ok(reached)
    }
    fn serve_inside(&mut self, point: &Point, next: Option<&Point>, waiting: &mut Vec<u32>) -> Result<()> {
        let mut saved = [0; 16];
        for (index, value) in saved.iter_mut().enumerate() { *value = get(&*self.cpu, arm::CORE[index])?; }
        let flags = get(&*self.cpu, arm::CPSR)?;
        let state = self.state.get_mut();
        (state.pads, state.interrupt_at) = (point.pads, None);
        for pad in &point.order { if !self.serve(*pad)? && !waiting.contains(pad) { waiting.push(*pad); } }
        set(&*self.cpu, arm::CPSR, flags)?;
        for (index, value) in saved.into_iter().take(15).enumerate() { set(&*self.cpu, arm::CORE[index], value)?; }
        let state = self.state.get_mut();
        (state.instructions, state.interrupt_at) = (0, next.map(|next| next.after));
        self.execute(saved[15])?;
        Ok(())
    }

    fn run(&mut self, step: &Step, registers: Registers) -> Result<Seen> { self.run_interrupted(step, registers, &[]).map(|(seen, _)| seen) }
    /// Also how many of the points the call reached.
    fn run_interrupted(&mut self, step: &Step, registers: Registers, points: &[Point]) -> Result<(Seen, usize)> {
        let cpu = &*self.cpu;
        let state = self.state.get_mut();
        state.clock = (state.clock + 97) % TIMER_RELOAD;
        state.interrupt_at = points.first().map(|point| point.after);
        let mut reached = 0;
        (state.pads, state.registers) = (step.pads, registers);
        state.effects.clear();
        let (entry, arguments) = match step.action {
            Action::Call { entry, arguments } => (Some(entry), arguments),
            Action::Interrupt(pad) => (state.attached.get(&pad).map(|(_, handler)| *handler), [0; 3]),
            Action::Slot(slot) => {
                let handler = words(cpu, HANDLERS + 4 * slot, 4)?[0];
                (state.attached.values().map(|(_, attached)| *attached).find(|attached| *attached == handler), [0; 3])
            }
            Action::Poke { address, value } => { put(cpu, address, &[value])?; (None, [0; 3]) }
            Action::KeepPosts => {
                for (index, (code, argument)) in (0..).zip(&self.early) { put(cpu, EARLY_POSTS.0 + 76 * index, &[*code, *argument])?; }
                put(cpu, EARLY_POSTS.1, &[self.early.len() as u32])?;
                (None, [0; 3])
            }
        };
        put(cpu, OUTPUT, &[0x5a5a5a5a])?;
        if let Some(entry) = entry {
            put(cpu, PORT_MIRROR, &step.pads.ports)?;
            set(cpu, arm::CPSR, 0x13)?;
            for (index, value) in arguments.into_iter().enumerate() { set(cpu, arm::CORE[index], value)?; }
            set(cpu, arm::CORE[13], STACK)?;
            set(cpu, arm::CORE[14], END)?;
            let exit = self.execute(entry)?;
            let at = get(&*self.cpu, arm::PC)?;
            if at != END {
                if points.is_empty() { return Err(format!("stops at {at:#x}: {exit:?}")); }
                reached = self.interrupt(points)?;
            }
            let state = self.state.get_mut();
            if state.depth != 0 { return Err("returns inside a critical section".into()); }
            if let Registers::Recorded { rows, power } = &state.registers {
                if let Some(row) = rows.iter().find(|row| !ANALOG_READER.contains(&row.pc)) { return Err(format!("returns before the recorded {row:x?}")); }
                if !power.is_empty() { return Err("returns before the recorded power read".into()); }
            }
        }
        let cpu = &*self.cpu;
        self.state.get_mut().interrupt_at = None;
        let mut shared = Vec::new();
        for (address, bytes) in STATE { shared.extend(words(cpu, address, bytes)?); }
        let mut half = [0];
        cpu.read_memory(u64::from(HALF_SETTLED), &mut half)?;
        let returns = matches!(step.action, Action::Call { entry, .. } if RESULTS.contains(&entry));
        let seen = Seen { ran: entry.is_some(), result: if returns { get(cpu, arm::CORE[0])? } else { 0 }, output: words(cpu, OUTPUT, 4)?[0],
            effects: std::mem::take(&mut self.state.get_mut().effects), state: shared, half: half[0] != 0, telemetry: words(cpu, TELEMETRY.0, TELEMETRY.1)? };
        if matches!(step.action, Action::Call { entry: EARLY_START, .. }) { self.early = seen.posts().collect(); }
        Ok((seen, reached))
    }

    fn save(&mut self) -> Result<Saved> {
        let mut ram = vec![0; (BSS_END - DATA) as usize];
        self.cpu.read_memory(u64::from(DATA), &mut ram)?;
        let state = self.state.get_mut();
        Ok(Saved { ram, attached: state.attached.clone(), handles: state.handles, clock: state.clock })
    }
    fn restore(&mut self, saved: &Saved) -> Result<()> {
        self.cpu.write_memory(u64::from(DATA), &saved.ram)?;
        let state = self.state.get_mut();
        state.attached.clone_from(&saved.attached);
        (state.handles, state.clock) = (saved.handles, saved.clock);
        Ok(())
    }
}
struct Saved { ram: Vec<u8>, attached: BTreeMap<u32, (u32, u32)>, handles: u32, clock: u32 }
const DATA: u32 = 0x828000;
const BSS_END: u32 = 0xa71a00;

/// Pads that change, and their interrupts, once the unit has run `after` instructions since the point before.
#[derive(Clone)]
struct Point { after: usize, pads: Pads, order: Vec<u32> }

fn difference(stock: &Seen, owned: &Seen) -> Option<String> {
    if stock.ran != owned.ran { return Some("one role has no handler attached".into()); }
    if stock.result != owned.result { return Some(format!("result {:#x}, stock's {:#x}", owned.result, stock.result)); }
    if stock.output != owned.output { return Some(format!("output {:#x}, stock's {:#x}", owned.output, stock.output)); }
    if let Some(index) = (0..stock.effects.len().max(owned.effects.len())).find(|index| stock.effects.get(*index) != owned.effects.get(*index)) {
        return Some(format!("effect {index}: {:x?}, stock's {:x?}", owned.effects.get(index), stock.effects.get(index)));
    }
    let addresses = STATE.into_iter().flat_map(|(address, bytes)| (address..address + bytes as u32).step_by(4));
    addresses.zip(stock.state.iter().zip(&owned.state)).find(|(_, (stock, owned))| stock != owned)
        .map(|(address, (stock, owned))| format!("word {address:#x}: {owned:#x}, stock's {stock:#x}"))
}

struct Scenario { name: String, steps: Vec<Step>, pads: Pads }
impl Scenario {
    fn new(name: impl Into<String>, pads: Pads) -> Self { Self { name: name.into(), steps: Vec::new(), pads } }
    /// Both starts and enough scans for every key to settle.
    fn started(name: impl Into<String>, pads: Pads) -> Self {
        let mut scenario = Self::new(name, pads);
        scenario.start();
        scenario.scans(9);
        scenario
    }
    fn act(&mut self, action: Action) { self.steps.push(Step { pads: self.pads, action }); }
    fn call(&mut self, entry: u32, arguments: [u32; 3]) { self.act(Action::Call { entry, arguments }); }
    fn start(&mut self) {
        self.call(EARLY_START, [0; 3]);
        self.act(Action::KeepPosts);
        self.call(START, [1, 0, 0]);
        self.call(COMBINATION, [DIAGNOSTIC, 0, 0]);
    }
    fn scans(&mut self, count: usize) { for _ in 0..count { self.call(SCAN, [0; 3]); } }
    fn dials(&mut self, count: usize) { for _ in 0..count { self.call(DIAL_SCAN, [0; 3]); } }
    fn contact(&mut self, pin: (usize, u32), closed: bool) {
        self.pads.set(pin, !closed);
        if closed { self.act(Action::Interrupt(if pin == HALF { HALF_PAD } else { FULL_PAD })); }
    }
    /// Everything released, for longer than the slowest key takes to settle.
    fn settle(mut self) -> Self {
        for pin in [HALF, FULL] { self.pads.set(pin, true); }
        self.pads.analog[REMOTE] = 1023;
        self.scans(36);
        self
    }
}

fn random(seed: &mut u64) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 16) as u32
}
fn walk(seed: u64) -> Scenario {
    let mut state = seed.wrapping_mul(0x9e3779b97f4a7c15) | 1;
    let mut next = |bound: usize| random(&mut state) as usize % bound;
    const EDGES: [u16; 14] = [0, 49, 50, 255, 256, 596, 597, 724, 725, 895, 896, 1000, 1023, 123];
    const PINS: [(usize, u32); 11] = [LENS, POWER_LINE, LENS_READY, SUB_DIAL, FN, PLAY, FLASH_LEVER, (3, 8), (3, 9), CARD, FLASH_CONTACT];
    const CODES: [u32; 18] = [0x38, 0xb8, 0x39, 0x0f, 0x8f, 0x11, 0x91, 0x210, 0x600, 0x601, 0x602, 0x603, 0x07, 0x08, 0x87, 0x88, 0x40, 0x43];
    const REMOTES: [u16; 8] = [0x2dc, 0x2dd, 0x1d0, 0x1d1, 0x28, 0x29, 0, 1023];
    let mut pads = Pads::idle();
    for _ in 0..next(6) {
        match next(4) {
            0 => { let pin = PINS[next(PINS.len())]; pads.set(pin, !pads.high(pin)); }
            1 => pads.analog[[MODE, MAIN_DIAL, ARROWS, KEYS][next(4)]] = EDGES[next(EDGES.len())],
            2 => pads.set([HALF, FULL][next(2)], false),
            _ => { pads.analog[REMOTE] = REMOTES[next(REMOTES.len())]; pads.power = next(4) as u32; }
        }
    }
    let mut scenario = Scenario::new(format!("walk {seed}"), pads);
    if next(3) == 0 { scenario.act(Action::Poke { address: LENS_STATE, value: 5 }); }
    scenario.start();
    for _ in 0..60 {
        match next(17) {
            0..=2 => { let pin = [HALF, FULL][next(2)]; let closed = scenario.pads.high(pin); scenario.contact(pin, closed); }
            3 => scenario.act(Action::Interrupt([HALF_PAD, FULL_PAD, POWER_PAD][next(3)])),
            4 => scenario.pads.analog[ARROWS] = EDGES[next(EDGES.len())],
            5 => scenario.pads.analog[KEYS] = EDGES[next(EDGES.len())],
            6 => scenario.pads.analog[MODE] = next(1024) as u16,
            7 => scenario.pads.analog[MAIN_DIAL] = next(1024) as u16,
            8..=9 => { let pin = PINS[next(PINS.len())]; let high = !scenario.pads.high(pin); scenario.pads.set(pin, high); }
            10 => scenario.pads.power = [0, 1, 2, 0x12, 0xf1][next(5)],
            11 => scenario.pads.analog[REMOTE] = REMOTES[next(REMOTES.len())],
            12 => scenario.pads.analog[BATTERY] = next(1024) as u16,
            13 => { let code = CODES[next(CODES.len())]; scenario.call(DELIVER, [code, 0, 0]); }
            14 => { let (code, delay, interval) = ([1, 2, 3, 4, 5, 7, 0x32, 0x77][next(8)], [0, 30, 100, 600][next(4)], [25, 30, 200][next(3)]); scenario.call(REPEAT, [code, delay, interval]); }
            15 => match next(4) {
                0 => { let profile = next(4) as u32; scenario.call(PROFILE, [profile, 0, 0]); }
                1 => { let (code, value) = (CODES[next(CODES.len())], next(3) as u32); scenario.call(SET_SETTLED, [code, value, 0]); }
                2 => { let code = CODES[next(CODES.len())]; scenario.call(IS_SETTLED, [code, 0, 0]); }
                _ => scenario.call(SUPPLY, [OUTPUT, 0, 0]),
            },
            _ => if next(8) == 0 { scenario.call(RELEASE_ALL, [0; 3]); },
        }
        let (dials, scans) = (next(6), [0, 1, 1, 2, 3, 9][next(6)]);
        scenario.dials(dials);
        scenario.scans(scans);
    }
    scenario.settle()
}

/// A state, the call that one or two interrupts land in, and the steps after it.
struct Moment { before: Scenario, call: Action, points: Vec<(Pads, Vec<u32>)>, after: Vec<Step> }
const SCAN_CALL: Action = Action::Call { entry: SCAN, arguments: [0; 3] };

fn moments() -> Vec<Moment> {
    let base = |name: &str, act: &dyn Fn(&mut Scenario)| {
        let mut scenario = Scenario::started(name, Pads::idle());
        act(&mut scenario);
        scenario
    };
    let press = |scenario: &mut Scenario, pins: &[(usize, u32)], scans: usize| {
        for pin in pins { scenario.contact(*pin, true); }
        scenario.scans(scans);
    };
    let open = |scenario: &mut Scenario, pins: &[(usize, u32)], scans: usize| {
        for pin in pins { scenario.contact(*pin, false); }
        scenario.scans(scans);
    };
    let states: [(&str, &dyn Fn(&mut Scenario)); 15] = [
        ("idle", &|_| {}),
        ("half held", &|s| press(s, &[HALF], 2)),
        ("full held alone", &|s| press(s, &[FULL], 0)),
        ("full held alone, a scan later", &|s| press(s, &[FULL], 1)),
        ("half's release settles", &|s| { press(s, &[HALF], 2); open(s, &[HALF], 1); }),
        ("full's release settles", &|s| { press(s, &[HALF, FULL], 2); open(s, &[FULL], 1); }),
        ("both releases settle", &|s| { press(s, &[HALF, FULL], 2); open(s, &[FULL, HALF], 1); }),
        ("half's release settles under full", &|s| { press(s, &[HALF, FULL], 2); open(s, &[HALF], 1); }),
        ("the remote arrives", &|s| { s.pads.analog[REMOTE] = 0x200; s.scans(15); }),
        ("the remote arrives under full alone", &|s| { press(s, &[FULL], 0); s.pads.analog[REMOTE] = 0x200; s.scans(15); }),
        ("the remote goes", &|s| { s.pads.analog[REMOTE] = 0x200; s.scans(18); s.pads.analog[REMOTE] = 1023; s.scans(15); }),
        ("keys settle", &|s| { s.pads.analog[ARROWS] = 100; s.pads.analog[KEYS] = 0; s.pads.set(PLAY, false); s.scans(1); }),
        ("the diagnostic keys are held", &|s| { s.pads.analog[ARROWS] = 100; s.pads.analog[KEYS] = 650; s.scans(3); }),
        ("the power word is counted down", &|s| { s.pads.set(POWER_LINE, false); s.scans(5); s.pads.power = 1; }),
        ("the power word is no longer read", &|s| { s.pads.set(POWER_LINE, false); s.scans(10); s.pads.power = 1; }),
    ];
    let mut all = Vec::new();
    for (name, act) in states {
        for order in [&[HALF_PAD][..], &[FULL_PAD], &[HALF_PAD, FULL_PAD], &[FULL_PAD, HALF_PAD], &[POWER_PAD]] {
            let power = order == [POWER_PAD];
            if power != name.starts_with("the power word") { continue; }
            let before = base(&format!("{name}, then interrupts {order:?} inside a scan"), act);
            let mut pads = before.pads;
            for pad in order { match *pad { HALF_PAD => pads.set(HALF, false), FULL_PAD => pads.set(FULL, false), _ => {} } }
            let mut after = Scenario::new("", pads);
            after.scans(if power { 10 } else { 1 });
            open(&mut after, &[HALF, FULL], 4);
            all.push(Moment { before, call: SCAN_CALL, points: vec![(pads, order.to_vec())], after: after.steps });
        }
    }
    for (name, act) in states.into_iter().filter(|(name, _)| ["idle", "both releases settle", "half's release settles under full", "the remote goes"].contains(name)) {
        for (first, second) in [(HALF, FULL), (FULL, HALF), (HALF, HALF), (FULL, FULL)] {
            for opens in [false, true] {
                if opens && first != second { continue; }
                let before = base(&format!("{name}, then pin {} {} inside a scan after pin {}'s interrupt", second.1, if opens { "opens" } else { "interrupts" }, first.1), act);
                let pad = |pin| if pin == HALF { HALF_PAD } else { FULL_PAD };
                let mut pads = before.pads;
                pads.set(first, false);
                let one = (pads, vec![pad(first)]);
                pads.set(second, opens);
                let two = (pads, if opens { Vec::new() } else { vec![pad(second)] });
                let mut after = Scenario::new("", pads);
                after.scans(1);
                open(&mut after, &[HALF, FULL], 4);
                all.push(Moment { before, call: SCAN_CALL, points: vec![one, two], after: after.steps });
            }
        }
    }
    for again in [false, true] {
        for woken in [false, true] {
            for order in [&[HALF_PAD][..], &[FULL_PAD], &[HALF_PAD, FULL_PAD], &[FULL_PAD, HALF_PAD]] {
                let name = format!("{} start, half press marked {woken}, then interrupts {order:?} inside it", if again { "a second" } else { "the first" });
                let mut before = if again { Scenario::started(name, Pads::idle()) } else { Scenario::new(name, Pads::idle()) };
                if again { before.call(STOP, [0; 3]); }
                before.call(EARLY_START, [0; 3]);
                if woken { before.call(SET_SETTLED, [HALF_CODE, 1, 0]); }
                before.act(Action::KeepPosts);
                let mut pads = before.pads;
                for pad in order { pads.set(if *pad == HALF_PAD { HALF } else { FULL }, false); }
                let mut after = Scenario::new("", pads);
                after.scans(3);
                open(&mut after, &[HALF, FULL], 4);
                all.push(Moment { before, call: Action::Call { entry: START, arguments: [1, 0, 0] }, points: vec![(pads, order.to_vec())], after: after.steps });
            }
        }
    }
    all
}

/// The interrupted call and the steps after it, with the instructions at which the points came first.
type Outcomes = HashMap<Vec<Seen>, Vec<usize>>;
const RANDOM_PAIRS: usize = 200;
struct Trial<'a> { guest: Guest, saved: Saved, moment: &'a Moment }
impl<'a> Trial<'a> {
    fn new(images: &Images<'_>, moment: &'a Moment) -> Result<Self> {
        let mut guest = Guest::open(images, None, true)?;
        guest.reset(images)?;
        for step in &moment.before.steps { guest.run(step, Registers::Pads)?; }
        Ok(Self { saved: guest.save()?, guest, moment })
    }
    /// None if the call returns before the last point.
    fn outcome(&mut self, points: &[usize]) -> Result<Option<Vec<Seen>>> {
        self.guest.restore(&self.saved)?;
        self.guest.state.get_mut().instructions = 0;
        let call = Step { pads: self.moment.before.pads, action: self.moment.call };
        let points: Vec<_> = points.iter().zip(&self.moment.points).map(|(after, (pads, order))| Point { after: *after, pads: *pads, order: order.clone() }).collect();
        let place = || points.iter().map(|point| point.after).collect::<Vec<_>>();
        let (seen, reached) = self.guest.run_interrupted(&call, Registers::Pads, &points).map_err(|error| format!("instructions {:?}: {error}", place()))?;
        if reached < points.len() { return Ok(None); }
        let mut all = vec![seen];
        for step in &self.moment.after { all.push(self.guest.run(step, Registers::Pads).map_err(|error| format!("after instructions {:?}: {error}", place()))?); }
        for seen in &mut all { seen.telemetry.clear(); }
        Ok(Some(all))
    }
    /// The outcomes of a last point at every instruction after `first`.
    fn sweep(&mut self, first: &[usize], found: &mut Outcomes) -> Result<usize> {
        for at in 0.. {
            let points: Vec<_> = first.iter().copied().chain([at]).collect();
            let Some(all) = self.outcome(&points)? else { return Ok(at) };
            found.entry(all).or_insert(points);
        }
        unreachable!()
    }
    fn random_pairs(&mut self, seed: u64, instructions: usize, found: &mut Outcomes) -> Result<()> {
        let mut state = seed.wrapping_mul(0x9e3779b97f4a7c15) | 1;
        for _ in 0..RANDOM_PAIRS {
            let first = random(&mut state) as usize % instructions;
            let points = [first, random(&mut state) as usize % (instructions - first)];
            if let Some(all) = self.outcome(&points)? { found.entry(all).or_insert(points.to_vec()); }
        }
        Ok(())
    }
}
/// Every outcome of one point. Of two, those of each second point after one first point per outcome that a first point
/// has alone, and those of random pairs, whose number outside the former is the last value.
fn stock_outcomes(images: &Images<'_>, moment: &Moment, seed: u64) -> Result<(Outcomes, usize)> {
    let mut trial = Trial::new(images, moment)?;
    let mut found = Outcomes::new();
    let instructions = trial.sweep(&[], &mut found)?;
    if moment.points.len() == 1 { return Ok((found, 0)); }
    let firsts: Vec<_> = std::mem::take(&mut found).into_values().collect();
    for first in firsts { trial.sweep(&first, &mut found)?; }
    let swept = found.len();
    trial.random_pairs(seed, instructions, &mut found)?;
    let outside = found.len() - swept;
    Ok((found, outside))
}
fn owned_outcomes(images: &Images<'_>, moment: &Moment, seed: u64) -> Result<Outcomes> {
    let mut trial = Trial::new(images, moment)?;
    let mut found = Outcomes::new();
    if moment.points.len() == 1 { trial.sweep(&[], &mut found)?; return Ok(found); }
    trial.outcome(&[usize::MAX])?;
    let instructions = trial.guest.state.get_mut().instructions;
    trial.random_pairs(seed, instructions, &mut found)?;
    Ok(found)
}

#[derive(Default, Serialize)]
struct Interrupted {
    moment: String,
    stock_outcomes: usize,
    /// Outcomes that only stock's random pairs showed.
    stock_random_only: usize,
    owned_outcomes: usize,
    /// Instructions at which the owned call does what stock's does at none, with the difference from stock's nearest.
    foreign: Vec<(Vec<usize>, String)>,
    /// Outcomes that end with the half contact open and Root holding, by role.
    held: [usize; 2],
    error: Option<String>,
}
fn interrupted(stock_images: &Images<'_>, owned_images: &Images<'_>, moment: &Moment, seed: u64) -> Interrupted {
    let mut report = Interrupted { moment: moment.before.name.clone(), ..Interrupted::default() };
    let holds = |found: &Outcomes| found.keys().filter(|seen| root_holds(seen, Reader::EVERY_CODE, true)).count();
    let (stock, random_only) = match stock_outcomes(stock_images, moment, seed) { Ok(stock) => stock, Err(error) => { report.error = Some(format!("stock, {error}")); return report; } };
    (report.stock_outcomes, report.stock_random_only, report.held[0]) = (stock.len(), random_only, holds(&stock));
    if owned_images.link.is_none() { return report; }
    let owned = match owned_outcomes(owned_images, moment, seed) { Ok(owned) => owned, Err(error) => { report.error = Some(format!("owned, {error}")); return report; } };
    (report.owned_outcomes, report.held[1]) = (owned.len(), holds(&owned));
    for (seen, at) in &owned {
        if stock.contains_key(seen) { continue; }
        let nearest = stock.keys().filter_map(|stock| stock.iter().zip(seen).enumerate().find_map(|(step, (stock, owned))| {
            let what = difference(stock, owned)?;
            let effects = stock.effects.iter().zip(&owned.effects).take_while(|(stock, owned)| stock == owned).count();
            Some(((step, effects), format!("step {step}: {what}")))
        })).max_by_key(|(reached, _)| *reached);
        report.foreign.push((at.clone(), nearest.map_or_else(String::new, |(_, what)| what)));
    }
    report.foreign.sort_unstable();
    report
}


/// Every order of two presses and two releases, each release after its press.
const SHUTTER_ORDERS: [[((usize, u32), bool); 4]; 6] = [
    [(HALF, true), (FULL, true), (FULL, false), (HALF, false)], [(HALF, true), (FULL, true), (HALF, false), (FULL, false)],
    [(HALF, true), (HALF, false), (FULL, true), (FULL, false)], [(FULL, true), (HALF, true), (FULL, false), (HALF, false)],
    [(FULL, true), (HALF, true), (HALF, false), (FULL, false)], [(FULL, true), (FULL, false), (HALF, true), (HALF, false)],
];
fn shutter(all: &mut Vec<Scenario>) {
    for (order, moves) in SHUTTER_ORDERS.iter().enumerate() {
        for gaps in 0..64usize {
            let mut scenario = Scenario::started(format!("shutter order {order} gaps {gaps:02o}"), Pads::idle());
            for (index, (pin, closed)) in moves.iter().enumerate() {
                scenario.contact(*pin, *closed);
                if index < 3 { scenario.scans(gaps >> (2 * index) & 3); }
            }
            all.push(scenario.settle());
        }
    }
    // Stock's list of interrupts to attach again reaches the handles it compares after 1,494 presses without its reset.
    let mut presses = Scenario::started("1,600 half presses", Pads::idle());
    for _ in 0..1600 {
        presses.contact(HALF, true);
        presses.scans(1);
        presses.contact(HALF, false);
        presses.scans(2);
    }
    all.push(presses.settle());
    // A press whose interrupt is served only after the other contact's, or after scans.
    for (first, second) in [(HALF_PAD, FULL_PAD), (FULL_PAD, HALF_PAD)] {
        for late in 0..4 {
            for held in 0..4 {
                let mut scenario = Scenario::started(format!("both pads closed, pad {first} served first, {late} scans between, {held} held"), Pads::idle());
                for pin in [HALF, FULL] { scenario.pads.set(pin, false); }
                scenario.act(Action::Interrupt(first));
                scenario.scans(late);
                scenario.act(Action::Interrupt(second));
                scenario.scans(held);
                all.push(scenario.settle());
            }
        }
    }
    for pin in [HALF, FULL] {
        for pattern in 0..64u32 {
            let mut scenario = Scenario::started(format!("contact {} bounces {pattern:06b}", pin.1), Pads::idle());
            for reading in 0..6 { scenario.contact(pin, pattern >> reading & 1 != 0); scenario.scans(1); }
            all.push(scenario.settle());
        }
    }
    for release in 0..8usize {
        for full in [false, true] {
            let mut scenario = Scenario::started(format!("diagnostic keys, releases {release:03b}, full {full}"), Pads::idle());
            (scenario.pads.analog[ARROWS], scenario.pads.analog[KEYS]) = (100, 650);
            scenario.scans(3);
            scenario.contact(HALF, true);
            if full { scenario.contact(FULL, true); }
            scenario.scans(2);
            if release & 1 != 0 { scenario.pads.analog[ARROWS] = 1023; }
            if release & 2 != 0 { scenario.pads.analog[KEYS] = 1023; }
            if release & 4 != 0 { scenario.contact(HALF, false); }
            scenario.scans(3);
            if release & 4 != 0 { scenario.contact(HALF, true); scenario.scans(1); }
            all.push(scenario.settle());
        }
    }
}

fn remote(all: &mut Vec<Scenario>) {
    const LEVELS: [u16; 7] = [0x2dd, 0x2dc, 0x1d1, 0x1d0, 0x29, 0x28, 1023];
    for held in 0..4usize {
        for level in LEVELS {
            let mut pads = Pads::idle();
            pads.analog[REMOTE] = level;
            if held & 1 != 0 { pads.set(HALF, false); }
            if held & 2 != 0 { pads.set(FULL, false); }
            all.push(Scenario::started(format!("start with remote {level:#x}, shutter {held}"), pads).settle());
            let mut scenario = Scenario::started(format!("remote {level:#x} arrives, shutter {held}"), Pads::idle());
            for (bit, pin) in [HALF, FULL].into_iter().enumerate() { if held >> bit & 1 != 0 { scenario.contact(pin, true); } }
            scenario.pads.analog[REMOTE] = level;
            scenario.scans(15);
            scenario.pads.analog[REMOTE] = 0x2dd;
            scenario.scans(1);
            for next in [level, 0x200, 0x180, 0x10, 0x180, 0x200] { scenario.pads.analog[REMOTE] = next; scenario.scans(if next == level { 18 } else { 3 }); }
            for pin in [HALF, FULL] { scenario.contact(pin, true); }
            scenario.scans(2);
            scenario.pads.analog[REMOTE] = 1023;
            scenario.scans(17);
            scenario.contact(HALF, true);
            all.push(scenario.settle());
        }
    }
}

fn keys(all: &mut Vec<Scenario>) {
    type Change = fn(&mut Pads, bool);
    const KEY_CHANGES: [(&str, Change); 10] = [
        ("up", |pads, held| pads.analog[ARROWS] = if held { 100 } else { 1000 }), ("right", |pads, held| pads.analog[ARROWS] = if held { 800 } else { 1000 }),
        ("ok", |pads, held| pads.analog[KEYS] = if held { 0 } else { 1023 }), ("movie", |pads, held| pads.analog[KEYS] = if held { 895 } else { 896 }),
        ("fn", |pads, held| pads.set(FN, !held)), ("sub-dial", |pads, held| pads.set(SUB_DIAL, !held)), ("play", |pads, held| pads.set(PLAY, !held)),
        ("flash lever", |pads, held| pads.set(FLASH_LEVER, held)), ("lens", |pads, held| pads.set(LENS, !held)), ("power", |pads, held| pads.power = u32::from(held)),
    ];
    for (name, change) in KEY_CHANGES {
        for pattern in 1..64u32 {
            let mut scenario = Scenario::started(format!("{name} reads {pattern:06b}"), Pads::idle());
            for reading in 0..6 { change(&mut scenario.pads, pattern >> reading & 1 != 0); scenario.scans(1); }
            change(&mut scenario.pads, false);
            scenario.scans(6);
            all.push(scenario);
        }
        let mut held = Pads::idle();
        change(&mut held, true);
        let mut scenario = Scenario::started(format!("start with {name}"), held);
        scenario.call(RELEASE_ALL, [0; 3]);
        change(&mut scenario.pads, false);
        scenario.scans(6);
        all.push(scenario);
    }
    for (pin, scans) in [(CARD, 7..=9), (FLASH_CONTACT, 15..=17)] {
        for scans in scans {
            let mut scenario = Scenario::started(format!("port {} pin {} for {scans} scans", pin.0, pin.1), Pads::idle());
            for _ in 0..2 { let high = !scenario.pads.high(pin); scenario.pads.set(pin, high); scenario.scans(scans); }
            scenario.scans(20);
            all.push(scenario);
        }
    }
    for (channel, edges) in [(ARROWS, &[0u16, 255, 256, 596, 597, 724, 725, 895, 896, 1023][..]), (KEYS, &[0, 255, 256, 596, 597, 724, 725, 895, 896, 1023]),
        (MODE, &[0, 49, 50, 123, 124, 204, 205, 283, 284, 361, 362, 441, 442, 521, 522, 603, 604, 688, 689, 778, 779, 871, 872, 971, 972, 1023])] {
        let mut pads = Pads::idle();
        for edge in edges {
            pads.analog[channel] = *edge;
            all.push(Scenario::started(format!("start with channel {channel} at {edge}"), pads));
        }
        for scans in [7, 8, 9] {
            let mut scenario = Scenario::started(format!("channel {channel} over its edges, {scans} scans each"), Pads::idle());
            for edge in edges.iter().chain(edges.iter().rev()) { scenario.pads.analog[channel] = *edge; scenario.scans(scans); }
            all.push(scenario);
        }
    }
    for (delay, interval) in [(0, 0), (600, 200), (1000, 250), (500, 75), (30, 30), (0, 200), (25, 25)] {
        let mut scenario = Scenario::started(format!("repeat after {delay}, every {interval}"), Pads::idle());
        for code in [2, 5, 1, 0x32, 0x2b, 0x07] { scenario.call(REPEAT, [code, delay, interval]); }
        (scenario.pads.analog[ARROWS], scenario.pads.analog[KEYS]) = (100, 0);
        scenario.pads.set(SUB_DIAL, false);
        scenario.contact(HALF, true);
        scenario.scans(60);
        all.push(scenario.settle());
    }
    for profile in 0..4 {
        let mut scenario = Scenario::started(format!("supply profile {profile}"), Pads::idle());
        scenario.call(PROFILE, [profile, 0, 0]);
        for level in (0..1024).step_by(31).chain((0..1024).rev().step_by(47)) {
            scenario.pads.analog[BATTERY] = level;
            scenario.scans(2);
            scenario.call(SUPPLY, [OUTPUT, 0, 0]);
        }
        all.push(scenario);
    }
    for (power, line) in [(0, false), (1, false), (0, true), (1, true)] {
        for asked in 0..3 {
            let mut scenario = Scenario::started(format!("power word {power}, line {line}, asked {asked}"), Pads::idle());
            scenario.pads.set(POWER_LINE, false);
            scenario.scans(10);
            scenario.pads.power = power;
            scenario.pads.set(POWER_LINE, line);
            scenario.scans(1);
            scenario.pads.set(POWER_LINE, false);
            for _ in 0..asked { scenario.act(Action::Interrupt(POWER_PAD)); scenario.scans(4); }
            scenario.pads.power ^= 1;
            scenario.scans(10);
            all.push(scenario);
        }
    }
    for code in [0u32, 0x38, 0xb8, 0x39, 0x0f, 0x8f, 0x11, 0x91, 0x210, 0x600, 0x601, 0x602, 0x603, 0x07, 0x08, 0x87, 0x88, 0x40, 0x80, 0xc0, 0x41] {
        for half in [false, true] {
            let mut scenario = Scenario::started(format!("code {code:#x} delivered, half {half}"), Pads::idle());
            if half { scenario.contact(HALF, true); }
            scenario.call(DELIVER, [code, 0, 0]);
            scenario.call(IS_SETTLED, [code, 0, 0]);
            scenario.scans(3);
            for value in [1, 0, 2] { scenario.call(SET_SETTLED, [code, value, 0]); scenario.scans(1); }
            all.push(scenario.settle());
        }
    }
    for (code, pin) in [(HALF_CODE, HALF), (0x0b, PLAY)] {
        for held in 0..4 {
            let mut scenario = Scenario::started(format!("standby ends by code {code:#x}, held for {held} scans"), Pads::idle());
            scenario.call(RELEASE_ALL, [0; 3]);
            scenario.call(STOP, [0; 3]);
            scenario.call(EARLY_START, [0; 3]);
            scenario.call(SET_SETTLED, [code, 1, 0]);
            scenario.act(Action::KeepPosts);
            scenario.call(START, [1, 0, 0]);
            scenario.pads.set(pin, false);
            scenario.scans(held);
            scenario.pads.set(pin, true);
            all.push(scenario.settle());
        }
    }
    let mut scenario = Scenario::started("stop and start", Pads::idle());
    for held in [false, true] {
        scenario.contact(HALF, held);
        scenario.call(STOP, [0; 3]);
        scenario.call(EARLY_START, [0; 3]);
        scenario.act(Action::KeepPosts);
        scenario.call(START, [1, 0, 0]);
        scenario.scans(4);
    }
    all.push(scenario.settle());
}

fn dials(all: &mut Vec<Scenario>) {
    const POSITIONS: [u16; 17] = [10, 45, 87, 129, 178, 242, 313, 384, 457, 533, 612, 696, 776, 840, 898, 959, 1010];
    for (from, level) in POSITIONS.into_iter().enumerate() {
        let mut pads = Pads::idle();
        pads.analog[MAIN_DIAL] = level;
        let mut scenario = Scenario::started(format!("main dial from position {from}"), pads);
        for to in POSITIONS {
            for (level, readings) in [(to, 5), (level, 5), (to, 3), (level, 2), (to, 1), (level, 4)] { scenario.pads.analog[MAIN_DIAL] = level; scenario.dials(readings); }
        }
        all.push(scenario);
    }
    let mut scenario = Scenario::started("main dial thresholds", Pads::idle());
    for level in [24u16, 25, 64, 65, 66, 108, 109, 149, 150, 206, 207, 277, 278, 348, 349, 420, 421, 494, 495, 571, 572, 652, 653, 740, 741, 812, 813, 868, 869, 927, 928, 990, 991, 1023, 0] {
        scenario.pads.analog[MAIN_DIAL] = level;
        scenario.dials(5);
    }
    scenario.dials(210);
    all.push(scenario);
    for pushed in [false, true] {
        for phases in 0..256u32 {
            let mut scenario = Scenario::started(format!("sub-dial phases {phases:08b}, pushed {pushed}"), Pads::idle());
            scenario.pads.set(SUB_DIAL, !pushed);
            for reading in 0..4 {
                let phase = phases >> (2 * reading) & 3;
                scenario.pads.ports[3] = scenario.pads.ports[3] & !0x300 | phase << 8;
                scenario.dials(1);
            }
            all.push(scenario);
        }
    }
    let mut scenario = Scenario::started("a dial and a key hold their requests", Pads::idle());
    scenario.pads.analog[MAIN_DIAL] = 700;
    scenario.pads.analog[ARROWS] = 0;
    for _ in 0..30 { scenario.dials(8); scenario.scans(1); }
    all.push(scenario);
}

/// Configuration words other than Body B's, and starts that follow a changed state.
fn configured(all: &mut Vec<Scenario>) {
    let item = |item: u32, value: u32| Action::Poke { address: CONFIGURATION + item, value };
    let mut scenario = Scenario::new("other main dial thresholds", Pads::idle());
    // Threshold n is the low half of the word at 0x3740 + 4 * (n - 1); threshold 0 is the high half of the first.
    for threshold in 1..=16u32 { scenario.act(item(0x3740 + 4 * (threshold - 1), 30 + 60 * threshold | if threshold == 1 { 20 << 16 } else { 0 })); }
    scenario.start();
    for level in (0..1024).step_by(13) { scenario.pads.analog[MAIN_DIAL] = level; scenario.dials(5); }
    all.push(scenario);
    for flags in 0..8u32 {
        let mut scenario = Scenario::new(format!("item 0xcf is {flags}"), Pads::idle());
        scenario.act(item(0xcc, flags << 24));
        scenario.start();
        for level in (0..1024).step_by(61) { scenario.pads.analog[BATTERY] = level; scenario.scans(2); }
        for code in [0x0f, 0x8f, 0x602] { scenario.call(DELIVER, [code, 0, 0]); scenario.scans(2); }
        for profile in [1, 0] { scenario.call(PROFILE, [profile, 0, 0]); scenario.scans(3); }
        all.push(scenario);
    }
    for profile in 1..3 {
        for card in [false, true] {
            let mut scenario = Scenario::started(format!("start after profile {profile}, card {card}"), Pads::idle());
            scenario.call(PROFILE, [profile, 0, 0]);
            scenario.pads.set(CARD, !card);
            scenario.pads.analog[MODE] = 900;
            scenario.scans(12);
            scenario.call(STOP, [0; 3]);
            scenario.pads.set(CARD, card);
            scenario.pads.analog[MODE] = 0;
            scenario.start();
            for level in (0..1024).step_by(61) { scenario.pads.analog[BATTERY] = level; scenario.scans(2); }
            all.push(scenario);
        }
    }
}

fn restarts(all: &mut Vec<Scenario>) {
    for (first, second) in [(0, 0), (0, 320), (320, 0)] {
        let mut pads = Pads::idle();
        pads.analog[MODE] = first;
        let mut scenario = Scenario::started(format!("mode dial at {first}, then at {second} for a second start"), pads);
        scenario.call(STOP, [0; 3]);
        scenario.pads.analog[MODE] = second;
        scenario.start();
        scenario.scans(9);
        all.push(scenario);
    }
    for readings in 1..4 {
        let mut scenario = Scenario::started(format!("a start after {readings} readings of a new dial position"), Pads::idle());
        scenario.pads.analog[MAIN_DIAL] = 700;
        scenario.dials(readings);
        scenario.call(STOP, [0; 3]);
        scenario.start();
        scenario.pads.analog[MAIN_DIAL] = 300;
        scenario.dials(6);
        all.push(scenario);
    }
    let mut scenario = Scenario::started("a second start after every kind of input", Pads::idle());
    scenario.act(Action::Poke { address: KEY_TABLE + 13 * 28 + 4, value: 4 });
    for level in [700, 100] { scenario.pads.analog[MAIN_DIAL] = level; scenario.dials(6); }
    for phase in [3, 1, 0, 2, 3, 2, 0, 1, 3, 1, 0, 2, 3] { scenario.pads.ports[3] = scenario.pads.ports[3] & !0x300 | phase << 8; scenario.dials(1); }
    for pin in [HALF, FULL] { scenario.contact(pin, true); scenario.scans(2); }
    scenario.pads.set(FULL, true);
    scenario.scans(3);
    scenario.pads.set(POWER_LINE, true);
    scenario.scans(1);
    scenario.pads.set(POWER_LINE, false);
    scenario.scans(9);
    scenario.act(Action::Interrupt(POWER_PAD));
    scenario.scans(2);
    scenario.call(STOP, [0; 3]);
    scenario.start();
    scenario.scans(3);
    all.push(scenario);
    // Stock tests this flag only behind one no row has.
    let mut scenario = Scenario::started("a flag without a meaning", Pads::idle());
    scenario.act(Action::Poke { address: KEY_TABLE + 13 * 28 + 4, value: 4 });
    for held in [true, false] { scenario.pads.set(FN, !held); scenario.scans(3); }
    all.push(scenario);
}

fn scenarios() -> Vec<Scenario> {
    let mut all: Vec<Scenario> = (1..=60).map(walk).collect();
    shutter(&mut all);
    dials(&mut all);
    remote(&mut all);
    keys(&mut all);
    configured(&mut all);
    restarts(&mut all);
    all.extend((61..=300).map(walk));
    all
}

/// A reader that takes the codes from a queue of `capacity` every `period` steps, and the settled state `delay` steps
/// after them.
#[derive(Clone, Copy, Debug)]
struct Reader {
    capacity: usize,
    period: usize,
    delay: usize,
    drops_oldest: bool,
    /// Clears the mark of dropped codes with the state read, not before the codes are taken.
    clears_late: bool,
}
impl Reader {
    const EVERY_CODE: Self = Self { capacity: 1 << 16, period: 1, delay: 0, drops_oldest: false, clears_late: false };
}
fn readers() -> impl Iterator<Item = Reader> {
    const QUEUES: [(usize, usize); 6] = [(1 << 16, 1), (1, 1), (1, 3), (1, 7), (2, 5), (3, 11)];
    QUEUES.into_iter().flat_map(|(capacity, period)| [0, 1].into_iter().flat_map(move |delay|
        [false, true].map(|drops_oldest| Reader { capacity, period, delay: delay.min(period - 1), drops_oldest, clears_late: false })))
}
/// Whether Root still holds its half press at the end. With `rule`, the reader answers dropped codes from the settled state.
fn root_holds(seen: &[Seen], reader: Reader, rule: bool) -> bool {
    let (mut queue, mut lost, mut holds) = (VecDeque::new(), false, false);
    let mut answers = None;
    let last = seen.len() - 1;
    // The last state repeats until the reader has caught up.
    for index in 0..seen.len() + 2 * reader.period {
        let step = &seen[index.min(last)];
        if index <= last {
            for (code, _) in step.posts() {
                if queue.len() == reader.capacity {
                    lost = true;
                    if !reader.drops_oldest { continue; }
                    queue.pop_front();
                }
                queue.push_back(code);
            }
        }
        if index % reader.period == 0 {
            answers = Some((index + reader.delay, lost));
            if !reader.clears_late { lost = false; }
            for code in queue.drain(..) { match code { HALF_CODE => holds = true, HALF_RELEASE_CODE => holds = false, _ => {} } }
        }
        if let Some((_, dropped)) = answers.filter(|(at, _)| *at == index) {
            if dropped && rule && !step.half { holds = false; }
            if reader.clears_late { lost = false; }
            answers = None;
        }
    }
    holds
}
/// Whether an action changes the shutter's settled state in a way no stock caller does: standby only marks the half
/// press held, and the flash driver only delivers its own codes.
fn forces_shutter(action: Action) -> bool {
    let shutter = |code: u32| matches!(code & 0x7f, 0x07 | 0x08);
    match action {
        Action::Call { entry: DELIVER, arguments } => shutter(arguments[0]),
        Action::Call { entry: SET_SETTLED, arguments } => shutter(arguments[0]) && arguments[1] != 1,
        _ => false,
    }
}

#[derive(Default, Serialize)]
struct Releases {
    /// Scenarios that end with the half contact open and settled, without `forces_shutter`.
    checked: usize,
    /// Those where Root is left holding a half press, by queue.
    held: Vec<String>,
    /// The check's controls: those that a reader without the rule leaves holding one, and one that clears its mark late.
    held_without_rule: usize,
    held_clearing_late: usize,
    /// Half releases posted while the half contact reads closed.
    posted_while_closed: usize,
}
impl Releases {
    fn add(&mut self, scenario: &Scenario, seen: &[Seen]) {
        for (step, seen) in scenario.steps.iter().zip(seen) {
            if matches!(step.action, Action::Interrupt(_)) && !step.pads.high(HALF) { self.posted_while_closed += seen.posts().filter(|(code, _)| *code == HALF_RELEASE_CODE).count(); }
        }
        let open = scenario.steps.iter().rev().take(20).all(|step| matches!(step.action, Action::Call { entry: SCAN, .. }) && step.pads.high(HALF) && step.pads.analog[REMOTE] == 1023);
        if !open || scenario.steps.iter().any(|step| forces_shutter(step.action)) { return; }
        self.checked += 1;
        for reader in readers() { if root_holds(seen, reader, true) { self.held.push(format!("{}: {reader:?}", scenario.name)); } }
        self.held_without_rule += usize::from(readers().any(|reader| root_holds(seen, reader, false)));
        self.held_clearing_late += usize::from(readers().any(|reader| root_holds(seen, Reader { clears_late: true, ..reader }, true)));
    }
}

#[derive(Default, Serialize)]
struct Cost { calls: usize, instructions: usize, longest: usize, stack: u32 }
type Costs = BTreeMap<u32, Cost>;

#[derive(Clone, Copy, Serialize)]
enum Role { Stock, Owned }
#[derive(Serialize)]
struct Failure { scenario: String, step: usize, action: Action, role: Role, what: String }

/// The error carries the step.
fn run_scenario(guest: &mut Guest, images: &Images<'_>, scenario: &Scenario, costs: &mut Costs) -> Result<Vec<Seen>, (usize, String)> {
    guest.reset(images).map_err(|error| (0, error))?;
    let mut all = Vec::with_capacity(scenario.steps.len());
    for (index, step) in scenario.steps.iter().enumerate() {
        let state = guest.state.get_mut();
        (state.instructions, state.lowest) = (0, STACK);
        all.push(guest.run(step, Registers::Pads).map_err(|error| (index, error))?);
        charge(guest, step, costs);
    }
    Ok(all)
}
fn charge(guest: &mut Guest, step: &Step, costs: &mut Costs) {
    let state = guest.state.get_mut();
    let entry = match step.action { Action::Call { entry, .. } => entry, Action::Interrupt(_) | Action::Slot(_) => SHUTTER_HANDLER, _ => return };
    let cost = costs.entry(entry).or_default();
    cost.calls += 1;
    cost.instructions += state.instructions;
    cost.longest = cost.longest.max(state.instructions);
    cost.stack = cost.stack.max(STACK - state.lowest);
}

/// The first step at which `guest` differs from what its role did without a fault.
fn compare(guest: &mut Guest, images: &Images<'_>, scenario: &Scenario, reference: &[Seen]) -> Result<Option<(usize, String)>> {
    guest.reset(images)?;
    for (index, (step, reference)) in scenario.steps.iter().zip(reference).enumerate() {
        match guest.run(step, Registers::Pads) {
            Err(error) => return Ok(Some((index, error))),
            Ok(seen) => {
                if let Some(what) = difference(reference, &seen) { return Ok(Some((index, what))); }
                if reference.telemetry != seen.telemetry { return Ok(Some((index, "telemetry".into()))); }
            }
        }
    }
    Ok(None)
}

fn faults(images: &Images<'_>, executed: &BTreeSet<u32>) -> Vec<Mutation> {
    let unit: Vec<(u32, Vec<u8>)> = images.link.map_or_else(
        || UNIT.into_iter().map(|(start, end)| (start, images.stock[(start - IMAGE4) as usize..(end - IMAGE4) as usize].to_vec())).collect(), <[_]>::to_vec);
    unit.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)))
        .filter(|(_, address)| executed.contains(address))
        .filter_map(|(word, address)| fault(u32::from_le_bytes(word.try_into().unwrap())).map(|word| Mutation { address, word })).collect()
}
/// The faults no scenario shows.
fn missed(images: &Images<'_>, faults: &[Mutation], all: &[Scenario], reference: &[Vec<Seen>]) -> Result<Vec<Mutation>> {
    let survives = |mutation: Mutation| -> Result<bool> {
        let mut guest = Guest::open(images, Some(mutation), false)?;
        for (scenario, reference) in all.iter().zip(reference) { if compare(&mut guest, images, scenario, reference)?.is_some() { return Ok(false); } }
        Ok(true)
    };
    let survivors = on_threads(faults.len(), |index| survives(faults[index]));
    faults.iter().zip(survivors).filter_map(|(fault, survives)| survives.map(|survives| survives.then_some(*fault)).transpose()).collect()
}

#[derive(Clone, Copy, Debug, Deserialize)]
struct Row { cpu: usize, pc: u32, address: u32, write: bool, value: u32 }
/// An execution of a watched instruction, with the count of register rows recorded before it.
#[derive(Deserialize)]
struct Hit { pc: u32, core: usize, lr: u32, registers: [u32; 4], extra_rows: usize }
struct Recorded { action: Action, rows: VecDeque<Row>, power: VecDeque<u32> }
struct Recording { calls: Vec<Recorded>, posts: Vec<(u32, u32)> }

fn in_unit(address: u32) -> bool { UNIT.iter().any(|(start, end)| (*start..*end).contains(&(address & !ALIAS))) }
/// The driver's calls in order. A dial scan starts at its first read of port 3; the other calls are watched entries.
/// Rows between an interrupt and the scan it interrupts go to the scan, so the interrupt replays after the scan.
fn recorded(rows: &[Row], hits: &[Hit]) -> Result<Recording> {
    const WATCHED: [u32; 11] = [EARLY_START, START, SCAN, DELIVER, REPEAT, PROFILE, SET_SETTLED, IS_SETTLED, SUPPLY, RELEASE_ALL, COMBINATION];
    let mut recording = Recording { calls: Vec::new(), posts: Vec::new() };
    let mut dial_start = None;
    let mut target = None;
    let mut taken = 0;
    let push = |calls: &mut Vec<Recorded>, action| { calls.push(Recorded { action, rows: VecDeque::new(), power: VecDeque::new() }); calls.len() - 1 };
    for hit in hits.iter().map(Some).chain([None]) {
        for row in &rows[taken..hit.map_or(rows.len(), |hit| hit.extra_rows)] {
            if row.cpu != 0 || row.write || !(in_unit(row.pc) || ANALOG_READER.contains(&row.pc)) { continue; }
            if (DIAL_SCAN..UNIT[3].1).contains(&row.pc) && row.pc == *dial_start.get_or_insert(row.pc) {
                target = Some(push(&mut recording.calls, Action::Call { entry: DIAL_SCAN, arguments: [0; 3] }));
            }
            if let Some(target) = target { recording.calls[target].rows.push_back(*row); }
        }
        let Some(hit) = hit else { break };
        taken = hit.extra_rows;
        if hit.core != 0 { continue; }
        let arguments = [hit.registers[0], hit.registers[1], hit.registers[2]];
        match hit.pc & !ALIAS {
            POST => if in_unit(hit.lr) { recording.posts.push((arguments[0], arguments[1])); },
            pc if POWER_RESULTS.contains(&pc) => { let target: usize = target.ok_or("a power read before the first scan")?; recording.calls[target].power.push_back(arguments[0]); }
            SHUTTER_HANDLER => { push(&mut recording.calls, Action::Slot(arguments[0])); }
            entry if WATCHED.contains(&entry) => if !in_unit(hit.lr) {
                let arguments = if entry == SUPPLY { [OUTPUT, 0, 0] } else if entry == COMBINATION { [DIAGNOSTIC, 0, 0] } else { arguments };
                let index = push(&mut recording.calls, Action::Call { entry, arguments });
                if [EARLY_START, START, SCAN].contains(&entry) { target = Some(index); }
            },
            pc if CLOCK_UNIT.contains(&pc) => {}
            other => return Err(format!("an unknown watched instruction {other:#x}")),
        }
    }
    if recording.calls.is_empty() { return Err("the recording holds no call of the driver".into()); }
    Ok(recording)
}

#[derive(Default, Serialize)]
struct Replayed { rows: String, calls: usize, reads: usize, foreign_reads: usize, posts: usize, failure: Option<String> }
fn replay(guest: &mut Guest, reference: Option<&[Seen]>, images: &Images<'_>, recording: &Recording) -> Result<(Vec<Seen>, Replayed)> {
    guest.reset(images)?;
    let mut report = Replayed { calls: recording.calls.len(), posts: recording.posts.len(), ..Replayed::default() };
    let mut all = Vec::new();
    for (index, call) in recording.calls.iter().enumerate() {
        // Only the early start reads the reset sample, and a recording's pads hold still from reset to there.
        let mut pads = Pads::idle();
        for row in &call.rows { if let Some(port) = pads.ports.get_mut((row.address.wrapping_sub(PORTS) >> 6) as usize) { *port = row.value; } }
        let step = Step { pads, action: call.action };
        match guest.run(&step, Registers::Recorded { rows: call.rows.clone(), power: call.power.clone() }) {
            Ok(seen) => {
                report.reads += seen.effects.iter().filter(|effect| matches!(effect, Effect::Read { .. })).count();
                if let Some(what) = reference.and_then(|stock| difference(&stock[index], &seen)) { report.failure = Some(format!("call {index}, {:x?}: {what}", call.action)); break; }
                all.push(seen);
            }
            Err(error) => { report.failure = Some(format!("call {index}, {:x?}: {error}", call.action)); break; }
        }
    }
    if report.failure.is_none() {
        let posts: Vec<_> = all.iter().flat_map(Seen::posts).collect();
        if let Some(index) = (0..posts.len().max(recording.posts.len())).find(|index| posts.get(*index) != recording.posts.get(*index)) {
            report.failure = Some(format!("post {index}: {:x?}, recorded {:x?}", posts.get(index), recording.posts.get(index)));
        }
    }
    report.foreign_reads = std::mem::take(&mut guest.state.get_mut().foreign_reads);
    Ok((all, report))
}

/// The configuration's first pages from a `read-config` session's 256-byte windows.
fn configuration(directory: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(CONFIGURATION_BYTES);
    for page in (0..CONFIGURATION_BYTES).step_by(0x100) {
        let window = read(&directory.join(format!("{page:06x}.bin")))?;
        if window.len() != 0x100 { return Err(format!("configuration page {page:#x} is not 256 bytes")); }
        bytes.extend(window);
    }
    Ok(bytes)
}

#[derive(Default, Serialize)]
struct Report { image4: String, link: Option<String>, configuration: String, scenarios: usize, steps: usize, posts: usize, failures: Vec<Failure>, stock: Costs, owned: Costs,
    releases: Releases, recording: Vec<Replayed>,
    /// Words of stock's state after the recording that differ from the emulator's: address, native, emulator.
    state_differences: Option<Vec<[u32; 3]>>, interrupted: Vec<Interrupted>, faults: usize, missed: Vec<Mutation>, passed: bool }

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, link, windows, recording, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let link = if link == "-" { None } else { Some(read(&PathBuf::from(link))?) };
    let link_sections = link.as_deref().map(|link| sections(link, &UNIT)).transpose()?;
    let configuration = configuration(&PathBuf::from(windows))?;
    let owned_images = Images { stock: &stock, link: link_sections.as_deref(), configuration: &configuration };
    let stock_images = Images { link: None, ..owned_images };
    let mut report = Report { image4: sha256(&stock), link: link.as_deref().map(sha256), configuration: sha256(&configuration), ..Report::default() };
    let mut guests = (Guest::open(&stock_images, None, true)?, link.as_ref().map(|_| Guest::open(&owned_images, None, true)).transpose()?);

    if recording != "-" {
        let directory = PathBuf::from(recording);
        let bytes = read(&directory.join("extra-banks.json"))?;
        let rows: Vec<Row> = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let hits: Vec<Hit> = serde_json::from_slice(&read(&directory.join("store-hits.json"))?).map_err(|error| error.to_string())?;
        let calls = recorded(&rows, &hits)?;
        let (seen, mut stock_replay) = replay(&mut guests.0, None, &stock_images, &calls)?;
        stock_replay.rows = sha256(&bytes);
        let complete = stock_replay.failure.is_none();
        if complete { report.state_differences = state_differences(&*guests.0.cpu, &directory, &STATE)?; }
        report.recording.push(stock_replay);
        if let Some(owned) = guests.1.as_mut().filter(|_| complete) { report.recording.push(replay(owned, Some(&seen), &owned_images, &calls)?.1); }
    }

    let all = scenarios();
    // What the role under test did, which its faults are compared with.
    let mut reference = Vec::with_capacity(all.len());
    for scenario in &all {
        report.scenarios += 1;
        report.steps += scenario.steps.len();
        let failure = |role, (step, what): (usize, String)| Failure { scenario: scenario.name.clone(), step, action: scenario.steps[step].action, role, what };
        let stock_seen = match run_scenario(&mut guests.0, &stock_images, scenario, &mut report.stock) {
            Ok(stock_seen) => stock_seen,
            Err(error) => { report.failures.push(failure(Role::Stock, error)); break; }
        };
        report.posts += stock_seen.iter().flat_map(Seen::posts).count();
        if let Some(owned) = &mut guests.1 {
            match run_scenario(owned, &owned_images, scenario, &mut report.owned) {
                Err(error) => report.failures.push(failure(Role::Owned, error)),
                Ok(owned_seen) => {
                    if let Some(found) = stock_seen.iter().zip(&owned_seen).enumerate().find_map(|(index, (stock, owned))| difference(stock, owned).map(|what| (index, what))) {
                        report.failures.push(failure(Role::Owned, found));
                    }
                    report.releases.add(scenario, &owned_seen);
                    reference.push(owned_seen);
                }
            }
        } else {
            report.releases.add(scenario, &stock_seen);
            reference.push(stock_seen);
        }
    }
    let moments = moments();
    report.interrupted = on_threads(moments.len(), |index| interrupted(&stock_images, &owned_images, &moments[index], index as u64 + 1));
    let as_stock = report.interrupted.iter().all(|found| found.error.is_none() && found.foreign.is_empty() && found.held[1] <= found.held[0]);
    for replay in &report.recording { if let Some(failure) = &replay.failure { eprintln!("recording: {failure}"); } }
    let replayed = report.recording.iter().all(|replay| replay.failure.is_none());
    report.passed = report.failures.is_empty() && replayed && as_stock && report.releases.held.is_empty() && report.releases.held_without_rule > 0 && report.releases.held_clearing_late > 0;
    if report.passed {
        let executed = std::mem::take(&mut guests.1.as_mut().unwrap_or(&mut guests.0).state.get_mut().executed);
        let faults = faults(&owned_images, &executed);
        report.faults = faults.len();
        report.missed = missed(&owned_images, &faults, &all, &reference)?;
    }
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("input-replay: {error}"); ExitCode::from(2) }
    }
}
