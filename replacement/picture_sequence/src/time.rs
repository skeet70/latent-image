use core::num::NonZeroU32;

/// The kernel's 10 ms tick, which wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick(pub u32);

impl Tick {
    pub const fn after(self, wait: Ticks) -> Self { Self(self.0.wrapping_add(wait.get())) }
    pub(crate) const fn reached(self, now: Self) -> bool { now.0.wrapping_sub(self.0) <= u32::MAX / 2 }
    pub(crate) const fn earlier(self, other: Self) -> Self { if self.reached(other) { self } else { other } }
    pub const fn left(self, now: Self) -> u32 { if self.reached(now) { 0 } else { self.0.wrapping_sub(now.0) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticks(NonZeroU32);

impl Ticks {
    /// Twenty minutes.
    const LONGEST: u32 = 120_000;
    pub const ONE: Self = Self(NonZeroU32::MIN);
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

/// The fault path's own limits.
#[derive(Clone, Copy, Debug)]
pub struct FaultPathLimits {
    /// From the request to the shutter's outputs off, beyond the exposure.
    pub shutter: Ticks,
    /// After a switch-off, from the shutter's word cleared to the stop of the recording task.
    pub unasked: Ticks,
    /// From the last answer in a switch-off to the report that a part hangs.
    pub part: Ticks,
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
    /// A picture still being saved would be cut as a switch-off that hangs.
    PictureOutlastsSwitchOff,
}

impl Limits {
    /// `taking` is the time from the request to the raw frame beyond the exposure itself.
    pub const fn new(fault_path: FaultPathLimits, taking: Ticks, live_view: Ticks, file: Ticks, free_space: Ticks, end: Ticks) -> Result<Self, LimitError> {
        if taking.get() <= fault_path.shutter.get() { return Err(LimitError::TakingNotBeyondShutter); }
        let limits = Self { taking, live_view, file, free_space, end };
        if limits.longest_after_exposure() >= fault_path.unasked.get() { return Err(LimitError::PictureOutlastsSwitchOff); }
        Ok(limits)
    }

    /// Live view waits twice, beside the file.
    const fn longest_after_exposure(&self) -> u32 {
        let live_view = 2 * self.live_view.get();
        let file = self.file.get() + self.free_space.get();
        self.taking.get() + if live_view > file { live_view } else { file } + self.end.get()
    }
}
