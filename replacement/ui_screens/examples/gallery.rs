//! One example of each screen and of each state that looks different.

use super::states::live_view;
use ui_drawing::Short;
use ui_screens::*;

pub fn gallery() -> Vec<(&'static str, Screen)> {
    let stops = |thirds| Stops::from_thirds(thirds).expect("within two stops");
    let iso = |name| Iso::named(name).expect("an ISO step");
    let speed = |name| ShutterSpeed::named(name).expect("a shutter speed");
    let gain = |name, range| Gain::new(Sensitivity::Fixed(iso(name)), range).expect("an allowed range");
    let live = live_view(0);
    let ready = |focus| Readiness::Ready { frames: FramesLeft(412), film: FilmSimulation::Provia, focus };
    let locked = LiveView {
        not_kept: None,
        shutter: ShutterRelease::Free, marks: LiveMarks::Values, guidelines: Guidelines::ThreeByThree,
        shooting: Shooting::Dial(Exposure::AperturePriority { shutter: Some(speed("1/1000")), aperture: Aperture::named("F2.8"), compensation: stops(-4) }),
        gain: gain("200", DynamicRange::Dr100),
        battery: Battery::TwoThirds,
        readiness: ready(Focus::Auto { area: FocusArea::new(4, 2, AreaSize::Percent75).expect("a cell"), state: FocusState::Locked }),
    };
    let unmetered = LiveView {
        not_kept: None,
        shutter: ShutterRelease::Free, marks: LiveMarks::Values, guidelines: Guidelines::ThreeByThree,
        shooting: Shooting::Automatic { program: AutomaticProgram::SceneRecognition, shutter: None, aperture: None, iso_limit: None, scene: Some(RecognizedScene::SkyAndGreeneryPortrait) },
        gain: Gain::new(Sensitivity::Auto { picked: None }, DynamicRange::Auto).expect("an allowed range"),
        battery: Battery::Low,
        readiness: ready(Focus::Chosen),
    };
    let auto = LiveView {
        shooting: Shooting::Automatic { program: AutomaticProgram::Auto, shutter: None, aperture: None, iso_limit: Some(iso("800")), scene: None },
        ..unmetered.clone()
    };
    let blocked = |fault| LiveView { readiness: Readiness::Blocked(fault), ..live.clone() };
    let bank = bank();
    let custom = Shooting::Custom {
        bank,
        exposure: Exposure::AperturePriority { shutter: Some(speed("1/250")), aperture: Aperture::named("F5.6"), compensation: stops(1) },
    };
    let monochrome = LiveView {
        shooting: custom,
        gain: gain("800", DynamicRange::Dr200),
        readiness: Readiness::Ready { frames: FramesLeft(412), film: FilmSimulation::Monochrome, focus: Focus::Auto { area: FocusArea::CENTRE, state: FocusState::Idle } },
        ..live.clone()
    };
    let settings = Settings {
        shooting: Shooting::Dial(Exposure::Manual { shutter: speed("1/250"), aperture: Aperture::named("F4.5"), deviation: Some(stops(2)) }),
        gain: gain("400", DynamicRange::Dr100),
        auto_iso: Some(AutoIso::new(iso("200"), iso("3200"), speed("1/60"))),
        white_balance: WhiteBalance::Auto,
        focus: FocusMode::Area,
        metering: Metering::Multi,
        release: Release::Single { flash: Flash { mode: FlashMode::Auto, compensation: Stops::ZERO, lever: Lever::Raised } },
        film: FilmSimulation::Provia,
        format: ImageFormat::Jpeg { size: ImageSize::Large, aspect: Aspect::ThreeTwo, quality: JpegQuality::Fine, with_raw: false },
        adapter: AdapterLens::Five,
    };
    let card = CardStatus::Frames(FramesLeft(412));
    let control = |settings, focus| Screen::Control(ControlScreen::new(settings, card, Battery::Full, None, focus).expect("a tile of the dial position"));
    let at_custom = Settings {
        shooting: custom,
        gain: gain("800", DynamicRange::Dr200),
        film: FilmSimulation::Monochrome,
        release: Release::Single { flash: Flash { mode: FlashMode::Forced, compensation: stops(-2), lever: Lever::Raised } },
        format: ImageFormat::Jpeg { size: ImageSize::Large, aspect: Aspect::ThreeTwo, quality: JpegQuality::Fine, with_raw: true },
        ..settings
    };
    let automatic = Settings {
        shooting: Shooting::Automatic { program: AutomaticProgram::Auto, shutter: Some(speed("1/125")), aperture: Aperture::named("F4.5"), iso_limit: Some(iso("800")), scene: None },
        gain: Gain::new(Sensitivity::Auto { picked: Some(iso("800")) }, DynamicRange::Auto).expect("an allowed range"),
        auto_iso: None,
        ..settings
    };
    let bracket = Settings {
        shooting: Shooting::Dial(Exposure::ShutterPriority { shutter: speed("1/4000"), aperture: Aperture::named("F2.8"), compensation: stops(-3) }),
        release: Release::Bracket(Bracket::Exposure),
        format: ImageFormat::Jpeg { size: ImageSize::Medium, aspect: Aspect::Wide, quality: JpegQuality::Normal, with_raw: true },
        ..settings
    };
    let menu = |settings: &Settings, focus| Screen::Menu(menu(settings, focus));
    vec![
        ("live-view-standard", Screen::LiveView(live.clone())),
        ("live-view-focus-locked", Screen::LiveView(locked)),
        ("live-view-auto", Screen::LiveView(LiveView { battery: Battery::Full, readiness: ready(Focus::Auto { area: FocusArea::CENTRE, state: FocusState::Idle }), ..auto })),
        ("live-view-manual-focus", Screen::LiveView(LiveView { readiness: ready(Focus::Manual { area: FocusArea::CENTRE, magnified: false, units: DistanceUnits::Feet, marks: DistanceMarks::new(62, 55, 74) }), ..live.clone() })),
        ("live-view-manual-focus-no-distance", Screen::LiveView(LiveView { readiness: ready(Focus::Manual { area: FocusArea::CENTRE, magnified: true, units: DistanceUnits::Meters, marks: None }), ..live.clone() })),
        ("live-view-saving", Screen::LiveView(LiveView { shutter: ShutterRelease::Saving, ..live.clone() })),
        ("live-view-shutter-off", Screen::LiveView(LiveView { shutter: ShutterRelease::Off, ..live.clone() })),
        ("live-view-lines", Screen::LiveView(LiveView { marks: LiveMarks::ValuesAndLines, ..live.clone() })),
        ("live-view-fine-lines", Screen::LiveView(LiveView { marks: LiveMarks::ValuesAndLines, guidelines: Guidelines::SixByFour, ..live.clone() })),
        ("live-view-hd-frame", Screen::LiveView(LiveView { marks: LiveMarks::ValuesAndLines, guidelines: Guidelines::HdFrame, ..live.clone() })),
        ("live-view-frame-only", Screen::LiveView(LiveView { marks: LiveMarks::FrameOnly, ..live.clone() })),
        ("restart-live-view-silent", Screen::Restart(RestartReason::LiveViewSilent)),
        ("live-view-unmetered", Screen::LiveView(unmetered)),
        ("live-view-custom-bank", Screen::LiveView(monochrome)),
        ("fault-card", Screen::LiveView(blocked(Fault::CardError))),
        ("fault-lens", Screen::LiveView(blocked(Fault::LensControlError))),
        ("fault-card-full", Screen::LiveView(blocked(Fault::CardFull))),
        ("fault-card-damaged", Screen::LiveView(blocked(Fault::CardDamaged))),
        ("fault-no-lens", Screen::LiveView(blocked(Fault::NoLens))),
        ("fault-device-lost", Screen::LiveView(blocked(Fault::DeviceLost))),
        ("control-screen", control(settings, ControlFocus::Tile(Tile::Aperture))),
        ("control-screen-edit-iso", control(settings, ControlFocus::Editor(Editor::Sensitivity(IsoChoice::Fixed(iso("800")))))),
        ("control-screen-edit-film", control(settings, ControlFocus::Editor(Editor::Film(FilmSimulation::Velvia)))),
        ("control-screen-auto", control(automatic, ControlFocus::Tile(Tile::Film))),
        ("control-screen-bracket", control(bracket, ControlFocus::Tile(Tile::Flash))),
        ("control-screen-not-saved", Screen::Control(ControlScreen::new(settings, card, Battery::Full, Some(NotKept::PartlyDamaged), ControlFocus::Tile(Tile::Film)).expect("a tile"))),
        ("live-view-not-saved", Screen::LiveView(LiveView { not_kept: Some(NotKept::NoCard), ..live.clone() })),
        ("control-screen-custom-bank", Screen::Control(ControlScreen::opened(at_custom, card, Battery::TwoThirds, None, OpenTile::new(Tile::Film).expect("a tile of every position")))),
        ("control-screen-edit-bank", control(at_custom, ControlFocus::Editor(Editor::Bank(bank.stepped(bank.current(), 1))))),
        ("control-screen-edit-auto-iso", control(settings, ControlFocus::Editor(Editor::Sensitivity(IsoChoice::Auto)))),
        ("menu", menu(&settings, MenuFocus::Group(Group::Image))),
        ("menu-image", menu(&settings, MenuFocus::Line(Line::Setting(Row::Color)))),
        ("menu-image-end", menu(&settings, MenuFocus::Line(Line::Setting(Row::DateStamp)))),
        ("menu-camera", menu(&settings, MenuFocus::Line(Line::Clock))),
        ("menu-bank-name", menu(&settings, MenuFocus::BankName(BankSlot::new(1).expect("a place"), EntryName::new("STREET B&W"), NamePlace::default().along(4)))),
        ("menu-lens", menu(&settings, MenuFocus::Line(Line::Setting(Row::Distortion)))),
        ("menu-lens-length", menu(&settings, MenuFocus::FocalLength(FocalLength::new(58)))),
        ("menu-lens-corner", menu(&settings, MenuFocus::Shift(Shifted::Corner(Corner::TopRight), ColorShift::default().moved(-4, 5)))),
        ("menu-white-balance-shift", menu(&settings, MenuFocus::Shift(Shifted::WhiteBalance, ColorShift::default().moved(3, -2)))),
        ("menu-keep-settings", menu(&settings, MenuFocus::KeepSettings(false))),
        ("menu-bank", menu(&settings, MenuFocus::Bank(BankSlot::new(1).expect("a place")))),
        ("menu-bank-replace", menu(&settings, MenuFocus::BankAction(BankSlot::new(1).expect("a place"), BankAction::Save))),
        ("menu-bank-default", menu(&settings, MenuFocus::BankAction(BankSlot::new(3).expect("a place"), BankAction::MakeDefault))),
        ("menu-clock", menu(&settings, MenuFocus::Clock(ClockField::Month, CLOCK))),
        ("menu-edit-auto-iso", menu(&settings, MenuFocus::Editing(Row::AutoIsoHighest, settings_table::auto_iso_maximum::ISO_3200))),
        ("menu-at-auto", menu(&automatic, MenuFocus::Line(Line::Setting(Row::FlashStrength)))),
        ("playback-details", played(PLAYING, PlaybackOverlay::Details, PlaybackDialog::None)),
        ("playback-histogram", played(PLAYING, PlaybackOverlay::Histogram, PlaybackDialog::None)),
        ("playback-zoom", played(Playing { zoom: Zoom { level: 2, levels: 5, moves: [3, 1, 0, 4] }, ..PLAYING }, PlaybackOverlay::Details, PlaybackDialog::None)),
        ("playback-nine", played(on_page(PageSize::Nine, 279, [0b100, 0, 0, 0]), PlaybackOverlay::Details, PlaybackDialog::None)),
        ("playback-hundred", played(on_page(PageSize::Hundred, 200, [0, 1, 0, 0]), PlaybackOverlay::Details, PlaybackDialog::None)),
        ("playback-cannot-show", played(Playing { display: PlayerDisplay::CannotShow(PlayerReason::Damaged), ..PLAYING }, PlaybackOverlay::Details, PlaybackDialog::None)),
        ("playback-empty", played(Playing { display: PlayerDisplay::NoPictures, ..PLAYING }, PlaybackOverlay::Details, PlaybackDialog::None)),
        ("erase-actions", played(erasing(EraseStage::None), PlaybackOverlay::Details, PlaybackDialog::Actions(PlaybackAction::ErasePicture))),
        ("erase-one", played(erasing(EraseStage::Asking(EraseQuestion::Pictures)), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::ErasePicture, yes: false })),
        ("erase-all", played(erasing(EraseStage::Asking(EraseQuestion::Pictures)), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::EraseAll, yes: true })),
        ("erase-name-only", played(erasing(EraseStage::Asking(EraseQuestion::NameOnly)), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::ErasePicture, yes: false })),
        ("erase-working", played(erasing(EraseStage::Working), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::EraseAll, yes: true })),
        ("erase-protected", played(erasing(EraseStage::Refused(EraseReason::Protected)), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::ErasePicture, yes: false })),
        ("erase-changed", played(erasing(EraseStage::Ended(EraseReason::Changed)), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::EraseAll, yes: true })),
        ("erase-done", played(erasing(EraseStage::Done), PlaybackOverlay::Details, PlaybackDialog::Question { action: PlaybackAction::EraseAll, yes: true })),
        ("focus-area", Screen::FocusArea(FocusArea::new(4, 2, AreaSize::Percent100).expect("a cell"))),
        ("self-timer", Screen::Countdown(SecondsLeft(9))),
        ("white-balance-aiming", Screen::WhiteBalance(WhiteBalanceStep::Aiming)),
        ("white-balance-measured", Screen::WhiteBalance(WhiteBalanceStep::Measured)),
        ("white-balance-too-dark", Screen::WhiteBalance(WhiteBalanceStep::TooDark)),
        ("white-balance-too-bright", Screen::WhiteBalance(WhiteBalanceStep::TooBright)),
        ("restart-shutter-failed", Screen::Restart(RestartReason::ShutterFailed)),
        ("restart-picture-lost", Screen::Restart(RestartReason::PictureLost)),
        ("restart-live-view-lost", Screen::Restart(RestartReason::LiveViewLost)),
        ("not-in-this-version", Screen::NotInThisVersion(ExcludedPosition::Landscape)),
        ("dial-unknown", Screen::DialUnknown),
    ]
}

const CLOCK: DateTime = match DateTime::new(26, 12, 30, 21, 5, 0) { Some(time) => time, None => panic!("a date") };

/// The menu with stock's defaults.
pub fn menu(settings: &Settings, focus: MenuFocus) -> Menu {
    use settings_table::{StoredCode, SETTINGS};
    Menu::read(focus, settings, Some(CLOCK), Some(bank()), Store::NotAgreed, |property| SETTINGS.get(property).and_then(|setting| setting.default).unwrap_or(StoredCode(1)))
}

fn bank() -> Bank {
    let names = [Some("Portra"), Some("Street B&W"), Some(""), Some("Velvia hike"), None, None, None];
    Bank::new(names.map(|name| name.map(|name| Short::default().text(name))), BankSlot::new(1), BankSlot::new(0))
}

const PLAYING: Playing = Playing {
    display: PlayerDisplay::Photo,
    file: PictureFile { folder: 963, number: 95, jpeg: true, raw: true },
    place: 283,
    count: 412,
    zoom: Zoom { level: 0, levels: 5, moves: [0; 4] },
    exposed: Exposed { shutter: None, aperture: None, iso: None, compensation: None, date: None, time: None },
    histogram: None,
    erase: None,
};

fn played(playing: Playing, overlay: PlaybackOverlay, dialog: PlaybackDialog) -> Screen {
    let exposed = Exposed {
        shutter: ShutterSpeed::named("1/250"),
        aperture: Aperture::named("F4.5"),
        iso: Iso::named("400"),
        compensation: Stops::from_thirds(2),
        date: Some(Short::default().text("2026-12-30")),
        time: Some(Short::default().text("21:45")),
    };
    let hill = ui_drawing::Samples(core::array::from_fn(|index| (255 - (index as i32 - 24).pow(2) / 4).clamp(0, 255) as u8));
    Screen::Playback(PlaybackScreen { playing: Playing { exposed, histogram: Some(hill), ..playing }, overlay, dialog, saving: false })
}

fn on_page(size: PageSize, first: u32, failed: [u32; 4]) -> Playing {
    Playing { display: PlayerDisplay::Page(Page { size, first, failed }), ..PLAYING }
}

fn erasing(stage: EraseStage) -> Playing {
    Playing { erase: Some(Erase { stage, wanted: 405, erased: 12, protected: 7, pair: false }), ..PLAYING }
}
