use core::num::NonZeroU32;

/// The kernel's 10 ms tick, which wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick(pub u32);

impl Tick {
    pub(crate) const fn after(self, wait: Ticks) -> Self { Self(self.0.wrapping_add(wait.get())) }
    pub(crate) const fn reached(self, now: Self) -> bool { now.0.wrapping_sub(self.0) <= u32::MAX / 2 }
    pub(crate) const fn earlier(self, other: Self) -> Self { if self.reached(other) { self } else { other } }
    pub const fn left(self, now: Self) -> u32 { if self.reached(now) { 0 } else { self.0.wrapping_sub(now.0) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticks(NonZeroU32);

impl Ticks {
    /// Twenty minutes.
    const LONGEST: u32 = 120_000;
    pub(crate) const ONE: Self = Self(NonZeroU32::MIN);
    pub const fn new(ticks: u32) -> Option<Self> {
        match NonZeroU32::new(ticks) {
            Some(count) if ticks <= Self::LONGEST => Some(Self(count)),
            _ => None,
        }
    }
    pub const fn get(self) -> u32 { self.0.get() }
    pub(crate) const fn plus(self, other: Self) -> Self {
        match NonZeroU32::new(self.get() + other.get()) { Some(sum) => Self(sum), None => self }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub(crate) taking: Ticks,
    pub(crate) live_view: Ticks,
    pub(crate) file: Ticks,
    pub(crate) free_space: Ticks,
    pub(crate) end: Ticks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitError {
    /// The fault path has to have switched the shutter's outputs off before the picture is given up.
    TakingNotBeyondShutter,
}

impl Limits {
    /// `taking` is the time from the request to the raw frame beyond the exposure itself, `shutter` the fault path's limit
    /// for the shutter counted the same way.
    pub const fn new(shutter: Ticks, taking: Ticks, live_view: Ticks, file: Ticks, free_space: Ticks, end: Ticks) -> Result<Self, LimitError> {
        if taking.get() <= shutter.get() { return Err(LimitError::TakingNotBeyondShutter); }
        Ok(Self { taking, live_view, file, free_space, end })
    }
}
