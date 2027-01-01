//! The two slots: which one holds, which one is written next, and when nothing may be written.

use crate::notes::{Notes, Stamp, Tick};
use crate::record::{build, card_of, empty_record, BodyIdentity, CardNumber, BuildId, Fault, Generation, Header, Record, RecordCrc, Side, Slot, RECORD_BYTES};

/// Why the settings are not being kept.
/// The screens show the numbers' texts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NotKept {
    /// No candidates were read, or a slot could not be.
    Unread = 1,
    NoArea,
    OtherBody,
    NewerFormat,
    Broken,
    /// The card went out, or the one in the camera is not the one last read or written.
    OtherCard,
    /// The slot to write holds a sector that is not ours.
    Damaged,
    Locked,
    Absent,
    Exhausted,
    TooLong,
    /// The last try to read or write failed.
    Failing,
    /// No change for a minute, one is due, and nothing is being taken or a capture has lasted for an hour.
    Overdue,
    /// The candidates were read after the camera had started with its own settings.
    TooLate,
    /// The card has no area and can get one. The owner has not agreed.
    Unclaimed,
}

/// Why a medium did not do what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediumError {
    Locked,
    Absent,
    /// The card is another one, or its area is gone.
    NotOurs,
    /// The card has no area and can get one.
    Unclaimed,
    Damaged,
    Failed,
    /// A transfer held the media task for longer than a good one can. None follows until the next start.
    TooSlow,
    /// Nothing was tried, because something else used the card.
    Busy,
}

/// What the medium found in a slot at a start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// Every sector is ours. A cut can have left a record that is not whole.
    Ours,
    /// A sector is not ours.
    Foreign,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Closed(NotKept),
    /// The owner has agreed, and the area is being laid out.
    Claiming(CardNumber),
    /// The camera has formatted the card. The area is being laid out again with `draft` in both slots.
    Returning { card: CardNumber, stamp: Stamp },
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
    /// Two tries in a row failed, reading or writing. Lasts until the next start.
    Failing,
}

/// What a write waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Busy {
    pub pictures_open: bool,
    pub armed: bool,
    pub half_pressed: bool,
    /// From before a computer can write to the card until the next mount has read sector 0.
    pub usb_session: bool,
}

impl Busy {
    /// An exposure or a clip, which may take longer than a minute.
    fn capturing(&self) -> bool {
        self.pictures_open || self.armed || self.half_pressed
    }

    pub fn any(self) -> bool {
        self.pictures_open || self.armed || self.half_pressed || self.usb_session
    }
}

/// The slot last read or written, as the medium must still have it.
pub struct Held<'a> {
    pub side: Side,
    pub record: &'a Record,
}

/// An area to lay out where there is none. Without a record the slots are empty.
pub struct Layout<'a> {
    pub card: CardNumber,
    pub body: &'a BodyIdentity,
    pub record: Option<&'a Record>,
}

/// A slot to put on the medium, read back and compare.
pub struct Replace<'a> {
    pub side: Side,
    pub record: &'a Record,
    pub over: Held<'a>,
    /// An earlier try that failed, which can stand in the slot all the same.
    pub tried: Option<RecordCrc>,
}

/// A start makes a new one, and new `Notes` with it: notes of an earlier start would reach another card.
pub struct Store {
    held: Record,
    draft: Record,
    body: BodyIdentity,
    build: BuildId,
    state: State,
    failed_writes: u8,
    failed_looks: u8,
    obstacle: Option<Obstacle>,
    tried: Option<RecordCrc>,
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
            failed_writes: 0,
            failed_looks: 0,
            obstacle: None,
            tried: None,
        }
    }

    /// Whose settings are read and by which build they are written. Before `candidates`.
    pub fn identify(&mut self, body: BodyIdentity, build: BuildId) {
        self.body = body;
        self.build = build;
    }

    /// The buffers for the two candidates, A then B, at a start.
    pub fn candidates(&mut self) -> [&mut Record; 2] {
        self.state = State::Closed(if self.card_is_out() { NotKept::OtherCard } else { NotKept::Unread });
        [&mut self.held, &mut self.draft]
    }

    /// The medium's answer to reading the candidates.
    pub fn read(&mut self, answer: Result<[Reading; 2], MediumError>) -> Result<Slot<'_>, NotKept> {
        if self.card_is_out() {
            return Err(NotKept::OtherCard);
        }
        let generation = |record| Slot::parse(record, &self.body).map(|slot| slot.generation());
        // Beside a slot that is not ours or cannot be read, the other one may be the older.
        let alone = |side, record, reason| match choose(generation(record), Err(Fault::Broken)) {
            Ok(_) => Ok((side, State::ReadOnly(reason))),
            Err(NotKept::Broken) => Err(reason),
            Err(fault) => Err(fault),
        };
        let chosen = match answer {
            Ok([Reading::Ours, Reading::Ours]) => {
                choose(generation(&self.held), generation(&self.draft)).map(|(side, generation)| (side, State::Open { winner: side, generation }))
            }
            Ok([Reading::Ours, Reading::Foreign]) => alone(Side::A, &self.held, NotKept::Damaged),
            Ok([Reading::Ours, Reading::Unreadable]) => alone(Side::A, &self.held, NotKept::Unread),
            Ok([Reading::Foreign, Reading::Ours]) => alone(Side::B, &self.draft, NotKept::Damaged),
            Ok([Reading::Unreadable, Reading::Ours]) => alone(Side::B, &self.draft, NotKept::Unread),
            Ok([Reading::Foreign, Reading::Foreign]) => Err(NotKept::Damaged),
            Ok(_) => Err(NotKept::Unread),
            Err(MediumError::NotOurs) => Err(NotKept::NoArea),
            Err(MediumError::Unclaimed) => Err(NotKept::Unclaimed),
            Err(MediumError::Absent) => Err(NotKept::Absent),
            Err(MediumError::Locked | MediumError::Damaged | MediumError::Failed | MediumError::TooSlow | MediumError::Busy) => Err(NotKept::Unread),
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

    pub fn not_kept<const N: usize>(&self, notes: &Notes<N>, now: Tick) -> Option<NotKept> {
        match self.state {
            State::Closed(NotKept::Unclaimed) if self.obstacle == Some(Obstacle::Passing(NotKept::Locked)) => Some(NotKept::Locked),
            State::Closed(reason) | State::ReadOnly(reason) => Some(reason),
            State::Claiming(_) => Some(NotKept::Unclaimed),
            State::Returning { .. } => Some(NotKept::NoArea),
            State::Open { .. } | State::Writing { .. } => match self.obstacle {
                Some(Obstacle::Passing(reason)) => Some(reason),
                Some(Obstacle::Failing) => Some(NotKept::Failing),
                None => notes.overdue(now).then_some(NotKept::Overdue),
            },
        }
    }

    pub fn slot(&self) -> Option<Slot<'_>> {
        match self.state {
            State::Closed(_) | State::Claiming(_) => None,
            _ => Slot::parse(&self.held, &self.body).ok(),
        }
    }

    /// What to confirm after a mount. Nothing once the card is given up.
    pub fn held(&self) -> Option<Held<'_>> {
        match self.state {
            State::Open { winner, .. } if self.obstacle != Some(Obstacle::Failing) => Some(Held { side: winner, record: &self.held }),
            _ => None,
        }
    }

    /// The card was taken out. No card's slots are read or written until the next start, and what was loaded stays.
    /// The attach that follows a transfer and a USB session are not this.
    pub fn card_out(&mut self) {
        self.state = match self.state {
            State::Closed(_) | State::Claiming(_) => State::Closed(NotKept::OtherCard),
            _ => State::ReadOnly(NotKept::OtherCard),
        };
    }

    fn card_is_out(&self) -> bool {
        matches!(self.state, State::Closed(NotKept::OtherCard) | State::ReadOnly(NotKept::OtherCard))
    }

    /// The medium's answer to whether `held` is still there.
    pub fn confirmed(&mut self, answer: Result<(), MediumError>) {
        if self.obstacle == Some(Obstacle::Failing) {
            return;
        }
        let failed = answer == Err(MediumError::Failed);
        self.failed_looks = if failed { self.failed_looks + 1 } else { 0 };
        self.answered(answer, self.failed_looks);
    }

    fn answered(&mut self, answer: Result<(), MediumError>, failures: u8) {
        let Err(error) = answer else {
            self.obstacle = None;
            return;
        };
        self.obstacle = Some(match error {
            MediumError::Busy => return,
            MediumError::NotOurs | MediumError::Unclaimed => return self.card_out(),
            MediumError::Locked => Obstacle::Passing(NotKept::Locked),
            MediumError::Absent => Obstacle::Passing(NotKept::Absent),
            MediumError::Damaged => Obstacle::Passing(NotKept::Damaged),
            MediumError::Failed if failures < FAILURES_ALLOWED => Obstacle::Passing(NotKept::Failing),
            MediumError::Failed | MediumError::TooSlow => Obstacle::Failing,
        });
    }

    /// The owner agrees to an area on a card that has none. `false` if this card gets none.
    pub fn claim(&mut self, card: CardNumber) -> bool {
        let claims = self.state == State::Closed(NotKept::Unclaimed);
        if claims {
            self.state = State::Claiming(card);
        }
        claims
    }

    /// The camera has formatted the card it was switched on with. `ready` says whether the card can be written now; if not,
    /// this is asked for again. `false` also if no settings from this card are held.
    pub fn formatted<const N: usize>(&mut self, card: CardNumber, notes: &Notes<N>, ready: bool) -> bool {
        if !matches!(self.state, State::Open { .. } | State::ReadOnly(_)) {
            return false;
        }
        // An ordinary write would find the marker gone and take the card for another one.
        self.state = State::ReadOnly(NotKept::NoArea);
        self.obstacle = None;
        let Some(base) = Slot::parse(&self.held, &self.body).ok().filter(|_| ready) else { return false };
        let header = Header { generation: Generation(1), build: self.build, card, body: self.body };
        if build(&mut self.draft, &header, &base, &notes.pending()).is_err() {
            self.state = State::ReadOnly(NotKept::TooLong);
            return false;
        }
        self.state = State::Returning { card, stamp: notes.stamp() };
        true
    }

    /// What `claim` or `formatted` asked for, until `laid_out`.
    pub fn layout(&self) -> Option<Layout<'_>> {
        let (card, record) = match self.state {
            State::Claiming(card) => (card, None),
            State::Returning { card, .. } => (card, Some(&self.draft)),
            _ => return None,
        };
        Some(Layout { card, body: &self.body, record })
    }

    /// The medium's answer to `layout`. After a failure the next start finishes what was begun.
    pub fn laid_out<const N: usize>(&mut self, notes: &mut Notes<N>, answer: Result<(), MediumError>) {
        let card = match self.state {
            State::Claiming(card) => card,
            State::Returning { stamp, .. } => return self.returned(notes, answer, stamp),
            _ => return,
        };
        self.state = match answer {
            Ok(()) => {
                empty_record(card, &mut self.held);
                self.obstacle = None;
                State::Open { winner: Side::A, generation: Generation(0) }
            }
            Err(error @ (MediumError::Busy | MediumError::Locked)) => {
                self.obstacle = (error == MediumError::Locked).then_some(Obstacle::Passing(NotKept::Locked));
                State::Closed(NotKept::Unclaimed)
            }
            Err(MediumError::NotOurs) => State::Closed(NotKept::NoArea),
            Err(_) => State::Closed(NotKept::Failing),
        };
    }

    fn returned<const N: usize>(&mut self, notes: &mut Notes<N>, answer: Result<(), MediumError>, stamp: Stamp) {
        self.state = match answer {
            Ok(()) => {
                self.held.copy_from_slice(&self.draft);
                (self.failed_writes, self.failed_looks, self.tried) = (0, 0, None);
                notes.written(stamp);
                State::Open { winner: Side::A, generation: Generation(1) }
            }
            Err(MediumError::Busy | MediumError::Locked | MediumError::NotOurs) => State::ReadOnly(NotKept::NoArea),
            Err(_) => State::ReadOnly(NotKept::Failing),
        };
    }

    /// Builds the next slot over the one that holds. `None` while nothing is due, something is in the way or nothing is kept.
    pub fn begin<const N: usize>(&mut self, notes: &mut Notes<N>, busy: Busy, now: Tick, power_off: bool) -> Option<Replace<'_>> {
        notes.capturing(busy.capturing(), now);
        let State::Open { winner, generation: previous } = self.state else { return None };
        if self.obstacle == Some(Obstacle::Failing) || busy.any() || !(notes.due(now) || power_off && notes.any()) {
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
        self.replacing()
    }

    /// What `begin` asked for, until `finished`.
    pub fn replacing(&self) -> Option<Replace<'_>> {
        let State::Writing { target, .. } = self.state else { return None };
        Some(Replace { side: target, record: &self.draft, over: Held { side: target.other(), record: &self.held }, tried: self.tried })
    }

    /// Whether a change can still reach the card before the next start.
    pub fn writes(&self) -> bool {
        matches!(self.state, State::Open { .. } | State::Writing { .. }) && self.obstacle != Some(Obstacle::Failing)
    }

    /// The medium's answer to `begin`: `Ok` when the slot reads back as it was sent. A request that was refused or
    /// dropped is answered with an error too, or nothing is written again.
    pub fn finished<const N: usize>(&mut self, notes: &mut Notes<N>, answer: Result<(), MediumError>, now: Tick) {
        let State::Writing { target, generation, previous, stamp } = self.state else { return };
        self.failed_writes += u8::from(answer == Err(MediumError::Failed));
        self.answered(answer, self.failed_writes);
        if self.card_is_out() {
            return;
        }
        if answer.is_ok() {
            self.held.copy_from_slice(&self.draft);
            self.failed_writes = 0;
            self.tried = None;
            self.state = State::Open { winner: target, generation };
            notes.written(stamp);
            return;
        }
        if answer == Err(MediumError::Damaged) {
            self.state = State::ReadOnly(NotKept::Damaged);
            return;
        }
        if answer == Err(MediumError::Failed) {
            self.tried = Some(RecordCrc::of(&self.draft));
        }
        self.state = State::Open { winner: target.other(), generation: previous };
        notes.try_again(now);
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
