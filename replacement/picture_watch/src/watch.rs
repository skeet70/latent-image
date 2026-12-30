use xm1_picture_sequence::{
    Action, Actions, Ending, Fault, File, Input, Limits, NextName, Notice as SequenceNotice, Refusal, Request, RequestId, Sequence, ShutterWord, Tick, Ticks,
};

use crate::message::{Meaning, Message, Press};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Notice {
    Refused = 0x838,
    /// A picture was saved, or the task has stopped.
    Done = 0x816,
    Failed = 0x906,
}

/// What the interface tells the owner after a picture was given up. 0 stands for nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Restart {
    ShutterFailed = 1,
    PictureLost = 2,
    PictureSaved = 3,
}

/// Stock's state machines, by their index in the state table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Machine {
    PowerPart = 4,
    SinglePicture = 20,
    HalfPress = 21,
    Release = 77,
    Focus = 78,
}

const IDLE: u16 = 0;

pub trait Task {
    fn now(&mut self) -> Tick;
    fn next_name(&mut self) -> NextName;
    fn shutter(&mut self) -> ShutterWord;
    fn state(&mut self, machine: Machine) -> u16;
    fn notify(&mut self, notice: Notice, number: RequestId);
    fn answer_power_part(&mut self);
    fn ask_for_restart(&mut self, restart: Restart);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    ToStock,
    Kept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Forever,
    For(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct WatchLimits {
    pub picture: Limits,
    /// Stock's own answer to a stop, after a picture was given up.
    pub stop: Ticks,
}

/// The states of `HalfPress`, `Release` and `Focus` in which a full press has been recorded.
const RECORDED: [u16; 3] = [9, 0, 7];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub unrecorded_presses: u32,
    pub last_press: [u16; 3],
    pub refused: u32,
    /// Messages kept from stock after a picture was given up.
    pub withheld: u32,
    pub late_ends: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StockAnswer {
    Stop { number: RequestId, until: Tick },
    PowerPart { until: Tick },
}

#[derive(Debug)]
pub struct Watch {
    sequence: Sequence,
    stop: Ticks,
    /// A full press that stock has not begun yet.
    pressed: Option<RequestId>,
    /// A half press was refused, so its release is kept too.
    release_kept: bool,
    given_up: Option<RequestId>,
    /// The stop this unit answered in stock's place.
    stop_answered: Option<RequestId>,
    awaited: Option<StockAnswer>,
    counts: Counts,
}

impl Watch {
    pub const fn new(limits: WatchLimits) -> Self {
        let counts = Counts { unrecorded_presses: 0, last_press: [0; 3], refused: 0, withheld: 0, late_ends: 0 };
        Self { sequence: Sequence::new(limits.picture), stop: limits.stop, pressed: None, release_kept: false, given_up: None, stop_answered: None, awaited: None, counts }
    }

    pub const fn counts(&self) -> Counts { self.counts }
    pub const fn sequence(&self) -> &Sequence { &self.sequence }

    /// Before every receive.
    pub fn before_wait(&mut self, exposure: Ticks, task: &mut impl Task) -> Wait {
        let now = task.now();
        if let Some(id) = self.pressed {
            if task.state(Machine::SinglePicture) != IDLE {
                self.pressed = None;
                self.sequence.take(Input::Request(Request { id, exposure, next_name: NextName::Free }), now);
            }
        }
        if self.sequence.deadline().is_some_and(|due| due.left(now) == 0) {
            let shutter = task.shutter();
            if let Some(actions) = self.sequence.expire(now, shutter) { self.act(actions, task); }
        }
        self.answer_for_stock(now, task);
        let awaited = self.awaited.map(|awaited| match awaited { StockAnswer::Stop { until, .. } | StockAnswer::PowerPart { until } => until.left(now) });
        match [self.sequence.deadline().map(|due| due.left(now)), awaited].into_iter().flatten().reduce(u32::min) {
            Some(left) => Wait::For(left),
            None => Wait::Forever,
        }
    }

    /// Each message once, before stock sees it.
    pub fn message(&mut self, message: Message<'_>, task: &mut impl Task) -> Verdict {
        let meaning = message.meaning();
        match self.sequence.admits() {
            Err(Refusal::Fault(Fault::NoRawFrame)) => self.answer_alone(meaning, task),
            Err(Refusal::Fault(_)) => self.after_a_fault(meaning, task),
            Ok(()) | Err(Refusal::Busy) => self.while_sound(meaning, task),
        }
    }

    /// Each of stock's notices. `false` keeps it from the interface.
    pub fn notice(&mut self, code: u16, number: RequestId, now: Tick) -> bool {
        if code == Notice::Refused as u16 {
            if self.pressed == Some(number) { self.pressed = None; }
        } else if code == Notice::Done as u16 || code == Notice::Failed as u16 {
            if [self.given_up, self.stop_answered].contains(&Some(number)) {
                self.counts.late_ends = self.counts.late_ends.saturating_add(1);
                return false;
            }
            self.sequence.take(Input::EndedByStock(number), now);
            if matches!(self.awaited, Some(StockAnswer::Stop { number: stop, .. }) if stop == number) { self.awaited = None; }
        }
        true
    }

    fn while_sound(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        match meaning {
            Meaning::Pressed(Press::Single, id) if self.sequence.admits().is_ok() => {
                self.counts.last_press = [Machine::HalfPress, Machine::Release, Machine::Focus].map(|machine| task.state(machine));
                if self.counts.last_press != RECORDED { self.counts.unrecorded_presses = self.counts.unrecorded_presses.saturating_add(1); }
                if task.next_name() != NextName::Free { return self.refuse(id, task); }
                self.pressed = Some(id);
            }
            Meaning::Released => self.pressed = None,
            Meaning::Picture(input) => {
                let now = task.now();
                if let Some(actions) = self.sequence.take(input, now) { self.act(actions, task); }
            }
            _ => {}
        }
        Verdict::ToStock
    }

    /// Stock's handlers would send to Task 43, so none of them runs again.
    fn answer_alone(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        match meaning {
            Meaning::Pressed(_, id) => return self.refuse(id, task),
            Meaning::Stop(number) => task.notify(Notice::Done, number),
            Meaning::PowerPart => task.answer_power_part(),
            Meaning::Released | Meaning::Picture(_) | Meaning::Other => self.counts.withheld = self.counts.withheld.saturating_add(1),
        }
        Verdict::Kept
    }

    fn after_a_fault(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        let now = task.now();
        match meaning {
            Meaning::Pressed(press, id) => {
                self.release_kept |= press == Press::Half;
                return self.refuse(id, task);
            }
            Meaning::Released if self.release_kept => {
                self.release_kept = false;
                return Verdict::Kept;
            }
            Meaning::Picture(Input::Frame(_)) => {
                self.counts.withheld = self.counts.withheld.saturating_add(1);
                return Verdict::Kept;
            }
            Meaning::Stop(number) => self.awaited = Some(StockAnswer::Stop { number, until: now.after(self.stop) }),
            Meaning::PowerPart => self.awaited = Some(StockAnswer::PowerPart { until: now.after(self.stop) }),
            _ => {}
        }
        Verdict::ToStock
    }

    fn refuse(&mut self, id: RequestId, task: &mut impl Task) -> Verdict {
        self.counts.refused = self.counts.refused.saturating_add(1);
        task.notify(Notice::Refused, id);
        Verdict::Kept
    }

    fn answer_for_stock(&mut self, now: Tick, task: &mut impl Task) {
        match self.awaited {
            Some(StockAnswer::Stop { number, until }) if until.left(now) == 0 => {
                self.awaited = None;
                self.stop_answered = Some(number);
                task.notify(Notice::Done, number);
            }
            Some(StockAnswer::PowerPart { .. }) if task.state(Machine::PowerPart) == IDLE => self.awaited = None,
            Some(StockAnswer::PowerPart { until }) if until.left(now) == 0 => {
                self.awaited = None;
                task.answer_power_part();
            }
            _ => {}
        }
    }

    /// Stock carries out everything else.
    fn act(&mut self, actions: Actions, task: &mut impl Task) {
        for action in actions.iter() {
            if let Action::Notify(SequenceNotice::Ended(Ending::GivenUp(fault, file))) = action {
                self.given_up = Some(actions.id);
                task.ask_for_restart(match (fault, file) {
                    (Fault::NoRawFrame, _) => Restart::ShutterFailed,
                    (_, File::NotSaved) => Restart::PictureLost,
                    (_, File::Closed) => Restart::PictureSaved,
                });
                task.notify(Notice::Failed, actions.id);
            }
        }
    }
}
