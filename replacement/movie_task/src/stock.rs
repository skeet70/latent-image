//! Stock's functions and the memory it shares with the task.
use core::ptr::{read_volatile, write_volatile};

pub type Answer = extern "C" fn(u32);

/// A state machine of the general machine task.
#[repr(C)]
pub struct Machine { words: [u32; 6], pub message: *const Message, rest: u32 }
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Message { pub code: u16, ends: u16, pub first: u32, pub second: u32, pub third: u32 }

extern "C" {
    pub fn xm1_stock_machine_enter(machine: u32, task: u32, one: u32, priority: u32, state: u32, codes: *const [u32; 2], states: *const *const Reaction, data: u32);
    pub fn xm1_stock_machine_post(machine: u32, code: u32, first: u32, second: u32, third: u32);
    pub fn xm1_stock_machine_leave(machine: u32);
    pub fn xm1_stock_mask() -> u32;
    pub fn xm1_stock_unmask(saved: u32);
    pub fn xm1_stock_attach_interrupt(resource: u32, handler: extern "C" fn(), handle: *mut u32) -> i32;
    pub fn xm1_stock_detach_interrupt(handle: u32) -> i32;
    pub fn xm1_stock_timer_start(milliseconds: u32, repeats: u32, ended: extern "C" fn(), handle: *mut u32) -> i32;
    pub fn xm1_stock_timer_cancel(handle: u32) -> i32;
    pub fn xm1_stock_hold(microseconds: u32);
    pub fn xm1_stock_sleep(ticks: u32);
    pub fn xm1_stock_clean_cache(address: u32, length: u32);
    pub fn xm1_stock_engine_clock_on() -> i32;
    pub fn xm1_stock_engine_clock_off() -> i32;
    pub fn xm1_stock_configuration(item: u32) -> u32;
    pub fn xm1_stock_configuration_half(item: u32) -> u32;
    /// By DMA; the task sleeps meanwhile.
    pub fn xm1_stock_copy_stream(to: u32, from: u32, bytes: u32, zeros: u32) -> u32;
    pub fn xm1_stock_writer_clock(user: u32, speed: u32);
    pub fn xm1_stock_11d42b4(value: u32);
    pub fn xm1_stock_serial_open(descriptor: u32, mode: u32, handle: *mut u32) -> i32;
    pub fn xm1_stock_serial_close(handle: u32) -> i32;
    pub fn xm1_stock_serial_start(handle: u32, microseconds: u32) -> i32;
    pub fn xm1_stock_serial_stop(handle: u32) -> i32;
    pub fn xm1_stock_serial_send(handle: u32, word: u32) -> i32;
    pub fn xm1_stock_serial_status(handle: u32, words: *mut [u32; 7]) -> i32;
    pub fn xm1_stock_space_for_clip(zero: u32, size: u32, two: u32) -> u64;
    pub fn xm1_stock_convert_thumbnail(brightness: u32, color: u32, width: u32, zero: u32, height: u32);
    pub fn xm1_stock_code_thumbnail(one: u32, request: u32, done: extern "C" fn(u32));
    pub fn xm1_stock_file_time(kind: u32, seconds: *mut u32) -> u32;
    pub fn xm1_stock_clip_name(name: *mut [u8; 188], zero: u32, one: u32) -> i32;
    pub fn xm1_stock_append_text(name: *mut [u8; 188], text: *const u8);
    pub fn xm1_stock_file_create(done: extern "C" fn(i32, u32), name: *const [u8; 188], kind: u32);
    pub fn xm1_stock_file_write(done: extern "C" fn(i32, u32), file: u32, bytes: u32, from: u32);
    pub fn xm1_stock_file_seek(done: extern "C" fn(i32, u32), file: u32, low: u32, high: u32, from_end: u32);
    pub fn xm1_stock_file_close(done: extern "C" fn(i32, u32), file: u32, zero: u32, also: u32);
    pub fn xm1_stock_file_drop(done: extern "C" fn(i32, u32), file: u32);
    pub fn xm1_stock_plan_header(boxes: u32, header: u32, bytes: u32, places: u32) -> u32;
    pub fn xm1_stock_begin_header(boxes: u32);
    pub fn xm1_stock_name_tags(boxes: u32, thumbnail: u32);
    pub fn xm1_stock_date_header(boxes: u32, created: u32, changed: u32);
    pub fn xm1_stock_finish_header(boxes: u32);
    pub fn xm1_stock_write_header(boxes: u32, header: u32, bytes: u32) -> u32;
}

/// An event and its function. The pairs end with `0x5b`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Reaction { pub event: u32, pub function: Option<unsafe extern "C" fn(*const Machine)> }

pub fn read(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
pub fn write(address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
pub fn write_half(address: u32, value: u16) { unsafe { write_volatile(address as *mut u16, value) } }
pub fn write_byte(address: u32, value: u8) { unsafe { write_volatile(address as *mut u8, value) } }

pub fn copy_words(to: u32, from: u32, words: u32) {
    for index in 0..words { write(to + 4 * index, read(from + 4 * index)); }
}

pub fn masked<T>(work: impl FnOnce() -> T) -> T {
    unsafe {
        let saved = xm1_stock_mask();
        let result = work();
        xm1_stock_unmask(saved);
        result
    }
}

/// The writer's memory. The parts of stock's that make the thumbnail and the tags read the requests here.
pub const DATA: u32 = 0x014d_dd80;
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Place {
    Open = 0,
    Picture = 72,
    Stop = 92,
    Start = 112,
    Close = 448,
}

impl Place {
    pub const fn at(self) -> u32 { DATA + self as u32 }
}
