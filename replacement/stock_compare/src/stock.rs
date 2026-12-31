//! Stock functions in Unicorn, over a copy of the camera's memory.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::mem::ManuallyDrop;
use std::rc::Rc;

type ReadDevice = unsafe extern "C" fn(*mut c_void, u64, c_uint, *mut c_void) -> u64;
type WriteDevice = unsafe extern "C" fn(*mut c_void, u64, c_uint, u64, *mut c_void);

#[link(name = "unicorn")]
unsafe extern "C" {
    fn uc_open(architecture: c_int, mode: c_int, engine: *mut *mut c_void) -> c_int;
    fn uc_close(engine: *mut c_void) -> c_int;
    fn uc_mem_map(engine: *mut c_void, address: u64, size: usize, permissions: u32) -> c_int;
    fn uc_mem_map_ptr(engine: *mut c_void, address: u64, size: usize, permissions: u32, memory: *mut c_void) -> c_int;
    fn uc_mmio_map(
        engine: *mut c_void,
        address: u64,
        size: usize,
        read: Option<ReadDevice>,
        read_data: *mut c_void,
        write: Option<WriteDevice>,
        write_data: *mut c_void,
    ) -> c_int;
    fn uc_mem_write(engine: *mut c_void, address: u64, bytes: *const c_void, size: usize) -> c_int;
    fn uc_mem_read(engine: *mut c_void, address: u64, bytes: *mut c_void, size: usize) -> c_int;
    fn uc_reg_write(engine: *mut c_void, register: c_int, value: *const c_void) -> c_int;
    fn uc_reg_read(engine: *mut c_void, register: c_int, value: *mut c_void) -> c_int;
    fn uc_emu_start(engine: *mut c_void, begin: u64, until: u64, microseconds: u64, instructions: usize) -> c_int;
    fn uc_hook_add(engine: *mut c_void, hook: *mut usize, kind: c_int, callback: *const c_void, data: *mut c_void, begin: u64, end: u64, ...) -> c_int;
    fn uc_strerror(error: c_int) -> *const c_char;
}

const ARM: c_int = 1;
const LR: c_int = 10;
const PC: c_int = 11;
const SP: c_int = 12;
const R0: c_int = 66;
const HOOK_CODE: c_int = 4;

/// Reaching it ends a call.
pub(crate) const RETURN: u32 = 0x03ff_fff0;
const STACK: u32 = 0x701f_0000;
const MOST_INSTRUCTIONS: usize = 40_000_000;

const PAGE: u32 = 0x1000;
const UNCACHED: u32 = 0x4000_0000;

#[derive(Debug)]
pub struct Fault(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceWrite {
    pub address: u32,
    pub value: u32,
}

/// Registers that keep what is written to them.
#[derive(Default)]
struct Devices {
    registers: BTreeMap<u32, u32>,
    /// Bits that read as set whatever was written.
    always: BTreeMap<u32, u32>,
    /// Goes on by one with each reading.
    counter: Option<u32>,
    writes: Vec<DeviceWrite>,
}

struct DevicePage {
    base: u32,
    devices: Rc<RefCell<Devices>>,
}

/// r0 to r12 and the stack pointer.
pub(crate) struct Suspended {
    registers: [u32; 13],
    stack: u32,
}

/// A function that Rust stands in for. The machine is a second name of the one that has the hook.
struct Callee {
    machine: ManuallyDrop<Stock>,
    result: fn(&Stock) -> u32,
}

/// Which of a machine's instructions have run.
#[derive(Default)]
pub(crate) struct Coverage {
    ranges: Vec<(u32, u32)>,
    run: BTreeSet<u32>,
}

impl Coverage {
    /// First and last instruction of each stretch.
    pub(crate) fn not_run(&self) -> Vec<(u32, u32)> {
        let mut stretches: Vec<(u32, u32)> = Vec::new();
        for at in self.ranges.iter().flat_map(|&(begin, end)| (begin..end).step_by(4)).filter(|at| !self.run.contains(at)) {
            match stretches.last_mut() {
                Some((_, last)) if *last + 4 == at => *last = at,
                _ => stretches.push((at, at)),
            }
        }
        stretches
    }
}

/// Unicorn maps memory from page borders on.
#[repr(align(4096))]
struct Page([u8; PAGE as usize]);

pub struct Stock {
    engine: *mut c_void,
    devices: Rc<RefCell<Devices>>,
    pages: Vec<Box<DevicePage>>,
    callees: Vec<Box<Callee>>,
    memory: Vec<Box<[Page]>>,
    pub(crate) coverage: Rc<RefCell<Coverage>>,
}

unsafe extern "C" fn enter_callee(_: *mut c_void, _: u64, _: u32, callee: *mut c_void) {
    let callee = unsafe { &*callee.cast::<Callee>() };
    let result = (callee.result)(&callee.machine);
    for (register, value) in [(R0, result), (R0 + 1, !1), (R0 + 2, !2), (R0 + 3, !3), (R0 + 12, !12)] {
        callee.machine.set(register, value);
    }
}

unsafe extern "C" fn cover(_: *mut c_void, address: u64, _: u32, coverage: *mut c_void) {
    unsafe { &*coverage.cast::<RefCell<Coverage>>() }.borrow_mut().run.insert(address as u32);
}

unsafe extern "C" fn read_device(_: *mut c_void, offset: u64, _: c_uint, page: *mut c_void) -> u64 {
    let page = unsafe { &*page.cast::<DevicePage>() };
    let address = page.base + offset as u32;
    let mut devices = page.devices.borrow_mut();
    if devices.counter == Some(address) {
        *devices.registers.entry(address).or_insert(0) += 1;
    }
    let value = devices.registers.get(&address).copied().unwrap_or(0);
    (value | devices.always.get(&address).copied().unwrap_or(0)).into()
}

unsafe extern "C" fn write_device(_: *mut c_void, offset: u64, _: c_uint, value: u64, page: *mut c_void) {
    let page = unsafe { &*page.cast::<DevicePage>() };
    let write = DeviceWrite { address: page.base + offset as u32, value: value as u32 };
    let mut devices = page.devices.borrow_mut();
    devices.registers.insert(write.address, write.value);
    devices.writes.push(write);
}

fn sound(error: c_int) {
    assert_eq!(error, 0, "{}", unsafe { CStr::from_ptr(uc_strerror(error)) }.to_string_lossy());
}

impl Stock {
    pub fn new(memory: &[u8]) -> Self {
        let mut engine = std::ptr::null_mut();
        sound(unsafe { uc_open(ARM, 0, &mut engine) });
        let stock = Self { engine, devices: Rc::default(), pages: Vec::new(), callees: Vec::new(), memory: Vec::new(), coverage: Rc::default() };
        for (address, size) in [(0, 0x0400_0000), (0x4000_0000, 0x0400_0000), (0x7000_0000, 0x0020_0000)] {
            sound(unsafe { uc_mem_map(engine, address, size, 7) });
        }
        stock.write(0, &memory[..0x0200_0000]);
        stock
    }

    /// Writes the loaded bytes of a little-endian ELF32 to their physical addresses.
    pub(crate) fn place(&self, elf: &[u8]) {
        let half = |at: usize| usize::from(u16::from_le_bytes(elf[at..at + 2].try_into().unwrap()));
        let word = |at: usize| u32::from_le_bytes(elf[at..at + 4].try_into().unwrap());
        const LOAD: u32 = 1;
        for header in (0..half(44)).map(|index| word(28) as usize + index * half(42)).filter(|&header| word(header) == LOAD) {
            let from = word(header + 4) as usize;
            self.write(word(header + 12), &elf[from..from + word(header + 16) as usize]);
        }
    }

    /// Every device page has to be here before the first call.
    pub fn add_devices(&mut self, base: u32) {
        let page = Box::new(DevicePage { base, devices: self.devices.clone() });
        let data = (&raw const *page).cast_mut().cast();
        sound(unsafe { uc_mmio_map(self.engine, base.into(), PAGE as usize, Some(read_device), data, Some(write_device), data) });
        self.pages.push(page);
    }

    pub fn hold_bits(&self, address: u32, bits: u32) {
        self.devices.borrow_mut().always.insert(address, bits);
    }

    pub fn count_readings(&self, address: u32) {
        self.devices.borrow_mut().counter = Some(address);
    }

    /// Beside the memory that [`Self::new`] gives, zeroed, and the same through both views. In whole pages.
    pub fn add_memory(&mut self, base: u32, bytes: usize) {
        let mut memory = unsafe { Box::<[Page]>::new_zeroed_slice(bytes / PAGE as usize).assume_init() };
        for view in [0, UNCACHED] {
            sound(unsafe { uc_mem_map_ptr(self.engine, (view + base).into(), bytes, 7, memory.as_mut_ptr().cast()) });
        }
        self.memory.push(memory);
    }

    pub fn set_register(&self, address: u32, value: u32) {
        self.devices.borrow_mut().registers.insert(address, value);
    }

    pub fn register(&self, address: u32) -> u32 {
        self.devices.borrow().registers.get(&address).copied().unwrap_or(0)
    }

    pub fn take_writes(&self) -> Vec<DeviceWrite> {
        std::mem::take(&mut self.devices.borrow_mut().writes)
    }

    /// The function then is `result`, and leaves nothing else in the registers that a call may change.
    pub fn stand_in(&mut self, function: u32, result: fn(&Stock) -> u32) {
        self.write_words(function, &[0xe12f_ff1e]);
        let machine = Stock { engine: self.engine, devices: self.devices.clone(), pages: Vec::new(), callees: Vec::new(), memory: Vec::new(), coverage: self.coverage.clone() };
        let callee = Box::new(Callee { machine: ManuallyDrop::new(machine), result });
        self.hook(function, function, enter_callee as *const c_void, (&raw const *callee).cast_mut().cast());
        self.callees.push(callee);
    }

    /// The argument of the call that a stand-in answers.
    pub fn argument(&self, index: u32) -> u32 {
        match index {
            0..4 => self.get(R0 + index as c_int),
            _ => self.words(self.get(SP) + 4 * (index - 4), 1)[0],
        }
    }

    /// [`crate::run_placed`] names the instructions of stock's `[begin, end)` that no case has run.
    pub fn follow(&self, begin: u32, end: u32) {
        self.coverage.borrow_mut().ranges.push((begin, end));
        self.hook(begin, end - 4, cover as *const c_void, Rc::as_ptr(&self.coverage).cast_mut().cast());
    }

    fn hook(&self, begin: u32, end: u32, callback: *const c_void, data: *mut c_void) {
        let mut hook = 0;
        sound(unsafe { uc_hook_add(self.engine, &mut hook, HOOK_CODE, callback, data, begin.into(), end.into()) });
    }

    /// The function then only stores its first argument at `register`.
    pub fn log_calls(&self, function: u32, register: u32) {
        self.write_words(function, &[0xe59f_1004, 0xe581_0000, 0xe12f_ff1e, register]);
    }

    pub fn write(&self, address: u32, bytes: &[u8]) {
        sound(unsafe { uc_mem_write(self.engine, address.into(), bytes.as_ptr().cast(), bytes.len()) });
    }

    pub fn write_words(&self, address: u32, words: &[u32]) {
        self.write(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
    }

    pub fn write_halves(&self, address: u32, halves: &[u16]) {
        self.write(address, &halves.iter().flat_map(|half| half.to_le_bytes()).collect::<Vec<_>>());
    }

    pub fn bytes(&self, address: u32, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        sound(unsafe { uc_mem_read(self.engine, address.into(), bytes.as_mut_ptr().cast(), count) });
        bytes
    }

    pub fn words(&self, address: u32, count: usize) -> Vec<u32> {
        self.bytes(address, count * 4).chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
    }

    pub fn halves(&self, address: u32, count: usize) -> Vec<u16> {
        self.bytes(address, count * 2).chunks(2).map(|half| u16::from_le_bytes(half.try_into().unwrap())).collect()
    }

    /// Unicorn keeps translated code: the first answer has to come before the function's first run.
    pub fn answer(&self, function: u32, value: u32) {
        self.write_words(function, &[0xe59f_0000, 0xe12f_ff1e, value]);
    }

    /// The function then copies the sixteen words of its second argument to `to`.
    pub fn keep_request(&self, function: u32, to: u32) {
        self.write_words(function, &[0xe59f_2018, 0xe3a0_3010, 0xe491_0004, 0xe482_0004, 0xe253_3001, 0x1aff_fffb, 0xe12f_ff1e, 0, to]);
    }

    fn set(&self, register: c_int, value: u32) {
        sound(unsafe { uc_reg_write(self.engine, register, (&raw const value).cast()) });
    }

    fn get(&self, register: c_int) -> u32 {
        let mut value = 0u32;
        sound(unsafe { uc_reg_read(self.engine, register, (&raw mut value).cast()) });
        value
    }

    pub fn call(&self, function: u32, arguments: &[u32]) -> Result<u32, Fault> {
        self.call_on(STACK, function, arguments)
    }

    /// A call while a suspended one keeps its stack.
    pub fn call_beside(&self, function: u32, arguments: &[u32]) -> Result<u32, Fault> {
        self.call_on(STACK - 0x8_0000, function, arguments)
    }

    /// After a call whose code jumped to [`RETURN`] from the middle.
    pub(crate) fn suspended(&self) -> Suspended {
        Suspended { registers: std::array::from_fn(|index| self.get(R0 + index as c_int)), stack: self.get(SP) }
    }

    /// Goes on at `at` with `result` in r0.
    pub(crate) fn resume(&self, suspended: &Suspended, at: u32, result: u32) -> Result<(), Fault> {
        for (index, &value) in suspended.registers.iter().enumerate() {
            self.set(R0 + index as c_int, value);
        }
        self.set(R0, result);
        self.set(SP, suspended.stack);
        self.run(at)
    }

    fn call_on(&self, stack: u32, function: u32, arguments: &[u32]) -> Result<u32, Fault> {
        let (registers, stacked) = arguments.split_at(arguments.len().min(4));
        for (index, &argument) in registers.iter().enumerate() {
            self.set(R0 + index as c_int, argument);
        }
        self.write_words(stack, stacked);
        self.set(SP, stack);
        self.set(LR, RETURN);
        self.run(function)?;
        Ok(self.get(R0))
    }

    fn run(&self, from: u32) -> Result<(), Fault> {
        let error = unsafe { uc_emu_start(self.engine, from.into(), RETURN.into(), 0, MOST_INSTRUCTIONS) };
        let at = self.get(PC);
        if error != 0 {
            let reason = unsafe { CStr::from_ptr(uc_strerror(error)) }.to_string_lossy();
            return Err(Fault(format!("{reason} at {at:#010x}")));
        }
        if at != RETURN {
            return Err(Fault(format!("still running at {at:#010x}")));
        }
        Ok(())
    }
}

impl Drop for Stock {
    fn drop(&mut self) {
        unsafe { uc_close(self.engine) };
    }
}
