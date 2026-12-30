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
        shooting: Shooting::Dial(Exposure::AperturePriority { shutter: Some(speed("1/1000")), aperture: Aperture::named("F2.8"), compensation: stops(-4) }),
        gain: gain("200", DynamicRange::Dr100),
        battery: Battery::TwoThirds,
        readiness: ready(Focus::Auto { area: FocusArea::new(4, 2, AreaSize::Percent75).expect("a cell"), state: FocusState::Locked }),
    };
    let unmetered = LiveView {
        not_kept: None,
        shooting: Shooting::Automatic { program: AutomaticProgram::SceneRecognition, shutter: None, aperture: None },
        gain: Gain::new(Sensitivity::Auto { picked: None }, DynamicRange::Auto).expect("an allowed range"),
        battery: Battery::Low,
        readiness: ready(Focus::Manual),
    };
    let blocked = |fault| LiveView { readiness: Readiness::Blocked(fault), ..live.clone() };
    let names = ["Portra", "Street B&W", "Evening", "Velvia hike"].map(|name| Short::default().text(name));
    let bank = Bank::new(&names, 1).expect("an entry of the bank");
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
        auto_iso: AutoIso::new(iso("200"), iso("3200"), speed("1/60")),
        white_balance: WhiteBalance::Auto,
        focus: FocusMode::Area,
        metering: Metering::Multi,
        release: Release::Single { flash: Flash { mode: FlashMode::Auto, compensation: Stops::ZERO, lever: Lever::Raised } },
        film: FilmSimulation::Provia,
        format: ImageFormat::Jpeg { size: ImageSize::Large, aspect: Aspect::ThreeTwo, quality: JpegQuality::Fine, with_raw: false },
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
        shooting: Shooting::Automatic { program: AutomaticProgram::Auto, shutter: Some(speed("1/125")), aperture: Aperture::named("F4.5") },
        gain: Gain::new(Sensitivity::Auto { picked: Some(iso("800")) }, DynamicRange::Auto).expect("an allowed range"),
        ..settings
    };
    let bracket = Settings {
        shooting: Shooting::Dial(Exposure::ShutterPriority { shutter: speed("1/4000"), aperture: Aperture::named("F2.8"), compensation: stops(-3) }),
        release: Release::Bracket(Bracket::Exposure),
        format: ImageFormat::Jpeg { size: ImageSize::Medium, aspect: Aspect::Wide, quality: JpegQuality::Normal, with_raw: true },
        ..settings
    };
    vec![
        ("live-view-standard", Screen::LiveView(live.clone())),
        ("live-view-focus-locked", Screen::LiveView(locked)),
        ("live-view-unmetered", Screen::LiveView(unmetered)),
        ("live-view-custom-bank", Screen::LiveView(monochrome)),
        ("fault-card", Screen::LiveView(blocked(Fault::CardError))),
        ("fault-lens", Screen::LiveView(blocked(Fault::LensControlError))),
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
        ("focus-area", Screen::FocusArea(FocusArea::new(4, 2, AreaSize::Percent100).expect("a cell"))),
        ("not-in-this-version", Screen::NotInThisVersion(ExcludedPosition::Landscape)),
        ("dial-unknown", Screen::DialUnknown),
    ]
}
