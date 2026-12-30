//! Memory and device access, volatile on the target and a model in host tests.

pub trait Bus {
    fn load32(&mut self, address: u32) -> u32;
    fn load16(&mut self, address: u32) -> u16;
    fn load8(&mut self, address: u32) -> u8;
    fn store32(&mut self, address: u32, value: u32);
    /// Exclusively stores `value` in a word that reads 0, and returns whether the word holds `value` now.
    fn claim(&mut self, address: u32, value: u32) -> bool;
    fn dsb(&mut self);
    /// DRBAR, and DRSR with DRACR from bit 16, of the executing core's MPU region, with its region select kept
    /// and IRQ masked in between: stock's region writers leave the select changed.
    fn region(&mut self, region: u32) -> [u32; 2];
    /// The test terminal: `xm1_witness_panic::halt(Unit::Witness, line)` on the target, which does not return.
    fn test_terminal(&mut self, line: u32);
    /// `address`, which the target keeps in one register instead of folding it into each access.
    fn anchor(&mut self, address: u32) -> u32;
    /// `SERVICE_REPLY + REPLY_FUNCTION`, held as `anchor` holds an address.
    fn reply_function(&mut self) -> u32;
    /// Whether this tick's leaf runs in the outermost interrupt: its entry sp is above `NESTED_TICK_SP`.
    fn outermost_tick(&mut self) -> bool;
    /// The pc this tick interrupted (`fault::state_pc`), and whether the tick is nested. An outermost tick (entry sp `OUTERMOST_TICK_SP`)
    /// reads word `IRQ_FRAME_PC` of the frame whose address the IRQ entry pushed at `IRQ_FRAME_POINTER`; a nested
    /// tick's entry pushed its frame on the current stack just above the callback's {r11, lr}, so the frame is at entry
    /// sp + `NESTED_FRAME`.
    fn interrupted_pc(&mut self) -> (u32, bool);
    /// The banked lr of the mode the saved `spsr` names; 0 when that mode is the current one, whose lr the
    /// exception entry replaced.
    fn interrupted_lr(&mut self, spsr: u32) -> u32;
}

/// sp at `xm1_witness_tick_a` in an outermost IRQ: the IRQ entry (`0x40204`) pushes its frame on the interrupted SVC
/// stack, loads sp from `0x40370` (`0x70002000`) and pushes the interrupted sp, and the line-32 callback (`0x40b24`)
/// pushes {r11, lr}.
pub const OUTERMOST_TICK_SP: u32 = 0x7000_1ff4;
/// Entry sps at or below this are nested: a nested IRQ adds at least its 32 B entry frame, and the one nested tick
/// measured on the PLAY route entered at `0x70001f54`.
pub const NESTED_TICK_SP: u32 = 0x7000_1f80;
/// The outermost IRQ entry's interrupted sp, the address of its frame {spsr, r0-r3, r12, lr_svc, pc} on the
/// interrupted SVC stack (`0x40204`..`0x40230`).
pub const IRQ_FRAME_POINTER: u32 = 0x7000_1ffc;
pub const IRQ_FRAME_PC: u32 = 0x1c;
pub const NESTED_FRAME: u32 = 8;

/// The global lock word, and its value while core 0's IRQ entry (`0x402a0`) holds it, as it does in every core-0 tick.
pub const GLOBAL_LOCK: u32 = 0x400c_0804;
pub const GLOBAL_LOCK_CORE0_IRQ: u32 = 0x11;

/// Its value in every core-1 tick, domain B's count of IRQ entries not left and its active-IRQ slots' lines.
pub const GLOBAL_LOCK_CORE1_IRQ: u32 = 0x12;
pub const CORE1_IRQ_NESTING: u32 = 0x400e_4564;
pub const CORE1_ACTIVE_LINES: u32 = 0x400e_44c4;

/// Domain A's count of IRQ entries not left (`0x40238`), 1 in an outermost handler.
pub const IRQ_NESTING: u32 = 0x4005_45a4;
/// Domain A's active-IRQ slots, one {priority register, line} pair per priority: the IRQ entry's `0x430a8` stores the
/// line it found active at `0x431a8`, `0x431d8` stores -1 on leave (`0x432cc`), and so does the init loop at `0x428d8`.
pub const ACTIVE_LINES: u32 = 0x4005_4504;
pub const ACTIVE_SLOT_BYTES: u32 = 8;
pub const PRIORITIES: u32 = 16;
pub const NO_LINE: u32 = 0xffff_ffff;
pub const TICK_LINE: u32 = 32;
pub const TICK_PRIORITY: u32 = 1;

/// The kernel tick cell, incremented by `0x40b50` on core index 0.
pub const TICK_CELL: u32 = 0x400c_0800;
/// The uncached alias of image 5's service reply buffer (`0x0146989c`). `0xd80a80` zeroes it for each host request, and
/// `0xd803cc` (read-ram, opcode `0x200001`) writes the request's function and address back at `REPLY_FUNCTION` and
/// `REPLY_ADDRESS`. `0xd7bfc4` cleans the calling core's D-cache before each USB DMA.
pub const SERVICE_REPLY: u32 = 0x4146_989c;
pub const REPLY_FUNCTION: u32 = 0x10;
pub const REPLY_ADDRESS: u32 = 0x1c;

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
