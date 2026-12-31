use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::{Acquire, Relaxed, Release}};
use xm1_settings_file::raw::{Card, Raw};
use xm1_settings_file::record::{BodyIdentity, BuildId};
use xm1_settings_file::store::{MediumError, Reading, Store};

/// Whose turn it is with the store.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Turn {
    /// The media task's, to read the slots.
    Start,
    /// The media task reads the slots.
    Reading,
    /// No card was found. The first one's that takes it: the media task's at a mount during the start, or the settings
    /// task's at its end.
    NoCard,
    /// The media task's, for the write or the area the store has begun.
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
    Claimed(Result<(), MediumError>),
}

pub(crate) struct Shared {
    pub(crate) store: Store,
    pub(crate) answer: Answer,
}

/// The store, which one of the two tasks has at a time.
pub struct Desk {
    turn: AtomicU32,
    shared: UnsafeCell<Shared>,
    started: AtomicBool,
    card_moved: AtomicBool,
    half_pressed: AtomicBool,
    closing: AtomicBool,
}

// SAFETY: `turn` says which of the two tasks may use `shared`. Each hands it on with its last access.
unsafe impl Sync for Desk {}

impl Desk {
    pub const fn new() -> Self {
        let store = Store::new(BodyIdentity([0; 16]), BuildId(0));
        Self {
            turn: AtomicU32::new(Turn::Start as u32),
            shared: UnsafeCell::new(Shared { store, answer: Answer::None }),
            started: AtomicBool::new(false),
            card_moved: AtomicBool::new(false),
            half_pressed: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        }
    }

    fn is(&self, turn: Turn) -> bool {
        self.turn.load(Acquire) == turn as u32
    }

    fn give(&self, turn: Turn) {
        self.turn.store(turn as u32, Release);
    }

    fn take(&self, from: Turn, to: Turn) -> bool {
        self.turn.compare_exchange(from as u32, to as u32, Acquire, Relaxed).is_ok()
    }

    /// The card pin moved. Until the next start no card is read or written.
    pub fn card_moved(&self) {
        self.card_moved.store(true, Relaxed);
    }

    pub(crate) fn has_card_moved(&self) -> bool {
        self.card_moved.load(Relaxed)
    }

    pub fn half_pressed(&self, down: bool) {
        self.half_pressed.store(down, Relaxed);
    }

    pub(crate) fn is_half_pressed(&self) -> bool {
        self.half_pressed.load(Relaxed)
    }

    /// The camera goes on with switching off, or is on again. While it does, no write begins.
    pub fn closing(&self, closing: bool) {
        self.closing.store(closing, Relaxed);
    }

    /// A write is with the media task.
    pub(crate) fn writing(&self) -> bool {
        self.is(Turn::Asked)
    }

    /// The slots are still to be read.
    pub(crate) fn starting(&self) -> bool {
        self.is(Turn::Start) || self.is(Turn::Reading)
    }

    /// No card that is mounted from now on is read. `asked` says whether the media task has the request to read.
    pub(crate) fn end_start(&self, asked: bool) {
        self.started.store(true, Relaxed);
        if !asked {
            self.take(Turn::Start, Turn::NoCard);
        }
    }

    /// After each mount and each request. The first one that finds a card has its slots read; a write is carried out only on
    /// request and while `free` says that the card is not in use. Whether there is an answer.
    ///
    /// # Safety
    /// Only the media task calls this.
    pub unsafe fn serve<C: Card>(&self, raw: &mut Raw<C>, event: Event, identity: impl FnOnce() -> (BodyIdentity, BuildId), free: impl Fn() -> bool) -> bool {
        let reads = self.take(Turn::Start, Turn::Reading) || !self.started.load(Relaxed) && self.take(Turn::NoCard, Turn::Reading);
        if !reads && !(self.is(Turn::Asked) && event == Event::Asked) {
            return false;
        }
        let free = || free() && !self.closing.load(Relaxed) && !self.has_card_moved() && !self.is_half_pressed();
        // SAFETY: it is the media task's turn.
        let shared = unsafe { &mut *self.shared.get() };
        let mut next = Turn::Answered;
        shared.answer = if reads {
            let (body, build) = identity();
            shared.store.identify(body, build);
            let candidates = shared.store.candidates();
            let answer = if self.has_card_moved() { Err(MediumError::NotOurs) } else { raw.read_candidates(&body, candidates, free) };
            if answer == Err(MediumError::Absent) {
                next = Turn::NoCard;
            }
            Answer::Read(answer)
        } else {
            if let Some((card, body)) = shared.store.claiming() {
                Answer::Claimed(raw.lay_out(card, body, free))
            } else if let Some(replace) = shared.store.replacing() {
                Answer::Written(raw.replace(&replace, free))
            } else {
                return false;
            }
        };
        self.give(next);
        true
    }

    /// The store while it is the settings task's. From the end of the start on.
    ///
    /// # Safety
    /// Only the settings task calls this, and it holds one at a time.
    pub(crate) unsafe fn settings_side(&self) -> Option<&mut Shared> {
        let has = self.is(Turn::Free) || self.take(Turn::Answered, Turn::Free) || self.take(Turn::NoCard, Turn::Free);
        has.then(|| unsafe { &mut *self.shared.get() })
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
