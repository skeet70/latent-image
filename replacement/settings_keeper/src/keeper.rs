use xm1_settings_file::notes::{Notes, Tick, Urgency};
use xm1_settings_file::record::Note;
use xm1_settings_file::store::{Busy, MediumError, NotKept};
use xm1_settings_table::{exposure_compensation, focus_point_x, focus_point_y, shutter_manual, shutter_priority};
use xm1_settings_table::{aperture_manual, aperture_priority, PropertyId, StoredCode, Table};

use crate::desk::{Answer, Desk};

/// The camera, from the settings task.
pub trait Body {
    fn now(&self) -> Tick;
    /// What holds a write, except for the shutter button.
    fn holds(&self) -> Busy;
    /// The value in the ordinary record, whatever the dial's position.
    fn ordinary(&self, id: PropertyId) -> StoredCode;
    /// Puts the values into the ordinary record and into the copies stock restores it from. The setter's hook does not see it.
    fn put(&mut self, settings: impl Iterator<Item = Note>);
    /// Tells the media task that something is asked for.
    fn tell_media(&mut self) -> bool;
    /// Has `Keeper::step` called in about a second.
    fn wake_later(&mut self);
    fn sleep(&mut self);
    /// The sign on the screens.
    fn show(&mut self, not_kept: Option<NotKept>);
}

/// How long the start waits for the slots, in `Body::sleep`s of a tick.
const START_TICKS: u32 = 100;

/// Set with a dial, one step after the other.
const DIALLED: [PropertyId; 7] = [exposure_compensation::ID, aperture_manual::ID, aperture_priority::ID, shutter_manual::ID, shutter_priority::ID,
    focus_point_x::ID, focus_point_y::ID];

/// The settings task's part.
pub struct Keeper<const N: usize> {
    table: &'static Table<N>,
    notes: Notes<N>,
    half_pressed: bool,
    card_out: bool,
    /// The camera has started. What is read from now on is not applied.
    started: bool,
    late: bool,
    not_kept: Option<NotKept>,
}

impl<const N: usize> Keeper<N> {
    pub const fn new(table: &'static Table<N>) -> Self {
        Self { table, notes: Notes::new(), half_pressed: false, card_out: false, started: false, late: false, not_kept: Some(NotKept::Unread) }
    }

    /// Before the settings task takes its first message. It has the slots read and applies them.
    ///
    /// # Safety
    /// Only the settings task calls this and `step`.
    pub unsafe fn start(&mut self, desk: &Desk, body: &mut impl Body) {
        let asked = body.tell_media();
        for _ in 0..START_TICKS {
            if !asked || !desk.starting() {
                break;
            }
            body.sleep();
        }
        unsafe { self.step(desk, body) };
        self.started = true;
    }

    /// The setter has been called for the owner. `before` is what the ordinary record held.
    pub fn set(&mut self, body: &impl Body, id: PropertyId, before: StoredCode, at_custom: bool) {
        let code = body.ordinary(id);
        // At C most values go into C's record.
        if at_custom && code == before {
            return;
        }
        let urgency = if DIALLED.contains(&id) { Urgency::Deferred } else { Urgency::Settled };
        let _ = self.notes.setting(self.table, Note { id, code }, urgency, body.now());
    }

    /// Stock took the whole record back.
    pub fn restored(&mut self, body: &impl Body) {
        self.notes.bank_restored(self.table, |id| body.ordinary(id), body.now());
    }

    pub fn half_pressed(&mut self, down: bool) {
        self.half_pressed = down;
    }

    /// The card pin moved.
    pub fn card_moved(&mut self) {
        self.card_out = true;
    }

    /// After each message and at each wake.
    ///
    /// # Safety
    /// See `start`.
    pub unsafe fn step(&mut self, desk: &Desk, body: &mut impl Body) {
        let now = body.now();
        let mut writes = !self.card_out;
        if let Some(shared) = unsafe { desk.settings_side() } {
            let store = &mut shared.store;
            if self.card_out {
                store.card_out();
            }
            match core::mem::replace(&mut shared.answer, Answer::None) {
                Answer::None => {}
                Answer::Written(answer) => store.finished(&mut self.notes, answer, now),
                Answer::Read(answer) => {
                    if let Ok(slot) = store.read(answer) {
                        if self.started { self.late = true } else { body.put(slot.settings(self.table)) }
                    }
                }
            }
            let busy = Busy { half_pressed: self.half_pressed, ..body.holds() };
            let asks = store.begin(&mut self.notes, busy, now, false).is_some();
            self.not_kept = store.not_kept(&self.notes, now);
            writes = store.writes();
            if asks {
                desk.ask();
                if !body.tell_media() {
                    // The media task has not run since.
                    if let Some(shared) = unsafe { desk.withdraw() } {
                        shared.store.finished(&mut self.notes, Err(MediumError::Busy), now);
                    }
                }
            }
        } else if self.notes.overdue(now) {
            self.not_kept = Some(NotKept::Overdue);
        }
        body.show(if self.card_out { Some(NotKept::OtherCard) } else { self.not_kept.or(self.late.then_some(NotKept::TooLate)) });
        if writes && self.notes.any() {
            body.wake_later();
        }
    }
}
