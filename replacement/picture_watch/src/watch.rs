use xm1_picture_sequence::{
    Action, Actions, Ending, Fault, File, Input, Limits, NextName, Notice as SequenceNotice, Refusal, Request, RequestId, Sequence, ShutterWord, Tick, Ticks,
};

use crate::message::{Meaning, Message, Press};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Notice {
    /// The interface ignores the end of a request that was not accepted.
    Accepted = 0x837,
    Refused = 0x838,
    Done = 0x816,
    Failed = 0x906,
}

/// What the interface tells the owner when only a restart helps. 0 stands for nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Restart {
    ShutterFailed = 1,
    PictureLost = 2,
    PictureSaved = 3,
    /// No picture was taken.
    DeviceLost = 4,
}

/// The devices a picture needs besides sensor and shutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Devices {
    Ready,
    /// One did not come back from a reset. It stays so until the next start.
    Lost,
}

/// Stock's state machines, by their index in the state table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Machine {
    SinglePicture = 20,
    HalfPress = 21,
    Release = 77,
    Focus = 78,
}

const IDLE: u16 = 0;

pub trait Task {
    fn now(&mut self) -> Tick;
    fn devices(&mut self) -> Devices;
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

#[derive(Debug)]
pub struct Watch {
    sequence: Sequence,
    /// A full press that stock has not begun yet.
    pressed: Option<RequestId>,
    given_up: Option<RequestId>,
    counts: Counts,
}

impl Watch {
    pub const fn new(limits: Limits) -> Self {
        let counts = Counts { unrecorded_presses: 0, last_press: [0; 3], refused: 0, withheld: 0, late_ends: 0 };
        Self { sequence: Sequence::new(limits), pressed: None, given_up: None, counts }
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
        match self.sequence.deadline() {
            Some(due) => Wait::For(due.left(now)),
            None => Wait::Forever,
        }
    }

    /// Each message once, before stock sees it.
    pub fn message(&mut self, message: Message<'_>, task: &mut impl Task) -> Verdict {
        let meaning = message.meaning();
        match self.sequence.admits() {
            Err(Refusal::Fault(_)) => self.answer_alone(meaning, task),
            Ok(()) | Err(Refusal::Busy) => self.while_sound(meaning, task),
        }
    }

    /// Each of stock's notices. `false` keeps it from the interface.
    pub fn notice(&mut self, code: u16, number: RequestId, now: Tick) -> bool {
        if code == Notice::Refused as u16 {
            if self.pressed == Some(number) { self.pressed = None; }
        } else if code == Notice::Done as u16 || code == Notice::Failed as u16 {
            if self.given_up == Some(number) {
                self.counts.late_ends = self.counts.late_ends.saturating_add(1);
                return false;
            }
            self.sequence.take(Input::EndedByStock(number), now);
        }
        true
    }

    fn while_sound(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        match meaning {
            Meaning::Pressed(Press::Single | Press::Series | Press::Special, id) if self.sequence.admits().is_ok() && task.devices() == Devices::Lost => {
                task.ask_for_restart(Restart::DeviceLost);
                return self.refuse(id, task);
            }
            Meaning::Pressed(Press::Single, id) if self.sequence.admits().is_ok() => {
                self.counts.last_press = [Machine::HalfPress, Machine::Release, Machine::Focus].map(|machine| task.state(machine));
                if self.counts.last_press != RECORDED { self.counts.unrecorded_presses = self.counts.unrecorded_presses.saturating_add(1); }
                if task.next_name() != NextName::Free { return self.refuse(id, task); }
                self.pressed = Some(id);
            }
            Meaning::Released(_) => self.pressed = None,
            Meaning::Picture(input) => {
                let now = task.now();
                if let Some(actions) = self.sequence.take(input, now) { self.act(actions, task); }
            }
            _ => {}
        }
        Verdict::ToStock
    }

    /// Stock's picture stays open after a fault, and until it ends stock refuses the stop. The interface repeats a refused
    /// stop at once and without end.
    fn answer_alone(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        match meaning {
            Meaning::Pressed(_, id) => return self.refuse(id, task),
            Meaning::Request(number) | Meaning::Released(Some(number)) => {
                task.notify(Notice::Accepted, number);
                task.notify(Notice::Done, number);
            }
            Meaning::PowerPart => task.answer_power_part(),
            Meaning::Released(None) | Meaning::Picture(_) | Meaning::Other => self.counts.withheld = self.counts.withheld.saturating_add(1),
        }
        Verdict::Kept
    }

    fn refuse(&mut self, id: RequestId, task: &mut impl Task) -> Verdict {
        self.counts.refused = self.counts.refused.saturating_add(1);
        task.notify(Notice::Refused, id);
        Verdict::Kept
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
