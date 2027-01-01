use input::{FlashLever, InputEvent, InputKind, KeyChange, KeySet, ModePosition, Shutter, ShutterStage, Snapshot, Tick};
use settings_table::{focus_scale_units, framing_guideline, sunlight_mode, PropertyId, StoredCode};
use ui_commit::{Committer, Display};
use ui_control::{Camera, Command, Controller, PlaybackControls, View};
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
    /// Shooting with the magnifier for manual focus.
    Magnified,
    /// The shutter button is half pressed, and the camera has not finished focusing and metering.
    Focusing,
    /// It has, and stock colours its focus frame by the result.
    HalfPressed,
    /// The self-timer runs, in stock's own counting.
    Countdown(SecondsLeft),
    /// Its own playback, which owned marks can cover.
    Playback,
    /// The list of white balances.
    WhiteBalances,
    /// The measurement of a custom one, and its result.
    WhiteBalance(WhiteBalanceStep),
    /// Nothing for a moment, on the way to a photo, to playback or back.
    Changing,
    /// The sign that the owner has to wait, over black or over pictures.
    Waiting,
    /// The same while pictures go to the card.
    Storing,
    /// A menu or a message.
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
    /// `None` in an image without the player.
    fn playing(&self) -> Option<Playing>;
    /// `None` while the lens reports none.
    fn distance(&self) -> Option<DistanceMarks>;
    /// A count of stock's record, by the index of `frames_word`.
    fn frames_left(&self, word: usize) -> u32;
    fn battery(&self) -> BatteryFlags;
    /// Why the last measurement of a white balance failed, while stock says so.
    fn failed_white_balance(&self) -> Option<WhiteBalanceStep>;
    fn not_kept(&self) -> Option<NotKept>;
    /// What stops the shutter, but for the battery.
    /// Why nothing goes on without a restart.
    fn restart_needed(&self) -> Option<RestartReason>;
    fn fault(&self) -> Option<Fault>;
    /// Whether a full press is refused for the pictures under way.
    fn is_saving(&self) -> bool;
    /// Whether a picture is not on the card yet. The next press may be taken all the same.
    fn has_unsaved_pictures(&self) -> bool;
    /// Whether the image can take a picture. A full press without that leaves the display dark until the next start.
    fn takes_pictures(&self) -> bool;
    fn next_shot(&self) -> NextShot;
    fn losses(&self) -> Option<Losses>;
    /// Whether the settings store turned the last wish down.
    fn refused_to_keep(&self) -> bool;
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
    measurement: Measurement,
    /// While the owned marks lie over stock's playback.
    playback: Option<PlaybackControls>,
    /// The display is ours.
    held: bool,
    /// Lost files whose message the owner has closed.
    losses_seen: u32,
    /// When the settings store was told to use this card.
    keep_asked: Option<Tick>,
    /// The last commit that took the place of a code this version leaves out.
    replaced: Option<Change>,
    /// What DISP/BACK chose last.
    marks: LiveMarks,
    /// Since when the taken display has been stopped.
    unready: Option<Tick>,
    /// Since when stock has shown nothing.
    changing: Option<Tick>,
    /// Since when a full press would be refused for the pictures under way.
    refusing: Option<Tick>,
}

/// The way through stock's screens to the measurement of a white balance.
#[derive(Clone, Copy, PartialEq)]
enum Measurement {
    NotAsked,
    /// Stock is to open its list, at the custom one.
    ListAsked,
    /// And that one.
    PageAsked,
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

fn perform(body: &mut impl Body, settings: &Settings, command: Command, measurement: &mut Measurement) {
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
        Command::MeasureWhiteBalance => {
            // The list opens at the value in use.
            body.request(Request::Commit(Change { property: WhiteBalance::SETTING.id, code: WhiteBalance::Custom.code() }));
            *measurement = Measurement::ListAsked;
            Some(Request::OpenWhiteBalances)
        }
        Command::Set(row, code) => row.change(code, settings).map(|change| match change {
            RowChange::Property(change) => Request::Commit(change),
            RowChange::Shape(size, aspect) => Request::SetPictureShape(size, aspect),
        }),
        Command::ChangeBank(slot, action) => Some(Request::ChangeBank(slot, action)),
        Command::SaveEntry(slot, name) => {
            for part in name.parts() {
                body.request(Request::NameEntry(part));
            }
            Some(Request::ChangeBank(slot, BankAction::Save))
        }
        Command::KeepSettings => Some(Request::KeepSettings),
        Command::Magnify => Some(Request::PushSubDial),
        Command::SetClock(time) => Some(Request::SetClock(time)),
        Command::SetShift(of, shift) => {
            for change in shift.changes(of, settings) {
                body.request(Request::Commit(change));
            }
            None
        }
        Command::SetFocalLength(length) => settings.adapter.set_length(length).map(Request::Commit),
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
            StockScreen::Shooting | StockScreen::Magnified | StockScreen::Countdown(_) | StockScreen::WhiteBalances | StockScreen::WhiteBalance(_) | StockScreen::Playback | StockScreen::Changing
            | StockScreen::Waiting | StockScreen::Storing | StockScreen::Other => false,
        }
}

/// AUTO and SR+ choose their exposure at the half press. Stock's record keeps the last one after it.
fn metered(settings: Settings, stock: StockScreen) -> Settings {
    match settings.shooting {
        Shooting::Automatic { program, iso_limit, scene, .. } if stock != StockScreen::HalfPressed => Settings {
            shooting: Shooting::Automatic { program, shutter: None, aperture: None, iso_limit, scene },
            gain: Gain::automatic(None),
            ..settings
        },
        _ => settings,
    }
}

fn bank_with_settings(body: &impl Body) -> Option<Bank> {
    body.bank().filter(|bank| !bank.is_empty())
}

fn shown_fault(body: &impl Body) -> Option<Fault> {
    body.battery().level().is_none().then_some(Fault::BatteryExhausted).or_else(|| body.fault())
}

/// The screen for `view`. `None` for one this version cannot fill.
fn screen(body: &impl Body, view: View, settings: &Settings, stock: StockScreen, store: Store, marks: LiveMarks, saving: bool) -> Option<Screen> {
    let settings = &metered(*settings, stock);
    let level = body.battery().level();
    let battery = level.unwrap_or(Battery::Low);
    let fault = shown_fault(body);
    let frames = FramesLeft::from_count(body.frames_left(frames_word(settings.format)));
    Some(match view {
        View::LiveView => Screen::LiveView(LiveView {
            shooting: settings.shooting,
            gain: settings.gain,
            battery,
            not_kept: body.not_kept(),
            shutter: shutter(body, saving),
            marks,
            guidelines: Guidelines::from_code(body.property(framing_guideline::ID)),
            readiness: match fault {
                Some(fault) => Readiness::Blocked(fault),
                None => Readiness::Ready {
                    frames,
                    film: settings.film,
                    focus: match (settings.focus, stock) {
                        (FocusMode::Manual, _) => Focus::Manual {
                            area: focus_area(body),
                            magnified: stock == StockScreen::Magnified,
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
            let card = match fault {
                Some(fault) => CardStatus::Fault(fault),
                None if shutter(body, saving) != ShutterRelease::Free => CardStatus::Held(shutter(body, saving)),
                None => CardStatus::Frames(frames),
            };
            Screen::Control(ControlScreen::new(*settings, card, battery, body.not_kept(), focus)?)
        }
        View::Menu(focus) => Screen::Menu(Menu::read(focus, settings, body.clock(), body.bank(), store, |property| body.property(property))),
        View::FocusArea(area) => Screen::FocusArea(area),
        View::NotInThisVersion(position) => Screen::NotInThisVersion(position),
        View::DialUnknown => Screen::DialUnknown,
        View::Waiting => return None,
    })
}

fn shutter(body: &impl Body, saving: bool) -> ShutterRelease {
    match (body.takes_pictures(), saving) {
        (false, _) => ShutterRelease::Off,
        (true, true) => ShutterRelease::Saving,
        // The word stays from one half press to the next.
        (true, false) if body.stock_screen() == StockScreen::HalfPressed => body.next_shot().release(),
        (true, false) => ShutterRelease::Free,
    }
}

impl Session {
    pub const fn new() -> Self {
        Self { committer: Committer::new(), list: DisplayList::new(), controller: None, stock: StockScreen::Other, measurement: Measurement::NotAsked, playback: None, held: false, losses_seen: 0, keep_asked: None, replaced: None, marks: LiveMarks::Values, unready: None, changing: None, refusing: None }
    }

    /// Ticks until `refresh` is due.
    pub fn next_refresh(&self, now: Tick) -> u32 {
        self.controller.as_ref().and_then(|controller| controller.next_poll(now)).unwrap_or(REFRESH_TICKS).min(REFRESH_TICKS)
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
        if body.restart_needed().is_some() {
            return;
        }
        if let Some(controls) = &mut self.playback {
            let saving = body.has_unsaved_pictures();
            if let Some(command) = body.playing().and_then(|playing| controls.handle(event.kind, &playing, saving)) {
                body.request(Request::Player(command));
            }
            return;
        }
        if self.controller.is_none() {
            return;
        }
        if let Some(losses) = body.losses().filter(|losses| losses.after(self.losses_seen).is_some()) {
            match event.kind {
                InputKind::Key(_, KeyChange::Pressed) => {
                    self.losses_seen = losses.count;
                    return;
                }
                InputKind::Shutter(Shutter::HalfPressed) => self.losses_seen = losses.count,
                _ => {}
            }
        }
        let settings = self.settings(body);
        let get = |property| body.property(property);
        let camera = settings.as_ref().map(|settings| Camera {
            settings,
            focus_area: focus_area(body),
            magnified: body.stock_screen() == StockScreen::Magnified,
            clock: body.clock(),
            bank: body.bank(),
            store: self.store(body, event.at),
            stored: &get,
        });
        let Some(controller) = &mut self.controller else { return };
        let command = controller.handle(event, camera.as_ref(), || snapshot(body.mode()));
        match command {
            Some(Command::OpenMenu) => body.request(Request::OpenMenu),
            Some(Command::OpenPlayback) => body.request(Request::OpenPlayback),
            Some(command) => {
                if command == Command::KeepSettings {
                    self.keep_asked = Some(event.at);
                }
                if let Some(settings) = settings {
                    perform(body, &settings, command, &mut self.measurement);
                }
            }
            None => {}
        }
    }

    /// Brings the display up to date. Call it at every wake, after the events.
    pub fn refresh(&mut self, body: &mut impl Body, now: Tick) {
        self.committer.poll(body.display(), now);
        if let Some(reason) = body.restart_needed() {
            self.lock(body, now, reason);
        } else if self.show_playback(body, now).or_else(|| self.show(body, now)).is_none() {
            self.give_back(body);
        }
    }

    /// Takes the display from whatever stock shows.
    fn lock(&mut self, body: &mut impl Body, now: Tick, reason: RestartReason) {
        body.set_screens(Screens::Locked);
        Screen::Restart(reason).lay_out(&mut self.list);
        self.put_up(body, now);
        body.switch_focus_rectangle(false);
    }

    /// `None` while stock is not in playback or no player is there to be told.
    // Apart from the shooting screen's: the task's stack holds one of the two frames at a time.
    #[inline(never)]
    fn show_playback(&mut self, body: &mut impl Body, now: Tick) -> Option<()> {
        if body.stock_screen() != StockScreen::Playback {
            return None;
        }
        let playing = body.playing()?;
        if !self.keeps_display(body, now) {
            return None;
        }
        self.stock = StockScreen::Playback;
        self.leave_controls(body);
        if self.playback.is_none() {
            // The player answers its first command with the state of the picture that stock opened.
            body.request(Request::Player(PlaybackControls::default().details()));
        }
        let controls = *self.playback.get_or_insert_with(PlaybackControls::default);
        Screen::Playback(PlaybackScreen { playing, overlay: controls.overlay, dialog: controls.dialog, saving: body.has_unsaved_pictures() }).lay_out(&mut self.list);
        self.put_up(body, now);
        let erasing = playing.erase.is_some_and(|erase| erase.stage == EraseStage::Working);
        body.set_screens(if erasing { Screens::Locked } else { Screens::Playback });
        Some(())
    }

    fn store(&self, body: &impl Body, now: Tick) -> Store {
        /// A write that began has ended by then, and one that did not begin says nothing.
        const LONGEST: u32 = 1000;
        let saves = self.keep_asked.is_some_and(|at| now.0.wrapping_sub(at.0) < LONGEST) && !body.refused_to_keep();
        Store::read(body.not_kept(), saves)
    }

    /// `None` where stock's screen belongs on the display.
    #[inline(never)]
    fn show(&mut self, body: &mut impl Body, now: Tick) -> Option<()> {
        self.playback = None;
        let taken = self.held;
        let stock = body.stock_screen();
        if stock != StockScreen::Changing {
            self.changing = None;
        }
        match stock {
            StockScreen::Changing if taken => {
                /// Longer than a photo with a short exposure takes. After it the owner is not to see an old live view.
                const LONGEST: u32 = 300;
                self.leave_controls(body);
                return (now.since(*self.changing.get_or_insert(now)) < LONGEST).then_some(());
            }
            StockScreen::Waiting if taken => return Some(self.lay_over(body, now, stock, &Screen::Waiting)),
            StockScreen::Storing if taken => return Some(self.lay_over(body, now, stock, &Screen::Storing)),
            StockScreen::Shooting | StockScreen::Magnified | StockScreen::Focusing | StockScreen::HalfPressed if self.keeps_display(body, now) => {}
            StockScreen::Countdown(left) if taken => return Some(self.lay_over(body, now, stock, &Screen::Countdown(left))),
            StockScreen::WhiteBalance(step) if taken => {
                self.measurement = Measurement::NotAsked;
                return Some(self.lay_over(body, now, stock, &Screen::WhiteBalance(step)));
            }
            StockScreen::WhiteBalances if taken && self.measurement != Measurement::NotAsked => {
                if self.measurement == Measurement::ListAsked {
                    self.measurement = Measurement::PageAsked;
                    body.request(Request::PressOk);
                }
                return Some(());
            }
            _ => return None,
        }
        if body.mode() == Some(ModePosition::Custom) && bank_with_settings(body).is_none() {
            self.leave_controls(body);
            body.switch_focus_rectangle(false);
            self.stock = stock;
            Screen::NoSettingsAtC.lay_out(&mut self.list);
            self.put_up(body, now);
            body.set_screens(Screens::Ours { shoots: false });
            return Some(());
        }
        let saving = self.refuses_for_long(body, now);
        let mut settings = self.settings(body)?;
        let controller = self.controller.get_or_insert_with(|| Controller::with_marks(now, snapshot(body.mode()), self.marks));
        let command = controller.poll(now);
        let (view, shoots, marks) = (controller.view(now), controller.shoots(), controller.marks());
        if let Some(command) = command {
            perform(body, &settings, command, &mut self.measurement);
            settings = self.settings(body)?;
        }
        let screen = match body.failed_white_balance() {
            Some(step) if view == View::LiveView => Screen::WhiteBalance(step),
            _ => screen(body, view, &settings, stock, self.store(body, now), marks, saving)?,
        };
        screen.lay_out(&mut self.list);
        if let Some(losses) = body.losses().and_then(|losses| losses.after(self.losses_seen)) {
            losses.lay_over(&mut self.list);
        }
        // Stock switches its frame on again at each change of its screen and of some settings.
        if !stock_frame(&settings, stock) {
            body.switch_focus_rectangle(false);
        } else if self.stock != stock {
            body.switch_focus_rectangle(true);
        }
        self.stock = stock;
        self.put_up(body, now);
        // Stock refuses a press only for the faults it knows itself.
        body.set_screens(Screens::Ours { shoots: shoots && body.takes_pictures() && shown_fault(body).is_none() });
        Some(())
    }

    /// Stock gets the controls, and live view begins anew after it, with the marks as they were.
    fn leave_controls(&mut self, body: &mut impl Body) {
        if let Some(controller) = self.controller.take() {
            self.marks = controller.marks();
            body.set_screens(Screens::default());
        }
    }

    /// The display is or can be taken. One that is taken may stop for a moment, as on the way back from a photo.
    fn keeps_display(&mut self, body: &impl Body, now: Tick) -> bool {
        const LONGEST_STOP: u32 = 50;
        if body.is_ready() {
            self.unready = None;
            return true;
        }
        self.held && now.since(*self.unready.get_or_insert(now)) < LONGEST_STOP
    }

    /// Each picture refuses the next press for the time of its exposure, which the black picture shows already.
    fn refuses_for_long(&mut self, body: &impl Body, now: Tick) -> bool {
        const EXPOSURE: u32 = 200;
        if !body.is_saving() {
            self.refusing = None;
            return false;
        }
        now.since(*self.refusing.get_or_insert(now)) >= EXPOSURE
    }

    /// Stock keeps every control, and its screen's end is the end of `screen`.
    fn lay_over(&mut self, body: &mut impl Body, now: Tick, stock: StockScreen, screen: &Screen) {
        if core::mem::discriminant(&self.stock) != core::mem::discriminant(&stock) {
            body.switch_focus_rectangle(false);
            body.set_screens(Screens::default());
        }
        self.stock = stock;
        screen.lay_out(&mut self.list);
        self.put_up(body, now);
    }

    /// Shows the list, and takes the display for it where stock still has it and lets go.
    fn put_up(&mut self, body: &mut impl Body, now: Tick) {
        if !body.is_ready() {
            return;
        }
        if self.held {
            self.committer.show(body.display(), now, &self.list);
        } else {
            self.committer.take(body.display(), now, &self.list);
            self.held = true;
        }
    }

    fn give_back(&mut self, body: &mut impl Body) {
        body.set_screens(Screens::default());
        if self.held && self.committer.give_back(body.display()) {
            self.held = false;
            self.leave_controls(body);
            self.playback = None;
            // Stock switches its frame off itself when it leaves the shooting screen.
            if !matches!(body.stock_screen(), StockScreen::Playback | StockScreen::Other) {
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
                Program::Custom => Settings::read_custom(bank_with_settings(body)?, body.live(), get)?,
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
