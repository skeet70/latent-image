//! Memory, the tick timer, the core's registers and calls by address.
use core::ptr::{read_volatile, write_volatile};

#[cfg(feature = "domain-a")]
use core::arch::asm;

/// The start of the loader's data, in the uncached alias.
pub const DATA: u32 = if cfg!(feature = "domain-a") { 0x4004_dae0 } else { 0x400d_daa0 };
pub const CORE: u32 = if cfg!(feature = "domain-a") { 0 } else { 1 };
const TICK: Address = Address(0x400c_0800);
const TIMER_COUNT: Address = Address(0xfff9_1000);
const TIMER_RELOAD: Address = Address(0xfff9_1004);

#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Address(pub u32);

extern "C" {
    fn xm1_stock_current_task() -> u32;
}

#[inline(always)]
pub fn load(at: Address) -> u32 {
    unsafe { read_volatile(at.0 as *const u32) }
}

#[inline(always)]
pub fn store(at: Address, value: u32) {
    unsafe { write_volatile(at.0 as *mut u32, value) }
}

#[inline(always)]
pub fn load_half(at: Address) -> u16 {
    unsafe { read_volatile(at.0 as *const u16) }
}

#[inline(always)]
pub fn store_half(at: Address, value: u16) {
    unsafe { write_volatile(at.0 as *mut u16, value) }
}

pub fn tick() -> u32 {
    load(TICK)
}

pub fn timer_reload() -> u32 {
    load(TIMER_RELOAD)
}

/// Counts since the last tick.
pub fn timer_elapsed() -> u32 {
    timer_reload().wrapping_sub(load(TIMER_COUNT))
}

/// The running task's number, or 0 in an interrupt handler or with interrupts masked.
pub fn current_task() -> u32 {
    unsafe { xm1_stock_current_task() }
}

#[cfg(feature = "domain-a")]
#[inline(always)]
pub fn load_byte(at: Address) -> u8 {
    unsafe { read_volatile(at.0 as *const u8) }
}

#[cfg(feature = "domain-a")]
#[inline(never)]
pub fn copy_bytes(to: Address, from: Address, bytes: u32) {
    for offset in 0..bytes {
        unsafe { write_volatile((to.0 + offset) as *mut u8, load_byte(Address(from.0 + offset))) };
    }
}

#[cfg(feature = "domain-a")]
pub fn call_hook(hook: u32, ring: Address, record: Address) {
    let hook = unsafe { core::mem::transmute::<usize, extern "C" fn(Address, Address)>(hook as usize) };
    hook(ring, record);
}

/// The task number the dispatcher keeps in the core's software thread register, or 0 while that holds none.
#[cfg(feature = "domain-a")]
#[inline(always)]
pub fn own_task() -> u32 {
    let task: i32;
    unsafe { asm!("mrc p15, 0, {}, c13, c0, 2", out(reg) task, options(nomem, nostack, preserves_flags)) };
    task.max(0) as u32
}

#[cfg(feature = "domain-a")]
const MASK_I: u32 = 0x80;

#[cfg(feature = "domain-a")]
#[inline(always)]
fn status() -> u32 {
    let cpsr: u32;
    unsafe { asm!("mrs {}, cpsr", out(reg) cpsr, options(nostack, preserves_flags)) };
    cpsr
}

#[cfg(feature = "domain-a")]
#[inline(always)]
pub fn interrupts_masked() -> bool {
    status() & MASK_I != 0
}

/// Restores the caller's mask after `work`.
#[cfg(feature = "domain-a")]
#[inline(always)]
pub fn masked(work: impl FnOnce()) {
    let held = interrupts_masked();
    unsafe { asm!("cpsid i", options(nostack, preserves_flags)) };
    work();
    if !held {
        unsafe { asm!("cpsie i", options(nostack, preserves_flags)) };
    }
}
