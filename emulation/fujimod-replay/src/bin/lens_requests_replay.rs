//! Runs each request to the lens beside stock's builder and compares the whole message to the link's task.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Model, Run, arm};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, replay::{UNDEFINED, fault, get, on_threads, put, sections, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet}, ffi::c_void, path::PathBuf, process::ExitCode};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "lens-requests-replay IMAGE4 ELF OUTPUT_JSON";

const IMAGE4: u32 = 0x61c400;
const RAM_BYTES: usize = 0x1000000;
const END: u32 = 0x60000000;
const STACK: u32 = 0x60010000;
const ARGUMENT: u32 = 0x60012000;
const RETURN: u32 = 0xe12fff1e;
const CURRENT_TASK: u32 = 0x723cb8;
const SEND: u32 = 0x72503c;
const LOG: u32 = 0x726658;
const LINK_TASK: u32 = 0x62;
/// The lens's description: `+0x5e` and `+0x5f` are its program's version.
const VERSION: u32 = 0x93c544 + 0x5c;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape { Plain, Argument, TwoCallers }
/// Entry, end of stock's builder, request, how it is called.
const BUILDERS: [(u32, u32, u16, Shape); 38] = {
    use Shape::{Argument, Plain, TwoCallers};
    [
        (0x6b9f30, 0x6b9ffc, 0x725c, Argument), (0x6ba3d8, 0x6ba44c, 0x7254, Argument), (0x6ba44c, 0x6ba4c0, 0x7252, Argument), (0x6ba648, 0x6ba6d4, 0x7202, Plain),
        (0x6bad28, 0x6badc8, 0x7246, Argument), (0x6bb128, 0x6bb1c8, 0x7240, Argument), (0x6bb53c, 0x6bb5c8, 0x723a, Plain), (0x6bbdc0, 0x6bbe60, 0x722e, Argument),
        (0x6bbe60, 0x6bbf00, 0x722d, Argument), (0x6bbfa0, 0x6bc050, 0x722b, Argument), (0x6bc050, 0x6bc0f8, 0x722a, Argument), (0x6bc0f8, 0x6bc184, 0x7229, Plain),
        (0x6bc184, 0x6bc224, 0x7228, Argument), (0x6bc538, 0x6bc61c, 0x7222, Argument), (0x6bc61c, 0x6bc6a8, 0x7221, Plain), (0x6bc798, 0x6bc838, 0x721f, Argument),
        (0x6bc838, 0x6bc8d8, 0x721e, Argument), (0x6bc8d8, 0x6bca18, 0x721d, Argument), (0x6bca18, 0x6bcaa4, 0x721a, Plain), (0x6bcb44, 0x6bcbec, 0x7218, Argument),
        (0x6bcbec, 0x6bcc78, 0x7217, Plain), (0x6bcc78, 0x6bcd04, 0x7216, Plain), (0x6bcd04, 0x6bcd90, 0x7215, Plain), (0x6bcd90, 0x6bce18, 0x7214, Plain),
        (0x6bceb8, 0x6bcf44, 0x7212, Plain), (0x6bcf44, 0x6bcfd0, 0x7211, Plain), (0x6bcfd0, 0x6bd088, 0x7210, Argument), (0x6bd088, 0x6bd140, 0x720f, Argument),
        (0x6bd140, 0x6bd1f8, 0x720e, Argument), (0x6bd1f8, 0x6bd2a8, 0x720d, Argument), (0x6bd2a8, 0x6bd334, 0x720c, Plain), (0x6bd45c, 0x6bd4e8, 0x7209, Plain),
        (0x6bd4e8, 0x6bd5b4, 0x7208, Argument), (0x6bd5b4, 0x6bd680, 0x7207, Argument), (0x6bd680, 0x6bd71c, 0x7206, Plain), (0x6bd71c, 0x6bd7b8, 0x7205, Plain),
        (0x6bd8d0, 0x6bd934, 0x7201, Plain), (0x6bd934, 0x6bd9a0, 0x7200, TwoCallers),
    ]
};
/// Two builders that ours refuses, and the room of five that only stock's lens data called.
const TAKEN: [(u32, u32); 3] = [(0x6bafa0, 0x6bb128), (0x6ba1b4, 0x6ba3d8), (0x6bb9e8, 0x6bbb14)];
fn owned_ranges() -> Vec<(u32, u32)> { BUILDERS.iter().map(|(start, end, ..)| (*start, *end)).chain(TAKEN).collect() }

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }
}

struct State { posts: Vec<Vec<u32>>, finished: bool, executed: BTreeSet<u32>, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const UnsafeCell<State> }
/// The CPU drops first: its hooks point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<UnsafeCell<State>>, _context: Box<Context> }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &mut *(*context.state).get()) }
}
unsafe fn trace(address: u64, _: u32, data: *mut c_void) { unsafe { parts(data) }.1.executed.insert(address as u32); }
unsafe fn stub(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let served = match address as u32 {
        END => { state.finished = true; cpu.stop() }
        CURRENT_TASK => set(cpu, arm::CORE[0], 0x32),
        LOG => Ok(()),
        _ => posted(cpu, state),
    };
    if let Err(error) = served { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}
/// The message without what stock leaves of its stack: words past the last command, and the second of a close.
fn posted(cpu: &dyn Cpu, state: &mut State) -> Result<()> {
    let header = words(cpu, get(cpu, arm::CORE[1])?, 12)?;
    if header[1] % 4 != 0 || header[1] > 0x30 { return Err(format!("posts {header:x?}")); }
    let mut payload = words(cpu, header[2], header[1] as usize)?;
    if header[1] == 0x30 {
        let count = payload[11] & 0xff;
        payload[11] = count;
        for word in payload.iter_mut().take(11).skip(1 + count as usize) { *word = 0; }
    } else if header[0] & 0xffff == 0x7201 { payload[1] = 0; }
    state.posts.push([&[get(cpu, arm::CORE[0])?, header[0], header[1]], &payload[..]].concat());
    set(cpu, arm::CORE[0], 0)
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32 }
#[derive(Clone, Debug)]
struct Call { builder: usize, argument: Vec<u32>, version: u32 }

impl Guest {
    fn open(stock: &[u8], owned: Option<&[(u32, Vec<u8>)]>, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        cpu.map_zeroed(0, RAM_BYTES, 7)?;
        cpu.map_zeroed(u64::from(END), 0x20000, 7)?;
        let state = Box::new(UnsafeCell::new(State { posts: Vec::new(), finished: false, executed: BTreeSet::new(), failure: None }));
        let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
        let data = (&raw mut *context).cast();
        cpu.write_memory(u64::from(IMAGE4), stock)?;
        if let Some(sections) = owned {
            for (start, end) in owned_ranges() { put(&*cpu, start, &vec![UNDEFINED; ((end - start) / 4) as usize])?; }
            for (address, bytes) in sections { cpu.write_memory(u64::from(*address), bytes)?; }
            if mutation.is_none() {
                let range = HookRange::Inclusive { begin: 0x6b9f30, end: 0x6bd99f };
                unsafe { cpu.install_hook(Hook::Instruction { callback: trace, data, range })? };
            }
        }
        for at in [CURRENT_TASK, SEND, LOG, END] {
            put(&*cpu, at, &[RETURN])?;
            unsafe { cpu.install_hook(Hook::Instruction { callback: stub, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
        }
        if let Some(Mutation { address, word }) = mutation { put(&*cpu, address, &[word])?; }
        Ok(Self { cpu, state, _context: context })
    }
    fn call(&mut self, call: &Call) -> Result<Vec<Vec<u32>>> {
        let cpu = &*self.cpu;
        let (entry, _, _, shape) = BUILDERS[call.builder];
        // The stack holds the same everywhere, so that a word of it in a message shows.
        put(cpu, STACK - 0x400, &vec![0xa5a5_a5a5; 0x100])?;
        put(cpu, VERSION, &[call.version])?;
        put(cpu, ARGUMENT, &call.argument)?;
        let arguments = match shape { Shape::Plain => [0x1234_5678, 0], Shape::TwoCallers => [0x1234_5678, 0x2345_6789], _ => [ARGUMENT, 0x1234_5678] };
        for (register, value) in [0, 1, 13, 14].into_iter().zip([arguments[0], arguments[1], STACK, END]) { set(cpu, arm::CORE[register], value)?; }
        set(cpu, arm::CPSR, 0x13)?;
        let state = self.state.get_mut();
        (state.finished, state.posts) = (false, Vec::new());
        let exit = cpu.run(Run { begin: u64::from(entry), until: None, watchdog_us: 0, instructions: Some(5000) });
        let state = self.state.get_mut();
        if let Some(failure) = state.failure.take() { return Err(failure); }
        exit.map_err(|error| error.to_string())?;
        if !state.finished { return Err("does not return".into()); }
        Ok(std::mem::take(&mut state.posts))
    }
}

fn call(index: usize) -> Call {
    let mut random = Random((index as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let builder = index % BUILDERS.len();
    let argument: Vec<u32> = (0..4).map(|_| random.next() as u32).collect();
    let version = if random.next() % 2 == 0 { random.next() as u32 } else { [0x9901, 0x0002, 0x0102, 0x9f01][random.next() as usize % 4] << 16 };
    Call { builder, argument, version }
}

#[derive(Default, Serialize)]
struct Report { image4: String, elf: String, calls: usize, posted: BTreeMap<String, usize>, not_posted: Vec<String>, failures: Vec<String>, executed: usize, faults: usize, missed: Vec<Mutation>, passed: bool }
const CALLS: usize = 38 * 400;

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image4, elf, output] = arguments.as_slice() else { return Err(USAGE.into()) };
    let stock = read(&PathBuf::from(image4))?;
    let elf = read(&PathBuf::from(elf))?;
    let owned = sections(&elf, &owned_ranges())?;
    let mut report = Report { image4: sha256(&stock), elf: sha256(&elf), calls: CALLS, ..Report::default() };
    let mut guest = Guest::open(&stock, None, None)?;
    let calls: Vec<(Call, Vec<Vec<u32>>)> = (0..CALLS).map(|index| { let call = call(index); let posts = guest.call(&call).map_err(|error| format!("stock: {error} in {call:x?}"))?; Ok((call, posts)) }).collect::<Result<_>>()?;
    for (_, posts) in &calls { for post in posts { *report.posted.entry(format!("{:x} to {:x}", post[1] & 0xffff, post[0])).or_default() += 1; } }
    report.not_posted = BUILDERS.iter().map(|(_, _, request, _)| format!("{request:x} to {LINK_TASK:x}")).filter(|name| report.posted.get(name) != Some(&(CALLS / BUILDERS.len()))).collect();
    let mut unchanged = Guest::open(&stock, Some(&owned), None)?;
    for (call, posts) in &calls {
        match unchanged.call(call) {
            Ok(ours) if ours == *posts => {}
            ours => report.failures.push(format!("{:x}: {call:x?}: {ours:x?}, not {posts:x?}", BUILDERS[call.builder].2)),
        }
    }
    let executed = std::mem::take(&mut unchanged.state.get_mut().executed);
    report.executed = executed.len();
    report.passed = report.failures.is_empty() && report.not_posted.is_empty();
    if report.passed {
        let faults: Vec<Mutation> = owned.iter().flat_map(|(base, bytes)| bytes.chunks_exact(4).enumerate().map(move |(index, word)| (base + 4 * index as u32, u32::from_le_bytes(word.try_into().unwrap()))))
            .filter(|(address, _)| executed.contains(address)).filter_map(|(address, word)| fault(word).map(|word| Mutation { address, word })).collect();
        report.faults = faults.len();
        report.missed = on_threads(faults.len(), |index| -> Result<Option<Mutation>> {
            let mut guest = Guest::open(&stock, Some(&owned), Some(faults[index]))?;
            for (call, posts) in &calls { if guest.call(call).as_ref() != Ok(posts) { return Ok(None); } }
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
        Err(error) => { eprintln!("lens-requests-replay: {error}"); ExitCode::from(2) }
    }
}
