//! What the driver takes from stock, and its two kinds of memory.

use core::ptr::{read_volatile, write_volatile};
use core::time::Duration;
use xm1_usb::port::{Half, Port, Word};
use xm1_usb::readback::{Abort, Area, Memory, Window};

pub type Callback = extern "C" fn();

#[repr(transparent)]
pub struct Critical(u32);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Status(i32);
pub const DONE: Status = Status(0);

/// A source of stock's interrupt table, `0x0064e918`.
#[repr(transparent)]
pub struct Source(pub u32);
/// Raises line 84.
pub const CONTROLLER: Source = Source(15);

unsafe extern "C" {
    pub fn usb_clock_request(clock: u32, user: u32, level: u32) -> Status;
    /// Counts a device timer, so it works with interrupts off.
    pub fn usb_wait_microseconds(time: u32);
    pub fn usb_interrupt_acquire(source: Source, handler: Callback, handle: *mut u32) -> Status;
    pub fn usb_critical_enter() -> Critical;
    pub fn usb_critical_leave(critical: Critical);
    pub fn usb_timer_start(milliseconds: u32, repeat: u32, handler: Callback, timer: *mut u32) -> Status;
    pub fn usb_clean_cache(address: u32, bytes: u32);
    /// 0, or 1 after an abort in a load.
    fn xm1_usb_copy(from: u32, to: *mut u8, bytes: usize) -> u32;
}

/// Core 0's clock in milliseconds.
pub const NOW: *const u32 = 0x4005_4770 as *const u32;
pub const TICK_MILLISECONDS: u32 = 10;
pub const PAST_CACHE: u32 = 0x4000_0000;

/// Without the overlays' window: a read of a part that is not loaded waits for its load.
pub static AREAS: [Area; 2] = [Area { start: 0, end: 0x0110_0000 }, Area { start: 0x0146_0000, end: 0x2000_0000 }];

pub struct Camera;

impl Port for Camera {
    fn half(&mut self, register: Half) -> u16 {
        unsafe { read_volatile(register.0 as *const u16) }
    }

    fn set_half(&mut self, register: Half, value: u16) {
        unsafe { write_volatile(register.0 as *mut u16, value) }
    }

    fn word(&mut self, register: Word) -> u32 {
        unsafe { read_volatile(register.0 as *const u32) }
    }

    fn set_word(&mut self, register: Word, value: u32) {
        unsafe { write_volatile(register.0 as *mut u32, value) }
    }

    fn wait(&mut self, time: Duration) {
        unsafe { usb_wait_microseconds(time.as_micros() as u32) }
    }

    fn clock(&mut self, on: bool) {
        const CLOCK: u32 = 0x70b;
        const USER: u32 = 30;
        const RUNNING: u32 = 11;
        unsafe { usb_clock_request(CLOCK, USER, if on { RUNNING } else { 0 }) };
    }

    fn clean_cache(&mut self) {
        unsafe { usb_clean_cache(0, 0) }
    }
}

pub struct PastCache;

impl Memory for PastCache {
    fn copy(&self, window: Window, to: &mut [u8]) -> Result<(), Abort> {
        match unsafe { xm1_usb_copy(window.address() | PAST_CACHE, to.as_mut_ptr(), window.bytes()) } {
            0 => Ok(()),
            _ => Err(Abort),
        }
    }
}
