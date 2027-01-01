use core::num::NonZeroU8;
use input::*;
use settings_table::{wb_shift_shade_blue, wb_shift_shade_red, PropertyId, StoredCode, SETTINGS};
use std::collections::HashMap;
use ui_commit::{Display, FrameCount};
use ui_control::PlayerCommand;
use ui_drawing::{BufferIndex, DisplayList, Pixel, Renderer, Surface, PANEL_PIXELS};
use ui_screens::*;
use ui_session::*;

type Pixels = Box<[Pixel; PANEL_PIXELS]>;

fn blank() -> Pixels {
    vec![Pixel::CLEAR; PANEL_PIXELS].into_boxed_slice().try_into().expect("the panel's size")
}
fn picture(screen: &Screen) -> Pixels {
    let mut list = DisplayList::new();
    screen.lay_out(&mut list);
    let mut pixels = blank();
    Renderer::new().draw(BufferIndex::First, &mut Surface::new(&mut pixels), &list);
    pixels
}

/// A camera whose application task carries out a request at once, and whose display switches at every frame.
struct Camera {
    properties: HashMap<u16, StoredCode>,
    mode: ModePosition,
    stock: StockScreen,
    burst_stays: bool,
    shift: i8,
    screens: Screens,
    focus_rectangle: bool,
    fault: Option<Fault>,
    clock: Option<DateTime>,
    distance: Option<DistanceMarks>,
    bank: Option<Bank>,
    restart_needed: Option<RestartReason>,
    playing: Option<Playing>,
    losses: Option<Losses>,
    saving: bool,
    unsaved: bool,
    name: EntryName,
    saved: Option<(BankSlot, EntryName)>,
    next_shot: NextShot,
    ready: bool,
    takes_pictures: bool,
    not_kept: Option<NotKept>,
    refuses_to_keep: bool,
    asked_to_keep: u32,
    told: Vec<PlayerCommand>,
    failed_white_balance: Option<WhiteBalanceStep>,
    stock_draws: u32,
    buffers: [Pixels; 2],
    front: BufferIndex,
    asked: BufferIndex,
    on_show: BufferIndex,
    frames: u32,
    locked: bool,
}

const DRIVE: u16 = 0x1b1;
const AUTO_FLASH: u16 = 0x1ef;
/// 1 is S and 3 is P.
const CUSTOM_PROGRAM: u16 = 0xe9;
const IMAGE_SIZE: u16 = 0xf6;
const ASPECT: u16 = 0xf9;
const WHITE_BALANCE: u16 = 0xed;
const SHUTTER_PRIORITY: u16 = 0x1ce;

fn bank(current: BankSlot) -> Bank {
    let mut names = [None; Bank::CAPACITY];
    names[0] = Some(ui_drawing::Short::default());
    names[3] = Some(ui_drawing::Short::default());
    Bank::new(names, Some(current), None)
}

impl Camera {
    fn new(mode: ModePosition) -> Self {
        Self {
            properties: SETTINGS.iter().map(|setting| (setting.id.0, setting.default.unwrap_or(StoredCode(1)))).chain([(AUTO_FLASH, StoredCode(0)), (CUSTOM_PROGRAM, StoredCode(1))]).collect(),
            mode,
            stock: StockScreen::Shooting,
            burst_stays: false,
            shift: 0,
            screens: Screens::default(),
            focus_rectangle: true,
            fault: None,
            distance: None,
            bank: None,
            restart_needed: None,
            playing: None,
            losses: None,
            saving: false,
            unsaved: false,
            name: EntryName::BLANK,
            saved: None,
            next_shot: NextShot(0),
            ready: true,
            takes_pictures: true,
            not_kept: None,
            refuses_to_keep: false,
            asked_to_keep: 0,
            told: Vec::new(),
            failed_white_balance: None,
            clock: DateTime::new(26, 12, 30, 21, 45, 10),
            stock_draws: 0,
            buffers: [blank(), blank()],
            front: BufferIndex::First,
            asked: BufferIndex::First,
            on_show: BufferIndex::First,
            frames: 0,
            locked: false,
        }
    }
    fn live_view(&self) -> Pixels {
        let mode = match self.mode {
            ModePosition::Program => ExposureMode::Program,
            ModePosition::Shutter => ExposureMode::ShutterPriority,
            _ => panic!("not in these tests"),
        };
        let settings = Settings::read(mode, self.live(), |property| self.property(property)).expect("readable settings");
        picture(&Screen::LiveView(LiveView {
            shooting: settings.shooting,
            gain: settings.gain,
            battery: Battery::Full,
            not_kept: None,
            shutter: ShutterRelease::Free, marks: LiveMarks::Values, guidelines: Guidelines::ThreeByThree,
            readiness: Readiness::Ready {
                frames: FramesLeft(512),
                film: settings.film,
                focus: Focus::Auto { area: FocusArea::CENTRE, state: FocusState::Idle },
            },
        }))
    }
    fn panel(&self) -> &Pixels {
        &self.buffers[self.on_show as usize]
    }
}

impl Display for Camera {
    fn lock(&mut self) {
        assert!(!self.locked, "the task would wait for itself");
        self.locked = true;
    }
    fn unlock(&mut self) {
        self.locked = false;
    }
    fn set_owned(&mut self, _: bool) {}
    fn front(&self) -> BufferIndex {
        self.front
    }
    fn set_front(&mut self, buffer: BufferIndex) {
        self.front = buffer;
    }
    fn surface(&mut self, buffer: BufferIndex) -> Surface<'_> {
        Surface::new(&mut self.buffers[buffer as usize])
    }
    fn hand_off(&mut self, buffer: BufferIndex) {
        self.asked = buffer;
    }
    fn watch_frame(&mut self) {}
    fn frames(&self) -> FrameCount {
        FrameCount(self.frames)
    }
    fn take_drawn_over(&mut self) -> bool {
        false
    }
    fn scanned(&self) -> Option<BufferIndex> {
        Some(self.on_show)
    }
}

impl Body for Camera {
    fn display(&mut self) -> &mut impl Display {
        self
    }
    fn is_ready(&self) -> bool {
        self.ready
    }
    fn stock_screen(&self) -> StockScreen {
        self.stock
    }
    fn mode(&self) -> Option<ModePosition> {
        Some(self.mode)
    }
    fn property(&self, property: PropertyId) -> StoredCode {
        self.properties[&property.0]
    }
    fn clock(&self) -> Option<DateTime> {
        self.clock
    }
    fn live(&self) -> LiveExposure {
        LiveExposure { shutter: 6000, aperture: 560, deviation: 0, sensitivity: 400, fixed_iso: 0, film: 0, scene: 0, flash: Lever::Raised }
    }
    fn bank(&self) -> Option<Bank> {
        self.bank
    }
    fn playing(&self) -> Option<Playing> {
        self.playing
    }
    fn takes_pictures(&self) -> bool {
        self.takes_pictures
    }
    fn next_shot(&self) -> NextShot {
        self.next_shot
    }
    fn has_unsaved_pictures(&self) -> bool {
        self.saving || self.unsaved
    }
    fn is_saving(&self) -> bool {
        self.saving
    }
    fn losses(&self) -> Option<Losses> {
        self.losses
    }
    fn distance(&self) -> Option<DistanceMarks> {
        self.distance
    }
    fn frames_left(&self, _: usize) -> u32 {
        512
    }
    fn battery(&self) -> BatteryFlags {
        BatteryFlags(0)
    }
    fn restart_needed(&self) -> Option<RestartReason> {
        self.restart_needed
    }
    fn fault(&self) -> Option<Fault> {
        self.fault
    }
    fn failed_white_balance(&self) -> Option<WhiteBalanceStep> {
        self.failed_white_balance
    }
    fn not_kept(&self) -> Option<NotKept> {
        self.not_kept
    }
    fn refused_to_keep(&self) -> bool {
        self.refuses_to_keep
    }
    fn request(&mut self, request: Request) {
        match Request::from_words(request.words()).expect("a request survives its words") {
            Request::Commit(change) if change.property.0 == DRIVE && self.burst_stays => {}
            Request::Commit(change) => {
                self.properties.insert(change.property.0, change.code);
            }
            Request::SetShutter(code) => {
                assert!(self.mode == ModePosition::Shutter, "stock keeps one code for each of S and M");
                self.properties.insert(SHUTTER_PRIORITY, code);
            }
            Request::StepAperture(_) => panic!("no lens is attached"),
            Request::ShiftProgram(steps) => self.shift += steps,
            Request::SetFocusArea(area) => {
                for change in area.stored() {
                    self.properties.insert(change.property.0, change.code);
                }
            }
            Request::SetPictureShape(size, aspect) => {
                self.focus_rectangle = true;
                self.properties.insert(IMAGE_SIZE, size.code());
                self.properties.insert(ASPECT, aspect.code());
            }
            Request::SetClock(time) => self.clock = Some(time),
            Request::UseEntry(slot) => {
                self.bank = self.bank.map(|_| bank(slot));
                self.properties.insert(CUSTOM_PROGRAM, StoredCode(if slot.index() == 0 { 1 } else { 3 }));
            }
            Request::NameEntry(part) => self.name = self.name.with(part),
            Request::ChangeBank(slot, BankAction::Save) => self.saved = Some((slot, self.name)),
            Request::ChangeBank(..) => {}
            Request::KeepSettings => self.asked_to_keep += 1,
            Request::OpenPlayback => self.stock = StockScreen::Other,
            Request::OpenMenu => self.stock = StockScreen::Other,
            Request::Player(command) => self.told.push(command),
            Request::PushSubDial => {
                self.stock = if self.stock == StockScreen::Magnified { StockScreen::Shooting } else { StockScreen::Magnified };
            }
            Request::OpenWhiteBalances => self.stock = StockScreen::WhiteBalances,
            Request::PressOk => {
                assert_eq!(self.stock, StockScreen::WhiteBalances);
                self.stock = StockScreen::WhiteBalance(WhiteBalanceStep::Aiming);
            }
        }
    }
    fn set_screens(&mut self, screens: Screens) {
        self.screens = screens;
    }
    fn switch_focus_rectangle(&mut self, on: bool) {
        self.focus_rectangle = on;
    }
    fn draw_stock(&mut self) {
        assert!(!self.locked, "stock would wait for the lock");
        self.stock_draws += 1;
    }
}

struct Bench {
    session: Session,
    camera: Camera,
    now: Tick,
}

impl Bench {
    fn new(mode: ModePosition) -> Self {
        let mut bench = Self { session: Session::new(), camera: Camera::new(mode), now: Tick(5000) };
        bench.settle();
        bench
    }
    fn settle(&mut self) {
        for _ in 0..8 {
            self.session.refresh(&mut self.camera, self.now);
            self.camera.on_show = self.camera.asked;
            self.camera.frames += 1;
            self.now.0 += 1;
        }
    }
    fn send(&mut self, kind: InputKind) {
        self.session.handle(&mut self.camera, InputEvent { at: self.now, kind });
        self.settle();
    }
    fn press(&mut self, key: Key) {
        self.send(InputKind::Key(key, KeyChange::Pressed));
        self.send(InputKind::Key(key, KeyChange::Released));
    }
}

#[test]
fn live_view_belongs_to_the_interface_and_playback_to_stock() {
    let mut bench = Bench::new(ModePosition::Program);
    assert!(bench.camera.panel() == &bench.camera.live_view());
    assert_eq!(bench.camera.screens, Screens::Ours { shoots: true });
    assert!(!bench.camera.focus_rectangle);
    bench.press(Key::Play);
    assert_eq!(bench.camera.screens, Screens::default());
    assert!(!bench.camera.focus_rectangle, "the frame would lie over the picture");
    assert_eq!(bench.camera.stock_draws, 1);
    bench.camera.stock = StockScreen::Shooting;
    bench.settle();
    assert!(bench.camera.panel() == &bench.camera.live_view());
}

#[test]
fn stock_draws_nothing_on_the_way_to_a_photo_and_back() {
    let mut bench = Bench::new(ModePosition::Program);
    bench.press(Key::DispBack);
    bench.press(Key::DispBack);
    let shown = bench.camera.panel().clone();
    assert!(shown != bench.camera.live_view(), "DISP/BACK chose other marks");
    bench.camera.stock = StockScreen::Changing;
    bench.camera.ready = false;
    bench.settle();
    assert_eq!(bench.camera.screens, Screens::default(), "stock has the controls");
    bench.camera.stock = StockScreen::Shooting;
    bench.settle();
    bench.camera.ready = true;
    bench.settle();
    assert_eq!(bench.camera.stock_draws, 0);
    assert_eq!(bench.camera.screens, OURS);
    assert!(bench.camera.panel() == &shown, "the marks stay as chosen");
}

#[test]
fn an_image_that_takes_no_pictures_holds_the_shutter_and_says_so() {
    let mut bench = Bench::new(ModePosition::Program);
    let free = bench.camera.panel().clone();
    bench.camera.takes_pictures = false;
    bench.settle();
    assert_eq!(bench.camera.screens, Screens::Ours { shoots: false });
    assert!(bench.camera.panel() != &free);
}

#[test]
fn a_display_that_stays_away_goes_back_to_stock() {
    for (stock, ready) in [(StockScreen::Shooting, false), (StockScreen::Changing, true)] {
        let mut bench = Bench::new(ModePosition::Program);
        bench.camera.stock = stock;
        bench.camera.ready = ready;
        for _ in 0..100 {
            bench.settle();
        }
        assert_eq!(bench.camera.stock_draws, 1, "{stock:?}");
    }
}

#[test]
fn a_half_press_keeps_the_screen_and_shows_the_camera_s_focus_frame() {
    let mut bench = Bench::new(ModePosition::Program);
    let idle = bench.camera.live_view();
    bench.send(InputKind::Shutter(Shutter::HalfPressed));
    // Stock switches its frame on with each of these screens.
    bench.camera.stock = StockScreen::HalfPressed;
    bench.camera.focus_rectangle = true;
    bench.settle();
    assert_eq!(bench.camera.screens, OURS);
    assert!(bench.camera.focus_rectangle);
    assert!(bench.camera.panel() != &idle, "two focus frames");
    assert_eq!(bench.camera.stock_draws, 0);
    bench.send(InputKind::Shutter(Shutter::HalfReleased));
    bench.camera.stock = StockScreen::Shooting;
    bench.camera.focus_rectangle = true;
    bench.settle();
    assert!(!bench.camera.focus_rectangle);
    assert!(bench.camera.panel() == &idle);
}

#[test]
fn auto_shows_the_chosen_exposure_only_while_the_button_is_held() {
    let mut bench = Bench::new(ModePosition::Auto);
    bench.settle();
    let idle = bench.camera.panel().clone();
    let mut seen = |stock| {
        bench.camera.stock = stock;
        bench.settle();
        bench.camera.panel().clone()
    };
    let focusing = seen(StockScreen::Focusing);
    assert!(seen(StockScreen::HalfPressed) != focusing, "no exposure after metering");
    assert!(seen(StockScreen::Shooting) == idle, "an old exposure stays");
}

#[test]
fn c_takes_no_picture_and_says_so_until_the_bank_has_an_entry() {
    let mut bench = Bench::new(ModePosition::Custom);
    let notice = picture(&Screen::NoSettingsAtC);
    assert!(bench.camera.panel() == &notice);
    assert_eq!(bench.camera.screens, NOTICE);
    bench.camera.bank = Some(Bank::new([None; Bank::CAPACITY], None, None));
    bench.settle();
    assert!(bench.camera.panel() == &notice);
    assert_eq!(bench.camera.screens, NOTICE);
    bench.camera.bank = Some(bank(BankSlot::new(0).expect("a place")));
    bench.settle();
    assert_eq!(bench.camera.screens, OURS);
    let first = bench.camera.panel().clone();
    bench.press(Key::Q);
    bench.send(InputKind::Turn { dial: Dial::Main, direction: Direction::Right, steps: NonZeroU8::new(1).expect("a step") });
    bench.press(Key::Q);
    assert_eq!(bench.camera.bank.map(|bank| bank.current()), BankSlot::new(3));
    assert!(bench.camera.panel() != &first);
}

#[test]
fn a_custom_white_balance_is_measured_under_our_screen_and_a_failure_is_shown() {
    let mut bench = Bench::new(ModePosition::Program);
    let idle = bench.camera.live_view();
    let shown = |step| picture(&Screen::WhiteBalance(step));
    for key in [Key::Right, Key::Right, Key::MenuOk] {
        bench.press(key);
    }
    assert_eq!(bench.camera.properties[&WHITE_BALANCE], WhiteBalance::Custom.code());
    assert!(bench.camera.panel() == &shown(WhiteBalanceStep::Aiming));
    assert_eq!((bench.camera.screens, bench.camera.stock_draws), (STOCK, 0));
    bench.camera.stock = StockScreen::Shooting;
    bench.camera.failed_white_balance = Some(WhiteBalanceStep::TooDark);
    bench.settle();
    assert!(bench.camera.panel() == &shown(WhiteBalanceStep::TooDark));
    bench.camera.failed_white_balance = None;
    bench.settle();
    assert_eq!(bench.camera.screens, OURS);
    assert!(bench.camera.panel() == &idle);
}

const PLAYING: Playing = Playing {
    display: PlayerDisplay::Photo,
    file: PictureFile { folder: 963, number: 3095, jpeg: true, raw: false },
    place: 2,
    count: 3,
    zoom: Zoom { level: 0, levels: 4, moves: [0; 4] },
    exposed: Exposed { shutter: None, aperture: None, iso: None, compensation: None, date: None, time: None },
    histogram: None,
    erase: Some(Erase { stage: EraseStage::None, wanted: 0, erased: 0, protected: 0, pair: false }),
};

fn marks(playing: Playing, dialog: PlaybackDialog) -> Pixels {
    picture(&Screen::Playback(PlaybackScreen { playing, overlay: PlaybackOverlay::Details, dialog, saving: false }))
}

#[test]
fn playback_shows_our_marks_with_the_player_and_live_view_comes_back() {
    let mut bench = Bench::new(ModePosition::Program);
    let live = bench.camera.panel().clone();
    bench.camera.playing = Some(PLAYING);
    bench.press(Key::Play);
    bench.camera.stock = StockScreen::Playback;
    bench.settle();
    assert_eq!(bench.camera.screens, Screens::Playback);
    assert!(bench.camera.panel() == &marks(PLAYING, PlaybackDialog::None));
    assert_eq!(bench.camera.told, [PlayerCommand::Details(false)]);
    bench.press(Key::Left);
    assert_eq!(bench.camera.told.last(), Some(&PlayerCommand::Step(-1)));
    bench.camera.stock = StockScreen::Shooting;
    bench.settle();
    assert!(bench.camera.panel() == &live);
    assert_eq!(bench.camera.screens, OURS);
}

#[test]
fn nothing_is_erased_before_the_player_asks_and_leaving_waits_for_the_end() {
    let mut bench = Bench::new(ModePosition::Program);
    let at = |stage| Some(Playing { erase: Some(Erase { stage, wanted: 1, erased: 0, protected: 0, pair: false }), ..PLAYING });
    bench.camera.playing = Some(PLAYING);
    bench.camera.stock = StockScreen::Playback;
    bench.settle();
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    let erase = PlayerCommand::Erase(PlaybackAction::ErasePicture);
    assert_eq!(bench.camera.told.last(), Some(&erase));
    bench.camera.playing = at(EraseStage::Checking);
    bench.press(Key::Right);
    bench.press(Key::MenuOk);
    assert_eq!(bench.camera.told.last(), Some(&erase));
    bench.camera.playing = at(EraseStage::Asking(EraseQuestion::Pictures));
    bench.press(Key::MenuOk);
    assert_eq!(bench.camera.told.last(), Some(&PlayerCommand::Details(false)), "KEEP has the focus");
    bench.camera.playing = Some(PLAYING);
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    bench.camera.playing = at(EraseStage::Asking(EraseQuestion::Pictures));
    bench.press(Key::Right);
    bench.press(Key::MenuOk);
    assert_eq!(bench.camera.told.last(), Some(&PlayerCommand::EraseConfirmed));
    bench.camera.playing = at(EraseStage::Working);
    bench.settle();
    assert_eq!(bench.camera.screens, Screens::Locked);
    bench.press(Key::DispBack);
    assert_eq!(bench.camera.told.last(), Some(&PlayerCommand::StopErasing));
    bench.camera.playing = at(EraseStage::Done);
    bench.settle();
    assert_eq!(bench.camera.screens, Screens::Playback);
}

#[test]
fn a_card_gets_settings_only_after_a_yes_and_can_be_asked_again_after_a_refusal() {
    let mut bench = Bench::new(ModePosition::Program);
    bench.camera.not_kept = Some(NotKept::NotAgreed);
    bench.press(Key::MenuOk);
    for key in [Key::Down, Key::Right, Key::Right, Key::Right, Key::MenuOk, Key::Down, Key::Down] {
        bench.press(key);
    }
    let not_yet = bench.camera.panel().clone();
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    assert_eq!(bench.camera.asked_to_keep, 0, "NO has the focus");
    assert!(bench.camera.panel() == &not_yet);
    let agree = |bench: &mut Bench| {
        for key in [Key::MenuOk, Key::Right, Key::MenuOk] {
            bench.press(key);
        }
    };
    agree(&mut bench);
    assert_eq!(bench.camera.asked_to_keep, 1);
    let saving = bench.camera.panel().clone();
    assert!(saving != not_yet);
    agree(&mut bench);
    assert_eq!(bench.camera.asked_to_keep, 1, "one wish at a time");
    bench.camera.refuses_to_keep = true;
    bench.settle();
    assert!(bench.camera.panel() == &not_yet);
    bench.camera.refuses_to_keep = false;
    bench.now.0 += 2000;
    bench.settle();
    assert!(bench.camera.panel() == &not_yet, "SAVING ends by itself");
    agree(&mut bench);
    assert_eq!(bench.camera.asked_to_keep, 2);
    bench.camera.not_kept = None;
    bench.settle();
    assert!(bench.camera.panel() != &saving && bench.camera.panel() != &not_yet);
}

#[test]
fn a_half_press_says_why_its_picture_would_be_refused() {
    let mut bench = Bench::new(ModePosition::Program);
    let pressed = |bench: &mut Bench, word| {
        bench.camera.next_shot = NextShot(word);
        bench.camera.stock = StockScreen::HalfPressed;
        bench.settle();
        let shown = bench.camera.panel().clone();
        bench.camera.stock = StockScreen::Shooting;
        bench.settle();
        assert!(bench.camera.panel() == &bench.camera.live_view(), "nothing stays after the release");
        shown
    };
    let taken = pressed(&mut bench, 0x0214_0001);
    let refused = [2, 3, 4].map(|reason| pressed(&mut bench, 0x0080_0000 | reason));
    assert!(refused.iter().all(|shown| *shown != taken));
    assert!(refused[0] != refused[1] && refused[1] != refused[2] && refused[0] != refused[2]);
    assert!(pressed(&mut bench, 0) == taken, "a Root that does not write the word");
}

#[test]
fn saving_is_shown_while_a_press_is_refused_and_goes_by_itself() {
    let mut bench = Bench::new(ModePosition::Program);
    let live = bench.camera.panel().clone();
    for _ in 0..3 {
        let ready = bench.camera.panel().clone();
        bench.camera.saving = true;
        bench.settle();
        bench.now.0 += 100;
        bench.settle();
        assert!(bench.camera.panel() == &ready, "an exposure alone gives no sign");
        bench.now.0 += 200;
        bench.settle();
        assert!(bench.camera.panel() != &ready);
        bench.camera.saving = false;
        bench.settle();
        assert!(bench.camera.panel() == &ready);
        bench.press(Key::DispBack);
        assert!(bench.camera.panel() != &ready, "DISP changes what is shown");
    }
    assert!(bench.camera.panel() == &live);
}

#[test]
fn a_lost_picture_is_shown_until_a_key_and_the_next_loss_again() {
    let mut bench = Bench::new(ModePosition::Program);
    let live = bench.camera.panel().clone();
    let lost = |files| FileReport([files, 963, 96, 4]).losses();
    bench.camera.losses = lost(1);
    bench.settle();
    let message = bench.camera.panel().clone();
    assert!(message != live);
    bench.press(Key::Q);
    assert!(bench.camera.panel() == &live, "the key only closes the message");
    bench.camera.losses = lost(3);
    bench.settle();
    assert!(bench.camera.panel() != &live && bench.camera.panel() != &message);
    assert_eq!(bench.camera.screens, OURS, "the shutter stays free");
    bench.send(InputKind::Shutter(Shutter::HalfPressed));
    bench.send(InputKind::Shutter(Shutter::HalfReleased));
    assert!(bench.camera.panel() == &live);
}

#[test]
fn words_of_an_image_without_the_card_writer_are_no_loss() {
    for words in [[0; 4], [0xe7f0_def0; 4], [0xe5c3_2004, 0xe300_2d68, 963, 4], [1, 963, 96, 9]] {
        assert_eq!(FileReport(words).losses(), None);
        assert_eq!(PictureReport([words[1], words[2], words[0]]).losses(), None);
    }
}

#[test]
fn development_says_which_file_is_on_the_card() {
    let kept = PictureFile { folder: 963, number: 96, ..PictureFile::default() };
    let last = |file, state| PictureReport([file, state, 1]).losses().map(|losses| (losses.last, losses.reason));
    assert_eq!(last(963 << 16 | 96, 0x40b), Some((Missing::Jpeg { raw_file: kept }, LossReason::WriteError)));
    assert_eq!(last(963 << 16 | 96, 0x707), Some((Missing::Raw { jpeg_file: kept }, LossReason::DevelopmentFailed)));
    assert_eq!(last(0, 0x101), Some((Missing::Picture, LossReason::CardFull)));
    assert_eq!(last(0, 0x803), Some((Missing::Picture, LossReason::DeviceSilent)));
    assert!(PictureReport([0; 3]).is_kept() && !PictureReport([0xe7f0_def0; 3]).is_kept());
}

#[test]
fn the_next_key_after_one_erased_picture_moves_on() {
    let mut bench = Bench::new(ModePosition::Program);
    let erase = |stage| Some(Playing { erase: Some(Erase { stage, wanted: 1, erased: 1, protected: 0, pair: false }), ..PLAYING });
    bench.camera.playing = Some(PLAYING);
    bench.camera.stock = StockScreen::Playback;
    bench.settle();
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    bench.camera.playing = erase(EraseStage::Asking(EraseQuestion::Pictures));
    bench.press(Key::Right);
    bench.press(Key::MenuOk);
    bench.camera.playing = erase(EraseStage::Done);
    bench.settle();
    assert!(bench.camera.panel() == &marks(PLAYING, PlaybackDialog::None));
    bench.press(Key::Right);
    assert_eq!(bench.camera.told.last(), Some(&PlayerCommand::Step(1)));
}

#[test]
fn nothing_is_erased_while_a_picture_is_being_saved() {
    let mut bench = Bench::new(ModePosition::Program);
    let asking = |question| Some(Playing { erase: Some(Erase { stage: EraseStage::Asking(question), wanted: 1, erased: 0, protected: 0, pair: false }), ..PLAYING });
    let erases = |bench: &Bench| bench.camera.told.iter().filter(|command| matches!(command, PlayerCommand::Erase(_) | PlayerCommand::EraseConfirmed)).count();
    bench.camera.playing = Some(PLAYING);
    bench.camera.stock = StockScreen::Playback;
    bench.camera.saving = true;
    bench.settle();
    assert!(bench.camera.panel() != &marks(PLAYING, PlaybackDialog::None), "SAVING is shown");
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    assert_eq!(erases(&bench), 0);
    bench.camera.saving = false;
    bench.settle();
    assert!(bench.camera.panel() == &marks(PLAYING, PlaybackDialog::None), "the keys are dropped");
    bench.press(Key::MenuOk);
    bench.press(Key::MenuOk);
    bench.camera.playing = asking(EraseQuestion::Pictures);
    bench.press(Key::Right);
    bench.camera.saving = true;
    bench.press(Key::MenuOk);
    assert_eq!(erases(&bench), 1, "only the first question");
    bench.camera.saving = false;
    bench.press(Key::MenuOk);
    assert_eq!(erases(&bench), 2);
    bench.camera.playing = asking(EraseQuestion::NameOnly);
    bench.press(Key::MenuOk);
    assert_eq!(erases(&bench), 2, "the second question starts with KEEP");
}

#[test]
fn a_needed_restart_takes_the_display_and_every_control() {
    let restart = picture(&Screen::Restart(RestartReason::PictureLost));
    // Stock shows its own screen while it takes a picture.
    for stock in [StockScreen::Shooting, StockScreen::Other] {
        let mut bench = Bench::new(ModePosition::Program);
        bench.camera.stock = stock;
        bench.settle();
        bench.camera.restart_needed = Some(RestartReason::PictureLost);
        bench.settle();
        assert!(bench.camera.panel() == &restart);
        assert_eq!(bench.camera.screens, Screens::Locked);
        let before = bench.camera.properties.clone();
        for key in [Key::Play, Key::MenuOk, Key::Q, Key::Right] {
            bench.press(key);
        }
        bench.send(InputKind::Turn { dial: Dial::Main, direction: Direction::Right, steps: NonZeroU8::MIN });
        bench.send(InputKind::Mode(ModePosition::Manual));
        assert!(bench.camera.panel() == &restart && bench.camera.properties == before && bench.camera.stock == stock);
    }
}

#[test]
fn a_locked_gate_lets_nothing_through_but_the_end_of_a_press() {
    let locked = Screens::Locked;
    let mut gate = Gate::new();
    gate.route(InputKind::Shutter(Shutter::HalfPressed), OURS);
    let kept = [
        InputKind::Mode(ModePosition::Auto),
        InputKind::Flash(FlashLever::Raised),
        InputKind::Key(Key::Play, KeyChange::Pressed),
        InputKind::Turn { dial: Dial::Sub, direction: Direction::Left, steps: NonZeroU8::MIN },
    ];
    for input in kept {
        assert!(!gate.route(input, locked).stock, "{input:?}");
    }
    assert!(gate.route(InputKind::Shutter(Shutter::HalfReleased), locked).stock);
    assert!(!gate.route(InputKind::Shutter(Shutter::HalfPressed), locked).stock);
}

#[test]
fn manual_focus_shows_the_distance_as_the_ring_turns() {
    const FOCUS_MODE: u16 = 0x129;
    let mut bench = Bench::new(ModePosition::Program);
    bench.camera.properties.insert(FOCUS_MODE, settings_table::focus_mode::MANUAL);
    let mut seen = |marks: [u32; 3]| {
        bench.camera.distance = DistanceMarks::new(marks[0], marks[1], marks[2]);
        bench.settle();
        bench.camera.panel().clone()
    };
    let none = seen([0; 3]);
    let near = seen([40, 35, 48]);
    assert!(near != none);
    assert!(seen([41, 35, 48]) != near);
    assert!(seen([101, 35, 48]) == none);
    bench.press(Key::SubDial);
    assert_eq!((bench.camera.stock, bench.camera.screens), (StockScreen::Magnified, OURS));
    assert!(bench.camera.panel() != &none);
    bench.press(Key::SubDial);
    assert!(bench.camera.panel() == &none);
}

#[test]
fn a_fault_is_shown_and_keeps_the_shutter_until_it_ends() {
    let mut bench = Bench::new(ModePosition::Program);
    let idle = bench.camera.live_view();
    bench.camera.fault = Some(Fault::CardFull);
    bench.settle();
    assert!(bench.camera.panel() != &idle);
    assert_eq!(bench.camera.screens, Screens::Ours { shoots: false });
    bench.camera.fault = None;
    bench.settle();
    assert!(bench.camera.panel() == &idle);
    assert_eq!(bench.camera.screens, OURS);
}

#[test]
fn the_self_timer_is_shown_and_stock_has_every_control_while_it_runs() {
    let mut bench = Bench::new(ModePosition::Program);
    let idle = bench.camera.live_view();
    for seconds in [9, 8] {
        bench.camera.stock = StockScreen::Countdown(SecondsLeft(seconds));
        bench.settle();
        assert!(bench.camera.panel() == &picture(&Screen::Countdown(SecondsLeft(seconds))));
        assert_eq!(bench.camera.screens, STOCK);
    }
    bench.camera.stock = StockScreen::Shooting;
    bench.settle();
    assert_eq!(bench.camera.screens, OURS);
    assert!(bench.camera.panel() == &idle);
}

#[test]
fn holding_menu_gives_stock_the_display_until_its_menu_closes() {
    let mut bench = Bench::new(ModePosition::Program);
    bench.send(InputKind::Key(Key::MenuOk, KeyChange::Pressed));
    bench.now.0 += 200;
    bench.send(InputKind::Key(Key::MenuOk, KeyChange::Released));
    bench.settle();
    assert_eq!(bench.camera.screens, Screens::default());
    bench.camera.properties.insert(WHITE_BALANCE, StoredCode(1));
    bench.camera.stock = StockScreen::Shooting;
    bench.settle();
    assert_eq!(bench.camera.screens, OURS);
    assert!(bench.camera.panel() == &bench.camera.live_view());
}

#[test]
fn the_menu_sets_the_size_and_the_aspect_each_without_the_other() {
    let mut bench = Bench::new(ModePosition::Program);
    let shape = |bench: &Bench| [IMAGE_SIZE, ASPECT].map(|property| bench.camera.properties[&property]);
    let [size, aspect] = shape(&bench);
    for key in [Key::MenuOk, Key::Right, Key::Right, Key::MenuOk, Key::MenuOk, Key::Left, Key::MenuOk] {
        bench.press(key);
    }
    let [smaller, same] = shape(&bench);
    assert!(smaller != size && same == aspect);
    for key in [Key::Down, Key::MenuOk, Key::Right, Key::MenuOk] {
        bench.press(key);
    }
    assert!(shape(&bench)[0] == smaller && shape(&bench)[1] != aspect);
    assert!(!bench.camera.focus_rectangle, "stock's frame lies over the menu");
}

#[test]
fn a_saved_set_gets_the_name_on_the_screen() {
    let mut bench = Bench::new(ModePosition::Program);
    bench.camera.bank = Some(bank(BankSlot::new(0).expect("a place")));
    bench.settle();
    for key in [Key::MenuOk, Key::Down, Key::Right, Key::Right, Key::Right, Key::MenuOk, Key::Down, Key::MenuOk, Key::MenuOk, Key::MenuOk] {
        bench.press(key);
    }
    let shown = bench.camera.panel().clone();
    let mut turn = |dial, steps| bench.send(InputKind::Turn { dial, direction: Direction::Right, steps: NonZeroU8::new(steps).expect("steps") });
    turn(Dial::Sub, 11);
    turn(Dial::Main, 26);
    bench.settle();
    assert!(bench.camera.panel() != &shown);
    bench.press(Key::MenuOk);
    let (slot, name) = bench.camera.saved.expect("a save");
    assert_eq!((slot.index(), name.letters().len(), name.letters().last()), (0, 12, Some(&b'Z')));
}

#[test]
fn each_white_balance_keeps_a_shift_of_its_own() {
    let mut bench = Bench::new(ModePosition::Program);
    bench.camera.properties.insert(WHITE_BALANCE, WhiteBalance::Shade.code());
    bench.settle();
    let before = bench.camera.properties.clone();
    for key in [Key::MenuOk, Key::Right, Key::Right, Key::MenuOk] {
        bench.press(key);
    }
    bench.send(InputKind::Turn { dial: Dial::Sub, direction: Direction::Right, steps: NonZeroU8::new(20).expect("steps") });
    for key in [Key::MenuOk, Key::Right, Key::Right, Key::Down, Key::DispBack] {
        bench.press(key);
    }
    assert!(bench.camera.properties == before, "BACK keeps the old shift");
    for key in [Key::MenuOk, Key::Right, Key::Right, Key::Down, Key::MenuOk] {
        bench.press(key);
    }
    let changed: HashMap<_, _> = bench.camera.properties.into_iter().filter(|(property, code)| before[property] != *code).collect();
    assert_eq!(changed, HashMap::from([(wb_shift_shade_red::ID.0, StoredCode(7)), (wb_shift_shade_blue::ID.0, StoredCode(10))]));
}

#[test]
fn a_value_chosen_in_an_editor_is_committed_and_shown() {
    let mut bench = Bench::new(ModePosition::Program);
    let before = bench.camera.properties[&WHITE_BALANCE];
    for key in [Key::Right, Key::Right, Key::Right, Key::DispBack] {
        bench.press(key);
    }
    assert_eq!(bench.camera.properties[&WHITE_BALANCE], before);
    for key in [Key::DispBack, Key::Right, Key::Right, Key::Right, Key::MenuOk] {
        bench.press(key);
    }
    assert_ne!(bench.camera.properties[&WHITE_BALANCE], before);
    bench.send(InputKind::Shutter(Shutter::HalfPressed));
    assert!(bench.camera.panel() == &bench.camera.live_view());
}

#[test]
fn the_sub_dial_changes_the_shutter_speed_in_s_and_shifts_the_program_in_p() {
    let mut bench = Bench::new(ModePosition::Shutter);
    let before = bench.camera.properties[&SHUTTER_PRIORITY].0;
    let turn = |direction, steps| InputKind::Turn { dial: Dial::Sub, direction, steps: NonZeroU8::new(steps).expect("a step") };
    bench.send(turn(Direction::Right, 4));
    assert_eq!(bench.camera.properties[&SHUTTER_PRIORITY].0, before + 4);
    bench.send(turn(Direction::Left, 7));
    assert_eq!(bench.camera.properties[&SHUTTER_PRIORITY].0, before - 3);
    assert!(bench.camera.panel() == &bench.camera.live_view());
    let mut bench = Bench::new(ModePosition::Program);
    bench.send(turn(Direction::Left, 2));
    assert_eq!(bench.camera.shift, -2);
}

#[test]
fn a_focus_area_is_stored_and_drawn_where_it_was_set() {
    let mut bench = Bench::new(ModePosition::Program);
    for key in [Key::Up, Key::Left, Key::Up, Key::Up] {
        bench.press(key);
    }
    let chosen = FocusArea::new(2, 1, AreaSize::Percent100).expect("a cell of the grid");
    assert!(bench.camera.panel() == &picture(&Screen::FocusArea(chosen)));
    bench.press(Key::MenuOk);
    assert_eq!(FocusArea::read(|property| bench.camera.property(property)), Some(chosen));
}

#[test]
fn a_stock_value_that_0_1_leaves_out_is_replaced_or_stock_keeps_the_display() {
    const BURST: StoredCode = StoredCode(1);
    for burst_stays in [false, true] {
        let mut bench = Bench { session: Session::new(), camera: Camera::new(ModePosition::Program), now: Tick(5000) };
        bench.camera.properties.insert(DRIVE, BURST);
        bench.camera.burst_stays = burst_stays;
        bench.settle();
        assert_eq!(bench.camera.screens != Screens::Stock, !burst_stays);
        assert_eq!(bench.camera.properties[&DRIVE] == BURST, burst_stays);
    }
}

#[test]
fn the_dial_decides_between_the_screens_and_the_notices() {
    let mut bench = Bench::new(ModePosition::Program);
    let turn_to = |bench: &mut Bench, mode| {
        bench.camera.mode = mode;
        bench.send(InputKind::Mode(mode));
    };
    turn_to(&mut bench, ModePosition::Sport);
    assert!(bench.camera.panel() == &picture(&Screen::NotInThisVersion(ExcludedPosition::Sport)));
    assert_eq!(bench.camera.screens, Screens::Ours { shoots: false });
    turn_to(&mut bench, ModePosition::Custom);
    assert!(bench.camera.panel() == &picture(&Screen::NoSettingsAtC));
    assert_eq!(bench.camera.screens, NOTICE);
    assert!(!bench.camera.focus_rectangle);
    turn_to(&mut bench, ModePosition::Program);
    assert!(bench.camera.panel() == &bench.camera.live_view());
}

const OURS: Screens = Screens::Ours { shoots: true };
const NOTICE: Screens = Screens::Ours { shoots: false };
const STOCK: Screens = Screens::Stock;

fn control(code: u32) -> InputKind {
    StockCode(code).input().expect("a control's code")
}

#[test]
fn a_release_goes_where_its_press_went() {
    const Q: u32 = 0x32;
    for (pressed_under, released_under) in [(STOCK, OURS), (OURS, STOCK), (OURS, OURS), (STOCK, STOCK)] {
        let mut gate = Gate::new();
        let press = gate.route(control(Q), pressed_under);
        assert_eq!(press, Route { stock: pressed_under == Screens::Stock, interface: pressed_under != Screens::Stock });
        assert_eq!(gate.route(control(Q | 0x80), released_under), press);
    }
}

#[test]
fn a_picture_needs_a_position_that_shoots() {
    let press = [0x07, 0x08, 0x88, 0x87];
    let mut gate = Gate::new();
    let mut told = |code, screens| gate.route(control(code), screens).stock;
    assert_eq!(press.map(|code| told(code, OURS)), [true; 4]);
    assert_eq!(press.map(|code| told(code, NOTICE)), [false; 4]);
    assert_eq!(press.map(|code| told(code, STOCK)), [true; 4]);
    assert_eq!([(0x07, OURS), (0x08, NOTICE), (0x88, NOTICE), (0x87, NOTICE)].map(|(code, screens)| told(code, screens)), [true, false, false, true], "a fault between half and full");
    assert_eq!([(0x07, Screens::Locked), (0x08, Screens::Playback), (0x88, OURS), (0x87, OURS)].map(|(code, screens)| told(code, screens)), [false, true, true, true], "the end of a press that stock got");
    assert_eq!([(0x07, NOTICE), (0x08, OURS), (0x88, OURS), (0x87, OURS)].map(|(code, screens)| told(code, screens)), [false; 4]);
    assert_eq!([(0x07, OURS), (0x08, OURS), (0x88, NOTICE), (0x87, NOTICE)].map(|(code, screens)| told(code, screens)), [true; 4]);
}

#[test]
fn stock_keeps_every_message_that_is_no_control() {
    for code in [0x06, 0x86, 0x11, 0x38, 0x204, 0x600, 0x816] {
        assert_eq!(StockCode(code).input(), None, "{code:#x}");
    }
}

#[test]
fn a_full_ring_keeps_the_oldest_and_reports_the_loss_once() {
    let ring = Ring::<4>::new();
    for start in [0, 10] {
        (start..start + 6).for_each(|word| ring.push([word, word + 1]));
        let read: Vec<_> = std::iter::from_fn(|| ring.pop()).collect();
        assert_eq!(read, (start..start + 4).map(|word| [word, word + 1]).collect::<Vec<_>>());
        assert!(ring.take_lost());
        assert!(!ring.take_lost());
    }
}
