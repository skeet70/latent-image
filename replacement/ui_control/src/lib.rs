//! Which screen is up and what a key, a dial or the shutter button does there.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod hold;
mod moves;
mod playback;
mod shutter;

pub use hold::HOLD_TICKS;
pub use playback::{PlaybackControls, PlayerCommand, Toward};
pub use shutter::{ShutterCommands, ShutterPath, ShutterRelay};

use hold::{has_hold, Holding, MENU_HOLD_TICKS};
use input::{Dial, Direction, InputEvent, InputKind, Key, KeyChange, KeySet, ModePosition, Snapshot, Tick};
use settings_table::{PropertyId, StoredCode};
use ui_screens::{Bank, BankAction, BankSlot, ClockField, DateTime, Group, Line, LiveMarks, MenuFocus, Row, Store, ControlFocus, Editor, Effect, ExcludedPosition, Exposure, FocusArea, FocusMode, OpenTile, Settings, Shooting, Tile, WhiteBalance, ColorShift, Shifted, FocalLength, LensLength, EntryName, NamePlace};

/// How long after start an unknown dial position is waited for before the notice.
pub const DIAL_TICKS: u32 = 100;

/// The coarse step of a focal length, in millimeters.
const TENS: i16 = 10;

/// What the interface asks the rest of the camera for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// The effect comes before the value.
    Apply(Editor, Effect),
    ShiftProgram(i8),
    SetFocusArea(FocusArea),
    ToggleSunlight,
    /// Takes the custom white balance and opens its measurement.
    MeasureWhiteBalance,
    /// Stock's magnifier for manual focus, on and off.
    Magnify,
    /// A row of the menu and its new code.
    Set(Row, StoredCode),
    SetClock(DateTime),
    SetShift(Shifted, ColorShift),
    /// For the lens on the adapter.
    SetFocalLength(FocalLength),
    /// Another action than a save.
    ChangeBank(BankSlot, BankAction),
    SaveEntry(BankSlot, EntryName),
    /// Lets the settings store use this card.
    KeepSettings,
    OpenPlayback,
    /// Stock's menu, for what the owned screens do not have yet.
    OpenMenu,
}

/// The camera as the interface finds it when an event arrives.
pub struct Camera<'a> {
    pub settings: &'a Settings,
    pub focus_area: FocusArea,
    /// Stock's magnifier for manual focus is on.
    pub magnified: bool,
    /// `None` if the clock was never set.
    pub clock: Option<DateTime>,
    /// `None` where nothing keeps it.
    pub bank: Option<Bank>,
    pub store: Store,
    pub stored: &'a dyn Fn(PropertyId) -> StoredCode,
}

/// What the display shows. The caller fills in the values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    /// The dial's position is not known yet, and the display is not taken.
    Waiting,
    DialUnknown,
    NotInThisVersion(ExcludedPosition),
    LiveView,
    Control(ControlFocus),
    Menu(MenuFocus),
    FocusArea(FocusArea),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    LiveView,
    Control(ControlFocus),
    Menu(MenuFocus),
    FocusArea(FocusArea),
}

pub struct Controller {
    started: Tick,
    mode: Option<ModePosition>,
    place: Place,
    left_on: OpenTile,
    group_left_on: Group,
    marks: LiveMarks,
    holding: Holding,
    menu_down: Option<Tick>,
    /// Down since before the interface could see them; they do nothing until released.
    stale: KeySet,
}

const fn excluded(mode: ModePosition) -> Option<ExcludedPosition> {
    match mode {
        ModePosition::Portrait => Some(ExcludedPosition::Portrait),
        ModePosition::Landscape => Some(ExcludedPosition::Landscape),
        ModePosition::Sport => Some(ExcludedPosition::Sport),
        ModePosition::Scene => Some(ExcludedPosition::Scene),
        ModePosition::Advanced => Some(ExcludedPosition::Advanced),
        ModePosition::Program | ModePosition::Aperture | ModePosition::Shutter | ModePosition::Manual | ModePosition::Custom
        | ModePosition::Auto | ModePosition::SrAuto => None,
    }
}

/// A turn to the right is the next or the higher value.
fn signed(direction: Direction, steps: u8) -> i8 {
    let steps = i8::try_from(steps).unwrap_or(i8::MAX);
    match direction {
        Direction::Right => steps,
        Direction::Left => -steps,
    }
}

fn apply(settings: &Settings, value: Editor) -> Option<Command> {
    settings.effect_of(value).ok().map(|effect| Command::Apply(value, effect))
}

/// The value of `tile` moved by `steps`, where that changes it.
fn turned(settings: &Settings, tile: Tile, steps: i8) -> Option<Command> {
    let value = Editor::open(settings, tile)?;
    let next = value.moved(settings, steps);
    if next == value { None } else { apply(settings, next) }
}

impl Controller {
    /// Takes the display over, at start or after stock's playback.
    pub fn new(now: Tick, snapshot: Snapshot) -> Self {
        Self::with_marks(now, snapshot, LiveMarks::Values)
    }
    pub fn with_marks(now: Tick, snapshot: Snapshot, marks: LiveMarks) -> Self {
        Self {
            started: now,
            mode: snapshot.mode,
            place: Place::LiveView,
            left_on: OpenTile::FIRST,
            group_left_on: Group::Exposure,
            marks,
            holding: Holding::Nothing,
            menu_down: None,
            stale: snapshot.keys,
        }
    }

    /// Whether the dial's position takes pictures in this version.
    pub fn shoots(&self) -> bool {
        self.mode.is_some_and(|mode| excluded(mode).is_none())
    }

    pub fn marks(&self) -> LiveMarks {
        self.marks
    }
    pub fn view(&self, now: Tick) -> View {
        match self.mode {
            None if now.since(self.started) < DIAL_TICKS => View::Waiting,
            None => View::DialUnknown,
            Some(mode) => match (excluded(mode), self.place) {
                (Some(position), _) => View::NotInThisVersion(position),
                (None, Place::LiveView) => View::LiveView,
                (None, Place::Control(focus)) => View::Control(focus),
                (None, Place::Menu(focus)) => View::Menu(focus),
                (None, Place::FocusArea(area)) => View::FocusArea(area),
            },
        }
    }

    /// Ticks until `poll` is due, if nothing arrives before.
    pub fn next_poll(&self, now: Tick) -> Option<u32> {
        let dial = match self.mode { None => DIAL_TICKS.checked_sub(now.since(self.started)), Some(_) => None };
        match (dial, self.holding.ticks_left(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
    pub fn poll(&mut self, now: Tick) -> Option<Command> {
        match self.holding.expired(now) {
            Some(Key::Q) => Some(Command::ToggleSunlight),
            _ => None,
        }
    }

    /// `snapshot` is read after lost events only.
    pub fn handle(&mut self, event: InputEvent, camera: Option<&Camera>, snapshot: impl FnOnce() -> Snapshot) -> Option<Command> {
        let shoots = self.shoots();
        match event.kind {
            InputKind::Shutter(shutter) => {
                if shutter == input::Shutter::HalfPressed {
                    self.leave();
                }
                None
            }
            InputKind::Lost => {
                let snapshot = snapshot();
                self.stale = snapshot.keys;
                self.holding = Holding::Nothing;
                self.menu_down = None;
                self.mode = snapshot.mode.or(self.mode);
                self.leave();
                None
            }
            InputKind::Mode(mode) => {
                self.mode = Some(mode);
                self.place = match self.place {
                    Place::Control(focus) => Place::Control(ControlFocus::Tile(self.reachable(focus.tile(), mode))),
                    Place::LiveView | Place::FocusArea(_) | Place::Menu(_) => Place::LiveView,
                };
                None
            }
            InputKind::Flash(_) => None,
            InputKind::Turn { dial, direction, steps } if shoots => self.turn(dial, signed(direction, steps.get()), camera?),
            InputKind::Turn { .. } => None,
            InputKind::Key(Key::MenuOk, change) => self.menu_edge(change, event.at, camera),
            InputKind::Key(key, change) => {
                let change = self.acts(key, change, event.at)?;
                match (shoots, self.place) {
                    (true, Place::Menu(focus)) if key != Key::Play => self.menu_key(focus, key, camera?),
                    (true, _) => self.key(key, change, camera?),
                    (false, _) if key == Key::Play && change == KeyChange::Pressed => Some(Command::OpenPlayback),
                    _ => None,
                }
            }
        }
    }

    fn menu_edge(&mut self, change: KeyChange, at: Tick, camera: Option<&Camera>) -> Option<Command> {
        if self.stale.contains(Key::MenuOk) {
            if change == KeyChange::Released {
                self.stale = self.stale.without(Key::MenuOk);
            }
            return None;
        }
        let down = match change {
            KeyChange::Pressed => {
                self.menu_down.get_or_insert(at);
                return None;
            }
            KeyChange::Repeated => return None,
            KeyChange::Released => self.menu_down.take()?,
        };
        if !self.shoots() {
            return None;
        }
        // The interface may run after both edges have arrived.
        let held = at.since(down);
        if held >= 1 << 31 {
            return None;
        }
        if held >= MENU_HOLD_TICKS {
            self.leave();
            return Some(Command::OpenMenu);
        }
        match self.place {
            Place::LiveView if camera.is_some_and(|camera| camera.magnified) => Some(Command::Magnify),
            Place::LiveView => {
                self.place = Place::Menu(MenuFocus::Group(self.group_left_on));
                None
            }
            Place::Menu(focus) => self.menu_key(focus, Key::MenuOk, camera?),
            _ => self.key(Key::MenuOk, KeyChange::Pressed, camera?),
        }
    }

    fn leave(&mut self) {
        self.remember();
        self.place = Place::LiveView;
    }
    fn remember(&mut self) {
        if let Place::Control(focus) = self.place {
            self.left_on = OpenTile::new(focus.tile()).unwrap_or(self.left_on);
        }
    }
    fn reachable(&self, tile: Tile, mode: ModePosition) -> Tile {
        match (tile, mode) {
            (Tile::Bank, ModePosition::Custom) => Tile::Bank,
            (Tile::Bank, _) => self.left_on.tile(),
            _ => tile,
        }
    }

    /// The change a key acts on, with holds and stale keys taken out.
    fn acts(&mut self, key: Key, change: KeyChange, at: Tick) -> Option<KeyChange> {
        if self.stale.contains(key) {
            if change == KeyChange::Released {
                self.stale = self.stale.without(key);
            }
            return None;
        }
        match (change, has_hold(key)) {
            (KeyChange::Pressed, true) => {
                self.holding.press(key, at);
                None
            }
            (KeyChange::Released, true) => self.holding.release(key, at).then_some(KeyChange::Pressed),
            (KeyChange::Released, false) => None,
            (change, _) => Some(change),
        }
    }

    fn turn(&mut self, dial: Dial, steps: i8, camera: &Camera) -> Option<Command> {
        let settings = camera.settings;
        match (self.place, dial) {
            (Place::LiveView, dial) => {
                let exposure = match settings.shooting {
                    Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => exposure,
                    Shooting::Automatic { .. } => return None,
                };
                let tile = match (dial, exposure) {
                    (Dial::Main, Exposure::Manual { .. }) | (Dial::Sub, Exposure::ShutterPriority { .. }) => Tile::Shutter,
                    (Dial::Main, _) => Tile::Exposure,
                    (Dial::Sub, Exposure::AperturePriority { .. } | Exposure::Manual { .. }) => Tile::Aperture,
                    (Dial::Sub, Exposure::Program { .. }) => return Some(Command::ShiftProgram(steps)),
                };
                turned(settings, tile, steps)
            }
            (Place::Control(ControlFocus::Tile(tile)), Dial::Sub) => {
                self.focus(moves::along(tile, steps, settings));
                None
            }
            (Place::Control(ControlFocus::Tile(tile)), Dial::Main) => turned(settings, tile, steps),
            (Place::Control(ControlFocus::Editor(editor)), dial) => {
                const COARSE: i8 = 3;
                let steps = if dial == Dial::Main && editor.is_scale() { steps.saturating_mul(COARSE) } else { steps };
                self.edit(editor.moved(settings, steps));
                None
            }
            (Place::Menu(MenuFocus::Group(group)), _) => {
                self.place = Place::Menu(MenuFocus::Group(group.along(steps)));
                None
            }
            (Place::Menu(MenuFocus::Line(line)), Dial::Sub) => {
                self.place = Place::Menu(MenuFocus::Line(line.along(steps)));
                None
            }
            (Place::Menu(MenuFocus::Line(Line::Setting(row))), Dial::Main) if row.locked(settings).is_none() => {
                let code = (camera.stored)(row.property(camera.settings));
                let next = row.moved(code, steps);
                (next != code).then_some(Command::Set(row, next))
            }
            (Place::Menu(MenuFocus::Line(_)), Dial::Main) => None,
            (Place::Menu(MenuFocus::Editing(row, code)), _) => {
                self.place = Place::Menu(MenuFocus::Editing(row, row.moved(code, steps)));
                None
            }
            (Place::Menu(MenuFocus::Bank(slot)), _) => {
                self.place = Place::Menu(MenuFocus::Bank(slot.along(steps)));
                None
            }
            (Place::Menu(MenuFocus::BankAction(slot, action)), _) => {
                self.place = Place::Menu(MenuFocus::BankAction(slot, action.moved(camera.bank.as_ref()?, slot, steps)));
                None
            }
            (Place::Menu(MenuFocus::BankName(slot, name, place)), dial) => {
                self.place = Place::Menu(match dial {
                    Dial::Sub => MenuFocus::BankName(slot, name, place.along(steps)),
                    Dial::Main => MenuFocus::BankName(slot, name.turned(place, steps), place),
                });
                None
            }
            (Place::Menu(MenuFocus::Clock(field, time)), dial) => {
                self.place = Place::Menu(match dial {
                    Dial::Sub => MenuFocus::Clock(field.along(steps), time),
                    Dial::Main => MenuFocus::Clock(field, field.moved(time, steps)),
                });
                None
            }
            (Place::Menu(MenuFocus::FocalLength(length)), dial) => {
                self.place = Place::Menu(MenuFocus::FocalLength(length.moved(i16::from(steps) * if dial == Dial::Main { TENS } else { 1 })));
                None
            }
            (Place::Menu(MenuFocus::Shift(of, shift)), dial) => {
                self.place = Place::Menu(MenuFocus::Shift(of, match dial {
                    Dial::Sub => shift.moved(steps, 0),
                    Dial::Main => shift.moved(0, steps),
                }));
                None
            }
            (Place::Menu(MenuFocus::KeepSettings(_)), _) => {
                self.place = Place::Menu(MenuFocus::KeepSettings(steps > 0));
                None
            }
            (Place::FocusArea(area), Dial::Sub) => {
                self.place = Place::FocusArea(moves::resized(area, steps));
                None
            }
            (Place::FocusArea(_), Dial::Main) => None,
        }
    }

    fn focus(&mut self, tile: Tile) {
        self.place = Place::Control(ControlFocus::Tile(tile));
    }
    fn edit(&mut self, editor: Editor) {
        self.place = Place::Control(ControlFocus::Editor(editor));
    }
    fn open(&mut self, settings: &Settings, tile: Tile) {
        match Editor::open(settings, tile) {
            Some(editor) => self.edit(editor),
            None => self.focus(tile),
        }
    }

    fn key(&mut self, key: Key, change: KeyChange, camera: &Camera) -> Option<Command> {
        let settings = camera.settings;
        if key == Key::Play {
            self.leave();
            return Some(Command::OpenPlayback);
        }
        let repeated = change == KeyChange::Repeated;
        match self.place {
            // Any key ends the magnifier, before it does its own work.
            Place::LiveView if !repeated && camera.magnified => return Some(Command::Magnify),
            Place::LiveView if !repeated => match key {
                Key::Q => self.focus(match settings.shooting { Shooting::Custom { .. } => Tile::Bank, _ => self.left_on.tile() }),
                Key::Up => self.place = Place::FocusArea(camera.focus_area),
                Key::Right => self.open(settings, Tile::WhiteBalance),
                Key::Down => self.open(settings, Tile::Drive),
                Key::SubDial if settings.focus == FocusMode::Manual => return Some(Command::Magnify),
                // Stock's own choice for the key, and 0.1 has no setting for it.
                Key::Fn => self.open(settings, Tile::Sensitivity),
                Key::DispBack => self.marks = self.marks.next(),
                _ => {}
            },
            Place::Control(ControlFocus::Tile(tile)) if !repeated => match key {
                Key::Left => self.focus(moves::along(tile, -1, settings)),
                Key::Right => self.focus(moves::along(tile, 1, settings)),
                Key::Up => self.focus(moves::above(tile, settings)),
                Key::Down => self.focus(moves::below(tile)),
                Key::MenuOk | Key::SubDial => self.open(settings, tile),
                Key::DispBack | Key::Q => self.leave(),
                _ => {}
            },
            Place::Control(ControlFocus::Editor(editor)) => match key {
                Key::Left | Key::Down => self.edit(editor.moved(settings, -1)),
                Key::Right | Key::Up => self.edit(editor.moved(settings, 1)),
                Key::DispBack => self.focus(editor.tile()),
                Key::MenuOk | Key::SubDial if editor == Editor::WhiteBalance(WhiteBalance::Custom) => {
                    self.leave();
                    return Some(Command::MeasureWhiteBalance);
                }
                Key::MenuOk | Key::SubDial => {
                    let command = apply(settings, editor)?;
                    self.focus(editor.tile());
                    return Some(command);
                }
                _ => {}
            },
            Place::FocusArea(area) => match key {
                Key::MenuOk => {
                    self.place = Place::LiveView;
                    return Some(Command::SetFocusArea(area));
                }
                Key::DispBack => self.place = Place::FocusArea(FocusArea::CENTRE.sized(area.size)),
                _ => self.place = Place::FocusArea(moves::shifted(area, key)),
            },
            Place::LiveView | Place::Control(ControlFocus::Tile(_)) | Place::Menu(_) => {}
        }
        None
    }

    fn menu_key(&mut self, focus: MenuFocus, key: Key, camera: &Camera) -> Option<Command> {
        let next = match (focus, key) {
            (MenuFocus::Group(group), Key::Left) => MenuFocus::Group(group.along(-1)),
            (MenuFocus::Group(group), Key::Right) => MenuFocus::Group(group.along(1)),
            (MenuFocus::Group(group), Key::Up) => MenuFocus::Group(group.across(-1)),
            (MenuFocus::Group(group), Key::Down) => MenuFocus::Group(group.across(1)),
            (MenuFocus::Group(group), Key::MenuOk | Key::SubDial) => {
                self.group_left_on = group;
                MenuFocus::Line(*group.lines().first()?)
            }
            (MenuFocus::Group(group), Key::DispBack) => {
                self.group_left_on = group;
                self.place = Place::LiveView;
                return None;
            }
            (MenuFocus::Line(line), Key::Up) => MenuFocus::Line(line.along(-1)),
            (MenuFocus::Line(line), Key::Down) => MenuFocus::Line(line.along(1)),
            (MenuFocus::Line(Line::Setting(row)), Key::MenuOk | Key::SubDial) if row.locked(camera.settings).is_none() => {
                MenuFocus::Editing(row, (camera.stored)(row.property(camera.settings)))
            }
            (MenuFocus::Line(Line::Clock), Key::MenuOk | Key::SubDial) => {
                const NEVER_SET: DateTime = match DateTime::new(27, 1, 1, 12, 0, 0) { Some(time) => time, None => panic!("a date") };
                MenuFocus::Clock(ClockField::Year, camera.clock.unwrap_or(NEVER_SET))
            }
            (MenuFocus::Line(line @ Line::Shift(of)), Key::MenuOk | Key::SubDial) if line.locked(camera.settings).is_none() => {
                MenuFocus::Shift(of, ColorShift::read(of, camera.settings, camera.stored))
            }
            (MenuFocus::Shift(of, shift), Key::Left) => MenuFocus::Shift(of, shift.moved(-1, 0)),
            (MenuFocus::Shift(of, shift), Key::Right) => MenuFocus::Shift(of, shift.moved(1, 0)),
            (MenuFocus::Shift(of, shift), Key::Up) => MenuFocus::Shift(of, shift.moved(0, 1)),
            (MenuFocus::Shift(of, shift), Key::Down) => MenuFocus::Shift(of, shift.moved(0, -1)),
            (MenuFocus::Shift(of, shift), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Line(Line::Shift(of)));
                return Some(Command::SetShift(of, shift));
            }
            (MenuFocus::Shift(of, _), Key::DispBack) => MenuFocus::Line(Line::Shift(of)),
            (MenuFocus::Line(Line::FocalLength), Key::MenuOk | Key::SubDial) => match camera.settings.adapter.length(camera.stored) {
                LensLength::Chosen(length) => MenuFocus::FocalLength(length),
                LensLength::Fixed(_) => focus,
            },
            (MenuFocus::FocalLength(length), Key::Left) => MenuFocus::FocalLength(length.moved(-1)),
            (MenuFocus::FocalLength(length), Key::Right) => MenuFocus::FocalLength(length.moved(1)),
            (MenuFocus::FocalLength(length), Key::Up) => MenuFocus::FocalLength(length.moved(TENS)),
            (MenuFocus::FocalLength(length), Key::Down) => MenuFocus::FocalLength(length.moved(-TENS)),
            (MenuFocus::FocalLength(length), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Line(Line::FocalLength));
                return Some(Command::SetFocalLength(length));
            }
            (MenuFocus::FocalLength(_), Key::DispBack) => MenuFocus::Line(Line::FocalLength),
            (MenuFocus::Line(Line::Bank), Key::MenuOk | Key::SubDial) => match camera.bank {
                Some(bank) => MenuFocus::Bank(bank.current()),
                None => focus,
            },
            (MenuFocus::Line(Line::Store), Key::MenuOk | Key::SubDial) if camera.store == Store::NotAgreed => MenuFocus::KeepSettings(false),
            (MenuFocus::KeepSettings(_), Key::Left | Key::Down) => MenuFocus::KeepSettings(false),
            (MenuFocus::KeepSettings(_), Key::Right | Key::Up) => MenuFocus::KeepSettings(true),
            (MenuFocus::KeepSettings(keep), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Line(Line::Store));
                return keep.then_some(Command::KeepSettings);
            }
            (MenuFocus::KeepSettings(_), Key::DispBack) => MenuFocus::Line(Line::Store),
            (MenuFocus::Bank(slot), Key::Up) => MenuFocus::Bank(slot.along(-1)),
            (MenuFocus::Bank(slot), Key::Down) => MenuFocus::Bank(slot.along(1)),
            (MenuFocus::Bank(slot), Key::MenuOk | Key::SubDial) => MenuFocus::BankAction(slot, BankAction::Save),
            (MenuFocus::Bank(_), Key::DispBack) => MenuFocus::Line(Line::Bank),
            (MenuFocus::BankAction(slot, action), Key::Left | Key::Up) => MenuFocus::BankAction(slot, action.moved(camera.bank.as_ref()?, slot, -1)),
            (MenuFocus::BankAction(slot, action), Key::Right | Key::Down) => MenuFocus::BankAction(slot, action.moved(camera.bank.as_ref()?, slot, 1)),
            (MenuFocus::BankAction(slot, BankAction::Save), Key::MenuOk | Key::SubDial) => {
                let bank = camera.bank.as_ref()?;
                let name = if bank.is_filled(slot) { EntryName::new(bank.name(slot).as_str()) } else { EntryName::BLANK };
                MenuFocus::BankName(slot, name, NamePlace::default())
            }
            (MenuFocus::BankName(slot, name, place), Key::Left) => MenuFocus::BankName(slot, name, place.along(-1)),
            (MenuFocus::BankName(slot, name, place), Key::Right) => MenuFocus::BankName(slot, name, place.along(1)),
            (MenuFocus::BankName(slot, name, place), Key::Up) => MenuFocus::BankName(slot, name.turned(place, 1), place),
            (MenuFocus::BankName(slot, name, place), Key::Down) => MenuFocus::BankName(slot, name.turned(place, -1), place),
            (MenuFocus::BankName(slot, name, _), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Bank(slot));
                return Some(Command::SaveEntry(slot, name));
            }
            (MenuFocus::BankName(slot, ..), Key::DispBack) => MenuFocus::BankAction(slot, BankAction::Save),
            (MenuFocus::BankAction(slot, action), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Bank(slot));
                return Some(Command::ChangeBank(slot, action));
            }
            (MenuFocus::BankAction(slot, _), Key::DispBack) => MenuFocus::Bank(slot),
            (MenuFocus::Line(line), Key::DispBack) => MenuFocus::Group(line.group()),
            (MenuFocus::Clock(field, time), Key::Left) => MenuFocus::Clock(field.along(-1), time),
            (MenuFocus::Clock(field, time), Key::Right) => MenuFocus::Clock(field.along(1), time),
            (MenuFocus::Clock(field, time), Key::Up) => MenuFocus::Clock(field, field.moved(time, 1)),
            (MenuFocus::Clock(field, time), Key::Down) => MenuFocus::Clock(field, field.moved(time, -1)),
            (MenuFocus::Clock(_, time), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Line(Line::Clock));
                return Some(Command::SetClock(time));
            }
            (MenuFocus::Clock(..), Key::DispBack) => MenuFocus::Line(Line::Clock),
            (MenuFocus::Editing(row, code), Key::Left | Key::Down) => MenuFocus::Editing(row, row.moved(code, -1)),
            (MenuFocus::Editing(row, code), Key::Right | Key::Up) => MenuFocus::Editing(row, row.moved(code, 1)),
            (MenuFocus::Editing(row, code), Key::MenuOk | Key::SubDial) => {
                self.place = Place::Menu(MenuFocus::Line(Line::Setting(row)));
                return Some(Command::Set(row, code));
            }
            (MenuFocus::Editing(row, _), Key::DispBack) => MenuFocus::Line(Line::Setting(row)),
            (_, Key::Q) => {
                self.focus(self.left_on.tile());
                return None;
            }
            _ => focus,
        };
        self.place = Place::Menu(next);
        None
    }
}
