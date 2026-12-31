//! Compares a loader's owned kernel log and mailbox services with stock, one call at a time.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Register, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_xm1::bridge::{read, sha256, write};
use linked_unit::{fault, with_identity, Elf, Fault};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

#[path = "linked_unit.rs"]
mod linked_unit;

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "loader-services-oracle a|b PARENT_FFBOOT UNIT_ELF OUTPUT_JSON";

struct Loader { core: u32, code: (u32, u32), data: u32, extents: [(u32, u32); 3] }
const LOADERS: [Loader; 2] = [
    Loader { core: 0, code: (0x40000, 0x4dae0), data: 0x4dae0, extents: [(0x41320, 0x42420), (0x4aa44, 0x4b38c), (0x4d5bc, 0x4d6c4)] },
    Loader { core: 1, code: (0xd0000, 0xddaa0), data: 0xddaa0, extents: [(0xd1320, 0xd2420), (0xdaa04, 0xdb34c), (0xdd580, 0xdd688)] },
];

const RAM_BYTES: usize = 0x1000000;
impl Loader {
    /// The function loader A has at `address`; from `0x4a000` on loader B's lies 64 bytes lower, and from `0x4d000` on 60.
    const fn entry(&self, address: u32) -> u32 {
        let shorter = match address { 0x4d000.. => 60, 0x4a000.. => 64, _ => 0 };
        address - 0x40000 + self.code.0 - if self.core == 1 { shorter } else { 0 }
    }
}

const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f000f0;
const RETURN: u32 = 0xe12fff1e;
const DEVICES: (u32, usize) = (0xfff90000, 0x2000);
const TIMER_COUNT: u32 = 0xfff91000;
const TIMER_RELOAD: u32 = 0xfff91004;
const SHARED: u32 = 0xa0800;
const TICK: u32 = 0xc0800;
const INDEX: u32 = 0x1e;
const FIRST_REPORT: u32 = 0x24;
const RECORDS: u32 = 0x34;
const CAPACITY: u32 = 0x1ffc;
const TEXT: u32 = 0x200000;
const COPY: u32 = 0x210001;
/// The log's words and own ring, the kernel words the services read, and the mailbox table, from the loader's data.
const HOOK: u32 = 0x167c;
const ENABLED: u32 = 0x177c;
const OWN: u32 = 0x15980;
const NESTING: u32 = 0x6ac4;
const RUNNING: u32 = 0x6c84;
const CURRENT: u32 = 0x6c80;
const TASKS: u32 = 0x1242c;
const TASK_BYTES: u32 = 56;
const OWN_RECORD: u32 = 0x6ae8;
const FIRST_RECORD: u32 = 0x6aec;
const RECORD_BYTES: u32 = 132;
const MAILBOXES: u32 = 0x15154;
const MAILBOX_KINDS: u32 = 0xf68c;

const STUBS: u32 = 0x60000000;
const NOTIFY: u32 = STUBS;
const SET_TASK: u32 = STUBS + 4;
const END: u32 = STUBS + 12;
const STACK: u32 = 0x60008000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Effect { TimerRead(u32), Device { address: u32, value: u32 }, Hook { ring: u32, record: u32, holds: Vec<u32>, index: u32 } }

/// `written` maps each byte stored to since the call to what it held before.
#[derive(Default)]
struct State { entered: usize, lowest: u32, effects: Vec<Effect>, written: BTreeMap<u32, u8>, executed: BTreeSet<u32>, ended: bool, failure: Option<String> }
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

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    if let Err(error) = step(cpu, state, address as u32) { state.failure = Some(error); let _ = cpu.stop(); }
}

fn step(cpu: &dyn Cpu, state: &mut State, pc: u32) -> Result<()> {
    if pc == END { state.ended = true; return cpu.stop(); }
    state.entered += 1;
    state.lowest = state.lowest.min(get(cpu, arm::CORE[13])?);
    if pc == NOTIFY {
        let (ring, record) = (get(cpu, arm::CORE[0])?, get(cpu, arm::CORE[1])?);
        state.effects.push(Effect::Hook { ring, record, holds: words(cpu, record, 4)?, index: words(cpu, SHARED + INDEX - 2, 1)?[0] >> 16 });
    }
    if pc < STUBS { state.executed.insert(pc); }
    Ok(())
}

unsafe fn memory(access: Access, address: u64, bytes: i32, value: i64, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let (cpu, state) = unsafe { (&*context.cpu, &mut *(*context.state).get()) };
    let address = address as u32;
    match (access, address) {
        (Access::Read, TIMER_COUNT | TIMER_RELOAD) => state.effects.push(Effect::TimerRead(address)),
        (Access::Read, _) => {}
        (_, 0xfff80000..) => state.effects.push(Effect::Device { address, value: value as u32 }),
        (_, STUBS..) => {}
        _ => {
            let mut held = [0; 8];
            let held = &mut held[..bytes as usize];
            if let Err(error) = cpu.read_memory(u64::from(address), held) { state.failure = Some(error.to_string()); }
            for (address, byte) in (address & !ALIAS..).zip(held) { state.written.entry(address).or_insert(*byte); }
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
struct Images<'a> { loader: &'static Loader, parent: &'a [u8], unit: &'a Elf }

#[derive(Clone, Serialize)]
struct Measure { instructions: usize, stack: u32 }
/// `memory` holds the bytes a call changed.
struct Observed { name: String, measure: Measure, ended: bool, registers: Vec<u32>, effects: Vec<Effect>, memory: BTreeMap<u32, u8>, checks: Vec<(&'static str, bool)> }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>) -> Result<Self> {
        let loader = images.loader;
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(STUBS), 0x10000, 7)?;
        cpu.map_zeroed(u64::from(DEVICES.0), DEVICES.1, 3)?;
        let at = |address: u32, bytes: &[u8]| cpu.write_memory(u64::from(address), bytes);
        let put = |address: u32, words: &[u32]| at(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        at(loader.code.0, &with_identity(&images.parent[loader.code.0 as usize..loader.code.1 as usize], loader.core))?;
        if role == Role::Owned { for (address, bytes) in &images.unit.sections { at(*address, bytes)?; } }
        put(STUBS, &[RETURN, 0xee0d0f50, RETURN, RETURN])?; // mcr p15, 0, r0, c13, c0, 2
        if let Some(mutation) = mutation { put(mutation.address, &[mutation.word])?; }
        let state = Box::new(UnsafeCell::new(State::default()));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data: *mut c_void = (&raw mut *context).cast();
        unsafe { cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: memory, data, read: true, write: true, range: HookRange::All }])? };
        Ok(Self { cpu, state, _context: context, _ram: ram })
    }
    fn state(&mut self) -> &mut State { self.state.get_mut() }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> { self.put_bytes(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>()) }
    fn put_bytes(&self, address: u32, bytes: &[u8]) -> Result<()> { Ok(self.cpu.write_memory(u64::from(address), bytes)?) }

    fn call(&mut self, entry: u32, arguments: [u32; 4], cpsr: u32) -> Result<Measure> {
        let state = self.state();
        (state.entered, state.lowest, state.ended) = (0, STACK, false);
        (state.effects, state.written) = Default::default();
        set(&*self.cpu, arm::CPSR, cpsr)?;
        for (index, register) in arm::CORE.iter().enumerate().take(13) { set(&*self.cpu, *register, arguments.get(index).copied().unwrap_or(0x1111_1111 * index as u32))?; }
        set(&*self.cpu, arm::CORE[13], STACK)?;
        set(&*self.cpu, arm::CORE[14], END)?;
        let exit = self.cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 60_000_000, instructions: Some(3_000_000) });
        if let Some(failure) = self.state().failure.take() { return Err(failure); }
        if let Err(error) = exit { return Err(format!("{error} at {:#x}", get(&*self.cpu, arm::PC)?)); }
        let state = self.state();
        Ok(Measure { instructions: state.entered, stack: STACK - state.lowest })
    }
}

/// Stores to `unlike` are not compared.
#[derive(Clone, Copy)]
struct Call { entry: u32, arguments: [u32; 4], cpsr: u32, returns: bool, unlike: &'static [(u32, u32)] }

struct Suite<'a> { guest: Guest, images: &'a Images<'a>, role: Role, rows: Vec<Observed> }
const SVC: u32 = 0x13;
const MASKED: u32 = 0x93;

impl Suite<'_> {
    fn at(&self, offset: u32) -> u32 { self.images.loader.data + offset }

    fn row(&mut self, name: String, call: Call, checks: &[(&'static str, u32)]) -> Result<()> {
        let measure = self.guest.call(self.images.loader.entry(call.entry), call.arguments, call.cpsr)?;
        let mut registers: Vec<u32> = (4..12).chain([13]).map(|index| get(&*self.guest.cpu, arm::CORE[index])).collect::<Result<_>>()?;
        registers.push(get(&*self.guest.cpu, arm::CPSR)? & 0xff);
        if call.returns { registers.push(get(&*self.guest.cpu, arm::CORE[0])?); }
        let answer = get(&*self.guest.cpu, arm::CORE[0])?;
        let state = self.guest.state();
        let mut written = std::mem::take(&mut state.written);
        written.retain(|address, _| !call.unlike.iter().any(|(from, to)| (from..to).contains(&address)));
        let (ended, effects) = (state.ended, std::mem::take(&mut state.effects));
        let checks = if self.role == Role::Owned { checks.iter().map(|(name, expected)| (*name, answer == *expected && written.is_empty())).collect() } else { Vec::new() };
        let mut memory = BTreeMap::new();
        for (address, before) in written {
            let mut byte = [0];
            self.guest.cpu.read_memory(u64::from(address), &mut byte)?;
            if byte[0] != before { memory.insert(address, byte[0]); }
        }
        self.rows.push(Observed { name, measure, ended, registers, effects, memory, checks });
        Ok(())
    }

    fn log_call(&mut self, name: String, entry: u32, arguments: [u32; 4], cpsr: u32) -> Result<()> {
        self.row(name, Call { entry, arguments, cpsr, returns: false, unlike: &[] }, &[])
    }

    fn task(&mut self, task: u32) -> Result<()> { self.guest.call(SET_TASK, [task, 0, 0, 0], SVC).map(|_| ()) }

    /// Both rings at `index`, with the record there and the one after it full of residue.
    fn place(&self, index: u32, residue: u32) -> Result<()> {
        for ring in [self.at(OWN), SHARED] {
            self.guest.put(ring + INDEX - 2, &[index << 16 | CAPACITY])?;
            self.guest.put(ring + RECORDS + 16 * index, &[residue; 8])?;
            self.guest.put(ring + RECORDS, &[residue; 4])?;
        }
        Ok(())
    }

    fn log(&mut self) -> Result<()> {
        let primary = self.images.loader.core == 0;
        self.guest.put(TICK, &[0x0123_4567])?;
        self.guest.put(TIMER_COUNT, &[0x0001_2345, 0x0003_0d3f])?;
        for residue in [0xa5a5_a5a5u32, 0xffff_ffff] {
            for ring in [self.at(OWN), SHARED] { self.guest.put(ring, &[residue; 0x7ffd])?; }
            // Stock also fills its filter tables, which nothing else writes.
            const TABLES: [&[(u32, u32)]; 2] = [&[(0x4f15c + 4, 0x4f25c), (0x4f260, 0x4f8b4)], &[(0xdf11c + 4, 0xdf21c), (0xdf220, 0xdf874)]];
            let unlike = TABLES[self.images.loader.core as usize];
            self.row(format!("start over {residue:#x}"), Call { entry: 0x41354, arguments: [0; 4], cpsr: SVC, returns: false, unlike }, &[])?;
        }
        self.log_call("start, phase 1".into(), 0x41354, [1, 0, 0, 0], SVC)?;
        if primary { self.log_call("set the hook".into(), 0x41548, [NOTIFY, 0, 0, 0], SVC)?; }
        self.guest.put(self.at(CURRENT), &[(self.at(TASKS) | ALIAS) + 6 * TASK_BYTES])?;
        for (index, task, cpsr) in [(0, 0, SVC), (1, 7, SVC), (5, 119, MASKED), (CAPACITY - 2, 0x8000_0007, SVC), (CAPACITY - 1, 0x1ff, MASKED), (CAPACITY, 3, SVC)] {
            self.task(task)?;
            let case = format!("index {index:#x}, task {task:#x}, status {cpsr:#x}");
            for nesting in [0, 1] {
                self.guest.put(self.at(NESTING), &[nesting])?;
                self.place(index, 0xa5a5_a5a5)?;
                self.log_call(format!("exception, {case}, nesting {nesting}"), 0x41668, [0x1f4, 0x1234_5678, 0, 0], cpsr)?;
            }
            self.guest.put(self.at(NESTING), &[0])?;
            self.place(index, 0xa5a5_a5a5)?;
            self.log_call(format!("note, {case}"), 0x415a0, [0x102, 0x1_8003, 0xdead_beef, 0], cpsr)?;
            if !primary { continue; }
            for (name, entry, arguments) in [("trace", 0x41c8c, [9, 0x1234_5678, 0x4_5678, 0x9_abcd]), ("pair", 0x4208c, [0x1111_2222, 0x3333_4444, 5, 6]), ("other pair", 0x422d8, [0x5555_6666, 0x7777_8888, 5, 6])] {
                self.place(index, 0xa5a5_a5a5)?;
                self.log_call(format!("{name}, {case}"), entry, arguments, cpsr)?;
            }
            for first in [0, 0x55] {
                self.place(index, 0xa5a5_a5a5)?;
                self.guest.put(SHARED + FIRST_REPORT, &[first, 0, 0, 0])?;
                self.log_call(format!("report, {case}, first {first:#x}"), 0x41a34, [27, 0x1_0029, 0xffff_ffd6, 0], cpsr)?;
            }
        }
        self.guest.put(self.at(NESTING), &[1])?;
        self.place(9, 0xa5a5_a5a5)?;
        self.log_call("exception 6 from the interrupt entry, no handler".into(), 0x41668, [6, 0x0072_4f08, 0, 0], 0x92 | 0x40)?;
        self.guest.put(self.at(NESTING), &[0])?;
        if !primary { return self.disabled(&[(0x41668, [2, 3, 0, 0]), (0x415a0, [1, 2, 3, 0])]); }
        self.task(7)?;
        for service in [0, 1, 2, 78, 79, 80, 0x100] {
            self.place(9, 0)?;
            self.guest.put(SHARED + FIRST_REPORT, &[0; 4])?;
            self.log_call(format!("report of service {service}"), 0x41a34, [service, 1, 2, 0], SVC)?;
        }
        for (length, name) in [(0, ""), (1, "x"), (7, "sevench"), (8, "eightchr"), (13, "thirteen char"), (14, "fourteen chars"), (15, "fifteen charact"), (20, "twenty characters ab")] {
            self.guest.put_bytes(TEXT + 1, format!("{name}\0behind the end").as_bytes())?;
            self.place(9, 0)?;
            self.log_call(format!("text of {length}"), 0x41f70, [TEXT + 1, 0, 0, 0], SVC)?;
            self.place(9, 0)?;
            let record = SHARED + RECORDS + 16 * 9;
            // Stock's record holds stack bytes behind the end of a short name.
            let unlike: &'static [(u32, u32)] = match length { 0 => &[(SHARED + RECORDS + 152, SHARED + RECORDS + 160)], 1 => &[(SHARED + RECORDS + 154, SHARED + RECORDS + 160)], _ => &[] };
            self.guest.state().effects.clear();
            if length < 7 { self.guest.put(self.at(HOOK), &[0])?; }
            self.row(format!("name of {length}"), Call { entry: 0x42188, arguments: [TEXT + 1, 0, 0, 0], cpsr: SVC, returns: false, unlike }, &[])?;
            self.guest.put(self.at(HOOK), &[NOTIFY])?;
            if self.role == Role::Owned && length < 7 {
                let mut expected = [0; 8];
                expected[..name.len()].copy_from_slice(name.as_bytes());
                let mut held = [0; 8];
                self.guest.cpu.read_memory(u64::from(record + 8), &mut held)?;
                self.rows.last_mut().unwrap().checks.push(("zeros behind the name", held == expected));
            }
        }
        for on in [0, 2, 0xffff_ffff] {
            self.log_call(format!("enable with {on:#x}"), 0x423f4, [on, 0, 0, 0], SVC)?;
        }
        self.disabled(&[(0x41668, [2, 3, 0, 0]), (0x415a0, [1, 2, 3, 0]), (0x41c8c, [1, 2, 3, 4]), (0x4208c, [1, 2, 0, 0]), (0x422d8, [1, 2, 0, 0]), (0x41a34, [27, 2, 3, 0]), (0x41f70, [TEXT + 1, 0, 0, 0]), (0x42188, [TEXT + 1, 0, 0, 0])])?;
        self.log_call("enable".into(), 0x423f4, [1, 0, 0, 0], SVC)?;
        self.log_call("take the hook away".into(), 0x41548, [0; 4], SVC)?;
        self.log_call("pair without a hook".into(), 0x4208c, [1, 2, 0, 0], SVC)?;
        let ring: Vec<u8> = (0..0x1fff4u32).map(|byte| (byte.wrapping_mul(0x9e37_79b1) >> 24) as u8).collect();
        self.guest.put_bytes(SHARED, &ring)?;
        self.guest.put_bytes(COPY - 1, &vec![0x5a; 0x20000])?;
        self.log_call("copy the shared ring".into(), 0x423d4, [COPY, 0, 0, 0], SVC)
    }

    /// The report entry copies the record at the index when it is off, which a cleared record leaves without effect.
    fn disabled(&mut self, calls: &[(u32, [u32; 4])]) -> Result<()> {
        self.guest.put(self.at(ENABLED), &[0])?;
        self.place(9, 0)?;
        self.guest.put(SHARED + FIRST_REPORT, &[0; 4])?;
        for (entry, arguments) in calls {
            for cpsr in [SVC, MASKED] {
                const HEADER: &[(u32, u32)] = &[(SHARED + FIRST_REPORT, SHARED + FIRST_REPORT + 16)];
                let unlike = if *entry == 0x41a34 { HEADER } else { &[] };
                self.row(format!("{entry:#x} while off, status {cpsr:#x}"), Call { entry: *entry, arguments: *arguments, cpsr, returns: false, unlike }, &[])?;
                if words(&*self.guest.cpu, SHARED + FIRST_REPORT, 4)? != [0; 4] { return Err("a report while off left the header changed".into()); }
            }
        }
        Ok(())
    }

    /// Loader A's table as `0x4a9bc` leaves it, for both loaders' records.
    fn mailboxes(&mut self) -> Result<()> {
        let (own, table) = (self.at(FIRST_RECORD), self.at(MAILBOXES));
        self.guest.put(self.at(OWN_RECORD), &[(own + RECORD_BYTES * self.images.loader.core) | ALIAS])?;
        for record in 0..2 { self.guest.put(own + RECORD_BYTES * record + 0x64, &[table | ALIAS, 1])?; }
        self.guest.put(table, &[table | ALIAS, table | ALIAS, self.at(MAILBOX_KINDS) | ALIAS, 0])?;
        self.guest.put(self.at(MAILBOX_KINDS), &[0; 3])?;
        for (nesting, running, cpsr) in [(0, 0x40060000, SVC), (1, 0x40060000, SVC), (0, 0, SVC), (0, 0x40060000, MASKED), (0, 0x40060000, 0x1f)] {
            self.guest.put(self.at(NESTING), &[nesting])?;
            self.guest.put(self.at(RUNNING), &[running])?;
            for id in [1, 0, 2, 8, 41, 0xffff, 0x8001, 0x1_0001, 0x1_0002, 0x1_0029, 0x2_0001, 0x2_0000, 0x3_0001, 0xffff_0001, 0x8000_0001, 0x7fff_0001] {
                for (name, entry) in [("send", 0x4aa44), ("receive", 0x4ad48), ("poll", 0x4af9c)] {
                    self.row(format!("{name} {id:#x}, nesting {nesting}, running {running:#x}, status {cpsr:#x}"), Call { entry, arguments: [id, TEXT, 0, 0], cpsr, returns: true, unlike: &[] }, &[])?;
                }
                for wait in [0, 50, 0xffff_ffff, 0xffff_fffe, 0x8000_0000] {
                    self.row(format!("receive {id:#x} for {wait:#x}, nesting {nesting}, running {running:#x}, status {cpsr:#x}"), Call { entry: 0x4b0e4, arguments: [id, TEXT, wait, 0], cpsr, returns: true, unlike: &[] }, &[])?;
                }
            }
        }
        // Stock empties the mailbox, or the words behind it for 8 and 41.
        const fn emptied(data: u32, slot: u32) -> [(u32, u32); 2] {
            let (kinds, table) = (data + MAILBOX_KINDS + 12 * slot, data + MAILBOXES + 20 * slot);
            [(kinds, kinds + 12), (table, table + 20)]
        }
        const fn emptied_by(loader: usize) -> [[(u32, u32); 2]; 3] {
            [emptied(LOADERS[loader].data, 0), emptied(LOADERS[loader].data, 7), emptied(LOADERS[loader].data, 40)]
        }
        const EMPTIED: [[[(u32, u32); 2]; 3]; 2] = [emptied_by(0), emptied_by(1)];
        let core = self.images.loader.core;
        let [first, eighth, forty_first] = &EMPTIED[core as usize];
        let own_kernel = (core + 1) << 16;
        for (id, unlike) in [(1, first), (own_kernel | 1, first), (8, eighth), (own_kernel | 8, eighth), (41, forty_first), (own_kernel | 41, forty_first)] {
            self.row(format!("delete {id:#x}"), Call { entry: 0x4d654, arguments: [id, 0, 0, 0], cpsr: SVC, returns: true, unlike }, &[("0 and no store", 0)])?;
        }
        Ok(())
    }
}

/// The owned create stops at its own `svc #0x57544e`, with unit 0x27.
fn create_halts(images: &Images<'_>) -> Result<bool> {
    let mut guest = Guest::open(images, Role::Owned, None)?;
    let stopped = guest.call(images.loader.entry(0x4d5bc), [1, TEXT, 0, 0], SVC).is_err();
    let pc = get(&*guest.cpu, arm::PC)?;
    Ok(stopped && get(&*guest.cpu, arm::CORE[0])? == 0x27 && words(&*guest.cpu, pc - 4, 2)?.contains(&0xef57544e) && guest.state().written.is_empty())
}

fn suite<'a>(images: &'a Images<'a>, role: Role, mutation: Option<Mutation>) -> Result<Suite<'a>> {
    let mut suite = Suite { guest: Guest::open(images, role, mutation)?, images, role, rows: Vec::new() };
    suite.log()?;
    suite.mailboxes()?;
    Ok(suite)
}

#[derive(Serialize)]
struct Row { name: String, stock: Measure, owned: Measure, equal: bool, failed: Vec<&'static str>, first_effects: Option<(Option<Effect>, Option<Effect>)>, first_memory: Option<(u32, Option<u8>, Option<u8>)> }

fn compare(stock: &[Observed], owned: &[Observed]) -> Vec<Row> {
    stock.iter().zip(owned).map(|(stock, owned)| {
        let timed = |effects: &[Effect]| effects.iter().filter(|effect| !matches!(effect, Effect::TimerRead(_))).cloned().collect::<Vec<_>>();
        let failed: Vec<_> = [("end", stock.ended && owned.ended), ("registers", stock.registers == owned.registers), ("effects", timed(&stock.effects) == timed(&owned.effects)),
            ("timer reads", stock.effects.len() == owned.effects.len() && stock.effects.iter().zip(&owned.effects).all(|(stock, owned)| stock == owned)), ("memory", stock.memory == owned.memory)]
            .iter().chain(&owned.checks).filter(|(_, holds)| !holds).map(|(name, _)| *name).collect();
        let first_effects = (0..stock.effects.len().max(owned.effects.len())).map(|index| (stock.effects.get(index).cloned(), owned.effects.get(index).cloned())).find(|(stock, owned)| stock != owned);
        let first_memory = stock.memory.keys().chain(owned.memory.keys()).map(|address| (*address, stock.memory.get(address).copied(), owned.memory.get(address).copied())).find(|(_, stock, owned)| stock != owned);
        Row { name: owned.name.clone(), stock: stock.measure.clone(), owned: owned.measure.clone(), equal: failed.is_empty(), failed, first_effects, first_memory }
    }).collect()
}

/// Every fault of the unit's executed words that no row notices, and the words no row executes.
fn faults(images: &Images<'_>, stock: &[Observed], executed: &BTreeSet<u32>) -> (usize, Vec<(Fault, Mutation)>, Vec<u32>) {
    let all: Vec<(u32, u32)> = images.unit.sections.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).filter(|(_, word)| *word != UNDEFINED).collect();
    let (ran, idle): (Vec<_>, Vec<_>) = all.into_iter().filter_map(|(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).partition(|(_, mutation)| executed.contains(&mutation.address));
    let survives = |mutation| suite(images, Role::Owned, Some(mutation)).is_ok_and(|mutant| compare(stock, &mutant.rows).iter().all(|row| row.equal));
    let missed = std::thread::scope(|scope| {
        let threads: Vec<_> = ran.chunks(ran.len().div_ceil(4).max(1)).map(|faults| scope.spawn(|| faults.iter().copied().filter(|(_, mutation)| survives(*mutation)).collect::<Vec<_>>())).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    (ran.len(), missed, idle.into_iter().map(|(_, mutation)| mutation.address).collect())
}

#[derive(Serialize)]
struct Report { parent: String, unit: String, rows: Vec<Row>, create_halts: bool, faults: usize, missed: Vec<(Fault, Mutation)>, not_run: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("loader-services-oracle: {error}"); ExitCode::from(2) }
    }
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [which, parent, unit, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let loader = match which.to_str() { Some("a") => &LOADERS[0], Some("b") => &LOADERS[1], _ => return Err(USAGE.into()) };
    let (parent, unit_bytes) = (read(parent)?, read(unit)?);
    if parent.len() < loader.code.1 as usize { return Err("the parent is too short".into()); }
    let unit = Elf::parse(&unit_bytes)?;
    let placed: Vec<_> = unit.sections.iter().map(|(from, bytes)| (*from, from + bytes.len() as u32)).collect();
    if placed != loader.extents { return Err(format!("the unit's sections are {placed:x?}")); }
    let images = Images { loader, parent: &parent, unit: &unit };
    let stock = suite(&images, Role::Stock, None).map_err(|error| format!("stock: {error}"))?;
    let owned = suite(&images, Role::Owned, None).map_err(|error| format!("owned: {error}"))?;
    let rows = compare(&stock.rows, &owned.rows);
    let create_halts = create_halts(&images)?;
    let passed = create_halts && rows.len() == stock.rows.len() && rows.iter().all(|row| row.equal);
    let executed = unsafe { &(*owned.guest.state.get()).executed };
    let (faults, missed, not_run) = if passed { faults(&images, &stock.rows, executed) } else { Default::default() };
    let report = Report { parent: sha256(&parent), unit: sha256(&unit_bytes), rows, create_halts, faults, missed, not_run, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
