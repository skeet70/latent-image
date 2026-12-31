//! The mailbox services of a kernel without mailboxes: only `0x724f08` reaches one, the delete, through either core's table.

use crate::target::{interrupts_masked, load, Address, DATA};
use xm1_witness_panic::{halt, Unit};

/// Interrupt handlers the core is in.
const NESTING: Address = Address(DATA + 0x6ac4);
/// The running task's record, or 0.
const RUNNING: Address = Address(DATA + 0x6c84);
/// The mailboxes each loader's table has room for.
const SLOTS: i16 = 1;

#[repr(i32)]
enum Status {
    Done = 0,
    BadParameter = -17,
    BadId = -18,
    BadContext = -25,
    Missing = -42,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    Never,
    Forever,
    Ticks(i32),
}

/// A number's high half names the loader: 0 the caller's own, 1 A, 2 B.
fn missing(id: i32, wait: Wait) -> Status {
    if load(NESTING) != 0 || interrupts_masked() || wait != Wait::Never && load(RUNNING) == 0 {
        Status::BadContext
    } else if !(0..=2).contains(&(id >> 16)) || !(1..=SLOTS).contains(&(id as i16)) {
        Status::BadId
    } else if matches!(wait, Wait::Ticks(ticks) if ticks < -1) {
        Status::BadParameter
    } else {
        Status::Missing
    }
}

#[inline(always)]
pub fn send(id: i32) -> i32 {
    missing(id, Wait::Never) as i32
}

#[inline(always)]
pub fn receive(id: i32) -> i32 {
    missing(id, Wait::Forever) as i32
}

#[inline(always)]
pub fn poll(id: i32) -> i32 {
    missing(id, Wait::Never) as i32
}

#[inline(always)]
pub fn timed_receive(id: i32, ticks: i32) -> i32 {
    missing(id, Wait::Ticks(ticks)) as i32
}

#[inline(always)]
pub fn create() -> ! {
    halt(Unit::LoaderServices, line!())
}

/// `0x724f08` passes the number of the task queue it has deleted and enters `0x723398` on an error. For number n above 1
/// stock also marks event flag n - 1 as missing.
#[inline(always)]
pub fn delete() -> i32 {
    Status::Done as i32
}
