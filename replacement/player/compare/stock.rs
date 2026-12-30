//! Stock functions in Unicorn, over a copy of the camera's memory.

use std::ffi::{c_char, c_int, c_void, CStr};

#[link(name = "unicorn")]
unsafe extern "C" {
    fn uc_open(architecture: c_int, mode: c_int, engine: *mut *mut c_void) -> c_int;
    fn uc_close(engine: *mut c_void) -> c_int;
    fn uc_mem_map(engine: *mut c_void, address: u64, size: usize, permissions: u32) -> c_int;
    fn uc_mem_write(engine: *mut c_void, address: u64, bytes: *const c_void, size: usize) -> c_int;
    fn uc_mem_read(engine: *mut c_void, address: u64, bytes: *mut c_void, size: usize) -> c_int;
    fn uc_reg_write(engine: *mut c_void, register: c_int, value: *const c_void) -> c_int;
    fn uc_reg_read(engine: *mut c_void, register: c_int, value: *mut c_void) -> c_int;
    fn uc_emu_start(engine: *mut c_void, begin: u64, until: u64, microseconds: u64, instructions: usize) -> c_int;
    fn uc_strerror(error: c_int) -> *const c_char;
}

const ARM: c_int = 1;
const LR: c_int = 10;
const PC: c_int = 11;
const SP: c_int = 12;
const R0: c_int = 66;

const RETURN: u32 = 0x03ff_fff0;
const STACK: u32 = 0x701f_0000;
const MOST_INSTRUCTIONS: usize = 40_000_000;

pub struct Stock(*mut c_void);

pub struct Fault(pub String);

fn sound(error: c_int) {
    assert_eq!(error, 0, "{}", unsafe { CStr::from_ptr(uc_strerror(error)) }.to_string_lossy());
}

impl Stock {
    pub fn new(memory: &[u8]) -> Self {
        let mut engine = std::ptr::null_mut();
        sound(unsafe { uc_open(ARM, 0, &mut engine) });
        let stock = Self(engine);
        for (address, size) in [(0, 0x0400_0000), (0x4000_0000, 0x0400_0000), (0x7000_0000, 0x0020_0000)] {
            sound(unsafe { uc_mem_map(engine, address, size, 7) });
        }
        stock.write(0, &memory[..0x0200_0000]);
        stock
    }

    pub fn write(&self, address: u32, bytes: &[u8]) {
        sound(unsafe { uc_mem_write(self.0, address.into(), bytes.as_ptr().cast(), bytes.len()) });
    }

    pub fn write_words(&self, address: u32, words: &[u32]) {
        self.write(address, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
    }

    pub fn write_halves(&self, address: u32, halves: &[u16]) {
        self.write(address, &halves.iter().flat_map(|half| half.to_le_bytes()).collect::<Vec<_>>());
    }

    pub fn bytes(&self, address: u32, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        sound(unsafe { uc_mem_read(self.0, address.into(), bytes.as_mut_ptr().cast(), count) });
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
        sound(unsafe { uc_reg_write(self.0, register, (&raw const value).cast()) });
    }

    fn get(&self, register: c_int) -> u32 {
        let mut value = 0u32;
        sound(unsafe { uc_reg_read(self.0, register, (&raw mut value).cast()) });
        value
    }

    pub fn call(&self, function: u32, arguments: &[u32]) -> Result<u32, Fault> {
        let (registers, stacked) = arguments.split_at(arguments.len().min(4));
        for (index, &argument) in registers.iter().enumerate() {
            self.set(R0 + index as c_int, argument);
        }
        self.write_words(STACK, stacked);
        self.set(SP, STACK);
        self.set(LR, RETURN);
        let error = unsafe { uc_emu_start(self.0, function.into(), RETURN.into(), 0, MOST_INSTRUCTIONS) };
        let at = self.get(PC);
        if error != 0 {
            let reason = unsafe { CStr::from_ptr(uc_strerror(error)) }.to_string_lossy();
            return Err(Fault(format!("{reason} at {at:#010x}")));
        }
        if at != RETURN {
            return Err(Fault(format!("still running at {at:#010x}")));
        }
        Ok(self.get(R0))
    }
}

impl Drop for Stock {
    fn drop(&mut self) {
        unsafe { uc_close(self.0) };
    }
}
