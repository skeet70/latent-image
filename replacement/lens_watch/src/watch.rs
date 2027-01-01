use crate::memory::{Camera, Class, Description, LastLens, Payload, Public, Watch};
use crate::shared::{Callback, Shared};
use crate::supply::{self, Contacts, Pins, Start, Ticks};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Request(pub(crate) u16);
impl Request {
    pub(crate) const LOOK: Self = Self(0x7300);
    pub(crate) const ATTACH: Self = Self(0x7301);
    pub(crate) const STOP: Self = Self(0x7302);
    pub(crate) const PAUSE: Self = Self(0x7303);
    pub(crate) const POLL: Self = Self(0x7304);
    pub(crate) const PULLED: Self = Self(0x7305);
    pub(crate) const RELEASED: Self = Self(0x7306);
    pub(crate) const WAITED: Self = Self(0x7307);
    pub(crate) const RESUME: Self = Self(0x7308);
    pub(crate) const SUSPEND: Self = Self(0x7309);
    pub(crate) const USE_TABLES: Self = Self(0x730a);
    pub(crate) const ANSWER: Self = Self(0x730b);
    pub(crate) const PRESENT: Self = Self(0x730c);
    pub(crate) const REMOVED: Self = Self(0x730d);
    pub(crate) const TICK: Self = Self(0x730e);
    pub(crate) const SWITCHED: Self = Self(0x730f);
    pub(crate) const CLOSED: Self = Self(0x7310);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum State { Off = 0, Attaching = 1, Polled = 2, Stopped = 3, Ready = 4, Alternate = 5 }
impl State {
    fn of(value: u32) -> Self {
        match value { 1 => Self::Attaching, 2 => Self::Polled, 3 => Self::Stopped, 4 => Self::Ready, 5 => Self::Alternate, _ => Self::Off }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Status(pub(crate) u32);
impl Status {
    pub(crate) const DONE: Self = Self(0);
    pub(crate) const REFUSED: Self = Self(-0xffi32 as u32);
    pub(crate) const LIMITED: Self = Self(-40i32 as u32);
    pub(crate) const UNDER_WAY: Self = Self(-12i32 as u32);
    pub(crate) const FAILED: Self = Self(-10i32 as u32);
}

/// How an attach ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Outcome { Fits = 0, Timeout = 1, Contacts = 2, Unknown = 3, Refused = 5, Failed = 6, Outdated = 7, Unsupported = 8, Limited = 9, Alternate = 10 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Key(pub(crate) u32);
impl Key {
    const PRESENT: Self = Self(0x38);
    const REMOVED: Self = Self(0xb8);
    const ALTERNATE_REMOVED: Self = Self(0xb9);
    const ATTACHED: Self = Self(0x420);
    const SWITCHED_OFF: Self = Self(0x421);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Report { Key(Key), Error(u32) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Timer { Poll, Detection, Pulled, Released }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Repeats { Once, Always }
/// The attention pin's edges the attach waits for, by stock's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Edge { Pulled = 0, Released = 2 }

/// What the watch asks of the link. The answer comes as a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Open,
    Close,
    /// `0x7202`.
    Greet,
    Suspend,
    Resume,
    UseTables,
    Description,
    SecondPage,
    Page(PageStep, Page),
    CameraPage(PageStep),
    /// `0x7208`.
    Restrict,
    /// `0x7209`.
    Verdict,
    Value(Value),
    /// `0x720f` during the attach.
    First720f,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum PageStep { Begin = 0xffff, Confirm = 0xff00, Start = 0 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page { Description, Second }
/// The lens's values by the number of their answer. Those of unknown meaning have the number of their request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Value { Status = 1, Focus = 2, RingCount = 3, Iris = 4, Asked720f = 5, Asked7210 = 6, Asked7211 = 7, Asked7214 = 9, Asked7215 = 10, Asked7217 = 11 }
impl Value {
    pub(crate) const ALL: [Self; 10] = [Self::Status, Self::Focus, Self::RingCount, Self::Iris, Self::Asked720f, Self::Asked7210, Self::Asked7211, Self::Asked7214, Self::Asked7215, Self::Asked7217];
    /// Its place among the watched values.
    pub(crate) const fn place(self) -> usize {
        match self {
            Self::Status => 0,
            Self::Focus => 1,
            Self::Iris => 2,
            Self::RingCount => 4,
            Self::Asked7214 => 5,
            Self::Asked7210 => 6,
            Self::Asked7215 => 11,
            Self::Asked7217 => 13,
            Self::Asked7211 => 31,
            Self::Asked720f => 32,
        }
    }
}

pub(crate) trait Services: Pins {
    type Locked;
    fn lock(&mut self) -> Self::Locked;
    fn unlock(&mut self, locked: Self::Locked);
    fn post(&mut self, request: Request, payload: Option<Payload>);
    fn key(&mut self, key: Key);
    fn error_event(&mut self, event: u32);
    fn notify(&mut self, task: u32, bits: u32);
    /// Sets the timer's word.
    fn start_timer(&mut self, ticks: Ticks, repeats: Repeats, timer: Timer, word: Option<&Shared<u32>>);
    fn cancel_timer(&mut self, word: u32);
    fn call(&mut self, callback: Callback, status: Option<Status>);
    fn call_with(&mut self, callback: Callback, status: Status, data: *const u8);
    fn hold_attention(&mut self, held: bool);
    fn wait_for(&mut self, edge: Edge);
    fn forget_edge(&mut self, edge: Edge);
    fn ask(&mut self, ask: Ask);
    fn await_removal(&mut self, awaited: bool, interrupt: &Shared<u32>);
    /// The attention pin already fell while the camera started.
    fn already_pulled(&mut self) -> bool;
    /// The boot record gave the lens its supply. Clears its word.
    fn take_boot_power(&mut self) -> bool;
    fn setting(&mut self, key: u16) -> u8;
    /// A byte of the last page the link received.
    fn received(&self, address: u32) -> u8;
    fn lens_version(&mut self, version: &Shared<u16>);
    fn lens_named(&mut self);
    fn forget_class(&mut self);
    /// The user has already accepted this lens as it is.
    fn accepted(&mut self) -> bool;
    fn watch_value(&mut self, value: Value, ticks: Ticks, changes: u32);
    fn forget_value(&mut self, value: Value);
    fn note_error(&mut self, bytes: *const u8);
    fn stop_stabilizer(&mut self);
    /// A movement did not end in time, and the lens has lost its supply until the next start of the camera.
    fn cut_off(&mut self) -> bool;
}

#[derive(Clone, Copy)]
pub(crate) struct Memory {
    pub(crate) watch: &'static Watch,
    pub(crate) public: &'static Public,
    pub(crate) camera: &'static Camera,
    /// The boot record gave the lens its supply. Stock's `0x8e1f5c`.
    pub(crate) boot_power: &'static Shared<u32>,
    pub(crate) description: &'static Description,
    pub(crate) second: &'static Description,
    pub(crate) class: &'static Class,
    pub(crate) last: &'static LastLens,
}

pub(crate) struct Watching<'a, S> { pub(crate) memory: &'static Memory, pub(crate) services: &'a mut S }

pub(crate) const POLL: Ticks = Ticks(40);
const DETECTION: Ticks = Ticks(25);
const LONG_WAIT: Ticks = Ticks(5000);
const SHORT_WAIT: Ticks = Ticks(550);
/// Lows in a row that make a lens.
const PRESENT: u32 = 4;
const TOLERATED_REFUSALS: u32 = 2;
/// The camera's settings, by their place in its page.
const PAGE_SETTINGS: [(usize, usize, u16); 6] = [(0, 10, 0x1c7), (10, 30, 0x106), (30, 45, 0x15c), (45, 75, 0x11b), (77, 79, 0x204), (79, 85, 0x4069)];
/// The firmware version 1.50, at 75.
const FIRMWARE: [u8; 2] = [0x01, 0x50];
pub(crate) const CLOSED_BY: u32 = 14;

pub(crate) fn clear(bytes: &[Shared<u8>]) { for byte in bytes { byte.set(0); } }
pub(crate) fn copy(from: &[Shared<u8>], to: &[Shared<u8>]) { for (from, to) in from.iter().zip(to) { to.set(from.get()); } }
pub(crate) fn take(caller: &Shared<Callback>) -> Option<Callback> {
    let taken = caller.get();
    caller.set(Callback::NONE);
    taken.given()
}

impl<S: Services> Watching<'_, S> {
    pub(crate) fn payload(&self, index: usize) -> u32 { self.memory.watch.payload.get(index).map_or(0, Shared::get) }
    /// A byte of what the lens answered.
    pub(crate) fn answer_byte(&self, at: usize) -> u8 { self.payload(2 + at / 4).to_le_bytes()[at % 4] }
    fn caller(&self, index: usize) -> Option<Callback> { Callback(self.payload(index)).given() }
    pub(crate) fn state(&self) -> State { State::of(self.memory.watch.state.get()) }
    pub(crate) fn enter(&self, state: State) { self.memory.watch.state.set(state as u32); }
    fn start(&self) -> Start { Start { first: self.memory.watch.first_start.get() != 0, second: self.memory.watch.second_start.get() != 0 } }
    #[inline(never)]
    fn answer(&mut self, caller: Option<Callback>, status: Option<Status>) { if let Some(caller) = caller { self.services.call(caller, status); } }

    /// Before the first message.
    pub(crate) fn begin(&mut self) {
        let &Memory { public, camera, .. } = self.memory;
        let powered = self.services.take_boot_power();
        self.memory.boot_power.set(u32::from(powered));
        public.ready.set(0);
        public.attached.set(0);
        public.result.set(Status::REFUSED.0);
        public.phase.set(0);
        clear(&camera.page);
        for (start, end, setting) in PAGE_SETTINGS {
            for (at, byte) in camera.page.iter().enumerate().take(end).skip(start) { byte.set(self.services.setting(setting + (at - start) as u16)); }
        }
        for (byte, value) in camera.page.iter().skip(75).zip(FIRMWARE) { byte.set(value); }
        self.services.hold_attention(false);
        if !powered { supply::rest(self.services); }
    }

    #[inline(never)]
    pub(crate) fn handle_message(&mut self) {
        let state = self.state();
        let ready = matches!(state, State::Polled | State::Ready);
        match self.memory.watch.message.get().request {
            Request::LOOK => self.look(),
            Request::ATTACH if state == State::Off => self.attach(),
            Request::ATTACH => self.answer(self.caller(4), Some(Status::REFUSED)),
            Request::STOP => self.stop_for_caller(),
            Request::PAUSE if ready => self.pause(),
            Request::POLL if ready => self.poll(),
            Request::PAUSE | Request::POLL => self.answer(self.caller(0), None),
            Request::RESUME if state == State::Ready => self.resume(),
            Request::SUSPEND if state == State::Ready => self.suspend(),
            Request::RESUME | Request::SUSPEND => self.answer(self.caller(0), Some(Status::REFUSED)),
            Request::USE_TABLES if state == State::Polled => { self.enter(State::Ready); self.services.ask(Ask::UseTables); }
            Request::ANSWER if state == State::Attaching => self.identify(),
            Request::ANSWER if ready => self.valued(),
            Request::PRESENT if self.services.cut_off() => {}
            Request::PRESENT => { self.memory.public.attached.set(1); self.services.key(Key::PRESENT); }
            Request::REMOVED => self.removed(),
            Request::PULLED if state == State::Attaching => self.pulled(),
            Request::RELEASED if ready || matches!(state, State::Off | State::Attaching) => { supply::confirm(self.services, self.start()); self.released(); }
            Request::WAITED if ready || state == State::Attaching => self.waited(),
            Request::TICK if ready => self.tick(),
            Request::SWITCHED if state != State::Alternate => self.switched(),
            Request::CLOSED if state != State::Alternate => self.closed(),
            _ => {}
        }
        for word in &self.memory.watch.payload { word.set(0); }
    }

    fn look(&mut self) {
        let watch = self.memory.watch;
        let caller = self.caller(1);
        if self.memory.camera.detection_started.get() == 0 {
            self.memory.camera.detection_started.set(1);
            let present = self.payload(0) != 0;
            if !present { self.memory.boot_power.set(0); }
            watch.looking.set(u32::from(!present));
            watch.lows.set(0);
            self.memory.public.attached.set(u32::from(present));
            self.services.start_timer(DETECTION, Repeats::Always, Timer::Detection, None);
            if present { self.services.await_removal(true, &watch.removal_interrupt); }
        }
        self.answer(caller, Some(Status::DONE));
    }
    pub(crate) fn detection_tick(&mut self) {
        let watch = self.memory.watch;
        if watch.looking.get() == 0 { return; }
        if !supply::detected(self.services) { return watch.lows.set(0); }
        let lows = watch.lows.get() + 1;
        watch.lows.set(lows);
        if lows < PRESENT { return; }
        supply::select_port0(self.services);
        watch.looking.set(0);
        watch.lows.set(0);
        self.services.post(Request::PRESENT, None);
        self.services.await_removal(true, &watch.removal_interrupt);
    }
    pub(crate) fn removal(&mut self) {
        self.services.await_removal(false, &self.memory.watch.removal_interrupt);
        self.services.post(Request::REMOVED, None);
        self.memory.watch.looking.set(1);
    }

    #[inline(never)]
    fn attach(&mut self) {
        let &Memory { watch, public, last, .. } = self.memory;
        self.enter(State::Attaching);
        self.leave_cut_off();
        if public.attached.get() == 0 {
            self.answer(self.caller(4), Some(Status::FAILED));
            return watch.contacts_refused.set(1);
        }
        watch.attach_caller.set(Callback(self.payload(4)));
        watch.patient.set(self.payload(2));
        watch.polling.set(self.payload(1));
        watch.polling_wanted.set(self.payload(1));
        watch.first_start.set(self.payload(0));
        watch.second_start.set(self.payload(3));
        watch.resumed.set(0);
        watch.unused_3d0.set(0);
        public.waiting.set(0);
        public.answered.set(0);
        public.result.set(Status::UNDER_WAY.0);
        public.ready.set(1);
        self.services.forget_value(Value::Asked7217);
        self.services.forget_value(Value::Asked7215);
        clear(&watch.status);
        watch.moved_7210.set(0);
        clear(last);
        if self.memory.boot_power.get() == 0 {
            let start = self.start();
            match supply::switch_on(self.services, start) {
                Contacts::Fitting => watch.refusals.set(0),
                Contacts::Alternate => {
                    self.released();
                    self.finish(Outcome::Alternate);
                    return self.enter(State::Alternate);
                }
                Contacts::Refused => {
                    watch.contacts_refused.set(1);
                    let refusals = watch.refusals.get() + 1;
                    watch.refusals.set(refusals);
                    if refusals > TOLERATED_REFUSALS { self.report(Outcome::Contacts); }
                    return self.finish(Outcome::Refused);
                }
            }
        }
        self.services.ask(Ask::Open);
    }
    /// The lens answers an open port by pulling the attention pin.
    pub(crate) fn opened(&mut self) {
        let watch = self.memory.watch;
        if self.memory.boot_power.get() != 0 {
            self.memory.boot_power.set(0);
            if self.services.already_pulled() { return self.edge(Edge::Pulled); }
        }
        self.services.wait_for(Edge::Pulled);
        let ticks = if watch.patient.get() == 0 { SHORT_WAIT } else { LONG_WAIT };
        self.services.start_timer(ticks, Repeats::Once, Timer::Pulled, Some(&watch.step_timer));
    }
    pub(crate) fn edge(&mut self, edge: Edge) {
        let watch = self.memory.watch;
        self.services.forget_edge(edge);
        self.services.cancel_timer(watch.step_timer.get());
        watch.step_timer.set(0);
        self.services.post(match edge { Edge::Pulled => Request::PULLED, Edge::Released => Request::RELEASED }, None);
    }
    pub(crate) fn wait_ended(&mut self, edge: Edge) {
        let watch = self.memory.watch;
        if edge == Edge::Pulled { watch.step_timer.set(0); }
        if watch.patient.get() != 0 {
            if edge == Edge::Pulled { return self.edge(edge); }
            self.services.cancel_timer(watch.step_timer.get());
            watch.step_timer.set(0);
            return self.services.post(Request::RELEASED, None);
        }
        watch.step_timer.set(0);
        if edge == Edge::Pulled { self.services.forget_edge(edge); }
        self.services.post(Request::WAITED, Some([u32::from(edge == Edge::Released), 0, 0, 0, 0, 0]));
    }
    fn pulled(&mut self) {
        let start = self.start();
        supply::release_drive(self.services, start);
        self.services.start_timer(LONG_WAIT, Repeats::Once, Timer::Released, Some(&self.memory.watch.step_timer));
        self.services.wait_for(Edge::Released);
        if !start.second { self.services.ask(Ask::Greet); }
    }
    fn released(&mut self) {
        let &Memory { watch, public, .. } = self.memory;
        if self.start().second && self.state() == State::Attaching { self.services.ask(Ask::Greet); }
        if public.answered.get() == 0 {
            public.answered.set(1);
            if watch.works_limited.get() == 0 && watch.limited.get() == 1 && public.result.get() == Status::REFUSED.0 {
                self.services.key(Key::REMOVED);
                self.report_lens();
                self.stop();
            }
        }
        self.wake_waiting();
    }
    pub(crate) fn report_lens(&mut self) {
        if self.memory.watch.unsupported.get() == 1 { self.report(Outcome::Unsupported); }
        else if self.memory.watch.outdated.get() == 1 && !self.services.accepted() { self.report(Outcome::Outdated); }
    }
    #[inline(never)]
    fn wake_waiting(&mut self) {
        let public = self.memory.public;
        if public.waiting.get() == 1 {
            public.waiting.set(2);
            self.services.notify(public.waiting_task.get(), public.waiting_bits.get());
        }
    }
    fn waited(&mut self) {
        if self.payload(0) == 0 {
            self.report(Outcome::Contacts);
            self.finish(Outcome::Failed);
        } else {
            if self.memory.public.answered.get() == 0 { self.memory.public.answered.set(1); }
            self.wake_waiting();
            self.report(Outcome::Failed);
            self.report(Outcome::Timeout);
            self.stop();
        }
        self.memory.watch.unknown.set(1);
    }

    pub(crate) fn report(&mut self, outcome: Outcome) {
        let report = match outcome {
            Outcome::Timeout => Report::Error(0xe1),
            Outcome::Contacts => Report::Error(0xe0),
            Outcome::Unknown => Report::Error(0xe2),
            Outcome::Refused => Report::Key(Key(0x938)),
            Outcome::Failed => Report::Key(Key(0x939)),
            Outcome::Outdated => Report::Key(Key(0x932)),
            Outcome::Unsupported => Report::Key(Key(0x933)),
            Outcome::Limited => Report::Key(Key(0x934)),
            Outcome::Alternate => Report::Key(Key(0x422)),
            Outcome::Fits => return,
        };
        match report { Report::Key(key) => self.services.key(key), Report::Error(event) => self.services.error_event(event) }
    }

    pub(crate) fn finish(&mut self, outcome: Outcome) {
        let &Memory { watch, public, .. } = self.memory;
        if outcome != Outcome::Outdated || !self.services.accepted() { self.report(outcome); }
        let status = match outcome {
            Outcome::Fits | Outcome::Outdated | Outcome::Unsupported => {
                self.services.key(Key::ATTACHED);
                public.result.set(Status::DONE.0);
                public.ready.set(1);
                if watch.polling.get() == 1 {
                    if watch.poll_timer.get() == 0 { self.begin_polling(); }
                    self.enter(State::Polled);
                } else {
                    self.enter(State::Ready);
                }
                public.phase.set(2);
                Status::DONE
            }
            Outcome::Limited | Outcome::Alternate => {
                let limited = outcome == Outcome::Limited;
                self.services.key(Key::ATTACHED);
                if watch.polling_wanted.get() == 0 {
                    public.result.set(Status::DONE.0);
                    if limited { public.phase.set(2); }
                } else if limited && watch.works_limited.get() != 1 {
                    self.await_release();
                    self.services.key(Key::REMOVED);
                    self.stop();
                    let caller = take(&watch.attach_caller);
                    return self.answer(caller, Some(Status::DONE));
                } else {
                    watch.polling.set(0);
                    watch.polling_wanted.set(0);
                    public.result.set(Status::REFUSED.0);
                    if limited { public.phase.set(0); }
                    self.close_link();
                }
                public.ready.set(1);
                self.enter(State::Ready);
                if !limited { public.phase.set(2); }
                Status::LIMITED
            }
            _ => { self.stop(); Status::FAILED }
        };
        let caller = take(&watch.attach_caller);
        self.answer(caller, Some(status));
    }
    /// Only this task sets the word: an unset one costs the whole wait.
    fn await_release(&mut self) {
        for _ in 0..500 {
            if self.memory.public.answered.get() == 1 { return; }
            self.services.wait(Ticks(10));
        }
    }
    fn begin_polling(&mut self) {
        self.poll_tick();
        self.start_poll_timer();
        if self.memory.class.model.get() > 2 { self.services.watch_value(Value::Asked7217, POLL, 10); }
        if self.memory.class.optics.get() != 0 { self.services.watch_value(Value::Asked7215, POLL, 10); }
    }

    pub(crate) fn start_poll_timer(&mut self) { self.services.start_timer(POLL, Repeats::Always, Timer::Poll, Some(&self.memory.watch.poll_timer)); }
    pub(crate) fn poll_tick(&mut self) { self.services.post(Request::TICK, Some([1, 0, 0, 0, 0, 0])); }
    fn close_link(&mut self) {
        let watch = self.memory.watch;
        self.services.ask(Ask::Close);
        let caller = take(&watch.values[2].caller);
        self.answer(caller, None);
        let locked = self.services.lock();
        watch.status_known.set(0);
        let caller = take(&watch.status_caller);
        self.services.unlock(locked);
        self.answer(caller, None);
    }
    /// A lens that is [cut off](Services::cut_off) counts as taken off, so that nobody asks for it.
    fn leave_cut_off(&mut self) {
        let attached = &self.memory.public.attached;
        if attached.get() == 0 || !self.services.cut_off() { return; }
        attached.set(0);
        self.memory.boot_power.set(0);
        self.services.key(Key::REMOVED);
    }
    pub(crate) fn stop(&mut self) {
        let &Memory { watch, public, .. } = self.memory;
        self.leave_cut_off();
        public.result.set(Status::REFUSED.0);
        public.ready.set(0);
        public.phase.set(0);
        for asked in &watch.asked { asked.set(0); }
        for byte in watch.status.iter().skip(14).take(2) { byte.set(0xff); }
        for timer in [&watch.poll_timer, &watch.step_timer] {
            self.services.cancel_timer(timer.get());
            timer.set(0);
        }
        supply::cut(self.services);
        self.services.hold_attention(false);
        supply::rest(self.services);
        self.services.forget_class();
        self.services.key(Key::SWITCHED_OFF);
        self.close_link();
        self.enter(State::Stopped);
    }
    fn stop_for_caller(&mut self) {
        let caller = Callback(self.payload(0));
        if self.memory.watch.stop_caller.get() == Callback::NONE {
            self.memory.watch.stop_caller.set(caller);
            self.stop();
        } else {
            self.answer(caller.given(), Some(Status::REFUSED));
        }
    }
    fn closed(&mut self) {
        let watch = self.memory.watch;
        for caller in [&watch.attach_caller, &watch.resume_caller, &watch.suspend_caller] {
            let caller = take(caller);
            self.answer(caller, Some(Status::REFUSED));
        }
        let caller = take(&watch.pause_caller);
        self.answer(caller, None);
        self.wake_waiting();
        let caller = take(&watch.stop_caller);
        self.answer(caller, Some(Status::DONE));
        self.enter(State::Off);
    }
    fn removed(&mut self) {
        self.memory.public.attached.set(0);
        self.memory.boot_power.set(0);
        self.services.forget_class();
        self.services.key(Key::REMOVED);
        self.services.forget_value(Value::Asked7217);
        self.services.forget_value(Value::Asked7215);
        clear(&self.memory.watch.status);
        if self.state() == State::Alternate { self.services.key(Key::ALTERNATE_REMOVED); }
        self.stop();
    }

    fn suspend(&mut self) {
        let watch = self.memory.watch;
        let caller = Callback(self.payload(0));
        if watch.suspend_caller.get() != Callback::NONE { return self.answer(caller.given(), Some(Status::REFUSED)); }
        watch.suspend_caller.set(caller);
        self.services.ask(Ask::Suspend);
        watch.resumed.set(0);
    }
    fn resume(&mut self) {
        let watch = self.memory.watch;
        let caller = Callback(self.payload(0));
        if watch.resume_caller.get() != Callback::NONE { return self.answer(caller.given(), Some(Status::REFUSED)); }
        watch.resume_caller.set(caller);
        self.memory.public.phase.set(1);
        self.services.ask(Ask::Resume);
        watch.resumed.set(1);
    }
    fn switched(&mut self) {
        let &Memory { watch, public, .. } = self.memory;
        let (phase, caller) = match self.payload(0) { 15 => (1, &watch.resume_caller), 16 => (2, &watch.suspend_caller), _ => return };
        public.phase.set(phase);
        let caller = take(caller);
        self.answer(caller, Some(Status::DONE));
    }

}
