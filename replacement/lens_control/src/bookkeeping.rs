//! What lens control writes down and tells the rest of the camera around a request.
use crate::aim::{Goal, Zoomed};
use crate::drive::Lens;
use crate::focus_requests::{FocusServices, Group, NO_ZOOM};
use crate::start::{Moving, Wanted, FROM_EITHER_SIDE, NO_PLACE, NO_SCALE};

/// What a lens drives whatever its aperture does, by the row of its table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Kind { Combined = 2, Second, Other, Limits, First = 9, Third }
/// The rows for a class of a focus drive and of an aperture movement.
const FAST: u32 = 6;
const SLOW: u32 = 8;
/// The table's columns by what moves. Bit 0 is the zoom.
const FOCUS: usize = 2;
const APERTURE: usize = 4;

/// The zoom as the lens gives it: a place and how far it is from there.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct ZoomReading { missing: u32, place: u8, beside: u8, unused: u16 }
impl ZoomReading {
    pub(crate) const NONE: Self = Self { missing: 1, place: 0, beside: 0, unused: 0 };
    pub(crate) fn answered(word: u32) -> Self { Self { missing: 0, place: word as u8, beside: (word >> 8) as u8, unused: 0 } }
}
const BELOW: u8 = 0x80;
const ONE_ON: u8 = 0x40;
const PART: u8 = 0x3f;
const PART_SHIFT: u32 = 10;

/// Where the picture's data show the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown { Here(i32), Scaled }

/// How far the start has come, for its asker. Stock keeps four states here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
enum Told { Nothing, Started, All = 3 }
const STARTED: u32 = 2;
const REQUEST_START: u32 = 2;
const REQUEST_START_AGAIN: u32 = 3;

/// Stock holds it to -5 to 55 and has a low and a high bound for it among the settings; the recorded lens answers 28. That it is the warmth in degrees is an inference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Degrees(i16);
impl Degrees {
    /// `None` for a lens that gives none.
    fn of(word: u32) -> Option<Self> { (word >> 30 == 0).then_some(Self(i16::from((word as i8).clamp(-5, 55)))) }
}
const COLD: u32 = 0x3e_15a1;
const HOT: u32 = 0x3e_15df;
const MARGIN: u32 = 0x3e_15a2;
/// Which bound the warmth is past.
const BETWEEN: u32 = 0;
const PAST_COLD: u32 = 1;
const PAST_HOT: u32 = 3;

/// Whether the aperture may move while the focus does: the setting that allows it, and twice a time each with the three it has to be longer than.
const TOGETHER: u32 = 0x3e_00b0;
const TIMES: [(u32, [u32; 3]); 2] = [(0x4071, [0x3e_00b2, 0x3e_00b4, 0x3e_00b6]), (0x4073, [0x3e_00b8, 0x3e_00ba, 0x3e_00bc])];
const FIRST_VERSION: u16 = 200;

impl<S: FocusServices> Lens<'_, S> {
    /// Frees a request's room, unless the request came again while it was under way.
    #[inline(never)]
    pub(crate) fn end_request(&mut self, request: u32) {
        if self.services.rooms().end(request) && self.memory.runtime.current.get() == request { self.memory.runtime.current.set(crate::task::NONE); }
    }
    pub(crate) fn announce(&mut self, moving: Moving, asked: bool) {
        self.services.tell_taken(moving, true);
        if asked { self.services.tell_busy(moving, true); }
    }
    #[inline(never)]
    pub(crate) fn announce_end(&mut self, moving: Moving, asked: bool) {
        let away = match moving { Moving::Start => self.services.zoom_moved(), Moving::Focus => self.services.focus_moved(), Moving::Aperture => self.services.aperture_moved() };
        if away { return; }
        self.services.tell_taken(moving, false);
        if asked { self.services.tell_busy(moving, false); }
    }
    pub(crate) fn class_goes_alone(&mut self, class: u32) -> bool { self.row_goes_alone(match class { 5 => FAST, 6 | 7 => SLOW, _ => Kind::Other as u32 }, APERTURE | FOCUS) }
    pub(crate) fn aperture_goes_alone(&mut self, class: u32) -> bool { self.row_goes_alone(match class { 1 | 2 => FAST, 3 | 4 => SLOW, _ => Kind::Other as u32 }, APERTURE | FOCUS) }
    pub(crate) fn kind_goes_alone(&mut self, kind: Kind) -> bool { self.row_goes_alone(kind as u32, APERTURE | FOCUS) }
    #[inline(never)]
    fn row_goes_alone(&mut self, row: u32, moving: usize) -> bool {
        let zoom = usize::from(self.services.zoom_moved());
        self.services.goes_alone(row, moving | zoom)
    }

    /// Yes also marks a movement as under way.
    #[inline(never)]
    pub(crate) fn claim_aperture(&mut self) -> bool {
        let halted = &self.memory.runtime.halted;
        if self.services.aperture() != Group::Rest { return false; }
        if halted.get() == 1 { return true; }
        let kind = if self.services.zoom() == Group::Rest { Kind::Other } else { Kind::Combined };
        let alone = self.row_goes_alone(kind as u32, APERTURE | FOCUS * usize::from(self.services.focus_moved()));
        if alone { halted.set(1); }
        alone
    }
    pub(crate) fn last_way(&self) -> u32 { self.memory.runtime.switch_104.get().min(3) }
    #[inline(never)]
    pub(crate) fn show_aim(&mut self, shown: Shown) {
        if !self.services.ready() || self.services.focus() == Group::Unknown || self.services.zoom() == Group::Unknown { return; }
        let runtime = self.memory.runtime;
        let (place, scaled, last) = (runtime.place.get(), runtime.scaled_place.get(), self.last_way());
        match shown {
            Shown::Here(scale) => self.services.show_place(place, scale, runtime.warmth.get(), last),
            Shown::Scaled => {
                let way = match place.cmp(&scaled) { core::cmp::Ordering::Less => 0, core::cmp::Ordering::Greater => 1, core::cmp::Ordering::Equal => last };
                self.services.show_place(scaled, 0, runtime.scaled_warmth.get(), way);
            }
        }
    }

    fn lost(&self) -> bool { self.unknown_groups() != 0 }
    /// The zoom's table for the asker of a start or a combined drive.
    #[inline(never)]
    fn told_table(&mut self, zoom: u32) -> u32 { if self.services.zoom_known(zoom) { self.memory.runtime.zoom_table_read.get() } else { Zoomed::word(zoom, 0) } }
    pub(crate) fn zoom_of_aim(&self) -> u32 { if self.services.focus() != Group::Unknown && self.memory.runtime.aimed.get() != 0 { self.memory.runtime.zoom_read.get() } else { NO_ZOOM } }
    pub(crate) fn start_begins(&mut self) { self.services.told().set(Told::Nothing as u16); }
    #[inline(never)]
    pub(crate) fn tell_started(&mut self) {
        if self.services.told().get() != Told::Nothing as u16 { return; }
        self.services.told().set(Told::Started as u16);
        self.tell_start();
    }
    #[inline(never)]
    fn tell_start(&mut self) {
        let start = self.services.jobs().start();
        self.memory.runtime.start_kind.set(start.kind.get());
        let Some(done) = start.done.get().given() else { return };
        let zoom = self.memory.runtime.zoom.get();
        let table = if self.services.zoom_known(zoom) { self.memory.runtime.zoom_table_read.get() } else { 0 };
        self.services.answer(done, [STARTED, zoom, table, self.unknown_groups()]);
    }
    #[inline(never)]
    pub(crate) fn start_over(&mut self, wanted: Wanted) {
        let told = self.services.told();
        if told.get() == Told::All as u16 { return; }
        let first = told.get() == Told::Nothing as u16;
        self.aim(Goal::Here, wanted);
        self.forget_kept();
        if first { self.tell_start(); } else { told.set(Told::All as u16); }
        self.announce_end(Moving::Start, true);
        self.end_request(REQUEST_START);
        let Some(done) = self.services.jobs().start().done.get().given() else { return };
        let zoom = self.zoom_of_aim();
        let table = self.told_table(zoom);
        self.services.answer(done, [0, zoom, table, self.unknown_groups()]);
    }
    /// Ends request `0x4203` with its asker.
    #[inline(never)]
    pub(crate) fn started_again_over(&mut self) {
        self.forget_warmth();
        self.services.forget_zoom();
        self.end_request(REQUEST_START_AGAIN);
        if let Some(done) = self.services.jobs().again_done().given() { self.services.answer(done, [0, self.unknown_groups(), 0, 0]); }
    }
    pub(crate) fn take_start(&mut self) {
        let (runtime, start) = (self.memory.runtime, self.services.jobs().start());
        runtime.values_watcher.set(start.values_watcher.get());
        runtime.zoom_watcher.set(start.zoom_watcher.get());
        runtime.zoom.set(0);
        runtime.zoom_table.set(0);
        self.keep_zoom(0);
    }
    pub(crate) fn keep_zoom(&mut self, zoom: u32) {
        self.memory.runtime.zoom_read.set(zoom);
        self.memory.runtime.zoom_table_read.set(Zoomed::word(zoom, 0));
    }
    #[inline(never)]
    pub(crate) fn forget_kept(&mut self) {
        let runtime = self.memory.runtime;
        runtime.kept_place.set(NO_PLACE);
        runtime.kept_zoom.set(0);
        runtime.kept_aperture.set(0);
        runtime.kept_approach.set(FROM_EITHER_SIDE);
        self.services.forget_lens();
    }
    /// Keeps where the lens stands, for its next start.
    #[inline(never)]
    pub(crate) fn keep_place(&mut self) {
        if self.lost() || !self.services.ready() { self.forget_kept(); return; }
        let runtime = self.memory.runtime;
        if runtime.kept_place.get() != NO_PLACE { return; }
        let zoom = self.known_zoom();
        runtime.kept_place.set(runtime.place.get());
        runtime.kept_zoom.set(zoom as i32);
        runtime.kept_aperture.set(self.services.stop(runtime.aperture.get()));
        runtime.kept_approach.set(self.last_way());
        self.services.keep_lens();
    }
    #[inline(never)]
    pub(crate) fn forget_wants(&mut self) {
        let places = self.services.zoom_places() as u32;
        let runtime = self.memory.runtime;
        runtime.wants.clear(places, Zoomed::word(places, 0));
        for way in [&runtime.way, &runtime.way_noted] { way.set(NO_WAY); }
        for (word, value) in runtime.seen.iter().zip([NO_WAY, NO_WAY, NO_ZOOM, NO_ZOOM, 0]) { word.set(value); }
    }
    #[inline(never)]
    pub(crate) fn moves_together(&mut self) -> bool {
        self.services.ready() && self.services.version().is_some_and(|version| version >= FIRST_VERSION) && self.services.setting(TOGETHER) == 1
            && TIMES.into_iter().all(|(limit, parts)| self.wide_setting(limit) > parts.into_iter().map(|part| self.wide_setting(part)).sum::<u32>())
    }
    fn wide_setting(&mut self, key: u32) -> u32 { u32::from(self.services.setting(key)) | u32::from(self.services.setting(key + 1)) << 8 }

    #[inline(never)]
    pub(crate) fn forget_warmth(&mut self) {
        self.services.forget_warmth();
        self.memory.runtime.warmth_side.set(BETWEEN);
        self.memory.runtime.warmth.set(u32::MAX);
    }
    #[inline(never)]
    pub(crate) fn note_warmth(&mut self, word: u32, first: bool) {
        let side = &self.memory.runtime.warmth_side;
        let last = if first { BETWEEN } else { side.get() };
        side.set(Degrees::of(word).map_or(last, |now| self.past(now, last)));
        self.memory.runtime.warmth.set(word);
    }
    fn past(&mut self, Degrees(now): Degrees, last: u32) -> u32 {
        let (cold, hot) = (i16::from(self.services.setting(COLD) as i8), i16::from(self.services.setting(HOT) as i8));
        let margin = if last == BETWEEN { 0 } else { i16::from(self.services.setting(MARGIN)) };
        match last {
            BETWEEN | PAST_COLD if now > hot => PAST_HOT,
            BETWEEN | PAST_COLD => if now < cold + margin { PAST_COLD } else { BETWEEN },
            PAST_HOT if now < cold => PAST_COLD,
            PAST_HOT => if now <= hot - margin { BETWEEN } else { PAST_HOT },
            _ => BETWEEN,
        }
    }

    #[inline(never)]
    pub(crate) fn known_zoom(&mut self) -> u32 { let zoom = self.memory.runtime.zoom.get(); if self.services.zoom_known(zoom) { zoom } else { 0 } }
    pub(crate) fn no_scale(&self) {
        self.memory.runtime.scale.set(NO_SCALE);
        self.memory.runtime.scaled_place.set(NO_PLACE);
        self.memory.runtime.scaled_warmth.set(u32::MAX);
    }
    #[inline(never)]
    pub(crate) fn zoom_now(&mut self) -> Zoomed {
        let last = self.services.zoom_places() - 1;
        if !(0..=last).contains(&(self.known_zoom() as i32)) { return NOWHERE; }
        let reading = self.services.read_zoom();
        if reading.missing != 0 { NOWHERE } else { self.split(reading) }
    }
    #[inline(never)]
    pub(crate) fn split(&mut self, reading: ZoomReading) -> Zoomed {
        let last = self.services.zoom_places() - 1;
        let (place, part) = (i32::from(reading.place), reading.beside & PART);
        let one = i32::from(reading.beside & ONE_ON != 0);
        let (zoom, part) = if reading.beside & BELOW == 0 {
            let zoom = place + one;
            if zoom < last { (zoom, u32::from(part) << PART_SHIFT) } else { (last, 0) }
        } else {
            let back = one + i32::from(part != 0);
            if place < back { (0, 0) } else { (place - back, (u32::from(part) << PART_SHIFT).wrapping_neg() & 0xffff) }
        };
        Zoomed { zoom: zoom as u32, table: Zoomed::word(zoom as u32, part) }
    }
    /// The zoom of a picture's data and its part, within the lens's places.
    #[inline(never)]
    pub(crate) fn zoom_and_part(&mut self, table: u32) -> (i32, u32) {
        let zoom = table >> 16;
        if !self.services.zoom_known(zoom) { return (0, 0); }
        let last = self.services.zoom_places() - 1;
        (zoom as i32, if zoom as i32 >= last { 0 } else { table & 0xffff })
    }
    #[inline(never)]
    pub(crate) fn zoom_changed(&mut self, reading: ZoomReading) {
        if reading.missing != 0 { return; }
        let split = self.split(reading);
        let place = u32::from(reading.place);
        let (place, split) = if self.services.zoom_known(split.zoom) && self.services.zoom_known(place) { (place, split) } else { (0, NOWHERE) };
        let table = if self.services.zoom_has_parts() { split.table } else { Zoomed::word(place, 0) };
        if let Some(watcher) = self.memory.runtime.zoom_watcher.get().given() { self.services.answer(watcher, [place, table, 0, 0]); }
    }
    #[inline(never)]
    pub(crate) fn watch_zoom(&mut self, slow: u32) {
        self.memory.runtime.zoom_slow.set(slow);
        self.services.watch_zoom(slow);
    }
    #[inline(never)]
    pub(crate) fn watch_values(&mut self) {
        self.watch_zoom(0);
        let reading = self.services.read_zoom();
        if reading.missing == 0 && u32::from(reading.place) != self.memory.runtime.zoom.get() { self.zoom_changed(reading); }
        self.services.watch_warmth();
    }
    pub(crate) fn note_zoom(&mut self, wanted: Wanted) {
        if !self.services.zoom_first(wanted) { let zoom = self.memory.runtime.zoom.get(); self.services.tell_zoom(zoom); }
    }
}
const NO_WAY: u32 = 0xff;
const NOWHERE: Zoomed = Zoomed { zoom: 0, table: 0 };
