use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Pairs of words from one task to another on the same core, one writer and one reader.
pub struct Ring<const SLOTS: usize> {
    slots: [[AtomicU32; 2]; SLOTS],
    written: AtomicU32,
    read: AtomicU32,
    lost: AtomicBool,
}

impl<const SLOTS: usize> Ring<SLOTS> {
    pub const fn new() -> Self {
        const { assert!(SLOTS.is_power_of_two()) };
        Self {
            slots: [const { [const { AtomicU32::new(0) }; 2] }; SLOTS],
            written: AtomicU32::new(0),
            read: AtomicU32::new(0),
            lost: AtomicBool::new(false),
        }
    }
    fn slot(&self, count: u32) -> &[AtomicU32; 2] {
        &self.slots[count as usize % SLOTS]
    }
    /// A pair that finds the ring full is dropped, and `take_lost` says so once.
    pub fn push(&self, pair: [u32; 2]) {
        let written = self.written.load(Ordering::Relaxed);
        if written.wrapping_sub(self.read.load(Ordering::Acquire)) as usize >= SLOTS {
            self.lost.store(true, Ordering::Release);
            return;
        }
        for (slot, word) in self.slot(written).iter().zip(pair) {
            slot.store(word, Ordering::Relaxed);
        }
        self.written.store(written.wrapping_add(1), Ordering::Release);
    }
    pub fn pop(&self) -> Option<[u32; 2]> {
        let read = self.read.load(Ordering::Relaxed);
        if read == self.written.load(Ordering::Acquire) {
            return None;
        }
        let [first, second] = self.slot(read);
        let pair = [first.load(Ordering::Relaxed), second.load(Ordering::Relaxed)];
        self.read.store(read.wrapping_add(1), Ordering::Release);
        Some(pair)
    }
    pub fn take_lost(&self) -> bool {
        let lost = self.lost.load(Ordering::Acquire);
        if lost {
            self.lost.store(false, Ordering::Release);
        }
        lost
    }
}

impl<const SLOTS: usize> Default for Ring<SLOTS> {
    fn default() -> Self {
        Self::new()
    }
}
