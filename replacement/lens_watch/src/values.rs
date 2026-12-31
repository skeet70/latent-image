//! The lens's status every 40 ticks, and the values that others want when it changes.
use crate::memory::{Watched, VALUES};
use crate::shared::{Callback, Shared};
use crate::watch::{take, Ask, Outcome, Request, Services, Status, Value, Watching};

/// Both bytes of a value 0, only the new one not 0, only the old one not 0, neither 0.
const CHANGES: [[(u32, u32); 2]; 2] = [[(1, 1), (8, 2)], [(4, 4), (2, 8)]];
const MOST_CHANGES: u32 = 15;

/// The value is due, with the change that made it so.
fn due(value: &Watched, before: u8, now: u8) -> bool {
    let changes = value.changes.get();
    if changes == 0 || value.left.get() != 0 { return false; }
    value.left.set(value.interval.get());
    let (wanted, change) = CHANGES[usize::from(before != 0)][usize::from(now != 0)];
    let due = changes <= MOST_CHANGES && changes & wanted != 0;
    if due { value.change.set(change); }
    due
}

/// A value's place, and its byte in the status.
const STATUS_ORDER: [(usize, usize); 15] = [(1, 13), (2, 12), (3, 11), (32, 11), (4, 10), (5, 9), (6, 8), (7, 7), (8, 6), (9, 5), (10, 4), (11, 3), (12, 2), (13, 1), (14, 0)];
/// The value that takes place 9's byte from interface version 2.50 on.
const NINTH_LATER: usize = 15;
const LATER: [u8; 2] = [2, 0x50];
const MORE_ORDER: [(usize, usize); 15] = [(16, 5), (17, 6), (18, 7), (19, 8), (20, 9), (21, 10), (22, 11), (23, 12), (24, 13), (25, 14), (26, 15), (27, 3), (28, 2), (29, 1), (30, 0)];
const MORE_AT: usize = 16;

impl Value {
    /// Its answer's bytes in the status.
    pub(crate) fn bytes(self, status: &[Shared<u8>]) -> impl Iterator<Item = &Shared<u8>> {
        let (start, end) = self.span();
        status.iter().take(end).skip(start)
    }
    const fn span(self) -> (usize, usize) {
        match self {
            Self::Status => (0, 14),
            Self::Asked7214 => (14, 16),
            Self::Asked7215 => (16, 32),
            Self::Focus => (32, 34),
            Self::RingCount => (34, 36),
            Self::Iris => (36, 40),
            Self::Asked720f => (40, 44),
            Self::Asked7210 => (44, 47),
            Self::Asked7217 => (47, 56),
            Self::Asked7211 => (56, 58),
        }
    }
}

impl<S: Services> Watching<'_, S> {
    fn asked(&self, place: usize) -> bool { self.memory.watch.asked.get(place).is_some_and(|asked| asked.get() == 1) }
    fn set_asked(&self, place: usize, asked: bool) { if let Some(word) = self.memory.watch.asked.get(place) { word.set(u32::from(asked)); } }
    #[inline(never)]
    fn anything_asked(&self) -> bool { (1..VALUES).any(|place| self.asked(place)) }
    #[inline(never)]
    fn ask_for(&mut self, value: Value) {
        self.services.ask(Ask::Value(value));
        self.set_asked(value.place(), true);
    }

    pub(crate) fn tick(&mut self) {
        let watch = self.memory.watch;
        if self.payload(0) != 1 || watch.polling.get() == 0 { return; }
        let locked = self.services.lock();
        for value in &watch.values {
            let left = value.left.get();
            if value.changes.get() != 0 && left != 0 { value.left.set(left - 1); }
        }
        self.services.unlock(locked);
        if self.asked(0) || self.anything_asked() { return; }
        self.set_asked(0, true);
        self.services.ask(Ask::Value(Value::Status));
        let value = &watch.values[Value::Asked7211.place()];
        if watch.resumed.get() == 0 && value.changes.get() != 0 && value.left.get() == 0 {
            value.left.set(value.interval.get());
            self.set_asked(Value::Asked7211.place(), true);
            self.services.ask(Ask::Value(Value::Asked7211));
        }
    }
    pub(crate) fn pause(&mut self) {
        let watch = self.memory.watch;
        watch.polling.set(0);
        if watch.poll_timer.get() != 0 {
            self.services.cancel_timer(watch.poll_timer.get());
            watch.poll_timer.set(0);
        }
        let caller = Callback(self.payload(0));
        if (self.asked(0) || self.anything_asked()) && watch.pause_caller.get() == Callback::NONE { return watch.pause_caller.set(caller); }
        if let Some(caller) = caller.given() { self.services.call(caller, None); }
    }
    pub(crate) fn poll(&mut self) {
        let watch = self.memory.watch;
        if watch.polling_wanted.get() == 1 {
            watch.polling.set(1);
            if watch.poll_timer.get() == 0 { self.start_poll_timer(); }
        }
        if let Some(caller) = Callback(self.payload(0)).given() { self.services.call(caller, None); }
    }

    #[inline(never)]
    pub(crate) fn valued(&mut self) {
        if self.payload(1) != Status::DONE.0 { return self.lost(self.payload(1)); }
        let watch = self.memory.watch;
        let value = Value::ALL.into_iter().find(|value| *value as u32 == self.payload(0));
        let mut changed = [false; VALUES];
        match value {
            Some(Value::Status) => self.status_changed(&mut changed),
            Some(Value::Asked7215) => {
                self.set_asked(Value::Asked7215.place(), false);
                for (place, byte) in MORE_ORDER { self.judge(place, MORE_AT + byte, byte); }
            }
            Some(value) => {
                self.set_asked(value.place(), false);
                if let Some(changed) = changed.get_mut(value.place()) { *changed = true; }
            }
            None => {}
        }
        let locked = self.services.lock();
        if let Some(value) = value { for (at, byte) in value.bytes(&watch.status).enumerate() { byte.set(self.answer_byte(at)); } }
        self.services.unlock(locked);
        if value == Some(Value::Status) {
            let locked = self.services.lock();
            watch.status_known.set(1);
            let caller = take(&watch.status_caller);
            self.services.unlock(locked);
            if let Some(caller) = caller { self.services.call(caller, None); }
        }
        for (place, (value, changed)) in watch.values.iter().zip(changed).enumerate() {
            if !changed { continue; }
            let caller = if place == Value::Iris.place() { take(&value.caller) } else { value.caller.get().given() };
            if let Some(caller) = caller { self.services.call(caller, None); }
        }
        if watch.pause_caller.get() != Callback::NONE && !self.asked(0) && !self.anything_asked() {
            if let Some(caller) = take(&watch.pause_caller) { self.services.call(caller, None); }
        }
    }
    fn judge(&self, place: usize, before: usize, now: usize) -> bool {
        let watch = self.memory.watch;
        let before = watch.status.get(before).map_or(0, Shared::get);
        let Some(value) = watch.values.get(place) else { return false };
        let due = due(value, before, self.answer_byte(now));
        value.due.set(u32::from(due));
        due
    }
    #[inline(never)]
    fn status_changed(&mut self, changed: &mut [bool; VALUES]) {
        let watch = self.memory.watch;
        self.set_asked(0, false);
        let page = &self.memory.camera.page;
        let later = self.memory.class.byte_9.get() == 1 && page[0x53].get() >= LATER[0] && page[0x54].get() >= LATER[1];
        for (place, byte) in STATUS_ORDER { self.judge(if place == 9 && later { NINTH_LATER } else { place }, byte, byte); }
        let ring = &watch.values[Value::Asked7214.place()];
        if watch.ring_wanted.get() == 1 {
            ring.due.set(1);
            watch.ring_wanted.set(0);
        }
        let resumed = watch.resumed.get() != 0;
        let due = |place: usize| watch.values.get(place).is_some_and(|value| value.due.get() == 1);
        for value in [Value::Focus, Value::Iris] { if due(value.place()) && !resumed { self.ask_for(value); } }
        if due(3) {
            changed[3] = true;
            watch.unused_3d0.set(0);
        }
        if due(Value::Asked720f.place()) && !resumed { self.ask_for(Value::Asked720f); }
        if due(Value::RingCount.place()) {
            if self.memory.class.sends_ring_count.get() != 1 { changed[Value::RingCount.place()] = true; }
            else if self.answer_byte(10) != 0 { self.ask_for(Value::RingCount); }
        }
        if due(Value::Asked7214.place()) { self.ask_for(Value::Asked7214); }
        let moved = &watch.values[Value::Asked7210.place()];
        if moved.due.get() == 1 {
            if !resumed { self.ask_for(Value::Asked7210); }
            watch.moved_7210.set(0);
        } else if watch.moved_7210.get() != 0 {
            if moved.changes.get() == 0 {
                watch.moved_7210.set(0);
            } else if moved.left.get() == moved.interval.get() {
                changed[Value::Asked7210.place()] = true;
                watch.moved_7210.set(0);
            }
        }
        for place in [7, 8, 9, 10, 14, 15] { if let (true, Some(changed)) = (due(place), changed.get_mut(place)) { *changed = true; } }
        if due(Value::Asked7215.place()) { self.ask_for(Value::Asked7215); }
        if due(Value::Asked7217.place()) && !resumed { self.ask_for(Value::Asked7217); }
    }
    fn lost(&mut self, status: u32) {
        let Self { memory, .. } = *self;
        memory.public.phase.set(0);
        memory.public.result.set(Status::REFUSED.0);
        self.services.note_error(memory.watch.payload[2].address());
        match status {
            1 => self.report(Outcome::Failed),
            4 => {
                if self.answer_byte(6) == 1 { self.report(Outcome::Failed); }
                if self.answer_byte(8) == 1 { self.services.stop_stabilizer(); }
            }
            _ => {}
        }
        self.stop();
    }

    /// The answer to one question from outside the watch.
    pub(crate) fn answered_once(&mut self, value: Value, status: u32, data: *const u8) {
        let watch = self.memory.watch;
        let camera = self.memory.camera;
        let locked = self.services.lock();
        if status == Status::DONE.0 {
            if value == Value::Asked7210 {
                let wanted = watch.values[Value::Asked7210.place()].changes.get();
                if watch.status[Value::Asked7210.span().0 + 1].get() != self.services.received(data as u32 + 1) && wanted & 10 != 0 { watch.moved_7210.set(1); }
            }
            for (at, byte) in (0..).zip(value.bytes(&watch.status)) { byte.set(self.services.received(data as u32 + at)); }
        }
        let caller = match value { Value::Asked7217 => &camera.caller_7217, Value::Asked7210 => &camera.caller_7210, _ => &camera.caller_7211 };
        let caller = take(caller);
        self.services.unlock(locked);
        let first = value.bytes(&watch.status).next().map_or(core::ptr::null(), Shared::address);
        if let Some(caller) = caller { self.services.call_with(caller, Status(status), first); }
    }
    /// What an answer carries to the task.
    #[inline(never)]
    pub(crate) fn pass_on(&mut self, number: u32, status: u32, data: *const u8, bytes: usize) {
        let mut words = [0; 4];
        for (word, at) in words.iter_mut().zip((0u32..).step_by(4)) {
            *word = u32::from_le_bytes([0, 1, 2, 3].map(|byte| if ((at + byte) as usize) < bytes { self.services.received(data as u32 + at + byte) } else { 0 }));
        }
        self.services.post(Request::ANSWER, Some([number, status, words[0], words[1], words[2], words[3]]));
    }
}
