use crate::Status;
use core::cell::Cell;

/// Gives entry `index` the next serial no entry holds. 0 marks a free entry and is never given.
#[inline(always)]
pub(crate) fn allocate(table: &[Cell<u32>], index: usize, last: &Cell<u32>) -> Status {
    let Some(entry) = table.get(index) else { return Status::UNKNOWN };
    if entry.get() != 0 { return Status::IN_USE; }
    loop {
        let next = last.get().wrapping_add(1);
        let serial = if next == 0 { 1 } else { next };
        last.set(serial);
        if table.iter().all(|held| held.get() != serial) {
            entry.set(serial);
            return Status::DONE;
        }
    }
}

#[inline(always)]
pub(crate) fn find(table: &[Cell<u32>], handle: u32) -> Option<u32> {
    if handle == 0 { return None; }
    table.iter().position(|held| held.get() == handle).map(|index| index as u32)
}

#[inline(always)]
pub(crate) fn release(table: &[Cell<u32>], index: usize) -> Status {
    let Some(entry) = table.get(index) else { return Status::UNKNOWN };
    entry.set(0);
    Status::DONE
}
