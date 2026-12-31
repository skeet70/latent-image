use core::cell::UnsafeCell;

/// A value that interrupt callbacks, the task and stock's code read and write.
#[repr(transparent)]
pub struct Shared<T>(UnsafeCell<T>);

// SAFETY: as in `get`.
unsafe impl<T: Copy> Sync for Shared<T> {}

impl<T: Copy> Shared<T> {
    pub fn get(&self) -> T {
        // SAFETY: one core runs every reader and writer, and no reference to the value leaves this file.
        unsafe { self.0.get().read_volatile() }
    }
    pub fn set(&self, value: T) {
        // SAFETY: as in `get`.
        unsafe { self.0.get().write_volatile(value) }
    }
}
