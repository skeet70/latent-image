use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Has the settings task look again: by a message to itself, or at its next message of any kind when none can be sent.
pub struct Wake {
    due: AtomicBool,
    timer_runs: AtomicBool,
}

impl Wake {
    pub const fn new() -> Self {
        Self { due: AtomicBool::new(false), timer_runs: AtomicBool::new(false) }
    }

    /// Whether a look is due. The settings task asks before each receive.
    pub fn take(&self) -> bool {
        self.due.swap(false, Relaxed)
    }

    /// `send` posts the message and says whether it could.
    pub fn now(&self, send: impl FnOnce() -> bool) {
        if !send() {
            self.due.store(true, Relaxed);
        }
    }

    /// Something was set, by code that may go on to wait in the receive. One message is enough until the next look.
    pub fn changed(&self, send: impl FnOnce() -> bool) {
        if !self.due.swap(true, Relaxed) {
            send();
        }
    }

    /// `start` starts a timer that ends in `timer_ended` and says whether it could.
    pub fn later(&self, start: impl FnOnce() -> bool) {
        if !self.timer_runs.swap(true, Relaxed) && !start() {
            self.timer_runs.store(false, Relaxed);
            self.due.store(true, Relaxed);
        }
    }

    pub fn timer_ended(&self, send: impl FnOnce() -> bool) {
        self.timer_runs.store(false, Relaxed);
        self.now(send);
    }
}

impl Default for Wake {
    fn default() -> Self {
        Self::new()
    }
}
