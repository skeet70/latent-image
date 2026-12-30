//! The charge's machine. It owns no register: `Output` is the charger.

use crate::limit::{Budget, Limit, Tick, Ticks};

/// The second limit acts this long after the first.
pub const SECOND_AFTER: Ticks = Ticks(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PulseRefused;

pub trait Output {
    /// Takes and programs the pulse timer.
    fn start_pulse(&mut self) -> Result<(), PulseRefused>;
    /// Whether the pulse timer is stopped and given back.
    fn stop_pulse(&mut self) -> bool;
    /// Stores both limits and reads them back before the pin goes high.
    fn raise(&mut self, first: Limit, second: Limit);
    fn lower(&mut self);
    fn is_high(&self) -> bool;
    fn first_limit(&self) -> Limit;
    fn clear_limits(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Reason {
    Closed,
    SupplyLow,
    Recorder,
    Playback,
    Lens1,
    Lens2,
    Lens4,
    Lens40,
    Lens80,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Forbidden(u32);

impl Forbidden {
    pub const fn any(self) -> bool {
        self.0 != 0
    }

    #[must_use]
    pub const fn with(self, reason: Reason) -> Self {
        Self(self.0 | 1 << reason as u32)
    }

    #[must_use]
    pub const fn without(self, reason: Reason) -> Self {
        Self(self.0 & !(1 << reason as u32))
    }
}

/// Lasts until the next start of the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Failure {
    TimeUsedUp,
    PulseRefused,
    PinStuck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Idle,
    /// Asked for, with the pin low.
    Waiting(Budget),
    /// The pulse timer runs and the task waits before the pin.
    Prepared(Budget),
    Charging { budget: Budget, since: Tick },
    Ready,
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Charge {
    state: State,
    forbidden: Forbidden,
    /// Left by a charge that ended before it was full.
    unfinished: Option<Budget>,
}

impl Charge {
    /// `forbidden` holds every reason that is not known to be absent.
    pub const fn new(forbidden: Forbidden) -> Self {
        Self { state: State::Idle, forbidden, unfinished: None }
    }

    pub const fn state(&self) -> State {
        self.state
    }

    pub fn request(&mut self, limit: Ticks) {
        if self.state == State::Idle {
            self.state = State::Waiting(self.unfinished.take().unwrap_or(Budget::new(limit)));
        }
    }

    /// The first half of a start. `true` asks the task to wait and then to call `commit`.
    pub fn prepare(&mut self, output: &mut impl Output) -> bool {
        let State::Waiting(budget) = self.state else { return false };
        if self.forbidden.any() {
            return false;
        }
        if output.start_pulse().is_err() {
            output.stop_pulse();
            self.state = State::Failed(Failure::PulseRefused);
            return false;
        }
        self.state = State::Prepared(budget);
        true
    }

    /// The second half, with interrupts off.
    pub fn commit(&mut self, now: Tick, output: &mut impl Output) {
        let State::Prepared(budget) = self.state else { return };
        if self.forbidden.any() {
            output.stop_pulse();
            self.state = State::Waiting(budget);
            return;
        }
        let end = now.after(budget.left());
        self.state = State::Charging { budget, since: now };
        output.raise(Limit::at(end), Limit::at(end.after(SECOND_AFTER)));
    }

    pub fn forbid(&mut self, reason: Reason, now: Tick, output: &mut impl Output) {
        self.forbidden = self.forbidden.with(reason);
        self.hold(now, output);
    }

    pub fn allow(&mut self, reason: Reason) {
        self.forbidden = self.forbidden.without(reason);
    }

    pub fn poll(&mut self, full: bool, output: &mut impl Output) {
        if full && matches!(self.state, State::Charging { .. }) {
            self.stop(State::Ready, output);
        }
    }

    pub fn fired(&mut self) {
        if self.state == State::Ready {
            self.state = State::Idle;
        }
    }

    /// Drops the charge: playback, or before the camera switches off. A later charge gets only the time that is left.
    pub fn end(&mut self, now: Tick, output: &mut impl Output) {
        let left = match self.state {
            State::Charging { budget, since } => budget.spend(since, now),
            State::Prepared(budget) | State::Waiting(budget) => budget,
            State::Idle | State::Ready | State::Failed(_) => return,
        };
        let next = if left.is_used_up() { State::Failed(Failure::TimeUsedUp) } else { State::Idle };
        self.unfinished = Some(left);
        match self.state {
            State::Waiting(_) => self.state = next,
            _ => self.stop(next, output),
        }
    }

    /// The first limit, in the kernel's tick on core 0.
    pub fn tick(&mut self, now: Tick, output: &mut impl Output) {
        if !output.is_high() {
            return;
        }
        match self.state {
            State::Charging { .. } if output.first_limit().due(now) => self.stop(State::Failed(Failure::TimeUsedUp), output),
            State::Charging { .. } => self.hold(now, output),
            State::Prepared(budget) => self.stop(State::Waiting(budget), output),
            state => self.stop(state, output),
        }
    }

    fn hold(&mut self, now: Tick, output: &mut impl Output) {
        let State::Charging { budget, since } = self.state else { return };
        if !self.forbidden.any() {
            return;
        }
        let left = budget.spend(since, now);
        let next = if left.is_used_up() { State::Failed(Failure::TimeUsedUp) } else { State::Waiting(left) };
        self.stop(next, output);
    }

    /// The limits stay while the pin reads high, so that the second one still acts.
    fn stop(&mut self, next: State, output: &mut impl Output) {
        output.lower();
        output.stop_pulse();
        if output.is_high() {
            self.state = State::Failed(Failure::PinStuck);
            return;
        }
        self.state = next;
        output.clear_limits();
    }
}
