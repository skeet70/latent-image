//! Compares the in-place kernel object wrappers with stock, one call at a time, over a parent image's bytes. The kernels'
//! services are stubs whose results this program supplies.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{fault, Elf, Fault}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "kernel-objects-oracle PARENT_FFBOOT UNIT_ELF OUTPUT_JSON";

const EXTENTS: [(u32, u32); 15] = [
    (0x72337c, 0x723398), (0x723470, 0x7235d8), (0x723acc, 0x723b84), (0x723efc, 0x723ffc), (0x724144, 0x724218), (0x724480, 0x724558),
    (0x7247ac, 0x724b68), (0x724cbc, 0x724f08), (0x725214, 0x725318), (0x725424, 0x7257a8), (0x725840, 0x72585c), (0x725b54, 0x725dd8),
    (0x72612c, 0x72627c), (0x7262cc, 0x726320), (0x728c60, 0x728d24),
];
const IMAGE4: (u32, u32) = (0x61c400, 0x89ec00);
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const RETURN: u32 = 0xe12fff1e;

const ROOTS: u32 = 0x96bd20;
const SEMAPHORES: u32 = 0x93e6f4;
const NEXT_SEMAPHORE: u32 = 0x40a0f86c;
const CALLBACKS: u32 = 0x409c3500;
const QUEUE_AREAS: u32 = 0x409c3904;
const QUEUE_NEXT: u32 = 0x4089ea90;
const STACK_AREAS: u32 = 0x40a0fc44;
const STACK_NEXT: u32 = 0x4089ea98;
const STREAM: u32 = 0x40a5b5e0;

/// Pages of `bx lr`: each core's services, and a callback's handler.
const STUBS: u32 = 0x60000000;
const PER_CORE: u32 = 0x4000;
const HANDLER: u32 = STUBS + 0xc000;
const END: u32 = STUBS + 0xc004;
const OUTPUT: u32 = 0x60020000;
const BLOCK: u32 = 0x60021000;
const MESSAGE: u32 = 0x60022000;
const RECORD: u32 = 0x60023000;
const STACK: u32 = 0x60040000;
const RUNNING: u32 = 17;
const SVC: u32 = 0x13;

const CURRENT_CORE: u32 = 0x1618;
const WAIT_FLAGS: u32 = 0x9c;
const POLL_MESSAGE: u32 = 0xc4;
const GET_PRIORITY: u32 = 0x20;
const IN_HANDLER: u32 = 0x148;
const MASK: u32 = 0x164;
const RUNNING_TASK: u32 = 0x16c;
/// Offset, arguments and the words of the form at the second one.
const SERVICES: [(u32, usize, usize); 31] = [
    (0x04, 2, 0), (0x10, 1, 0), (0x14, 0, 0), (0x18, 1, 0), (GET_PRIORITY, 2, 0), (0x24, 0, 0), (0x28, 1, 0), (0x2c, 1, 0), (0x30, 1, 0), (0x64, 1, 3), (0x68, 1, 0),
    (0x78, 1, 0), (0x84, 1, 0), (WAIT_FLAGS, 5, 0), (0xa0, 1, 3), (0xa4, 1, 0), (POLL_MESSAGE, 1, 0), (0xe4, 1, 4), (0xf8, 2, 0), (0x108, 1, 5), (0x10c, 1, 0),
    (0x110, 1, 0), (0x114, 1, 0), (0x140, 0, 0), (0x144, 0, 0), (IN_HANDLER, 0, 0), (MASK, 0, 0), (0x168, 1, 0), (RUNNING_TASK, 0, 0), (CURRENT_CORE, 0, 0), (0x170, 0, 0),
];
const COPY: u32 = 0x722054;
const FILL: u32 = 0x7221c8;
/// Stock's services outside the unit, with their arguments.
const OTHERS: [(u32, usize); 10] = [(0x723398, 1), (0x41a34, 3), (0x415a0, 3), (COPY, 3), (FILL, 3), (0x427d4, 2), (0x427fc, 1), (0x7235d8, 0), (0x7236b0, 1), (0x726098, 1)];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { Service { core: u32, offset: u32, arguments: Vec<u32>, form: Vec<u32> }, Other { address: u32, arguments: Vec<u32> }, Handler(u32) }

/// What the kernel answers in one call: `results` by service, each used once in order, 0 after the last.
#[derive(Clone, Default)]
struct Answers { core: u32, in_handler: bool, results: Vec<(u32, i32)> }

/// `written` maps each byte stored to since the call to what it held before.
#[derive(Default)]
struct State { answers: Answers, lowest: u32, entered: usize, effects: Vec<Effect>, written: BTreeMap<u32, u8>, executed: BTreeSet<u32>, ended: bool, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hook and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context>, _ram: Backing }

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
fn note(cpu: &dyn Cpu, state: &mut State, address: u32, bytes: usize) -> Result<()> {
    let mut held = vec![0; bytes];
    cpu.read_memory(u64::from(address), &mut held)?;
    let address = if (ALIAS..ALIAS + RAM_BYTES as u32).contains(&address) { address - ALIAS } else { address };
    for (address, byte) in (address..).zip(held) { state.written.entry(address).or_insert(byte); }
    Ok(())
}

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.failure = Some(error); let _ = cpu.stop(); }
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    if pc == END { state.ended = true; return cpu.stop(); }
    let arguments = |count: usize| -> Result<Vec<u32>> {
        let mut all = (0..count.min(4)).map(|index| get(cpu, arm::CORE[index])).collect::<Result<Vec<_>>>()?;
        if count > 4 { all.extend(words(cpu, get(cpu, arm::CORE[13])?, count - 4)?); }
        Ok(all)
    };
    let give = |result: u32| -> Result<()> {
        set(cpu, arm::CORE[0], result)?;
        for index in [1, 2, 3, 12] { set(cpu, arm::CORE[index], 0xdead_0000 + index as u32)?; }
        Ok(())
    };
    if pc == HANDLER {
        state.effects.push(Effect::Handler(get(cpu, arm::CORE[0])?));
        return give(0);
    }
    if (STUBS..HANDLER).contains(&pc) {
        let (core, offset) = ((pc - STUBS) / PER_CORE, (pc - STUBS) % PER_CORE);
        let (_, count, form) = *SERVICES.iter().find(|service| service.0 == offset).ok_or(format!("service {offset:#x} is not expected"))?;
        let scripted = state.answers.results.iter().position(|(service, _)| *service == offset).map(|at| state.answers.results.remove(at).1);
        let pointer = get(cpu, arm::CORE[1])?;
        let result = match offset {
            CURRENT_CORE => return give(state.answers.core),
            RUNNING_TASK => return give(RUNNING),
            IN_HANDLER => return give(u32::from(state.answers.in_handler)),
            MASK => 0x5a5a_0001,
            _ => scripted.unwrap_or(0) as u32,
        };
        let form = words(cpu, if form == 0 { STACK - 4 } else { pointer }, form)?;
        state.effects.push(Effect::Service { core, offset, arguments: arguments(count)?, form });
        if result == 0 && offset == POLL_MESSAGE { cpu.write_memory(u64::from(pointer), &BLOCK.to_le_bytes())?; }
        return give(result);
    }
    if let Some((address, count)) = OTHERS.iter().find(|other| other.0 == pc) {
        let arguments = arguments(*count)?;
        if matches!(*address, COPY | FILL) {
            let [to, from, bytes] = arguments[..] else { unreachable!() };
            note(cpu, state, to, bytes as usize)?;
            let mut held = vec![from as u8; bytes as usize];
            if *address == COPY { cpu.read_memory(u64::from(from), &mut held)?; }
            cpu.write_memory(u64::from(to), &held)?;
        }
        state.effects.push(Effect::Other { address: *address, arguments });
        return give(0x3c3c_0002);
    }
    state.entered += 1;
    state.lowest = state.lowest.min(get(cpu, arm::CORE[13])?);
    state.executed.insert(pc);
    Ok(())
}

unsafe fn memory(access: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if access == Access::Read || (STACK - 0x4000..STACK).contains(&(address as u32)) { return; }
    if let Err(error) = note(cpu, state, address as u32, bytes as usize) { state.failure = Some(error); }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
struct Images<'a> { parent: &'a [u8], unit: &'a Elf }

#[derive(Clone, Serialize)]
struct Measure { instructions: usize, stack: u32 }
/// `memory` holds the bytes a call changed.
struct Observed { name: String, measure: Measure, ended: bool, registers: Vec<u32>, effects: Vec<Effect>, memory: BTreeMap<u32, u8> }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Returns { Nothing, Result }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(STUBS), 0x50000, 7)?;
        let put = |address: u32, words: &[u32]| cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        cpu.write_memory(u64::from(IMAGE4.0), &images.parent[IMAGE4.0 as usize..IMAGE4.1 as usize])?;
        if role == Role::Owned {
            for (from, to) in EXTENTS { put(from, &vec![UNDEFINED; (to - from) as usize / 4])?; }
            for (address, bytes) in &images.unit.sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        put(STUBS, &[RETURN; 0x3002])?;
        for (address, _) in OTHERS { put(address, &[RETURN])?; }
        if let Some(mutation) = mutation { put(mutation.address, &[mutation.word])?; }
        let state = Box::new(UnsafeCell::new(State::default()));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data: *mut c_void = (&raw mut *context).cast();
        unsafe { cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: memory, data, read: false, write: true, range: HookRange::All }])? };
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> { Ok(self.cpu.write_memory(u64::from(address), &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())?) }
}

struct Suite { guest: Guest, rows: Vec<Observed> }

impl Suite {
    fn call(&mut self, name: String, entry: u32, arguments: &[u32], answers: Answers, returns: Returns) -> Result<()> {
        let cpu = &*self.guest.cpu;
        *self.guest.state.get_mut() = State { answers, lowest: STACK, executed: std::mem::take(&mut self.guest.state.get_mut().executed), ..State::default() };
        set(cpu, arm::CPSR, SVC)?;
        for (index, register) in arm::CORE.iter().enumerate().take(13) { set(cpu, *register, arguments.get(index).copied().unwrap_or(0x1111_1111 * index as u32))?; }
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(3_000_000) });
        let state = self.guest.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(format!("{name}: {failure}")); }
        if let Err(error) = exit { return Err(format!("{name}: {error} at {:#x}", get(cpu, arm::PC)?)); }
        let mut registers: Vec<u32> = (4..12).chain([13]).map(|index| get(cpu, arm::CORE[index])).collect::<Result<_>>()?;
        if returns == Returns::Result { registers.push(get(cpu, arm::CORE[0])?); }
        let mut memory = BTreeMap::new();
        for (address, before) in std::mem::take(&mut state.written) {
            let mut byte = [0];
            cpu.read_memory(u64::from(address), &mut byte)?;
            if byte[0] != before { memory.insert(address, byte[0]); }
        }
        self.rows.push(Observed { name, measure: Measure { instructions: state.entered, stack: STACK - state.lowest }, ended: state.ended, registers, effects: std::mem::take(&mut state.effects), memory });
        Ok(())
    }

    fn put(&self, address: u32, words: &[u32]) -> Result<()> { self.guest.put(address, words) }

    fn kernels(&self) -> Result<()> {
        for core in 0..3 {
            let root = 0x01000000 + 0x4000 * core;
            self.put(root, &(0..PER_CORE / 4).map(|index| STUBS + PER_CORE * core.min(1) + 4 * index).collect::<Vec<_>>())?;
            self.put(ROOTS + 4 * core, &[root])?;
        }
        self.put(OUTPUT, &[0xa5a5_a5a5; 4])
    }

    /// The four kinds of result a wrapper tells apart, on both cores.
    fn each(&mut self, name: &str, entry: u32, service: u32, arguments: &[u32]) -> Result<()> {
        for core in 0..2 {
            for result in [0, -50, -18, -28] {
                self.put(OUTPUT, &[0xa5a5_a5a5; 4])?;
                self.call(format!("{name} {arguments:x?} on core {core}: {result}"), entry, arguments, Answers { core, results: vec![(service, result)], ..Answers::default() }, Returns::Result)?;
            }
        }
        Ok(())
    }

    fn tasks(&mut self) -> Result<()> {
        for task in [0, 1, RUNNING, 120, 0x1_0005] { self.each("priority of", 0x723acc, GET_PRIORITY, &[task, OUTPUT])?; }
        self.each("disable dispatch", 0x723efc, 0x140, &[])?;
        self.each("enable dispatch", 0x723f7c, 0x144, &[])?;
        for (task, in_handler) in [(1, false), (1, true), (90, false), (0x7_0011, true)] {
            for core in 0..2 {
                for result in [0, -50, -43] {
                    let results = vec![(if in_handler { 0x30 } else { 0x2c }, result)];
                    self.call(format!("wake {task:#x}, in a handler {in_handler}, core {core}: {result}"), 0x724144, &[task], Answers { core, in_handler, results }, Returns::Result)?;
                }
            }
        }
        for timeout in [0, 10, u32::MAX] { self.each("wait for flags", 0x724480, WAIT_FLAGS, &[0x8001, OUTPUT, timeout])?; }
        for timeout in [0, 1, 0x7fff_ffff, u32::MAX - 1, u32::MAX] { self.each("sleep", 0x728c60, if timeout == u32::MAX { 0x24 } else { 0x28 }, &[timeout])?; }
        for task in [0, 1, RUNNING, 120] { self.each("terminate", 0x72612c, 0x04, &[task])?; }
        for (task, started, spoiled) in [(1, 0, None), (1, 1, None), (9, 1, Some(0)), (9, 1, Some(1)), (9, 1, Some(2)), (120, 1, Some(3)), (120, 1, None)] {
            for core in 0..2 {
                let record = 0x01000000 + 0x4000 * core + 0x184 + 44 * (task - 1);
                self.put(record, &[RECORD, 0, 0, RECORD + 4])?;
                let mut end = [task * 0x0101_0101; 4];
                if let Some(word) = spoiled { end[word] ^= 0x100; }
                self.put(RECORD, &[started, RECORD + 16, 0, 0, end[0], end[1], end[2], end[3]])?;
                self.call(format!("check the stack of {task}, started {started}, spoiled {spoiled:?}, core {core}"), 0x725b74, &[task], Answers { core, ..Answers::default() }, Returns::Result)?;
                self.kernels()?;
            }
        }
        Ok(())
    }

    fn semaphores(&mut self) -> Result<()> {
        let classes: Vec<u32> = (0..260).map(|index| 1 + index % 2).collect();
        self.put(SEMAPHORES, &classes)?;
        for core in 0..3 {
            for number in [1, 2, 169, 170, 250] {
                for result in [0, -50, -18] {
                    self.put(SEMAPHORES, &classes)?;
                    self.put(NEXT_SEMAPHORE, &[200])?;
                    let answers = |service| Answers { core, results: vec![(service, result)], ..Answers::default() };
                    self.call(format!("create semaphore {number}, core {core}: {result}"), 0x7247ac, &[number, 3], answers(0x64), Returns::Result)?;
                    self.put(SEMAPHORES, &classes)?;
                    self.call(format!("delete semaphore {number}, core {core}: {result}"), 0x724974, &[number], answers(0x68), Returns::Result)?;
                    if core < 2 { self.call(format!("poll semaphore {number}, core {core}: {result}"), 0x724ad8, &[number], answers(0x78), Returns::Result)?; }
                }
            }
            for next in [250, 170, 169, 168, 0, u32::MAX] {
                for refused in [0, 1, 2, 90] {
                    self.put(SEMAPHORES, &[0; 260])?;
                    self.put(NEXT_SEMAPHORE, &[next])?;
                    self.call(format!("create a semaphore from {next:#x}, core {core}, {refused} refused"), 0x7247ac, &[0, 1], Answers { core, results: vec![(0x64, -18); refused], ..Answers::default() }, Returns::Result)?;
                }
            }
        }
        Ok(())
    }

    fn areas(&mut self) -> Result<()> {
        const STARTS: [(u32, u32, u32, u32); 2] = [(0x723470, QUEUE_AREAS, QUEUE_NEXT, 0x409c4460), (0x725c6c, STACK_AREAS, STACK_NEXT, 0x40a10200 - 0x1000)];
        for (entry, areas, next, start) in STARTS {
            for core in 0..3 {
                for (used, bytes) in [(0, 4), (0, 0x41), (0, 0x4b000), (0, 0x4b001), (0x4aff0, 0x10), (0x4aff0, 0x11), (0x4b000, 0), (0x4b000, 1)] {
                    self.put(areas, &[0; 36])?;
                    self.put(next, &[start + used])?;
                    self.call(format!("{entry:#x}: {bytes:#x} bytes behind {used:#x}, core {core}"), entry, &[7, bytes, OUTPUT], Answers { core, ..Answers::default() }, Returns::Result)?;
                }
                for (held, bytes) in [([0x1234, 0x40, 0], 0x40), ([0x1234, 0x40, 1], 0x40), ([0x1234, 0x40, 0], 0x44), ([0x1234, 0x44, 1], 0x40)] {
                    self.put(areas + 12 * 3, &held)?;
                    self.put(OUTPUT, &[0xa5a5_a5a5; 4])?;
                    self.call(format!("{entry:#x}: {bytes:#x} bytes of an area {held:x?}, core {core}"), entry, &[3, bytes, OUTPUT], Answers { core, ..Answers::default() }, Returns::Result)?;
                }
            }
        }
        Ok(())
    }

    fn queues(&mut self) -> Result<()> {
        const NAMES: [(u32, u32); 2] = [(0x724cbc, 0x1234), (0x725b54, 0x5678)];
        for (entry, word) in NAMES { self.call(format!("{entry:#x}: {word:#x}"), entry, &[word], Answers::default(), Returns::Nothing)?; }
        let held = [0x1000, 4, 1];
        for queue in [1, 9, 88, 104, 0x1_0009] {
            for (messages, bytes) in [(0x10, 0x20), (1, 0), (0, 5), (0x4000, 0x4000), (0x100, 0x47f)] {
                for refused in [0, 0xa0, 0xe4] {
                    for area in [None, Some(queue + 119), Some(queue - 1)] {
                        self.put(QUEUE_AREAS, &[0; 720])?;
                        self.put(QUEUE_NEXT, &[0x409c4460])?;
                        if let Some(area) = area.filter(|area| *area < 240) { self.put(QUEUE_AREAS + 12 * area, &held)?; }
                        self.put(OUTPUT, &[messages, bytes])?;
                        self.call(format!("create queue {queue:#x} of {messages:#x} times {bytes:#x}, refused {refused:#x}, area {area:?}"), 0x724cdc, &[queue, OUTPUT], Answers { core: 1, results: vec![(refused, -18)], ..Answers::default() }, Returns::Result)?;
                    }
                }
            }
        }
        for bytes in [0, 1, 32, 252] {
            self.put(BLOCK, &[0x7777_7777, 0x1234_5678, bytes])?;
            self.put(BLOCK + 12, &(0..64).map(|word| word * 0x0123_4567).collect::<Vec<_>>())?;
            self.put(MESSAGE, &[0, 0, MESSAGE + 0x100])?;
            self.put(MESSAGE + 0x100, &[0; 64])?;
            self.each(&format!("poll a message of {bytes}"), 0x725214, POLL_MESSAGE, &[41, MESSAGE])?;
        }
        Ok(())
    }

    fn callbacks(&mut self) -> Result<()> {
        let table = |next: u32, tokens: &dyn Fn(u32) -> u32, active: &dyn Fn(u32) -> u32| -> Vec<u32> {
            [next].into_iter().chain((0..64).map(|slot| 0x100 + slot)).chain((0..64).map(tokens)).chain((0..64).map(|slot| 10 + slot)).chain((0..64).map(active)).collect()
        };
        let tables = [
            ("empty", table(30_001, &|_| 0, &|_| 0)),
            ("last slot held", table(30_005, &|slot| if slot == 63 { 30_004 } else { 0 }, &|slot| u32::from(slot == 63))),
            ("first slot free", table(39_998, &|slot| if slot == 0 { 0 } else { 39_935 + slot }, &|slot| u32::from(slot != 0))),
            ("next tokens held", table(39_999, &|slot| [39_999, 30_001, 30_002, 0][slot.min(3) as usize], &|slot| u32::from(slot < 3))),
            ("full", table(30_100, &|slot| 30_001 + slot, &|_| 1)),
        ];
        for (name, words) in &tables {
            for (kind, handler, output) in [(0, HANDLER, OUTPUT), (1, HANDLER, OUTPUT), (0, 0, OUTPUT)] {
                for refused in [0, 0x108, 0x110] {
                    self.put(CALLBACKS, words)?;
                    self.put(OUTPUT, &[7])?;
                    self.call(format!("register, {name}, kind {kind}, handler {handler:#x}, refused {refused:#x}"), 0x725424, &[100, kind, handler, output], Answers { results: vec![(refused, -34)], ..Answers::default() }, Returns::Result)?;
                }
            }
            for token in [0, words[1 + 64], words[1 + 64 + 63], words[1 + 64 + 40], 12_345, u32::MAX] {
                self.put(CALLBACKS, words)?;
                self.call(format!("unregister {token}, {name}"), 0x7256c4, &[token], Answers { core: 1, ..Answers::default() }, Returns::Result)?;
            }
        }
        for slot in [1, 33, 64] {
            self.put(CALLBACKS, &vec![HANDLER; 65])?;
            self.call(format!("dispatch slot {slot}"), 0x72337c, &[slot], Answers::default(), Returns::Nothing)?;
        }
        for residue in [0u32, 0xa5a5_a5a5] {
            self.put(STREAM, &[residue; 4])?;
            self.put(0x41ac9800, &[residue; 0x801])?;
            self.call(format!("start the stream over {residue:#x}"), 0x7262cc, &[], Answers::default(), Returns::Nothing)?;
        }
        Ok(())
    }
}

fn suite(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Suite> {
    let mut suite = Suite { guest: Guest::open(images, role, mutation)?, rows: Vec::new() };
    suite.kernels()?;
    suite.tasks()?;
    suite.semaphores()?;
    suite.areas()?;
    suite.queues()?;
    suite.callbacks()?;
    Ok(suite)
}

#[derive(Serialize)]
struct Row { name: String, stock: Measure, owned: Measure, failed: Vec<&'static str>, first_effects: Option<(Option<Effect>, Option<Effect>)>, first_memory: Option<(u32, Option<u8>, Option<u8>)> }

fn compare(stock: &[Observed], owned: &[Observed]) -> Vec<Row> {
    stock.iter().zip(owned).map(|(stock, owned)| {
        let failed = [("end", stock.ended && owned.ended), ("registers", stock.registers == owned.registers), ("effects", stock.effects == owned.effects), ("memory", stock.memory == owned.memory)]
            .into_iter().filter(|(_, holds)| !holds).map(|(name, _)| name).collect();
        let first_effects = (0..stock.effects.len().max(owned.effects.len())).map(|index| (stock.effects.get(index).cloned(), owned.effects.get(index).cloned())).find(|(stock, owned)| stock != owned);
        let first_memory = stock.memory.keys().chain(owned.memory.keys()).map(|address| (*address, stock.memory.get(address).copied(), owned.memory.get(address).copied())).find(|(_, stock, owned)| stock != owned);
        Row { name: owned.name.clone(), stock: stock.measure.clone(), owned: owned.measure.clone(), failed, first_effects, first_memory }
    }).collect()
}

/// Every fault of the unit's executed words that no row notices, and the words no row executes.
fn faults(images: &Images<'_>, stock: &[Observed], executed: &BTreeSet<u32>) -> (usize, Vec<(Fault, Mutation)>, Vec<u32>) {
    let all = images.unit.sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))));
    let (ran, idle): (Vec<_>, Vec<_>) = all.filter_map(|(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).partition(|(_, mutation)| executed.contains(&mutation.address));
    let survives = |mutation| suite(images, Role::Owned, Some(mutation)).is_ok_and(|mutant| compare(stock, &mutant.rows).iter().all(|row| row.failed.is_empty()));
    let missed = std::thread::scope(|scope| {
        let threads: Vec<_> = ran.chunks(ran.len().div_ceil(4).max(1)).map(|faults| scope.spawn(|| faults.iter().copied().filter(|(_, mutation)| survives(*mutation)).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    (ran.len(), missed, idle.into_iter().map(|(_, mutation)| mutation.address).collect())
}

#[derive(Serialize)]
struct Report { parent: String, unit: String, rows: Vec<Row>, stock_not_run: Vec<u32>, faults: usize, missed: Vec<(Fault, Mutation)>, not_run: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("kernel-objects-oracle: {error}"); ExitCode::from(2) }
    }
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [parent, unit, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (parent, unit_bytes) = (read(parent)?, read(unit)?);
    if parent.len() < IMAGE4.1 as usize { return Err("the parent is too short".into()); }
    let unit = Elf::parse(&unit_bytes)?;
    if let Some((address, _)) = unit.sections.iter().find(|(from, bytes)| !EXTENTS.iter().any(|(start, end)| from >= start && from + bytes.len() as u32 <= *end)) { return Err(format!("the section at {address:#x} leaves the extents")); }
    let images = Images { parent: &parent, unit: &unit };
    let mut stock = suite(&images, Role::Stock, None).map_err(|error| format!("stock: {error}"))?;
    let mut owned = suite(&images, Role::Owned, None).map_err(|error| format!("owned: {error}"))?;
    let rows = compare(&stock.rows, &owned.rows);
    let passed = rows.len() == stock.rows.len() && rows.iter().all(|row| row.failed.is_empty());
    let ran = &stock.guest.state.get_mut().executed;
    let stock_not_run = EXTENTS.iter().flat_map(|(from, to)| (*from..*to).step_by(4)).filter(|address| !ran.contains(address)).collect();
    let (faults, missed, not_run) = if passed { faults(&images, &stock.rows, &owned.guest.state.get_mut().executed) } else { Default::default() };
    let report = Report { parent: sha256(&parent), unit: sha256(&unit_bytes), rows, stock_not_run, faults, missed, not_run, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
