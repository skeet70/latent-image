//! The two slots: which one holds, which one is written next, and when nothing may be written.

use crate::notes::{Notes, Stamp, Tick};
use crate::record::{build, card_of, BodyIdentity, BuildId, Fault, Generation, Header, Record, Side, Slot, RECORD_BYTES};

/// Why the settings are not being kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotKept {
    /// No candidates were read, or a slot could not be.
    Unread,
    NoArea,
    OtherBody,
    NewerFormat,
    Broken,
    OtherCard,
    /// The slot to write holds a sector that is not ours.
    Damaged,
    Locked,
    Absent,
    Exhausted,
    TooLong,
    Failing,
}

/// Why a medium did not do what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediumError {
    Locked,
    Absent,
    /// The card is another one, or its area is gone.
    NotOurs,
    Damaged,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable {
    Both,
    Only(Side),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Closed(NotKept),
    /// `held` is loaded, and nothing is written until the next start.
    ReadOnly(NotKept),
    Open { winner: Side, generation: Generation },
    Writing { target: Side, generation: Generation, previous: Generation, stamp: Stamp },
}

/// Why nothing is written while the store is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Obstacle {
    /// The next try may pass.
    Passing(NotKept),
    /// Waits for `confirmed(Ok)` or another card.
    Card(NotKept),
    /// Two writes in a row failed. Waits for another card.
    Failing,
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
    pub record: &'a Record,
}

/// A slot to put on the medium, read back and compare.
pub struct Replace<'a> {
    pub side: Side,
    pub record: &'a Record,
    pub over: Held<'a>,
}

pub struct Store {
    held: Record,
    draft: Record,
    body: BodyIdentity,
    build: BuildId,
    state: State,
    failures: u8,
    obstacle: Option<Obstacle>,
}

const FAILURES_ALLOWED: u8 = 2;

impl Store {
    pub const fn new(body: BodyIdentity, build: BuildId) -> Self {
        Self {
            held: [0; RECORD_BYTES],
            draft: [0; RECORD_BYTES],
            body,
            build,
            state: State::Closed(NotKept::Unread),
            failures: 0,
            obstacle: None,
        }
    }

    /// The buffers for the two candidates, A then B. What was held is gone.
    pub fn candidates(&mut self) -> [&mut Record; 2] {
        self.state = State::Closed(NotKept::Unread);
        self.card_changed();
        [&mut self.held, &mut self.draft]
    }

    /// The medium's answer to reading the candidates.
    pub fn read(&mut self, answer: Result<Readable, MediumError>) -> Result<Slot<'_>, NotKept> {
        let generation = |record| Slot::parse(record, &self.body).map(|slot| slot.generation());
        let chosen = match answer {
            Ok(Readable::Both) => choose(generation(&self.held), generation(&self.draft)).map(|(side, generation)| (side, State::Open { winner: side, generation })),
            // The other slot may be the newer one.
            Ok(Readable::Only(side)) => Ok((side, State::ReadOnly(NotKept::Unread))),
            Err(MediumError::NotOurs) => Err(NotKept::NoArea),
            Err(MediumError::Absent) => Err(NotKept::Absent),
            Err(MediumError::Locked | MediumError::Damaged | MediumError::Failed) => Err(NotKept::Unread),
        };
        self.state = match chosen {
            Ok((side, state)) => {
                if side == Side::B {
                    self.held.copy_from_slice(&self.draft);
                }
                state
            }
            Err(reason) => State::Closed(reason),
        };
        match self.state {
            State::Closed(reason) => Err(reason),
            _ => self.slot().ok_or(NotKept::Unread),
        }
    }

    pub fn not_kept(&self) -> Option<NotKept> {
        match self.state {
            State::Closed(reason) | State::ReadOnly(reason) => Some(reason),
            State::Open { .. } | State::Writing { .. } => self.obstacle.map(|obstacle| match obstacle {
                Obstacle::Passing(reason) | Obstacle::Card(reason) => reason,
                Obstacle::Failing => NotKept::Failing,
            }),
        }
    }

    pub fn slot(&self) -> Option<Slot<'_>> {
        match self.state {
            State::Closed(_) => None,
            _ => Slot::parse(&self.held, &self.body).ok(),
        }
    }

    pub fn held(&self) -> Option<Held<'_>> {
        match self.state {
            State::Open { winner, .. } => Some(Held { side: winner, record: &self.held }),
            _ => None,
        }
    }

    /// A card was put in. The attach that follows a failed write is not that.
    pub fn card_changed(&mut self) {
        self.failures = 0;
        self.obstacle = None;
    }

    /// The medium's answer to whether `held` is still there.
    pub fn confirmed(&mut self, answer: Result<(), MediumError>) {
        if self.obstacle == Some(Obstacle::Failing) {
            return;
        }
        self.obstacle = answer.err().map(|error| match error {
            MediumError::Locked => Obstacle::Passing(NotKept::Locked),
            MediumError::Absent => Obstacle::Passing(NotKept::Absent),
            MediumError::Failed => Obstacle::Passing(NotKept::Unread),
            MediumError::NotOurs => Obstacle::Card(NotKept::OtherCard),
            MediumError::Damaged => Obstacle::Card(NotKept::Damaged),
        });
    }

    /// Builds the next slot over the one that holds. `None` while nothing is due, something is in the way or nothing is kept.
    pub fn begin<const N: usize>(&mut self, notes: &mut Notes<N>, busy: Busy, now: Tick, power_off: bool) -> Option<Replace<'_>> {
        let State::Open { winner, generation: previous } = self.state else { return None };
        if matches!(self.obstacle, Some(Obstacle::Card(_) | Obstacle::Failing)) || busy.any() || !(notes.due(now) || power_off && notes.any()) {
            return None;
        }
        let Some(generation) = previous.next() else {
            self.state = State::ReadOnly(NotKept::Exhausted);
            return None;
        };
        let base = Slot::parse(&self.held, &self.body).ok()?;
        let header = Header { generation, build: self.build, card: card_of(&self.held), body: self.body };
        if build(&mut self.draft, &header, &base, &notes.pending()).is_err() {
            self.obstacle = Some(Obstacle::Passing(NotKept::TooLong));
            notes.try_again(now);
            return None;
        }
        let target = winner.other();
        self.state = State::Writing { target, generation, previous, stamp: notes.stamp() };
        Some(Replace { side: target, record: &self.draft, over: Held { side: winner, record: &self.held } })
    }

    /// The medium's answer to `begin`: `Ok` when the slot reads back as it was sent.
    pub fn finished<const N: usize>(&mut self, notes: &mut Notes<N>, answer: Result<(), MediumError>, now: Tick) {
        let State::Writing { target, generation, previous, stamp } = self.state else { return };
        self.confirmed(answer);
        if answer.is_ok() {
            self.held.copy_from_slice(&self.draft);
            self.failures = 0;
            self.state = State::Open { winner: target, generation };
            notes.written(stamp);
            return;
        }
        self.state = State::Open { winner: target.other(), generation: previous };
        notes.try_again(now);
        if answer == Err(MediumError::Failed) {
            self.failures += 1;
            self.obstacle = (self.failures >= FAILURES_ALLOWED).then_some(Obstacle::Failing);
        }
    }
}

/// One whole slot is enough beside a broken one. Any other fault closes both: the slots are not ours to write.
fn choose(a: Result<Generation, Fault>, b: Result<Generation, Fault>) -> Result<(Side, Generation), NotKept> {
    for fault in [a, b].into_iter().filter_map(Result::err) {
        match fault {
            Fault::Broken => {}
            Fault::Newer => return Err(NotKept::NewerFormat),
            Fault::OtherBody => return Err(NotKept::OtherBody),
            Fault::NotASlot | Fault::Malformed => return Err(NotKept::Broken),
        }
    }
    match (a, b) {
        (Ok(a), Ok(b)) if b > a => Ok((Side::B, b)),
        (Ok(a), _) => Ok((Side::A, a)),
        (Err(_), Ok(b)) => Ok((Side::B, b)),
        (Err(_), Err(_)) => Err(NotKept::Broken),
    }
}
