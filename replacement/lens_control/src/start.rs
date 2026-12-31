use crate::drive::{Focus, Lens, Rate, Services};
use crate::focus_requests::{FocusRequest, Place};
use crate::shared::{Callback, Shared};

/// Requests `0x4202` and `0x4203`: a lens starts, and the same lens starts again before a shot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start { New, Again }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event { Asked, Started, Moved, Other }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
enum State { Rest, Starts, Moves }
impl State { fn read(word: u16) -> Option<Self> { [Self::Rest, Self::Starts, Self::Moves].into_iter().find(|state| *state as u16 == word) } }
/// How a request stands, as stock's task takes it from a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Progress { Refused, Over, GoesOn, NotMine }

/// The states of stock's 17 machines, `0x957060`.
#[repr(transparent)]
pub(crate) struct Machines([Shared<u16>; 17]);
impl Machines {
    pub(crate) fn of(&self, start: Start) -> &Shared<u16> { let [_, _, _, _, _, _, _, _, new, again, ..] = &self.0; match start { Start::New => new, Start::Again => again } }
    pub(crate) fn whole(&self) -> &Shared<u16> { let [whole, ..] = &self.0; whole }
    pub(crate) fn driving(&self) -> &Shared<u16> { let [_, driving, ..] = &self.0; driving }
    pub(crate) fn placing(&self) -> &Shared<u16> { let [_, _, placing, ..] = &self.0; placing }
    pub(crate) fn combined(&self) -> &Shared<u16> { let [.., combined, _, _, _] = &self.0; combined }
    pub(crate) fn clear(&self) { for word in &self.0 { word.set(0); } }
    pub(crate) fn of_focus(&self, request: FocusRequest) -> &Shared<u16> {
        let [_, _, _, distance, limits, second, third, rate, _, _, first, _, _, _, combined, span, scale] = &self.0;
        match request {
            FocusRequest::Distance => distance,
            FocusRequest::Rate => rate,
            FocusRequest::Limits => limits,
            FocusRequest::Scale => scale,
            FocusRequest::Span => span,
            FocusRequest::Combined(_) => combined,
            FocusRequest::Wanted(Place::First, _) => first,
            FocusRequest::Wanted(Place::Second, _) => second,
            FocusRequest::Wanted(Place::Third, _) => third,
        }
    }
}

/// What the other machine of the start hears, stock's events `0x51`, `0x52` and `0x54`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Stage { Begun = 0x51, Started = 0x52, Over = 0x54 }

/// What an announcement is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Moving { Start, Focus, Aperture }

/// What the calculations know of the wanted place, handed through to stock's tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Wanted(pub(crate) u32);
impl Wanted { pub(crate) const NONE: Self = Self(u32::MAX); }

/// A place of the focus with the zoom it was taken at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kept { pub(crate) place: i16, pub(crate) approach: u32, pub(crate) zoom: i32 }

pub(crate) trait StartServices: Services {
    fn forget_state(&mut self);
    fn wait_for_rest(&mut self) -> bool;
    fn machines(&self) -> &'static Machines;
    fn take_request(&mut self, start: Start);
    fn forget_wants(&mut self);
    fn moves_together(&mut self) -> u32;
    fn tell(&mut self, stage: Stage, wanted: Wanted);
    /// `asked` is 0 for a movement of the calculations' own.
    fn announce(&mut self, moving: Moving, asked: bool);
    fn announce_end(&mut self, moving: Moving, asked: bool);
    fn watch_values(&mut self);
    /// Ends request `0x4203` with its asker.
    fn finish(&mut self);
    fn unknown(&mut self) -> bool;
    fn keep_place(&mut self);
    fn place_from_sleep(&mut self) -> Option<Kept>;
    fn same_lens(&mut self) -> bool;
    fn place_for_scale(&mut self, scale: i32, iris: u32) -> i16;
    fn wanted_place(&mut self, wanted: Wanted, iris: u32) -> i16;
    fn far_place(&mut self, wanted: Wanted, iris: u32) -> i16;
    fn has_distance(&mut self, wanted: Wanted) -> bool;
    /// The kept place at the zoom of now, within the lens's range there.
    fn place_now(&mut self, kept: Kept, wanted: Wanted, iris: u32) -> i16;
    fn aim(&mut self);
    fn is_last(&mut self) -> bool;
}

/// Stock's function that tells the task `0x4233`, `0x4239` or `0x423a` after a focus drive.
pub(crate) const MOVED: Callback = Callback(0x76_ed78);
/// The class of a drive to a place the calculations gave.
const CALCULATED: u32 = 0xb;
/// No distance is wanted.
const NO_SCALE: i32 = i32::MIN;
/// No place is kept.
const NO_PLACE: i16 = i16::MIN;
const FROM_EITHER_SIDE: u32 = 2;

impl<S: StartServices> Lens<'_, S> {
    pub(crate) fn start_event(&mut self, start: Start, event: Event, wanted: Wanted) -> Progress {
        let state = self.services.machines().of(start);
        match (event, State::read(state.get())) {
            (Event::Asked, Some(State::Rest)) => self.begin_start(start, wanted),
            (Event::Started, Some(State::Starts)) if start == Start::New => self.go_to_first_place(wanted),
            (Event::Started, Some(State::Starts)) => {
                self.started_again();
                state.set(State::Rest as u16);
                Progress::Over
            }
            (Event::Moved, Some(State::Moves)) if start == Start::New => {
                self.over_with(wanted);
                state.set(State::Rest as u16);
                Progress::Over
            }
            (Event::Other, _) | (Event::Moved, _) if start == Start::Again || event == Event::Other => Progress::NotMine,
            _ => Progress::Refused,
        }
    }
    #[inline(never)]
    fn started_again(&mut self) {
        self.began();
        self.services.announce_end(Moving::Start, true);
        self.services.finish();
    }
    #[inline(never)]
    fn over_with(&mut self, wanted: Wanted) {
        self.memory.runtime.scale.set(NO_SCALE);
        self.services.tell(Stage::Over, wanted);
    }
    #[inline(never)]
    fn begin_start(&mut self, start: Start, wanted: Wanted) -> Progress {
        let runtime = self.memory.runtime;
        let mut at_rest = false;
        if start == Start::New {
            self.services.forget_state();
            at_rest = self.services.wait_for_rest();
            self.services.forget_wants();
        } else {
            runtime.halted.set(0);
        }
        self.services.take_request(start);
        if start == Start::New {
            let together = self.services.moves_together();
            runtime.together.set(together);
            self.services.tell(Stage::Begun, wanted);
            runtime.halted.set(0);
        } else {
            self.services.keep_place();
            runtime.scale.set(NO_SCALE);
        }
        if !self.services.ready() {
            self.read_unknown();
            if start == Start::New {
                runtime.scale.set(NO_SCALE);
                self.services.tell(Stage::Started, wanted);
                self.services.tell(Stage::Over, wanted);
            } else {
                self.services.finish();
            }
            return Progress::Over;
        }
        self.services.machines().of(start).set(State::Starts as u16);
        self.services.announce(Moving::Start, true);
        if at_rest { self.services.report_start(); } else { self.start(u8::from(start == Start::Again)); }
        Progress::GoesOn
    }
    #[inline(never)]
    fn go_to_first_place(&mut self, wanted: Wanted) -> Progress {
        let state = self.services.machines().of(Start::New);
        self.began();
        self.services.tell(Stage::Started, wanted);
        self.services.watch_values();
        if self.services.unknown() {
            state.set(State::Rest as u16);
            self.over_with(wanted);
            return Progress::Over;
        }
        state.set(State::Moves as u16);
        let runtime = self.memory.runtime;
        let iris = runtime.iris.get();
        let (target, approach, class) = if !self.services.has_distance(wanted) {
            let scale = runtime.scale.get();
            if scale == NO_SCALE { (self.services.wanted_place(wanted, iris), 1, CALCULATED) } else {
                let place = self.services.place_for_scale(scale, iris);
                runtime.scaled_place.set(place);
                runtime.scaled_iris.set(iris);
                (place, FROM_EITHER_SIDE, CALCULATED)
            }
        } else if let Some(kept) = self.services.place_from_sleep() {
            (self.services.place_now(kept, wanted, iris), kept.approach.min(FROM_EITHER_SIDE), 0)
        } else if runtime.kept_place.get() != NO_PLACE && self.services.same_lens() {
            let kept = Kept { place: runtime.kept_place.get(), approach: runtime.kept_approach.get(), zoom: runtime.kept_zoom.get() };
            (self.services.place_now(kept, wanted, iris), kept.approach.min(FROM_EITHER_SIDE), 0)
        } else {
            (self.services.far_place(wanted, iris), 1, 0)
        };
        let last = self.services.is_last();
        self.focus(&Focus { distance: target.wrapping_sub(runtime.place.get()), rate: Rate::NONE, approach, side: 0, class, last }, MOVED);
        if class == CALCULATED && approach == FROM_EITHER_SIDE { self.services.aim(); }
        Progress::GoesOn
    }
}
