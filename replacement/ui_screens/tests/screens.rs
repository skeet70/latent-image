#[path = "../examples/gallery.rs"]
mod gallery;
#[path = "../examples/states.rs"]
mod states;

use ui_drawing::{Command, DisplayList, Rect};
use settings_table::{Codes, StoredCode, SETTINGS};
use ui_screens::*;

fn laid_out(screen: &Screen) -> DisplayList {
    let mut list = DisplayList::new();
    screen.lay_out(&mut list);
    list
}

fn texts(screen: &Screen) -> Vec<String> {
    laid_out(screen).commands().iter().filter_map(|command| match command {
        Command::Text { label, .. } => Some(label.as_str().to_owned()),
        _ => None,
    }).collect()
}

fn example(name: &str) -> Screen {
    gallery::gallery().into_iter().find(|(example, _)| *example == name).expect("the gallery has the example").1
}

#[test]
fn the_message_of_a_lost_picture_fits_over_the_fullest_screens() {
    let file = PictureFile { folder: 999, number: 9999, ..PictureFile::default() };
    for last in [Missing::Picture, Missing::Jpeg { raw_file: file }, Missing::Raw { jpeg_file: file }, Missing::File] {
        for (count, reason) in [(1, LossReason::CardNeedsCheck), (99, LossReason::DeviceSilent)] {
            for (name, screen) in gallery::gallery() {
                let mut list = laid_out(&screen);
                Losses { count, last, reason }.lay_over(&mut list);
                assert!(!list.overflowed(), "{name} leaves shapes out under the message");
            }
        }
    }
}

#[test]
fn every_screen_fits_its_list_the_panel_and_the_faces() {
    for (name, screen) in gallery::gallery() {
        let list = laid_out(&screen);
        assert!(!list.overflowed(), "{name} leaves shapes out");
        assert_eq!(overrun(&list), None, "{name}: a text leaves its tile");
        for command in list.commands() {
            let bounds = command.bounds();
            assert!(bounds.is_empty() || Rect::PANEL.contains(bounds), "{name} leaves the panel: {command:?}");
            if let Command::Text { face, label, .. } = command {
                assert!(face.covers(label.as_str()), "{name} has no glyph for a character of {:?}", label.as_str());
            }
        }
    }
}

#[test]
fn no_two_texts_overlap() {
    for (name, screen) in gallery::gallery() {
        let list = laid_out(&screen);
        let texts: Vec<_> = list.commands().iter().filter_map(|command| match *command {
            Command::Text { origin, face, label, .. } if !label.as_str().is_empty() => {
                Some((Rect::new(origin.x, origin.y - 10, face.width(label.as_str()), 10), label))
            }
            _ => None,
        }).collect();
        for (index, (a, first)) in texts.iter().enumerate() {
            for (b, second) in &texts[index + 1..] {
                assert!(a.intersect(*b).is_empty(), "{name}: {:?} overlaps {:?}", first.as_str(), second.as_str());
            }
        }
    }
}

/// What a text on a tile or panel would run out of.
fn overrun(list: &DisplayList) -> Option<String> {
    let fills: Vec<Rect> = list.commands().iter().filter_map(|command| match *command {
        Command::Fill { rect, .. } => Some(rect),
        _ => None,
    }).collect();
    list.commands().iter().find_map(|command| match *command {
        Command::Text { origin, face, label, .. } => {
            let line = Rect::new(origin.x, origin.y - 10, face.width(label.as_str()), 10);
            fills.iter().any(|fill| !fill.intersect(line).is_empty() && !fill.contains(line)).then(|| label.as_str().to_owned())
        }
        _ => None,
    })
}

#[test]
fn every_choice_of_every_editor_fits() {
    let Screen::Control(base) = example("control-screen") else { panic!("the Control Screen") };
    fn all<T: Choice>(editor: fn(T) -> Editor) -> Vec<Editor> {
        T::ALL.iter().map(|value| editor(*value)).collect()
    }
    let editors = [
        all(Editor::WhiteBalance), all(Editor::Focus), all(Editor::Aperture), all(Editor::Shutter), all(Editor::Exposure), all(Editor::Metering),
        all(Editor::Drive), all(Editor::Flash), all(Editor::DynamicRange), all(Editor::Film),
        Iso::ALL.iter().map(|iso| Editor::Sensitivity(IsoChoice::Fixed(*iso))).chain([Editor::Sensitivity(IsoChoice::Auto)]).collect(),
    ].concat();
    for editor in editors {
        let screen = ControlScreen::new(*base.settings(), base.card, base.battery, base.not_kept, ControlFocus::Editor(editor)).expect("an editor of every position");
        let list = laid_out(&Screen::Control(screen));
        assert!(!list.overflowed(), "{editor:?} leaves shapes out");
        assert_eq!(overrun(&list), None, "{editor:?}: a text leaves its tile");
        for command in list.commands() {
            assert!(command.bounds().is_empty() || Rect::PANEL.contains(command.bounds()), "{editor:?} leaves the panel: {command:?}");
        }
    }
}

/// A little-endian block with one directory behind the first.
fn exif_block() -> Vec<u8> {
    let mut block = b"II*\0\x08\0\0\0".to_vec();
    let half = |block: &mut Vec<u8>, value: u16| block.extend(value.to_le_bytes());
    let word = |block: &mut Vec<u8>, value: u32| block.extend(value.to_le_bytes());
    let entry = |block: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32| {
        half(block, tag);
        half(block, kind);
        word(block, count);
        word(block, value);
    };
    half(&mut block, 1);
    entry(&mut block, 0x8769, 4, 1, 26);
    word(&mut block, 0);
    const VALUES: u32 = 26 + 2 + 5 * 12 + 4;
    half(&mut block, 5);
    entry(&mut block, 0x829a, 5, 1, VALUES);
    entry(&mut block, 0x829d, 5, 1, VALUES + 8);
    entry(&mut block, 0x8827, 3, 1, 1600);
    entry(&mut block, 0x9003, 2, 20, VALUES + 24);
    entry(&mut block, 0x9204, 10, 1, VALUES + 16);
    word(&mut block, 0);
    for value in [10, 1000, 450, 100, -67i32 as u32, 100] {
        word(&mut block, value);
    }
    block.extend(b"2026:10:09 11:01:33\0");
    block
}

#[test]
fn the_exposure_is_read_from_the_file_and_damage_only_leaves_fields_out() {
    let block = exif_block();
    let whole = Exposed::read(&block);
    assert_eq!((whole.shutter, whole.aperture), (ShutterSpeed::named("1/100"), Aperture::named("F4.5")));
    assert_eq!((whole.iso, whole.compensation), (Iso::named("1600"), Stops::from_thirds(-2)));
    assert_eq!(whole.date.map(|date| date.as_str().to_owned()), Some("2026-10-09".into()));
    assert_eq!(whole.time.map(|time| time.as_str().to_owned()), Some("11:01".into()));
    for length in 0..block.len() {
        Exposed::read(&block[..length]);
    }
    for at in 0..block.len() {
        let mut damaged = block.clone();
        damaged[at] = 0xff;
        Exposed::read(&damaged);
        damaged[at] = 0;
        Exposed::read(&damaged);
    }
}

#[test]
fn the_menu_offers_every_choice_of_its_settings_and_each_fits() {
    let Screen::Control(base) = example("control-screen") else { panic!("the Control Screen") };
    let rows = Group::ALL.iter().flat_map(|group| group.lines()).filter_map(|line| match *line { Line::Setting(row) => Some(row), Line::Clock | Line::Bank | Line::Store | Line::FocalLength | Line::Shift(_) => None });
    for row in rows {
        let setting = SETTINGS.get(row.property(base.settings())).expect("a setting of the table");
        let mut code = row.moved(StoredCode(u16::MAX), 0);
        let mut offered = vec![code];
        while row.moved(code, 1) != code {
            code = row.moved(code, 1);
            offered.push(code);
        }
        let allowed = (0..100).map(StoredCode).filter(|code| setting.allows(*code)).count();
        assert!(offered.len() == allowed && offered.iter().all(|code| setting.allows(*code)), "{row:?} offers {offered:?}");
        for code in offered {
            let list = laid_out(&Screen::Menu(gallery::menu(base.settings(), MenuFocus::Editing(row, code))));
            assert!(!list.overflowed(), "{row:?} leaves shapes out");
            assert_eq!(overrun(&list), None, "{row:?}: a text leaves its line");
        }
    }
}

#[test]
fn the_shift_s_mark_stands_apart_for_each_step_and_its_words_fit() {
    let Screen::Control(base) = example("control-screen") else { panic!("the Control Screen") };
    let shown = |shift| laid_out(&Screen::Menu(gallery::menu(base.settings(), MenuFocus::Shift(Shifted::WhiteBalance, shift))));
    let none = ColorShift::default();
    for (red, blue) in [(9, 9), (-9, -9), (1, 0), (0, 1), (-1, 0), (0, -1)] {
        let list = shown(none.moved(red, blue));
        assert!(!list.overflowed());
        assert_eq!(overrun(&list), None);
        assert!(texts(&Screen::Menu(gallery::menu(base.settings(), MenuFocus::Shift(Shifted::WhiteBalance, none.moved(red, blue))))) != texts(&Screen::Menu(gallery::menu(base.settings(), MenuFocus::Shift(Shifted::WhiteBalance, none)))));
    }
    assert_eq!(none.moved(20, -20), none.moved(9, -9), "the pad ends at its edge");
}

#[test]
fn a_state_shows_only_when_it_is_not_the_default() {
    let standard = texts(&example("live-view-standard"));
    assert!(standard.contains(&"VELVIA".into()) && standard.contains(&"DR200".into()));
    let defaults = texts(&example("live-view-focus-locked"));
    assert!(!defaults.iter().any(|text| text == "PROVIA" || text.starts_with("DR")));
}

#[test]
fn a_fault_replaces_the_frames_and_names_its_remedy() {
    let shown = texts(&example("fault-card"));
    assert!(shown.contains(&"CARD ERROR".into()) && shown.contains(&"Reinsert or format".into()));
    assert!(!shown.contains(&"412".into()));
}

#[test]
fn a_high_dynamic_range_needs_its_sensitivity() {
    let fixed = |name| Sensitivity::Fixed(Iso::named(name).expect("an ISO step"));
    let needs = |name| Err(RangeNeeds(Iso::named(name).expect("an ISO step")));
    assert_eq!(Gain::new(fixed("320"), DynamicRange::Dr200), needs("400"));
    assert!(Gain::new(fixed("400"), DynamicRange::Dr200).is_ok());
    assert_eq!(Gain::new(fixed("640"), DynamicRange::Dr400), needs("800"));
    assert!(Gain::new(fixed("800"), DynamicRange::Dr400).is_ok());
}

/// The owner's logged settings changes: `reports/settings-byte-map-150.md` section 3.
#[test]
fn stored_codes_read_as_the_menus_showed_them() {
    let iso = |name| Some(Sensitivity::Fixed(Iso::named(name).expect("an ISO step")));
    let code = StoredCode;
    assert_eq!(Sensitivity::from_codes(code(1), code(8)), iso("200"));
    assert_eq!(Sensitivity::from_codes(code(1), code(23)), iso("6400"));
    assert_eq!(Sensitivity::from_codes(code(1), code(26)), iso("H25600"));
    assert_eq!(Sensitivity::from_codes(code(0), code(2)), Some(Sensitivity::Auto { picked: None }));
    assert_eq!(DynamicRange::from_code(code(1)), Some(DynamicRange::Dr100));
    assert_eq!(Drive::from_code(code(1)), None);
    assert_eq!(WhiteBalance::from_code(code(1)), Some(WhiteBalance::Fine));
    assert_eq!(FocusMode::from_code(code(2)), Some(FocusMode::Area));
    assert_eq!(FocusMode::from_code(code(3)), Some(FocusMode::Continuous));
    let raw_and_fine = ImageFormat::Jpeg { size: ImageSize::Small, aspect: Aspect::Wide, quality: JpegQuality::Fine, with_raw: true };
    assert_eq!(ImageFormat::from_codes(code(2), code(2), code(2)), Some(raw_and_fine));
}

/// Every code the table lists has a choice, so an editor reaches all of 0.1's values.
#[test]
fn an_editor_reaches_every_code_of_the_settings_table() {
    fn reaches_all<T: Stored + std::fmt::Debug>() {
        match T::SETTING.codes {
            Codes::Listed(codes) => assert!(codes.iter().all(|code| T::from_code(*code).is_some()), "{:?}", T::SETTING.id),
            Codes::Range(first, last) => assert!(T::from_code(first).is_some() && T::from_code(last).is_some(), "{:?}", T::SETTING.id),
        }
    }
    reaches_all::<WhiteBalance>();
    reaches_all::<FocusMode>();
    reaches_all::<Metering>();
    reaches_all::<Drive>();
    reaches_all::<FlashMode>();
    reaches_all::<DynamicRange>();
    reaches_all::<FilmSimulation>();
    reaches_all::<ImageSize>();
    reaches_all::<Aspect>();
    reaches_all::<ShutterSpeed>();
    reaches_all::<Stops>();
}

/// Codes as read from the image, at the commit `0xd4fc74`.
#[test]
fn applying_a_value_commits_the_property_of_its_mode() {
    let Screen::Control(screen) = example("control-screen") else { panic!("a Control Screen") };
    let shutter = ShutterSpeed::named("30\"").expect("a speed");
    let manual = Shooting::Dial(Exposure::Manual { shutter, aperture: None, deviation: None });
    let settings = Settings { shooting: manual, ..*screen.settings() };
    let commits = |value, effect| settings.changes(value, effect).iter().map(|change| (change.property.0, change.code.0)).collect::<Vec<_>>();
    assert_eq!(commits(Editor::Shutter(shutter), Effect::Alone), [(0x1cf, 1)]);
    assert_eq!(commits(Editor::Aperture(Aperture::named("F5.6").expect("a step")), Effect::Alone), [(0x1cb, 560)]);
    let low = Editor::Sensitivity(IsoChoice::Fixed(Iso::named("200").expect("a step")));
    assert_eq!(commits(low, Effect::LowersRange(DynamicRange::Dr100)), [(0x104, 1), (0x141, 8)]);
}

/// The property service with the table's defaults. Its commit treats ISO as stock's at `0xd51e70`: only row 27 is AUTO.
struct Properties(std::collections::HashMap<u16, StoredCode>);

impl Properties {
    fn new() -> Self {
        let codes = SETTINGS.iter().map(|setting| (setting.id.0, setting.default.unwrap_or(StoredCode(1)))).collect();
        Self(codes)
    }
    fn commit(&mut self, change: Change) {
        self.0.insert(change.property.0, change.code);
        if change.property.0 == 0x141 {
            const AUTO_ROW: u16 = 0x1b;
            let is_fixed = change.code.0 != AUTO_ROW;
            self.0.insert(0x146, StoredCode(is_fixed.into()));
            if !is_fixed {
                // Stock keeps the code of the limit, 6400 down to 400, for the maximum in `0x152`.
                let limit = [4, 3, 2, 1, 5][usize::from(self.0[&0x152].0)];
                self.0.insert(0x141, StoredCode(limit));
            }
        }
    }
    fn read(&self, mode: ExposureMode) -> Result<Settings, Change> {
        let live = LiveExposure { shutter: 6000, aperture: 560, deviation: 2, sensitivity: 400, fixed_iso: 0, film: 0, scene: 0, flash: Lever::Raised };
        Settings::read(mode, live, |property| self.0[&property.0])
    }
}

#[test]
fn an_applied_value_is_read_back_from_the_property_service() {
    let modes = [ExposureMode::Program, ExposureMode::ShutterPriority, ExposureMode::AperturePriority, ExposureMode::Manual];
    let tiles = [Tile::WhiteBalance, Tile::Focus, Tile::Shutter, Tile::Exposure, Tile::Sensitivity, Tile::Metering, Tile::Drive,
        Tile::Flash, Tile::DynamicRange, Tile::Film, Tile::Format];
    for (mode, tile) in modes.into_iter().flat_map(|mode| tiles.map(|tile| (mode, tile))) {
        for steps in [-128, -1, 1, 3, 127] {
            let mut properties = Properties::new();
            let settings = properties.read(mode).expect("the defaults");
            let Some(editor) = Editor::open(&settings, tile) else { continue };
            let value = editor.moved(&settings, steps);
            let Ok(effect) = settings.effect_of(value) else { continue };
            settings.changes(value, effect).iter().for_each(|change| properties.commit(change));
            let applied = properties.read(mode).expect("the applied value");
            assert_eq!(Editor::open(&applied, tile), Some(value), "{mode:?}, {steps} steps");
        }
    }
}

#[test]
fn the_flash_offers_the_modes_of_the_position_and_none_while_it_is_down() {
    use FlashMode::*;
    let offered = |mode| {
        let settings = Properties::new().read(mode).expect("the defaults");
        let first = Editor::open(&settings, Tile::Flash).expect("a raised flash").moved(&settings, -9);
        let mut modes: Vec<Editor> = (0..5).map(|steps| first.moved(&settings, steps)).collect();
        modes.dedup();
        modes
    };
    let editors = |modes: &[FlashMode]| modes.iter().map(|mode| Editor::Flash(*mode)).collect::<Vec<_>>();
    assert_eq!(offered(ExposureMode::Program), editors(&[Auto, Forced, Suppressed, Slow, Rear]));
    assert_eq!(offered(ExposureMode::AperturePriority), editors(&[Forced, Slow, Rear]));
    assert_eq!(offered(ExposureMode::ShutterPriority), editors(&[Forced, Rear]));
    assert_eq!(offered(ExposureMode::Manual), editors(&[Forced, Rear]));
    let down = LiveExposure { shutter: 6000, aperture: 560, deviation: 0, sensitivity: 0, fixed_iso: 0, film: 0, scene: 0, flash: Lever::Lowered };
    let properties = Properties::new();
    let settings = Settings::read(ExposureMode::Program, down, |property| properties.0[&property.0]).expect("the defaults");
    assert_eq!(Editor::open(&settings, Tile::Flash), None);
}

/// The code of a night picture is left over in the word when the dial turns from SR+ to AUTO.
#[test]
fn only_sr_plus_names_the_scene_it_recognizes() {
    let properties = Properties::new();
    let scene = |program, code| {
        let live = LiveExposure { shutter: 0, aperture: 0, deviation: 0, sensitivity: 0, fixed_iso: 2, film: 0, scene: code, flash: Lever::Lowered };
        let settings = Settings::read_automatic(program, live, |property| properties.0.get(&property.0).copied().unwrap_or(StoredCode(0))).expect("the defaults");
        let Shooting::Automatic { scene, .. } = settings.shooting else { panic!("an automatic program") };
        scene
    };
    assert_eq!(scene(AutomaticProgram::SceneRecognition, 0x0d), Some(RecognizedScene::Night));
    assert_eq!(scene(AutomaticProgram::SceneRecognition, 0), None, "it works as AUTO");
    assert_eq!(scene(AutomaticProgram::Auto, 0x0d), None);
}

/// Stock at AUTO: 2 in the word while its screen showed AUTO 800, and a flash mode of its own.
#[test]
fn the_automatic_programs_leave_the_focus_the_files_and_the_flash_to_choose() {
    let mut properties = Properties::new();
    properties.0.insert(0x1ef, StoredCode(1));
    properties.0.insert(0x209, StoredCode(0));
    let live = LiveExposure { shutter: 400, aperture: 0, deviation: 0, sensitivity: 0, fixed_iso: 2, film: 0, scene: 0, flash: Lever::Raised };
    let read = |program| Settings::read_automatic(program, live, |property| properties.0[&property.0]).expect("the defaults");
    let auto = read(AutomaticProgram::Auto);
    let Shooting::Automatic { iso_limit, .. } = auto.shooting else { panic!("an automatic program") };
    assert_eq!(iso_limit, Iso::named("800"));
    assert_eq!(Editor::open(&auto, Tile::Flash), Some(Editor::Flash(FlashMode::Forced)));
    let open = |settings: &Settings, tiles: [Tile; 6]| tiles.map(|tile| Editor::open(settings, tile).is_some());
    let tiles = [Tile::Focus, Tile::Format, Tile::WhiteBalance, Tile::Sensitivity, Tile::Film, Tile::Exposure];
    assert_eq!(open(&auto, tiles), [true, true, false, false, false, false]);
    assert_eq!(open(&read(AutomaticProgram::SceneRecognition), tiles), [false, true, false, false, false, false]);
}

/// Stock's DR bracket showed ISO 800 over a stored ISO 200, with 16 in the word.
#[test]
fn the_iso_in_use_is_shown_where_stock_raised_it() {
    let properties = Properties::new();
    let live = |fixed_iso| LiveExposure { shutter: 6000, aperture: 560, deviation: 0, sensitivity: 0, fixed_iso, film: 0, scene: 0, flash: Lever::Lowered };
    for (word, name) in [(10, "200"), (13, "400"), (16, "800"), (25, "6400")] {
        let settings = Settings::read(ExposureMode::ShutterPriority, live(word), |property| properties.0[&property.0]).expect("the defaults");
        assert_eq!(settings.gain.sensitivity(), Sensitivity::Fixed(Iso::named(name).expect("a step")));
    }
}

#[test]
fn codes_this_version_leaves_out_are_replaced_until_the_settings_can_be_read() {
    let mut properties = Properties::new();
    let (burst, tracking, dr400) = ((0x1b1, 1), (0x129, 5), (0x104, 3));
    for (property, code) in [burst, tracking, dr400] {
        properties.0.insert(property, StoredCode(code));
    }
    let settings = (0..8).find_map(|_| properties.read(ExposureMode::Program).map_err(|change| properties.commit(change)).ok()).expect("readable");
    assert!(matches!(settings.release, Release::Single { .. }));
    assert_eq!(settings.gain.range(), DynamicRange::Dr100);
    assert_eq!(settings.gain.sensitivity(), Sensitivity::Fixed(Iso::named("200").expect("a step")));
}

/// The record of an emulated stock boot in S, whose screen showed 60 and ISO 200, with an aperture and an ISO put in.
#[test]
fn stocks_live_words_read_as_its_screen_shows_them() {
    let live = LiveExposure { shutter: 6000, aperture: 350, deviation: -4, sensitivity: 200, fixed_iso: 0, film: 0, scene: 0, flash: Lever::Raised };
    assert_eq!(live.shutter(), ShutterSpeed::named("1/60"));
    assert_eq!(live.aperture(), Aperture::named("F3.5"));
    assert_eq!(live.deviation(), Stops::from_thirds(-4));
    assert_eq!(live.sensitivity(), Iso::named("200"));
    for (words, label) in [(-3000, "30\""), (-250, "2.5\""), (-100, "1\""), (130, "1/1.3"), (250, "1/2.5"), (400_000, "1/4000")] {
        assert_eq!(LiveExposure { shutter: words, ..live }.shutter(), ShutterSpeed::named(label));
    }
    assert_eq!(LiveExposure { aperture: 380, ..live }.aperture(), Aperture::named("F4.0"));
}

#[test]
fn a_live_word_outside_the_steps_shows_no_value() {
    let live = LiveExposure { shutter: 0, aperture: 0, deviation: 7, sensitivity: 0, fixed_iso: 0, film: 0, scene: 0, flash: Lever::Raised };
    assert_eq!((live.shutter(), live.aperture(), live.deviation(), live.sensitivity()), (None, None, None, None));
}

/// Stock's word on a card with an error, read on the body: warning 0x13.
#[test]
fn stocks_warnings_name_the_fault_and_the_gravest_comes_first() {
    assert_eq!(Warnings(0).fault(), None);
    assert_eq!(Warnings(0x0008_0000).fault(), Some(Fault::CardError));
    assert_eq!(Warnings(1 << 0x11).fault(), Some(Fault::NoCard));
    assert_eq!(Warnings(1 << 0x11 | 1 << 0x1b).fault(), Some(Fault::LensControlError));
    assert_eq!(Warnings(1 << 0x27 | 1 << 0x08).fault(), None);
}

#[test]
fn every_reason_that_settings_are_not_kept_fits_and_is_shown() {
    assert_eq!(NotKept::from_word(0), None);
    let Screen::Control(base) = example("control-screen") else { panic!("a Control Screen") };
    let mut shown: Vec<String> = Vec::new();
    for word in 1..=16 {
        let focus = ControlFocus::Tile(Tile::Film);
        let screen = ControlScreen::new(*base.settings(), base.card, base.battery, NotKept::from_word(word), focus).expect("a tile");
        let screen = Screen::Control(screen);
        let list = laid_out(&screen);
        assert_eq!(overrun(&list), None, "{word}");
        shown.extend(texts(&screen).into_iter().filter(|text| !texts(&Screen::Control(base.clone())).contains(text)));
    }
    let distinct = shown.iter().collect::<std::collections::HashSet<_>>();
    assert_eq!((shown.len(), distinct.len()), (16, 15), "{shown:?}");
}

#[test]
fn frames_left_stop_at_four_digits() {
    assert_eq!(FramesLeft::from_count(99_999), FramesLeft(9999));
    assert_eq!(FramesLeft::from_count(412), FramesLeft(412));
}
#[test]
fn the_control_screen_opens_on_the_bank_at_c_only() {
    let opened = |name: &str| {
        let Screen::Control(screen) = example(name) else { panic!("{name} is a Control Screen") };
        let left_on = OpenTile::new(Tile::Film).expect("a tile of every position");
        ControlScreen::opened(*screen.settings(), screen.card, screen.battery, screen.not_kept, left_on).focus()
    };
    assert_eq!(opened("control-screen-custom-bank"), ControlFocus::Tile(Tile::Bank));
    assert_eq!(opened("control-screen"), ControlFocus::Tile(Tile::Film));
    let Screen::Control(at_m) = example("control-screen") else { panic!("the Control Screen") };
    assert_eq!(ControlScreen::new(*at_m.settings(), at_m.card, at_m.battery, at_m.not_kept, ControlFocus::Tile(Tile::Bank)), None);
}

#[test]
fn compensation_ends_at_two_stops() {
    assert!(Stops::from_thirds(6).is_some() && Stops::from_thirds(-6).is_some());
    assert_eq!((Stops::from_thirds(7), Stops::from_thirds(-7)), (None, None));
}

#[test]
fn a_lower_sensitivity_takes_the_dynamic_range_with_it() {
    let Screen::Control(at_c) = example("control-screen-custom-bank") else { panic!("a Control Screen") };
    let iso = |name| Editor::Sensitivity(IsoChoice::Fixed(Iso::named(name).expect("an ISO step")));
    assert_eq!(at_c.settings().effect_of(iso("200")), Ok(Effect::LowersRange(DynamicRange::Dr100)));
    assert_eq!(at_c.settings().effect_of(iso("400")), Ok(Effect::Alone));
    let Screen::Control(at_m) = example("control-screen") else { panic!("a Control Screen") };
    assert!(at_m.settings().effect_of(Editor::DynamicRange(DynamicRange::Dr400)).is_err());
}
