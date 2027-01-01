use core::cell::Cell;

pub const SLOTS: usize = 10;

/// One step of a caller's chain. A `next` of 0 ends it.
#[repr(C)]
pub struct Step {
    pub ticks: Cell<u32>,
    pub callback: Cell<u32>,
    pub next: Cell<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum Phase { Free = 0, Counting = 1, Taken = 2 }

#[repr(C)]
pub struct Slot { phase: Cell<u32>, left: Cell<u32>, step: Cell<u32> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Source { Closed = 0, Stopped = 1, Running = 2 }

/// Stock's table of interval timers over the one device timer.
#[repr(C)]
pub struct Intervals {
    source: Cell<u32>,
    slots: [Slot; SLOTS],
    pub numbers: [Cell<u32>; SLOTS],
}

impl Intervals {
    #[cfg(test)]
    pub(crate) fn stopped() -> Self {
        Self { source: Cell::new(1), slots: core::array::from_fn(|_| Slot { phase: Cell::new(0), left: Cell::new(0), step: Cell::new(0) }), numbers: core::array::from_fn(|_| Cell::new(0)) }
    }

    #[inline(always)]
    pub fn is(&self, source: Source) -> bool { self.source.get() == source as u32 }
    #[inline(always)]
    pub fn set(&self, source: Source) { self.source.set(source as u32) }

    #[inline(always)]
    pub fn take(&self) -> Option<usize> {
        let slot = self.slots.iter().position(|slot| slot.phase.get() == Phase::Free as u32)?;
        self.slots[slot].phase.set(Phase::Taken as u32);
        Some(slot)
    }

    /// Loads `slot` with the step at `step`. Its first step takes one tick at least.
    #[inline(always)]
    pub fn load(&self, slot: usize, step: u32, ticks: u32) {
        let slot = &self.slots[slot];
        slot.step.set(step);
        slot.left.set(ticks.max(1));
    }

    #[inline(always)]
    pub fn count(&self, slot: usize) { self.slots[slot].phase.set(Phase::Counting as u32) }

    #[inline(always)]
    pub fn idle(&self) -> bool { self.slots.iter().all(|slot| slot.phase.get() != Phase::Counting as u32) }

    /// One tick of `slot`: calls each step that is due, and `ended` after the last one.
    #[inline(always)]
    pub fn tick<'a>(&self, slot: usize, at: impl Fn(u32) -> &'a Step, call: impl Fn(u32), ended: impl Fn()) {
        let slot = &self.slots[slot];
        if slot.phase.get() != Phase::Counting as u32 { return; }
        slot.left.set(slot.left.get().wrapping_sub(1));
        while slot.left.get() == 0 {
            let callback = at(slot.step.get()).callback.get();
            if callback != 0 { call(callback); }
            let next = at(slot.step.get()).next.get();
            if next == 0 {
                ended();
                slot.phase.set(Phase::Free as u32);
                return;
            }
            slot.step.set(next);
            slot.left.set(at(next).ticks.get());
        }
    }
}
