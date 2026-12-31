//! The pool of records and image buffers that a development takes from: its semaphores and its lists, emptied and set up for a mode.
//!
//! A group is a kind of buffer. Stock's tables name each group's semaphore, its count and its planes; groups may share a semaphore.
#![no_std]

/// What the pool needs of the camera. Addresses are stock's.
pub trait Machine {
    fn word(&self, at: u32) -> u32;
    fn half(&self, at: u32) -> u16;
    fn put_word(&mut self, at: u32, value: u32);
    fn put_half(&mut self, at: u32, value: u16);
    fn clear(&mut self, at: u32, bytes: u32);
    fn make(&mut self, semaphore: Semaphore, count: u16) -> Result<(), KernelError>;
    fn remove(&mut self, semaphore: Semaphore) -> Result<(), KernelError>;
}

impl<M: Machine> Machine for &mut M {
    fn word(&self, at: u32) -> u32 { (**self).word(at) }
    fn half(&self, at: u32) -> u16 { (**self).half(at) }
    fn put_word(&mut self, at: u32, value: u32) { (**self).put_word(at, value) }
    fn put_half(&mut self, at: u32, value: u16) { (**self).put_half(at, value) }
    fn clear(&mut self, at: u32, bytes: u32) { (**self).clear(at, bytes) }
    fn make(&mut self, semaphore: Semaphore, count: u16) -> Result<(), KernelError> { (**self).make(semaphore, count) }
    fn remove(&mut self, semaphore: Semaphore) -> Result<(), KernelError> { (**self).remove(semaphore) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Semaphore(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernelError(pub i32);

/// Which set of image buffers the memory is divided into, below 12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode(u32);
impl Mode {
    pub const CONVERSION: Self = Self(11);
    pub const fn new(number: u32) -> Option<Self> {
        if number < NO_MODE { Some(Self(number)) } else { None }
    }
}

/// The pool has groups for records only.
const NO_MODE: u32 = 12;

const RECORD_GROUPS: u32 = 20;
const GROUPS: u32 = 93;

const RECORD_TABLE: u32 = 0x00e4_8370;
const BUFFER_TABLE: u32 = 0x00e4_a948;
const ROW_BYTES: u32 = 16;

const STATE: u32 = 0x0154_80d4;
const ORDERED: u32 = STATE + 4;
const TAKEN: u32 = STATE + 8;
const TAKEN_BYTES: u32 = 26;
const ORDER: u32 = STATE + 0x1f78;
const ORDER_ROW: u32 = 12;
const ORDER_COUNT: u32 = STATE + 0x28e4;
/// The counts of shared planes, the order of the owners, the two lists of what is open and the waiting tasks.
const LISTS: [(u32, u32); 5] = [(STATE + 0x97a, 0x15fc), (ORDER, 0x96c), (STATE + 0x28e8, 0x370), (STATE + 0x2c58, 0x1600), (STATE + 0x4258, 0x78)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordSlot(pub u16);

pub struct Pool<M>(pub M);
impl<M: Machine> Pool<M> {
    /// Starts without a mode.
    pub fn set_up_records(&mut self) -> Result<(), KernelError> {
        self.set_up(NO_MODE, true, 0..RECORD_GROUPS)
    }

    /// `ordered` lets the owners take buffers only in the order in which they were enlisted.
    pub fn enter(&mut self, mode: Mode, ordered: bool) -> Result<(), KernelError> {
        if self.0.word(STATE) < NO_MODE {
            self.remove(RECORD_GROUPS..GROUPS)?;
        }
        self.set_up(mode.0, ordered, RECORD_GROUPS..GROUPS)
    }

    /// Removes every semaphore. The mode stays, as stock leaves it.
    pub fn close(&mut self) -> Result<(), KernelError> {
        self.remove(0..if self.0.word(STATE) < NO_MODE { GROUPS } else { RECORD_GROUPS })
    }

    /// Puts the owner of this record behind the others. Has to run with the other core locked out.
    pub fn enlist(&mut self, slot: RecordSlot) {
        if self.0.word(ORDERED) == 0 {
            return;
        }
        let count = self.0.word(ORDER_COUNT);
        let row = ORDER + ORDER_ROW * count;
        self.0.put_half(row, slot.0);
        self.0.put_word(row + 4, 1);
        self.0.put_word(row + 8, 0);
        self.0.put_word(ORDER_COUNT, count + 1);
    }

    fn set_up(&mut self, mode: u32, ordered: bool, groups: core::ops::Range<u32>) -> Result<(), KernelError> {
        self.0.put_word(STATE, mode);
        self.0.put_word(ORDERED, ordered.into());
        for group in groups {
            self.0.clear(TAKEN + TAKEN_BYTES * group, TAKEN_BYTES);
            if let Some((semaphore, count)) = self.semaphore(group) {
                self.0.make(semaphore, count)?;
            }
        }
        for (list, bytes) in LISTS {
            self.0.clear(list, bytes);
        }
        self.0.put_word(ORDER_COUNT, 0);
        Ok(())
    }

    fn remove(&mut self, groups: core::ops::Range<u32>) -> Result<(), KernelError> {
        for group in groups {
            if let Some((semaphore, _)) = self.semaphore(group) {
                self.0.remove(semaphore)?;
            }
        }
        Ok(())
    }

    fn row(&self, group: u32) -> u32 {
        if group < RECORD_GROUPS { RECORD_TABLE + ROW_BYTES * group } else { BUFFER_TABLE + ROW_BYTES * (self.0.word(STATE) * (GROUPS - RECORD_GROUPS) + group - RECORD_GROUPS) }
    }

    /// Of a group that has buffers and is the first with its semaphore.
    fn semaphore(&self, group: u32) -> Option<(Semaphore, u16)> {
        let row = self.row(group);
        let count = self.0.half(row + 4);
        if (count as i16) <= 0 {
            return None;
        }
        let semaphore = self.0.word(row);
        (0..group).all(|before| self.0.word(self.row(before)) != semaphore).then_some((Semaphore(semaphore), count))
    }
}
