//! Requests `0x4204` to `0x4207`, `0x420b`, `0x420c` and `0x420f` to `0x4211`, which drive the focus, and the aperture that request `0x4213` moves along with a drive.
use crate::aim::{Goal, Zoomed};
use crate::bookkeeping::{Kind, Shown, ZoomReading};
use crate::drive::{Focus, Lens, Rate, Stop, RATE_SHIFT};
use crate::shared::{Callback, Shared};
use crate::start::{Moving, Progress, StartServices, Wanted};
use crate::task::{Event, Rooms};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group { Rest, Moves, Unknown }
impl Group { pub(crate) fn of(word: u32) -> Self { match word { 0 => Self::Rest, 1 => Self::Moves, _ => Self::Unknown } } }

/// Of requests `0x4204` to `0x4206`.
#[repr(C)]
pub(crate) struct WantedJob { done: Shared<Callback>, wanted: Shared<u32>, scale: Shared<i32>, unused_0c: [Shared<u32>; 8] }
/// Request `0x4202`.
#[repr(C)]
pub(crate) struct StartJob { pub(crate) done: Shared<Callback>, unused_04: Shared<u32>, pub(crate) kind: Shared<u32>, unused_0c: [Shared<u32>; 2], pub(crate) zoom_watcher: Shared<Callback>, pub(crate) values_watcher: Shared<Callback> }
#[repr(C)]
struct DistanceJob {
    done: Shared<Callback>,
    distance: Shared<i16>,
    unused_06: Shared<u16>,
    approach: Shared<u32>,
    unused_0c: Shared<u32>,
    side: Shared<u32>,
    class: Shared<u32>,
    last: Shared<u32>,
}
#[repr(C)]
struct RateJob {
    open: Shared<u32>,
    unused_04: Shared<u32>,
    done: Shared<Callback>,
    distance: Shared<i16>,
    unused_0e: Shared<u16>,
    rate: Shared<u32>,
    approach: Shared<u32>,
    unused_18: Shared<u32>,
    side: Shared<u32>,
    class: Shared<u32>,
    last: Shared<u32>,
    unused_28: Shared<u32>,
    /// Request `0x420d` and its rate.
    change: Shared<u32>,
    unused_30: Shared<u32>,
    new_rate: Shared<u32>,
}
#[repr(C)]
pub(crate) struct LimitsJob {
    done: Shared<Callback>,
    toward: Shared<u32>,
    pub(crate) scale: Shared<u32>,
    unused_0c: Shared<u32>,
    low: Shared<i16>,
    high: Shared<i16>,
    side: Shared<u32>,
    class: Shared<u32>,
    unused_1c: Shared<u32>,
    pub(crate) width: Shared<u32>,
}
/// Request `0x4210`.
#[repr(C)]
struct SpanJob { done: Shared<Callback>, distance: Shared<i16>, low: Shared<i16>, high: Shared<i16>, unused_0a: Shared<u16>, class: Shared<u32> }
/// Request `0x4207`.
#[repr(C)]
struct CombinedJob { done: Shared<Callback>, scale: Shared<i32>, table: Shared<u32>, unused_0c: Shared<u32>, zoom_only: Shared<u32> }
#[repr(C)]
struct ScaleJob { done: Shared<Callback>, scale: Shared<i32>, class: Shared<u32> }
/// What the requests gave, stock's `0x95dc24`.
#[repr(C)]
pub(crate) struct Jobs {
    unused_000: [Shared<u32>; 24],
    start: StartJob,
    unused_07c: [Shared<u32>; 4],
    /// Request `0x4203`.
    again_done: Shared<Callback>,
    unused_090: [Shared<u32>; 10],
    wanted: [WantedJob; 3],
    combined: CombinedJob,
    unused_150: [Shared<u32>; 39],
    distance: DistanceJob,
    unused_208: [Shared<u32>; 2],
    rate: RateJob,
    unused_248: [Shared<u32>; 21],
    limits: LimitsJob,
    unused_2c0: [Shared<u32>; 2],
    span: SpanJob,
    unused_2d8: Shared<u32>,
    span_scale: Shared<i32>,
    unused_2e0: [Shared<u32>; 5],
    scale: ScaleJob,
    unused_300: [Shared<u32>; 17],
    /// 0 without an aperture along with the drive.
    along: Shared<u32>,
    unused_348: Shared<u32>,
    along_done: Shared<Callback>,
    along_stop: Shared<u32>,
    along_fast: Shared<u32>,
    unused_358: Shared<u32>,
    along_side: Shared<u32>,
    along_class: Shared<u32>,
    unused_364: [Shared<u32>; 5],
    place_watcher: Shared<Callback>,
    place_watched: Shared<u32>,
    unused_380: [Shared<u32>; 31],
    /// Request `0x4217`.
    place_done: Shared<Callback>,
    place_asked: Shared<u8>,
    unused_404: [Shared<u32>; 75],
    zoom_watch: Shared<u32>,
    unused_534: [Shared<u32>; 21],
    /// Request `0x4220`.
    picture_zoom: Shared<u32>,
    picture_table: Shared<u32>,
    picture_first: Shared<u32>,
}
impl Jobs {
    pub(crate) fn wanted_scale(&self, request: u32) -> Option<i32> { self.wanted.get((request as usize).checked_sub(Place::First as usize)?).map(|job| job.scale.get()) }
    pub(crate) fn start(&self) -> &StartJob { &self.start }
    pub(crate) fn again_done(&self) -> Callback { self.again_done.get() }
    fn along_order(&self) -> Stop { Stop { index: self.along_stop.get(), fast: self.along_fast.get() == 1, side: self.along_side.get(), kind: self.along_class.get() } }
    pub(crate) fn combined_zoom(&self) -> Zoomed { Zoomed { zoom: self.combined.scale.get() as u32, table: self.combined.table.get() } }
    pub(crate) fn limits_width(&self) -> u32 { self.limits.width.get() }
    pub(crate) fn zoom_watch(&self) -> u32 { self.zoom_watch.get() }
    /// With whether it is the first since the start.
    pub(crate) fn picture_zoom(&self) -> (Zoomed, bool) { (Zoomed { zoom: self.picture_zoom.get(), table: self.picture_table.get() }, self.picture_first.get() == 1) }
    pub(crate) fn along_asked(&self) -> bool { self.along.get() == 1 }
    pub(crate) fn along_class(&self) -> u32 { self.along_class.get() }
    pub(crate) fn zoom_only(&self) -> bool { self.combined.zoom_only.get() == 1 }
    pub(crate) fn place_watcher(&self) -> (Callback, u32) { (self.place_watcher.get(), self.place_watched.get()) }
    pub(crate) fn place_asked(&self) -> (Callback, u32) { (self.place_done.get(), u32::from(self.place_asked.get())) }
    /// For the drives of autofocus that are over: whether the lens is asked which values it lacks, the way and the approach.
    pub(crate) fn moved(&self, event: Event, by_distance: bool) -> Option<(bool, i32, u32)> {
        let (distance, rate) = (&self.distance, &self.rate);
        match event {
            Event::FOCUS_MOVED if by_distance && matches!(distance.class.get(), 5..=8) => Some((matches!(distance.class.get(), 6 | 7), i32::from(distance.distance.get()), distance.approach.get())),
            Event::RATE_MOVED if rate.open.get() != 0 && matches!(rate.class.get(), 5..=8) => Some((false, i32::from(rate.distance.get()), rate.approach.get())),
            _ => None,
        }
    }
}
const _: () = assert!(core::mem::offset_of!(Jobs, place_watcher) == 0x378);
const _: () = assert!(core::mem::offset_of!(Jobs, place_asked) == 0x400);
const _: () = assert!(core::mem::offset_of!(Jobs, zoom_watch) == 0x530);
const _: () = assert!(core::mem::offset_of!(Jobs, picture_first) == 0x590);
const _: () = assert!(core::mem::offset_of!(Jobs, start) == 0x60);
const _: () = assert!(core::mem::offset_of!(Jobs, again_done) == 0x8c);
const _: () = assert!(core::mem::offset_of!(Jobs, span_scale) == 0x2dc);
const _: () = assert!(core::mem::offset_of!(Jobs, wanted) == 0xb8);
const _: () = assert!(core::mem::offset_of!(Jobs, distance) == 0x1ec);
const _: () = assert!(core::mem::offset_of!(Jobs, rate) == 0x210);
const _: () = assert!(core::mem::offset_of!(Jobs, limits) == 0x29c);
const _: () = assert!(core::mem::offset_of!(Jobs, combined.zoom_only) == 0x14c);
const _: () = assert!(core::mem::offset_of!(Jobs, span) == 0x2c8);
const _: () = assert!(core::mem::offset_of!(Jobs, scale) == 0x2f4);
const _: () = assert!(core::mem::offset_of!(Jobs, along) == 0x344);
const _: () = assert!(core::mem::offset_of!(Jobs, along_class) == 0x360);

/// Requests `0x4204`, `0x4205` and `0x4206`, each to a place that the calculations want.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Place { First = 4, Second, Third }
impl Place { fn of(self, jobs: &Jobs) -> &WantedJob { let [first, second, third] = &jobs.wanted; match self { Self::First => first, Self::Second => second, Self::Third => third } } }
/// `Limits` brings the focus between two places, `Span` goes a distance between two, `Scale` goes to a place of the scale, `Combined` to one with the zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusRequest { Distance, Rate, Limits, Span, Scale, Wanted(Place, Wanted), Combined(Wanted) }
impl FocusRequest {
    pub(crate) const fn number(self) -> u32 { match self { Self::Distance => 0xb, Self::Rate => 0xc, Self::Limits => 0xf, Self::Span => 0x10, Self::Scale => 0x11, Self::Wanted(place, _) => place as u32, Self::Combined(_) => COMBINED } }
    /// What each value of the machine's word means.
    fn states(self) -> &'static [Option<State>] {
        use Stage::*;
        const fn on(stage: Stage) -> Option<State> { Some(State { stage, halted: false }) }
        const fn off(stage: Stage) -> Option<State> { Some(State { stage, halted: true }) }
        match self {
            Self::Distance | Self::Rate => &const { [on(Rest), on(Waits), on(ApertureFirst), off(Waits), off(ApertureFirst), on(MovesApertureNext), on(Moves)] },
            Self::Limits => &const { [on(Rest), on(MovesApertureNext), on(Moves)] },
            Self::Span => &const { [on(Rest), on(Moves)] },
            Self::Combined(_) => &const { [on(Rest), on(Waits), on(Moves), off(Moves)] },
            Self::Scale => &const { [on(Rest), on(Waits), on(Moves), off(Moves), on(MovesApertureNext), off(MovesApertureNext)] },
            Self::Wanted(Place::First, _) => &const { [on(Rest), None, None, None, on(MovesApertureNext), None, on(Waits), on(ApertureFirst), on(Moves)] },
            Self::Wanted(..) => &const { [on(Rest), on(Waits), on(ApertureFirst), on(MovesApertureNext), on(Moves)] },
        }
    }
}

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
pub(crate) enum FocusEvent {
    Asks, Asked, Halts, NewRate, Moved, Failed, ApertureAsked, ApertureMoved, Stops,
    /// Request `0x4204` without one of the two kinds of distance it knows.
    AskedForNothing,
    /// Stock's events `0x24` and `0x2a`, for an aperture that moves before request `0x4204`. Stock never lets it.
    ApertureBefore, ApertureSeen,
    Other,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage { Rest, Waits, ApertureFirst, MovesApertureNext, Moves }
/// `halted`: the drive stops as soon as it began, or has been stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State { stage: Stage, halted: bool }

#[derive(Clone, Copy)]
struct Limits { low: i16, high: i16 }
impl Limits {
    /// Where a way ends that goes up (0), down (1), or either way.
    fn stop(self, place: i16, distance: i16, toward: u32) -> i16 {
        let target = place.wrapping_add(distance);
        match toward {
            0 if place >= self.high => place,
            1 if place <= self.low => place,
            0 => target.min(self.high),
            1 => target.max(self.low),
            _ => target,
        }
    }
}
pub(crate) const NO_ZOOM: u32 = 0x80;

/// How a request ended, for its asker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End { Moved, Not }
/// The word of a lens that shows no movement: which of its groups give no value.
const ZOOM_UNKNOWN: u32 = 2;
const FOCUS_UNKNOWN: u32 = 1;
const APERTURE_UNKNOWN: u32 = 4;
/// What tells the task that a movement is over, each by a message of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum Teller { Moved = 0x4233, AtRate, ToLimit, InSpan, ToScale, Combined, Aperture = 0x4240 }
const FROM_EITHER_SIDE: u32 = 2;
const COMBINED: u32 = 7;

pub(crate) trait FocusServices: StartServices {
    fn jobs(&self) -> &'static Jobs;
    fn along(&self) -> &'static Along;
    fn zoom(&self) -> Group;
    fn focus(&self) -> Group;
    fn aperture(&self) -> Group;
    /// Whether the group moves or has moved since the lens was last at rest.
    fn zoom_moved(&self) -> bool;
    fn focus_moved(&self) -> bool;
    fn aperture_moved(&self) -> bool;
    fn rooms(&self) -> &'static Rooms;
    /// How much of a start its asker knows, stock's `0x955e8c`.
    fn told(&self) -> &'static Shared<u16>;
    fn teller(&self, teller: Teller) -> Callback;
    fn goes_alone(&mut self, row: u32, column: usize) -> bool;
    /// Whether a group of the lens is taken.
    fn tell_taken(&mut self, moving: Moving, taken: bool);
    /// Whether the camera is busy with it.
    fn tell_busy(&mut self, moving: Moving, busy: bool);
    fn version(&mut self) -> Option<u16>;
    fn keep_lens(&mut self);
    fn forget_lens(&mut self);
    fn answer(&mut self, callback: Callback, words: [u32; 4]);
    /// The place of a scale for a lens at rest.
    fn place_of_scale(&mut self, scale: i32, wanted: Wanted, warmth: u32) -> i16;
    /// The place that belongs to `place` at another zoom.
    fn place_at_zoom(&mut self, from: Zoomed, to: Zoomed, place: i16, wanted: Wanted) -> i16;
    fn read_zoom(&mut self) -> ZoomReading;
    fn zoom_has_parts(&mut self) -> bool;
    fn watch_zoom(&mut self, slow: u32);
    fn forget_zoom(&mut self);
    fn watch_warmth(&mut self);
    fn forget_warmth(&mut self);
    /// Tells the picture's data the zoom.
    fn tell_zoom(&mut self, zoom: u32);
    /// Tells the display where the focus goes, on which scale and from which side.
    fn show_place(&mut self, place: i16, scale: i32, warmth: u32, way: u32);
    fn zoom_first(&mut self, wanted: Wanted) -> bool;
    /// The number of places of the zoom.
    fn zoom_places(&mut self) -> i32;
    /// The distance with the play of the gears, if the focus turns back.
    fn with_play(&mut self, distance: i16, toward: u32) -> i16;
    fn rate_for(&mut self, distance: i16, class: u32, last: bool) -> u32;
    fn picture_notes_aim(&mut self) -> bool;
    /// The range of places that are as good as the wanted one.
    fn good_places(&mut self, scale: i32, wanted: Wanted) -> (i16, i16);
    /// How far to go within the limits, and the approach.
    fn way_in_limits(&mut self, job: &LimitsJob, toward: u32) -> (i16, u32);
}

impl<S: FocusServices> Lens<'_, S> {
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
                self.announce(Moving::Aperture, true);
                let done = self.services.teller(Teller::Aperture);
                self.aperture(&self.services.jobs().along_order(), done);
                Progress::GoesOn
            }
            AlongEvent::Asked => { self.end_along(); Progress::Over }
            AlongEvent::Moved => {
                if along.moves() {
                    self.announce_end(Moving::Aperture, true);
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
    pub(crate) fn end_along(&mut self) {
        let job = self.services.jobs();
        if job.along.get() == 0 { return; }
        self.end_request(APERTURE_ALONG);
        self.memory.runtime.halted.set(0);
        if let Some(done) = job.along_done.get().given() { self.services.call(done); }
    }

    fn set(&self, request: FocusRequest, stage: Stage, halted: bool) {
        let state = Some(State { stage, halted });
        if let Some(word) = request.states().iter().position(|known| *known == state) { self.services.machines().of_focus(request).set(word as u16); }
    }
    #[inline(never)]
    pub(crate) fn focus_event(&mut self, request: FocusRequest, event: FocusEvent) -> Progress {
        use FocusEvent::*;
        let word = self.services.machines().of_focus(request).get();
        let Some(State { stage, halted }) = request.states().get(usize::from(word)).copied().flatten() else { return Progress::Refused };
        let waits = matches!(stage, Stage::Waits | Stage::ApertureFirst);
        let moves = matches!(stage, Stage::MovesApertureNext | Stage::Moves);
        let waits_alone = matches!(request, FocusRequest::Scale | FocusRequest::Combined(_));
        match event {
            Other if matches!(request, FocusRequest::Wanted(Place::Second, _)) && stage == Stage::MovesApertureNext => Progress::Refused,
            Other if matches!(request, FocusRequest::Combined(_)) => Progress::Refused,
            Other => Progress::NotMine,
            ApertureSeen => Progress::GoesOn,
            Asks => if waits { Progress::GoesOn } else { Progress::Over },
            Asked if stage == Stage::Rest => self.begin_focus(request),
            AskedForNothing if stage == Stage::Rest => { self.end_focus(request, End::Not); Progress::Over }
            Halts => {
                match stage {
                    Stage::Rest => return Progress::Over,
                    Stage::Waits if waits_alone => {
                        self.end_focus(request, End::Not);
                        self.set(request, Stage::Rest, false);
                        return Progress::Over;
                    }
                    _ if waits => self.set(request, stage, true),
                    _ if waits_alone => if !halted { self.hold(); self.set(request, stage, true); },
                    _ => self.hold(),
                }
                Progress::GoesOn
            }
            NewRate => {
                let job = &self.services.jobs().rate;
                let shift = self.services.setting(RATE_SHIFT);
                match stage {
                    Stage::Rest => return Progress::Over,
                    _ if moves => self.change_rate(Rate::scaled(job.new_rate.get(), shift)),
                    _ if !halted && job.open.get() != 0 && job.change.get() != 0 => job.rate.set(job.new_rate.get()),
                    _ => {}
                }
                Progress::GoesOn
            }
            Moved | Failed if moves => {
                if event == Moved {
                    if matches!(request, FocusRequest::Combined(_)) && halted { self.forget_aim(); }
                    self.announce_drive(request, false);
                    match request {
                        FocusRequest::Limits => self.show_aim(Shown::Here(self.services.jobs().limits.width.get() as i32)),
                        FocusRequest::Span => self.show_aim(Shown::Here(self.services.jobs().span_scale.get())),
                        FocusRequest::Wanted(place @ (Place::First | Place::Second), wanted) if !self.services.has_distance(wanted) => self.show_aim(Shown::Here(place.of(self.services.jobs()).scale.get())),
                        _ => {}
                    }
                }
                self.end_focus(request, if halted { End::Not } else { End::Moved });
                if stage == Stage::MovesApertureNext && (event == Moved || self.goes_alone(request)) { self.along_event(AlongEvent::Asked); }
                self.set(request, Stage::Rest, false);
                Progress::Over
            }
            ApertureAsked if stage == Stage::Rest => { self.end_along(); if matches!(request, FocusRequest::Combined(_)) { Progress::Over } else { Progress::GoesOn } }
            ApertureAsked if stage == Stage::Waits => {
                let along = self.along_event(AlongEvent::Asked);
                if request == FocusRequest::Scale { return along; }
                if matches!(request, FocusRequest::Combined(_)) { return if along == Progress::GoesOn { along } else { Progress::Refused }; }
                if along == Progress::Over { return self.drive(request, halted); }
                self.set(request, Stage::ApertureFirst, halted);
                along
            }
            ApertureAsked if stage == Stage::Moves => self.aperture_while_moving(request, halted),
            ApertureMoved if waits => { self.along_event(AlongEvent::Moved); self.drive(request, halted) }
            ApertureMoved if stage == Stage::Moves => { self.along_event(AlongEvent::Moved); Progress::GoesOn }
            Stops => {
                self.along_event(AlongEvent::Stops);
                if stage == Stage::Rest && matches!(request, FocusRequest::Combined(_)) { return Progress::Over; }
                if stage != Stage::Waits { return Progress::GoesOn; }
                if self.along_event(AlongEvent::Asks) == Progress::Over { return self.drive(request, halted); }
                if !waits_alone { self.set(request, Stage::ApertureFirst, halted); }
                Progress::GoesOn
            }
            Asked | AskedForNothing | Moved | Failed | ApertureAsked | ApertureMoved | ApertureBefore => Progress::Refused,
        }
    }
    #[inline(never)]
    fn goes_alone(&mut self, request: FocusRequest) -> bool {
        let jobs = self.services.jobs();
        match request {
            FocusRequest::Distance => self.class_goes_alone(jobs.distance.class.get()),
            FocusRequest::Rate => self.class_goes_alone(jobs.rate.class.get()),
            FocusRequest::Limits | FocusRequest::Span | FocusRequest::Scale => self.kind_goes_alone(Kind::Limits),
            FocusRequest::Combined(_) => self.kind_goes_alone(Kind::Combined),
            FocusRequest::Wanted(Place::First, _) => self.kind_goes_alone(Kind::First),
            FocusRequest::Wanted(Place::Second, _) => self.kind_goes_alone(Kind::Second),
            FocusRequest::Wanted(Place::Third, _) => self.kind_goes_alone(Kind::Third),
        }
    }
    /// A drive of the calculations' own, which waits for no aperture.
    fn calculated(&self, request: FocusRequest) -> bool {
        let jobs = self.services.jobs();
        match request { FocusRequest::Distance => matches!(jobs.distance.class.get(), 9 | 10), FocusRequest::Rate => matches!(jobs.rate.class.get(), 9 | 10), _ => false }
    }
    #[inline(never)]
    fn announce_drive(&mut self, request: FocusRequest, begins: bool) {
        let asked = !self.calculated(request);
        if begins { self.announce(Moving::Focus, asked); } else { self.announce_end(Moving::Focus, asked); }
    }
    /// Stock tells the asker of `0x4211` of a drive that is not needed as of one that is done.
    pub(crate) fn end_without_drive(&mut self, request: FocusRequest) { self.end_focus(request, if request == FocusRequest::Scale { End::Moved } else { End::Not }); }
    #[inline(never)]
    pub(crate) fn unknown_groups(&self) -> u32 {
        [(self.services.zoom(), ZOOM_UNKNOWN), (self.services.focus(), FOCUS_UNKNOWN), (self.services.aperture(), APERTURE_UNKNOWN)].into_iter().fold(0, |unknown, (group, bit)| if group == Group::Unknown { unknown | bit } else { unknown })
    }
    #[inline(never)]
    fn end_focus(&mut self, request: FocusRequest, end: End) {
        self.end_request(request.number());
        let jobs = self.services.jobs();
        let moved = u32::from(end == End::Moved);
        let done = match request { FocusRequest::Distance => &jobs.distance.done, FocusRequest::Rate => &jobs.rate.done, FocusRequest::Limits => &jobs.limits.done, FocusRequest::Span => &jobs.span.done, FocusRequest::Combined(_) => &jobs.combined.done, FocusRequest::Scale => &jobs.scale.done, FocusRequest::Wanted(place, _) => &place.of(jobs).done };
        let Some(done) = done.get().given() else { return };
        let unknown = self.unknown_groups();
        match request {
            FocusRequest::Scale => self.services.answer(done, [0, unknown, moved, 0]),
            FocusRequest::Combined(_) => {
                let scale = self.zoom_of_aim();
                let table = if scale == NO_ZOOM { Zoomed::word(NO_ZOOM, 0) } else { jobs.combined.table.get() };
                self.services.answer(done, [0, scale, table, unknown])
            }
            FocusRequest::Wanted(..) => self.services.answer(done, [0, moved, unknown, 0]),
            _ => self.services.call(done),
        }
    }

    fn begin_focus(&mut self, request: FocusRequest) -> Progress {
        if let FocusRequest::Wanted(place, wanted) = request {
            let moves = self.services.focus() == Group::Moves;
            let zoom = self.memory.runtime.zoom.get();
            if self.services.focus() == Group::Unknown || self.services.zoom() == Group::Unknown || !self.services.zoom_known(zoom) {
                self.end_focus(request, End::Not);
                return Progress::Over;
            }
            if moves || self.stands_there(place, wanted) {
                if place == Place::Third && self.services.picture_notes_aim() { self.aim(Goal::Scale(place as u32), wanted); }
                self.end_focus(request, End::Not);
                return Progress::Over;
            }
        } else if let FocusRequest::Combined(wanted) = request {
            let scale = &self.services.jobs().combined.scale;
            let last = self.services.zoom_places() - 1;
            if last < scale.get() { scale.set(last); } else if scale.get() < 0 { scale.set(0); }
            self.note_zoom(wanted);
            if self.services.focus() == Group::Unknown {
                self.end_focus(request, End::Not);
                return Progress::Over;
            }
        } else if self.services.focus() != Group::Rest || self.services.zoom() == Group::Unknown {
            self.end_without_drive(request);
            return Progress::Over;
        }
        let alone = self.goes_alone(request);
        let free = self.along_event(AlongEvent::Begins) == Progress::Over;
        let stays = request == FocusRequest::Span && self.services.jobs().span.distance.get() == 0;
        if alone && !stays { return self.go(request, false); }
        let calculated = matches!(request, FocusRequest::Limits | FocusRequest::Span) || self.calculated(request);
        if stays || !free && calculated || free && self.aperture_lost() {
            self.end_without_drive(request);
            return Progress::Over;
        }
        let waits_for_along = match request { FocusRequest::Distance => !calculated, FocusRequest::Rate => true, _ => false };
        if !free || waits_for_along && self.services.jobs().along.get() == 1 {
            self.set(request, Stage::Waits, false);
            return Progress::GoesOn;
        }
        self.go(request, false)
    }
    #[inline(never)]
    fn aperture_while_moving(&mut self, request: FocusRequest, halted: bool) -> Progress {
        let combined = matches!(request, FocusRequest::Combined(_));
        if self.goes_alone(request) {
            let along = self.along_event(AlongEvent::Asked);
            return match request {
                FocusRequest::Limits | FocusRequest::Scale => Progress::GoesOn,
                _ if along == Progress::GoesOn => Progress::GoesOn,
                FocusRequest::Wanted(Place::First, _) => { self.set(request, Stage::Rest, false); Progress::Refused }
                _ => Progress::Refused,
            };
        }
        let refused = combined || matches!(self.services.jobs().along_class.get(), 5 | 6 | 8 | 9) || request != FocusRequest::Scale && self.services.focus() == Group::Rest && self.services.focus_moved();
        if refused { self.end_along(); } else { self.set(request, Stage::MovesApertureNext, halted); }
        Progress::GoesOn
    }
    /// The aperture stands where it was sent and has not gone back to rest.
    fn aperture_lost(&self) -> bool { self.services.aperture() == Group::Rest && self.services.aperture_moved() }
    #[inline(never)]
    fn drive(&mut self, request: FocusRequest, halted: bool) -> Progress {
        if matches!(request, FocusRequest::Combined(_)) || !self.aperture_lost() { return self.go(request, halted); }
        self.set(request, Stage::Rest, false);
        self.end_without_drive(request);
        Progress::Over
    }
    #[inline(never)]
    fn go(&mut self, request: FocusRequest, halted: bool) -> Progress {
        self.set(request, Stage::Moves, false);
        self.announce_drive(request, true);
        let (order, done) = self.order(request);
        let done = self.services.teller(done);
        self.focus(&order, done);
        if request == FocusRequest::Scale { self.show_aim(Shown::Scaled); }
        if halted { self.hold(); }
        Progress::GoesOn
    }
    #[inline(never)]
    fn stands_there(&mut self, place: Place, wanted: Wanted) -> bool {
        let scale = place.of(self.services.jobs()).scale.get();
        let (low, high) = self.services.good_places(scale, wanted);
        (low..=high).contains(&self.memory.runtime.place.get())
    }
    #[inline(never)]
    fn order(&mut self, request: FocusRequest) -> (Focus, Teller) {
        let runtime = self.memory.runtime;
        let jobs = self.services.jobs();
        let place = runtime.place.get();
        let asked = |last: u32, services: &mut S| match last { 0 => false, 1 => true, _ => services.is_last() };
        match request {
            FocusRequest::Distance => {
                let job = &jobs.distance;
                let last = asked(job.last.get(), self.services);
                (Focus { distance: job.distance.get(), rate: Rate::NONE, approach: job.approach.get(), side: job.side.get(), class: job.class.get(), last }, Teller::Moved)
            }
            FocusRequest::Rate => {
                let job = &jobs.rate;
                let last = asked(job.last.get(), self.services);
                let rate = Rate::scaled(job.rate.get(), self.services.setting(RATE_SHIFT));
                (Focus { distance: job.distance.get(), rate, approach: job.approach.get(), side: job.side.get(), class: job.class.get(), last }, Teller::AtRate)
            }
            FocusRequest::Limits => {
                let job = &jobs.limits;
                let limits = Limits { low: job.low.get(), high: job.high.get() };
                let Limits { low, high } = limits;
                let toward = job.toward.get();
                let (target, approach, done) = match toward {
                    0 if place < low => (low, FROM_EITHER_SIDE, Teller::Moved),
                    1 if place > high => (high, FROM_EITHER_SIDE, Teller::Moved),
                    _ => {
                        let (distance, approach) = self.services.way_in_limits(job, toward);
                        (limits.stop(place, distance, toward), approach, Teller::ToLimit)
                    }
                };
                let last = self.services.is_last();
                (Focus { distance: target.wrapping_sub(place), rate: Rate::NONE, approach, side: job.side.get(), class: job.class.get(), last }, done)
            }
            FocusRequest::Span => {
                let job = &jobs.span;
                let toward = u32::from(job.distance.get() <= 0);
                let distance = self.services.with_play(job.distance.get(), toward);
                let distance = Limits { low: job.low.get(), high: job.high.get() }.stop(place, distance, toward).wrapping_sub(place);
                let last = self.services.is_last();
                let class = job.class.get();
                let rate = self.services.rate_for(distance, class, last);
                let rate = Rate::scaled(rate, self.services.setting(RATE_SHIFT));
                (Focus { distance, rate, approach: FROM_EITHER_SIDE, side: 0, class, last }, Teller::InSpan)
            }
            FocusRequest::Combined(wanted) => {
                self.aim(Goal::Combined, wanted);
                let class = if self.services.zoom_first(wanted) { 3 } else { 1 };
                let last = self.services.is_last();
                (Focus { distance: runtime.aim.get().saturating_sub(place), rate: Rate::NONE, approach: 0, side: 0, class, last }, Teller::Combined)
            }
            FocusRequest::Scale => {
                let warmth = runtime.warmth.get();
                let target = self.services.place_for_scale(jobs.scale.scale.get(), warmth);
                runtime.scaled_place.set(target);
                runtime.scaled_warmth.set(warmth);
                let last = self.services.is_last();
                (Focus { distance: target.wrapping_sub(place), rate: Rate::NONE, approach: FROM_EITHER_SIDE, side: 0, class: jobs.scale.class.get(), last }, Teller::ToScale)
            }
            FocusRequest::Wanted(which, wanted) => {
                self.aim(Goal::Scale(which as u32), wanted);
                let last = self.services.is_last();
                (Focus { distance: runtime.aim.get().wrapping_sub(place), rate: Rate::NONE, approach: 0, side: 0, class: 0, last }, Teller::Moved)
            }
        }
    }
}
const APERTURE_ALONG: u32 = 0x13;
