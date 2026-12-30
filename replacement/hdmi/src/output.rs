//! Which output is on, and what happens when that has to change.
//!
//! One change runs at a time. What arrives during a change is compared with its result when it ends.

use crate::Signal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Panel,
    Television(Signal),
    /// The transmitter is stopped for the camera's OFF; the panel is not started again.
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Shooting,
    /// Playback and every screen opened from it.
    Playback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The panel's step list has not ended.
    PanelSteps,
    /// The clock did not report ready.
    Clock,
    /// The panel's step list has ended and the clock is ready, but the output's first frame did not come.
    Frame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The transmitter runs with this signal.
    Plugged(Signal),
    Unplugged,
    Entered(Screen),
    PowerOff,
    Ended(Result<(), Fault>),
    /// What an earlier `Ended` reported as a fault has ended after all.
    EndedLate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Tell the interface that the output changes, then change it.
    Begin(Output),
    /// Change it again; the interface is still waiting.
    Continue(Output),
    /// Tell the interface that it may draw. A fault means that another output was tried first.
    Draw(Output, Option<Fault>),
    /// Neither output shows anything, and no change starts.
    ReportDark(Fault),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cable {
    Out,
    In(Signal),
    /// This television's output failed. It stays unused until the cable has been out.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    On(Output),
    Changing(Output),
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outputs {
    phase: Phase,
    cable: Cable,
    screen: Screen,
    powering_off: bool,
    failed: Option<Fault>,
}

impl Default for Outputs {
    /// The camera's start: the panel is on, whatever the cable says later.
    fn default() -> Self {
        Self { phase: Phase::On(Output::Panel), cable: Cable::Out, screen: Screen::Shooting, powering_off: false, failed: None }
    }
}

impl Outputs {
    pub fn handle(&mut self, event: Event) -> Option<Order> {
        match event {
            Event::Plugged(signal) if self.cable != Cable::Refused => self.cable = Cable::In(signal),
            Event::Plugged(_) => {}
            Event::Unplugged => self.cable = Cable::Out,
            Event::Entered(screen) => self.screen = screen,
            Event::PowerOff => self.powering_off = true,
            Event::Ended(result) => return self.ended(result),
            Event::EndedLate if self.phase == Phase::Dark && !self.powering_off => return Some(self.begin(Output::Panel)),
            Event::EndedLate => {}
        }
        let Phase::On(output) = self.phase else { return None };
        let wanted = self.wanted(output);
        (wanted != output).then(|| self.begin(wanted))
    }

    fn begin(&mut self, output: Output) -> Order {
        self.phase = Phase::Changing(output);
        Order::Begin(output)
    }

    fn ended(&mut self, result: Result<(), Fault>) -> Option<Order> {
        let Phase::Changing(output) = self.phase else { return None };
        if let Err(fault) = result {
            self.failed = Some(fault);
            if fault != Fault::Frame || !matches!(output, Output::Television(_)) {
                self.phase = Phase::Dark;
                return Some(Order::ReportDark(fault));
            }
            self.cable = Cable::Refused;
        }
        let wanted = self.wanted(output);
        if wanted != output {
            self.phase = Phase::Changing(wanted);
            return Some(Order::Continue(wanted));
        }
        self.phase = Phase::On(output);
        Some(Order::Draw(output, self.failed.take()))
    }

    fn wanted(&self, output: Output) -> Output {
        match (self.powering_off, output, self.screen, self.cable) {
            (true, Output::Television(_), ..) => Output::Off,
            (true, ..) => output,
            (false, _, Screen::Playback, Cable::In(signal)) => Output::Television(signal),
            _ => Output::Panel,
        }
    }
}
