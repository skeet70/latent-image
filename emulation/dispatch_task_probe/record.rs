use core::sync::atomic::AtomicU32;

#[cfg(any(dispatch_journal, not(target_arch = "arm")))]
pub const MAGIC: u32 = u32::from_le_bytes(*b"DTA1");
#[cfg(any(dispatch_journal, not(target_arch = "arm")))]
pub const CLOCK: u32 = u32::from_le_bytes(*b"TK0W");
pub const SERVICE: u32 = 0x0072_3cb8;

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    #[cfg(any(dispatch_journal, not(target_arch = "arm")))]
    Idle = 0,
    Refused = 1,
    #[cfg(any(dispatch_journal, not(target_arch = "arm")))]
    Attempted = 2,
    InvalidReturn = 3,
    Returned = 4,
}

#[repr(C)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Sample {
    pub tick: u32,
    pub cpsr: u32,
    pub context: u32,
    pub node: u32,
    pub creation: u32,
    pub stack: u32,
    pub stack_bytes: u32,
    pub sp: u32,
    pub task: u32,
}

impl Sample {
    #[cfg(dispatch_journal)]
    pub const EMPTY: Self = Self {
        tick: 0, cpsr: 0, context: 0, node: 0, creation: 0, stack: 0, stack_bytes: 0, sp: 0, task: 0,
    };

    pub fn same_task(self, after: Self) -> bool {
        self.node == after.node && self.creation == after.creation && self.stack == after.stack
            && self.stack_bytes == after.stack_bytes && self.task == after.task
    }
}

#[repr(C)]
pub struct Record {
    pub magic: u32,
    pub clock: u32,
    pub phase: AtomicU32,
    pub service: u32,
    pub core: u32,
    pub dispatcher: u32,
    pub caller: u32,
    pub owned_id: u32,
    pub returned_id: u32,
    pub before: Sample,
    pub after: Sample,
}

pub const RECORD_WORDS: usize = 27;
const _: () = assert!(core::mem::size_of::<Record>() == RECORD_WORDS * 4);

#[cfg(dispatch_journal)]
impl Record {
    pub const EMPTY: Self = Self {
        magic: MAGIC, clock: CLOCK, phase: AtomicU32::new(Phase::Idle as u32), service: SERVICE, core: 0, dispatcher: 0,
        caller: 0, owned_id: 0, returned_id: 0, before: Sample::EMPTY, after: Sample::EMPTY,
    };
}
