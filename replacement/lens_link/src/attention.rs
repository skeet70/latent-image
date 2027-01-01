//! Pin 0.7, which the lens and the camera both can pull. An edge the lens makes calls whoever waits for it.
use crate::link::{Services, Status};
use crate::shared::{Callback, Shared};

/// Part of stock's `0x91a548`, at `0x9c`.
#[repr(C)]
pub(crate) struct Attention {
    state: Shared<State>,
    waiting: Shared<Callback>,
    interrupt: Shared<u32>,
    held: Shared<u32>,
    /// The camera leaves the pin alone. Set by the first open for good.
    released: Shared<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
enum State { Closed = 0, Ready = 1, Once = 2, Each = 3 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Edge { Rising = 0x74, Falling = 0x75, SecondRising = 0x76 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Waits { Once, Each }

/// Reads in a row that make a level.
const SAMPLES: usize = 10;

impl Attention {
    pub(crate) fn open(&self) {
        self.state.set(State::Ready);
        self.held.set(0);
        self.released.set(1);
    }
    /// The one who still waits for a single edge.
    pub(crate) fn close(&self) -> Option<Callback> {
        let waiting = if self.state.get() == State::Once { self.waiting.get().given() } else { None };
        self.state.set(State::Closed);
        self.waiting.set(Callback::NONE);
        waiting
    }
    fn forget(&self) -> u32 {
        if self.state.get() > State::Ready { self.state.set(State::Ready); }
        self.waiting.set(Callback::NONE);
        let interrupt = self.interrupt.get();
        self.interrupt.set(0);
        interrupt
    }

    pub(crate) fn hold(&self, services: &mut impl Services, held: bool) {
        if held {
            let locked = services.lock();
            let interrupt = self.forget();
            services.unlock(locked);
            if interrupt != 0 { services.release_interrupt(interrupt); }
            if self.released.get() == 0 { services.pull_pin(true); }
        } else {
            services.pull_pin(false);
        }
        self.held.set(u32::from(held));
    }

    /// Calls `callback` at once where it cannot wait for a single edge.
    pub(crate) fn wait(&self, services: &mut impl Services, edge: Edge, callback: Callback, waits: Waits) {
        let wanted = match waits { Waits::Once => State::Once, Waits::Each => State::Each };
        let locked = services.lock();
        let interrupt = if callback.given().is_some() && self.waiting.get() == callback { 0 } else { self.forget() };
        let waiting = callback.given().is_some() && self.held.get() == 0 && self.state.get() == State::Ready;
        if waiting {
            self.state.set(wanted);
            self.waiting.set(callback);
        }
        services.unlock(locked);
        if interrupt != 0 { services.release_interrupt(interrupt); }
        if waits == Waits::Once && !waiting {
            if let Some(callback) = callback.given() { services.call(callback, Status::Done, core::ptr::null()); }
        }
        if self.state.get() == wanted { services.register_interrupt(edge, &self.interrupt); }
    }

    pub(crate) fn interrupted(&self, services: &mut impl Services, high: bool) {
        if (0..SAMPLES).any(|_| services.pin_high() != high) { return; }
        let locked = services.lock();
        let waiting = self.waiting.get();
        if self.state.get() == State::Once { self.waiting.set(Callback::NONE); }
        services.unlock(locked);
        if let Some(waiting) = waiting.given() { services.call(waiting, Status::Done, core::ptr::null()); }
    }
}
