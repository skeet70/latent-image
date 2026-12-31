use input::{FlashLever, InputEvent, KeySet, ModePosition, ShutterStage, Snapshot, Tick};
use settings_table::{focus_scale_units, sunlight_mode, PropertyId, StoredCode};
use ui_commit::{Committer, Display};
use ui_control::{Camera, Command, Controller, View};
use ui_drawing::DisplayList;
use ui_screens::*;

use crate::{Request, Screens};

/// How often the values are read again while nothing happens.
pub const REFRESH_TICKS: u32 = 10;

/// More than the settings that can hold a code this version leaves out.
const REPLACEMENTS: u32 = 16;

/// Where stock's interface is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockScreen {
    Shooting,
    /// The shutter button is half pressed, and the camera has not finished focusing and metering.
    Focusing,
    /// It has, and stock colours its focus frame by the result.
    HalfPressed,
    /// The self-timer runs, in stock's own counting.
    Countdown(SecondsLeft),
    /// A menu, a message, playback or a picture being taken.
    Other,
}

/// The camera as the interface's task reaches it.
pub trait Body {
    fn display(&mut self) -> &mut impl Display;
    /// The display can be taken.
    fn is_ready(&self) -> bool;
    fn stock_screen(&self) -> StockScreen;
    fn mode(&self) -> Option<ModePosition>;
    fn property(&self, property: PropertyId) -> StoredCode;
    /// `None` for a date the clock cannot hold.
    fn clock(&self) -> Option<DateTime>;
    fn live(&self) -> LiveExposure;
    /// `None` where nothing keeps the bank at C.
    fn bank(&self) -> Option<Bank>;
    /// `None` while the lens reports none.
    fn distance(&self) -> Option<DistanceMarks>;
    /// A count of stock's record, by the index of `frames_word`.
    fn frames_left(&self, word: usize) -> u32;
    fn battery(&self) -> BatteryFlags;
    fn not_kept(&self) -> Option<NotKept>;
    /// What stops the shutter, but for the battery.
    fn fault(&self) -> Option<Fault>;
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
    /// Stock's screen at the last frame of ours.
    stock: StockScreen,
    /// The last commit that took the place of a code this version leaves out.
    replaced: Option<Change>,
}

enum Program {
    Dial(ExposureMode),
    Automatic(AutomaticProgram),
    /// That of the bank's entry.
    Custom,
}

/// How a position's values are read. At a position with the notice nothing is shown of the values.
const fn program(mode: ModePosition) -> Program {
    use Program::{Automatic, Custom, Dial};
    match mode {
        ModePosition::Program | ModePosition::Advanced | ModePosition::Scene | ModePosition::Portrait | ModePosition::Landscape
        | ModePosition::Sport => Dial(ExposureMode::Program),
        ModePosition::Shutter => Dial(ExposureMode::ShutterPriority),
        ModePosition::Aperture => Dial(ExposureMode::AperturePriority),
        ModePosition::Manual => Dial(ExposureMode::Manual),
        ModePosition::Auto => Automatic(AutomaticProgram::Auto),
        ModePosition::SrAuto => Automatic(AutomaticProgram::SceneRecognition),
        ModePosition::Custom => Custom,
    }
}

/// The choices from `from` to `to`.
fn distance<T: Choice + PartialEq>(from: T, to: T) -> Option<i8> {
    let index = |value: T| T::ALL.iter().position(|choice| *choice == value).and_then(|index| i8::try_from(index).ok());
    Some(index(to)? - index(from)?)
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
            (Editor::Bank(slot), _) => Some(Request::UseEntry(slot)),
            (Editor::Shutter(to), _) => Some(Request::SetShutter(to.code())),
            (Editor::Aperture(to), Some(Editor::Aperture(from))) => distance(from, to).map(Request::StepAperture),
            _ => {
                for change in settings.changes(value, effect).iter() {
                    body.request(Request::Commit(change));
                }
                None
            }
        },
        Command::ShiftProgram(steps) => Some(Request::ShiftProgram(steps)),
        Command::SetFocusArea(area) => Some(Request::SetFocusArea(area)),
        Command::ToggleSunlight => {
            let code = match body.property(sunlight_mode::ID) { sunlight_mode::ON => sunlight_mode::OFF, _ => sunlight_mode::ON };
            Some(Request::Commit(Change { property: sunlight_mode::ID, code }))
        }
        Command::Set(row, code) => row.change(code, settings).map(|change| match change {
            RowChange::Property(change) => Request::Commit(change),
            RowChange::Shape(size, aspect) => Request::SetPictureShape(size, aspect),
        }),
        Command::ChangeBank(slot, action) => Some(Request::ChangeBank(slot, action)),
        Command::SetClock(time) => Some(Request::SetClock(time)),
        Command::OpenPlayback => Some(Request::OpenPlayback),
        Command::OpenMenu => Some(Request::OpenMenu),
    };
    if let Some(request) = request {
        body.request(request);
    }
}

fn recognizes_scenes(settings: &Settings) -> bool {
    matches!(settings.shooting, Shooting::Automatic { program: AutomaticProgram::SceneRecognition, .. })
}

/// Whether stock's focus frame lies over the screen, with the result in its colour. In SR+ it has none before the result.
fn stock_frame(settings: &Settings, stock: StockScreen) -> bool {
    settings.focus != FocusMode::Manual
        && match stock {
            StockScreen::HalfPressed => true,
            StockScreen::Focusing => !recognizes_scenes(settings),
            StockScreen::Shooting | StockScreen::Countdown(_) | StockScreen::Other => false,
        }
}

/// AUTO and SR+ choose their exposure at the half press. Stock's record keeps the last one after it.
fn metered(settings: Settings, stock: StockScreen) -> Settings {
    match settings.shooting {
        Shooting::Automatic { program, iso_limit, .. } if stock != StockScreen::HalfPressed => Settings {
            shooting: Shooting::Automatic { program, shutter: None, aperture: None, iso_limit },
            gain: Gain::automatic(None),
            ..settings
        },
        _ => settings,
    }
}

/// The screen for `view`. `None` for one this version cannot fill.
fn screen(body: &impl Body, view: View, settings: &Settings, stock: StockScreen) -> Option<Screen> {
    let settings = &metered(*settings, stock);
    let level = body.battery().level();
    let battery = level.unwrap_or(Battery::Low);
    let fault = level.is_none().then_some(Fault::BatteryExhausted).or_else(|| body.fault());
    let frames = FramesLeft::from_count(body.frames_left(frames_word(settings.format)));
    Some(match view {
        View::LiveView => Screen::LiveView(LiveView {
            shooting: settings.shooting,
            gain: settings.gain,
            battery,
            not_kept: body.not_kept(),
            readiness: match fault {
                Some(fault) => Readiness::Blocked(fault),
                None => Readiness::Ready {
                    frames,
                    film: settings.film,
                    focus: match (settings.focus, stock) {
                        (FocusMode::Manual, _) => Focus::Manual {
                            units: match body.property(focus_scale_units::ID) { focus_scale_units::FEET => DistanceUnits::Feet, _ => DistanceUnits::Meters },
                            marks: body.distance(),
                        },
                        _ if stock_frame(settings, stock) => Focus::Overlaid,
                        _ if recognizes_scenes(settings) => Focus::Chosen,
                        (FocusMode::Area | FocusMode::Multi | FocusMode::Continuous, _) => {
                            Focus::Auto { area: focus_area(body), state: FocusState::Idle }
                        }
                    },
                },
            },
        }),
        View::Control(focus) => {
            let card = fault.map_or(CardStatus::Frames(frames), CardStatus::Fault);
            Screen::Control(ControlScreen::new(*settings, card, battery, body.not_kept(), focus)?)
        }
        View::Menu(focus) => Screen::Menu(Menu::read(focus, settings, body.clock(), body.bank(), |property| body.property(property))),
        View::FocusArea(area) => Screen::FocusArea(area),
        View::NotInThisVersion(position) => Screen::NotInThisVersion(position),
        View::DialUnknown => Screen::DialUnknown,
        View::Waiting => return None,
    })
}

impl Session {
    pub const fn new() -> Self {
        Self { committer: Committer::new(), list: DisplayList::new(), controller: None, stock: StockScreen::Other, replaced: None }
    }

    /// Ticks until `refresh` is due. `None` while the display is stock's by right.
    pub fn next_refresh(&self, body: &impl Body, now: Tick) -> Option<u32> {
        match &self.controller {
            Some(controller) => Some(controller.next_poll(now).unwrap_or(REFRESH_TICKS).min(REFRESH_TICKS)),
            None => (body.stock_screen() == StockScreen::Shooting && body.mode().is_some()).then_some(REFRESH_TICKS),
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
        let camera = Camera { settings: &settings, focus_area: focus_area(body), clock: body.clock(), bank: body.bank(), stored: &|property| body.property(property) };
        let command = controller.handle(event, &camera, || snapshot(body.mode()));
        if let Some(command) = command {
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
        let stock = body.stock_screen();
        match stock {
            StockScreen::Shooting if taken || body.is_ready() => {}
            StockScreen::Focusing | StockScreen::HalfPressed if taken => {}
            StockScreen::Countdown(left) if taken => return Some(self.count_down(body, now, left)),
            _ => return None,
        }
        let mut settings = self.settings(body)?;
        let controller = self.controller.get_or_insert_with(|| Controller::new(now, snapshot(body.mode())));
        let command = controller.poll(now);
        let (view, shoots) = (controller.view(now), controller.shoots());
        if let Some(command) = command {
            perform(body, &settings, command);
            settings = self.settings(body)?;
        }
        screen(body, view, &settings, stock)?.lay_out(&mut self.list);
        // Stock switches its frame on again at each change of its screen and of some settings.
        if !stock_frame(&settings, stock) {
            body.switch_focus_rectangle(false);
        } else if self.stock != stock {
            body.switch_focus_rectangle(true);
        }
        self.stock = stock;
        if !taken {
            self.committer.take(body.display(), now, &self.list);
        } else {
            self.committer.show(body.display(), now, &self.list);
        }
        body.set_screens(Screens { up: true, shoots: shoots && body.battery().level().is_some() });
        Some(())
    }

    /// Stock keeps every control: it stops the timer and ends it with the picture.
    fn count_down(&mut self, body: &mut impl Body, now: Tick, left: SecondsLeft) {
        if !matches!(self.stock, StockScreen::Countdown(_)) {
            body.switch_focus_rectangle(false);
            body.set_screens(Screens::default());
        }
        self.stock = StockScreen::Countdown(left);
        Screen::Countdown(left).lay_out(&mut self.list);
        self.committer.show(body.display(), now, &self.list);
    }

    fn give_back(&mut self, body: &mut impl Body) {
        body.set_screens(Screens::default());
        if self.controller.is_some() && self.committer.give_back(body.display()) {
            self.controller = None;
            // Stock switches its frame off itself when it leaves the shooting screen.
            if body.stock_screen() != StockScreen::Other {
                body.switch_focus_rectangle(true);
            }
            body.draw_stock();
        }
    }

    /// The settings at the dial's position, after replacing what this version leaves out. `None` where stock's screens
    /// stay or a replacement did not take.
    fn settings(&mut self, body: &mut impl Body) -> Option<Settings> {
        let program = body.mode().map(program)?;
        for _ in 0..REPLACEMENTS {
            let get = |property| body.property(property);
            let read = match program {
                Program::Dial(mode) => Settings::read(mode, body.live(), get),
                Program::Automatic(program) => Settings::read_automatic(program, body.live(), get),
                Program::Custom => Settings::read_custom(body.bank().filter(|bank| !bank.is_empty())?, body.live(), get)?,
            };
            match read {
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
