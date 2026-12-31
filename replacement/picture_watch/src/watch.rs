use core::num::NonZeroU16;

use xm1_picture_sequence::{
    Action, Actions, Ending, Fault, File, Input, Limits, Mode, NextName, Notice as SequenceNotice, Refusal, Request, RequestId, Sequence, ShutterWord, Tick, Ticks,
};

use crate::closing::{Closing, ClosingLimits, Order, Shutter};
use crate::kept::{Kept, Queue};
use crate::message::{Meaning, Message, PowerStep, Press, REQUEST_NUMBERS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Notice {
    /// The interface ignores the end of a request that was not accepted.
    Accepted = 0x837,
    Refused = 0x838,
    Done = 0x816,
    SeriesDone = 0x842,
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

impl Restart {
    fn after(fault: Fault, file: File) -> Self {
        match (fault, file) {
            (Fault::NoRawFrame, _) => Self::ShutterFailed,
            (_, File::NotSaved) => Self::PictureLost,
            (_, File::Closed) => Self::PictureSaved,
        }
    }
    fn worse(self, other: Self) -> Self { if (other as u32) < self as u32 { other } else { self } }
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

/// Machine 20's states in which stock has begun a picture and not yet its raw frame: waiting for the half press, exposing.
const BEGUN: [u16; 2] = [1, 2];

/// Root's answer to the last half press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextShot { Taken, NotTaken }

pub trait Task {
    fn now(&mut self) -> Tick;
    fn devices(&mut self) -> Devices;
    fn mode(&mut self) -> Mode;
    fn next_name(&mut self) -> NextName;
    fn next_shot(&mut self) -> NextShot;
    /// Whether the switch-off has begun.
    fn switching_off(&mut self) -> bool;
    /// Whether a full press has to wait for `next_shot` until the half press has ended.
    fn half_press_measures(&mut self) -> bool;
    fn shutter(&mut self) -> ShutterWord;
    /// Whether a burst or a bracket may be taken.
    fn takes_series(&mut self) -> bool;
    fn state(&mut self, machine: Machine) -> u16;
    fn notify(&mut self, notice: Notice, number: RequestId);
    fn lens_moves(&mut self) -> bool;
    fn order(&mut self, order: Order);
    fn answer_power_part(&mut self);
    fn ask_for_restart(&mut self, restart: Restart);
    /// Whether a full press is refused for the pictures under way.
    fn show_busy(&mut self, busy: bool);
    /// The pictures taken that are not on the card yet.
    fn show_unsaved(&mut self, pictures: u32);
    fn count_saved(&mut self);
    /// Its limit for a switch-off that has asked no part yet starts again.
    fn tell_fault_path_of_an_end(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    ToStock,
    Kept,
}

/// A full press that came before the half press had ended, and what the interface sent after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold { None, Until(Tick), Ended, Overdue }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Forever,
    For(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct WatchLimits {
    pub picture: Limits,
    pub closing: ClosingLimits,
    pub half_press: Ticks,
}

/// The interface's requests that stock has accepted and not ended. The interface waits for one number of each kind.
#[derive(Debug)]
struct OpenRequests([Option<NonZeroU16>; 20]);

impl OpenRequests {
    fn place(&mut self, number: RequestId) -> Option<(&mut Option<NonZeroU16>, NonZeroU16)> {
        if !REQUEST_NUMBERS.contains(&number.0) { return None; }
        let kind = number.0 >> 6 & 0x3f;
        Some((self.0.get_mut(kind as usize)?, NonZeroU16::new(number.0 as u16)?))
    }
    fn open(&mut self, number: RequestId) {
        if let Some((place, number)) = self.place(number) { *place = Some(number); }
    }
    fn close(&mut self, number: RequestId) {
        if let Some((place, number)) = self.place(number) { if *place == Some(number) { *place = None; } }
    }
}

/// The kind of a half press in the interface's numbers.
const HALF_PRESS: usize = 11;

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
    pub unrecorded_power_steps: u32,
    pub last_power_step: u32,
    pub unfollowed_modes: u32,
}

#[derive(Debug)]
pub struct Watch {
    sequence: Sequence,
    /// A full press that stock has not begun yet.
    pressed: Option<RequestId>,
    open: OpenRequests,
    device_loss_told: bool,
    /// Since a picture was given up.
    closing: Option<Closing>,
    limits: ClosingLimits,
    half_press: Ticks,
    hold: Hold,
    kept: Queue,
    counts: Counts,
    unfollowed_mode: bool,
}

/// Machine 20's states before a picture's end in which stock begins the next one.
const TAKES_A_PRESS_BEFORE_THE_END: [u16; 4] = [11, 12, 15, NEXT_PRESS_BEGUN];
/// No recorded picture enters it.
const NEXT_PRESS_BEGUN: u16 = 17;

impl Watch {
    pub const fn new(limits: WatchLimits) -> Self {
        let counts = Counts { unrecorded_presses: 0, last_press: [0; 3], refused: 0, withheld: 0, late_ends: 0, unrecorded_power_steps: 0, last_power_step: 0, unfollowed_modes: 0 };
        Self { sequence: Sequence::new(limits.picture), pressed: None, open: OpenRequests([None; 20]), device_loss_told: false, closing: None, limits: limits.closing, half_press: limits.half_press, hold: Hold::None, kept: Queue::new(), counts, unfollowed_mode: false }
    }

    /// No message may reach stock any more.
    pub const fn keeps_all(&self) -> bool { self.closing.is_some() }

    pub const fn counts(&self) -> Counts { self.counts }
    pub const fn sequence(&self) -> &Sequence { &self.sequence }

    /// Before every receive.
    pub fn before_wait(&mut self, exposure: Ticks, task: &mut impl Task) -> Wait {
        let now = task.now();
        if core::mem::take(&mut self.unfollowed_mode) {
            self.counts.unfollowed_modes = self.counts.unfollowed_modes.saturating_add(1);
            if let Some(id) = self.pressed.take() {
                self.sequence.take(Input::Request(Request { id, exposure, next_name: NextName::Free }), now);
                self.sequence.take(Input::NotBegun, now);
            }
        }
        if let Some(id) = self.pressed {
            if BEGUN.contains(&task.state(Machine::SinglePicture)) {
                self.pressed = None;
                self.sequence.take(Input::Request(Request { id, exposure, next_name: NextName::Free }), now);
            }
        }
        if self.sequence.deadline().is_some_and(|due| due.left(now) == 0) {
            let shutter = task.shutter();
            self.sequence.expire(now, shutter);
        }
        self.give_up(now, task);
        if let Some(closing) = &mut self.closing { closing.advance(now, task); }
        task.show_busy(self.sequence.admits() == Err(Refusal::Busy));
        let not_begun = self.pressed.is_some() || matches!(self.hold, Hold::Until(_) | Hold::Ended);
        task.show_unsaved(self.sequence.unsaved() + not_begun as u32);
        let held = match self.hold { Hold::Until(until) => Some(until), Hold::None | Hold::Ended | Hold::Overdue => None };
        match self.sequence.deadline().or_else(|| self.closing.as_ref()?.deadline()).into_iter().chain(held).min_by_key(|due| due.left(now)) {
            Some(due) => Wait::For(due.left(now)),
            None => Wait::Forever,
        }
    }

    /// Our request handler found a mode after the press had been let through. Nothing has been started yet.
    pub fn found_unfollowed_mode(&mut self) { self.unfollowed_mode = true; }

    /// A message held back that may go on now, before the next receive.
    pub fn next_kept(&mut self, now: Tick) -> Option<Kept> {
        if let (Hold::Until(until), None) = (self.hold, &self.closing) {
            let measured = self.open.0[HALF_PRESS].is_none();
            if !measured && until.left(now) > 0 { return None; }
            self.hold = if measured { Hold::Ended } else { Hold::Overdue };
        }
        self.kept.pop()
    }

    /// Without room the request is answered at once, so that the interface does not wait for its end.
    fn keep(&mut self, message: Message<'_>, task: &mut impl Task) -> Verdict {
        if !self.kept.push(message) {
            match message.meaning() {
                Meaning::Pressed(_, id) => return self.refuse(id, task),
                Meaning::Request(number) | Meaning::Stop(number) | Meaning::Released(Some(number)) => {
                    task.notify(Notice::Accepted, number);
                    task.notify(Notice::Done, number);
                }
                _ => {}
            }
        }
        Verdict::Kept
    }

    /// Each message once, before stock sees it.
    pub fn message(&mut self, message: Message<'_>, task: &mut impl Task) -> Verdict {
        let meaning = message.meaning();
        if self.closing.is_some() { return self.answer_alone(meaning, task); }
        if matches!(self.hold, Hold::Until(_)) && message.is_request() { return self.keep(message, task); }
        if let Meaning::Pressed(press @ (Press::Single | Press::Series | Press::Special), id) = meaning {
            let hold = core::mem::replace(&mut self.hold, Hold::None);
            if hold == Hold::Overdue || hold == Hold::None && task.switching_off() { return self.refuse(id, task); }
            if hold == Hold::None && press == Press::Single && self.sequence.admits().is_ok() && self.open.0[HALF_PRESS].is_some() && task.half_press_measures() {
                self.hold = Hold::Until(task.now().after(self.half_press));
                return self.keep(message, task);
            }
        }
        self.while_sound(meaning, task)
    }

    /// Each of stock's notices. `false` keeps it from the interface.
    pub fn notice(&mut self, code: u16, number: RequestId, now: Tick) -> bool {
        let [accepted, refused, done, series_done, failed] = [Notice::Accepted, Notice::Refused, Notice::Done, Notice::SeriesDone, Notice::Failed].map(|notice| notice as u16 == code);
        if !(accepted || refused || done || series_done || failed) { return true; }
        if self.closing.is_some() {
            self.counts.late_ends = self.counts.late_ends.saturating_add(1);
            return false;
        }
        if accepted {
            self.open.open(number);
            return true;
        }
        self.open.close(number);
        if refused && self.pressed == Some(number) { self.pressed = None; }
        if done || failed { self.sequence.take(Input::EndedByStock(number), now); }
        true
    }

    fn while_sound(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        let device_lost = self.sequence.admits().is_ok() && task.devices() == Devices::Lost;
        if device_lost && self.sequence.is_at_rest() && !self.device_loss_told {
            self.device_loss_told = true;
            task.ask_for_restart(Restart::DeviceLost);
        }
        match meaning {
            Meaning::Pressed(press @ (Press::Single | Press::Series | Press::Special), id) if device_lost || task.mode() == Mode::LeftOut || task.shutter() == ShutterWord::Set || self.has_no_place(press, task) =>
                return self.refuse(id, task),
            Meaning::Pressed(Press::Single, id) if self.sequence.admits().is_ok() => {
                self.counts.last_press = [Machine::HalfPress, Machine::Release, Machine::Focus].map(|machine| task.state(machine));
                if self.counts.last_press != RECORDED { self.counts.unrecorded_presses = self.counts.unrecorded_presses.saturating_add(1); }
                if task.next_shot() == NextShot::NotTaken || task.next_name() != NextName::Free { return self.refuse(id, task); }
                self.pressed = Some(id);
            }
            Meaning::Released(_) => self.pressed = None,
            Meaning::Picture(input) => {
                let now = task.now();
                if let Some(actions) = self.sequence.take(input, now) { self.act(actions, task); }
                self.give_up(now, task);
            }
            _ => {}
        }
        if self.closing.is_some() { Verdict::Kept } else { Verdict::ToStock }
    }

    /// Whether stock would begin a picture that this unit cannot take in.
    fn has_no_place(&self, press: Press, task: &mut impl Task) -> bool {
        let state = task.state(Machine::SinglePicture);
        match (press, self.sequence.admits()) {
            (Press::Single, Ok(())) => state == NEXT_PRESS_BEGUN,
            (Press::Single, Err(Refusal::Busy)) => TAKES_A_PRESS_BEFORE_THE_END.contains(&state),
            (Press::Single, Err(Refusal::Fault(_))) => true,
            _ => !self.sequence.is_at_rest() || TAKES_A_PRESS_BEFORE_THE_END.contains(&state) || press == Press::Series && !task.takes_series(),
        }
    }

    /// Stock's picture stays open after a fault, and until it ends stock refuses the stop. The interface repeats a refused
    /// stop at once and without end.
    fn answer_alone(&mut self, meaning: Meaning, task: &mut impl Task) -> Verdict {
        let Some(closing) = &mut self.closing else { return Verdict::ToStock };
        match meaning {
            Meaning::Pressed(_, id) => return self.refuse(id, task),
            Meaning::Stop(number) => closing.stop(number, task),
            Meaning::PowerPart(step) => {
                if let PowerStep::Unrecorded(value) = step {
                    self.counts.unrecorded_power_steps = self.counts.unrecorded_power_steps.saturating_add(1);
                    self.counts.last_power_step = value;
                }
                closing.power_part();
            }
            Meaning::Ended(part) => closing.ended(part),
            Meaning::Request(number) | Meaning::Released(Some(number)) => {
                task.notify(Notice::Accepted, number);
                task.notify(Notice::Done, number);
            }
            Meaning::Released(None) | Meaning::Picture(_) | Meaning::Other => self.counts.withheld = self.counts.withheld.saturating_add(1),
        }
        Verdict::Kept
    }

    fn refuse(&mut self, id: RequestId, task: &mut impl Task) -> Verdict {
        self.counts.refused = self.counts.refused.saturating_add(1);
        task.notify(Notice::Refused, id);
        Verdict::Kept
    }

    /// Once no picture is left that can still be saved.
    fn give_up(&mut self, now: Tick, task: &mut impl Task) {
        if !self.sequence.is_lost() { return; }
        let restart = self.sequence.lost().map(|lost| Restart::after(lost.fault, lost.file)).fold(Restart::PictureSaved, Restart::worse);
        self.closing = Some(Closing::new(self.limits, if restart == Restart::ShutterFailed { Shutter::Unknown } else { Shutter::AtRest }));
        task.ask_for_restart(restart);
        while let Some(lost) = self.sequence.give_up(now) {
            task.notify(Notice::Failed, lost.id);
            self.open.close(lost.id);
        }
        for place in &mut self.open.0 { if let Some(number) = place.take() { task.notify(Notice::Done, RequestId(number.get().into())); } }
    }

    /// Stock carries out everything else.
    fn act(&mut self, actions: Actions, task: &mut impl Task) {
        for action in actions.iter() {
            let Action::Notify(SequenceNotice::Ended(ending)) = action else { continue };
            task.tell_fault_path_of_an_end();
            if ending == Ending::Saved { task.count_saved(); }
        }
    }
}
