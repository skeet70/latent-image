use crate::Status;
use core::cell::Cell;

pub const TIMERS: usize = 5;

/// The two services a period can run on: the cyclic callbacks take whole ticks of 10 ms, the driver's timer any time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock { Cyclic, Driver }

impl Clock {
    #[inline(always)]
    fn of(milliseconds: u32) -> Self { if milliseconds % 10 == 0 { Self::Cyclic } else { Self::Driver } }
}

/// Stock's periods, tokens and handlers of the device timers.
#[repr(C)]
pub struct Timers {
    milliseconds: [Cell<u32>; TIMERS],
    tokens: [Cell<u32>; TIMERS],
    handlers: [Cell<u32>; TIMERS],
}

impl Timers {
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        let column = || core::array::from_fn(|_| Cell::new(0));
        Self { milliseconds: column(), tokens: column(), handlers: column() }
    }

    /// `begin` gets the clock, the period, the timer and where its token goes.
    #[inline(always)]
    pub fn start(&self, timer: u32, milliseconds: u32, handler: u32, begin: impl Fn(Clock, u32, usize, &Cell<u32>) -> Status) -> Status {
        let timer = timer as usize;
        if timer >= TIMERS || handler == 0 { return Status::BAD_ARGUMENT; }
        if self.tokens[timer].get() != 0 { return Status::FAILED; }
        self.handlers[timer].set(handler);
        self.milliseconds[timer].set(milliseconds);
        begin(Clock::of(milliseconds), milliseconds, timer, &self.tokens[timer])
    }

    #[inline(always)]
    pub fn stop(&self, timer: u32, end: impl Fn(Clock, u32) -> Status) -> Status {
        let timer = timer as usize;
        if timer >= TIMERS { return Status::BAD_ARGUMENT; }
        let token = self.tokens[timer].get();
        if token == 0 { return Status::DONE; }
        self.handlers[timer].set(0);
        let status = end(Clock::of(self.milliseconds[timer].get()), token);
        self.milliseconds[timer].set(0);
        self.tokens[timer].set(0);
        status
    }

    #[inline(always)]
    pub fn handler(&self, timer: usize) -> u32 { self.handlers[timer].get() }
}
