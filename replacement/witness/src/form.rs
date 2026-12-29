//! What a form reads: its state blocks, the stream's words and the latch and trigger inputs.

use crate::bus::Bus;
#[cfg(not(xm1_witness_form = "k"))]
use crate::refusal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    Word,
    Half,
    Byte,
    /// The status word the leaf makes (`page::status`); the address is unused.
    Status,
    /// The progress word the leaf makes (`leaf::progress`); the address is unused.
    Progress,
    /// `refusal::summary` and `refusal::caller` of the C1 trace at the address.
    #[cfg(not(xm1_witness_form = "k"))]
    Refusal,
    #[cfg(not(xm1_witness_form = "k"))]
    RefusalCaller,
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
    pub const STATUS: Self = Self { address: 0, load: Load::Status, shift: 0 };
    pub const PROGRESS: Self = Self { address: 0, load: Load::Progress, shift: 0 };

    #[cfg(not(xm1_witness_form = "k"))]
    pub const fn refusal(trace: u32) -> Self { Self { address: trace, load: Load::Refusal, shift: 0 } }
    #[cfg(not(xm1_witness_form = "k"))]
    pub const fn refusal_caller(trace: u32) -> Self { Self { address: trace, load: Load::RefusalCaller, shift: 0 } }

    #[inline(always)]
    pub fn read<B: Bus>(&self, bus: &mut B, status: u32, progress: u32) -> u32 {
        let value = match self.load {
            Load::Word => bus.load32(self.address),
            Load::Half => bus.load16(self.address) as u32,
            Load::Byte => bus.load8(self.address) as u32,
            Load::Status => status,
            Load::Progress => progress,
            #[cfg(not(xm1_witness_form = "k"))]
            Load::Refusal => refusal::summary(bus, self.address),
            #[cfg(not(xm1_witness_form = "k"))]
            Load::RefusalCaller => refusal::caller(bus, self.address),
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

/// The test terminal's arm: the journal receipt's phase word reaching `played`, then a change of the USB rows'
/// tick words in K5's helper page, whose magic word must read `helper_magic_value`.
#[derive(Clone, Copy, Debug)]
pub struct Trigger {
    pub phase: u32,
    pub played: u32,
    pub helper_magic: u32,
    pub helper_magic_value: u32,
    /// The USB rows' tick words (Tasks 2 and 7).
    pub row_words: [u32; 2],
    pub diagnostic_stream: u32,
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
    /// C1's `XM1_TRACE`, whose guard records give the status word's `GUARD_REFUSED`.
    pub guard_trace: Option<u32>,
    /// The journal cells the leaf writes each tick until the latch: status word, lamp stores.
    pub journal: Option<[u32; 2]>,
    /// The stock exception record domain B's dispatcher writes (`0xd0cbc..0xd0ce8`): class, then the 16-word frame.
    pub record_b: u32,
    /// The running task words of domains A and B and their task tables (`TASK_RECORD_BYTES` a record, id 1 first),
    /// whose id the fault frame's code word carries.
    pub running: [u32; 2],
    pub tasks: [u32; 2],
}
