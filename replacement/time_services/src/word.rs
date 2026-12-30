use core::{cell::UnsafeCell, ptr::{read_volatile, write_volatile}};

/// A word of state shared with other tasks and handlers: one aligned load or store per access, in program order.
#[repr(transparent)]
pub struct Word(UnsafeCell<u32>);
unsafe impl Sync for Word {}
impl Word {
    pub const fn new(value: u32) -> Self { Self(UnsafeCell::new(value)) }
    pub fn get(&self) -> u32 { unsafe { read_volatile(self.0.get()) } }
    pub fn set(&self, value: u32) { unsafe { write_volatile(self.0.get(), value) } }
}
