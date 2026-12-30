use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering::{Acquire, Relaxed, Release}};
use xm1_settings_file::raw::{Card, Raw};
use xm1_settings_file::record::{BodyIdentity, BuildId};
use xm1_settings_file::store::{MediumError, Reading, Store};

/// Whose turn it is with the store.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Turn {
    /// The media task's, to read the slots.
    Start,
    /// As `Start`, after it found no card.
    NoCard,
    /// The media task's, for the write the store has begun.
    Asked,
    /// The settings task's, with an answer.
    Answered,
    /// The settings task's.
    Free,
}

/// Why the media task looks at the desk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Mounted,
    Asked,
}

pub(crate) enum Answer {
    None,
    Read(Result<[Reading; 2], MediumError>),
    Written(Result<(), MediumError>),
}

pub(crate) struct Shared {
    pub(crate) store: Store,
    pub(crate) answer: Answer,
}

/// The store, which one of the two tasks has at a time.
pub struct Desk {
    turn: AtomicU32,
    shared: UnsafeCell<Shared>,
}

// SAFETY: `turn` says which of the two tasks may use `shared`. Each hands it on with its last access.
unsafe impl Sync for Desk {}

impl Desk {
    pub const fn new() -> Self {
        let store = Store::new(BodyIdentity([0; 16]), BuildId(0));
        Self { turn: AtomicU32::new(Turn::Start as u32), shared: UnsafeCell::new(Shared { store, answer: Answer::None }) }
    }

    fn is(&self, turn: Turn) -> bool {
        self.turn.load(Acquire) == turn as u32
    }

    fn give(&self, turn: Turn) {
        self.turn.store(turn as u32, Release);
    }

    /// The slots are still to be read.
    pub(crate) fn starting(&self) -> bool {
        self.is(Turn::Start)
    }

    /// After each mount and each request. The first one that finds a card has its slots read; a write is carried out only on
    /// request, unless `free` says that the card is in use. Whether there is an answer.
    ///
    /// # Safety
    /// Only the media task calls this.
    pub unsafe fn serve<C: Card>(&self, raw: &mut Raw<C>, event: Event, identity: impl FnOnce() -> (BodyIdentity, BuildId), free: impl FnOnce() -> bool) -> bool {
        let reads = self.is(Turn::Start) || self.is(Turn::NoCard);
        if !reads && !(self.is(Turn::Asked) && event == Event::Asked) {
            return false;
        }
        // SAFETY: it is the media task's turn.
        let shared = unsafe { &mut *self.shared.get() };
        shared.answer = if reads {
            let (body, build) = identity();
            shared.store.identify(body, build);
            match raw.read_candidates(shared.store.candidates()) {
                Err(MediumError::Absent) => {
                    self.give(Turn::NoCard);
                    return false;
                }
                answer => Answer::Read(answer),
            }
        } else {
            let Some(replace) = shared.store.replacing() else { return false };
            Answer::Written(if free() { raw.replace(&replace) } else { Err(MediumError::Busy) })
        };
        self.give(Turn::Answered);
        true
    }

    /// The store while it is the settings task's.
    ///
    /// # Safety
    /// Only the settings task calls this, and it holds one at a time.
    pub(crate) unsafe fn settings_side(&self) -> Option<&mut Shared> {
        (self.is(Turn::Answered) || self.is(Turn::Free)).then(|| {
            self.turn.store(Turn::Free as u32, Relaxed);
            unsafe { &mut *self.shared.get() }
        })
    }

    /// Hands the store to the media task for the write it has begun.
    pub(crate) fn ask(&self) {
        self.give(Turn::Asked);
    }

    /// Takes back what was asked for, which the media task has not been told of.
    ///
    /// # Safety
    /// See `settings_side`.
    pub(crate) unsafe fn withdraw(&self) -> Option<&mut Shared> {
        self.give(Turn::Free);
        unsafe { self.settings_side() }
    }
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}
