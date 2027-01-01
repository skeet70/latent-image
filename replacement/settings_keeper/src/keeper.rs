use xm1_settings_file::notes::{Notes, Tick, Urgency};
use xm1_settings_file::record::{CardNumber, Counter, Gains, Note, MEASURED};
use xm1_settings_file::store::{Busy, MediumError, NotKept};
use xm1_settings_table::{exposure_compensation, focus_point_x, focus_point_y, shutter_manual, shutter_priority};
use xm1_settings_table::{aperture_manual, aperture_priority, PropertyId, StoredCode, Table};

use crate::bank::{Custom, Dial, Reply, Request};
use crate::desk::{Answer, Desk};

/// The camera, from the settings task.
pub trait Body: Custom {
    fn now(&self) -> Tick;
    /// What holds a write, except for the shutter button.
    fn holds(&self) -> Busy;
    /// The value in the ordinary record, whatever the dial's position.
    fn ordinary(&self, id: PropertyId) -> StoredCode;
    /// Puts the values into the ordinary record and into the copies stock restores it from. The setter's hook does not see it.
    fn put(&mut self, settings: impl Iterator<Item = Note>);
    /// Has the camera work with the records as they are now. Stock did it for the last time before the card was read.
    fn take_up(&mut self);
    /// The pair stock numbers from: the last picture's, and the lowest the next one may follow.
    fn counter(&self) -> Counter;
    fn put_counter(&mut self, counter: Counter);
    /// What stock measured last for custom white balance.
    fn gains(&self) -> Gains;
    fn put_gains(&mut self, gains: Gains);
    /// A number no card has yet.
    fn new_card_number(&self) -> CardNumber;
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

/// How long switching off waits for a write. The longest of 32 slots measured on Body B took 202 ms.
const CLOSING_TICKS: u32 = 100;

/// Set with a dial, one step after the other.
const DIALLED: [PropertyId; 7] = [exposure_compensation::ID, aperture_manual::ID, aperture_priority::ID, shutter_manual::ID, shutter_priority::ID,
    focus_point_x::ID, focus_point_y::ID];

/// The settings task's part.
pub struct Keeper<const N: usize> {
    table: &'static Table<N>,
    notes: Notes<N>,
    dial: Dial,
    counter: Option<Counter>,
    gains: Option<Gains>,
    /// The camera has started. What is read from now on is not applied.
    started: bool,
    late: bool,
    not_kept: Option<NotKept>,
}

impl<const N: usize> Keeper<N> {
    pub const fn new(table: &'static Table<N>) -> Self {
        Self { table, notes: Notes::new(), dial: Dial::new(), counter: None, gains: None, started: false, late: false, not_kept: Some(NotKept::Unread) }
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
        desk.end_start(asked);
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
        let note = Note { id, code };
        if note == MEASURED && body.gains().are_measured() {
            self.notes.measured(body.gains(), body.now());
        }
        let _ = self.notes.setting(self.table, note, urgency, body.now());
    }

    /// Whether the dial has come to C or left it, a picture was taken or a white balance measured, since the last `step` that had the slots.
    pub fn has_news(&self, body: &impl Body) -> bool {
        self.dial.moved(body) || self.counter.is_some_and(|counter| counter != body.counter())
            || self.gains.is_some_and(|gains| gains != body.gains())
    }

    /// Stock took the whole record back.
    pub fn restored(&mut self, body: &impl Body) {
        self.notes.bank_restored(self.table, |id| body.ordinary(id), body.now());
    }

    /// The camera is about to switch off. Returns once every change is written, or the time is up. A write that failed is begun again at once.
    ///
    /// # Safety
    /// See `start`.
    pub unsafe fn write_now(&mut self, desk: &Desk, body: &mut impl Body) {
        for _ in 0..CLOSING_TICKS {
            unsafe { self.look(desk, body, true) };
            if !desk.writing() {
                break;
            }
            body.sleep();
        }
    }

    /// After each message and at each wake.
    ///
    /// # Safety
    /// See `start`.
    pub unsafe fn step(&mut self, desk: &Desk, body: &mut impl Body) {
        unsafe { self.look(desk, body, false) }
    }

    unsafe fn look(&mut self, desk: &Desk, body: &mut impl Body, at_once: bool) {
        let now = body.now();
        let card_moved = desk.has_card_moved();
        let mut writes = !card_moved;
        if let Some(shared) = unsafe { desk.settings_side() } {
            let store = &mut shared.store;
            if card_moved {
                store.card_out();
            }
            match core::mem::replace(&mut shared.answer, Answer::None) {
                Answer::None => {}
                Answer::Written(answer) => store.finished(&mut self.notes, answer, now),
                Answer::LaidOut(answer) => {
                    store.laid_out(&mut self.notes, answer);
                    body.reply(match answer {
                        Ok(()) => {
                            if store.slot().is_none_or(|slot| slot.counter().is_none()) {
                                self.notes.pictures_taken(body.counter(), 1, now);
                            }
                            Reply::Done
                        }
                        Err(MediumError::Busy) => Reply::NotNow,
                        Err(_) => Reply::NotKept,
                    });
                }
                Answer::Read(answer) => {
                    if let Ok(slot) = store.read(answer) {
                        if let Some(counter) = slot.counter().filter(|&counter| counter > body.counter()) {
                            body.put_counter(counter);
                        }
                        if self.started {
                            self.late = true;
                        } else {
                            if let Some(gains) = slot.gains() {
                                body.put_gains(gains);
                            }
                            body.put(slot.settings(self.table));
                            self.dial.start(&self.notes, &slot.bank(), body);
                            body.take_up();
                        }
                    }
                }
            }
            let busy = Busy { half_pressed: desk.is_half_pressed(), ..body.holds() };
            let counter = body.counter();
            if let Some(last) = self.counter.replace(counter).filter(|&last| last != counter) {
                let count = if last.folder == counter.folder { counter.file.saturating_sub(last.file).clamp(1, 255) } else { 1 };
                self.notes.pictures_taken(counter, count as u8, now);
            }
            let gains = body.gains();
            if self.gains.replace(gains).is_some_and(|last| last != gains) && gains.are_measured() {
                self.notes.measured(gains, now);
            }
            let lays_out = match body.request() {
                Some(Request::KeepOnCard) => Some(!busy.any() && store.claim(body.new_card_number())),
                Some(Request::Formatted) => Some(store.formatted(body.new_card_number(), &self.notes, !busy.any())),
                _ => None,
            };
            if lays_out == Some(false) {
                body.reply(Reply::NotNow);
            }
            let lays_out = lays_out == Some(true);
            // It is answered when the area is there.
            if !lays_out {
                self.dial.follow(&mut self.notes, store, body, busy.any(), now);
            }
            let asks = lays_out || store.begin(&mut self.notes, busy, now, at_once).is_some();
            self.not_kept = store.not_kept(&self.notes, now);
            writes = store.writes();
            if asks {
                desk.ask();
                if !body.tell_media() {
                    // The media task has not run since.
                    if let Some(shared) = unsafe { desk.withdraw() } {
                        if lays_out {
                            shared.store.laid_out(&mut self.notes, Err(MediumError::Busy));
                            body.reply(Reply::NotNow);
                        }
                        shared.store.finished(&mut self.notes, Err(MediumError::Busy), now);
                    }
                }
            }
        } else if self.notes.overdue(now) {
            self.not_kept = Some(NotKept::Overdue);
        }
        body.show(if card_moved { Some(NotKept::OtherCard) } else { self.not_kept.or(self.late.then_some(NotKept::TooLate)) });
        if writes && self.notes.any() {
            body.wake_later();
        }
    }
}
