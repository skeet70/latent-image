//! Which screen is up and what a key, a dial or the shutter button does there.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod hold;
mod moves;
mod shutter;

pub use hold::HOLD_TICKS;
pub use shutter::ShutterCommands;

use hold::{has_hold, Holding};
use input::{Dial, Direction, InputEvent, InputKind, Key, KeyChange, KeySet, ModePosition, Snapshot, Tick};
use shutter::ShutterRelay;
use ui_screens::{ControlFocus, Editor, Effect, ExcludedPosition, Exposure, FocusArea, OpenTile, Settings, Shooting, Tile};

/// How long after start an unknown dial position is waited for before the notice.
pub const DIAL_TICKS: u32 = 100;

/// What the interface asks the rest of the camera for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// The effect comes before the value.
    Apply(Editor, Effect),
    ShiftProgram(i8),
    SetFocusArea(FocusArea),
    ToggleSunlight,
    OpenPlayback,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub shutter: ShutterCommands,
    pub command: Option<Command>,
}

impl Outcome {
    const NOTHING: Self = Self { shutter: [None, None], command: None };
}

/// The camera as the interface finds it when an event arrives.
pub struct Camera<'a> {
    pub settings: &'a Settings,
    pub focus_area: FocusArea,
    /// A fault stops the shutter.
    pub fault: bool,
    /// The tile that stock's record gives the Fn key, where it has one.
    pub fn_tile: Option<Tile>,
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
    FocusArea(FocusArea),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    LiveView,
    Control(ControlFocus),
    FocusArea(FocusArea),
}

pub struct Controller {
    started: Tick,
    mode: Option<ModePosition>,
    place: Place,
    left_on: OpenTile,
    holding: Holding,
    /// Down since before the interface could see them; they do nothing until released.
    stale: KeySet,
    shutter: ShutterRelay,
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
        Self {
            started: now,
            mode: snapshot.mode,
            place: Place::LiveView,
            left_on: OpenTile::FIRST,
            holding: Holding::Nothing,
            stale: snapshot.keys,
            shutter: ShutterRelay::new(),
        }
    }

    pub fn view(&self, now: Tick) -> View {
        match self.mode {
            None if now.since(self.started) < DIAL_TICKS => View::Waiting,
            None => View::DialUnknown,
            Some(mode) => match (excluded(mode), self.place) {
                (Some(position), _) => View::NotInThisVersion(position),
                (None, Place::LiveView) => View::LiveView,
                (None, Place::Control(focus)) => View::Control(focus),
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
    pub fn handle(&mut self, event: InputEvent, camera: &Camera, snapshot: impl FnOnce() -> Snapshot) -> Outcome {
        let shoots = self.mode.is_some_and(|mode| excluded(mode).is_none());
        let command = match event.kind {
            InputKind::Shutter(shutter) => {
                if shutter == input::Shutter::HalfPressed {
                    self.leave();
                }
                return Outcome { shutter: self.shutter.event(shutter, !shoots || camera.fault), command: None };
            }
            InputKind::Lost => {
                let snapshot = snapshot();
                self.stale = snapshot.keys;
                self.holding = Holding::Nothing;
                self.mode = snapshot.mode.or(self.mode);
                self.leave();
                return Outcome { shutter: self.shutter.recover(snapshot.shutter), command: None };
            }
            InputKind::Mode(mode) => {
                self.mode = Some(mode);
                self.place = match self.place {
                    Place::Control(focus) => Place::Control(ControlFocus::Tile(self.reachable(focus.tile(), mode))),
                    Place::LiveView | Place::FocusArea(_) => Place::LiveView,
                };
                None
            }
            InputKind::Flash(_) => None,
            InputKind::Turn { dial, direction, steps } if shoots => self.turn(dial, signed(direction, steps.get()), camera),
            InputKind::Turn { .. } => None,
            InputKind::Key(key, change) => match self.acts(key, change, event.at) {
                Some(change) if shoots => self.key(key, change, camera),
                Some(KeyChange::Pressed) if key == Key::Play => Some(Command::OpenPlayback),
                _ => None,
            },
        };
        Outcome { command, ..Outcome::NOTHING }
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
            Place::LiveView if !repeated => match key {
                Key::Q => self.focus(match settings.shooting { Shooting::Custom { .. } => Tile::Bank, _ => self.left_on.tile() }),
                Key::Up => self.place = Place::FocusArea(camera.focus_area),
                Key::Right => self.open(settings, Tile::WhiteBalance),
                Key::Down => self.open(settings, Tile::Drive),
                Key::Fn => {
                    if let Some(tile) = camera.fn_tile {
                        self.open(settings, tile);
                    }
                }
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
            Place::LiveView | Place::Control(ControlFocus::Tile(_)) => {}
        }
        None
    }
}
