//! Runs `//replacement/develop:develop-image` alone, with a device that never completes: each operation must end without a
//! result, mark its device as silent and not start it again. And with a register driver that answers 1: the still processor's
//! operation must be refused.
use fujimod_emulator_cpu::{Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::Elf, replay::{get, put, set, words}};
use serde::Serialize;
use std::{cell::RefCell, collections::BTreeMap, ffi::c_void, path::PathBuf, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "silent-devices-replay IMAGE4 IMAGE5 LINK_ELF OUTPUT_JSON";
const IMAGE4: u32 = 0x61c400;
const IMAGE5: u32 = 0xbf1a00;
const RAM_BYTES: usize = 0x2000000;
const REGISTERS: u32 = 0xfff00000;
/// The bits by which each device tells the end of its reset.
const READY: u32 = 0x1_0001;
const END: u32 = 0x60000000;
const MEMORY: u32 = 0x60001000;
const STACK: u32 = 0x60020000;
const RETURN: u32 = 0xe12fff1e;
const TIMED_OUT: i32 = -50;
const TASK: u32 = 0x45;

struct Trial { device: &'static str, silent: usize, operation: &'static str, start: &'static str, arguments: &'static [u32], stack: &'static [u32], memory: &'static [(u32, &'static [u32])] }
const SOURCE: u32 = MEMORY;
const TARGET: u32 = MEMORY + 0x20;
const REQUEST: u32 = MEMORY + 0x40;
const LIST: u32 = MEMORY + 0x100;
const PLANE_A: [u32; 7] = [0, 0x180_0000, 5120, 80, 64, 64, 0];
const PLANE_B: [u32; 7] = [0, 0x182_0000, 6400, 80, 64, 64, 0];
const PLANES: (u32, &[u32]) = (SOURCE, &PLANE_A);
const OTHER: (u32, &[u32]) = (TARGET, &PLANE_B);
/// The parameters are made up, each as the operation's own checks want it.
const TRIALS: [Trial; 6] = [
    Trial { device: "copy", silent: 3, operation: "copy_configuration", start: "copy_start", arguments: &[0, REQUEST, SOURCE, TARGET], stack: &[], memory: &[PLANES, OTHER, (REQUEST, &[0])] },
    Trial { device: "crop", silent: 4, operation: "process_crop", start: "crop_begin", arguments: &[0, REQUEST, SOURCE, TARGET], stack: &[], memory: &[PLANES, (TARGET, &[0, 0x182_0000, 6400, 80, 32, 32, 0]), (REQUEST, &[0, 0, 0, 32, 0, 0, 1, 64, 16, 16, 64, 32, 32, 32])] },
    Trial { device: "scale", silent: 5, operation: "scale_configuration", start: "scale_start", arguments: &[0, REQUEST, SOURCE, TARGET], stack: &[], memory: &[PLANES, OTHER, (REQUEST, &[0, LIST]), (LIST, &[65536, 0, 0, 0, 0, 0, 65536, 0, 0, 0, 0, 0, 0, 0])] },
    Trial { device: "strips", silent: 6, operation: "operate", start: "geometry_begin", arguments: &[0, REQUEST, LIST, 2], stack: &[TARGET], memory: &[PLANES, OTHER, (REQUEST, &[7, 0, 0, LIST + 0x40, 0, 0, 0]), (LIST, &[SOURCE, SOURCE, 0, 0, 0]), (LIST + 0x40, &[64; 16])] },
    Trial { device: "resampler", silent: 2, operation: "motion_cost_hardware", start: "resample_start", arguments: &[REQUEST, 4, 0, LIST], stack: &[], memory: &[(REQUEST, &[100]), (LIST, &[80, 80, 16, 16, 16, 8, 100, 100, 0x180_0000, 0x182_0000, 0, 0, 0, 0, 0, 8, 1, 8, 0])] },
    Trial { device: "conversion", silent: 7, operation: "motion_primary", start: "conversion_begin", arguments: &[0x190_0000, LIST, 0x184_0000, 1], stack: &[], memory: &[(0x190_04b4, &[0x1a]), PLANES, (LIST, &[SOURCE, SOURCE, SOURCE])] },
];

/// The still processor's setters of parameters, each with those of its drivers that answer.
const SETTERS: [(&str, &[u32]); 2] = [
    ("xm1_pipeline_sensor_configure_filters", &[0x689298, 0x6893f4, 0x68949c, 0x689604, 0x6899fc, 0x689fe8, 0x68ae24]),
    ("xm1_pipeline_sensor_configure_runtime_filters", &[0x68b858, 0x68bab0, 0x68bd4c]),
];
/// Where a request names its parameters.
const PARAMETERS: std::ops::Range<u32> = 0xc4..0xec;
const PARAMETER_BYTES: u32 = 0x180_0000;
/// Of the still processor, whether its operation is refused.
const REFUSED: u32 = 24;

#[derive(Default)]
struct State { refusing: u32, answered: bool, registers: BTreeMap<u32, u32>, waited: Vec<(u32, i32)>, started: usize, begin: u32, wait: u32, task: u32, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: *const RefCell<State> }

unsafe fn parts<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a RefCell<State>) {
    let context = unsafe { &*data.cast::<Context>() };
    unsafe { (&*context.cpu, &*context.state) }
}
unsafe fn load(offset: u64, _: u32, data: *mut c_void) -> u64 { u64::from(unsafe { parts(data) }.1.borrow().registers.get(&(offset as u32 & !3)).copied().unwrap_or(0) | READY) }
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) { unsafe { parts(data) }.1.borrow_mut().registers.insert(offset as u32 & !3, value as u32); }
unsafe fn stock(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state) = unsafe { parts(data) };
    let mut state = state.borrow_mut();
    let address = address as u32;
    let answered = if address == state.begin { state.started += 1; Ok(()) } else if address == state.wait {
        get(cpu, arm::CORE[0]).and_then(|mask| get(cpu, arm::CORE[2]).map(|limit| state.waited.push((mask, limit as i32)))).and_then(|()| set(cpu, arm::CORE[0], TIMED_OUT as u32))
    } else {
        let refuses = address == state.refusing;
        state.answered |= refuses;
        set(cpu, arm::CORE[0], if address == state.task { TASK } else { refuses.into() })
    };
    if let Err(error) = answered { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}

/// A jump of the link to stock's code: `movw r12`, `movt r12`, `bx r12`.
fn stock_entry(code: &[u32]) -> Option<u32> {
    let [low, high, 0xe12fff1c] = *code else { return None };
    let half = |word: u32| word >> 4 & 0xf000 | word & 0xfff;
    (low & 0xfff0_f000 == 0xe300_c000 && high & 0xfff0_f000 == 0xe340_c000).then(|| half(high) << 16 | half(low))
}

#[derive(Serialize)]
struct Row { device: &'static str, waits: Vec<(u32, i32)>, results: [Option<u32>; 2], starts: [usize; 2], silent: [u32; 11], holds: bool, stopped_at: Option<String> }

/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest { cpu: Box<dyn Cpu>, state: Box<RefCell<State>>, _context: Box<Context>, _ram: Backing }

fn symbol(elf: &Elf, name: &str) -> Result<u32> { elf.symbols.get(name).copied().ok_or(format!("no symbol {name}")) }
fn operation(elf: &Elf, name: &str) -> Result<u32> { symbol(elf, &format!("xm1_pipeline_image_{name}")) }

fn open(images: [&[u8]; 2], elf: &Elf, start: &str) -> Result<Guest> {
    let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
    let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
    unsafe { cpu.map_backing(0, RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? };
    cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
    // The uncached addresses of the same memory.
    unsafe { cpu.map_backing(0x4000_0000, RAM_BYTES, 7, NonNull::new(ram.as_ptr()).ok_or("null RAM")?)? };
    cpu.write_memory(u64::from(IMAGE4), images[0])?;
    cpu.write_memory(u64::from(IMAGE5), images[1])?;
    let mut entries = Vec::new();
    for (address, bytes) in &elf.sections {
        cpu.write_memory(u64::from(*address), bytes)?;
        let code: Vec<u32> = bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
        entries.extend(code.windows(3).filter_map(stock_entry));
    }
    entries.sort_unstable();
    entries.dedup();
    let wait = operation(elf, "wait_all")?;
    let task = operation(elf, "current_task")?;
    let begin = operation(elf, start)?;
    let state = Box::new(RefCell::new(State { wait, task, begin, ..State::default() }));
    let mut context = Box::new(Context { cpu: &raw const *cpu, state: &raw const *state });
    let data = (&raw mut *context).cast();
    unsafe { cpu.map_mmio(u64::from(REGISTERS), 0x100000, Mmio { read: load, write: store, data })? };
    for at in entries.into_iter().chain([begin, wait, task]) {
        unsafe { cpu.install_hook(Hook::Instruction { callback: stock, data, range: HookRange::Inclusive { begin: u64::from(at), end: u64::from(at) } })? };
        put(&*cpu, at, &[RETURN])?;
    }
    Ok(Guest { cpu, state, _context: context, _ram: ram })
}

#[derive(Serialize)]
struct Refusal { driver: u32, answered: bool, refused: u32, holds: bool }
/// Each driver answers 1 in turn; with none of them the operation stays admitted.
fn refusals(images: [&[u8]; 2], elf: &Elf) -> Result<Vec<Refusal>> {
    let mut rows = Vec::new();
    for (setter, drivers) in SETTERS {
        for &driver in [0].iter().chain(drivers) {
            let guest = open(images, elf, "copy_start")?;
            let cpu = &*guest.cpu;
            guest.state.borrow_mut().refusing = driver;
            for at in PARAMETERS.step_by(4) { put(cpu, REQUEST + at, &[PARAMETER_BYTES])?; }
            for (register, value) in arm::CORE.iter().zip([REQUEST, LIST]) { set(cpu, *register, value)?; }
            set(cpu, arm::CPSR, 0x13)?;
            set(cpu, arm::CORE[13], STACK)?;
            set(cpu, arm::CORE[14], END)?;
            cpu.run(Run { begin: u64::from(symbol(elf, setter)?), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(3_000_000) }).map_err(|error| format!("{setter}: {error:?}"))?;
            let refused = words(cpu, symbol(elf, "xm1_develop_reset_records")? + REFUSED, 4)?[0];
            let answered = guest.state.borrow().answered;
            let ended = get(cpu, arm::CORE[15])? == END;
            rows.push(Refusal { driver, answered, refused, holds: ended && answered == (driver != 0) && refused == u32::from(driver != 0) });
        }
    }
    Ok(rows)
}

fn trial(images: [&[u8]; 2], elf: &Elf, trial: &Trial) -> Result<Row> {
    let Guest { cpu, state, _context, _ram } = open(images, elf, trial.start)?;
    let silent = symbol(elf, "xm1_develop_silent_devices")?;
    let (mut results, mut starts, mut stopped_at) = ([None; 2], [0; 2], None);
    for turn in 0..2 {
        for (address, words) in trial.memory { put(&*cpu, *address, words)?; }
        set(&*cpu, arm::CPSR, 0x13)?;
        for (register, value) in arm::CORE.iter().zip(trial.arguments) { set(&*cpu, *register, *value)?; }
        put(&*cpu, STACK, trial.stack)?;
        set(&*cpu, arm::CORE[13], STACK)?;
        set(&*cpu, arm::CORE[14], END)?;
        state.borrow_mut().started = 0;
        let run = cpu.run(Run { begin: u64::from(operation(elf, trial.operation)?), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(3_000_000) });
        if let Some(failure) = state.borrow_mut().failure.take() { return Err(failure); }
        let at = get(&*cpu, arm::CORE[15])?;
        starts[turn] = state.borrow().started;
        if run.is_err() || at != END { stopped_at = Some(format!("{at:#x}: {run:?}")); break; }
        results[turn] = Some(get(&*cpu, arm::CORE[0])?);
    }
    let silent: [u32; 11] = words(&*cpu, silent, 44)?.try_into().map_err(|_| "silent devices")?;
    let waits = std::mem::take(&mut state.borrow_mut().waited);
    let only_this = silent.iter().enumerate().all(|(at, &word)| word == u32::from(at == trial.silent));
    let holds = stopped_at.is_none() && only_this && starts == [1, 0] && waits.len() == 1 && waits[0].1 == 5000;
    drop(cpu);
    Ok(Row { device: trial.device, waits, results, starts, silent, holds, stopped_at })
}

#[derive(Serialize)]
struct Report { link: String, rows: Vec<Row>, refusals: Vec<Refusal> }
fn report() -> Result<bool> {
    let [image4, image5, link, output]: [String; 4] = std::env::args().skip(1).collect::<Vec<_>>().try_into().map_err(|_| USAGE)?;
    let images = [read(&PathBuf::from(image4))?, read(&PathBuf::from(image5))?];
    let bytes = read(&PathBuf::from(link))?;
    let elf = Elf::parse(&bytes)?;
    let rows = TRIALS.iter().map(|one| trial([&images[0], &images[1]], &elf, one)).collect::<Result<Vec<_>>>()?;
    for row in &rows { println!("{}: {}, starts {:?}, results {:?}, waits {:?}{}", row.device, if row.holds { "holds" } else { "FAILS" }, row.starts, row.results, row.waits, row.stopped_at.as_ref().map_or(String::new(), |at| format!(", stopped at {at}"))); }
    let refusals = refusals([&images[0], &images[1]], &elf)?;
    println!("drivers that refuse: {} of {} rows hold", refusals.iter().filter(|row| row.holds).count(), refusals.len());
    let holds = rows.iter().all(|row| row.holds) && refusals.iter().all(|row| row.holds);
    write(&PathBuf::from(output), &serde_json::to_vec_pretty(&Report { link: sha256(&bytes), rows, refusals }).map_err(|error| error.to_string())?)?;
    Ok(holds)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => { eprintln!("silent-devices-replay: {error}"); ExitCode::FAILURE }
    }
}
