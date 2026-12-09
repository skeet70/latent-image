//! Diagnostic record of CPU stores into SPI channel 0's register block `[0xfff84000, 0xfff84040)`, written by every
//! machine when `XM1_SPI0_STORE_LOG` names a directory: one `spi0-stores-PID-N.jsonl` per machine, a line per store
//! with the storing core, register offset, width, value, pc, lr, sp and cpsr, the word in that core's kernel
//! running-task cell (`0x40054760`, `0x400e4720`) and the machine instruction counts bounding the run window that made
//! it. The hook only reads processor registers and RAM; it changes no guest or device state.
use fujimod_emulator::session::Session;
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookId, HookRange, Register, arm};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::{cell::RefCell, ffi::c_void, rc::Rc};

const BLOCK: u32 = 0xfff8_4000;
const BLOCK_BYTES: u32 = 0x40;
const RUNNING_TASK: [u32; 2] = [0x4005_4760, 0x400e_4720];

static MACHINES: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Store {
    pub core: usize,
    pub offset: u32,
    pub size: u32,
    pub value: u64,
    pub pc: u32,
    pub lr: u32,
    pub sp: u32,
    pub cpsr: u32,
    pub running_task: u32,
}

#[derive(Serialize)]
struct Line<'a> {
    sequence: u64,
    #[serde(flatten)]
    store: &'a Store,
    /// Machine instructions (all cores) when the window that made the store began and ended.
    window: [u64; 2],
}

#[derive(Default)]
struct State { stores: Vec<Store>, failure: Option<String> }

struct Context { cpu: *const dyn Cpu, core: usize, state: Rc<RefCell<State>> }

impl Context {
    fn register(&self, register: arm::Register) -> Result<u32, String> {
        let mut bytes = [0; 4];
        if unsafe { &*self.cpu }.read_register(Register::Arm32(register), &mut bytes)? != 4 {
            return Err("SPI0 store log register width differs".into());
        }
        Ok(u32::from_le_bytes(bytes))
    }

    fn store(&self, address: u64, size: i32, value: i64) -> Result<Store, String> {
        let size = u32::try_from(size).ok().filter(|size| (1..=8).contains(size)).ok_or("SPI0 store width differs")?;
        let offset = u32::try_from(address).ok().and_then(|address| address.checked_sub(BLOCK))
            .filter(|offset| *offset < BLOCK_BYTES).ok_or("SPI0 store hook reported an address outside the block")?;
        let cpu = unsafe { &*self.cpu };
        // The processor's instruction entry names the last observed instruction, not this store.
        let pc = self.register(arm::Register::R(15))?;
        let mut task = [0; 4];
        cpu.read_memory(u64::from(RUNNING_TASK[self.core]), &mut task)?;
        Ok(Store {
            core: self.core, offset, size, value: value as u64 & (u64::MAX >> (64 - 8 * size)), pc,
            lr: self.register(arm::Register::R(14))?, sp: self.register(arm::Register::R(13))?,
            cpsr: self.register(arm::Register::Cpsr)?, running_task: u32::from_le_bytes(task),
        })
    }
}

unsafe fn stored(_access: Access, address: u64, size: i32, value: i64, data: *mut c_void) {
    // The boxed context outlives its installed hook.
    let context = unsafe { &*data.cast::<Context>() };
    let result = context.store(address, size, value);
    let mut state = context.state.borrow_mut();
    match result {
        Ok(store) => state.stores.push(store),
        Err(error) => { state.failure.get_or_insert(error); }
    }
}

pub struct Collector {
    state: Rc<RefCell<State>>,
    contexts: Vec<Box<Context>>,
    hooks: Vec<(usize, HookId)>,
    path: PathBuf,
    sequence: u64,
    window_start: u64,
}

fn instructions(session: &Session) -> u64 { session.board.instruction_counts().iter().sum() }

impl Collector {
    pub(crate) fn from_environment(session: &Session) -> Result<Option<Self>, String> {
        let Some(directory) = std::env::var_os("XM1_SPI0_STORE_LOG") else { return Ok(None) };
        let index = MACHINES.fetch_add(1, Ordering::Relaxed);
        std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", Path::new(&directory).display()))?;
        Self::begin(session, Path::new(&directory).join(format!("spi0-stores-{}-{index}.jsonl", std::process::id()))).map(Some)
    }

    pub(crate) fn begin(session: &Session, path: PathBuf) -> Result<Self, String> {
        std::fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut collector = Self { state: Rc::default(), contexts: Vec::new(), hooks: Vec::new(), path, sequence: 0,
            window_start: instructions(session) };
        collector.rearm(session)?;
        Ok(collector)
    }

    pub(crate) fn disarm(&mut self, session: &Session) -> Result<(), String> {
        while let Some(&(core, hook)) = self.hooks.last() {
            session.board.cpu(core)?.remove_hook(hook)?;
            self.hooks.pop();
        }
        self.contexts.clear();
        Ok(())
    }

    pub(crate) fn rearm(&mut self, session: &Session) -> Result<(), String> {
        let cores = session.board.instruction_counts().len();
        if cores > RUNNING_TASK.len() { return Err("SPI0 store log names running-task cells for two cores".into()) }
        for core in 0..cores {
            let cpu = session.board.cpu(core)?;
            // The CPU outlives the hook, which disarm removes.
            let pointer = unsafe { std::mem::transmute::<*const (dyn Cpu + '_), *const dyn Cpu>(cpu as *const dyn Cpu) };
            let context = Box::new(Context { cpu: pointer, core, state: self.state.clone() });
            let data = (&*context as *const Context).cast_mut().cast();
            self.contexts.push(context);
            let range = HookRange::Inclusive { begin: u64::from(BLOCK), end: u64::from(BLOCK + BLOCK_BYTES - 1) };
            match unsafe { cpu.install_hook(Hook::Memory { callback: stored, data, read: false, write: true, range }) } {
                Ok(hook) => self.hooks.push((core, hook)),
                Err(error) => { self.disarm(session)?; return Err(error) }
            }
        }
        Ok(())
    }

    pub(crate) fn begin_advance(&mut self, session: &Session) { self.window_start = instructions(session); }

    /// Appends the stores made since the last collection, also after a window that stopped the machine.
    pub(crate) fn collect(&mut self, session: &Session) -> Result<(), String> {
        let (stores, failure) = {
            let mut state = self.state.borrow_mut();
            (std::mem::take(&mut state.stores), state.failure.take())
        };
        let window = [self.window_start, instructions(session)];
        let mut lines = Vec::new();
        for store in &stores {
            serde_json::to_writer(&mut lines, &Line { sequence: self.sequence, store, window }).map_err(|error| error.to_string())?;
            lines.push(b'\n');
            self.sequence += 1;
        }
        if !lines.is_empty() {
            std::fs::OpenOptions::new().append(true).open(&self.path)
                .and_then(|mut file| file.write_all(&lines)).map_err(|error| format!("{}: {error}", self.path.display()))?;
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{RunOutcome, tests::machine_with_code};

    const CODE: u32 = 0x0010_0000;

    #[test]
    fn stores_into_the_block_are_logged_with_their_registers_and_reads_are_not() {
        let mut machine = machine_with_code(&[0xeaff_fffe]);
        let directory = std::env::temp_dir().join(format!("spi0-store-log-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("stores.jsonl");
        let mut collector = Collector::begin(&machine.session, path.clone()).unwrap();
        // movw r0, #0x4000; movt r0, #0xfff8; mov r1, #0xc0; str r1, [r0]; mov r1, #0x30; str r1, [r0, #4]; ldr r2, [r0]
        let code = [0xe3040000u32, 0xe34f0ff8, 0xe3a010c0, 0xe5801000, 0xe3a01030, 0xe5801004, 0xe5902000];
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
        machine.session.board.write_physical(u64::from(CODE), &bytes).unwrap();
        machine.session.board.write_physical(u64::from(RUNNING_TASK[0] - 0x4000_0000), &0x4005_ff0cu32.to_le_bytes()).unwrap();
        machine.session.board.write_register(0, Register::Pc, u64::from(CODE)).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(13)), 0x00a4_bab0).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(14)), 0x0069_e4fc).unwrap();
        collector.begin_advance(&machine.session);
        assert_eq!(machine.run(code.len() as u64), RunOutcome::Completed);
        collector.collect(&machine.session).unwrap();
        collector.disarm(&machine.session).unwrap();
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path).unwrap().lines()
            .map(|line| serde_json::from_str(line).unwrap()).collect();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(lines.len(), 2);
        for (line, (sequence, offset, value, pc)) in lines.iter().zip([(0, 0, 0xc0, CODE + 12), (1, 4, 0x30, CODE + 20)]) {
            assert_eq!(line["sequence"], sequence);
            assert_eq!(line["core"], 0);
            assert_eq!(line["offset"], offset);
            assert_eq!(line["size"], 4);
            assert_eq!(line["value"], value);
            assert_eq!(line["pc"], pc);
            assert_eq!(line["lr"], 0x0069_e4fc);
            assert_eq!(line["sp"], 0x00a4_bab0);
            assert_eq!(line["running_task"], 0x4005_ff0c);
            assert!(line["window"][0].as_u64().unwrap() < line["window"][1].as_u64().unwrap());
        }
    }
}
