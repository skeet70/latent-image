//! The two slots: which one holds, which one is written next, and when nothing may be written.

use crate::notes::{Notes, Stamp, Tick};
use crate::record::{build, BodyIdentity, BuildError, BuildId, Fault, Generation, Header, Page, PlaceToken, SettingsTable, Side, Slot, SLOT_BYTES};

/// Why the settings are not being kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotKept {
    /// No candidates were read, or the medium failed to read them.
    Unread,
    NoFile,
    OtherBody,
    NewerFormat,
    Moved,
    Broken,
    OtherCard,
    Locked,
    Absent,
    Exhausted,
    TooLong,
    /// A noted value is not in the table of 0.1's settings.
    ForbiddenValue,
    /// Two writes in a row failed. Holds until the card changes.
    Failing,
}

/// Why a medium did not do what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediumError {
    Locked,
    Absent,
    /// The file is gone, or the card is another one.
    NotOurs,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Closed(NotKept),
    Open { winner: Side, generation: Generation },
    Writing { target: Side, generation: Generation, previous: Generation, stamp: Stamp },
}

/// What a write waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Busy {
    pub pictures_open: bool,
    pub armed: bool,
    pub half_pressed: bool,
}

impl Busy {
    fn any(self) -> bool {
        self.pictures_open || self.armed || self.half_pressed
    }
}

/// The slot last read or written, as the medium must still have it.
pub struct Held<'a> {
    pub side: Side,
    pub page: &'a Page,
}

/// A slot to put on the medium, read back and compare.
pub struct Replace<'a> {
    pub side: Side,
    pub page: &'a Page,
    pub over: Held<'a>,
}

pub struct Store {
    /// The slot last read or written.
    held: Page,
    draft: Page,
    body: BodyIdentity,
    place: PlaceToken,
    build: BuildId,
    state: State,
    failures: u8,
    /// Why the last try did not write, while the store stays open.
    trouble: Option<NotKept>,
}

const FAILURES_ALLOWED: u8 = 2;

impl Store {
    pub const fn new(body: BodyIdentity, place: PlaceToken, build: BuildId) -> Self {
        Self {
            held: [0; SLOT_BYTES],
            draft: [0; SLOT_BYTES],
            body,
            place,
            build,
            state: State::Closed(NotKept::Unread),
            failures: 0,
            trouble: None,
        }
    }

    /// The buffers for the two candidates, A then B. What was held is gone.
    pub fn candidates(&mut self) -> [&mut Page; 2] {
        self.state = State::Closed(NotKept::Unread);
        self.card_changed();
        [&mut self.held, &mut self.draft]
    }

    /// After both candidates were read.
    pub fn read(&mut self) -> Result<Slot<'_>, NotKept> {
        let generation = |page| Slot::parse(page, &self.body, &self.place).map(|slot| slot.generation());
        match choose(generation(&self.held), generation(&self.draft)) {
            Ok((winner, generation)) => {
                if winner == Side::B {
                    self.held.copy_from_slice(&self.draft);
                }
                self.state = State::Open { winner, generation };
                self.slot().ok_or(NotKept::Unread)
            }
            Err(reason) => {
                self.state = State::Closed(reason);
                Err(reason)
            }
        }
    }

    pub fn close(&mut self, reason: NotKept) {
        self.state = State::Closed(reason);
    }

    pub fn not_kept(&self) -> Option<NotKept> {
        match self.state {
            State::Closed(reason) => Some(reason),
            State::Open { .. } | State::Writing { .. } => self.trouble,
        }
    }

    pub fn slot(&self) -> Option<Slot<'_>> {
        match self.state {
            State::Closed(_) => None,
            State::Open { .. } | State::Writing { .. } => Slot::parse(&self.held, &self.body, &self.place).ok(),
        }
    }

    /// A card was put in or a USB session ended.
    pub fn card_changed(&mut self) {
        self.failures = 0;
        self.trouble = None;
    }

    /// The medium's answer to whether `held` is still there.
    pub fn confirmed(&mut self, result: Result<(), MediumError>) {
        self.trouble = result.err().map(|error| match error {
            MediumError::Locked => NotKept::Locked,
            MediumError::Absent => NotKept::Absent,
            MediumError::NotOurs => NotKept::OtherCard,
            MediumError::Failed => NotKept::Unread,
        });
    }

    pub fn held(&self) -> Option<Held<'_>> {
        match self.state {
            State::Open { winner, .. } => Some(Held { side: winner, page: &self.held }),
            State::Closed(_) | State::Writing { .. } => None,
        }
    }

    /// Builds the next slot over the one that holds. `None` while nothing is due, something is in the way or nothing is kept.
    pub fn begin<const N: usize, T: SettingsTable>(&mut self, notes: &Notes<N>, table: &T, busy: Busy, now: Tick, power_off: bool) -> Option<Replace<'_>> {
        let State::Open { winner, generation: previous } = self.state else { return None };
        if self.trouble == Some(NotKept::Failing) || busy.any() || !(notes.due(now) || power_off && notes.any()) {
            return None;
        }
        let Some(generation) = previous.next() else {
            self.close(NotKept::Exhausted);
            return None;
        };
        let base = Slot::parse(&self.held, &self.body, &self.place).ok()?;
        let header = Header { generation, build: self.build, place: self.place, body: self.body };
        match build(&mut self.draft, &header, &base, &notes.pending(), table) {
            Ok(()) => {}
            Err(error) => {
                self.close(match error {
                    BuildError::TooLong => NotKept::TooLong,
                    BuildError::Forbidden(_) => NotKept::ForbiddenValue,
                });
                return None;
            }
        }
        let target = winner.other();
        self.state = State::Writing { target, generation, previous, stamp: notes.stamp() };
        Some(Replace { side: target, page: &self.draft, over: Held { side: winner, page: &self.held } })
    }

    /// The medium's answer to `begin`: `Ok` when the slot reads back as it was sent.
    pub fn finished<const N: usize>(&mut self, notes: &mut Notes<N>, result: Result<(), MediumError>, now: Tick) {
        let State::Writing { target, generation, previous, stamp } = self.state else { return };
        self.confirmed(result);
        if result.is_ok() {
            self.held.copy_from_slice(&self.draft);
            self.failures = 0;
            self.state = State::Open { winner: target, generation };
            notes.written(stamp);
            return;
        }
        self.state = State::Open { winner: target.other(), generation: previous };
        notes.try_again(now);
        if result == Err(MediumError::Failed) {
            self.failures += 1;
            self.trouble = (self.failures >= FAILURES_ALLOWED).then_some(NotKept::Failing);
        }
    }
}

/// One readable slot is enough beside a broken one. Any other fault closes both: the file is not ours to write.
fn choose(a: Result<Generation, Fault>, b: Result<Generation, Fault>) -> Result<(Side, Generation), NotKept> {
    for fault in [a, b].into_iter().filter_map(Result::err) {
        match fault {
            Fault::Broken => {}
            Fault::Newer => return Err(NotKept::NewerFormat),
            Fault::OtherBody => return Err(NotKept::OtherBody),
            Fault::Moved => return Err(NotKept::Moved),
            Fault::NotASlot => return Err(NotKept::NoFile),
            Fault::Malformed => return Err(NotKept::Broken),
        }
    }
    match (a, b) {
        (Ok(a), Ok(b)) if b > a => Ok((Side::B, b)),
        (Ok(a), _) => Ok((Side::A, a)),
        (Err(_), Ok(b)) => Ok((Side::B, b)),
        (Err(_), Err(_)) => Err(NotKept::Broken),
    }
}
