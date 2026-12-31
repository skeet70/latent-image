//! The switch-off after a picture was given up: live view, lens and lens link end in stock's order, each within a limit.
use xm1_picture_sequence::{RequestId, Tick, Ticks};

use crate::watch::{Notice, Task};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Task 43 stops the sensor's frames, and with them the measurement that moves aperture and focus.
    LiveView,
    /// Lens control refuses its end without an answer while focus or aperture move.
    Lens,
    /// Contacts and supply of the lens.
    LensLink,
}

#[derive(Clone, Copy, Debug)]
pub struct ClosingLimits {
    pub live_view: Ticks,
    pub lens_at_rest: Ticks,
    pub lens: Ticks,
    pub lens_link: Ticks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shutter {
    AtRest,
    /// Task 43 may still be in the exposure.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Open,
    /// The lens still moves. It is looked at every tick.
    Held { until: Tick, next: Tick },
    Asked { until: Tick },
    Over,
}

#[derive(Clone, Copy, Debug)]
pub struct Closing {
    limits: ClosingLimits,
    live_view: State,
    lens: State,
    lens_link: State,
    stop: Option<RequestId>,
    /// Questions of the power task without an answer.
    asked: u32,
    overdue: u32,
}

impl Closing {
    pub const fn new(limits: ClosingLimits, shutter: Shutter) -> Self {
        let live_view = match shutter { Shutter::AtRest => State::Open, Shutter::Unknown => State::Over };
        Self { limits, live_view, lens: State::Open, lens_link: State::Open, stop: None, asked: 0, overdue: 0 }
    }

    /// Parts that gave no answer within their limit.
    pub const fn overdue(&self) -> u32 { self.overdue }

    pub fn deadline(&self) -> Option<Tick> {
        [self.live_view, self.lens, self.lens_link].into_iter().find_map(|state| match state { State::Asked { until } => Some(until), State::Held { next, .. } => Some(next), State::Open | State::Over => None })
    }

    pub fn stop(&mut self, number: RequestId, task: &mut impl Task) {
        task.notify(Notice::Accepted, number);
        self.stop = Some(number);
    }

    pub fn power_part(&mut self) { self.asked = self.asked.saturating_add(1); }

    pub fn ended(&mut self, part: Part, task: &mut impl Task) {
        let state = self.state(part);
        if matches!(state, State::Asked { .. }) {
            *state = State::Over;
            if part == Part::Lens { task.release_lens(); }
        }
    }

    /// Before every receive.
    pub fn advance(&mut self, now: Tick, task: &mut impl Task) {
        for part in [Part::LiveView, Part::Lens, Part::LensLink] {
            let state = self.state(part);
            if matches!(state, State::Asked { until } | State::Held { until, .. } if until.left(now) == 0) {
                *state = State::Over;
                self.overdue = self.overdue.saturating_add(1);
            }
        }
        if self.stop.is_none() && self.asked == 0 { return; }
        if !self.is_over(Part::LiveView, now, task) { return; }
        if let Some(number) = self.stop.take() { task.notify(Notice::Done, number); }
        if self.asked == 0 { return; }
        if !self.is_over(Part::Lens, now, task) || !self.is_over(Part::LensLink, now, task) { return; }
        while self.asked > 0 {
            self.asked -= 1;
            task.answer_power_part();
        }
    }

    fn state(&mut self, part: Part) -> &mut State {
        match part { Part::LiveView => &mut self.live_view, Part::Lens => &mut self.lens, Part::LensLink => &mut self.lens_link }
    }

    /// Gives a part its end if it has not had it.
    fn is_over(&mut self, part: Part, now: Tick, task: &mut impl Task) -> bool {
        let limit = match part { Part::LiveView => self.limits.live_view, Part::Lens => self.limits.lens, Part::LensLink => self.limits.lens_link };
        let at_rest = self.limits.lens_at_rest;
        let state = self.state(part);
        if matches!(state, State::Open | State::Held { .. }) {
            if part == Part::Lens && task.lens_moves() {
                let until = if let State::Held { until, .. } = *state { until } else { now.after(at_rest) };
                *state = State::Held { until, next: now.after(Ticks::ONE) };
            } else {
                *state = State::Asked { until: now.after(limit) };
                task.end(part);
            }
        }
        *state == State::Over
    }
}
