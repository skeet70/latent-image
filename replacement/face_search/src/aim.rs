//! What the next search looks for: which sizes, sides and angles, and where.

use crate::block::Window;
use crate::history::{Found, History};
use crate::hit::{Angle, Size};
use crate::settings::{Classifiers, Pace, Settings};
use crate::{Pair, ANGLES, GRID, SIZES, UNIT};

/// The sizes in the order the block tries them, a nibble each from the lowest; 15 is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Order(pub [u32; 2]);

impl Order {
    const ALL: [u32; 2] = [0x2345_6789, 0x0fff_ff01];
    const LARGE: [u32; 2] = [0x2345_6789, 0x0fff_ffff];
    const BY_CLASS: [[u32; 2]; 20] = [[0x23456789, 0xfffff01], [0x23456789, 0xfffffff], [0xf1234567, 0xfffffff], [0xff012345, 0xfffffff], [0x23456789, 0xfffffff], [0xf1234567, 0xfffffff], [0xff012345, 0xfffffff], [0x23456789, 0xfffffff], [0xf1234567, 0xfffffff], [0xff012345, 0xfffffff], [0xffffffff, 0xfffffff], [0x23456789, 0xfffffff], [0xf1234567, 0xfffffff], [0xff012345, 0xfffffff], [0xffffffff, 0xfffffff], [0xf3456789, 0xfffffff], [0xf2345678, 0xfffffff], [0xff123456, 0xfffffff], [0xfff01234, 0xfffffff], [0xffffffff, 0xfffffff]];
    const BY_CLASS_BELOW: [[u32; 2]; 20] = [[0x23456789, 0xfffff01], [0x23456789, 0xfffffff], [0x23456789, 0xffffff1], [0x1234567, 0xfffffff], [0x23456789, 0xfffffff], [0x23456789, 0xffffff1], [0x1234567, 0xfffffff], [0x23456789, 0xfffffff], [0x23456789, 0xffffff1], [0x1234567, 0xfffffff], [0xffffffff, 0xfffffff], [0x23456789, 0xfffffff], [0x23456789, 0xffffff1], [0x1234567, 0xfffffff], [0xffffffff, 0xfffffff], [0xf3456789, 0xfffffff], [0x23456789, 0xfffffff], [0x12345678, 0xfffffff], [0xf0123456, 0xfffffff], [0xffffffff, 0xfffffff]];

    fn first(classifiers: Classifiers) -> Self {
        Self::of(classifiers, 0, false)
    }

    fn of(classifiers: Classifiers, class: u8, below: bool) -> Self {
        let table = if below { &Self::BY_CLASS_BELOW } else { &Self::BY_CLASS };
        Self(match classifiers {
            Classifiers::First => table.get(usize::from(class & 0x1f)).copied().unwrap_or(if below { [u32::MAX, 0x0fff_ffff] } else { Self::ALL }),
            Classifiers::Second | Classifiers::Third => Self::LARGE,
        })
    }
}

/// A bit for each side.
pub type Sides = u8;
const FRONT: Sides = 1;
const ALL_SIDES: Sides = 7;

/// A bit for each twelfth of a turn.
pub type Angles = u32;
const UPRIGHT: Angles = 0x209;
const LEANING: Angles = 0xf1f;
const ALL_ANGLES: Angles = 0xfff;

/// The quarter an angle lies in.
fn quarter(angle: Angle) -> Angles {
    match angle.twelfths() {
        11 | 0 | 1 => 0x803,
        2..=4 => 0x1c,
        5..=7 => 0xe0,
        _ => 0x700,
    }
}

/// The angle and its two neighbours; stock's row has the quarter at 0.
fn around(angle: Angle) -> Angles {
    match angle.twelfths() {
        at @ 1..=10 => 7 << (at - 1),
        11 => 0xc01,
        _ => 0x803,
    }
}

/// What one picture's hits have in common.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Seen {
    pub sides: Sides,
    pub largest: u8,
    pub angles: u16,
    around: u16,
    /// The part of the grid with the hits, at least the middle window.
    spread: Spread,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Spread {
    first: Pair,
    last: Pair,
}

impl Spread {
    fn of(window: Window) -> Self {
        let last = |first: u16, extent: u16| first.wrapping_add(extent).wrapping_sub(1);
        Self { first: window.origin, last: Pair { x: last(window.origin.x, window.extent.x), y: last(window.origin.y, window.extent.y) } }
    }

    fn with(self, other: Self) -> Self {
        Self {
            first: Pair { x: self.first.x.min(other.first.x), y: self.first.y.min(other.first.y) },
            last: Pair { x: self.last.x.max(other.last.x), y: self.last.y.max(other.last.y) },
        }
    }

    fn touches(self, other: Self) -> bool {
        self.first.x == other.first.x || self.first.y == other.first.y || self.last.x == other.last.x || self.last.y == other.last.y
    }

    fn within(self, other: Self, steps: u8) -> bool {
        [(self.first.x, other.first.x), (self.first.y, other.first.y), (self.last.x, other.last.x), (self.last.y, other.last.y)]
            .into_iter()
            .all(|(one, two)| one.abs_diff(two) <= u16::from(steps))
    }

    /// The same part of a scaled picture. The scales have one width each; stock takes it for the height as well.
    fn window(self, width: u16) -> Window {
        let scaled = |value: u16| (u32::from(width) * u32::from(value) / u32::from(GRID.x)) as u16;
        let length = |first: u16, last: u16| last.wrapping_sub(first).wrapping_add(1);
        Window {
            origin: Pair { x: scaled(self.first.x), y: scaled(self.first.y) },
            extent: Pair { x: scaled(length(self.first.x, self.last.x)), y: scaled(length(self.first.y, self.last.y)) },
        }
    }
}

impl Seen {
    pub fn of(found: &[Found], settings: &Settings) -> Self {
        let mut seen = Self { spread: Spread::of(settings.aim.windows[0][1]), ..Self::default() };
        for Found { hit, .. } in found {
            seen.sides |= hit.side.bit();
            seen.largest = seen.largest.max(hit.size.step());
            seen.angles |= 1 << hit.angle.twelfths();
            let row = if settings.aim.narrow { around(hit.angle) } else { quarter(hit.angle) };
            seen.around |= row as u16;
            let margin = settings.aim.margin[usize::from(hit.size.step())] >> 1;
            let edge = hit.size.half() >> 6;
            let corner = Pair { x: hit.area.corner.x / UNIT, y: hit.area.corner.y / UNIT };
            let last = |corner: u16, most: u16| (edge + corner + margin).min(most);
            seen.spread = seen.spread.with(Spread {
                first: Pair { x: corner.x.saturating_sub(margin), y: corner.y.saturating_sub(margin) },
                last: Pair { x: last(corner.x, GRID.x - 1), y: last(corner.y, GRID.y - 1) },
            });
        }
        seen
    }
}

/// The time without a face, counted by a timer of the camera.
pub trait Quiet {
    /// Whether the timer runs.
    fn start(&mut self, setting: u8) -> bool;
    fn stop(&mut self);
}

/// How the camera is held: the angle an upright face has in the picture. `None` before the sensor is ready.
pub type Held = Option<Angle>;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Timer {
    #[default]
    Off,
    Running,
    Expired,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Stage {
    /// Nothing found: four steps of a wider and wider search.
    #[default]
    Upright,
    Leaning,
    AllSides,
    Everything,
    Following,
}

/// Which window each size gets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Windows {
    Fixed(usize),
    #[default]
    Moving,
}

impl Windows {
    fn of(pace: &Pace) -> Self {
        match pace.follow {
            0xff => Self::Fixed(2),
            0xfe => Self::Fixed(0),
            _ => Self::Moving,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    idle: u8,
    misses: u8,
    sweep: u8,
    widen: u8,
    restart: u8,
    every_side: u8,
    every_size: u8,
    every_angle: u8,
    side: u8,
    size: u8,
    angle: u8,
}

/// What the block is told besides the picture.
#[derive(Clone, Copy, Debug)]
pub struct Orders {
    pub order: Order,
    pub sides: Sides,
    /// Sizes from the smallest that are searched for the front alone.
    pub front_only: u8,
    pub angles: Angles,
    pub windows: [Window; SIZES],
    pub effort: u32,
    /// Look closely, not every twelfth of a turn.
    pub coarse: bool,
}

#[derive(Debug)]
pub struct Aim {
    pub orders: Orders,
    classifiers: Classifiers,
    available: Sides,
    stage: Stage,
    windows: Windows,
    pace: Pace,
    counts: Counts,
    timer: Timer,
    /// The pace for a face that leans out of the camera's quarter.
    turned: bool,
    /// The quarter looked at out of turn, by its first twelfth.
    sweeping: Option<u8>,
    size: u8,
    sides: Sides,
    angles: Angles,
    main: Angle,
    /// Of the last picture, which may lie before a reset.
    spread: Spread,
}

impl Aim {
    pub fn new(settings: &Settings) -> Self {
        let windows = Windows::of(&settings.aim.settled);
        Self {
            orders: Orders { order: Order(Order::ALL), sides: FRONT, front_only: 0, angles: UPRIGHT, windows: Default::default(), effort: 0, coarse: true },
            classifiers: Classifiers::First, available: ALL_SIDES, stage: Stage::Upright, windows, pace: settings.aim.settled, counts: Counts::default(),
            timer: Timer::Off, turned: false, sweeping: None, size: 0, sides: 0, angles: 0, main: Angle::default(), spread: Spread::default(),
        }
    }

    pub fn start(&mut self, classifiers: Classifiers, front_only: bool, held: Held, settings: &Settings) {
        self.classifiers = classifiers;
        self.available = if front_only { FRONT } else { ALL_SIDES };
        self.orders.effort = settings.aim.effort[classifiers as usize];
        self.orders.order = Order::first(classifiers);
        let fixed = match self.windows {
            Windows::Fixed(kind) => kind,
            Windows::Moving => 1,
        };
        self.orders.windows = settings.aim.windows.map(|size| size[fixed]);
        match held {
            Some(angle) => {
                self.stage = Stage::Following;
                self.main = angle;
                (self.sides, self.size, self.angles) = (0, 0, 0);
                (self.orders.sides, self.orders.angles, self.orders.coarse) = (ALL_SIDES, quarter(angle), false);
            }
            None => {
                self.stage = Stage::Upright;
                (self.orders.sides, self.orders.angles, self.orders.coarse) = (FRONT, UPRIGHT, true);
            }
        }
        self.counts = Counts::default();
        self.settle(settings);
        self.finish();
    }

    /// Cancels the time without a face.
    pub fn stop(&mut self, quiet: &mut impl Quiet) {
        if self.timer == Timer::Running {
            quiet.stop();
            self.timer = Timer::Off;
        }
    }

    pub fn expired(&mut self) {
        self.timer = Timer::Expired;
    }

    fn settle(&mut self, settings: &Settings) {
        self.pace_of(settings.aim.settled, 2, settings);
    }

    fn pace_of(&mut self, pace: Pace, fixed: usize, settings: &Settings) {
        self.pace = pace;
        let Counts { idle, misses, sweep, widen, restart, .. } = self.counts;
        self.counts = Counts { idle, misses, sweep, widen, restart, ..Counts::default() };
        self.windows = match Windows::of(&pace) {
            Windows::Fixed(2) => Windows::Fixed(fixed),
            other => other,
        };
        if let Windows::Fixed(kind) = self.windows {
            self.fixed(kind, settings);
        }
    }

    fn fixed(&mut self, kind: usize, settings: &Settings) {
        self.orders.windows = settings.aim.windows.map(|size| size[kind]);
    }

    fn row(settings: &Settings, angle: Angle) -> Angles {
        if settings.aim.narrow { around(angle) } else { quarter(angle) }
    }

    fn class(&self, settings: &Settings, sides: Sides, size: u8) -> u8 {
        settings.aim.classes[self.classifiers as usize][usize::from(sides)][usize::from(size)][usize::from(self.size)]
    }

    /// Takes the order for a class; class 0 keeps the one there is.
    fn take(&mut self, class: u8, below: bool) {
        if class != 0 {
            self.orders.order = Order::of(self.classifiers, class, below);
        }
    }

    /// After a picture. `main` is the angle of the face shown first.
    pub fn next(&mut self, history: &History, main: Angle, held: Held, quiet: &mut impl Quiet, settings: &Settings) {
        let now = history.picture(0);
        let gave_up = match self.stage {
            Stage::Following => {
                let gave_up = if now.found().is_empty() { self.missed(quiet, settings) } else { self.hit(history, main, quiet, settings); false };
                self.sweep(now.seen, settings);
                self.lean(now.seen, settings);
                if !now.found().is_empty() && self.windows == Windows::Moving {
                    self.move_windows(now.seen.spread, settings);
                }
                gave_up
            }
            _ if !now.found().is_empty() => {
                self.counts.idle = 0;
                self.follow(main, now.seen.largest, settings);
                false
            }
            stage => {
                self.widen(stage, settings);
                false
            }
        };
        if gave_up {
            self.orders.order = Order::first(self.classifiers);
            match held {
                Some(angle) => self.follow(angle, Size::LARGEST.step(), settings),
                None => {
                    self.stage = Stage::Upright;
                    (self.orders.sides, self.orders.angles, self.orders.coarse) = (FRONT, UPRIGHT, true);
                    self.fixed(1, settings);
                }
            }
        }
        self.spread = now.seen.spread;
        self.finish();
    }

    fn finish(&mut self) {
        self.orders.sides &= self.available;
        self.orders.front_only = if self.turned { self.pace.front_only } else { 0 };
    }

    fn follow(&mut self, angle: Angle, size: u8, settings: &Settings) {
        self.stage = Stage::Following;
        self.main = angle;
        self.angles = Self::row(settings, angle);
        (self.sides, self.size) = (ALL_SIDES, size);
        (self.orders.sides, self.orders.angles, self.orders.coarse) = (ALL_SIDES, self.angles, false);
        self.timer = Timer::Off;
        self.turned = false;
        self.sweeping = None;
        self.settle(settings);
        let idle = self.counts.idle;
        self.counts = Counts { idle, ..Counts::default() };
    }

    fn widen(&mut self, stage: Stage, settings: &Settings) {
        self.counts.idle = self.counts.idle.wrapping_add(1);
        let [upright, leaning, all_sides, everything] = settings.aim.idle;
        let (limit, next, sides, angles) = match stage {
            Stage::Upright => (upright, Stage::Leaning, FRONT, LEANING),
            Stage::Leaning => (leaning, Stage::AllSides, ALL_SIDES, UPRIGHT),
            Stage::AllSides => (all_sides, Stage::Everything, ALL_SIDES, LEANING),
            Stage::Everything | Stage::Following => {
                match (everything, self.counts.idle) {
                    (0, 1) => return self.fixed(0, settings),
                    (0, 2) => return self.orders.angles = ALL_ANGLES,
                    _ => (0, Stage::Upright, FRONT, UPRIGHT),
                }
            }
        };
        if self.counts.idle >= limit {
            self.counts.idle = 0;
            self.stage = next;
            (self.orders.sides, self.orders.angles) = (sides, angles);
        }
    }

    /// Whether no face has been there for the whole time.
    fn missed(&mut self, quiet: &mut impl Quiet, settings: &Settings) -> bool {
        let mut gave_up = false;
        if settings.aim.quiet != 0xff {
            match self.timer {
                Timer::Off => self.timer = if quiet.start(settings.aim.quiet) { Timer::Running } else { Timer::Expired },
                Timer::Expired => {
                    self.timer = Timer::Off;
                    gave_up = true;
                }
                Timer::Running => {}
            }
        }
        self.counts.misses = self.counts.misses.wrapping_add(1);
        if self.counts.misses >= settings.aim.misses {
            let counts = &mut self.counts;
            (counts.misses, counts.every_side, counts.every_size, counts.every_angle) = (0, 0, 0, 0);
            (self.sides, self.orders.sides) = (ALL_SIDES, ALL_SIDES);
            self.orders.angles |= Self::row(settings, self.main);
        }
        gave_up
    }

    fn hit(&mut self, history: &History, main: Angle, quiet: &mut impl Quiet, settings: &Settings) {
        self.stop(quiet);
        let (now, before) = (history.picture(0).seen, history.picture(1).seen);
        let mut size = now.largest;
        let pace = self.pace;
        if turn(&mut self.counts.every_size, pace.every_size) {
            let below = pace.below == 0xff;
            if !below && pace.below < size {
                size -= pace.below;
            }
            self.take(self.class(settings, now.sides, size), below);
        } else if repeated(&mut self.counts.size, before.largest == size, pace.size) && size != self.size {
            self.take(self.class(settings, now.sides, size), false);
            self.size = size;
        }
        if turn(&mut self.counts.every_side, pace.every_side) {
            self.orders.sides = ALL_SIDES;
        } else if repeated(&mut self.counts.side, before.sides == now.sides, pace.side) && now.sides != self.sides {
            self.orders.sides = now.sides;
            self.take(self.class(settings, now.sides, size), false);
            self.sides = now.sides;
        }
        if turn(&mut self.counts.every_angle, pace.every_angle) {
            self.main = main;
            self.orders.angles |= Self::row(settings, main);
        } else if repeated(&mut self.counts.angle, before.angles == now.angles, pace.angle) && Angles::from(now.angles) != self.angles {
            self.angles = now.angles.into();
            self.orders.angles = self.angles;
        }
        self.counts.misses = 0;
    }

    /// From time to time one quarter after the other joins the search, and leaves it if nothing is found there.
    fn sweep(&mut self, seen: Seen, settings: &Settings) {
        let quarter_at = |first: u8| Angle::new(first).map_or(FRONT.into(), quarter);
        let next = match self.sweeping {
            None => {
                self.counts.sweep = self.counts.sweep.wrapping_add(1);
                if self.counts.sweep < settings.aim.sweep {
                    return;
                }
                self.counts.sweep = 0;
                0
            }
            Some(first) => {
                if Angles::from(seen.around) & quarter_at(first) == 0 {
                    self.orders.angles &= !quarter_at(first);
                }
                first + 3
            }
        };
        self.sweeping = (usize::from(next) <= ANGLES).then_some(next);
        if self.sweeping.is_some() {
            self.orders.angles = (self.orders.angles | quarter_at(next)) & settings.aim.angles;
        }
    }

    fn lean(&mut self, seen: Seen, settings: &Settings) {
        let leans = Angles::from(seen.around) & !Self::row(settings, self.main) != 0;
        if leans != self.turned {
            self.turned = leans;
            if leans {
                self.pace_of(settings.aim.turned, 4, settings);
            } else {
                self.settle(settings);
            }
        }
    }

    fn move_windows(&mut self, seen: Spread, settings: &Settings) {
        let before = self.spread;
        self.around(seen.with(before), settings);
        if !seen.within(before, settings.aim.still) {
            return;
        }
        let middle = Spread::of(settings.aim.windows[0][1]);
        // Stock starts this count anew before it can reach a setting above 1.
        if seen.touches(middle) && settings.aim.middle <= 1 {
            self.around(seen, settings);
        }
        if turn(&mut self.counts.widen, settings.aim.widen) && seen == middle {
            self.fixed(2, settings);
        }
        if turn(&mut self.counts.restart, settings.aim.restart) {
            self.fixed(0, settings);
        }
    }

    fn around(&mut self, spread: Spread, settings: &Settings) {
        for (size, window) in self.orders.windows.iter_mut().enumerate() {
            *window = if size > usize::from(self.pace.follow) { settings.aim.windows[size][1] } else { spread.window(Window::SCALES[size].x) };
        }
    }
}

/// Counts a picture. True at every `every`th.
fn turn(count: &mut u8, every: u8) -> bool {
    *count = count.wrapping_add(1);
    let due = *count >= every;
    if due {
        *count = 0;
    }
    due
}

/// Counts a repetition. True when there were enough in a row.
fn repeated(count: &mut u8, same: bool, enough: u8) -> bool {
    if !same {
        *count = 0;
        return false;
    }
    turn(count, enough)
}
