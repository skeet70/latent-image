use crate::memory::{FIRST_SIDE, Memory, Movement, OTHER_SIDE};
use crate::request::{Aperture, Drive};
use crate::shared::Callback;
use core::num::NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticks(pub(crate) u32);
/// How long the link may take for an answer.
pub(crate) const ANSWER: Ticks = Ticks(5000);
/// After the deadline of the fault path, which cuts the lens's supply.
const RELEASE: Ticks = Ticks(3200);

/// Answers of the lens and the end of a wait for pin 0.7, as bits of the task's event word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Event { Place = 2, Aperture = 4, Zoom = 8, Order = 0x40, Pin = 0x80, Report = 0x1_0000, Unknown = 0x40_0000, Switches = 0x80_0000, Iris = 0x100_0000 }

/// The group whose end the lens reports at pin 0.7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Report { Start = 1, Focus = 2, Aperture = 4 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum Mover { Focus = 1, Aperture, Start }

/// The places a lens can reach, from its own tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Travel { low: i16, high: i16 }
impl Travel {
    pub(crate) fn between(ends: [i16; 4]) -> Option<Self> {
        let low = ends.into_iter().min()?;
        let high = ends.into_iter().max()?;
        (low < high).then_some(Self { low, high })
    }
}
/// A place within the lens's travel. Only this goes out in a focus drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target(i16);
impl Target {
    pub(crate) fn from(place: i16, distance: i16, travel: Travel) -> Self { Self(place.saturating_add(distance).clamp(travel.low, travel.high)) }
}

/// The focus drive's first word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rate(u16);
impl Rate {
    pub(crate) const NONE: Self = Self(0x7fff);
    pub(crate) fn scaled(rate: u32, shift: u8) -> Self {
        let rate = rate.checked_shr(u32::from(shift)).unwrap_or(0) as u16;
        if rate < 0x8000 { Self(rate) } else { Self::NONE }
    }
    pub(crate) fn wire(self) -> u16 { self.0 }
}

/// An order to the focus group, from autofocus and the ring alike.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Focus {
    pub(crate) distance: i16,
    pub(crate) rate: Rate,
    /// 0 or 1 choose between two ways to approach, any other value neither.
    pub(crate) approach: u32,
    pub(crate) side: u32,
    pub(crate) class: u32,
    pub(crate) last: bool,
}
impl Focus {
    fn drive(&self, target: Target, class: u8) -> Drive {
        Drive {
            speed: self.rate.wire(), first: u8::from(self.approach <= 1), second: u8::from(self.approach == 1), third: u8::from(self.side != 1), fourth: u8::from(self.last), class, unused_7: 0,
            target: target.0,
        }
    }
}

/// An order to the aperture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stop {
    pub(crate) index: u32,
    pub(crate) fast: bool,
    pub(crate) side: u32,
    /// Stock's number for the asker. 1 always waits for its turn at pin 0.7.
    pub(crate) kind: u32,
}
const TAKES_THE_PIN: u32 = 1;
/// The setting by whose value a rate is shifted.
pub(crate) const RATE_SHIFT: u32 = 0x3e_162f;

/// What goes to the lens.
#[derive(Clone, Copy)]
pub(crate) enum Order { Report(Report), Focus(Drive), Rate(Rate), Aperture(Aperture), Start(u8), Hold }

/// What the layer reads of the lens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Question { Unknown, Zoom, Place(u32), Aperture, Switches, Iris }

pub(crate) trait Services {
    type Locked;
    fn lock(&mut self) -> Self::Locked;
    fn unlock(&mut self, locked: Self::Locked);
    fn ready(&mut self) -> bool;
    fn forget_events(&mut self);
    fn tell_pin_free(&mut self);
    /// False once the ticks are over.
    fn wait(&mut self, event: Event, ticks: Ticks) -> bool;
    fn order(&mut self, order: Order);
    fn ask(&mut self, question: Question);
    fn call(&mut self, callback: Callback);
    fn report_start(&mut self);
    fn free_pin(&mut self);
    /// The function of `mover` runs once the lens lets go of the pin.
    fn await_release(&mut self, mover: Option<Mover>);
    fn poll_aperture(&mut self, polled: bool);
    fn start_timer(&mut self, mover: Mover, ticks: Ticks, movement: &Movement);
    fn cancel_timer(&mut self, timer: u32);
    fn tick(&mut self) -> u32;
    /// The tick by which a movement that begins now has to be over.
    fn due(&mut self) -> NonZeroU32;
    /// Tells the fault path the earliest deadline, unless one has passed already.
    fn arm(&mut self, due: Option<NonZeroU32>);
    fn expired(&mut self) -> bool;
    fn travel(&mut self) -> Option<Travel>;
    fn setting(&mut self, key: u32) -> u8;
    fn class(&mut self, class: u32) -> u8;
    /// A stop's number without its half of the table.
    fn stop(&mut self, index: u32) -> u32;
    fn stop_group(&mut self, index: u32) -> u32;
    fn stop_index(&mut self, stop: u32) -> u32;
    fn zoom_known(&mut self, zoom: u32) -> bool;
    fn zoom_table(&mut self, zoom: u32) -> u32;
    fn answered_zoom_table(&mut self, zoom: u32) -> u32;
    fn keep_zoom(&mut self, zoom: u32);
}

pub(crate) struct Lens<'a, S> { pub(crate) memory: &'static Memory, pub(crate) services: &'a mut S }

/// A tick before another in the 30 bits of a deadline.
fn earlier(one: NonZeroU32, other: NonZeroU32) -> NonZeroU32 { if (one.get().wrapping_sub(other.get()) << 2) as i32 <= 0 { one } else { other } }

impl<S: Services> Lens<'_, S> {
    fn movement(&self, mover: Mover) -> &'static Movement {
        let movements = self.memory.movements;
        match mover { Mover::Focus => &movements.focus, Mover::Aperture => &movements.aperture, Mover::Start => &movements.start }
    }
    fn arm(&mut self) {
        let due = [Mover::Focus, Mover::Aperture, Mover::Start].into_iter().filter_map(|mover| NonZeroU32::new(self.movement(mover).due.get())).reduce(earlier);
        self.services.arm(due);
    }
    fn permitted(&mut self) -> bool { self.services.ready() && self.memory.movements.stopped.get() == 0 && !self.services.expired() }
    fn begin(&mut self, mover: Mover) {
        self.close(mover);
        let locked = self.services.lock();
        let due = self.services.due();
        self.movement(mover).due.set(due.get());
        self.arm();
        self.services.unlock(locked);
        self.services.start_timer(mover, RELEASE, self.movement(mover));
    }
    #[inline(never)]
    fn close(&mut self, mover: Mover) {
        let movement = self.movement(mover);
        let locked = self.services.lock();
        let timer = movement.timer.get();
        movement.timer.set(0);
        movement.due.set(0);
        self.arm();
        self.services.unlock(locked);
        if timer != 0 { self.services.cancel_timer(timer); }
        let at_pin = &self.memory.movements.at_pin;
        if at_pin.get() == mover as u16 {
            at_pin.set(0);
            self.services.tell_pin_free();
        }
    }
    /// Pin 0.7 reports one end at a time, so a movement that needs it waits for the one before.
    #[inline(never)]
    fn await_turn(&mut self, mover: Mover) -> bool {
        self.services.forget_events();
        let at_pin = self.memory.movements.at_pin.get();
        at_pin == 0 || at_pin == mover as u16 || self.services.wait(Event::Pin, ANSWER) && self.permitted()
    }
    #[inline(never)]
    fn over(&mut self, mover: Mover) {
        let done = self.movement(mover).done.get();
        self.movement(mover).done.set(Callback::NONE);
        if mover == Mover::Focus { self.memory.last_drive.ended.set(self.services.tick()); }
        self.close(mover);
        if let Some(done) = done.given() { if mover == Mover::Start { self.services.report_start(); } else { self.services.call(done); } }
    }
    /// For a lens that has gone or starts anew. Its askers stay noted, as in stock.
    #[inline(never)]
    pub(crate) fn forget_movements(&mut self) { for mover in [Mover::Focus, Mover::Aperture, Mover::Start] { self.close(mover); } }
    /// The lens let go of the pin, or the movement never began.
    pub(crate) fn ended(&mut self, mover: Mover) {
        self.services.await_release(None);
        self.over(mover);
    }
    pub(crate) fn aperture_seen_at_rest(&mut self) {
        self.services.poll_aperture(false);
        self.over(Mover::Aperture);
    }
    pub(crate) fn late(&mut self, mover: Mover) {
        self.movement(mover).timer.set(0);
        if self.movement(mover).due.get() == 0 { return; }
        self.memory.movements.stopped.set(1);
        if mover == Mover::Aperture { self.services.poll_aperture(false); }
        self.ended(mover);
    }

    fn arrived(&mut self, reported: bool) -> bool {
        let answers = self.memory.answers;
        let report = !reported || self.services.wait(Event::Report, ANSWER) && answers.report_failed.get() == 0;
        let order = self.services.wait(Event::Order, ANSWER) && answers.order_failed.get() == 0;
        self.services.forget_events();
        report && order
    }
    fn refuse_focus(&mut self, done: Callback) {
        let refused = &self.memory.last_drive.refused;
        refused.set(refused.get().wrapping_add(1));
        self.refuse(done);
    }
    fn refuse(&mut self, done: Callback) { if let Some(done) = done.given() { self.services.call(done); } }
    /// Pin 0.7 belongs to this movement from here on. False if the wait for the pin was over at once, which also ends the movement.
    #[must_use]
    fn take_pin(&mut self, mover: Mover, report: Report, done: Callback) -> bool {
        self.services.free_pin();
        self.movement(mover).done.set(done);
        self.services.forget_events();
        self.begin(mover);
        self.memory.movements.at_pin.set(mover as u16);
        self.services.await_release(Some(mover));
        let waits = self.movement(mover).due.get() != 0;
        if waits { self.services.order(Order::Report(report)); }
        waits
    }

    #[inline(never)]
    pub(crate) fn focus(&mut self, order: &Focus, done: Callback) {
        let runtime = self.memory.runtime;
        if runtime.focus_moves.get() != 0 || !self.permitted() { return self.refuse_focus(done); }
        let Some(travel) = self.services.travel() else { return self.refuse_focus(done) };
        if !self.await_turn(Mover::Focus) { return self.refuse_focus(done); }
        if !self.take_pin(Mover::Focus, Report::Focus, done) { return; }
        let class = self.services.class(order.class);
        runtime.focus_moves.set(1);
        let target = Target::from(runtime.place.get(), order.distance, travel);
        let last = self.memory.last_drive;
        last.from.set(runtime.place.get());
        last.to.set(target.0);
        last.ordered.set(self.services.tick());
        last.drives.set(last.drives.get().wrapping_add(1));
        self.services.order(Order::Focus(order.drive(target, class)));
        if self.arrived(true) { runtime.focus_side.set(if order.side == 0 { OTHER_SIDE } else { FIRST_SIDE }); } else { self.ended(Mover::Focus); }
    }
    #[inline(never)]
    pub(crate) fn change_rate(&mut self, rate: Rate) {
        if self.memory.runtime.focus_moves.get() == 0 || !self.permitted() { return; }
        self.services.forget_events();
        self.services.order(Order::Rate(rate));
        self.arrived(false);
    }

    #[inline(never)]
    pub(crate) fn stop_reached(&mut self, order: &Stop) -> bool {
        let runtime = self.memory.runtime;
        let side_kept = match order.side { 0 => runtime.aperture_side.get() == 0, 1 => runtime.aperture_side.get() != 0, _ => false };
        self.services.stop(order.index) == self.services.stop(runtime.aperture.get()) && side_kept
            && (self.services.setting(0x3e_2740 + order.index) & 3 != 3 || !order.fast || runtime.switch_108.get() != 0)
    }
    #[inline(never)]
    pub(crate) fn aperture(&mut self, order: &Stop, done: Callback) {
        let &Memory { runtime, aperture_kind, .. } = self.memory;
        if runtime.aperture_moves.get() == 1 || !self.permitted() || self.stop_reached(order) { return self.refuse(done); }
        let polled = runtime.together.get() != 0 && order.kind != TAKES_THE_PIN;
        let reported = if !polled {
            if !self.await_turn(Mover::Aperture) { return self.refuse(done); }
            if !self.take_pin(Mover::Aperture, Report::Aperture, done) { return; }
            true
        } else {
            self.movement(Mover::Aperture).done.set(done);
            self.services.forget_events();
            self.begin(Mover::Aperture);
            let taken = aperture_kind.get() == TAKES_THE_PIN;
            if taken { self.services.order(Order::Report(Report::Focus)); }
            taken
        };
        aperture_kind.set(order.kind);
        let target = (self.services.stop(order.index) << 6) as u16;
        runtime.aperture_moves.set(1);
        let fast = u8::from(order.fast);
        self.services.order(Order::Aperture(Aperture { speed: 0, first: 0, second: fast, third: fast, fourth: u8::from(order.side != 1), target }));
        if self.arrived(reported) {
            if polled { self.services.poll_aperture(true); }
            runtime.aperture_side.set(if order.side == 0 { OTHER_SIDE } else { FIRST_SIDE });
        } else if polled {
            self.over(Mover::Aperture);
        } else {
            self.ended(Mover::Aperture);
        }
    }

    #[inline(never)]
    pub(crate) fn start(&mut self, argument: u8) {
        if !self.permitted() { return self.services.report_start(); }
        let runtime = self.memory.runtime;
        self.forget_movements();
        if !self.take_pin(Mover::Start, Report::Start, STARTED) { return; }
        for moves in [&runtime.focus_moves, &runtime.aperture_moves, &runtime.zoom_moves] { moves.set(1); }
        self.services.order(Order::Start(argument));
        if !self.arrived(true) { self.ended(Mover::Start); }
    }
    /// Request `0x721f` with 0.
    #[inline(never)]
    pub(crate) fn hold(&mut self) {
        if !self.services.ready() { return; }
        self.services.forget_events();
        self.services.order(Order::Hold);
        self.arrived(false);
    }
}
/// Marks the start as under way. Its end goes to the task's own queue.
const STARTED: Callback = Callback(1);
