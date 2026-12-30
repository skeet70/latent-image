use std::collections::HashSet;
use std::vec::Vec;

use crate::charge::{Charge, Failure, Forbidden, Output, PulseRefused, Reason, State, SECOND_AFTER};
use crate::limit::{Budget, Limit, Tick, Ticks};

const LIMIT: Ticks = Ticks(3);
/// Core 1 waits as long for a stopped tick.
const GAP: u32 = 5;
/// Just below the wrap of a limit's 31 bits.
const START: Tick = Tick(0x7fff_fffe);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Charger {
    first: Limit,
    second: Limit,
    high: bool,
    refuses_pulse: bool,
    keeps_pulse: bool,
    stuck: bool,
}

impl Default for Charger {
    fn default() -> Self {
        Self { first: Limit::CLEARED, second: Limit::CLEARED, high: false, refuses_pulse: false, keeps_pulse: false, stuck: false }
    }
}

impl Output for Charger {
    fn start_pulse(&mut self) -> Result<(), PulseRefused> {
        if self.refuses_pulse { Err(PulseRefused) } else { Ok(()) }
    }

    fn stop_pulse(&mut self) -> bool {
        !self.keeps_pulse
    }

    fn raise(&mut self, first: Limit, second: Limit) {
        self.first = first;
        self.second = second;
        self.high = true;
    }

    fn lower(&mut self) {
        self.high &= self.stuck;
    }

    fn is_high(&self) -> bool {
        self.high
    }

    fn first_limit(&self) -> Limit {
        self.first
    }

    fn clear_limits(&mut self) {
        assert!(!self.high, "the limits are cleared with the pin high");
        self.first = Limit::CLEARED;
        self.second = Limit::CLEARED;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Request,
    Prepare,
    Commit,
    Forbid(Reason),
    Allow(Reason),
    Poll,
    Full,
    Fired,
    End,
    Time,
    PulseRefused,
    PulseStays,
    PinSticks,
    PinFollows,
    TaskStops,
    TickStops,
    LimitDamaged,
}

const EVENTS: [Event; 19] = [
    Event::Request,
    Event::Prepare,
    Event::Commit,
    Event::Forbid(Reason::Closed),
    Event::Forbid(Reason::SupplyLow),
    Event::Allow(Reason::Closed),
    Event::Allow(Reason::SupplyLow),
    Event::Poll,
    Event::Full,
    Event::Fired,
    Event::End,
    Event::Time,
    Event::PulseRefused,
    Event::PulseStays,
    Event::PinSticks,
    Event::PinFollows,
    Event::TaskStops,
    Event::TickStops,
    Event::LimitDamaged,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Camera {
    charge: Charge,
    charger: Charger,
    now: Tick,
    /// Ticks with the pin high since the capacitor was last full.
    high: u32,
    forbidden: u32,
    task_stopped: bool,
    tick_stopped: bool,
    pin_stuck_once: bool,
    off: bool,
    failed: bool,
}

impl Camera {
    fn new() -> Self {
        Self {
            charge: Charge::new(Forbidden::default()),
            charger: Charger::default(),
            now: START,
            high: 0,
            forbidden: 0,
            task_stopped: false,
            tick_stopped: false,
            pin_stuck_once: false,
            off: false,
            failed: false,
        }
    }

    fn step(&mut self, event: Event) {
        let was_high = self.charger.high;
        let (charge, charger, now) = (&mut self.charge, &mut self.charger, self.now);
        match event {
            Event::Time => {
                self.now = now.after(Ticks(1));
                self.high += u32::from(was_high);
                if !self.tick_stopped {
                    charge.tick(self.now, charger);
                }
                if charger.high && charger.second.due(self.now) {
                    self.off = true;
                }
            }
            Event::PulseRefused => charger.refuses_pulse = true,
            Event::PulseStays => charger.keeps_pulse = true,
            Event::PinSticks => {
                charger.stuck = true;
                self.pin_stuck_once = true;
            }
            Event::PinFollows => charger.stuck = false,
            Event::TaskStops => self.task_stopped = true,
            Event::TickStops => self.tick_stopped = true,
            Event::LimitDamaged => charger.first = Limit::from_word(0),
            _ if self.task_stopped => {}
            Event::Request => charge.request(LIMIT),
            Event::Prepare => {
                charge.prepare(charger);
            }
            Event::Commit => charge.commit(now, charger),
            Event::Forbid(reason) => {
                self.forbidden |= 1 << reason as u32;
                charge.forbid(reason, now, charger);
            }
            Event::Allow(reason) => {
                self.forbidden &= !(1 << reason as u32);
                charge.allow(reason);
            }
            Event::Poll => charge.poll(false, charger),
            Event::Full => {
                charge.poll(true, charger);
                if charge.state() == State::Ready {
                    self.high = 0;
                }
            }
            Event::Fired => charge.fired(),
            Event::End => charge.end(now, charger),
        }
        assert!(was_high || !self.charger.high || !self.failed, "the pin rose after a failure");
        assert!(was_high || !self.charger.high || self.forbidden == 0, "the pin rose while forbidden");
        self.failed |= matches!(self.charge.state(), State::Failed(_));
        assert!(!self.failed || matches!(self.charge.state(), State::Failed(_)), "a failure ended");
        self.check(event);
    }

    fn check(&self, event: Event) {
        if !self.charger.high && !self.off {
            return;
        }
        let most = LIMIT.0 + if self.pin_stuck_once || self.tick_stopped { GAP } else { 0 };
        assert!(self.high <= most, "the pin was high for {} ticks", self.high);
        if self.off {
            return;
        }
        let (first, second) = (self.charger.first, self.charger.second);
        assert!(!second.due(self.now), "the pin is high with the second limit due");
        if event == Event::Time && !self.charger.stuck && !self.tick_stopped {
            assert!(!first.due(self.now), "the pin is high with the first limit due");
            assert_eq!(self.forbidden, 0, "the pin is high while forbidden");
        }
    }
}

/// Every state that can be reached within `DEPTH` events.
#[test]
fn no_order_of_events_leaves_the_charger_on() {
    const DEPTH: usize = 24;
    let mut seen = HashSet::from([Camera::new()]);
    let mut edge: Vec<Camera> = seen.iter().copied().collect();
    let mut states = Vec::new();
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for camera in &edge {
            for event in EVENTS {
                let mut camera = *camera;
                camera.step(event);
                if !camera.off && seen.insert(camera) {
                    next.push(camera);
                    states.push(core::mem::discriminant(&camera.charge.state()));
                }
            }
        }
        edge = next;
    }
    states.dedup();
    let reached: HashSet<_> = states.into_iter().collect();
    assert_eq!(reached.len(), 6, "every state is reached");
}

fn charging() -> (Charge, Charger) {
    let (mut charge, mut charger) = (Charge::new(Forbidden::default()), Charger::default());
    charge.request(LIMIT);
    assert!(charge.prepare(&mut charger));
    charge.commit(START, &mut charger);
    assert!(charger.high);
    (charge, charger)
}

#[test]
fn a_full_capacitor_ends_the_charge_and_the_next_one_has_its_whole_time() {
    let (mut charge, mut charger) = charging();
    charge.poll(true, &mut charger);
    assert_eq!((charge.state(), charger.high), (State::Ready, false));
    charge.fired();
    charge.request(LIMIT);
    assert_eq!(charge.state(), State::Waiting(Budget::new(LIMIT)));
}

#[test]
fn a_forbidden_charge_goes_on_with_the_time_that_is_left() {
    let (mut charge, mut charger) = charging();
    charge.forbid(Reason::Lens1, START.after(Ticks(1)), &mut charger);
    assert_eq!((charge.state(), charger.high), (State::Waiting(Budget::new(Ticks(1))), false));
    assert!(!charge.prepare(&mut charger));
    charge.allow(Reason::Lens1);
    assert!(charge.prepare(&mut charger));
    let later = Tick(START.0 + 1000);
    charge.commit(later, &mut charger);
    charge.tick(later.after(Ticks(1)), &mut charger);
    assert_eq!((charge.state(), charger.high), (State::Failed(Failure::TimeUsedUp), false));
}

#[test]
fn a_reason_that_comes_during_the_wait_keeps_the_pin_low() {
    let (mut charge, mut charger) = (Charge::new(Forbidden::default()), Charger::default());
    charge.request(LIMIT);
    assert!(charge.prepare(&mut charger));
    charge.forbid(Reason::Closed, START, &mut charger);
    charge.commit(START, &mut charger);
    assert_eq!((charge.state(), charger.high), (State::Waiting(Budget::new(LIMIT)), false));
    assert_eq!((charger.first, charger.second), (Limit::CLEARED, Limit::CLEARED));
}

#[test]
fn a_stuck_pin_keeps_the_second_limit() {
    let (mut charge, mut charger) = charging();
    charger.stuck = true;
    charge.end(START, &mut charger);
    assert_eq!(charge.state(), State::Failed(Failure::PinStuck));
    assert_eq!(charger.second, Limit::at(START.after(LIMIT).after(SECOND_AFTER)));
}

#[test]
fn a_limit_is_due_from_its_tick_on_across_the_wrap() {
    let limit = Limit::at(START.after(Ticks(4)));
    assert!(!limit.due(START.after(Ticks(3))));
    assert!(limit.due(START.after(Ticks(4))));
    assert!(limit.due(START.after(Ticks(400))));
    assert!(Limit::from_word(1234).due(START));
}
