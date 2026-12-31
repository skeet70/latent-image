//! Request `0x420b`, a focus drive by a distance, and the aperture that request `0x4213` moves along with a focus drive.
use crate::drive::{Focus, Lens, Rate};
use crate::shared::{Callback, Shared};
use crate::start::{Moving, Progress, StartServices, MOVED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group { Rest, Moves, Unknown }
impl Group { pub(crate) fn of(word: u32) -> Self { match word { 0 => Self::Rest, 1 => Self::Moves, _ => Self::Unknown } } }

/// What the two requests gave, stock's `0x95de10`.
#[repr(C)]
pub(crate) struct DistanceJob {
    done: Shared<Callback>,
    distance: Shared<i16>,
    unused_06: Shared<u16>,
    approach: Shared<u32>,
    unused_0c: Shared<u32>,
    side: Shared<u32>,
    class: Shared<u32>,
    /// 0 or 1, else as the lens's iris has it.
    last: Shared<u32>,
    unused_1c: [Shared<u32>; 79],
    /// 0 without an aperture along with the drive.
    along: Shared<u32>,
    unused_15c: Shared<u32>,
    along_done: Shared<Callback>,
    unused_164: [Shared<u32>; 4],
    along_class: Shared<u32>,
}
const _: () = assert!(core::mem::offset_of!(DistanceJob, along) == 0x344 - 0x1ec);
const _: () = assert!(core::mem::offset_of!(DistanceJob, along_class) == 0x360 - 0x1ec);
impl DistanceJob { fn calculated(&self) -> bool { matches!(self.class.get(), 9 | 10) } }

/// 1 while the aperture along with a drive moves. Stock's `0x95b39c`.
#[repr(transparent)]
pub(crate) struct Along(Shared<u16>);
impl Along {
    fn moves(&self) -> bool { self.0.get() != 0 }
    pub(crate) fn clear(&self) { self.0.set(0); }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AlongEvent { Asks, Begins, Asked, Moved, Stops }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DistanceEvent { Asks, Asked, Halts, Moved, Failed, ApertureAsked, ApertureMoved, Stops }
/// `Halted`: the drive stops as soon as it began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
enum State { Rest, Waits, ApertureFirst, WaitsHalted, ApertureFirstHalted, MovesApertureNext, Moves }
impl State {
    fn read(word: u16) -> Option<Self> {
        [Self::Rest, Self::Waits, Self::ApertureFirst, Self::WaitsHalted, Self::ApertureFirstHalted, Self::MovesApertureNext, Self::Moves].into_iter().find(|state| *state as u16 == word)
    }
}

pub(crate) trait DistanceServices: StartServices {
    fn job(&self) -> &'static DistanceJob;
    fn along(&self) -> &'static Along;
    fn zoom(&self) -> Group;
    fn focus(&self) -> Group;
    fn aperture(&self) -> Group;
    /// Whether the group moves or has moved since the lens was last at rest.
    fn focus_moved(&self) -> bool;
    fn aperture_moved(&self) -> bool;
    /// Whether the lens moves its focus in this class whatever its aperture does.
    fn goes_alone(&mut self, class: u32) -> bool;
    fn move_aperture(&mut self);
    fn end_distance(&mut self);
    fn end_along(&mut self);
}

impl<S: DistanceServices> Lens<'_, S> {
    #[inline(never)]
    pub(crate) fn along_event(&mut self, event: AlongEvent) -> Progress {
        let along = self.services.along();
        let halted = &self.memory.runtime.halted;
        let goes_on = |goes_on: bool| if goes_on { Progress::GoesOn } else { Progress::Over };
        match event {
            AlongEvent::Asks => goes_on(along.moves()),
            AlongEvent::Begins => goes_on(along.moves() || halted.get() == 1),
            AlongEvent::Asked if along.moves() => Progress::GoesOn,
            AlongEvent::Asked if self.services.aperture() == Group::Rest => {
                along.0.set(1);
                self.services.announce(Moving::Aperture, true);
                self.services.move_aperture();
                Progress::GoesOn
            }
            AlongEvent::Asked => { self.end_along(); Progress::Over }
            AlongEvent::Moved => {
                if along.moves() {
                    self.services.announce_end(Moving::Aperture, true);
                    self.end_along();
                    along.clear();
                }
                Progress::Over
            }
            AlongEvent::Stops => {
                if halted.get() == 1 { halted.set(0); }
                Progress::Over
            }
        }
    }
    #[inline(never)]
    fn end_along(&mut self) {
        let job = self.services.job();
        if job.along.get() == 0 { return; }
        self.services.end_along();
        self.memory.runtime.halted.set(0);
        if let Some(done) = job.along_done.get().given() { self.services.call(done); }
    }

    #[inline(never)]
    pub(crate) fn distance_event(&mut self, event: DistanceEvent) -> Progress {
        use DistanceEvent::*;
        let word = self.services.machines().by_distance();
        let Some(state) = State::read(word.get()) else { return Progress::Refused };
        let halted = matches!(state, State::WaitsHalted | State::ApertureFirstHalted);
        let waits = halted || matches!(state, State::Waits | State::ApertureFirst);
        let moves = matches!(state, State::MovesApertureNext | State::Moves);
        match event {
            Asks => if waits { Progress::GoesOn } else { Progress::Over },
            Asked if state == State::Rest => self.begin_distance(),
            Halts => {
                match state {
                    State::Rest => return Progress::Over,
                    State::Waits => word.set(State::WaitsHalted as u16),
                    State::ApertureFirst => word.set(State::ApertureFirstHalted as u16),
                    _ if moves => self.hold(),
                    _ => {}
                }
                Progress::GoesOn
            }
            Moved | Failed if moves => {
                if event == Moved { self.announce_drive(false); }
                self.end_drive();
                if state == State::MovesApertureNext && (event == Moved || self.goes_alone()) { self.along_event(AlongEvent::Asked); }
                word.set(State::Rest as u16);
                Progress::Over
            }
            ApertureAsked if state == State::Rest => { self.end_along(); Progress::GoesOn }
            ApertureAsked if matches!(state, State::Waits | State::WaitsHalted) => {
                let along = self.along_event(AlongEvent::Asked);
                if along == Progress::Over { return self.drive(halted); }
                self.aperture_first(halted, along)
            }
            ApertureAsked if state == State::Moves => self.aperture_while_moving(),
            ApertureMoved if waits => if self.along_event(AlongEvent::Moved) == Progress::Over { self.drive(halted) } else { Progress::Refused },
            ApertureMoved if state == State::Moves => self.pass(AlongEvent::Moved),
            Stops if matches!(state, State::Waits | State::WaitsHalted) => {
                let stopped = self.along_event(AlongEvent::Stops);
                let along = self.along_event(AlongEvent::Asks);
                if along != Progress::Over { return self.aperture_first(halted, along); }
                if stopped == Progress::Over { self.drive(halted) } else { Progress::Refused }
            }
            Stops => self.pass(AlongEvent::Stops),
            Asked | Moved | Failed | ApertureAsked | ApertureMoved => Progress::Refused,
        }
    }
    fn pass(&mut self, event: AlongEvent) -> Progress { if self.along_event(event) == Progress::Over { Progress::GoesOn } else { Progress::Refused } }
    fn goes_alone(&mut self) -> bool { let class = self.services.job().class.get(); self.services.goes_alone(class) }
    fn aperture_first(&mut self, halted: bool, along: Progress) -> Progress {
        self.services.machines().by_distance().set(if halted { State::ApertureFirstHalted } else { State::ApertureFirst } as u16);
        along
    }
    #[inline(never)]
    fn announce_drive(&mut self, begins: bool) {
        let asked = !self.services.job().calculated();
        if begins { self.services.announce(Moving::Focus, asked); } else { self.services.announce_end(Moving::Focus, asked); }
    }
    #[inline(never)]
    fn end_drive(&mut self) {
        self.services.end_distance();
        if let Some(done) = self.services.job().done.get().given() { self.services.call(done); }
    }

    fn begin_distance(&mut self) -> Progress {
        let job = self.services.job();
        if self.services.focus() != Group::Rest || self.services.zoom() == Group::Unknown {
            self.end_drive();
            return Progress::Over;
        }
        let alone = self.goes_alone();
        let free = self.along_event(AlongEvent::Begins) == Progress::Over;
        if alone { return self.go(false); }
        if !free && job.calculated() {
            self.end_drive();
            return Progress::Over;
        }
        if free && self.aperture_lost() { return self.give_up(); }
        if !job.calculated() && (!free || job.along.get() == 1) {
            self.services.machines().by_distance().set(State::Waits as u16);
            return Progress::GoesOn;
        }
        self.go(false)
    }
    fn aperture_while_moving(&mut self) -> Progress {
        if self.goes_alone() { return if self.along_event(AlongEvent::Asked) == Progress::GoesOn { Progress::GoesOn } else { Progress::Refused }; }
        let refused = matches!(self.services.job().along_class.get(), 5 | 6 | 8 | 9) || self.services.focus() == Group::Rest && self.services.focus_moved();
        if refused { self.end_along(); } else { self.services.machines().by_distance().set(State::MovesApertureNext as u16); }
        Progress::GoesOn
    }
    /// The aperture stands where it was sent and has not gone back to rest.
    fn aperture_lost(&self) -> bool { self.services.aperture() == Group::Rest && self.services.aperture_moved() }
    fn give_up(&mut self) -> Progress {
        self.services.machines().by_distance().set(State::Rest as u16);
        self.end_drive();
        Progress::Over
    }
    #[inline(never)]
    fn drive(&mut self, halted: bool) -> Progress { if self.aperture_lost() { self.give_up() } else { self.go(halted) } }
    #[inline(never)]
    fn go(&mut self, halted: bool) -> Progress {
        self.services.machines().by_distance().set(State::Moves as u16);
        self.announce_drive(true);
        let job = self.services.job();
        let last = match job.last.get() { 0 => false, 1 => true, _ => self.services.is_last() };
        self.focus(&Focus { distance: job.distance.get(), rate: Rate::NONE, approach: job.approach.get(), side: job.side.get(), class: job.class.get(), last }, MOVED);
        if halted { self.hold(); }
        Progress::GoesOn
    }
}
