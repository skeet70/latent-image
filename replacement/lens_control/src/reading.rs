use crate::aim::Zoomed;
use crate::bookkeeping::ZoomReading;
use crate::drive::{ANSWER, Event, Lens, Mover, Question};
use crate::focus_requests::FocusServices;
use crate::memory::{OTHER_SIDE, REST};
use crate::shared::Shared;

/// What the lens gives when it has no place.
const NO_PLACE: i16 = i16::MIN;

/// A reading failed, or the lens is not there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failed;

impl<S: FocusServices> Lens<'_, S> {
    fn answer(&mut self, question: Question, event: Event, failed: &Shared<u32>) -> bool {
        self.services.forget_events();
        self.services.ask(question);
        let answered = self.services.wait(event, ANSWER) && failed.get() == 0;
        self.services.forget_events();
        answered
    }
    fn no_zoom(&mut self) {
        let runtime = self.memory.runtime;
        runtime.zoom.set(0);
        runtime.zoom_table.set(0);
    }
    #[inline(never)]
    fn take_unknown(&mut self, keep_zoom: bool) {
        let runtime = self.memory.runtime;
        let unknown = &self.memory.answers.unknown;
        for (kept, answer) in runtime.unknown.iter().zip(unknown) { kept.set(answer.get()); }
        if unknown[0].get() != 0 {
            self.no_zoom();
            if keep_zoom { self.keep_zoom(0); }
        }
        if unknown[1].get() != 0 { runtime.place.set(0); }
        if unknown[2].get() != 0 { runtime.aperture.set(0); }
    }
    pub(crate) fn read_unknown(&mut self) {
        self.services.forget_events();
        self.services.ask(Question::Unknown);
        let answered = self.services.wait(Event::Unknown, ANSWER);
        self.services.forget_events();
        if answered { self.take_unknown(false); }
    }
    fn take_place(&self) {
        let place = self.memory.answers.place.get();
        if place != NO_PLACE { self.memory.runtime.place.set(place); }
    }
    pub(crate) fn read_place(&mut self, argument: u32) -> Result<(), Failed> {
        if !self.services.ready() || !self.answer(Question::Place(argument), Event::Place, &self.memory.answers.place_failed) { return Err(Failed); }
        self.take_place();
        Ok(())
    }
    fn take_aperture(&mut self, full: bool) {
        let answers = self.memory.answers;
        if answers.aperture_missing.get() != 0 { return; }
        let stop = u32::from(answers.aperture.get() as u16 >> 8);
        let stop = if self.services.stop_group(stop) == 0 { stop } else { 0 };
        self.memory.runtime.aperture.set(if full { stop } else { self.services.stop_index(stop) });
    }
    pub(crate) fn read_aperture(&mut self) -> Result<(), Failed> {
        if !self.services.ready() || !self.answer(Question::Aperture, Event::Aperture, &self.memory.answers.aperture_failed) { return Err(Failed); }
        self.take_aperture(self.memory.runtime.switch_108.get() != 0);
        Ok(())
    }
    fn take_switches(&self) {
        let runtime = self.memory.runtime;
        let [first, second, third] = &self.memory.answers.switches;
        runtime.switch_100.set(if first.get() == 0 { 2 } else { 1 });
        runtime.switch_104.set(u32::from(second.get() != 0));
        runtime.switch_108.set(u32::from(third.get() != 0));
    }
    pub(crate) fn read_switches(&mut self) -> Result<(), Failed> {
        if !self.services.ready() || !self.answer(Question::Switches, Event::Switches, &self.memory.answers.switches_failed) { return Err(Failed); }
        self.take_switches();
        Ok(())
    }
    fn take_zoom(&mut self) {
        let (runtime, answers) = (self.memory.runtime, self.memory.answers);
        if answers.zoom_missing.get() != 0 { return; }
        let zoom = answers.zoom.get() & 0xff;
        if !self.services.zoom_known(zoom) {
            self.no_zoom();
            return self.keep_zoom(0);
        }
        runtime.zoom.set(zoom);
        runtime.zoom_read.set(zoom);
        let table = if self.services.zoom_has_parts() { self.split(ZoomReading::answered(self.memory.answers.zoom.get())).table } else { Zoomed::word(zoom, 0) };
        runtime.zoom_table.set(table);
        runtime.zoom_table_read.set(table);
    }
    /// Everything at once, after a start.
    #[inline(never)]
    pub(crate) fn read_all(&mut self) {
        let answers = self.memory.answers;
        let ready = self.services.ready();
        self.services.forget_events();
        self.services.ask(Question::Unknown);
        let values = [
            (Question::Zoom, Event::Zoom, &answers.zoom_failed), (Question::Place(0), Event::Place, &answers.place_failed),
            (Question::Aperture, Event::Aperture, &answers.aperture_failed), (Question::Switches, Event::Switches, &answers.switches_failed),
        ];
        if ready { for (question, ..) in values { self.services.ask(question); } }
        let mut complete = self.services.wait(Event::Unknown, ANSWER) && answers.unknown_failed.get() == 0 && ready;
        if ready { for (_, event, failed) in values { complete &= self.services.wait(event, ANSWER) && failed.get() == 0; } }
        self.services.forget_events();
        if complete {
            self.take_zoom();
            self.take_place();
            self.take_aperture(answers.switches[2].get() != 0);
            self.take_switches();
        }
        self.take_unknown(true);
    }
    pub(crate) fn began(&mut self) {
        let runtime = self.memory.runtime;
        for moves in [&runtime.focus_moves, &runtime.aperture_moves, &runtime.zoom_moves] { moves.set(0); }
        self.read_all();
    }

    fn at_rest(&self, mover: Mover) {
        let runtime = self.memory.runtime;
        let (moves, side) = if mover == Mover::Focus { (&runtime.focus_moves, &runtime.focus_side) } else { (&runtime.aperture_moves, &runtime.aperture_side) };
        moves.set(0);
        side.set(REST);
    }
    /// After a movement: the state again, and the group free for the next. A side that is not `OTHER_SIDE` stays noted.
    fn settle(&mut self, mover: Mover, readings: impl FnOnce(&mut Self) -> Result<(), Failed>) {
        if readings(self).is_err() { return self.at_rest(mover); }
        let runtime = self.memory.runtime;
        let (moves, side) = if mover == Mover::Focus { (&runtime.focus_moves, &runtime.focus_side) } else { (&runtime.aperture_moves, &runtime.aperture_side) };
        moves.set(0);
        if side.get() == OTHER_SIDE { side.set(REST); }
    }
    fn known(&mut self, group: usize) -> Result<(), Failed> {
        if self.services.ready() && self.memory.runtime.unknown.get(group).is_some_and(|unknown| unknown.get() != 1) { Ok(()) } else { Err(Failed) }
    }
    #[inline(never)]
    pub(crate) fn focus_settled(&mut self) {
        self.settle(Mover::Focus, |lens| {
            lens.read_unknown();
            lens.known(1)?;
            lens.read_switches()?;
            lens.read_place(0)
        });
    }
    #[inline(never)]
    pub(crate) fn focus_moved(&mut self, read_unknown: bool, direction: i32, mode: u32) {
        self.settle(Mover::Focus, |lens| {
            if read_unknown { lens.read_unknown(); }
            lens.known(1)?;
            let switch = &lens.memory.runtime.switch_104;
            match mode {
                0 | 1 => switch.set(mode),
                2 if direction != 0 => switch.set(u32::from(direction < 0)),
                _ => {}
            }
            lens.read_place(0)
        });
    }
    #[inline(never)]
    pub(crate) fn aperture_settled(&mut self) {
        self.settle(Mover::Aperture, |lens| {
            lens.read_unknown();
            lens.known(2)?;
            lens.read_switches()?;
            lens.read_aperture()
        });
    }
    /// Waits for the lens's warmth, whose answer goes to stock's own memory.
    pub(crate) fn ask_warmth(&mut self) { self.answer(Question::Warmth, Event::Warmth, &self.memory.answers.warmth_failed); }
}
