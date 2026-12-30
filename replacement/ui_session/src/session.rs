use core::num::NonZeroU8;
use input::{Dial, Direction, FlashLever, InputEvent, KeySet, ModePosition, ShutterStage, Snapshot, Tick};
use settings_table::{sunlight_mode, PropertyId, StoredCode};
use ui_commit::{Committer, Display};
use ui_control::{Camera, Command, Controller, View};
use ui_drawing::DisplayList;
use ui_screens::*;

use crate::{Request, Screens};

/// How often the values are read again while nothing happens.
pub const REFRESH_TICKS: u32 = 10;

/// More than the settings that can hold a code this version leaves out.
const REPLACEMENTS: u32 = 16;

/// The camera as the interface's task reaches it.
pub trait Body {
    fn display(&mut self) -> &mut impl Display;
    /// The display can be taken.
    fn is_ready(&self) -> bool;
    /// Stock is on its shooting screen, not in a menu, a message or playback.
    fn stock_shoots(&self) -> bool;
    fn mode(&self) -> Option<ModePosition>;
    fn property(&self, property: PropertyId) -> StoredCode;
    fn live(&self) -> LiveExposure;
    /// A count of stock's record, by the index of `frames_word`.
    fn frames_left(&self, word: usize) -> u32;
    fn battery(&self) -> BatteryFlags;
    fn request(&mut self, request: Request);
    fn set_screens(&mut self, screens: Screens);
    /// The focus frame that the display hardware lays over both stock's and the owned screens.
    fn switch_focus_rectangle(&mut self, on: bool);
    /// Has stock draw its screen.
    fn draw_stock(&mut self);
}

/// The interface, in the one task that draws.
pub struct Session {
    committer: Committer,
    list: DisplayList,
    /// From taking the display until it is given back.
    controller: Option<Controller>,
    /// The last commit that took the place of a code this version leaves out.
    replaced: Option<Change>,
}

/// How a position's values are read. `None` where stock's screens stay: C waits for the bank (#236), AUTO and SR+ for
/// the values the camera chooses there. At a position with the notice nothing is shown of the values.
const fn exposure_mode(mode: ModePosition) -> Option<ExposureMode> {
    match mode {
        ModePosition::Program | ModePosition::Advanced | ModePosition::Scene | ModePosition::Portrait | ModePosition::Landscape
        | ModePosition::Sport => Some(ExposureMode::Program),
        ModePosition::Shutter => Some(ExposureMode::ShutterPriority),
        ModePosition::Aperture => Some(ExposureMode::AperturePriority),
        ModePosition::Manual => Some(ExposureMode::Manual),
        ModePosition::Custom | ModePosition::Auto | ModePosition::SrAuto => None,
    }
}

/// The dial's steps from the value in use to `to`.
fn turn<T: Choice + PartialEq>(dial: Dial, from: T, to: T) -> Option<Request> {
    let index = |value: T| T::ALL.iter().position(|choice| *choice == value);
    let (from, to) = (index(from)?, index(to)?);
    let direction = if to > from { Direction::Right } else { Direction::Left };
    let steps = NonZeroU8::new(u8::try_from(to.abs_diff(from)).ok()?)?;
    Some(Request::Turn { dial, direction, steps })
}

/// Keys pressed before the display was taken belong to stock until their release.
fn snapshot(mode: Option<ModePosition>) -> Snapshot {
    Snapshot { keys: KeySet::EMPTY, shutter: ShutterStage::Released, mode, flash: FlashLever::Lowered }
}

fn focus_area(body: &impl Body) -> FocusArea {
    FocusArea::read(|property| body.property(property)).unwrap_or(FocusArea::CENTRE)
}

fn perform(body: &mut impl Body, settings: &Settings, command: Command) {
    let request = match command {
        Command::Apply(value, effect) => match (value, Editor::open(settings, value.tile())) {
            (Editor::Shutter(to), Some(Editor::Shutter(from))) => {
                let manual = matches!(settings.shooting, Shooting::Dial(Exposure::Manual { .. }));
                turn(if manual { Dial::Main } else { Dial::Sub }, from, to)
            }
            (Editor::Aperture(to), Some(Editor::Aperture(from))) => turn(Dial::Sub, from, to),
            _ => {
                for change in settings.changes(value, effect).iter() {
                    body.request(Request::Commit(change));
                }
                None
            }
        },
        Command::ShiftProgram(steps) => NonZeroU8::new(steps.unsigned_abs()).map(|count| Request::Turn {
            dial: Dial::Sub, direction: if steps > 0 { Direction::Right } else { Direction::Left }, steps: count,
        }),
        Command::SetFocusArea(area) => Some(Request::SetFocusArea(area)),
        Command::ToggleSunlight => {
            let code = match body.property(sunlight_mode::ID) { sunlight_mode::ON => sunlight_mode::OFF, _ => sunlight_mode::ON };
            Some(Request::Commit(Change { property: sunlight_mode::ID, code }))
        }
        Command::OpenPlayback => Some(Request::OpenPlayback),
        Command::OpenMenu => Some(Request::OpenMenu),
    };
    if let Some(request) = request {
        body.request(request);
    }
}

/// The screen for `view`. `None` for one this version cannot fill.
fn screen(body: &impl Body, view: View, settings: &Settings) -> Option<Screen> {
    let level = body.battery().level();
    let battery = level.unwrap_or(Battery::Low);
    let frames = FramesLeft::from_count(body.frames_left(frames_word(settings.format)));
    Some(match view {
        View::LiveView => Screen::LiveView(LiveView {
            shooting: settings.shooting,
            gain: settings.gain,
            battery,
            readiness: match level {
                None => Readiness::Blocked(Fault::BatteryExhausted),
                Some(_) => Readiness::Ready {
                    frames,
                    film: settings.film,
                    focus: match settings.focus {
                        FocusMode::Manual => Focus::Manual,
                        FocusMode::Area | FocusMode::Multi | FocusMode::Continuous => {
                            Focus::Auto { area: focus_area(body), state: FocusState::Idle }
                        }
                    },
                },
            },
        }),
        View::Control(focus) => {
            let card = if level.is_none() { CardStatus::Fault(Fault::BatteryExhausted) } else { CardStatus::Frames(frames) };
            Screen::Control(ControlScreen::new(*settings, card, battery, focus)?)
        }
        View::FocusArea(area) => Screen::FocusArea(area),
        View::NotInThisVersion(position) => Screen::NotInThisVersion(position),
        View::DialUnknown => Screen::DialUnknown,
        View::Waiting => return None,
    })
}

impl Session {
    pub const fn new() -> Self {
        Self { committer: Committer::new(), list: DisplayList::new(), controller: None, replaced: None }
    }

    /// Ticks until `refresh` is due. `None` while the display is stock's by right.
    pub fn next_refresh(&self, body: &impl Body, now: Tick) -> Option<u32> {
        match &self.controller {
            Some(controller) => Some(controller.next_poll(now).unwrap_or(REFRESH_TICKS).min(REFRESH_TICKS)),
            None => (body.stock_shoots() && body.mode().and_then(exposure_mode).is_some()).then_some(REFRESH_TICKS),
        }
    }

    /// Whether the frame lock is held. Stock's drawing in the same task would wait for it for ever.
    pub fn holds_display(&self, now: Tick) -> bool {
        self.committer.next_poll(now).is_some()
    }

    /// Finishes the open frame and begins none.
    pub fn finish_frame(&mut self, body: &mut impl Body, now: Tick) {
        self.committer.poll(body.display(), now);
    }

    pub fn handle(&mut self, body: &mut impl Body, event: InputEvent) {
        if self.controller.is_none() {
            return;
        }
        let Some(settings) = self.settings(body) else { return };
        let Some(controller) = &mut self.controller else { return };
        let camera = Camera { settings: &settings, focus_area: focus_area(body), fn_tile: None };
        if let Some(command) = controller.handle(event, &camera, || snapshot(body.mode())) {
            perform(body, &settings, command);
        }
    }

    /// Brings the display up to date. Call it at every wake, after the events.
    pub fn refresh(&mut self, body: &mut impl Body, now: Tick) {
        self.committer.poll(body.display(), now);
        if self.show(body, now).is_none() {
            self.give_back(body);
        }
    }

    /// `None` where stock's screen belongs on the display.
    fn show(&mut self, body: &mut impl Body, now: Tick) -> Option<()> {
        let taken = self.controller.is_some();
        if !body.stock_shoots() || !taken && !body.is_ready() {
            return None;
        }
        let mut settings = self.settings(body)?;
        let controller = self.controller.get_or_insert_with(|| Controller::new(now, snapshot(body.mode())));
        let command = controller.poll(now);
        let (view, shoots) = (controller.view(now), controller.shoots());
        if let Some(command) = command {
            perform(body, &settings, command);
            settings = self.settings(body)?;
        }
        screen(body, view, &settings)?.lay_out(&mut self.list);
        if !taken {
            body.switch_focus_rectangle(false);
            self.committer.take(body.display(), now, &self.list);
        } else {
            self.committer.show(body.display(), now, &self.list);
        }
        body.set_screens(Screens { up: true, shoots: shoots && body.battery().level().is_some() });
        Some(())
    }

    fn give_back(&mut self, body: &mut impl Body) {
        body.set_screens(Screens::default());
        if self.controller.is_some() && self.committer.give_back(body.display()) {
            self.controller = None;
            // Stock switches its frame off itself when it leaves the shooting screen.
            if body.stock_shoots() {
                body.switch_focus_rectangle(true);
            }
            body.draw_stock();
        }
    }

    /// The settings at the dial's position, after replacing what this version leaves out. `None` where stock's screens
    /// stay or a replacement did not take.
    fn settings(&mut self, body: &mut impl Body) -> Option<Settings> {
        let mode = body.mode().and_then(exposure_mode)?;
        for _ in 0..REPLACEMENTS {
            match Settings::read(mode, body.live(), |property| body.property(property)) {
                Ok(settings) => {
                    self.replaced = None;
                    return Some(settings);
                }
                Err(change) if self.replaced == Some(change) => return None,
                Err(change) => {
                    self.replaced = Some(change);
                    body.request(Request::Commit(change));
                }
            }
        }
        None
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}
