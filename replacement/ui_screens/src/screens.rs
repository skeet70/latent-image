//! Layouts, in panel pixels, after `reports/modern-ui-proposal.md` section 6.

use crate::state::*;
use crate::theme::*;
use crate::stored::{offered, Stored};
use crate::values::*;
use ui_drawing::{Align, Colour, DisplayList, Face, Label, Point, Radius, Rect, Short, Stroke};

const DASH: &str = "\u{2014}";

const fn at(x: i16, y: i16) -> Point {
    Point { x, y }
}

impl Screen {
    /// Replaces `list` with this screen's shapes.
    pub fn lay_out(&self, list: &mut DisplayList) {
        list.clear();
        match self {
            Self::LiveView(view) => view.lay_out(list),
            Self::Control(screen) => control(list, screen),
            Self::FocusArea(area) => focus_area(list, *area),
            Self::NotInThisVersion(position) => excluded(list, *position),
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

fn band(list: &mut DisplayList, top: i16, height: i16) {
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
fn exposure_line(list: &mut DisplayList, shooting: &Shooting, sensitivity: Sensitivity) {
    band(list, 412, 68);
    list.text(at(24, 456), Align::Start, ITEM, TEXT, or_dash(shutter(shooting)));
    list.text(at(140, 456), Align::Start, ITEM, TEXT, or_dash(aperture(shooting)));
    list.text(at(230, 456), Align::Start, ROW, TEXT, Short::default().text("ISO ").text(iso(sensitivity).as_str()));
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
        Readiness::Ready { frames, film, focus } => {
            band(list, 0, 44);
            let mut end = list.text(at(20, 31), Align::Start, ITEM, TEXT, mode_letter(&view.shooting));
            // A state shows only when it is not the default.
            let entry = match &view.shooting { Shooting::Custom { bank, .. } => Some(Label::from(bank.name(bank.current()))), _ => None };
            let film = (film != FilmSimulation::Provia).then(|| film.label());
            let range = match view.gain.range() {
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
            list.text(at(650, 30), Align::End, ROW, TEXT, Short::default().number(frames.0.into()));
            battery(list, at(664, 14), view.battery);
            match focus {
                Focus::Auto { area, state } => {
                    let colour = match state { FocusState::Idle => TEXT, FocusState::Locked => CONFIRMED, FocusState::Failed => FAULT };
                    list.outline(focus_frame(area), Radius::new(2), Stroke(2), colour);
                }
                Focus::Overlaid | Focus::Manual => list.nothing(),
            }
        }
        Readiness::Blocked(fault) => fault_banner(list, fault),
    }
    exposure_line(list, &view.shooting, view.gain.sensitivity());
    exposure_scale(list, at(560, 440), 19, pointer(&view.shooting), TEXT);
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
        Fault::NoLens => ("NO LENS", "Attach a lens"),
        Fault::LensControlError => ("LENS CONTROL ERROR", "Turn off, then on"),
        Fault::LensError => ("LENS ERROR", "Clean the contacts"),
        Fault::BatteryExhausted => ("BATTERY EMPTY", "Charge the battery"),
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
        Tile::Bank => match &settings.shooting { Shooting::Custom { bank, .. } => bank.name(bank.current()).into(), _ => DASH.into() },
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
        NotKept::Other => "Settings are not saved",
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
        (Tile::Sensitivity, Some(Editor::Sensitivity(choice))) => (choice == IsoChoice::Auto).then(|| settings.auto_iso.label()),
        (Tile::Sensitivity, _) => match settings.gain.sensitivity() {
            Sensitivity::Auto { .. } => Some(settings.auto_iso.label()),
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
        Some(Locked::Automatic(AutomaticProgram::Auto)) => "Set by AUTO. Turn the mode dial to P, S, A or M to choose it.",
        Some(Locked::Automatic(AutomaticProgram::SceneRecognition)) => "Set by SR+. Turn the mode dial to P, S, A or M to choose it.",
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
                choices_of(list, bank.entries().map(|(entry, name)| (name.into(), entry == slot)));
            }
        }
        Editor::WhiteBalance(value) => choices(list, value),
        Editor::Focus(value) => choices(list, value),
        Editor::Aperture(value) => choices(list, value),
        Editor::Shutter(value) => choices(list, value),
        Editor::Exposure(value) => choices(list, value),
        Editor::Metering(value) => choices(list, value),
        Editor::Drive(value) => choices(list, value),
        Editor::Flash(value) => choices_of(list, settings.flash_modes().map(|mode| (mode.label(), mode == value))),
        Editor::DynamicRange(value) => choices(list, value),
        Editor::Film(value) => choices(list, value),
        Editor::Sensitivity(value) => choices_of(list, IsoChoice::all().map(|choice| (choice.label(), choice == value))),
        Editor::Format(value) => choices_of(list, value.siblings().into_iter().map(|format| (format.files().into(), format == value))),
    }
}

fn choices<T: Stored>(list: &mut DisplayList, proposed: T) {
    choices_of(list, offered().map(|choice: T| (choice.label(), choice == proposed)));
}

fn choices_of(list: &mut DisplayList, choices: impl Iterator<Item = (Label, bool)> + Clone) {
    const AREA: Rect = Rect::new(16, 280, 688, 66);
    list.fill(AREA, Radius::new(10), RAISED);
    let widest = choices.clone().map(|(label, _)| ROW.width(label.as_str())).max().unwrap_or(0);
    let pitch = (widest + 14).max(76);
    let chosen = choices.clone().position(|(_, chosen)| chosen).unwrap_or(0) as i16;
    let reach = (AREA.width() - pitch) / 2 / pitch;
    for (index, (label, is_chosen)) in (0i16..).zip(choices) {
        if (index - chosen).abs() > reach {
            continue;
        }
        let x = 360 + (index - chosen) * pitch;
        let colour = if is_chosen { ACCENT } else { TEXT };
        list.fill(Rect::new(x - 1, 288, 2, 10), Radius::SQUARE, colour);
        list.text(at(x, 328), Align::Middle, ROW, colour, label);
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
    notice(list, "Not in this version", "Turn the mode dial to another position.");
    list.text(at(360, 200), Align::Middle, ITEM, TEXT, name);
}

fn notice(list: &mut DisplayList, what: &'static str, remedy: &'static str) {
    list.fill(Rect::PANEL, Radius::SQUARE, BACKGROUND);
    list.text(at(360, 250), Align::Middle, ITEM, TEXT, what);
    list.text(at(360, 290), Align::Middle, ROW, SECONDARY, remedy);
}
