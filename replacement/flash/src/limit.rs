//! Kernel ticks and the time a charge has left.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tick(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ticks(pub u32);

impl Tick {
    pub const fn after(self, ticks: Ticks) -> Self {
        Self(self.0.wrapping_add(ticks.0))
    }

    pub const fn since(self, earlier: Self) -> Ticks {
        Ticks(self.0.wrapping_sub(earlier.0))
    }
}

const SET: u32 = 1 << 31;
const TICK: u32 = SET - 1;

/// The tick at which the pin has to be low, in the fault path's form. A word without bit 31 is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Limit(u32);

impl Limit {
    pub const CLEARED: Self = Self(0);

    pub const fn at(tick: Tick) -> Self {
        Self(SET | tick.0 & TICK)
    }

    pub const fn from_word(word: u32) -> Self {
        Self(word)
    }

    pub const fn word(self) -> u32 {
        self.0
    }

    pub const fn due(self, now: Tick) -> bool {
        self.0 & SET == 0 || now.0.wrapping_sub(self.0) & TICK < 1 << 30
    }
}

/// Time with the pin high that one charge still has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Budget(Ticks);

impl Budget {
    pub const fn new(limit: Ticks) -> Self {
        Self(limit)
    }

    pub const fn left(self) -> Ticks {
        self.0
    }

    pub const fn is_used_up(self) -> bool {
        self.0 .0 == 0
    }

    /// The pin can have been high for almost one tick more than the difference.
    #[must_use]
    pub const fn spend(self, high_since: Tick, now: Tick) -> Self {
        let used = now.since(high_since).0.saturating_add(1);
        Self(Ticks(self.0 .0.saturating_sub(used)))
    }
}
