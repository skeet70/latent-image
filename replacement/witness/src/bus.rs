//! Memory and device access, volatile on the target and a model in host tests.

pub trait Bus {
    fn load32(&mut self, address: u32) -> u32;
    fn load16(&mut self, address: u32) -> u16;
    fn load8(&mut self, address: u32) -> u8;
    fn store32(&mut self, address: u32, value: u32);
    /// The test terminal: `xm1_witness_panic::halt(Unit::Witness, witness_line::TEST_TERMINAL)` on the target, which
    /// does not return.
    fn test_terminal(&mut self);
    /// Whether this tick's leaf runs in the outermost interrupt: its entry sp is `OUTERMOST_TICK_SP`.
    fn outermost_tick(&mut self) -> bool;
}

/// sp at `xm1_witness_tick_a` in an outermost IRQ. The IRQ entry (`0x40204`) pushes its frame on the interrupted
/// SVC stack, then loads sp from `0x40370` (`0x70002000`) and pushes the interrupted sp (`0x70001ffc`); the handler
/// is called without a frame and the line-32 callback (`0x40b24`) pushes {r11, lr}. A nested IRQ pushes its 32 B entry
/// frame on the interrupt stack, so a nested tick enters at `0x70001fd4` or below.
pub const OUTERMOST_TICK_SP: u32 = 0x7000_1ff4;

/// The global lock word; 0 when free.
pub const GLOBAL_LOCK: u32 = 0x400c_0804;

/// The kernel tick cell, incremented by `0x40b50` on core index 0.
pub const TICK_CELL: u32 = 0x400c_0800;
/// The tick timer's up-counting count register, which stock `kernel_start_tick_timer` reads at `0x40bb4` and
/// `0x40be8`; it reloads at `TIMER_RELOAD` once per tick (`0x40c40..0x40c44` stores reload 30000 to `0xfff91004`).
pub const TIMER_COUNT: u32 = 0xfff9_1000;
pub const TIMER_RELOAD: u32 = 30_000;
/// Port 15's output-data mask-write word; pin 2 drives the lamp, lit at 0. These are the two words the reviewed
/// line-56 lamp step of S2c, K5T and K6T stored; stock stores the dark word to the same port at `0x6a486c` and
/// `0x6a48c4` (emulation README, GPIO15 store-site traces).
pub const LAMP: u32 = 0xfff8_93c0;
pub const LAMP_LIT: u32 = 0x0004_0000;
pub const LAMP_DARK: u32 = 0x0004_0004;

#[inline(always)]
pub fn drive_lamp<B: Bus>(bus: &mut B, lit: bool) {
    bus.store32(LAMP, if lit { LAMP_LIT } else { LAMP_DARK });
}
