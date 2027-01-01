use core::num::NonZeroU8;
use input::*;
use ui_control::*;
use settings_table::{image_size, StoredCode};
use ui_drawing::Short;
use ui_screens::*;

const QUIET: Snapshot = Snapshot { keys: KeySet::EMPTY, shutter: ShutterStage::Released, mode: Some(ModePosition::Aperture), flash: FlashLever::Lowered };

fn settings(shooting: Shooting) -> Settings {
    let iso = |name| Iso::named(name).expect("an ISO step");
    Settings {
        shooting,
        gain: Gain::new(Sensitivity::Fixed(iso("400")), DynamicRange::Dr200).expect("an allowed range"),
        auto_iso: Some(AutoIso::new(iso("200"), iso("800"), ShutterSpeed::named("1/60").expect("a shutter speed"))),
        white_balance: WhiteBalance::Auto,
        focus: FocusMode::Area,
        metering: Metering::Multi,
        release: Release::Single { flash: Flash { mode: FlashMode::Auto, compensation: Stops::ZERO, lever: Lever::Raised } },
        film: FilmSimulation::Provia,
        format: ImageFormat::Jpeg { size: ImageSize::Large, aspect: Aspect::ThreeTwo, quality: JpegQuality::Fine, with_raw: false },
        adapter: AdapterLens::Five,
    }
}

fn aperture_priority() -> Exposure {
    Exposure::AperturePriority { shutter: ShutterSpeed::named("1/250"), aperture: Aperture::named("F4.0"), compensation: Stops::ZERO }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Outcome {
    shutter: ShutterCommands,
    command: Option<Command>,
}

/// A controller and a shutter relay with their camera and a clock.
struct Bench {
    controller: Controller,
    relay: ShutterRelay,
    settings: Settings,
    fault: bool,
    /// Every property's code.
    stored: StoredCode,
    clock: Option<DateTime>,
    magnified: bool,
    now: u32,
    snapshot: Snapshot,
}

impl Bench {
    fn new(shooting: Shooting, snapshot: Snapshot) -> Self {
        Self { controller: Controller::new(Tick(1000), snapshot), relay: ShutterRelay::new(), settings: settings(shooting), fault: false, stored: StoredCode(0), clock: None, magnified: false, now: 1000, snapshot }
    }
    fn at_a() -> Self {
        Self::new(Shooting::Dial(aperture_priority()), QUIET)
    }
    fn send(&mut self, kind: InputKind) -> Outcome {
        let path = if self.fault || !self.controller.shoots() { ShutterPath::Held } else { ShutterPath::FromHalf };
        let shutter = match kind {
            InputKind::Shutter(event) => self.relay.event(event, path),
            InputKind::Lost => self.relay.recover(self.snapshot.shutter),
            _ => [None, None],
        };
        let camera = Camera { settings: &self.settings, focus_area: FocusArea::CENTRE, magnified: self.magnified, clock: self.clock, bank: Some(bank()), store: Store::Kept, stored: &|_| self.stored };
        let command = self.controller.handle(InputEvent { at: Tick(self.now), kind }, Some(&camera), || self.snapshot);
        Outcome { shutter, command }
    }
    fn press(&mut self, key: Key) -> Option<Command> {
        let down = self.send(InputKind::Key(key, KeyChange::Pressed)).command;
        self.now += 10;
        let up = self.send(InputKind::Key(key, KeyChange::Released)).command;
        down.or(up)
    }
    fn turn(&mut self, dial: Dial, direction: Direction, steps: u8) -> Option<Command> {
        self.send(InputKind::Turn { dial, direction, steps: NonZeroU8::new(steps).expect("a step") }).command
    }
    fn view(&self) -> View {
        self.controller.view(Tick(self.now))
    }
    fn focused(&self) -> Option<Tile> {
        match self.view() { View::Control(focus) => Some(focus.tile()), _ => None }
    }
}

/// Entries at the first and the third place.
fn bank() -> Bank {
    let mut names = [None; Bank::CAPACITY];
    names[0] = Some(Short::default().text("One"));
    names[2] = Some(Short::default());
    Bank::new(names, BankSlot::new(0), None)
}

fn exposure(thirds: i8) -> Option<Command> {
    Some(Command::Apply(Editor::Exposure(Stops::from_thirds(thirds).expect("within two stops")), Effect::Alone))
}

#[test]
fn q_opens_the_control_screen_where_it_was_left() {
    let mut bench = Bench::at_a();
    bench.press(Key::Q);
    let first = bench.focused().expect("the Control Screen");
    bench.press(Key::Down);
    let left_on = bench.focused().expect("the Control Screen");
    assert_ne!(first, left_on);
    bench.press(Key::Q);
    assert_eq!(bench.view(), View::LiveView);
    bench.press(Key::Q);
    assert_eq!(bench.focused(), Some(left_on));
}

#[test]
fn at_c_q_and_one_turn_switch_the_bank_entry() {
    let bank = bank();
    let mut bench = Bench::new(Shooting::Custom { bank, exposure: aperture_priority() }, Snapshot { mode: Some(ModePosition::Custom), ..QUIET });
    bench.press(Key::Q);
    let command = bench.turn(Dial::Main, Direction::Right, 1);
    assert_eq!(command, Some(Command::Apply(Editor::Bank(BankSlot::new(2).expect("a place")), Effect::Alone)));
    bench.send(InputKind::Mode(ModePosition::Aperture));
    assert_ne!(bench.focused(), Some(Tile::Bank));
}

#[test]
fn the_dials_keep_their_exposure_roles_in_live_view() {
    let mut bench = Bench::at_a();
    assert_eq!(bench.turn(Dial::Main, Direction::Right, 1), exposure(1));
    assert_eq!(bench.turn(Dial::Main, Direction::Left, 9), exposure(-6));
    assert_eq!(bench.turn(Dial::Sub, Direction::Right, 1), Some(Command::Apply(Editor::Aperture(Aperture::named("F4.5").expect("an aperture")), Effect::Alone)));
    let program = Exposure::Program { shutter: None, aperture: None, compensation: Stops::ZERO };
    let mut bench = Bench::new(Shooting::Dial(program), QUIET);
    assert_eq!(bench.turn(Dial::Sub, Direction::Left, 2), Some(Command::ShiftProgram(-2)));
}

#[test]
fn an_editor_applies_on_ok_only() {
    let mut bench = Bench::at_a();
    bench.press(Key::Right);
    assert_eq!(bench.press(Key::Right), None);
    bench.press(Key::DispBack);
    assert_eq!(bench.view(), View::Control(ControlFocus::Tile(Tile::WhiteBalance)));
    bench.press(Key::MenuOk);
    bench.turn(Dial::Sub, Direction::Right, 2);
    let command = bench.press(Key::MenuOk);
    assert!(matches!(command, Some(Command::Apply(Editor::WhiteBalance(value), Effect::Alone)) if value != WhiteBalance::Auto));
    assert_eq!(bench.view(), View::Control(ControlFocus::Tile(Tile::WhiteBalance)));
}

#[test]
fn a_sensitivity_below_the_range_lowers_the_range() {
    let mut bench = Bench::at_a();
    bench.press(Key::Fn);
    bench.turn(Dial::Main, Direction::Left, 1);
    let command = bench.press(Key::MenuOk);
    let iso = IsoChoice::Fixed(Iso::named("200").expect("an ISO step"));
    assert_eq!(command, Some(Command::Apply(Editor::Sensitivity(iso), Effect::LowersRange(DynamicRange::Dr100))));
}

#[test]
fn a_value_the_mode_sets_stays() {
    let mut bench = Bench::at_a();
    bench.press(Key::Q);
    while bench.focused() != Some(Tile::Shutter) {
        bench.turn(Dial::Sub, Direction::Right, 1);
    }
    assert_eq!(bench.turn(Dial::Main, Direction::Right, 1), None);
    bench.press(Key::MenuOk);
    assert_eq!(bench.view(), View::Control(ControlFocus::Tile(Tile::Shutter)));
}

#[test]
fn a_half_press_closes_everything_and_reaches_root() {
    for keys in [&[Key::Q][..], &[Key::Right], &[Key::Up]] {
        let mut bench = Bench::at_a();
        for key in keys {
            bench.press(*key);
        }
        assert_ne!(bench.view(), View::LiveView);
        let outcome = bench.send(InputKind::Shutter(Shutter::HalfPressed));
        assert_eq!(outcome, Outcome { shutter: [Some(Shutter::HalfPressed), None], command: None });
        assert_eq!(bench.view(), View::LiveView);
    }
}

#[test]
fn holding_q_switches_sunlight_mode_once() {
    let mut bench = Bench::at_a();
    bench.send(InputKind::Key(Key::Q, KeyChange::Pressed));
    assert_eq!(bench.controller.next_poll(Tick(bench.now)), Some(HOLD_TICKS));
    assert_eq!(bench.controller.poll(Tick(bench.now + HOLD_TICKS - 1)), None);
    bench.now += HOLD_TICKS;
    assert_eq!(bench.controller.poll(Tick(bench.now)), Some(Command::ToggleSunlight));
    assert_eq!(bench.controller.poll(Tick(bench.now)), None);
    assert_eq!(bench.send(InputKind::Key(Key::Q, KeyChange::Released)).command, None);
    assert_eq!(bench.view(), View::LiveView);
}

#[test]
fn a_press_opens_the_menu_and_its_rows_change_on_a_turn_or_on_ok() {
    let mut bench = Bench::at_a();
    bench.stored = image_size::LARGE;
    bench.press(Key::MenuOk);
    while bench.view() != View::Menu(MenuFocus::Group(Group::Image)) {
        bench.turn(Dial::Sub, Direction::Right, 1);
    }
    bench.press(Key::MenuOk);
    assert_eq!(bench.view(), View::Menu(MenuFocus::Line(Line::Setting(Row::ImageSize))));
    let smaller = Some(Command::Set(Row::ImageSize, image_size::MEDIUM));
    assert_eq!(bench.turn(Dial::Main, Direction::Right, 1), None, "L is the largest");
    assert_eq!(bench.turn(Dial::Main, Direction::Left, 1), smaller);
    bench.press(Key::MenuOk);
    assert_eq!(bench.press(Key::Left), None);
    bench.press(Key::DispBack);
    assert_eq!(bench.view(), View::Menu(MenuFocus::Line(Line::Setting(Row::ImageSize))));
    bench.press(Key::MenuOk);
    bench.press(Key::Left);
    assert_eq!(bench.press(Key::MenuOk), smaller);
    bench.press(Key::DispBack);
    bench.press(Key::DispBack);
    assert_eq!(bench.view(), View::LiveView);
    bench.press(Key::MenuOk);
    assert_eq!(bench.view(), View::Menu(MenuFocus::Group(Group::Image)));
}

#[test]
fn the_clock_is_set_on_ok_and_a_day_too_many_becomes_the_month_s_last() {
    let mut bench = Bench::at_a();
    bench.clock = DateTime::new(27, 1, 31, 23, 59, 42);
    bench.press(Key::MenuOk);
    while bench.view() != View::Menu(MenuFocus::Group(Group::Camera)) {
        bench.turn(Dial::Sub, Direction::Right, 1);
    }
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    bench.turn(Dial::Main, Direction::Right, 1);
    bench.press(Key::Right);
    bench.press(Key::Up);
    assert_eq!(bench.press(Key::MenuOk), Some(Command::SetClock(DateTime::new(28, 2, 29, 23, 59, 0).expect("a leap day"))));
    assert_eq!(bench.view(), View::Menu(MenuFocus::Line(Line::Clock)));
    bench.press(Key::MenuOk);
    bench.turn(Dial::Sub, Direction::Right, 9);
    bench.turn(Dial::Main, Direction::Right, 1);
    assert_eq!(bench.press(Key::MenuOk), Some(Command::SetClock(DateTime::new(27, 1, 31, 23, 0, 0).expect("a time"))));
}

#[test]
fn an_empty_place_of_the_bank_can_only_be_filled() {
    let mut bench = Bench::at_a();
    let place = |index| BankSlot::new(index).expect("a place");
    bench.press(Key::MenuOk);
    while bench.view() != View::Menu(MenuFocus::Group(Group::Camera)) {
        bench.turn(Dial::Sub, Direction::Right, 1);
    }
    for key in [Key::MenuOk, Key::Down, Key::MenuOk] {
        bench.press(key);
    }
    assert_eq!(bench.view(), View::Menu(MenuFocus::Bank(place(0))));
    bench.press(Key::MenuOk);
    bench.turn(Dial::Main, Direction::Right, 9);
    assert_eq!(bench.press(Key::MenuOk), Some(Command::ChangeBank(place(0), BankAction::Clear)));
    bench.press(Key::Down);
    bench.press(Key::MenuOk);
    bench.turn(Dial::Main, Direction::Right, 9);
    assert_eq!(bench.press(Key::MenuOk), None, "a name first");
    assert_eq!(bench.press(Key::MenuOk), Some(Command::SaveEntry(place(1), EntryName::BLANK)));
    assert_eq!(bench.view(), View::Menu(MenuFocus::Bank(place(1))));
}

#[test]
fn a_set_is_saved_under_the_name_that_was_turned_in() {
    let mut bench = Bench::at_a();
    bench.press(Key::MenuOk);
    while bench.view() != View::Menu(MenuFocus::Group(Group::Camera)) {
        bench.turn(Dial::Sub, Direction::Right, 1);
    }
    for key in [Key::MenuOk, Key::Down, Key::MenuOk, Key::Down, Key::MenuOk, Key::MenuOk] {
        bench.press(key);
    }
    bench.turn(Dial::Main, Direction::Right, 1);
    bench.press(Key::Right);
    bench.press(Key::Up);
    bench.press(Key::Up);
    bench.turn(Dial::Sub, Direction::Right, 1);
    bench.press(Key::Down);
    let Some(Command::SaveEntry(slot, name)) = bench.press(Key::MenuOk) else { panic!("a save") };
    assert_eq!((slot.index(), name.letters()), (1, &b"AB."[..]));
}

#[test]
fn a_push_of_the_sub_dial_magnifies_in_manual_focus_only_and_any_key_ends_it() {
    let mut bench = Bench::at_a();
    assert_eq!(bench.press(Key::SubDial), None);
    bench.settings.focus = FocusMode::Manual;
    assert_eq!(bench.press(Key::SubDial), Some(Command::Magnify));
    bench.magnified = true;
    assert_eq!(bench.turn(Dial::Main, Direction::Right, 1), exposure(1));
    assert_eq!(bench.press(Key::MenuOk), Some(Command::Magnify));
    assert_eq!(bench.view(), View::LiveView);
}

#[test]
fn releasing_menu_after_two_seconds_opens_stocks_menu_once() {
    let mut bench = Bench::at_a();
    bench.send(InputKind::Key(Key::MenuOk, KeyChange::Pressed));
    bench.now += 200;
    assert_eq!(bench.controller.poll(Tick(bench.now)), None);
    assert_eq!(bench.send(InputKind::Key(Key::MenuOk, KeyChange::Released)).command, Some(Command::OpenMenu));
    assert_eq!(bench.send(InputKind::Key(Key::MenuOk, KeyChange::Released)).command, None);
    assert_eq!(bench.view(), View::LiveView);
}

#[test]
fn a_short_menu_press_stays_short_if_settings_or_the_release_arrive_late() {
    for duration in [0, 199] {
        let mut bench = Bench::at_a();
        let down = InputEvent { at: Tick(bench.now), kind: InputKind::Key(Key::MenuOk, KeyChange::Pressed) };
        bench.controller.handle(down, None, || bench.snapshot);
        assert_eq!(bench.controller.poll(Tick(bench.now + 250)), None);
        bench.now += duration;
        assert_eq!(bench.send(InputKind::Key(Key::MenuOk, KeyChange::Released)).command, None);
        assert!(matches!(bench.view(), View::Menu(MenuFocus::Group(_))));
    }
}

#[test]
fn a_late_release_event_is_still_a_hold() {
    let mut bench = Bench::at_a();
    bench.press(Key::Q);
    for key in [Key::DispBack, Key::Q] {
        let before = bench.view();
        bench.send(InputKind::Key(key, KeyChange::Pressed));
        bench.now += HOLD_TICKS;
        assert_eq!(bench.send(InputKind::Key(key, KeyChange::Released)).command, None);
        assert_eq!(bench.view(), before);
    }
}

#[test]
fn a_key_down_at_start_does_nothing_until_pressed_again() {
    let mut bench = Bench::new(Shooting::Dial(aperture_priority()), Snapshot { keys: QUIET.keys.with(Key::Fn).with(Key::Up), ..QUIET });
    for key in [Key::Fn, Key::Up] {
        bench.send(InputKind::Key(key, KeyChange::Repeated));
        bench.send(InputKind::Key(key, KeyChange::Released));
        assert_eq!(bench.view(), View::LiveView);
    }
    bench.press(Key::Up);
    assert!(matches!(bench.view(), View::FocusArea(_)));
}

#[test]
fn an_unknown_dial_shows_a_notice_after_a_second() {
    let mut bench = Bench::new(Shooting::Dial(aperture_priority()), Snapshot { mode: None, ..QUIET });
    assert_eq!(bench.view(), View::Waiting);
    assert_eq!(bench.controller.next_poll(Tick(bench.now)), Some(DIAL_TICKS));
    bench.now += DIAL_TICKS;
    assert_eq!(bench.view(), View::DialUnknown);
    assert_eq!(bench.send(InputKind::Shutter(Shutter::HalfPressed)), Outcome { shutter: [None, None], command: None });
    bench.send(InputKind::Shutter(Shutter::HalfReleased));
    bench.send(InputKind::Mode(ModePosition::Aperture));
    assert_eq!(bench.view(), View::LiveView);
}

#[test]
fn an_excluded_position_and_a_fault_take_no_picture() {
    let press = [Shutter::HalfPressed, Shutter::FullPressed, Shutter::FullReleased, Shutter::HalfReleased];
    let mut bench = Bench::at_a();
    bench.send(InputKind::Mode(ModePosition::Sport));
    assert_eq!(bench.view(), View::NotInThisVersion(ExcludedPosition::Sport));
    bench.press(Key::Q);
    assert_eq!(bench.view(), View::NotInThisVersion(ExcludedPosition::Sport));
    for event in press {
        assert_eq!(bench.send(InputKind::Shutter(event)).shutter, [None, None]);
    }
    let mut bench = Bench::at_a();
    bench.fault = true;
    for event in press {
        assert_eq!(bench.send(InputKind::Shutter(event)).shutter, [None, None]);
    }
}

#[test]
fn a_press_that_began_blocked_takes_no_picture_when_the_block_ends() {
    let mut bench = Bench::at_a();
    bench.fault = true;
    bench.send(InputKind::Shutter(Shutter::HalfPressed));
    bench.fault = false;
    assert_eq!(bench.send(InputKind::Shutter(Shutter::FullPressed)).shutter, [None, None]);
}

/// Root as far as the shutter button goes.
#[derive(Default)]
struct Root {
    half: bool,
    full: bool,
    pictures: u32,
}

impl Root {
    fn take(&mut self, commands: ShutterCommands) {
        for command in commands.into_iter().flatten() {
            match command {
                Shutter::HalfPressed => {
                    assert!(!self.half, "a second half press");
                    self.half = true;
                }
                Shutter::FullPressed => {
                    assert!(self.half && !self.full, "a full press out of order");
                    self.full = true;
                    self.pictures += 1;
                }
                Shutter::FullReleased => {
                    assert!(self.full, "a full release that is not due");
                    self.full = false;
                }
                Shutter::HalfReleased => {
                    assert!(!self.full, "a half release under a full press");
                    self.half = false;
                }
            }
        }
    }
}

/// Drops every run of events from a half press and from a full press, tells the controller so after the run, and lets
/// the rest arrive.
#[test]
fn no_lost_event_leaves_root_measuring_or_takes_a_picture() {
    use ShutterStage::{Full, Half, Released};
    let half = [(Shutter::HalfPressed, Half), (Shutter::HalfReleased, Released)];
    let full = [(Shutter::HalfPressed, Half), (Shutter::FullPressed, Full), (Shutter::FullReleased, Half), (Shutter::HalfReleased, Released)];
    for press in [&half[..], &full] {
        for from in 0..=press.len() {
            for to in from..=press.len() {
                let mut bench = Bench::at_a();
                let mut root = Root::default();
                for (event, _) in &press[..from] {
                    root.take(bench.send(InputKind::Shutter(*event)).shutter);
                }
                let before = root.pictures;
                bench.snapshot.shutter = if to == 0 { Released } else { press[to - 1].1 };
                let recovered = bench.send(InputKind::Lost).shutter;
                assert_eq!(bench.snapshot.shutter == Released, recovered.contains(&Some(Shutter::HalfReleased)), "{from}..{to}");
                root.take(recovered);
                assert_eq!(root.pictures, before, "{from}..{to}");
                for (event, _) in &press[to..] {
                    root.take(bench.send(InputKind::Shutter(*event)).shutter);
                }
                assert!(!root.half && !root.full, "{from}..{to}");
                let later = root.pictures;
                for (event, _) in full {
                    root.take(bench.send(InputKind::Shutter(event)).shutter);
                }
                assert_eq!(root.pictures, later + 1, "{from}..{to}: the next press works");
            }
        }
    }
}

#[test]
fn the_focus_area_moves_sizes_centres_and_is_set_on_ok() {
    let mut bench = Bench::at_a();
    bench.press(Key::Up);
    for _ in 0..10 {
        bench.press(Key::Left);
    }
    bench.turn(Dial::Sub, Direction::Right, 1);
    let corner = FocusArea::new(0, 3, AreaSize::Percent125).expect("a cell");
    assert_eq!(bench.view(), View::FocusArea(corner));
    bench.press(Key::DispBack);
    assert_eq!(bench.press(Key::MenuOk), Some(Command::SetFocusArea(FocusArea::CENTRE.sized(AreaSize::Percent125))));
    assert_eq!(bench.view(), View::LiveView);
}

#[test]
fn play_opens_playback_from_every_shooting_screen() {
    for keys in [&[][..], &[Key::Q], &[Key::Right], &[Key::Up]] {
        let mut bench = Bench::at_a();
        for key in keys {
            bench.press(*key);
        }
        assert_eq!(bench.press(Key::Play), Some(Command::OpenPlayback));
    }
}

#[test]
fn the_sub_dial_goes_from_a_hundred_pictures_to_the_magnified_one_and_back() {
    let turn = |direction| InputKind::Turn { dial: Dial::Sub, direction, steps: NonZeroU8::MIN };
    let page = |size| PlayerDisplay::Page(ui_screens::Page { size, first: 0, failed: [0; 4] });
    let playing = |display, level| Playing {
        display,
        file: PictureFile::default(),
        place: 0,
        count: 200,
        zoom: Zoom { level, levels: 3, moves: [1; 4] },
        exposed: Exposed::default(),
        histogram: None,
        erase: None,
    };
    let mut controls = PlaybackControls::default();
    let mut on = |display, level, input| controls.handle(input, &playing(display, level), false);
    let (nine, hundred) = (page(PageSize::Nine), page(PageSize::Hundred));
    use PlayerCommand::*;
    assert_eq!(on(hundred, 0, turn(Direction::Left)), None);
    assert_eq!(on(hundred, 0, turn(Direction::Right)), Some(Page(PageSize::Nine, 0)));
    assert_eq!(on(nine, 0, turn(Direction::Right)), Some(Single));
    assert_eq!(on(PlayerDisplay::Photo, 0, turn(Direction::Right)), Some(ZoomIn));
    assert_eq!(on(PlayerDisplay::Photo, 1, turn(Direction::Left)), Some(ZoomOut));
    assert_eq!(on(PlayerDisplay::Photo, 0, turn(Direction::Left)), Some(Page(PageSize::Nine, 0)));
    assert_eq!(on(nine, 0, turn(Direction::Left)), Some(Page(PageSize::Hundred, 0)));
    let down = InputKind::Key(Key::Down, KeyChange::Repeated);
    assert_eq!(on(hundred, 0, down), Some(Page(PageSize::Hundred, 10)));
    assert_eq!(on(PlayerDisplay::Photo, 1, down), Some(Move(Toward::Down)));
    assert_eq!(on(PlayerDisplay::Photo, 0, InputKind::Key(Key::MenuOk, KeyChange::Pressed)), None, "this player cannot erase");
    assert_eq!(controls.dialog, PlaybackDialog::None);
}

#[test]
fn a_correction_goes_to_the_lens_in_use_and_only_lenses_5_and_6_take_a_focal_length() {
    let mut bench = Bench::at_a();
    bench.stored = StoredCode(50);
    bench.press(Key::MenuOk);
    while bench.view() != View::Menu(MenuFocus::Group(Group::Lens)) {
        bench.turn(Dial::Sub, Direction::Right, 1);
    }
    bench.press(Key::MenuOk);
    bench.turn(Dial::Sub, Direction::Right, 2);
    bench.press(Key::MenuOk);
    bench.turn(Dial::Main, Direction::Right, 1);
    bench.press(Key::Left);
    assert_eq!(bench.press(Key::MenuOk), Some(Command::SetFocalLength(FocalLength::new(59))));
    bench.settings.adapter = AdapterLens::Two;
    bench.press(Key::MenuOk);
    assert_eq!(bench.view(), View::Menu(MenuFocus::Line(Line::FocalLength)), "lens 2 has a fixed length");

    let of = Shifted::Corner(Corner::BottomRight);
    let owners = [AdapterLens::One, AdapterLens::Two, AdapterLens::Six].map(|adapter| {
        let settings = Settings { adapter, ..bench.settings };
        ColorShift::default().moved(1, -9).changes(of, &settings).map(|change| (change.property.0, change.code.0))
    });
    assert_eq!(owners, [[(0x72, 8), (0x73, 18)], [(0x7a, 8), (0x7b, 18)], [(0x9a, 8), (0x9b, 18)]]);
}
