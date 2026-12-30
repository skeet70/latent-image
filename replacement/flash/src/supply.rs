//! Whether the supply is good enough to charge.

use crate::limit::{Tick, Ticks};

/// A reading of input channel 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reading(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    low: Reading,
    good: Reading,
    settle: Ticks,
}

impl Levels {
    pub fn new(low: Reading, good: Reading, settle: Ticks) -> Option<Self> {
        (low < good).then_some(Self { low, good, settle })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Low,
    Rising(Tick),
    Good,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Supply {
    levels: Levels,
    state: State,
}

impl Supply {
    pub const fn new(levels: Levels) -> Self {
        Self { levels, state: State::Low }
    }

    pub fn read(&mut self, reading: Reading, now: Tick) -> bool {
        self.state = match self.state {
            _ if reading <= self.levels.low => State::Low,
            State::Good => State::Good,
            _ if reading < self.levels.good => State::Low,
            State::Low => State::Rising(now),
            State::Rising(since) if now.since(since) >= self.levels.settle => State::Good,
            State::Rising(since) => State::Rising(since),
        };
        self.is_good()
    }

    pub fn is_good(&self) -> bool {
        self.state == State::Good
    }
}
