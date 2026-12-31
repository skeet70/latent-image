use crate::Status;
use core::cell::Cell;

/// Memory an object keeps for good: its number finds it again after the object was deleted.
#[repr(C)]
pub struct Area { address: Cell<u32>, bytes: Cell<u32>, used: Cell<u32> }

/// An arena areas are cut from and never given back to. `next` is its first free address.
pub struct Arena<'a> { pub next: &'a Cell<u32>, pub end: u32 }

impl Area {
    #[cfg(test)]
    pub(crate) fn empty() -> Self { Self { address: Cell::new(0), bytes: Cell::new(0), used: Cell::new(0) } }

    /// The area's address, cut from `arena` on first use. `alias` is cleared from the address then.
    #[inline(always)]
    pub(crate) fn take(&self, arena: Arena<'_>, bytes: u32, alias: u32) -> Result<u32, Status> {
        if self.address.get() == 0 {
            let start = arena.next.get();
            if bytes > arena.end.wrapping_sub(start) { return Err(Status::NO_MEMORY); }
            arena.next.set(start.wrapping_add(bytes & !3));
            self.address.set(start & !alias);
            self.bytes.set(bytes);
        } else if self.bytes.get() != bytes {
            return Err(Status::NO_MEMORY);
        } else if self.used.get() != 0 {
            return Err(Status::IN_USE);
        }
        self.used.set(1);
        Ok(self.address.get())
    }
}
