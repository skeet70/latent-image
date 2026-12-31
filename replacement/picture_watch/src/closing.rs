//! The switch-off after a picture was given up: live view, lens and lens link end in stock's order, each within a limit.
use xm1_picture_sequence::{FaultPathLimits, RequestId, Tick, Ticks};

use crate::watch::{Notice, Task};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Task 43 stops the sensor's frames, and with them the measurement that moves aperture and focus.
    LiveView,
    /// Lens control refuses its end without an answer while focus or aperture move.
    Lens,
    /// Lens control itself. It refuses its end before the lens has answered.
    LensControl,
    /// Contacts and supply of the lens.
    LensLink,
}

/// Who tells the lens. Task 43 does so in stock, with words and steps of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    SensorTask,
    /// Task 43 may still be in the exposure, or it does not answer.
    Direct,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    StopLiveView,
    EndLens(Route),
    /// Only `SensorTask` answers it.
    EndLensControl(Route),
    CloseLensLink,
}

#[derive(Clone, Copy, Debug)]
pub struct ClosingLimits {
    live_view: Ticks,
    lens_at_rest: Ticks,
    lens: Ticks,
    lens_control: Ticks,
    lens_link: Ticks,
}

/// The fault path would report the closing as a switch-off that hangs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClosingOutlastsFaultPath;

impl ClosingLimits {
    pub const fn new(fault_path: FaultPathLimits, live_view: Ticks, lens_at_rest: Ticks, lens: Ticks, lens_control: Ticks, lens_link: Ticks) -> Result<Self, ClosingOutlastsFaultPath> {
        let longest = live_view.get() + lens_at_rest.get() + lens.get() + lens_control.get() + lens_link.get();
        if longest >= fault_path.part.get() { return Err(ClosingOutlastsFaultPath); }
        Ok(Self { live_view, lens_at_rest, lens, lens_control, lens_link })
    }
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
    Answered,
    Silent,
}

impl State {
    const fn is_over(self) -> bool { matches!(self, Self::Answered | Self::Silent) }
}

#[derive(Clone, Copy, Debug)]
pub struct Closing {
    limits: ClosingLimits,
    live_view: State,
    lens: State,
    lens_control: State,
    lens_link: State,
    stop: Option<RequestId>,
    /// Questions of the power task without an answer.
    asked: u32,
}

impl Closing {
    pub const fn new(limits: ClosingLimits, shutter: Shutter) -> Self {
        let live_view = match shutter { Shutter::AtRest => State::Open, Shutter::Unknown => State::Silent };
        Self { limits, live_view, lens: State::Open, lens_control: State::Open, lens_link: State::Open, stop: None, asked: 0 }
    }

    pub fn deadline(&self) -> Option<Tick> {
        [self.live_view, self.lens, self.lens_control, self.lens_link].into_iter().find_map(|state| match state {
            State::Asked { until } => Some(until),
            State::Held { next, .. } => Some(next),
            State::Open | State::Answered | State::Silent => None,
        })
    }

    pub fn stop(&mut self, number: RequestId, task: &mut impl Task) {
        task.notify(Notice::Accepted, number);
        self.stop = Some(number);
    }

    pub fn power_part(&mut self) { self.asked = self.asked.saturating_add(1); }

    pub fn ended(&mut self, part: Part) {
        let state = self.state(part);
        if matches!(state, State::Asked { .. }) { *state = State::Answered; }
    }

    /// Before every receive.
    pub fn advance(&mut self, now: Tick, task: &mut impl Task) {
        for part in [Part::LiveView, Part::Lens, Part::LensControl, Part::LensLink] {
            let state = self.state(part);
            if matches!(state, State::Asked { until } | State::Held { until, .. } if until.left(now) == 0) { *state = State::Silent; }
        }
        if self.stop.is_none() && self.asked == 0 { return; }

        if self.live_view == State::Open { self.ask(Part::LiveView, Order::StopLiveView, self.limits.live_view, now, task); }
        if !self.live_view.is_over() { return; }
        if let Some(number) = self.stop.take() { task.notify(Notice::Done, number); }
        if self.asked == 0 { return; }

        let route = if self.live_view == State::Answered { Route::SensorTask } else { Route::Direct };
        if matches!(self.lens, State::Open | State::Held { .. }) {
            if task.lens_moves() {
                let until = if let State::Held { until, .. } = self.lens { until } else { now.after(self.limits.lens_at_rest) };
                self.lens = State::Held { until, next: now.after(Ticks::ONE) };
            } else {
                self.ask(Part::Lens, Order::EndLens(route), self.limits.lens, now, task);
            }
        }
        if !self.lens.is_over() { return; }

        if self.lens_control == State::Open {
            if self.lens == State::Answered { self.ask(Part::LensControl, Order::EndLensControl(route), self.limits.lens_control, now, task); }
            if self.lens == State::Silent || route == Route::Direct { self.lens_control = State::Silent; }
        }
        if !self.lens_control.is_over() { return; }

        if self.lens_link == State::Open { self.ask(Part::LensLink, Order::CloseLensLink, self.limits.lens_link, now, task); }
        if !self.lens_link.is_over() { return; }

        while self.asked > 0 {
            self.asked -= 1;
            task.answer_power_part();
        }
    }

    fn state(&mut self, part: Part) -> &mut State {
        match part {
            Part::LiveView => &mut self.live_view,
            Part::Lens => &mut self.lens,
            Part::LensControl => &mut self.lens_control,
            Part::LensLink => &mut self.lens_link,
        }
    }

    fn ask(&mut self, part: Part, order: Order, limit: Ticks, now: Tick, task: &mut impl Task) {
        *self.state(part) = State::Asked { until: now.after(limit) };
        task.order(order);
    }
}
