//! Layouts, in panel pixels, after `reports/modern-ui-proposal.md` section 6.

use crate::entry_name::{EntryName, NamePlace};
use crate::menu::{ClockField, Group, Line, Menu, MenuFocus, RowLocked};
use crate::shift::{ColorShift, Shifted};
use crate::state::*;
use crate::theme::*;
use crate::stored::{offered, Stored};
use crate::values::*;
use xm1_clock_chip::calendar::DateTime;
use ui_drawing::{Align, Colour, DisplayList, Face, Label, Point, Radius, Rect, Short, Stroke};

const DASH: &str = "\u{2014}";

pub(crate) const fn at(x: i16, y: i16) -> Point {
    Point { x, y }
}

impl Screen {
    /// Replaces `list` with this screen's shapes.
    pub fn lay_out(&self, list: &mut DisplayList) {
        list.clear();
        match self {
            Self::LiveView(view) => view.lay_out(list),
            Self::Control(screen) => control(list, screen),
            Self::Menu(shown) => menu(list, shown),
            Self::Playback(shown) => crate::playback::playback(list, shown),
            Self::FocusArea(area) => focus_area(list, *area),
            Self::Countdown(left) => countdown(list, *left),
            Self::WhiteBalance(step) => white_balance(list, *step),
            Self::NotInThisVersion(position) => excluded(list, *position),
            Self::NoSettingsAtC => position_notice(list, "C", "No settings at C yet"),
            Self::Waiting => {}
            Self::Storing => {
                list.fill(Rect::new(610, 6, 104, 32), Radius::new(6), BACKGROUND);
                list.text(at(700, 30), Align::End, ROW, ACCENT, "SAVING");
            }
            Self::Restart(reason) => notice(list, "Restart needed. Switch the camera off.", restart_words(*reason)),
            Self::DialUnknown => notice(list, "Turn the mode dial to a position", "The camera cannot read it yet."),
        }
    }
}

impl LiveView {
    /// Replaces `list` with this screen's shapes.
    pub fn lay_out(&self, list: &mut DisplayList) {
        list.clear();
        live_view(list, self);
    }
}

pub(crate) fn band(list: &mut DisplayList, top: i16, height: i16) {
    list.fill(Rect::new(0, top, Rect::PANEL.right, height), Radius::SQUARE, BAND);
}

fn mode_letter(shooting: &Shooting) -> &'static str {
    let letter = |exposure: &Exposure| match exposure {
        Exposure::Program { .. } => "P",
        Exposure::ShutterPriority { .. } => "S",
        Exposure::AperturePriority { .. } => "A",
        Exposure::Manual { .. } => "M",
    };
    match shooting {
        Shooting::Dial(exposure) => letter(exposure),
        Shooting::Custom { .. } => "C",
        Shooting::Automatic { program: AutomaticProgram::Auto, .. } => "AUTO",
        Shooting::Automatic { program: AutomaticProgram::SceneRecognition, .. } => "SR+",
    }
}

fn shutter(shooting: &Shooting) -> Option<ShutterSpeed> {
    match *shooting {
        Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => match exposure {
            Exposure::Program { shutter, .. } | Exposure::AperturePriority { shutter, .. } => shutter,
            Exposure::ShutterPriority { shutter, .. } | Exposure::Manual { shutter, .. } => Some(shutter),
        },
        Shooting::Automatic { shutter, .. } => shutter,
    }
}

fn aperture(shooting: &Shooting) -> Option<Aperture> {
    match *shooting {
        Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => match exposure {
            Exposure::Program { aperture, .. } | Exposure::ShutterPriority { aperture, .. }
            | Exposure::AperturePriority { aperture, .. } | Exposure::Manual { aperture, .. } => aperture,
        },
        Shooting::Automatic { aperture, .. } => aperture,
    }
}

/// Where the exposure scale's pointer stands.
fn pointer(shooting: &Shooting) -> Option<Stops> {
    match *shooting {
        Shooting::Dial(exposure) | Shooting::Custom { exposure, .. } => match exposure {
            Exposure::Program { compensation, .. } | Exposure::ShutterPriority { compensation, .. }
            | Exposure::AperturePriority { compensation, .. } => Some(compensation),
            Exposure::Manual { deviation, .. } => deviation,
        },
        Shooting::Automatic { .. } => None,
    }
}

fn or_dash<T: Choice>(value: Option<T>) -> Label {
    value.map_or(DASH.into(), T::label)
}

fn iso_words(shooting: &Shooting, sensitivity: Sensitivity) -> Option<Label> {
    let words = Short::default().text("ISO ").text(iso(sensitivity).as_str());
    match (shooting, sensitivity) {
        (Shooting::Automatic { iso_limit, .. }, Sensitivity::Auto { picked: None }) => iso_limit.map(|limit| words.text(" ").text(limit.label().as_str()).into()),
        _ => Some(words.into()),
    }
}

fn iso(sensitivity: Sensitivity) -> Label {
    match sensitivity {
        Sensitivity::Fixed(iso) => iso.label(),
        Sensitivity::Auto { picked: Some(iso) } => Short::default().text("A").text(iso.label().as_str()).into(),
        Sensitivity::Auto { picked: None } => "AUTO".into(),
    }
}

fn battery(list: &mut DisplayList, corner: Point, state: Battery) {
    let colour = if state == Battery::Low { FAULT } else { TEXT };
    list.outline(Rect::new(corner.x, corner.y, 34, 16), Radius::new(3), Stroke(2), colour);
    list.fill(Rect::new(corner.x + 34, corner.y + 5, 3, 6), Radius::SQUARE, colour);
    let bars = match state { Battery::Full => 3, Battery::TwoThirds => 2, Battery::Low => 1 };
    for bar in 0..3 {
        if bar < bars {
            list.fill(Rect::new(corner.x + 4 + 9 * bar, corner.y + 4, 8, 8), Radius::SQUARE, colour);
        } else {
            list.nothing();
        }
    }
}

/// A scale from -2 to +2 stops, `third` pixels a third of a stop.
fn exposure_scale(list: &mut DisplayList, centre: Point, third: i16, value: Option<Stops>, colour: Colour) {
    let limit = i16::from(Stops::LIMIT);
    list.fill(Rect::new(centre.x - limit * third - 1, centre.y - 1, 2 * limit * third + 2, 2), Radius::SQUARE, colour);
    for step in -limit..=limit {
        let height = if step % 3 == 0 { 11 } else { 5 };
        list.fill(Rect::new(centre.x + step * third - 1, centre.y - 1 - height, 2, height), Radius::SQUARE, colour);
    }
    for (stop, label) in (-2i16..).zip(["-2", "-1", "0", "+1", "+2"]) {
        list.text(at(centre.x + stop * 3 * third, centre.y + 21), Align::Middle, CAPTION, SECONDARY, label);
    }
    match value {
        Some(value) => {
            list.text(at(centre.x + i16::from(value.thirds()) * third, centre.y - 14), Align::Middle, CAPTION, ACCENT, "\u{25bc}");
        }
        None => list.nothing(),
    }
}

/// The band at the bottom of live view.
/// AUTO and SR+ show a value only once the camera has chosen it.
fn exposure_line(list: &mut DisplayList, shooting: &Shooting, sensitivity: Sensitivity) {
    let empty = if matches!(shooting, Shooting::Automatic { .. }) { None } else { Some(Label::from(DASH)) };
    let shutter = shutter(shooting).map(Choice::label).or(empty);
    let aperture = aperture(shooting).map(Choice::label).or(empty);
    band(list, 412, 68);
    for (left, face, value) in [(24, ITEM, shutter), (140, ITEM, aperture), (230, ROW, iso_words(shooting, sensitivity))] {
        match value {
            Some(value) => { list.text(at(left, 456), Align::Start, face, TEXT, value); }
            None => list.nothing(),
        }
    }
}

const FOCUS_CELL: (i16, i16) = (68, 52);
const FOCUS_GRID: Rect = Rect::new(122, 58, FOCUS_CELL.0 * FocusArea::CELLS as i16, FOCUS_CELL.1 * FocusArea::CELLS as i16);

fn focus_frame(area: FocusArea) -> Rect {
    let (width, height) = match area.size {
        AreaSize::Percent50 => (34, 26),
        AreaSize::Percent75 => (52, 40),
        AreaSize::Percent100 => FOCUS_CELL,
        AreaSize::Percent125 => (86, 64),
        AreaSize::Percent150 => (102, 78),
    };
    let centre = |start: i16, cell: i16, index: u8| start + cell * i16::from(index) + cell / 2;
    Rect::new(
        centre(FOCUS_GRID.left, FOCUS_CELL.0, area.column()) - width / 2,
        centre(FOCUS_GRID.top, FOCUS_CELL.1, area.row()) - height / 2,
        width,
        height,
    )
}

fn live_view(list: &mut DisplayList, view: &LiveView) {
    match view.readiness {
        Readiness::Ready { focus, .. } if view.marks == LiveMarks::FrameOnly => {
            focus_marks(list, focus);
            if let Some(words) = view.shutter.words() {
                band(list, 0, 44);
                list.text(at(700, 30), Align::End, ROW, ACCENT, words);
            }
            return;
        }
        Readiness::Ready { frames, film, focus } => {
            if view.marks == LiveMarks::ValuesAndLines {
                guidelines(list, view.guidelines);
            }
            band(list, 0, 44);
            let mut end = list.text(at(20, 31), Align::Start, ITEM, TEXT, mode_letter(&view.shooting));
            // A state shows only when it is not the default.
            let entry = match &view.shooting { Shooting::Custom { bank, .. } => bank.current_name().map(Label::from), Shooting::Automatic { scene, .. } => scene.map(|scene| scene.words().into()), _ => None };
            let film = (film != FilmSimulation::Provia).then(|| film.label());
            let range = match view.gain.range() {
                _ if matches!(view.shooting, Shooting::Automatic { .. }) => None,
                DynamicRange::Dr100 => None,
                DynamicRange::Auto => Some("DR AUTO"),
                DynamicRange::Dr200 => Some("DR200"),
                DynamicRange::Dr400 => Some("DR400"),
            };
            for label in [entry, film, range.map(Label::from)] {
                match label {
                    Some(label) => end = list.text(at(end.x + 18, 30), Align::Start, ROW, TEXT, label),
                    None => list.nothing(),
                }
            }
            match view.not_kept {
                Some(_) => { list.text(at(end.x + 18, 30), Align::Start, ROW, ACCENT, "NOT SAVED"); }
                None => list.nothing(),
            }
            let (card, colour) = match (view.shutter.words(), frames.0) {
                (Some(words), _) => (Short::default().text(words), ACCENT),
                (None, 0) => (Short::default().number(0), FAULT),
                (None, left) => (Short::default().number(left.into()), TEXT),
            };
            list.text(at(650, 30), Align::End, ROW, colour, card);
            battery(list, at(664, 14), view.battery);
            focus_marks(list, focus);
        }
        Readiness::Blocked(fault) => fault_banner(list, fault),
    }
    exposure_line(list, &view.shooting, view.gain.sensitivity());
    if !matches!(view.shooting, Shooting::Automatic { .. }) {
        exposure_scale(list, at(560, 440), 19, pointer(&view.shooting), TEXT);
    }
}

fn focus_marks(list: &mut DisplayList, focus: Focus) {
    match focus {
        Focus::Auto { area, state } => {
            let colour = match state { FocusState::Idle => TEXT, FocusState::Locked => CONFIRMED, FocusState::Failed => FAULT };
            list.outline(focus_frame(area), Radius::new(2), Stroke(2), colour);
        }
        Focus::Chosen => {
            list.fill(Rect::new(342, 239, 36, 2), Radius::SQUARE, TEXT);
            list.fill(Rect::new(359, 222, 2, 36), Radius::SQUARE, TEXT);
        }
        Focus::Overlaid => list.nothing(),
        Focus::Manual { area, magnified, units, marks } => {
            if magnified {
                list.text(at(360, 346), Align::Middle, CAPTION, ACCENT, "MAGNIFIED");
            } else {
                list.outline(magnifier_frame(area), Radius::new(2), Stroke(2), TEXT);
            }
            distance_bar(list, units, marks);
        }
    }
}

fn guidelines(list: &mut DisplayList, lines: Guidelines) {
    /// The end of the bar above and the start of the one below.
    const BARS: (i16, i16) = (44, 412);
    let (columns, rows): (i16, i16) = match lines {
        Guidelines::ThreeByThree => (3, 3),
        Guidelines::SixByFour => (6, 4),
        Guidelines::HdFrame => {
            const TOP: i16 = 37;
            for y in [TOP, Rect::PANEL.bottom - TOP - 1] {
                list.fill(Rect::new(0, y, Rect::PANEL.right, 1), Radius::SQUARE, GRID_LINE);
            }
            return;
        }
    };
    for column in 1..columns {
        list.fill(Rect::new(Rect::PANEL.right / columns * column, BARS.0, 1, BARS.1 - BARS.0), Radius::SQUARE, GRID_LINE);
    }
    for row in 1..rows {
        list.fill(Rect::new(0, Rect::PANEL.bottom / rows * row, Rect::PANEL.right, 1), Radius::SQUARE, GRID_LINE);
    }
}

/// The size stock draws it with.
fn magnifier_frame(area: FocusArea) -> Rect {
    const SIZE: (i16, i16) = (180, 120);
    let cell = focus_frame(area);
    Rect::new((cell.left + cell.right - SIZE.0) / 2, (cell.top + cell.bottom - SIZE.1) / 2, SIZE.0, SIZE.1)
}

/// Stock's bar, with the numbers where its pictures `0x6dd` and `0x6dc` have them.
fn distance_bar(list: &mut DisplayList, units: DistanceUnits, marks: Option<DistanceMarks>) {
    /// Of the places below.
    const FULL: i16 = 560;
    const BAR: Rect = Rect::new(80, 392, FULL, 8);
    let (numbers, unit): (&[(i16, &'static str)], _) = match units {
        DistanceUnits::Meters => (&[(10, "0.1"), (66, "0.5"), (152, "1"), (232, "1.5"), (312, "2"), (396, "3"), (462, "5"), (511, "10")], "m"),
        DistanceUnits::Feet => (&[(10, "0.3"), (84, "2"), (134, "3"), (234, "5"), (330, "7"), (396, "10"), (451, "15"), (506, "30")], "ft"),
    };
    band(list, 358, 54);
    list.text(at(24, 382), Align::Start, CAPTION, SECONDARY, unit);
    for (place, number) in numbers {
        list.text(at(BAR.left + place, 382), Align::Middle, CAPTION, TEXT, *number);
    }
    list.fill(BAR, Radius::new(2), UNAVAILABLE);
    let place = |mark: u8| BAR.left + (i32::from(mark) * i32::from(FULL) / DistanceMarks::BAR as i32) as i16;
    match marks {
        Some(DistanceMarks { focused, nearest, farthest }) => {
            let (from, to) = (place(nearest), place(farthest));
            list.fill(Rect::new(from, BAR.top, (to - from).max(2), BAR.height()), Radius::new(2), SECONDARY);
            list.fill(Rect::new(place(focused) - 2, BAR.top - 4, 4, BAR.height() + 8), Radius::SQUARE, ACCENT);
        }
        None => {
            list.nothing();
            list.nothing();
        }
    }
}

fn fault_words(fault: Fault) -> (&'static str, &'static str) {
    match fault {
        Fault::NoCard => ("NO CARD", "Insert a card"),
        Fault::CardNotInitialized => ("CARD NOT INITIALIZED", "Format the card"),
        Fault::CardProtected => ("PROTECTED CARD", "Unlock the card"),
        Fault::CardFull => ("MEMORY FULL", "Change the card"),
        Fault::CardError => ("CARD ERROR", "Reinsert or format"),
        Fault::WriteError => ("WRITE ERROR", "Turn off, then on"),
        Fault::FrameNumbersFull => ("FRAME NO. FULL", "Change the card"),
        Fault::NoLens => ("NO LENS", "Attach a lens, or allow shooting without one in the menu"),
        Fault::LensControlError => ("LENS CONTROL ERROR", "Turn off, then on"),
        Fault::LensError => ("LENS ERROR", "Clean the contacts"),
        Fault::TurnOff => ("CAMERA ERROR", "Turn off, then on"),
        Fault::BatteryExhausted => ("BATTERY EMPTY", "Charge the battery"),
        Fault::DeviceLost => ("CAMERA ERROR", "No picture was taken. Turn off, then on."),
        Fault::CardDamaged => ("CARD DAMAGED", "Take the card to a computer. Take no more pictures on it."),
    }
}

fn restart_words(reason: RestartReason) -> &'static str {
    match reason {
        RestartReason::ShutterFailed => "The shutter failed, and the picture is lost.",
        RestartReason::PictureLost => "The last picture is lost.",
        RestartReason::LiveViewLost => "The last picture is saved.",
        RestartReason::LiveViewSilent => "Live view does not answer.",
    }
}

fn fault_banner(list: &mut DisplayList, fault: Fault) {
    let (name, remedy) = fault_words(fault);
    list.fill(Rect::new(0, 0, Rect::PANEL.right, 84), Radius::SQUARE, FAULT);
    list.text(at(20, 36), Align::Start, ITEM, TEXT, name);
    list.text(at(700, 36), Align::End, ROW, TEXT, "Shutter disabled");
    list.text(at(20, 68), Align::Start, ROW, TEXT, remedy);
}

/// The largest of `faces` that writes `label` within `width`, else the last.
fn fitting(faces: &[Face], label: &Label, width: i16) -> Face {
    faces.iter().copied().find(|face| face.width(label.as_str()) <= width).unwrap_or(faces[faces.len() - 1])
}

struct TileLayout {
    tile: Tile,
    rect: Rect,
    name: &'static str,
    /// Offset of the value's baseline from the tile's top.
    baseline: i16,
    faces: &'static [Face],
    filled: bool,
}

const fn open_tile(tile: Tile, name: &'static str, rect: Rect, baseline: i16, faces: &'static [Face]) -> TileLayout {
    TileLayout { tile, rect, name, baseline, faces, filled: false }
}

const fn bottom_tile(tile: Tile, name: &'static str, column: i16) -> TileLayout {
    TileLayout { tile, rect: Rect::new(16 + 116 * column, 356, 108, 80), name, baseline: 49, faces: &[ROW, CAPTION], filled: true }
}

const BANK_TILE: Rect = Rect::new(82, 12, 320, 36);

const TILES: [TileLayout; 12] = [
    open_tile(Tile::WhiteBalance, "WB", Rect::new(14, 62, 210, 58), 50, &[ITEM]),
    open_tile(Tile::Focus, "FOCUS", Rect::new(14, 128, 210, 58), 50, &[ITEM]),
    open_tile(Tile::Aperture, "APERTURE", Rect::new(234, 62, 204, 118), 102, &[HERO, VALUE]),
    open_tile(Tile::Shutter, "SHUTTER", Rect::new(446, 62, 258, 118), 102, &[HERO, VALUE]),
    open_tile(Tile::Sensitivity, "ISO", Rect::new(234, 188, 204, 84), 70, &[VALUE]),
    open_tile(Tile::Exposure, "EXPOSURE", Rect::new(446, 188, 258, 84), 70, &[VALUE]),
    bottom_tile(Tile::Metering, "METERING", 0),
    bottom_tile(Tile::Drive, "DRIVE", 1),
    bottom_tile(Tile::Flash, "FLASH", 2),
    bottom_tile(Tile::DynamicRange, "DR", 3),
    bottom_tile(Tile::Film, "FILM", 4),
    bottom_tile(Tile::Format, "IMAGE", 5),
];

fn tile_value(settings: &Settings, tile: Tile) -> Label {
    match tile {
        Tile::Bank => match &settings.shooting { Shooting::Custom { bank, .. } => bank.current_name().map_or(DASH.into(), Label::from), _ => DASH.into() },
        Tile::WhiteBalance => settings.white_balance.label(),
        Tile::Focus => settings.focus.label(),
        Tile::Aperture => or_dash(aperture(&settings.shooting)),
        Tile::Shutter => or_dash(shutter(&settings.shooting)),
        Tile::Sensitivity => iso(settings.gain.sensitivity()),
        Tile::Exposure => or_dash(pointer(&settings.shooting)),
        Tile::Metering => settings.metering.label(),
        Tile::Drive => settings.release.drive().label(),
        Tile::Flash => match settings.release { Release::Single { flash } if settings.locked(tile).is_none() => flash.mode.label(), _ => FlashMode::Suppressed.label() },
        Tile::DynamicRange => settings.gain.range().label(),
        Tile::Film => settings.film.label(),
        Tile::Format => settings.format.files().into(),
    }
}

impl IsoChoice {
    fn label(self) -> Label {
        match self {
            Self::Fixed(iso) => iso.label(),
            Self::Auto => "AUTO".into(),
        }
    }
}

fn proposed(settings: &Settings, editor: Editor) -> Label {
    match editor {
        Editor::Bank(slot) => match &settings.shooting { Shooting::Custom { bank, .. } => bank.name(slot).into(), _ => DASH.into() },
        Editor::WhiteBalance(value) => value.label(),
        Editor::Focus(value) => value.label(),
        Editor::Aperture(value) => value.label(),
        Editor::Shutter(value) => value.label(),
        Editor::Sensitivity(value) => value.label(),
        Editor::Exposure(value) => value.label(),
        Editor::Metering(value) => value.label(),
        Editor::Drive(value) => value.label(),
        Editor::Flash(value) => value.label(),
        Editor::DynamicRange(value) => value.label(),
        Editor::Film(value) => value.label(),
        Editor::Format(value) => value.files().into(),
    }
}

fn control(list: &mut DisplayList, screen: &ControlScreen) {
    let settings = screen.settings();
    list.fill(Rect::PANEL, Radius::SQUARE, BACKGROUND);
    let mode = mode_letter(&settings.shooting);
    let badge = Rect::new(16, 12, (ITEM.width(mode) + 28).max(56), 36);
    list.fill(badge, Radius::new(6), RAISED);
    list.text(at((badge.left + badge.right) / 2, 39), Align::Middle, ITEM, TEXT, mode);
    let focused = screen.focus().tile();
    let editor = match screen.focus() {
        ControlFocus::Tile(_) => None,
        ControlFocus::Editor(editor) => Some(editor),
    };
    let editing = |tile: Tile| editor.filter(|editor| editor.tile() == tile);
    match settings.shooting {
        Shooting::Custom { .. } => {
            list.fill(BANK_TILE, TILE_RADIUS, SURFACE);
            let (name, colour) = match editing(Tile::Bank) {
                Some(editor) => (proposed(settings, editor), ACCENT),
                None => (tile_value(settings, Tile::Bank), TEXT),
            };
            list.text(at(BANK_TILE.left + 12, 37), Align::Start, ROW, colour, name);
        }
        _ => {
            match screen.not_kept {
                Some(reason) => { list.text(at(325, 36), Align::Middle, CAPTION, ACCENT, not_kept_words(reason)); }
                None => list.nothing(),
            }
            list.nothing();
        }
    }
    match screen.card {
        CardStatus::Frames(frames) => list.text(at(650, 38), Align::End, ROW, TEXT, Short::default().text("SD ").number(frames.0.into())),
        CardStatus::Held(shutter) => list.text(at(650, 38), Align::End, ROW, ACCENT, shutter.words().unwrap_or_default()),
        CardStatus::Fault(fault) => list.text(at(650, 38), Align::End, ROW, FAULT, fault_words(fault).0),
    };
    battery(list, at(664, 22), screen.battery);

    for layout in &TILES {
        tile(list, settings, layout, editing(layout.tile));
    }
    match editor {
        Some(editor) => strip(list, settings, editor),
        None => {
            let scale = pointer(&settings.shooting);
            exposure_scale(list, at(360, 314), 34, scale, if scale.is_some() { TEXT } else { UNAVAILABLE });
        }
    }
    let focused_rect = TILES.iter().find(|layout| layout.tile == focused).map_or(BANK_TILE, |layout| layout.rect);
    list.outline(focused_rect, TILE_RADIUS, FOCUS_STROKE, ACCENT);
    // The bank takes the reason's place at C.
    match (settings.shooting, screen.not_kept, editor) {
        (Shooting::Custom { .. }, Some(reason), None) => list.text(at(360, 464), Align::Middle, CAPTION, ACCENT, not_kept_words(reason)),
        _ => list.text(at(360, 464), Align::Middle, CAPTION, SECONDARY, hint(settings, focused, editor)),
    };
}

fn not_kept_words(reason: NotKept) -> &'static str {
    match reason {
        NotKept::Unreadable => "The settings on the card could not be read",
        NotKept::NoPlace => "This card has no place for settings",
        NotKept::OtherCamera => "The settings on this card belong to another camera",
        NotKept::NewerFirmware => "The settings on this card are from newer firmware",
        NotKept::Damaged => "The settings on this card are damaged",
        NotKept::CardChanged => "Card changed. Settings are saved again after a restart",
        NotKept::PartlyDamaged => "Settings partly damaged. Repair the card on a computer",
        NotKept::CardLocked => "The card is locked",
        NotKept::NoCard => "No card",
        NotKept::CardWornOut => "This card takes no more settings. Prepare it again",
        NotKept::TooMany => "Too many settings for this card",
        NotKept::CardRefused => "The card did not take the settings",
        NotKept::LastChangePending => "The last change is not saved yet",
        NotKept::CardTooSlow => "The card was too slow. Settings load at the next start",
        NotKept::NotAgreed | NotKept::Other => "Settings are not saved",
    }
}

fn tile(list: &mut DisplayList, settings: &Settings, layout: &TileLayout, editor: Option<Editor>) {
    let Rect { left, top, .. } = layout.rect;
    if layout.filled {
        list.fill(layout.rect, TILE_RADIUS, SURFACE);
    }
    list.text(at(left + 10, top + 22), Align::Start, CAPTION, SECONDARY, layout.name);
    let (value, colour) = match (editor, settings.locked(layout.tile)) {
        (Some(editor), _) => (proposed(settings, editor), ACCENT),
        (None, Some(_)) => (tile_value(settings, layout.tile), UNAVAILABLE),
        (None, None) => (tile_value(settings, layout.tile), TEXT),
    };
    let face = fitting(layout.faces, &value, layout.rect.width() - 20);
    list.text(at(left + 10, top + layout.baseline), Align::Start, face, colour, value);
    match detail(settings, layout.tile, editor) {
        Some(detail) if layout.filled => { list.text(at(left + 10, top + 69), Align::Start, CAPTION, SECONDARY, detail); }
        Some(detail) => { list.text(at(layout.rect.right - 10, top + 22), Align::End, CAPTION, SECONDARY, detail); }
        None => list.nothing(),
    }
}

/// What a tile shows in small beside its value.
fn detail(settings: &Settings, tile: Tile, editor: Option<Editor>) -> Option<Label> {
    match (tile, editor) {
        (Tile::Format, Some(Editor::Format(format))) => format.dimensions(),
        (Tile::Format, _) => settings.format.dimensions(),
        (Tile::Flash, _) => match settings.release {
            Release::Single { flash } if flash.compensation != Stops::ZERO => Some(flash.compensation.label()),
            _ => None,
        },
        (Tile::Sensitivity, Some(Editor::Sensitivity(choice))) => settings.auto_iso.filter(|_| choice == IsoChoice::Auto).map(AutoIso::label),
        (Tile::Sensitivity, _) => match settings.gain.sensitivity() {
            Sensitivity::Auto { picked } => match settings.shooting {
                Shooting::Automatic { iso_limit, .. } if picked.is_none() => iso_limit.map(Iso::label),
                _ => settings.auto_iso.map(AutoIso::label),
            },
            Sensitivity::Fixed(_) => None,
        },
        _ => None,
    }
}

fn hint(settings: &Settings, focused: Tile, editor: Option<Editor>) -> &'static str {
    if editor.is_some() {
        return "sub-dial or \u{25c0} \u{25b6}: choose   \u{b7}   OK: apply   \u{b7}   BACK: cancel   \u{b7}   half-press: cancel and shoot";
    }
    match settings.locked(focused) {
        None => "\u{25c0} \u{25b6} \u{25b2} \u{25bc} or sub-dial: move   \u{b7}   main dial: change   \u{b7}   OK: open   \u{b7}   BACK: live view",
        Some(Locked::Automatic(program)) => row_locked_words(RowLocked::Automatic(program)),
        Some(Locked::Metered) => "Set by the light meter in this mode.",
        Some(Locked::Manual) => "Manual exposure: the scale shows the difference from the light meter.",
        Some(Locked::Bracket) => "Brackets shoot without flash.",
        Some(Locked::FlashLowered) => "Raise the flash to choose its mode.",
    }
}

/// The choices around the proposed one, over the exposure scale.
fn strip(list: &mut DisplayList, settings: &Settings, editor: Editor) {
    match editor {
        Editor::Bank(slot) => {
            if let Shooting::Custom { bank, .. } = &settings.shooting {
                choices_of(list, 280, bank.entries().map(|(entry, name)| (name.into(), entry == slot)));
            }
        }
        Editor::WhiteBalance(value) => choices(list, value),
        Editor::Focus(value) => choices(list, value),
        Editor::Aperture(value) => choices(list, value),
        Editor::Shutter(value) => choices(list, value),
        Editor::Exposure(value) => choices(list, value),
        Editor::Metering(value) => choices(list, value),
        Editor::Drive(value) => choices(list, value),
        Editor::Flash(value) => choices_of(list, 280, settings.flash_modes().map(|mode| (mode.label(), mode == value))),
        Editor::DynamicRange(value) => choices(list, value),
        Editor::Film(value) => choices(list, value),
        Editor::Sensitivity(value) => choices_of(list, 280, IsoChoice::all().map(|choice| (choice.label(), choice == value))),
        Editor::Format(value) => choices_of(list, 280, value.siblings().into_iter().map(|format| (format.files().into(), format == value))),
    }
}

fn choices<T: Stored>(list: &mut DisplayList, proposed: T) {
    choices_of(list, 280, offered().map(|choice: T| (choice.label(), choice == proposed)));
}

fn choices_of(list: &mut DisplayList, top: i16, choices: impl Iterator<Item = (Label, bool)> + Clone) {
    let area = Rect::new(16, top, 688, 66);
    list.fill(area, Radius::new(10), RAISED);
    let widest = choices.clone().map(|(label, _)| ROW.width(label.as_str())).max().unwrap_or(0);
    let pitch = (widest + 14).max(76);
    let chosen = choices.clone().position(|(_, chosen)| chosen).unwrap_or(0) as i16;
    let reach = (area.width() - pitch) / 2 / pitch;
    for (index, (label, is_chosen)) in (0i16..).zip(choices) {
        if (index - chosen).abs() > reach {
            continue;
        }
        let x = 360 + (index - chosen) * pitch;
        let colour = if is_chosen { ACCENT } else { TEXT };
        list.fill(Rect::new(x - 1, top + 8, 2, 10), Radius::SQUARE, colour);
        list.text(at(x, top + 48), Align::Middle, ROW, colour, label);
    }
}

fn menu(list: &mut DisplayList, menu: &Menu) {
    list.fill(Rect::PANEL, Radius::SQUARE, BACKGROUND);
    let hint = match menu.focus {
        MenuFocus::Group(focused) => {
            menu_groups(list, focused);
            "\u{25c0} \u{25b6} \u{25b2} \u{25bc} or sub-dial: move   \u{b7}   OK: open   \u{b7}   Q: control screen   \u{b7}   BACK: live view"
        }
        MenuFocus::Line(line) => {
            menu_lines(list, menu, line, None);
            "\u{25b2} \u{25bc} or sub-dial: move   \u{b7}   main dial: change   \u{b7}   OK: open   \u{b7}   BACK: menu"
        }
        MenuFocus::Editing(row, code) => {
            menu_lines(list, menu, Line::Setting(row), row.word(code));
            choices_of(list, 380, row.choices().map(|(choice, word)| (word, choice == code)));
            "\u{25c0} \u{25b6} or a dial: choose   \u{b7}   OK: apply   \u{b7}   BACK: cancel"
        }
        MenuFocus::KeepSettings(keep) => {
            menu_lines(list, menu, Line::Store, None);
            choices_of(list, 380, [("NO".into(), !keep), ("KEEP ON THIS CARD".into(), keep)].into_iter());
            "\u{25c0} \u{25b6} or a dial: choose   \u{b7}   OK: apply   \u{b7}   BACK: cancel"
        }
        MenuFocus::BankName(slot, name, place) => {
            entry_name(list, slot, name, place);
            "\u{25c0} \u{25b6} or sub-dial: move   \u{b7}   \u{25b2} \u{25bc} or main dial: letter   \u{b7}   OK: save   \u{b7}   BACK: cancel"
        }
        MenuFocus::FocalLength(length) => {
            menu_title(list, Line::FocalLength.name());
            list.text(at(360, 250), Align::Middle, ITEM, ACCENT, length.words());
            "\u{25c0} \u{25b6} or sub-dial: 1 mm   \u{b7}   \u{25b2} \u{25bc} or main dial: 10 mm   \u{b7}   OK: set   \u{b7}   BACK: cancel"
        }
        MenuFocus::Shift(of, shift) => {
            color_shift(list, of, shift);
            "\u{25c0} \u{25b6} or sub-dial: red   \u{b7}   \u{25b2} \u{25bc} or main dial: blue   \u{b7}   OK: set   \u{b7}   BACK: cancel"
        }
        MenuFocus::Clock(field, time) => {
            clock(list, field, time);
            "\u{25c0} \u{25b6} or sub-dial: move   \u{b7}   \u{25b2} \u{25bc} or main dial: change   \u{b7}   OK: set the clock   \u{b7}   BACK: cancel"
        }
        MenuFocus::Bank(slot) => {
            bank_entries(list, menu.bank, slot, None);
            "\u{25b2} \u{25bc} or a dial: move   \u{b7}   OK: save, choose or clear   \u{b7}   BACK: menu"
        }
        MenuFocus::BankAction(slot, action) => {
            bank_entries(list, menu.bank, slot, Some(action));
            "\u{25c0} \u{25b6} or a dial: choose   \u{b7}   OK: do it   \u{b7}   BACK: cancel"
        }
    };
    list.text(at(360, 464), Align::Middle, CAPTION, SECONDARY, hint);
}

fn menu_title(list: &mut DisplayList, name: &'static str) {
    list.text(at(24, 38), Align::Start, ROW, SECONDARY, "MENU");
    list.text(at(104, 38), Align::Start, ROW, TEXT, name);
}

fn entry_name(list: &mut DisplayList, slot: BankSlot, name: EntryName, focused: NamePlace) {
    menu_title(list, Line::Bank.name());
    list.text(at(360, 160), Align::Middle, ROW, SECONDARY, Short::default().text("NAME FOR C").number(u32::from(slot.index()) + 1));
    for (index, place) in (0i16..).zip(NamePlace::all()) {
        let rect = Rect::new(18 + index * 57, 188, 52, 76);
        list.fill(rect, TILE_RADIUS, SURFACE);
        list.text(at((rect.left + rect.right) / 2, rect.top + 48), Align::Middle, ITEM, if place == focused { ACCENT } else { TEXT }, name.letter(place));
        if place == focused {
            list.outline(rect, TILE_RADIUS, FOCUS_STROKE, ACCENT);
        } else {
            list.nothing();
        }
    }
    list.text(at(360, 310), Align::Middle, CAPTION, SECONDARY, "Left blank, it keeps its name or its number.");
}

fn color_shift(list: &mut DisplayList, of: Shifted, shift: ColorShift) {
    const STEP: i16 = 18;
    const HALF: i16 = STEP * ColorShift::MOST as i16;
    const CENTRE: (i16, i16) = (360, 236);
    const PAD: Rect = Rect::new(CENTRE.0 - HALF - STEP / 2, CENTRE.1 - HALF - STEP / 2, 2 * HALF + STEP, 2 * HALF + STEP);
    menu_title(list, Line::Shift(of).name());
    list.text(at(700, 38), Align::End, ROW, ACCENT, shift.words());
    list.fill(PAD, TILE_RADIUS, SURFACE);
    list.fill(Rect::new(CENTRE.0, PAD.top, 1, PAD.height()), Radius::SQUARE, GRID_LINE);
    list.fill(Rect::new(PAD.left, CENTRE.1, PAD.width(), 1), Radius::SQUARE, GRID_LINE);
    list.text(at(PAD.right + 14, CENTRE.1 + 7), Align::Start, ROW, SECONDARY, "RED");
    list.text(at(PAD.left - 14, CENTRE.1 + 7), Align::End, ROW, SECONDARY, "CYAN");
    list.text(at(CENTRE.0 + 14, PAD.top + 24), Align::Start, ROW, SECONDARY, "BLUE");
    list.text(at(CENTRE.0 + 14, PAD.bottom - 10), Align::Start, ROW, SECONDARY, "YELLOW");
    let (x, y) = (CENTRE.0 + i16::from(shift.red()) * STEP, CENTRE.1 - i16::from(shift.blue()) * STEP);
    list.fill(Rect::new(x - STEP / 2, y - STEP / 2, STEP, STEP), Radius::new(4), ACCENT);
}

fn clock(list: &mut DisplayList, focused: ClockField, time: DateTime) {
    menu_title(list, Line::Clock.name());
    for (index, field) in (0i16..).zip(ClockField::ALL) {
        let rect = Rect::new(16 + index * 139, 164, 132, 120);
        let centre = (rect.left + rect.right) / 2;
        list.fill(rect, TILE_RADIUS, SURFACE);
        list.text(at(centre, rect.top + 30), Align::Middle, CAPTION, SECONDARY, field.name());
        list.text(at(centre, rect.top + 82), Align::Middle, ITEM, if field == focused { ACCENT } else { TEXT }, field.value(time));
        if field == focused {
            list.outline(rect, TILE_RADIUS, FOCUS_STROKE, ACCENT);
        } else {
            list.nothing();
        }
    }
}

fn bank_entries(list: &mut DisplayList, bank: Option<Bank>, focused: BankSlot, action: Option<BankAction>) {
    menu_title(list, Line::Bank.name());
    let Some(bank) = bank else { return };
    for slot in (0..Bank::CAPACITY as u8).filter_map(BankSlot::new) {
        let rect = Rect::new(16, 56 + i16::from(slot.index()) * 54, 688, 48);
        let is_filled = bank.is_filled(slot);
        let (state, colour) = match action.filter(|_| slot == focused) {
            Some(BankAction::Save) if is_filled => ("REPLACE BY THE VALUES IN USE", ACCENT),
            Some(BankAction::Save) => ("SAVE THE VALUES IN USE", ACCENT),
            Some(BankAction::MakeDefault) => ("LOAD WHEN THE DIAL COMES TO C", ACCENT),
            Some(BankAction::Clear) => ("CLEAR", FAULT),
            None if !is_filled => ("EMPTY", UNAVAILABLE),
            None if bank.default() == Some(slot) => ("LOADED AT C", SECONDARY),
            None => ("", SECONDARY),
        };
        list.fill(rect, TILE_RADIUS, SURFACE);
        list.text(at(36, rect.top + 31), Align::Start, ROW, if is_filled { TEXT } else { UNAVAILABLE }, bank.name(slot));
        list.text(at(684, rect.top + 31), Align::End, ROW, colour, state);
        if slot == focused {
            list.outline(rect, TILE_RADIUS, FOCUS_STROKE, ACCENT);
        } else {
            list.nothing();
        }
    }
}

fn menu_groups(list: &mut DisplayList, focused: Group) {
    list.text(at(24, 38), Align::Start, ROW, SECONDARY, "MENU");
    let tile = |group: Group| {
        let index = group as i16;
        let columns = Group::COLUMNS as i16;
        Rect::new(16 + index % columns * 174, 64 + index / columns * 180, 166, 168)
    };
    for group in Group::ALL {
        let rect = tile(group);
        let centre = (rect.left + rect.right) / 2;
        list.fill(rect, TILE_RADIUS, SURFACE);
        list.text(at(centre, rect.top + 84), Align::Middle, ROW, if group == focused { ACCENT } else { TEXT }, group.name());
        list.text(at(centre, rect.top + 112), Align::Middle, CAPTION, SECONDARY, group.contents());
    }
    list.outline(tile(focused), TILE_RADIUS, FOCUS_STROKE, ACCENT);
}

/// The lines in sight, and the reason why the focused one cannot be changed. `proposed` is the value it would get.
fn menu_lines(list: &mut DisplayList, menu: &Menu, focused: Line, proposed: Option<Label>) {
    const IN_SIGHT: usize = 6;
    const PITCH: i16 = 54;
    menu_title(list, focused.group().name());
    let count = menu.lines().count();
    let first = (focused.index() + 1).saturating_sub(IN_SIGHT);
    for (place, state) in (0i16..).zip(menu.lines().skip(first).take(IN_SIGHT)) {
        let rect = Rect::new(16, 56 + place * PITCH, 676, 48);
        let is_focused = state.line == focused;
        let colour = if state.locked.is_some() { UNAVAILABLE } else { TEXT };
        let (value, value_colour) = match proposed.filter(|_| is_focused) {
            Some(value) => (Some(value), ACCENT),
            None => (state.value, colour),
        };
        list.fill(rect, TILE_RADIUS, SURFACE);
        list.text(at(36, rect.top + 31), Align::Start, ROW, colour, state.line.name());
        list.text(at(672, rect.top + 31), Align::End, ROW, value_colour, value.unwrap_or(DASH.into()));
        if is_focused {
            list.outline(rect, TILE_RADIUS, FOCUS_STROKE, ACCENT);
        } else {
            list.nothing();
        }
    }
    if count > IN_SIGHT {
        let height = PITCH * IN_SIGHT as i16 - 6;
        let part = |lines: usize| height * lines as i16 / count as i16;
        list.fill(Rect::new(700, 56, 4, height), Radius::new(2), RAISED);
        list.fill(Rect::new(700, 56 + part(first), 4, part(IN_SIGHT)), Radius::new(2), SECONDARY);
    }
    if let Some(reason) = menu.lines().find(|state| state.line == focused).and_then(|state| state.locked) {
        list.text(at(36, 414), Align::Start, CAPTION, SECONDARY, row_locked_words(reason));
    }
}

fn row_locked_words(reason: RowLocked) -> &'static str {
    match reason {
        RowLocked::Automatic(AutomaticProgram::Auto) => "Set by AUTO. Turn the mode dial to P, S, A or M to choose it.",
        RowLocked::Automatic(AutomaticProgram::SceneRecognition) => "Set by SR+. Turn the mode dial to P, S, A or M to choose it.",
        RowLocked::NoBank => "This card keeps no settings.",
        RowLocked::FixedLength => "Lenses 1 to 4 have a fixed length. Lenses 5 and 6 take any.",
        RowLocked::RawOnly => "Raw pictures always have the full size.",
    }
}

fn focus_area(list: &mut DisplayList, area: FocusArea) {
    for line in 0..=i16::from(FocusArea::CELLS) {
        list.fill(Rect::new(FOCUS_GRID.left + line * FOCUS_CELL.0, FOCUS_GRID.top, 1, FOCUS_GRID.height()), Radius::SQUARE, GRID_LINE);
        list.fill(Rect::new(FOCUS_GRID.left, FOCUS_GRID.top + line * FOCUS_CELL.1, FOCUS_GRID.width(), 1), Radius::SQUARE, GRID_LINE);
    }
    list.outline(focus_frame(area), Radius::new(2), Stroke(4), ACCENT);
    band(list, 0, 44);
    list.text(at(20, 30), Align::Start, ROW, TEXT, "FOCUS AREA");
    let size = match area.size {
        AreaSize::Percent50 => "SIZE 50%",
        AreaSize::Percent75 => "SIZE 75%",
        AreaSize::Percent100 => "SIZE 100%",
        AreaSize::Percent125 => "SIZE 125%",
        AreaSize::Percent150 => "SIZE 150%",
    };
    list.text(at(700, 30), Align::End, ROW, TEXT, size);
    band(list, 436, 44);
    list.text(at(360, 463), Align::Middle, CAPTION, TEXT,
        "\u{25c0} \u{25b6} \u{25b2} \u{25bc}: move   \u{b7}   sub-dial: size   \u{b7}   BACK: centre   \u{b7}   OK: set");
}

fn excluded(list: &mut DisplayList, position: ExcludedPosition) {
    let name = match position {
        ExcludedPosition::Portrait => "PORTRAIT",
        ExcludedPosition::Landscape => "LANDSCAPE",
        ExcludedPosition::Sport => "SPORT",
        ExcludedPosition::Scene => "SP",
        ExcludedPosition::Advanced => "Adv.",
    };
    position_notice(list, name, "Not in this version");
}

fn position_notice(list: &mut DisplayList, position: &'static str, line: &'static str) {
    notice(list, line, "Turn the mode dial to another position.");
    list.text(at(360, 200), Align::Middle, ITEM, TEXT, position);
}

fn countdown(list: &mut DisplayList, SecondsLeft(seconds): SecondsLeft) {
    band(list, 0, 44);
    list.text(at(20, 30), Align::Start, ROW, TEXT, "SELF-TIMER");
    list.text(at(700, 30), Align::End, ROW, TEXT, "BACK: stop");
    band(list, 380, 100);
    list.text(at(360, 455), Align::Middle, HERO, ACCENT, Short::default().number(seconds.into()));
}

fn white_balance(list: &mut DisplayList, step: WhiteBalanceStep) {
    /// Stock measures here.
    const FRAME: Rect = Rect::new(196, 122, 360, 236);
    let (words, keys) = match step {
        WhiteBalanceStep::Aiming => ("Fill the frame with something white and take a picture of it.", "OK: fine-tune   \u{b7}   BACK: keep the last measurement"),
        WhiteBalanceStep::Measured => ("Measured. This picture is not saved.", "OK: use it   \u{b7}   BACK: cancel"),
        WhiteBalanceStep::TooDark => ("Too dark. Nothing was measured.", "Try again with more light or a longer exposure."),
        WhiteBalanceStep::TooBright => ("Too bright. Nothing was measured.", "Try again with a shorter exposure."),
    };
    band(list, 0, 44);
    list.text(at(20, 30), Align::Start, ROW, TEXT, "CUSTOM WHITE BALANCE");
    list.outline(FRAME, Radius::new(2), Stroke(3), if step == WhiteBalanceStep::Measured { CONFIRMED } else { TEXT });
    band(list, 392, 88);
    list.text(at(360, 430), Align::Middle, ROW, TEXT, words);
    list.text(at(360, 460), Align::Middle, CAPTION, SECONDARY, keys);
}

fn notice(list: &mut DisplayList, what: &'static str, remedy: &'static str) {
    list.fill(Rect::PANEL, Radius::SQUARE, BACKGROUND);
    list.text(at(360, 250), Align::Middle, ITEM, TEXT, what);
    list.text(at(360, 290), Align::Middle, ROW, SECONDARY, remedy);
}
