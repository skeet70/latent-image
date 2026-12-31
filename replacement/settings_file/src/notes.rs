//! What the owner committed in this session, and when it is due.

use crate::record::{judge, Bank, BankEntry, Change, Changes, Counter, EntryChange, EntryIndex, Gains, Note, Verdict, BANK_ENTRIES};
use xm1_settings_table::{PropertyId, StoredCode, Table};

/// Kernel time in ticks of 10 ms. It wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick(pub u32);

impl Tick {
    fn after(self, ticks: u32) -> Self {
        Self(self.0.wrapping_add(ticks))
    }

    fn reached(self, deadline: Self) -> bool {
        self.0.wrapping_sub(deadline.0) < 1 << 31
    }
}

const SETTLED: u32 = 200;
const DEFERRED: u32 = 1000;
const OVERDUE: u32 = 6000;
const LONGEST_CAPTURE: u32 = 360_000;
const PICTURES: u8 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    /// A bank entry saved, renamed or cleared, or the default chosen.
    Now,
    /// A confirmed setting or a reset.
    Settled,
    /// Dials, the focus point, the bank entry in use.
    Deferred,
}

/// The change counter's value a slot was built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp(u32);

/// A value the table does not allow, or more settings than it has rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotInTable;

/// `N` is the length of the settings table.
pub struct Notes<const N: usize> {
    /// Kept after a write: stock can still take a stored value back.
    settings: [Change; N],
    count: usize,
    without_base: bool,
    entries: [EntryChange; BANK_ENTRIES],
    default: Option<Option<EntryIndex>>,
    current: Option<EntryIndex>,
    counter: Option<Counter>,
    gains: Option<Gains>,
    pictures: u8,
    changes: u32,
    settled: Option<Tick>,
    deferred: Option<Tick>,
    /// From when a change that is not stored counts as late.
    owed: Option<Tick>,
    /// The start of what is being taken.
    capture: Option<Tick>,
}

impl<const N: usize> Default for Notes<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Notes<N> {
    pub const fn new() -> Self {
        Self {
            settings: [Change { id: PropertyId(0), code: None }; N],
            count: 0,
            without_base: false,
            entries: [EntryChange::Kept; BANK_ENTRIES],
            default: None,
            current: None,
            counter: None,
            gains: None,
            pictures: 0,
            changes: 0,
            settled: None,
            deferred: None,
            owed: None,
            capture: None,
        }
    }

    /// A value the table does not allow takes the setting out of the overlay.
    pub fn setting(&mut self, table: &Table<N>, note: Note, urgency: Urgency, now: Tick) -> Result<(), NotInTable> {
        let change = match judge(table, note) {
            Verdict::Allowed => Change { id: note.id, code: Some(note.code) },
            Verdict::Forbidden => Change { id: note.id, code: None },
            Verdict::NotKept => return Err(NotInTable),
        };
        match self.settings[..self.count].binary_search_by_key(&note.id, |held| held.id) {
            Ok(at) => self.settings[at] = change,
            Err(_) if self.count == N => return Err(NotInTable),
            Err(at) => {
                self.settings.copy_within(at..self.count, at + 1);
                self.settings[at] = change;
                self.count += 1;
            }
        }
        self.changed(urgency, now);
        change.code.map(|_| ()).ok_or(NotInTable)
    }

    /// "Back to the camera's own settings".
    pub fn drop_settings(&mut self, now: Tick) {
        self.count = 0;
        self.without_base = true;
        self.changed(Urgency::Settled, now);
    }

    pub fn save_entry(&mut self, at: EntryIndex, entry: BankEntry, now: Tick) {
        self.entries[at.index()] = EntryChange::Saved(entry);
        self.changed(Urgency::Now, now);
    }

    pub fn clear_entry(&mut self, at: EntryIndex, now: Tick) {
        self.entries[at.index()] = EntryChange::Cleared;
        self.changed(Urgency::Now, now);
    }

    pub fn choose_default(&mut self, entry: Option<EntryIndex>, now: Tick) {
        self.default = Some(entry);
        self.changed(Urgency::Now, now);
    }

    pub fn use_entry(&mut self, entry: EntryIndex, now: Tick) {
        self.current = Some(entry);
        self.changed(Urgency::Deferred, now);
    }

    /// The gains in use with custom white balance.
    pub fn measured(&mut self, gains: Gains, now: Tick) {
        self.gains = Some(gains);
        self.changed(Urgency::Settled, now);
    }

    /// The last picture's number, after `count` new ones.
    pub fn pictures_taken(&mut self, counter: Counter, count: u8, now: Tick) {
        self.counter = Some(counter);
        self.pictures = self.pictures.saturating_add(count);
        // Each picture of a series puts the write off, up to a number of them.
        if self.pictures < PICTURES || self.settled.is_none() {
            self.changed(Urgency::Settled, now);
        } else {
            self.changes = self.changes.wrapping_add(1);
        }
    }

    /// Stock restored the whole bank; `ordinary` reads a setting's value from it. One the table does not allow leaves
    /// the overlay.
    pub fn bank_restored(&mut self, table: &Table<N>, ordinary: impl Fn(PropertyId) -> StoredCode, now: Tick) {
        let mut taken_back = false;
        for held in &mut self.settings[..self.count] {
            let note = Note { id: held.id, code: ordinary(held.id) };
            let code = (judge(table, note) == Verdict::Allowed).then_some(note.code);
            taken_back |= held.code != code;
            held.code = code;
        }
        if taken_back {
            self.changed(Urgency::Settled, now);
        }
    }

    fn changed(&mut self, urgency: Urgency, now: Tick) {
        self.changes = self.changes.wrapping_add(1);
        let (deadline, due) = match urgency {
            Urgency::Now => (&mut self.settled, now),
            Urgency::Settled => (&mut self.settled, now.after(SETTLED)),
            Urgency::Deferred => (&mut self.deferred, now.after(DEFERRED)),
        };
        *deadline = Some(due);
        self.owed = Some(due);
    }

    pub fn due(&self, now: Tick) -> bool {
        [self.settled, self.deferred].into_iter().flatten().any(|deadline| now.reached(deadline))
    }

    /// Whether something is being taken, which holds the write. A hold of more than an hour counts as one never lifted.
    pub fn capturing(&mut self, running: bool, now: Tick) {
        self.capture = running.then(|| self.capture.unwrap_or(now));
        if self.capture.is_some_and(|since| !now.reached(since.after(LONGEST_CAPTURE))) {
            self.owed = self.owed.map(|_| now);
        }
    }

    /// A change has been due for a minute since the last change and the last picture or clip.
    pub fn overdue(&self, now: Tick) -> bool {
        self.owed.is_some_and(|due| now.reached(due.after(OVERDUE)))
    }

    /// At power-off everything noted is due.
    pub fn any(&self) -> bool {
        self.settled.is_some() || self.deferred.is_some()
    }

    /// The entry with this session's changes over `base`.
    pub fn entry(&self, base: &Bank, at: EntryIndex) -> Option<BankEntry> {
        match self.entries[at.index()] {
            EntryChange::Kept => base.entry(at),
            EntryChange::Cleared => None,
            EntryChange::Saved(entry) => Some(entry),
        }
    }

    pub fn default_entry(&self, base: &Bank) -> Option<EntryIndex> {
        self.default.unwrap_or(base.default()).filter(|&at| self.entry(base, at).is_some())
    }

    pub fn current_entry(&self, base: &Bank) -> Option<EntryIndex> {
        self.current.or(base.current()).filter(|&at| self.entry(base, at).is_some())
    }

    pub fn stamp(&self) -> Stamp {
        Stamp(self.changes)
    }

    pub fn pending(&self) -> Changes<'_> {
        Changes {
            settings: &self.settings[..self.count],
            without_base: self.without_base,
            entries: &self.entries,
            default: self.default,
            current: self.current,
            counter: self.counter,
            gains: self.gains,
        }
    }

    /// The slot built at `stamp` is stored.
    pub fn written(&mut self, stamp: Stamp) {
        if stamp != self.stamp() {
            self.owed = self.settled.or(self.deferred);
            return;
        }
        self.without_base = false;
        self.entries.fill(EntryChange::Kept);
        self.default = None;
        self.current = None;
        self.counter = None;
        self.gains = None;
        self.pictures = 0;
        self.settled = None;
        self.deferred = None;
        self.owed = None;
    }

    pub fn try_again(&mut self, now: Tick) {
        self.settled = None;
        self.deferred = Some(now.after(DEFERRED));
    }
}
