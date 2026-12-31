use core::cell::Cell;

pub const SLOTS: usize = 64;
const FIRST_TOKEN: u32 = 30_001;
const LAST_TOKEN: u32 = 39_999;
const CANDIDATES: u32 = LAST_TOKEN - FIRST_TOKEN + 1;

/// A cyclic callback's place, 1 to 64, which is also its kernel object's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot(pub u32);

impl Slot {
    #[inline(always)]
    fn index(self) -> usize { (self.0 - 1) as usize }
}

/// Stock's callback table, whose handler of slot 1 stands behind the next token.
#[repr(C)]
pub struct Callbacks {
    next: Cell<u32>,
    handlers: [Cell<u32>; SLOTS],
    tokens: [Cell<u32>; SLOTS],
    periods: [Cell<u32>; SLOTS],
    active: [Cell<u32>; SLOTS],
}

impl Callbacks {
    #[cfg(test)]
    pub(crate) fn empty(next: u32) -> Self {
        let column = || core::array::from_fn(|_| Cell::new(0));
        Self { next: Cell::new(next), handlers: column(), tokens: column(), periods: column(), active: column() }
    }

    #[inline(always)]
    fn last(column: &[Cell<u32>; SLOTS], word: u32) -> Option<Slot> {
        column.iter().rposition(|held| held.get() == word).map(|index| Slot(index as u32 + 1))
    }

    #[inline(always)]
    pub(crate) fn free(&self) -> Option<Slot> { Self::last(&self.active, 0) }

    #[inline(always)]
    pub(crate) fn find(&self, token: u32) -> Option<Slot> { Self::last(&self.tokens, token) }

    /// Fills `slot` and gives it the next token no slot holds.
    #[inline(always)]
    pub(crate) fn claim(&self, slot: Slot, handler: u32, period: u32) -> Option<u32> {
        let index = slot.index() % SLOTS;
        for _ in 0..CANDIDATES {
            let token = self.next.get();
            self.next.set(if token >= LAST_TOKEN { FIRST_TOKEN } else { token + 1 });
            if self.tokens.iter().all(|held| held.get() != token) {
                self.active[index].set(1);
                self.handlers[index].set(handler);
                self.tokens[index].set(token);
                self.periods[index].set(period);
                return Some(token);
            }
        }
        None
    }

    #[inline(always)]
    pub(crate) fn release(&self, slot: Slot) {
        let index = slot.index() % SLOTS;
        self.tokens[index].set(0);
        self.active[index].set(0);
    }
}
