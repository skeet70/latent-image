//! The charge's machine. It owns no register: `Output` is the charger.

use crate::limit::{Allowance, Budget, Limit, Tick, Ticks};

/// The second limit acts this long after the first.
pub const SECOND_AFTER: Ticks = Ticks(5);

/// The tick believes the "full" input from the fourth tick after the pin rose, 30 to 40 ms: stock's poll first reads it after
/// 30 ms.
const FULL_COUNTS_FROM: Ticks = Ticks(4);

/// A limit read back otherwise than stored, or the fault path's word was already set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LimitRefused;

/// The pulse timer was not taken or programmed, or the wait after it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PulseRefused;

/// What the pad's level register says of the pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    Low,
    High,
    /// No body run has shown that the register follows this pin.
    Unproven,
}

pub trait Output {
    /// Whether the flash is closed or any sender withholds its leave.
    fn forbidden(&self) -> bool;
    fn is_full(&self) -> bool;
    /// Stores both limits and reads them back, then sets the pin high. Refused, the pin has not changed.
    fn raise(&mut self, first: Limit, second: Limit) -> Result<(), LimitRefused>;
    /// Sets the pin low, then stops the pulse timer.
    fn lower(&mut self);
    fn level(&self) -> Level;
    fn first_limit(&self) -> Limit;
    fn clear_limits(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum State {
    Idle = 0,
    /// Asked for, with the pin low.
    Waiting,
    Charging,
    /// The capacitor is full.
    Ready,
    // The failures last until the next start of the camera.
    TimeUsedUp,
    PulseRefused,
    PinStuck,
    LimitRefused,
    /// The machine's word held none of these.
    Damaged,
}

impl State {
    pub const fn from_word(word: u32) -> Self {
        const WAITING: u32 = State::Waiting as u32;
        const CHARGING: u32 = State::Charging as u32;
        const READY: u32 = State::Ready as u32;
        const TIME_USED_UP: u32 = State::TimeUsedUp as u32;
        const PULSE_REFUSED: u32 = State::PulseRefused as u32;
        const PIN_STUCK: u32 = State::PinStuck as u32;
        const LIMIT_REFUSED: u32 = State::LimitRefused as u32;
        match word {
            0 => Self::Idle,
            WAITING => Self::Waiting,
            CHARGING => Self::Charging,
            READY => Self::Ready,
            TIME_USED_UP => Self::TimeUsedUp,
            PULSE_REFUSED => Self::PulseRefused,
            PIN_STUCK => Self::PinStuck,
            LIMIT_REFUSED => Self::LimitRefused,
            _ => Self::Damaged,
        }
    }

    pub const fn is_failure(self) -> bool {
        self as u32 >= Self::TimeUsedUp as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Charge {
    pub state: State,
    /// While idle, the time left by a charge that ended before it was full, 0 without one.
    pub budget: Budget,
    /// The start of the present time with the pin high.
    pub since: Tick,
}

impl Charge {
    pub fn request(&mut self, limit: Allowance) {
        if self.state == State::Idle {
            if self.budget.is_used_up() {
                self.budget = Budget::whole(limit);
            }
            self.state = State::Waiting;
        }
    }

    /// Whether the task shall start the pulse timer, wait, and then call `commit`.
    pub fn may_start(&self, output: &impl Output) -> bool {
        self.state == State::Waiting && !output.forbidden()
    }

    /// Whether the pulse timer has no use. A pin that may be high is lowered first.
    pub fn may_give_back(&mut self, output: &mut impl Output) -> bool {
        if matches!(self.state, State::Damaged | State::PinStuck) {
            self.stop(self.state, output);
        }
        self.state != State::Charging
    }

    pub fn commit(&mut self, pulse: Result<(), PulseRefused>, now: Tick, output: &mut impl Output) {
        if self.state != State::Waiting {
            return;
        }
        let next = if pulse.is_err() {
            State::PulseRefused
        } else if output.forbidden() {
            State::Waiting
        } else {
            let end = now.after(self.budget.left());
            if output.raise(Limit::at(end), Limit::at(end.after(SECOND_AFTER))).is_ok() {
                (self.state, self.since) = (State::Charging, now);
                return;
            }
            State::LimitRefused
        };
        self.stop(next, output);
    }

    /// Lowers the pin if the charge is forbidden, and keeps the time that is left.
    pub fn hold(&mut self, now: Tick, output: &mut impl Output) {
        if self.state == State::Charging && output.forbidden() {
            self.interrupt(State::Waiting, now, output);
        }
    }

    pub fn poll(&mut self, output: &mut impl Output) {
        if self.state == State::Charging && output.is_full() {
            self.fill(output);
        }
    }

    fn fill(&mut self, output: &mut impl Output) {
        self.budget = Budget::NONE;
        self.stop(State::Ready, output);
    }

    pub fn fired(&mut self) {
        if self.state == State::Ready {
            self.state = State::Idle;
        }
    }

    /// Drops the charge: playback, or before the camera switches off. A later charge gets only the time that is left.
    pub fn end(&mut self, now: Tick, output: &mut impl Output) {
        match self.state {
            State::Charging => self.interrupt(State::Idle, now, output),
            State::Waiting => self.state = State::Idle,
            _ => {}
        }
    }

    /// The first limit, in the kernel's tick on core 0. It also ends a full charge, for a poll that does not come.
    pub fn tick(&mut self, now: Tick, output: &mut impl Output) {
        if self.state == State::Charging {
            if now.since(self.since) >= FULL_COUNTS_FROM && output.is_full() {
                self.fill(output);
            } else if output.first_limit().due(now) {
                self.stop(State::TimeUsedUp, output);
            } else {
                self.hold(now, output);
            }
        } else if self.state == State::Damaged || output.level() == Level::High {
            self.stop(self.state, output);
        }
    }

    fn interrupt(&mut self, next: State, now: Tick, output: &mut impl Output) {
        self.budget = self.budget.spend(self.since, now);
        self.stop(if self.budget.is_used_up() { State::TimeUsedUp } else { next }, output);
    }

    /// The limits stay while the pin reads high, so that the second one still acts. It also acts after the first limit while
    /// no level shows that the pin went low.
    #[inline(never)]
    fn stop(&mut self, next: State, output: &mut impl Output) {
        output.lower();
        self.state = next;
        match output.level() {
            Level::High => self.state = State::PinStuck,
            Level::Unproven if next == State::TimeUsedUp => {}
            Level::Low | Level::Unproven => output.clear_limits(),
        }
    }
}
