//! State that another task keeps under a sequence word.

use core::cell::Cell;

pub enum Shared<T> {
    Absent,
    /// It is being written.
    Busy,
    Read(T),
}

/// The last whole state. Waiting for the writer could hold up the task that writes.
pub struct Latest<T>(Cell<Option<T>>);

impl<T: Copy> Latest<T> {
    pub const fn new() -> Self {
        Self(Cell::new(None))
    }
    pub fn after(&self, shared: Shared<T>) -> Option<T> {
        match shared {
            Shared::Absent => self.0.set(None),
            Shared::Busy => {}
            Shared::Read(state) => self.0.set(Some(state)),
        }
        self.0.get()
    }
}
