//! Lens control's task: takes the messages, reads the lens after a movement, and passes each event to the requests under way.
use crate::aim::Goal;
use crate::drive::Lens;
use crate::focus_requests::{AlongEvent, FocusEvent, FocusRequest, FocusServices, Group, Place};
use crate::shared::{Callback, Shared};
use crate::start::{self, Moving, Progress, Start, Wanted};

/// A message to the task without its `0x4200`, or what the machines tell each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Event(pub(crate) u32);
impl Event {
    pub(crate) const OPEN: Self = Self(0);
    pub(crate) const CLOSE: Self = Self(1);
    pub(crate) const START: Self = Self(2);
    pub(crate) const START_AGAIN: Self = Self(3);
    pub(crate) const TO_FIRST: Self = Self(4);
    pub(crate) const TO_SECOND: Self = Self(5);
    pub(crate) const TO_THIRD: Self = Self(6);
    pub(crate) const COMBINED: Self = Self(7);
    pub(crate) const COMBINED_HALTS: Self = Self(9);
    pub(crate) const BY_DISTANCE: Self = Self(0xb);
    pub(crate) const AT_RATE: Self = Self(0xc);
    pub(crate) const NEW_RATE: Self = Self(0xd);
    pub(crate) const AT_RATE_HALTS: Self = Self(0xe);
    pub(crate) const INTO_LIMITS: Self = Self(0xf);
    pub(crate) const SPAN: Self = Self(0x10);
    pub(crate) const TO_SCALE: Self = Self(0x11);
    pub(crate) const TO_SCALE_HALTS: Self = Self(0x12);
    pub(crate) const APERTURE: Self = Self(0x13);
    pub(crate) const WATCH: Self = Self(0x14);
    pub(crate) const READ_PLACE: Self = Self(0x17);
    pub(crate) const ZOOM_WATCH: Self = Self(0x1e);
    pub(crate) const PICTURE_ZOOM: Self = Self(0x20);
    pub(crate) const FIRST_READING: Self = Self(0x31);
    pub(crate) const FOCUS_MOVED: Self = Self(0x33);
    pub(crate) const RATE_MOVED: Self = Self(0x34);
    pub(crate) const LIMITS_MOVED: Self = Self(0x35);
    pub(crate) const SPAN_MOVED: Self = Self(0x36);
    pub(crate) const SCALE_MOVED: Self = Self(0x37);
    pub(crate) const COMBINED_MOVED: Self = Self(0x38);
    pub(crate) const FOCUS_FAILED: Self = Self(0x39);
    pub(crate) const FOCUS_HELD: Self = Self(0x3a);
    pub(crate) const LAST_FOCUS: Self = Self(0x3c);
    pub(crate) const FIRST_APERTURE: Self = Self(0x3f);
    pub(crate) const APERTURE_MOVED: Self = Self(0x40);
    pub(crate) const LAST_APERTURE: Self = Self(0x41);
    pub(crate) const STOPS: Self = Self(0x45);
    pub(crate) const HALTS: Self = Self(0x46);
    pub(crate) const STARTED: Self = Self(0x4c);
    pub(crate) const ASKS_ALONG: Self = Self(0x55);
    pub(crate) const BEGINS_ALONG: Self = Self(0x58);
    pub(crate) const ASKS: Self = Self(0x5c);

    pub(crate) fn message(self) -> u16 { MESSAGES + self.0 as u16 }
    /// `0x4215`, `0x4216`, `0x4218` to `0x421a`, `0x421c` and `0x421d` serve only stock's service commands and its load test.
    fn left_out(self) -> bool { matches!(self.0, 0x15 | 0x16 | 0x18..=0x1a | 0x1c | 0x1d) }
}

/// The number of the task's first message.
pub(crate) const MESSAGES: u16 = 0x4200;
pub(crate) const REQUESTS: usize = 33;
/// No request, in the places that name one.
pub(crate) const NONE: u32 = REQUESTS as u32;
const LAST_PLACE: u32 = 0xa0;
/// `current` while the wanted place's request has ended.
const ENDED: u32 = 0x50;
/// The requests that end with their message. The others end when their machine says so.
const ENDS_AT_ONCE: u64 = 1 | 1 << 1 | 1 << 8 | 1 << 9 | 1 << 0xa | 1 << 0xd | 1 << 0xe | 1 << 0x12 | 1 << 0x17 | 1 << 0x1e | 1 << 0x1f | 1 << 0x20;
fn ends_at_once(request: u32) -> bool { ENDS_AT_ONCE >> request & 1 != 0 }

/// The room of each request in stock's `0x95dc24`, which the machines read as `Jobs`.
#[repr(C)]
pub(crate) struct Room { taken: Shared<u32>, again: Shared<u32>, payload: [Shared<u32>; 9] }
#[repr(transparent)]
pub(crate) struct Rooms([Room; REQUESTS]);
impl Rooms {
    fn clear(&self) { for room in &self.0 { for word in [&room.taken, &room.again].into_iter().chain(&room.payload) { word.set(0); } } }
    /// Whether the room is free now. It stays taken once for a request that came again.
    pub(crate) fn end(&self, request: u32) -> bool {
        let Some(room) = self.0.get(request as usize) else { return false };
        let again = room.again.get() != 0;
        if again { &room.again } else { &room.taken }.set(0);
        !again
    }
    fn asker(&self, request: u32) -> Callback { self.0.get(request as usize).map_or(Callback::NONE, |room| Callback(room.payload[0].get())) }
    fn wanted(&self, request: u32) -> Wanted {
        let (room, at) = match request { 2 => (2, 4), 4..=6 => (request, 1), 7 | 9 => (7, 5), 8 => (8, 2), 0x11 => (0x11, 3), _ => return Wanted::NONE };
        self.0.get(room as usize).and_then(|room| room.payload.get(at)).map_or(Wanted::NONE, |word| Wanted(word.get()))
    }
}
const _: () = assert!(core::mem::size_of::<Rooms>() == 0x5ac);

/// The states of the machine for the whole lens, the first of stock's 17.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
enum Whole { Closed, Open, Idle, Starts, StartsAgain = 5, Combined, Focus = 8, CombinedAndFocus, Along, CombinedAfterAlong, PlaceAfterAlong, Place }
impl Whole {
    fn read(word: u16) -> Option<Self> {
        [Self::Closed, Self::Open, Self::Idle, Self::Starts, Self::StartsAgain, Self::Combined, Self::Focus, Self::CombinedAndFocus, Self::Along, Self::CombinedAfterAlong, Self::PlaceAfterAlong, Self::Place].into_iter().find(|state| *state as u16 == word)
    }
}

/// The drives that autofocus, the ring and the calculations ask for, second of the 17.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driving {
    Rest,
    Drives { request: FocusRequest, along: bool },
    /// The drive was cut short, and the lens has yet to say that it stands. `next` drives then.
    Held { next: Option<FocusRequest>, along: Follows },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Follows { No, Moves, Waits }
const fn drives(request: FocusRequest, along: bool) -> Driving { Driving::Drives { request, along } }
const fn held(next: Option<FocusRequest>, along: Follows) -> Driving { Driving::Held { next, along } }
const SECOND: FocusRequest = FocusRequest::Wanted(Place::Second, Wanted(0));
/// By the machine's word.
static DRIVING: [Driving; 21] = {
    use FocusRequest::{Distance, Limits, Rate, Scale, Span};
    [
        Driving::Rest, drives(Distance, false), drives(Distance, true), drives(Rate, false), drives(Rate, true), drives(Span, false), drives(Limits, false), drives(Limits, true), drives(Scale, false), drives(Scale, true),
        drives(SECOND, false), drives(SECOND, true), held(None, Follows::No), held(None, Follows::Moves), held(Some(Distance), Follows::No), held(Some(Distance), Follows::Moves), held(Some(Rate), Follows::No), held(Some(Rate), Follows::Moves),
        held(None, Follows::Waits), held(Some(Distance), Follows::Waits), held(Some(Rate), Follows::Waits),
    ]
};

/// The drives to the places of requests `0x4204` and `0x4206`, third of the 17.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
enum Placing { Rest, First, FirstAlong, Third, ThirdAlong }
impl Placing {
    fn read(word: u16) -> Option<Self> { [Self::Rest, Self::First, Self::FirstAlong, Self::Third, Self::ThirdAlong].into_iter().find(|state| *state as u16 == word) }
    fn of(place: Place, along: bool) -> Self { match (place, along) { (Place::Third, false) => Self::Third, (Place::Third, true) => Self::ThirdAlong, (_, false) => Self::First, (_, true) => Self::FirstAlong } }
}

pub(crate) trait TaskServices: FocusServices {
    /// Waits for the next message.
    fn receive(&mut self) -> Event;
    /// Its content into a request's room.
    fn take_payload(&mut self, room: &[Shared<u32>; 9]);
    /// The asker a message names first.
    fn message_asker(&mut self) -> Callback;
    fn tell_place(&mut self, watcher: Callback, place: i16);
    fn tell_read(&mut self, done: Callback, failed: bool, place: i16);
    fn distance_kind(&mut self, wanted: Wanted) -> u32;
    fn tell_unknown(&mut self, watcher: Callback, unknown: u32);
}

impl<S: TaskServices> Lens<'_, S> {
    pub(crate) fn run(&mut self) -> ! {
        self.services.machines().clear();
        loop {
            let event = self.services.receive();
            self.take(event);
            if event.0 < NONE && ends_at_once(event.0) {
                self.end_request(event.0);
                let current = &self.memory.runtime.current;
                if current.get() == event.0 { current.set(ENDED); }
            }
        }
    }
    fn take(&mut self, event: Event) {
        let runtime = self.memory.runtime;
        let mut wanted = Wanted::NONE;
        if let Some(room) = self.services.rooms().0.get(event.0 as usize) {
            if room.taken.get() == 0 {
                self.services.take_payload(&room.payload);
                room.taken.set(1);
                wanted = self.services.rooms().wanted(event.0);
                if runtime.current.get() == NONE && wanted != Wanted::NONE { runtime.current.set(event.0); }
            } else if !ends_at_once(event.0) {
                room.again.set(1);
            }
        } else {
            wanted = self.services.rooms().wanted(runtime.current.get());
        }
        self.read_after(event);
        self.whole_event(event, wanted);
    }
    /// The lens's values once a movement is over, for those who watch them.
    fn read_after(&mut self, event: Event) {
        let focus = (Event::FIRST_READING.0..=Event::LAST_FOCUS.0).contains(&event.0);
        let aperture = (Event::FIRST_APERTURE.0..=Event::LAST_APERTURE.0).contains(&event.0);
        let started = event == Event::STARTED;
        if focus {
            let by_distance = self.services.rooms().0.get(Event::BY_DISTANCE.0 as usize).is_some_and(|room| room.taken.get() != 0);
            match self.services.jobs().moved(event, by_distance) {
                Some((unknown, direction, mode)) => self.focus_moved(unknown, direction, mode),
                None => self.focus_settled(),
            }
        }
        if aperture && self.memory.runtime.aperture_moves.get() != 0 { self.aperture_settled(); }
        if focus || started {
            self.tell_unknown(self.services.focus());
            let runtime = self.memory.runtime;
            if runtime.place_watched.get() == 1 {
                if let Some(watcher) = runtime.place_watcher.get().given() { self.services.tell_place(watcher, runtime.place.get()); }
            }
        }
        if aperture || started { self.tell_unknown(self.services.aperture()); }
    }
    #[inline(never)]
    fn tell_unknown(&mut self, group: Group) {
        if group != Group::Unknown { return; }
        if let Some(watcher) = self.memory.runtime.values_watcher.get().given() { let unknown = self.unknown_groups(); self.services.tell_unknown(watcher, unknown); }
    }

    fn whole(&self, state: Whole) { self.services.machines().whole().set(state as u16); }
    /// What a machine said, and where the lens as a whole stands once that machine is done or goes on.
    fn then(&self, progress: Progress, over: Option<Whole>, goes_on: Option<Whole>) -> Progress {
        let next = match progress { Progress::Over => over, Progress::GoesOn => goes_on, Progress::Refused | Progress::NotMine => None };
        if let Some(next) = next { self.whole(next); }
        progress
    }
    /// Nothing but the aperture is left, or not even that.
    #[inline(never)]
    fn along_only(&mut self, moves: Option<Whole>) -> Progress { let along = self.along_event(AlongEvent::Asks); self.then(along, Some(Whole::Idle), moves) }
    fn after(&mut self, progress: Progress, goes_on: Option<Whole>, moves: Option<Whole>) -> Progress { if progress == Progress::Over { self.along_only(moves) } else { self.then(progress, None, goes_on) } }
    /// Ends a request that is [left out](Event::left_out), with its asker.
    #[inline(never)]
    fn refuse_left_out(&mut self, event: Event) {
        self.end_request(event.0);
        if let Some(asker) = self.services.rooms().asker(event.0).given() { self.services.answer(asker, [0; 4]); }
    }
    /// Ends a request that comes at the wrong time, with its asker.
    #[inline(never)]
    fn reject(&mut self, event: Event) -> Progress {
        match event {
            Event::BY_DISTANCE => self.end_without_drive(FocusRequest::Distance),
            Event::AT_RATE => self.end_without_drive(FocusRequest::Rate),
            Event::INTO_LIMITS => self.end_without_drive(FocusRequest::Limits),
            Event::SPAN => self.end_without_drive(FocusRequest::Span),
            Event::TO_SCALE => self.end_without_drive(FocusRequest::Scale),
            Event::APERTURE => self.end_along(),
            Event::TO_SECOND => {
                self.end_request(event.0);
                if let Some(asker) = self.services.message_asker().given() { let unknown = self.unknown_groups(); self.services.answer(asker, [0, 0, unknown, 0]); }
            }
            _ => {}
        }
        Progress::GoesOn
    }

    #[inline(never)]
    pub(crate) fn whole_event(&mut self, event: Event, wanted: Wanted) -> Progress {
        use Whole::*;
        if matches!(event, Event::ZOOM_WATCH | Event::PICTURE_ZOOM) {
            self.aim(if event == Event::ZOOM_WATCH { Goal::ZoomWatch } else { Goal::Zoom }, wanted);
            return Progress::Refused;
        }
        if event.left_out() { self.refuse_left_out(event); return Progress::GoesOn; }
        let Some(state) = Whole::read(self.services.machines().whole().get()) else { return Progress::Refused };
        match event {
            Event::OPEN if state == Closed || state == Open => {
                self.services.rooms().clear();
                if state == Closed { self.whole(Open); }
                Progress::Over
            }
            Event::CLOSE if state == Open || state == Idle => { self.whole(Closed); Progress::Over }
            Event::START if state == Open || state == Idle => { let start = self.hear_start(Start::New, event, wanted); self.then(start, Some(Idle), Some(Starts)) }
            Event::START_AGAIN if state == Open || state == Idle => { let start = self.hear_start(Start::Again, event, wanted); self.then(start, Some(Open), Some(StartsAgain)) }
            Event::START_AGAIN if state == Along => {
                let start = self.hear_start(Start::Again, event, wanted);
                if start != Progress::Over { return self.then(start, None, Some(StartsAgain)); }
                let along = self.along_event(AlongEvent::Asks);
                self.then(along, Some(Open), None)
            }
            Event::OPEN | Event::CLOSE | Event::START | Event::START_AGAIN => Progress::Refused,
            Event::WATCH => {
                if state == Closed { return Progress::Refused; }
                let (watcher, watched) = self.services.jobs().place_watcher();
                self.memory.runtime.place_watched.set(watched);
                self.memory.runtime.place_watcher.set(watcher);
                self.end_request(event.0);
                Progress::Over
            }
            Event::READ_PLACE => {
                let (done, which) = self.services.jobs().place_asked();
                let failed = self.read_place(which.min(LAST_PLACE)).is_err();
                if let Some(done) = done.given() { self.services.tell_read(done, failed, self.memory.runtime.place.get()); }
                Progress::Over
            }
            Event::COMBINED => match state {
                Idle => { let combined = self.combined_event(event, wanted); self.then(combined, None, Some(Combined)) }
                Focus if self.services.jobs().zoom_only() => if self.combined_event(event, wanted) == Progress::Over { Progress::GoesOn } else { Progress::Refused },
                Along if self.services.zoom() == Group::Unknown => { self.whole(CombinedAfterAlong); Progress::Refused }
                Along => { let combined = self.combined_event(event, wanted); self.after(combined, Some(Combined), None) }
                _ => Progress::Refused,
            },
            Event::TO_FIRST if state == Along && self.services.zoom() == Group::Unknown => { self.whole(PlaceAfterAlong); Progress::Refused }
            Event::TO_FIRST | Event::TO_THIRD => match state {
                Idle => { let placing = self.placing_event(event, wanted); self.then(placing, None, Some(Place)) }
                Along => { let placing = self.placing_event(event, wanted); self.after(placing, Some(Place), None) }
                _ => Progress::Refused,
            },
            Event::COMBINED_HALTS => match state {
                Combined => { let combined = self.combined_event(event, wanted); self.after(combined, None, Some(Along)) }
                CombinedAndFocus => { let combined = self.combined_event(event, wanted); self.then(combined, Some(Focus), None) }
                CombinedAfterAlong => Progress::GoesOn,
                _ => Progress::Refused,
            },
            Event::BY_DISTANCE | Event::AT_RATE | Event::INTO_LIMITS | Event::SPAN | Event::TO_SCALE | Event::TO_SECOND | Event::HALTS | Event::NEW_RATE | Event::AT_RATE_HALTS | Event::TO_SCALE_HALTS => self.focus_asked(state, event, wanted),
            Event::APERTURE => match state {
                Closed | Open => { self.reject(event); Progress::Over }
                Idle => {
                    let class = self.services.jobs().along_class();
                    if !self.aperture_goes_alone(class) && self.focus_away() { self.reject(event); return Progress::Over; }
                    let along = self.along_event(AlongEvent::Asked);
                    self.then(along, None, Some(Along))
                }
                Combined | Focus | CombinedAndFocus | Place => self.under_way(state, event, wanted),
                _ => self.reject(event),
            },
            Event::STOPS => match state {
                Combined | Focus | CombinedAndFocus | Place => self.under_way(state, event, wanted),
                _ => self.along_event(AlongEvent::Stops),
            },
            _ => self.under_way(state, event, wanted),
        }
    }
    /// The focus went somewhere and has not gone back to rest.
    fn focus_away(&self) -> bool { self.services.focus() == Group::Rest && self.services.focus_moved() }

    #[inline(never)]
    fn focus_asked(&mut self, state: Whole, event: Event, wanted: Wanted) -> Progress {
        use Whole::*;
        let steers = matches!(event, Event::HALTS | Event::NEW_RATE | Event::AT_RATE_HALTS | Event::TO_SCALE_HALTS);
        let from_autofocus = matches!(event, Event::BY_DISTANCE | Event::AT_RATE);
        let (over, goes_on) = match state {
            Idle if event == Event::AT_RATE_HALTS => (None, None),
            Idle if event != Event::TO_SCALE_HALTS => (None, Some(Focus)),
            Combined if from_autofocus => (None, Some(CombinedAndFocus)),
            Focus => { let driving = self.driving_event(event, wanted); return self.after(driving, None, Some(Along)); }
            CombinedAndFocus if from_autofocus || steers && event != Event::TO_SCALE_HALTS => (Some(Combined), None),
            Along if !matches!(event, Event::NEW_RATE | Event::TO_SCALE_HALTS | Event::SPAN) => { let driving = self.driving_event(event, wanted); return self.after(driving, Some(Focus), None); }
            _ if steers => return Progress::Refused,
            Closed => { self.reject(event); return Progress::Over; }
            _ => return self.reject(event),
        };
        let driving = self.driving_event(event, wanted);
        self.then(driving, over, goes_on)
    }
    #[inline(never)]
    fn under_way(&mut self, state: Whole, event: Event, wanted: Wanted) -> Progress {
        use Whole::*;
        let progress = match state {
            Closed | Open | Idle => return Progress::Refused,
            Starts => { let start = self.hear_start(Start::New, event, wanted); return self.then(start, Some(Idle), None); }
            StartsAgain => { let start = self.hear_start(Start::Again, event, wanted); return self.then(start, Some(Open), None); }
            Along => { let along = self.along(event); return self.then(along, Some(Idle), None); }
            CombinedAfterAlong | PlaceAfterAlong => {
                let along = self.along(event);
                if along != Progress::Over { return along; }
                let (progress, goes_on) = if state == CombinedAfterAlong { (self.combined_event(Event::COMBINED, wanted), Combined) } else { (self.placing_event(Event::TO_FIRST, wanted), Place) };
                return self.then(progress, None, Some(goes_on));
            }
            CombinedAndFocus => {
                let driving = self.driving_event(event, wanted);
                let combined = self.combined_event(event, wanted);
                return match (driving, combined) {
                    (Progress::Over, Progress::Over) => self.along_only(Some(Along)),
                    (Progress::Over, _) => { self.whole(Combined); Progress::GoesOn }
                    (_, Progress::Over) => { self.whole(Focus); Progress::GoesOn }
                    (Progress::GoesOn, _) | (_, Progress::GoesOn) => Progress::GoesOn,
                    _ => Progress::Refused,
                };
            }
            Combined => self.combined_event(event, wanted),
            Focus => self.driving_event(event, wanted),
            Place => self.placing_event(event, wanted),
        };
        self.after(progress, None, Some(Along))
    }
    pub(crate) fn along(&mut self, event: Event) -> Progress {
        let event = match event {
            Event::ASKS_ALONG => AlongEvent::Asks,
            Event::BEGINS_ALONG => AlongEvent::Begins,
            Event::APERTURE => AlongEvent::Asked,
            Event::APERTURE_MOVED => AlongEvent::Moved,
            Event::STOPS => AlongEvent::Stops,
            _ => return Progress::NotMine,
        };
        self.along_event(event)
    }
    /// Passes the event to the aperture alone, for a machine that has nothing under way itself.
    fn along_beside(&mut self, event: Event) -> Progress { if self.along(event) == Progress::Over { Progress::GoesOn } else { Progress::Refused } }
    #[inline(never)]
    pub(crate) fn ask(&mut self, request: FocusRequest, event: Event) -> Progress {
        let heard = match (request, event) {
            (FocusRequest::Wanted(Place::First, wanted), Event::TO_FIRST) => if matches!(self.services.distance_kind(wanted), 1 | 2) { FocusEvent::Asked } else { FocusEvent::AskedForNothing },
            (FocusRequest::Wanted(Place::First, _), Event(0x24)) => FocusEvent::ApertureBefore,
            (FocusRequest::Wanted(Place::First, _), Event(0x2a)) => FocusEvent::ApertureSeen,
            (FocusRequest::Distance, Event::HALTS) | (FocusRequest::Rate, Event::AT_RATE_HALTS) | (FocusRequest::Scale, Event::TO_SCALE_HALTS) | (FocusRequest::Combined(_), Event::COMBINED_HALTS) => FocusEvent::Halts,
            (FocusRequest::Distance | FocusRequest::Limits | FocusRequest::Wanted(..), Event::FOCUS_MOVED) | (FocusRequest::Rate, Event::RATE_MOVED) | (FocusRequest::Limits, Event::LIMITS_MOVED) | (FocusRequest::Span, Event::SPAN_MOVED)
                | (FocusRequest::Scale, Event::SCALE_MOVED) | (FocusRequest::Combined(_), Event::COMBINED_MOVED) => FocusEvent::Moved,
            (FocusRequest::Distance | FocusRequest::Rate, Event::FOCUS_FAILED) => FocusEvent::Failed,
            (FocusRequest::Distance | FocusRequest::Rate, Event::ASKS) => FocusEvent::Asks,
            (FocusRequest::Rate, Event::NEW_RATE) => FocusEvent::NewRate,
            (FocusRequest::Span, _) if event != Event::SPAN => FocusEvent::Other,
            (_, Event::APERTURE) => FocusEvent::ApertureAsked,
            (_, Event::APERTURE_MOVED) => FocusEvent::ApertureMoved,
            (_, Event::STOPS) => FocusEvent::Stops,
            _ if event.0 == request.number() => FocusEvent::Asked,
            _ => FocusEvent::Other,
        };
        self.focus_event(request, heard)
    }
    pub(crate) fn hear_start(&mut self, start: Start, event: Event, wanted: Wanted) -> Progress {
        let event = match (start, event) {
            (Start::New, Event::START) | (Start::Again, Event::START_AGAIN) => start::Event::Asked,
            (_, Event::STARTED) => start::Event::Started,
            (Start::New, Event::FOCUS_MOVED) => start::Event::Moved,
            _ => start::Event::Other,
        };
        self.start_event(start, event, wanted)
    }

    /// The drive with the zoom of request `0x4207`. Its machine's word is 1 while it goes on.
    #[inline(never)]
    fn combined_event(&mut self, event: Event, wanted: Wanted) -> Progress {
        let word = self.services.machines().combined();
        let request = FocusRequest::Combined(wanted);
        let goes_on = match word.get() { 0 => false, 1 => true, _ => return Progress::Refused };
        match event {
            Event::COMBINED if goes_on => return Progress::Refused,
            Event::COMBINED if self.services.jobs().zoom_only() => {
                self.note_zoom(wanted);
                self.end_without_drive(request);
                return Progress::Over;
            }
            _ if goes_on || event == Event::COMBINED => {}
            Event::COMBINED_HALTS => return Progress::Over,
            Event::APERTURE => return self.reject(event),
            Event::STOPS => return self.along_beside(event),
            _ => return Progress::NotMine,
        }
        let progress = self.ask(request, event);
        match progress { Progress::Over => word.set(0), Progress::GoesOn if !goes_on => word.set(1), _ => {} }
        progress
    }
    #[inline(never)]
    fn placing_event(&mut self, event: Event, wanted: Wanted) -> Progress {
        let word = self.services.machines().placing();
        let Some(state) = Placing::read(word.get()) else { return Progress::Refused };
        let (place, along) = match state {
            Placing::Rest => {
                let place = match event {
                    Event::TO_FIRST => Place::First,
                    Event::TO_THIRD => Place::Third,
                    Event::APERTURE => return self.reject(event),
                    Event::STOPS => return self.along_beside(event),
                    _ => return Progress::NotMine,
                };
                if place == Place::First && (self.services.zoom() == Group::Unknown || self.services.focus() == Group::Unknown) {
                    self.end_without_drive(FocusRequest::Wanted(place, wanted));
                    return Progress::Over;
                }
                let progress = self.ask(FocusRequest::Wanted(place, wanted), event);
                if progress == Progress::GoesOn { word.set(Placing::of(place, false) as u16); }
                return progress;
            }
            Placing::First => (Place::First, false),
            Placing::FirstAlong => (Place::First, true),
            Placing::Third => (Place::Third, false),
            Placing::ThirdAlong => (Place::Third, true),
        };
        match event {
            Event::TO_FIRST | Event::TO_THIRD => return Progress::Refused,
            Event::APERTURE if along => return self.reject(event),
            _ => {}
        }
        let progress = self.ask(FocusRequest::Wanted(place, wanted), event);
        let next = match progress {
            Progress::Over => Placing::Rest,
            Progress::GoesOn if event == Event::APERTURE => Placing::of(place, true),
            Progress::GoesOn if along && self.along_event(AlongEvent::Asks) == Progress::Over => Placing::of(place, false),
            _ => return progress,
        };
        word.set(next as u16);
        progress
    }

    fn set_driving(&self, state: Driving) {
        let state = match state { Driving::Drives { request: FocusRequest::Wanted(..), along } => drives(SECOND, along), state => state };
        if let Some(word) = DRIVING.iter().position(|known| *known == state) { self.services.machines().driving().set(word as u16); }
    }
    /// Where the drives stand after a machine spoke.
    fn driven(&self, progress: Progress, goes_on: Option<Driving>) -> Progress {
        match progress { Progress::Over => self.set_driving(Driving::Rest), Progress::GoesOn => if let Some(state) = goes_on { self.set_driving(state); }, _ => {} }
        progress
    }
    #[inline(never)]
    pub(crate) fn driving_event(&mut self, event: Event, wanted: Wanted) -> Progress {
        let Some(&state) = DRIVING.get(usize::from(self.services.machines().driving().get())) else { return Progress::Refused };
        let state = match state { Driving::Drives { request: FocusRequest::Wanted(place, _), along } => drives(FocusRequest::Wanted(place, wanted), along), state => state };
        match event {
            Event::BY_DISTANCE => self.asked(state, FocusRequest::Distance, event),
            Event::AT_RATE => self.asked(state, FocusRequest::Rate, event),
            Event::INTO_LIMITS => self.asked(state, FocusRequest::Limits, event),
            Event::SPAN => self.asked(state, FocusRequest::Span, event),
            Event::TO_SCALE => self.asked(state, FocusRequest::Scale, event),
            Event::TO_SECOND => self.asked(state, FocusRequest::Wanted(Place::Second, wanted), event),
            Event::HALTS => self.steered(state, FocusRequest::Distance, event),
            Event::NEW_RATE | Event::AT_RATE_HALTS => self.steered(state, FocusRequest::Rate, event),
            Event::TO_SCALE_HALTS => self.steered(state, FocusRequest::Scale, event),
            Event::FOCUS_FAILED => match state {
                Driving::Drives { request: request @ (FocusRequest::Distance | FocusRequest::Rate), along } => {
                    if self.ask(request, event) != Progress::Over { return Progress::Refused; }
                    let along = if self.along_event(AlongEvent::Asks) != Progress::Over { Follows::Moves } else if along && self.services.jobs().along_asked() { Follows::Waits } else { Follows::No };
                    self.set_driving(held(None, along));
                    Progress::GoesOn
                }
                _ => Progress::Refused,
            },
            Event::FOCUS_HELD => match state {
                Driving::Rest => Progress::Refused,
                Driving::Drives { request, .. } => if matches!(request, FocusRequest::Distance | FocusRequest::Rate) { Progress::GoesOn } else { Progress::Refused },
                Driving::Held { next, along } => self.stands(next, along),
            },
            Event::APERTURE => match state {
                Driving::Drives { request, along: false } if request != FocusRequest::Span => {
                    let progress = self.ask(request, event);
                    self.driven(progress, self.services.jobs().along_asked().then_some(drives(request, true)))
                }
                Driving::Held { next, along: Follows::No } => self.aperture_while_held(next),
                _ => self.reject(event),
            },
            Event::STOPS => match state {
                Driving::Drives { request: request @ (FocusRequest::Distance | FocusRequest::Scale | FocusRequest::Wanted(..)), .. } | Driving::Drives { request: request @ FocusRequest::Rate, along: true } => {
                    let progress = self.ask(request, event);
                    let along = matches!(state, Driving::Drives { along: true, .. });
                    let free = along && progress == Progress::GoesOn && if matches!(request, FocusRequest::Wanted(..)) { self.along_event(AlongEvent::Asks) == Progress::Over } else { !self.services.jobs().along_asked() };
                    self.driven(progress, free.then_some(drives(request, false)))
                }
                Driving::Held { next: Some(next), along: Follows::No } => self.next_after_aperture(next, event),
                _ => self.along_beside(event),
            },
            _ => match state {
                Driving::Drives { request, along } => {
                    let progress = self.ask(request, event);
                    let asked = self.services.jobs().along_asked();
                    self.driven(progress, (asked != along && request != FocusRequest::Span).then_some(drives(request, asked)))
                }
                Driving::Held { next: None, along: Follows::Moves } => {
                    let along = self.along_beside(event);
                    if along == Progress::GoesOn { self.set_driving(held(None, Follows::No)); }
                    along
                }
                Driving::Held { next: Some(next), along: Follows::Moves } => {
                    let progress = self.ask(next, event);
                    match progress { Progress::Over => self.set_driving(held(None, Follows::No)), Progress::GoesOn => self.set_driving(drives(next, false)), _ => {} }
                    progress
                }
                _ => Progress::NotMine,
            },
        }
    }
    #[inline(never)]
    fn asked(&mut self, state: Driving, request: FocusRequest, event: Event) -> Progress {
        match state {
            Driving::Rest => {
                let progress = self.ask(request, event);
                if progress == Progress::GoesOn {
                    let along = request != FocusRequest::Span && self.along_event(AlongEvent::Asks) != Progress::Over;
                    self.set_driving(drives(request, along));
                }
                progress
            }
            Driving::Held { next: None, along } if matches!(request, FocusRequest::Distance | FocusRequest::Rate) => {
                let progress = self.ask(request, event);
                if along == Follows::Waits && progress != Progress::GoesOn { return Progress::Refused; }
                if progress == Progress::GoesOn {
                    let waits = self.ask(request, Event::ASKS) == Progress::GoesOn;
                    if waits { self.set_driving(held(Some(request), along)); } else if along != Follows::Waits { self.set_driving(drives(request, along == Follows::Moves)); }
                }
                if progress == Progress::Over { Progress::GoesOn } else { progress }
            }
            _ => self.reject(event),
        }
    }
    /// A word to a drive that may be under way.
    #[inline(never)]
    fn steered(&mut self, state: Driving, request: FocusRequest, event: Event) -> Progress {
        match state {
            Driving::Drives { request: under_way, .. } if under_way == request => { let progress = self.ask(request, event); self.driven(progress, None) }
            Driving::Held { next: Some(next), .. } if next == request => { self.ask(request, event); Progress::GoesOn }
            Driving::Rest if event == Event::AT_RATE_HALTS => self.ask(request, event),
            Driving::Rest => Progress::Over,
            _ => Progress::GoesOn,
        }
    }
    /// The lens stands after a drive that was cut short.
    #[inline(never)]
    fn stands(&mut self, next: Option<FocusRequest>, along: Follows) -> Progress {
        self.announce_end(Moving::Focus, true);
        let away = along == Follows::Waits && self.focus_away();
        if away { self.end_along(); }
        let Some(next) = next else {
            if away { return Progress::Over; }
            if along == Follows::Waits {
                let progress = self.along_event(AlongEvent::Asked);
                if !matches!(progress, Progress::Over | Progress::GoesOn) { return progress; }
            }
            self.set_driving(Driving::Rest);
            return Progress::Over;
        };
        let waits = along == Follows::Waits && !away;
        let event = if waits { Event::APERTURE } else if next == FocusRequest::Rate { Event::AT_RATE } else { Event::BY_DISTANCE };
        let progress = self.ask(next, event);
        self.driven(progress, Some(drives(next, waits || along == Follows::Moves)))
    }
    #[inline(never)]
    fn aperture_while_held(&mut self, next: Option<FocusRequest>) -> Progress {
        let class = self.services.jobs().along_class();
        if self.aperture_goes_alone(class) {
            if self.along_event(AlongEvent::Asked) == Progress::GoesOn { self.set_driving(held(next, Follows::Moves)); }
        } else if matches!(class, 5 | 6 | 8 | 9) { self.end_along(); } else { self.set_driving(held(next, Follows::Waits)); }
        Progress::GoesOn
    }
    #[inline(never)]
    fn next_after_aperture(&mut self, next: FocusRequest, event: Event) -> Progress {
        if self.along(event) != Progress::Over { return Progress::Refused; }
        let progress = self.ask(next, if next == FocusRequest::Rate { Event::AT_RATE } else { Event::BY_DISTANCE });
        match progress { Progress::Over => self.set_driving(held(None, Follows::No)), Progress::GoesOn => self.set_driving(drives(next, false)), _ => {} }
        progress
    }
}
