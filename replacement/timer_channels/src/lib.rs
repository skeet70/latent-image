//! The timers behind stock's entries: twelve channels of the pulse unit at `0xfffa9000` for shutter, lens and flash, and four
//! periodic timers at `0xfff91000`, of which the kernel's tick has the first without asking. A channel has one owner at a time.
#![cfg_attr(target_arch = "arm", no_std)]

mod owners;
mod periodic;
mod pulse;
#[cfg(target_arch = "arm")]
mod stock;

#[cfg(target_arch = "arm")]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::TimerChannels);
