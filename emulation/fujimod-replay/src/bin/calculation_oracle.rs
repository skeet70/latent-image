//! Compares the owned calculation messages with stock, message by message, over a parent image's bytes. Everything the
//! handlers call is stock's own code, except the cache clean and the trace, which only record their arguments.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::files::{read, sha256, write};
use fujimod_replay::linked_unit::{fault, Elf, Fault};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::BTreeSet, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};


type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "calculation-oracle PARENT_FFBOOT IMAGE5 FLICKER_ELF FLOOR_ELF OUTPUT_JSON";

const IMAGE5: u32 = 0xbf1a00;
const EXTENTS: [(u32, u32); 3] = [(0xf4977c, 0xf497d0), (0xf7e624, 0xf7fb04), (0xfb1ee4, 0xfb236c)];
const FLICKER: u32 = 0xf49384;
const FLICKER_START: u32 = 0xf7f104;
const FLOOR: u32 = 0xf4977c;

const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const UNDEFINED: u32 = 0xe7f0def0;
const RETURN: u32 = 0xe12fff1e;

/// The task's receive buffer: header, length, payload address, payload.
const MESSAGE: u32 = 0x16c2374;
const STATE: (u32, u32) = (0x16d5554, 0x16d6058);
const BANK: u32 = 0x1acd800;
const BANK_WORD: u32 = 0x96ca50;
const CLEAN: u32 = 0x740e3c;
const TRACE: u32 = 0x72872c;
/// Where stock's division by zero ends.
const FATAL_STOP: u32 = 0x43604;

const STATISTICS: u32 = 0x5ff0_0000;
const STUBS: u32 = 0x6000_0000;
const CALLBACK: u32 = STUBS;
const RECORDERS: [u32; 2] = [STUBS + 0x40, STUBS + 0x80];
const END: u32 = STUBS + 0xc0;
const LOG: u32 = STUBS + 0x1000;
const STACK: u32 = STUBS + 0x8000;
const LIMIT: usize = 2_000_000;

#[derive(Clone, Copy)]
enum Arguments { One, Two, Pointer }
/// Stores its arguments at the log entry, or the word its argument points to, then counts.
fn recorder(entry: u32, arguments: Arguments) -> Vec<u32> {
    let mut code = vec![0xe59f2000];
    code.extend(match arguments {
        Arguments::One => vec![0xe5820000],
        Arguments::Two => vec![0xe5820000, 0xe5821004],
        Arguments::Pointer => vec![0xe5903000, 0xe5823008],
    });
    code.extend([0xe592300c, 0xe2833001, 0xe582300c, RETURN, entry]);
    code[0] |= 4 * (code.len() as u32 - 3);
    code
}

/// A settings and light source for the cases, the same for both roles.
struct Dice(u64);
impl Dice {
    fn word(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, end: u32) -> u32 { self.word() % end }
    fn once_in(&mut self, chances: u32) -> bool { self.below(chances) == 0 }
    fn of<T: Copy>(&mut self, choices: &[T]) -> T { choices[self.below(choices.len() as u32) as usize] }
}

struct Seen { written: Vec<(u32, u32)>, executed: BTreeSet<u32>, lowest: u32, instructions: u64, longest: u64 }
struct Context { cpu: *const dyn Cpu, seen: UnsafeCell<Seen> }
/// The CPU drops first: its hooks and mapping point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, context: Box<Context>, _ram: Backing }

unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let context = unsafe { &*data.cast::<Context>() };
    let seen = unsafe { &mut *context.seen.get() };
    seen.executed.insert(address as u32);
    seen.instructions += 1;
    let mut bytes = [0; 4];
    if unsafe { &*context.cpu }.read_register(arm::CORE[13], &mut bytes).is_ok() { seen.lowest = seen.lowest.min(u32::from_le_bytes(bytes)); }
}
unsafe fn store(_: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let seen = unsafe { &mut *(*data.cast::<Context>()).seen.get() };
    let (from, to) = (address as u32 & !ALIAS, (address as u32 & !ALIAS) + bytes as u32);
    match seen.written.last_mut() {
        Some(last) if last.0 <= from && to <= last.1 => {}
        Some(last) if last.1 == from => last.1 = to,
        _ => seen.written.push((from, to)),
    }
}

struct Images<'a> { parent: &'a [u8], units: [&'a Elf; 2] }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Stock, Owned }
#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }

/// What a message leaves behind: each recorder's arguments, word and count, and stock's state.
#[derive(Clone, PartialEq, Eq)]
struct Left { returned: bool, logs: [[u32; 4]; 3], state: Vec<u8> }

impl Guest {
    fn open(images: &Images<'_>, role: Role, mutation: Option<Mutation>, observed: bool) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(STATISTICS), 0x100000, 3)?;
        cpu.map_zeroed(u64::from(STUBS), 0x10000, 7)?;
        let context = Box::new(Context { cpu: &raw const *cpu, seen: UnsafeCell::new(Seen { written: Vec::new(), executed: BTreeSet::new(), lowest: STACK, instructions: 0, longest: 0 }) });
        let guest = Self { cpu, context, _ram: ram };
        guest.bytes(0, images.parent)?;
        if role == Role::Owned {
            for (from, to) in EXTENTS { guest.put(from, &vec![UNDEFINED; ((to - from) / 4) as usize])?; }
            for (address, bytes) in images.units.iter().flat_map(|unit| &unit.sections) { guest.bytes(*address, bytes)?; }
        }
        if let Some(mutation) = mutation { guest.put(mutation.address, &[mutation.word])?; }
        guest.put(BANK_WORD, &[BANK | ALIAS])?;
        guest.put(CALLBACK, &recorder(LOG, Arguments::Two))?;
        guest.put(CALLBACK + 0x100, &recorder(LOG, Arguments::Pointer))?;
        for (index, (entry, code, arguments)) in [(CLEAN, RECORDERS[0], Arguments::Two), (TRACE, RECORDERS[1], Arguments::One)].into_iter().enumerate() {
            guest.put(code, &recorder(LOG + 16 * (index as u32 + 1), arguments))?;
            // `ldr pc, [pc, #-4]`
            guest.put(entry, &[0xe51ff004, code])?;
        }
        guest.put(FATAL_STOP, &[0xeafffffe])?;
        guest.put(END, &[0xeafffffe])?;
        if observed {
            let data: *mut c_void = (&raw const *guest.context).cast_mut().cast();
            unsafe { guest.cpu.install_hooks(&[Hook::Instruction { callback: instruction, data, range: HookRange::All }, Hook::Memory { callback: store, data, read: false, write: true, range: HookRange::All }])? };
        }
        Ok(guest)
    }
    fn bytes(&self, address: u32, bytes: &[u8]) -> Result<()> { Ok(self.cpu.write_memory(u64::from(address), bytes)?) }
    fn put(&self, address: u32, words: &[u32]) -> Result<()> { self.bytes(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>()) }
    fn words<const N: usize>(&self, address: u32) -> Result<[u32; N]> {
        let mut bytes = vec![0; 4 * N];
        self.cpu.read_memory(u64::from(address), &mut bytes)?;
        Ok(std::array::from_fn(|index| u32::from_le_bytes(bytes[4 * index..4 * index + 4].try_into().unwrap())))
    }
    fn call(&self, entry: u32) -> Result<Left> {
        self.put(LOG, &[0; 12])?;
        unsafe { (*self.context.seen.get()).instructions = 0; }
        self.cpu.write_register(arm::CPSR, &0x13u32.to_le_bytes())?;
        for (register, value) in [(13, STACK), (14, END)] { self.cpu.write_register(arm::CORE[register], &value.to_le_bytes())?; }
        let exit = self.cpu.run(Run { begin: u64::from(entry), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(LIMIT) });
        let seen = unsafe { &mut *self.context.seen.get() };
        if exit.is_ok() && seen.instructions < LIMIT as u64 { seen.longest = seen.longest.max(seen.instructions); }
        let mut pc = [0; 4];
        self.cpu.read_register(arm::PC, &mut pc)?;
        let mut state = vec![0; (STATE.1 - STATE.0) as usize];
        self.cpu.read_memory(u64::from(STATE.0), &mut state)?;
        Ok(Left { returned: exit.is_ok() && u32::from_le_bytes(pc) == END, logs: [self.words(LOG)?, self.words(LOG + 16)?, self.words(LOG + 32)?], state })
    }
    fn message(&self, entry: u32, operation: u32, payload: &[u32]) -> Result<Left> {
        self.put(MESSAGE, &[&[0x2c2b_0000 | operation, 4 * payload.len() as u32, MESSAGE + 12], payload].concat())?;
        self.call(entry)
    }
}

/// Runs the cases and hands each message's result to `take`, which ends the run by answering false.
type Take<'a> = &'a mut dyn FnMut(String, Left) -> bool;

/// The detector's settings on a camera on 25 October, from byte `0x11400`.
const SEEN_SETTINGS: [u8; 15] = [1, 0, 0, 10, 160, 30, 10, 35, 10, 2, 13, 6, 9, 5, 3];

fn flicker(guest: &Guest, seed: u64, frames: u32, take: Take<'_>) -> Result<bool> {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
    let mut settings = SEEN_SETTINGS;
    if seed % 4 != 0 {
        settings[0] = u8::from(!dice.once_in(12));
        settings[1] = dice.below(3) as u8;
        if dice.once_in(8) { settings[2] = dice.below(7) as u8; }
        settings[3] = 1 + dice.below(3) as u8;
        for index in 6..9 { settings[index] = dice.below(12) as u8; }
        for index in 9..13 { settings[index] = dice.below(18) as u8; }
        settings[13] = dice.below(7) as u8;
        settings[14] = dice.below(6) as u8;
    }
    guest.bytes(BANK + 0x11400, &settings)?;
    // Every timing byte: a history of period times repeats stays below stock's hundred entries.
    let longest = if seed % 5 == 0 { 10 } else { 5 };
    guest.bytes(BANK + 0x11440, &(0..0x300).map(|_| dice.below(longest) as u8).collect::<Vec<_>>())?;
    guest.put(STATE.0, &vec![0; ((STATE.1 - STATE.0) / 4) as usize])?;
    guest.put(STATISTICS, &vec![0; 1024])?;
    let left = guest.call(FLICKER_START)?;
    if !take(format!("stream {seed}, start"), left) { return Ok(false); }
    let (mut mode, mut rate, mut level) = (dice.of(&[0, 1, 2, 3, 6, 10, 20, 27]), dice.below(6), 310 + dice.below(1200));
    let (period, quiet) = (2 + dice.below(8), dice.once_in(5));
    for frame in 0..frames {
        if dice.once_in(60) { mode = dice.below(31); }
        if dice.once_in(60) { rate = dice.below(6); }
        if dice.once_in(20) { level = dice.of(&[0, 300, 301, 500, 505, 1599, 1600, 0x7fff, 0x8001, 800]); }
        let light: Vec<u32> = (0..1024).map(|word: u32| {
            let (row, colour) = (word % 256 / 16, word / 256);
            let wave = if quiet { 0 } else { (frame + row) % period * 4000 };
            (50_000 + wave + dice.below(if seed % 3 == 0 { 9000 } else { 3 })) << (colour * 3 * u32::from(seed % 7 == 0))
        }).collect();
        guest.put(STATISTICS, &light)?;
        let reference = dice.of(&[0, 0, 7]);
        let request = [dice.word(), mode, dice.word() << 16 | (level + reference) & 0xffff, dice.word(), dice.word() & 0xffff_ff00 | rate, dice.word(), dice.word(), dice.word(),
            reference, STATISTICS, 4096, dice.word(), dice.below(6), dice.of(&[0, 3, 4, 3, 4, 5]), dice.word(), dice.word(),
            u32::from(dice.once_in(50)), dice.word(), u32::from(dice.once_in(15)), if dice.once_in(40) { 0 } else { CALLBACK }];
        if !take(format!("stream {seed}, frame {frame}"), guest.message(FLICKER, 0x3c0c, &request)?) { return Ok(false); }
    }
    Ok(true)
}

fn floor(guest: &Guest, seed: u64, take: Take<'_>) -> Result<bool> {
    let mut dice = Dice(0xd1b5_4a32_d192_ed03 ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
    guest.bytes(BANK + 0xa8, &[0])?;
    guest.put(BANK + 0xce48, &[if dice.once_in(3) { u32::MAX } else { dice.word() }, dice.word()])?;
    let columns: Vec<u8> = (0..9).map(|column| column * 20 + dice.below(20) as u8).collect();
    guest.bytes(BANK + 0x3e4400, &(0..110).map(|_| dice.below(256) as u8).chain(columns).collect::<Vec<_>>())?;
    let darkest = dice.of(&[1, 1000, 100_000, 10_000_000]);
    guest.put(STATISTICS, &(0..1024).map(|_| darkest + dice.below(darkest * 3)).collect::<Vec<_>>())?;
    let calibration = |dice: &mut Dice| dice.of(&[-300, -1, 0, 1, 99, 100, 101, 199, 200, 250, 999, 1100, 1500, 0x7fff]) as u32 & 0xffff;
    let extent = if dice.once_in(40) { [0, 20] } else { [16 + dice.below(400), 16 + dice.below(200)] };
    let request = [if dice.once_in(30) { 0 } else { CALLBACK + 0x100 }, dice.below(50), dice.word() << 16 | dice.below(4), STATISTICS, dice.word(), dice.word(), dice.word(),
        extent[0], extent[1], dice.word(), dice.word(), dice.below(220), dice.below(8), calibration(&mut dice) | calibration(&mut dice) << 16, 0];
    let left = guest.message(FLOOR, 0x3c0e, &request)?;
    Ok(take(format!("capture {seed}"), left))
}

const STREAMS: u64 = 60;
const FRAMES: u32 = 90;
const CAPTURES: u64 = 600;

fn cases(guest: &Guest, streams: u64, captures: u64, take: Take<'_>) -> Result<()> {
    for seed in 0..captures { if !floor(guest, seed, take)? { return Ok(()); } }
    for seed in 0..streams { if !flicker(guest, seed, FRAMES, take)? { return Ok(()); } }
    Ok(())
}

#[derive(Serialize)]
struct Difference { name: String, fields: Vec<&'static str>, first_state: Option<u32> }

fn difference(name: String, stock: &Left, owned: &Left) -> Option<Difference> {
    let fields: Vec<_> = [("returned", stock.returned == owned.returned), ("callback", stock.logs[0] == owned.logs[0]), ("clean", stock.logs[1] == owned.logs[1]), ("trace", stock.logs[2] == owned.logs[2]),
        ("state", stock.state == owned.state)].into_iter().filter(|(_, same)| !same).map(|(field, _)| field).collect();
    let first_state = stock.state.iter().zip(&owned.state).position(|(stock, owned)| stock != owned).map(|at| STATE.0 + at as u32);
    (!fields.is_empty()).then_some(Difference { name, fields, first_state })
}

/// The answers the cases reached: the detector's statuses, and how many floors were raised by an offset or limited.
#[derive(Default, Serialize)]
struct Reached { statuses: [u32; 6], without_callback: u32, stopped: u32, floors: BTreeSet<u32> }

#[derive(Serialize)]
struct Report { parent: String, flicker: String, floor: String, messages: usize, reached: Reached, differences: Vec<Difference>, strays: Vec<(u32, u32)>, stack: [u32; 2], most_instructions: [u64; 2], faults: usize, missed: Vec<(Fault, Mutation)>, unexecuted: Vec<u32>, stock_unexecuted: Vec<u32>, passed: bool }

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("calculation-oracle: {error}"); ExitCode::from(2) }
    }
}

fn report() -> Result<bool> {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [parent, image5, flicker, floor, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let (parent, image5, flicker, floor) = (read(parent)?, read(image5)?, read(flicker)?, read(floor)?);
    for (from, to) in EXTENTS {
        if parent.get(from as usize..to as usize) != image5.get((from - IMAGE5) as usize..(to - IMAGE5) as usize) { return Err(format!("the parent is not stock at {from:#x}")); }
    }
    let units = [Elf::parse(&flicker)?, Elf::parse(&floor)?];
    for (at, bytes) in units.iter().flat_map(|unit| &unit.sections) {
        if !EXTENTS.iter().any(|(start, end)| start <= at && at + bytes.len() as u32 <= *end) { return Err(format!("a unit leaves its extents at {at:#x}")); }
    }
    let images = Images { parent: &parent, units: [&units[0], &units[1]] };
    let mut stock = Vec::new();
    let guest = Guest::open(&images, Role::Stock, None, true)?;
    cases(&guest, STREAMS, CAPTURES, &mut |name, left| { stock.push((name, left)); true })?;
    let deepest = |guest: &Guest| STACK - unsafe { &*guest.context.seen.get() }.lowest;
    let stock_stack = deepest(&guest);
    let stock_longest = unsafe { &*guest.context.seen.get() }.longest;
    let owned = Guest::open(&images, Role::Owned, None, true)?;
    let (mut differences, mut index, mut reached) = (Vec::new(), 0, Reached::default());
    cases(&owned, STREAMS, CAPTURES, &mut |name, left| {
        let (_, before) = &stock[index];
        index += 1;
        let [first, second, word, count] = before.logs[0];
        if !before.returned { reached.stopped += 1; }
        else if count == 0 { reached.without_callback += u32::from(!name.ends_with("start")); }
        else if name.starts_with("capture") { reached.floors.insert(word); }
        else if (first, second) == (0, 0x16d5c4c) {
            let status = u32::from_le_bytes(before.state[0x6f8..0x6fc].try_into().unwrap());
            if let Some(times) = reached.statuses.get_mut(status as usize) { *times += 1; }
        }
        if let Some(difference) = difference(name, before, &left) { differences.push(difference); }
        differences.len() < 20
    })?;
    let seen = unsafe { &*owned.context.seen.get() };
    let own = |from: u32, to: u32| (STATE.0..STATE.1).contains(&from) && to <= STATE.1 || (STUBS & !ALIAS..(STUBS & !ALIAS) + 0x10000).contains(&from);
    let strays: BTreeSet<_> = seen.written.iter().copied().filter(|(from, to)| !own(*from, *to)).collect();
    let code: Vec<(u32, u32)> = units.iter().flat_map(|unit| &unit.sections)
        .flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap())))).collect();
    let trials: Vec<_> = code.iter().filter(|(address, _)| seen.executed.contains(address))
        .filter_map(|&(address, word)| fault(word).map(|(fault, word)| (fault, Mutation { address, word }))).collect();
    let survives = |mutation| -> Result<bool> {
        let guest = Guest::open(&images, Role::Owned, Some(mutation), false)?;
        let (mut index, mut same) = (0, true);
        cases(&guest, STREAMS, CAPTURES, &mut |_, left| { same = stock[index].1 == left; index += 1; same })?;
        Ok(same)
    };
    let share = trials.len().div_ceil(std::thread::available_parallelism().map_or(1, |count| count.get().min(8))).max(1);
    let missed: Vec<_> = std::thread::scope(|scope| {
        let survives = &survives;
        let threads: Vec<_> = trials.chunks(share).map(|trials| scope.spawn(move || -> Result<Vec<_>> {
            let mut missed = Vec::new();
            for trial in trials { if survives(trial.1)? { missed.push(*trial); } }
            Ok(missed)
        })).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Result<Vec<_>>>()
    })?.concat();
    let unexecuted = code.iter().filter(|(address, word)| !seen.executed.contains(address) && fault(*word).is_some()).map(|(address, _)| *address).collect();
    let stock_executed = unsafe { &(*guest.context.seen.get()).executed };
    let stock_unexecuted = EXTENTS.iter().flat_map(|&(from, to)| (from..to).step_by(4)).filter(|address| !stock_executed.contains(address)).collect();
    let passed = differences.is_empty() && strays.is_empty() && index == stock.len();
    let report = Report { parent: sha256(&parent), flicker: sha256(&flicker), floor: sha256(&floor), messages: index, reached, differences, strays: strays.into_iter().collect(),
        stack: [stock_stack, deepest(&owned)], most_instructions: [stock_longest, seen.longest], faults: trials.len(), missed, unexecuted, stock_unexecuted, passed };
    write(output, &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(passed)
}
