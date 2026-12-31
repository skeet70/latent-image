//! A wait for a device that ends on the kernel's tick timer, with interrupts masked or before the tick is served.
#![no_std]

/// The kernel's 10 ms timer at `0xfff91000`, which counts up to its reload value.
pub trait Timer {
    fn count(&mut self) -> u32;
    fn reload(&mut self) -> u32;
}

#[cfg(target_arch = "arm")]
pub mod camera {
    use core::ptr::read_volatile;
    pub fn count() -> u32 { unsafe { read_volatile(0xfff9_1000 as *const u32) } }
    pub fn reload() -> u32 { unsafe { read_volatile(0xfff9_1004 as *const u32) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waited { pub counts: u32, pub polls: u32 }

/// Polls without a count, which a running timer ends after a few.
const STILL_POLLS: u32 = 1_000;

/// Polls `ready` for at most `ticks` of 10 ms. `Err` if it was never ready.
pub fn until<B: Timer>(board: &mut B, ticks: u32, mut ready: impl FnMut(&mut B) -> bool) -> Result<Waited, Waited> {
    let reload = board.reload();
    let limit = ticks * reload;
    let (mut waited, mut still, mut last) = (Waited { counts: 0, polls: 0 }, 0, board.count());
    loop {
        waited.polls += 1;
        if ready(board) { return Ok(waited); }
        if waited.counts >= limit || still >= STILL_POLLS { return Err(waited); }
        let now = board.count();
        let elapsed = now.wrapping_sub(last).wrapping_add(if now < last { reload } else { 0 });
        still = if elapsed == 0 { still + 1 } else { 0 };
        waited.counts += elapsed;
        last = now;
    }
}
