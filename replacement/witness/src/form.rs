//! What a form reads: its state blocks, the stream's words and the latch and trigger inputs.

use crate::bus::Bus;
use crate::forms::TASK_TABLE_A;
use xm1_trace_wire::{dispatch_progress, scheduler_progress};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    Word,
    Half,
    Byte,
    /// The status word the leaf makes (`page::status`); the address is unused.
    Status,
    /// The progress word the leaf makes (`leaf::progress`); the address is unused.
    Progress,
    /// `scheduler_progress::LAST` in 15 bits: the outcome in bits 0..5 and the task record's offset over 8 in bits
    /// 5..15, without the value.
    ListChange,
    /// `dispatch_progress::LAST` in 13 bits: the left task record's offset over 8 in bits 0..10 and the reason above it;
    /// 0 before the first switch.
    Switch,
}

/// A domain A task record's table offset over 8 needs 10 bits.
const OFFSET_MASK: u32 = 0x3ff;
const _: () = assert!(TASK_RECORDS * TASK_RECORD_BYTES >> 3 <= OFFSET_MASK && TASK_RECORD_BYTES % 8 == 0);
const OUTCOME_BITS: u32 = scheduler_progress::LAST_TASK_SHIFT;

const fn list_change(last: u32) -> u32 {
    last & ((1 << OUTCOME_BITS) - 1) | (last >> (OUTCOME_BITS + 3) & OFFSET_MASK) << OUTCOME_BITS
}

const fn switch(last: u32) -> u32 {
    let reason = last >> dispatch_progress::LAST_REASON_SHIFT & 7;
    if reason == 0 { 0 } else { last.wrapping_sub(TASK_TABLE_A) >> 3 & OFFSET_MASK | reason << 10 }
}

/// One lane of a stream word: the value loaded at `address`, shifted left by `shift`. Lanes are OR-ed.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub address: u32,
    pub load: Load,
    pub shift: u8,
}

impl Field {
    pub const fn word(address: u32) -> Self { Self { address, load: Load::Word, shift: 0 } }
    pub const fn half(address: u32, shift: u8) -> Self { Self { address, load: Load::Half, shift } }
    pub const fn byte(address: u32, shift: u8) -> Self { Self { address, load: Load::Byte, shift } }
    pub const fn list_change(address: u32, shift: u8) -> Self { Self { address, load: Load::ListChange, shift } }
    pub const fn switch(address: u32, shift: u8) -> Self { Self { address, load: Load::Switch, shift } }
    pub const STATUS: Self = Self { address: 0, load: Load::Status, shift: 0 };
    pub const PROGRESS: Self = Self { address: 0, load: Load::Progress, shift: 0 };

    #[inline(always)]
    pub fn read<B: Bus>(&self, bus: &mut B, status: u32, progress: u32) -> u32 {
        let value = match self.load {
            Load::Word => bus.load32(self.address),
            Load::Half => bus.load16(self.address) as u32,
            Load::Byte => bus.load8(self.address) as u32,
            Load::Status => status,
            Load::Progress => progress,
            Load::ListChange => list_change(bus.load32(self.address)),
            Load::Switch => switch(bus.load32(self.address)),
        };
        value << self.shift
    }
}

/// The OR of a stream word's lanes.
#[inline(never)]
pub fn read_word<B: Bus>(bus: &mut B, word: StreamWord, status: u32, progress: u32) -> u32 {
    let mut value = 0;
    for field in word.iter() {
        value |= field.read(bus, status, progress);
    }
    value
}

pub type StreamWord = &'static [Field];

pub const TASK_RECORD_BYTES: u32 = 0x38;
/// Records in each domain's task table.
pub const TASK_RECORDS: u32 = 120;

/// The healthy latch's inputs (S2c's lamp test): Task 59's completion mask, machine 2 and machine 5 halfwords,
/// and Task 1's state byte.
#[derive(Clone, Copy, Debug)]
pub struct Gate {
    pub mask: u32,
    pub machine2: u32,
    pub machine5: u32,
    pub task1_state: u32,
}

/// The test terminal's arm: the journal receipt's phase word reaching `played`, then a change of the
/// service reply (`bus::SERVICE_REPLY`). Play-complete counts only while K5's helper page holds `helper_magic_value`.
#[derive(Clone, Copy, Debug)]
pub struct Trigger {
    pub phase: u32,
    pub played: u32,
    /// How far below `Form::core0` the magic word sits.
    pub helper_magic_below: u32,
    pub helper_magic_value: u32,
    pub diagnostic_stream: u32,
}

/// The persistence guard's words, packed as `xm1_trace_wire::guard_progress` states.
#[derive(Clone, Copy, Debug)]
pub struct GuardWords {
    pub last: u32,
    pub entry: u32,
    pub backup_requests: u32,
    pub start_status: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Form {
    /// Alias addresses of core 0's and core 1's state blocks, and their sizes.
    pub core0: u32,
    pub core0_bytes: u32,
    pub core1: u32,
    pub core1_bytes: u32,
    /// A frame's words, most diagnostic first.
    pub words: &'static [StreamWord],
    pub gate: Gate,
    /// The gate states the progress word watches, with the mask.
    pub gate_states: StreamWord,
    /// The halfword write index of the shared syslog ring, sent in the progress word's low half.
    pub syslog_index: Option<u32>,
    pub trigger: Option<Trigger>,
    pub guard: Option<GuardWords>,
    /// Core 0's and core 1's `page::check` blocks.
    pub check: Option<[u32; 2]>,
    /// The journal cells the leaf writes each tick until the latch: status word, lamp stores.
    pub journal: Option<[u32; 2]>,
    /// The stock exception record domain A's dispatcher writes (`0x40cbc..0x40ce8`): class, then the 16-word frame.
    pub record_a: u32,
    /// The stock exception record domain B's dispatcher writes (`0xd0cbc..0xd0ce8`): class, then the 16-word frame.
    pub record_b: u32,
    /// The running task words of domains A and B and their task tables (`TASK_RECORD_BYTES` a record, id 1 first),
    /// whose id the fault frame's code word carries.
    pub running: [u32; 2],
    pub tasks: [u32; 2],
}
