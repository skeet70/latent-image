use crate::state::{Channel, Output, Picture, Settings, ShotCopy, View};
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

/// A record that consists of `Shared` fields alone.
///
/// # Safety
/// Every byte of the type lies in a `Shared`, and its size is a multiple of 4.
pub unsafe trait Record: Sized {
    fn words(&self) -> &[Shared<u32>] {
        // SAFETY: the record is aligned to 4 and `Shared` all through.
        unsafe { core::slice::from_raw_parts((&raw const *self).cast(), size_of::<Self>() / 4) }
    }
    fn clear(&self) { self.words().iter().for_each(|word| word.set(0)); }
    fn assign(&self, from: &Self) {
        for (to, from) in self.words().iter().zip(from.words()) { to.set(from.get()); }
    }
}

macro_rules! records { ($($record:ty),*) => { $(
    // SAFETY: its layout check has the size, and its gaps are `Shared` too.
    unsafe impl Record for $record {}
)* }; }
records!(Output, View, Picture, Settings, Channel, ShotCopy);
