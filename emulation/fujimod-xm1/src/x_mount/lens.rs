use super::wire::{CommandId, PAGE_TAKEN, Page, PageHeader, RESET, RESET_ANSWER, Sequence, Word};
use super::profile::{LensData, MOST_STOPS};
use super::{Fault, Model, TICKS_PER_SECOND};
use crate::machine::TICKS_PER_MS;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// From the second supply on. Declared.
const PULLS_AFTER: u64 = 30 * TICKS_PER_MS;
const LETS_GO_AFTER: u64 = 20 * TICKS_PER_MS;
/// The shortest recorded focus drive, 4.9 ms.
const FOCUS_LEAST: u64 = 58_800;
/// Between the recorded starts of 3.6 and 3.9 ms.
const START: u64 = 44_400;
/// Declared: from the order to stop to the end of the drive, in which the lens no longer moves.
const FOCUS_STOPS: u64 = TICKS_PER_MS;
/// Declared: how long an edge before the order keeps the line down.
const EARLY_PULL: u64 = TICKS_PER_MS / 10;
/// Declared.
const APERTURE: u64 = 20 * TICKS_PER_MS;
/// Declared: a fixed aperture reports the end of an order at which nothing moves.
const FIXED_APERTURE: u64 = 5 * TICKS_PER_MS;
const FULL_SPEED: u16 = 0x7fff;
const MOVES: u16 = 1 << 14;
/// Stock asks for the focal length when this bit of the status changes. That a lens clears it at the answer is declared.
const ZOOMED: u16 = 1 << 5;
const NOTED: usize = 20_000;

/// A focus place in the lens's own steps.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub(crate) struct Place(pub(crate) i16);

/// A stop by its number in the profile, the widest first.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct Stop(u8);

/// A focal length by its number in the profile, the shortest first.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Zoom(pub(crate) u8);

/// The group whose movement the attention line shows.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Group { Start, Focus, Aperture }

impl Group {
    fn chosen(value: u16) -> Option<Self> {
        match value {
            0x8001 => Some(Self::Start),
            0x8002 => Some(Self::Focus),
            0x8004 => Some(Self::Aperture),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Milliseconds(u32);

/// What becomes of one movement.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Course {
    EndsAfter(Milliseconds),
    NeverEnds,
    /// Halfway the lens falls silent with the attention line down, until its supply goes off.
    Hangs,
    /// Halfway the lens falls silent for good and lets the line go.
    GoesDead,
    /// Halfway it is taken off.
    ComesOff,
    /// The line falls and rises once more between the choice of the movement and its order.
    EdgeBeforeOrder,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Wrong {
    Sum,
    Command,
    Sequence,
    /// At the next question while nothing moves, as `PlaceOutside`.
    PlaceMissing,
    PlaceOutside,
}
const NO_PLACE: u16 = 0x8000;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Happened { Movement(Group, Course), Wrong(Wrong) }

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
enum Supply {
    Off,
    On { since: u64 },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Movement {
    group: Group,
    from: Place,
    to: Place,
    begin: u64,
    /// None while a declared fault keeps it from ending.
    due: Option<u64>,
    shown: bool,
}

impl Movement {
    fn place(&self, now: u64) -> Place {
        let Some(due) = self.due else { return self.from };
        let (gone, whole) = (now.min(due) - self.begin, due - self.begin);
        let distance = i64::from(self.to.0) - i64::from(self.from.0);
        Place((i64::from(self.from.0) + distance * gone as i64 / whole.max(1) as i64) as i16)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
struct Round {
    command: Word,
    taken: bool,
    reply: Option<Word>,
    sequence: Sequence,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Command { tick: u64, id: CommandId, value: u16, answer: u16 }

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Record {
    commands: Vec<Command>,
    commands_not_noted: u64,
    movements: Vec<Movement>,
    pages: Vec<(u64, Page, PageHeader, PageHeader)>,
    resets: u64,
    busy_answers: u64,
    damaged_words: u64,
    ignored_orders: Vec<(u64, CommandId, u16)>,
    declared_faults: Vec<(u64, Happened)>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Lens {
    fault: Option<Fault>,
    courses: Vec<(Group, Course)>,
    halfway: Option<(u64, Course)>,
    early_pull: Option<u64>,
    wrong: Option<Wrong>,
    supply: Supply,
    place: Place,
    stop: Stop,
    zoom: Zoom,
    zoomed: bool,
    speed: u16,
    shows: Option<Group>,
    moving: Vec<Movement>,
    replies: VecDeque<Word>,
    acknowledged: Sequence,
    round: Round,
    page: Page,
    header_before: PageHeader,
    record: Record,
}

impl Lens {
    pub(crate) fn new(fault: Option<Fault>) -> Self {
        Self { fault, courses: Vec::new(), halfway: None, early_pull: None, wrong: None, supply: Supply::Off, place: Place(0), stop: Stop::default(), zoom: Zoom::default(), zoomed: false, speed: FULL_SPEED, shows: None, moving: Vec::new(), replies: VecDeque::new(),
            acknowledged: Sequence::default(), round: Round::default(), page: Page::Description, header_before: PageHeader::FIRST, record: Record::default() }
    }

    pub(crate) fn record(&self) -> &Record { &self.record }
    pub(crate) fn place(&self, now: u64) -> Place {
        self.moving.iter().find(|movement| movement.group != Group::Aperture).map_or(self.place, |movement| movement.place(now))
    }

    pub(crate) fn aperture_stop(&self) -> usize { self.stop.0.into() }

    pub(crate) fn drives(&self) -> bool { self.moving.iter().any(|movement| movement.group != Group::Aperture && movement.due.is_some()) }

    pub(crate) fn fail(&mut self, now: u64, fault: Fault) {
        self.fault = Some(fault);
        if fault == Fault::StaysBusy { return; }
        self.place = self.place(now);
        for movement in &mut self.moving { *movement = Movement { from: self.place, due: None, ..movement.clone() }; }
    }

    fn silent(&self) -> bool { matches!(self.fault, Some(Fault::NeverAnswers | Fault::Hangs)) }

    /// For the next movement of `group`.
    pub(crate) fn set_course(&mut self, group: Group, course: Course) { self.courses.push((group, course)); }
    pub(crate) fn answer_wrongly(&mut self, wrong: Wrong) { self.wrong = Some(wrong); }

    fn course(&mut self, now: u64, group: Group, chosen: impl Fn(Course) -> bool) -> Option<Course> {
        let index = self.courses.iter().position(|(of, course)| *of == group && chosen(*course))?;
        let (_, course) = self.courses.remove(index);
        self.record.declared_faults.push((now, Happened::Movement(group, course)));
        Some(course)
    }

    fn wrongly(&mut self, now: u64, wrong: Wrong) -> bool {
        if self.wrong != Some(wrong) { return false; }
        self.wrong = None;
        self.record.declared_faults.push((now, Happened::Wrong(wrong)));
        true
    }

    pub(crate) fn take_halfway(&mut self, now: u64) -> Option<Course> { self.halfway.take_if(|(at, _)| *at <= now).map(|(_, course)| course) }

    pub(crate) fn turn_zoom(&mut self, to: Zoom) {
        self.zoomed |= self.zoom != to;
        self.zoom = to;
    }

    pub(crate) fn supplied(&self) -> bool { matches!(self.supply, Supply::On { .. }) }

    /// Without its supply a lens keeps only where its parts stand.
    pub(crate) fn supply(&mut self, now: u64, on: bool) {
        if on == self.supplied() { return; }
        let place = self.place(now);
        let fresh = Self::new(self.fault.filter(|fault| *fault != Fault::Hangs));
        *self = Self { place, courses: std::mem::take(&mut self.courses), wrong: self.wrong, stop: self.stop, zoom: self.zoom, record: std::mem::take(&mut self.record), supply: if on { Supply::On { since: now } } else { Supply::Off }, ..fresh };
    }

    pub(crate) fn advance(&mut self, now: u64) {
        let (over, moving) = std::mem::take(&mut self.moving).into_iter().partition::<Vec<_>, _>(|movement| movement.due.is_some_and(|due| due <= now));
        self.moving = moving;
        for movement in over {
            if movement.group != Group::Aperture { self.place = movement.to; }
            self.record.movements.push(movement);
        }
    }

    pub(crate) fn next_change(&self, now: u64) -> Option<u64> {
        let line = match self.supply {
            Supply::On { since } if !self.silent() => [since + PULLS_AFTER, since + PULLS_AFTER + LETS_GO_AFTER].into_iter().find(|tick| *tick > now),
            _ => None,
        };
        let early = self.early_pull.filter(|until| *until > now);
        self.moving.iter().filter_map(|movement| movement.due).chain(line).chain(early).chain(self.halfway.map(|(at, _)| at)).min()
    }

    pub(crate) fn pulls_attention(&self, now: u64) -> bool {
        let Supply::On { since } = self.supply else { return false };
        if self.fault == Some(Fault::NeverAnswers) { return false; }
        let started = since + PULLS_AFTER;
        (started..started + LETS_GO_AFTER).contains(&now) || self.early_pull.is_some_and(|until| now < until) || self.moving.iter().any(|movement| movement.shown)
    }

    /// `None` where nothing drives the camera's input.
    pub(crate) fn exchange(&mut self, now: u64, sent: &[u8], model: &Model) -> Option<Vec<u8>> {
        if !self.supplied() || self.silent() { return None; }
        Some(match <[u8; 4]>::try_from(sent) {
            Ok(word) => self.word(now, Word::from_wire(word), model).to_wire().to_vec(),
            Err(_) => self.page(now, sent, &model.data),
        })
    }

    fn word(&mut self, now: u64, sent: Word, model: &Model) -> Word {
        if sent == RESET {
            self.record.resets += 1;
            self.replies.clear();
            self.round = Round::default();
            return RESET_ANSWER;
        }
        if !sent.sound() {
            self.record.damaged_words += 1;
            return Word::default();
        }
        if !sent.acknowledges() {
            let reply = self.replies.front().copied();
            self.round = Round { command: sent, taken: false, reply, sequence: if reply.is_some() { self.acknowledged } else { Sequence::default() } };
            return match reply {
                Some(reply) if self.wrongly(now, Wrong::Sum) => reply.with_wrong_sum(),
                Some(reply) if self.wrongly(now, Wrong::Command) => reply.of_another_command(),
                reply => reply.unwrap_or_default(),
            };
        }
        let busy = self.fault == Some(Fault::StaysBusy);
        let sequence = if self.round.reply.is_some() && self.wrongly(now, Wrong::Sequence) { self.round.sequence.wrong() } else { self.round.sequence };
        let answer = Word::acknowledgement(sequence, self.round.command.id(), busy);
        if self.round.reply.is_some_and(|reply| sent.accepts(reply)) {
            self.round.reply = None;
            self.replies.pop_front();
            self.acknowledged = self.acknowledged.next();
        }
        if busy {
            self.record.busy_answers += 1;
        } else if self.round.command != Word::default() && !std::mem::replace(&mut self.round.taken, true) {
            let reply = self.take(now, self.round.command, model);
            self.replies.push_back(reply);
        }
        answer
    }

    fn take(&mut self, now: u64, command: Word, model: &Model) -> Word {
        let (id, value) = (command.id(), command.value());
        match id {
            CommandId::DESCRIPTION => self.page = Page::Description,
            CommandId::CAMERA_PAGE => self.page = Page::Camera,
            CommandId::SECOND_PAGE => self.page = Page::Second,
            CommandId::PROFILE => self.page = Page::Profile,
            CommandId::SHOW => {
                self.shows = Group::chosen(value);
                let early = self.shows.and_then(|group| self.course(now, group, |course| course == Course::EdgeBeforeOrder));
                if early.is_some() { self.early_pull = Some(now + EARLY_PULL); }
            }
            CommandId::START => self.begin(now, Group::Start, Place(0), START),
            CommandId::SPEED => self.change_speed(now, value, model),
            CommandId::TARGET => {
                let to = Place(value as i16).clamp(model.travel[0], model.travel[1]);
                let time = FOCUS_LEAST + model.time(self.place(now), to, self.speed);
                self.begin(now, Group::Focus, to, time);
            }
            CommandId::STOP => {
                let time = if model.sets_aperture {
                    let ordered = (value >> 6 & 0x3f) as u8;
                    self.stop = Stop(ordered.checked_sub(MOST_STOPS).unwrap_or(ordered));
                    APERTURE
                } else {
                    FIXED_APERTURE
                };
                self.begin(now, Group::Aperture, self.place(now), time);
            }
            CommandId::FOCUS_STOP => self.stop_focus(now),
            CommandId::UNKNOWN_ORDER => self.record.ignored_orders.push((now, id, value)),
            _ => {}
        }
        let answer = match id {
            CommandId::PLACE if self.moving.is_empty() && self.wrongly(now, Wrong::PlaceMissing) => NO_PLACE,
            CommandId::PLACE if self.moving.is_empty() && self.wrongly(now, Wrong::PlaceOutside) => model.travel[1].0.saturating_add(1000) as u16,
            _ => self.value(now, id, model),
        };
        if id == CommandId::FOCAL_LENGTH { self.zoomed = false; }
        if self.record.commands.len() < NOTED { self.record.commands.push(Command { tick: now, id, value, answer }); } else { self.record.commands_not_noted += 1; }
        Word::reply(id, answer)
    }

    fn value(&self, now: u64, id: CommandId, model: &Model) -> u16 {
        let given = model.values.get(&id).copied().unwrap_or(0);
        match id {
            CommandId::STATUS => given | if self.moving.is_empty() { 0 } else { MOVES } | if self.zoomed { ZOOMED } else { 0 },
            // The lower byte is the way to the next focal length.
            CommandId::FOCAL_LENGTH if model.zooms > 1 => u16::from(self.zoom.0) << 8,
            CommandId::PLACE => self.place(now).0 as u16,
            CommandId::APERTURE if model.sets_aperture => u16::from(self.stop.0) << 8,
            CommandId::PROFILE => model.data.profile_pages(),
            _ => given,
        }
    }

    fn begin(&mut self, now: u64, group: Group, to: Place, time: u64) {
        let from = self.place(now);
        if group != Group::Aperture { self.place = from; }
        self.moving.retain(|movement| (movement.group == Group::Aperture) != (group == Group::Aperture));
        let course = self.course(now, group, |course| course != Course::EdgeBeforeOrder);
        let time = if let Some(Course::EndsAfter(Milliseconds(time))) = course { u64::from(time) * TICKS_PER_MS } else { time };
        self.halfway = course.filter(|course| matches!(course, Course::Hangs | Course::GoesDead | Course::ComesOff)).map(|course| (now + time / 2, course));
        let due = (self.fault != Some(Fault::MovementNeverEnds) && course != Some(Course::NeverEnds)).then_some(now + time);
        self.moving.push(Movement { group, from, to, begin: now, due, shown: self.shows == Some(group) });
    }

    fn change_speed(&mut self, now: u64, speed: u16, model: &Model) {
        self.speed = speed;
        let Some(movement) = self.moving.iter_mut().find(|movement| movement.group == Group::Focus && movement.due.is_some()) else { return };
        let place = movement.place(now);
        self.record.movements.push(Movement { to: place, due: Some(now), ..movement.clone() });
        *movement = Movement { from: place, begin: now, due: Some(now + 1 + model.time(place, movement.to, speed)), ..movement.clone() };
    }

    fn stop_focus(&mut self, now: u64) {
        let Some(movement) = self.moving.iter_mut().find(|movement| movement.group == Group::Focus && movement.due.is_some()) else { return };
        let place = movement.place(now);
        self.record.movements.push(Movement { to: place, due: Some(now), ..movement.clone() });
        *movement = Movement { from: place, to: place, begin: now, due: Some(now + FOCUS_STOPS), ..movement.clone() };
    }

    fn page(&mut self, now: u64, sent: &[u8], data: &LensData) -> Vec<u8> {
        let mut page = vec![0; sent.len()];
        let ([high, low, ..], [first, second, answer @ .., check]) = (sent, &mut page[..]) else { return page };
        let asked = PageHeader::from_wire([*high, *low]);
        let header = match self.page {
            Page::Camera => PageHeader::END,
            _ => std::mem::replace(&mut self.header_before, if asked == PageHeader::END { PageHeader::FIRST } else { asked }),
        };
        [*first, *second] = header.to_wire();
        if self.page == Page::Camera {
            *check = PAGE_TAKEN;
        } else {
            for (byte, own) in answer.iter_mut().zip(data.page(self.page, header)) { *byte = *own; }
            *check = answer.iter().chain([&*first, &*second]).fold(0, |sum: u8, byte| sum.wrapping_add(*byte));
        }
        self.record.pages.push((now, self.page, asked, header));
        page
    }
}

impl Model {
    fn time(&self, from: Place, to: Place, speed: u16) -> u64 {
        let speed = if speed == 0 { self.top_speed.get() } else { speed.min(self.top_speed.get()) };
        u64::from(from.0.abs_diff(to.0)) * TICKS_PER_SECOND / u64::from(speed)
    }
}
