//! Playback: what the player says it shows, and the marks over its pictures.

use crate::exif::Exposed;
use crate::screens::{at, band};
use crate::theme::*;
use crate::values::{Choice, Stops};
use ui_drawing::{Align, DisplayList, Label, Radius, Rect, Samples, Short, Stroke};

/// The player's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Playing {
    pub display: PlayerDisplay,
    pub file: PictureFile,
    /// From 0.
    pub place: u32,
    pub count: u32,
    pub zoom: Zoom,
    pub exposed: Exposed,
    /// Of the brightness, once the player has measured the photo.
    pub histogram: Option<Samples>,
    /// `None` for a player that cannot erase.
    pub erase: Option<Erase>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerDisplay {
    Nothing,
    Loading,
    Photo,
    Page(Page),
    CannotShow(PlayerReason),
    NoPictures,
}

/// The numbers and the kinds of the file. A pair of RAW and JPEG is one picture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PictureFile {
    pub folder: u16,
    /// 0 until the file has been looked up.
    pub number: u16,
    pub jpeg: bool,
    pub raw: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageSize {
    Nine,
    Hundred,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Page {
    pub size: PageSize,
    /// The place of the first cell's picture.
    pub first: u32,
    /// A bit for each cell that cannot be shown.
    pub failed: [u32; 4],
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Zoom {
    /// 0 is the whole photo.
    pub level: u8,
    /// 0 for a photo that cannot be zoomed.
    pub levels: u8,
    /// Steps left up, down, right and left.
    pub moves: [u8; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerReason {
    NoCard,
    File,
    Damaged,
    TooLarge,
    Unsupported,
    NoAnswer,
    DeviceLost,
    Display,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Erase {
    /// The picture is a RAW and a JPEG, and both go.
    pub pair: bool,
    pub stage: EraseStage,
    /// Pictures. A pair counts once.
    pub wanted: u32,
    pub erased: u32,
    pub protected: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EraseStage {
    None,
    Checking,
    Asking(EraseQuestion),
    Refused(EraseReason),
    Working,
    Done,
    Ended(EraseReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EraseQuestion {
    Pictures,
    /// The card's record of the picture is damaged, and only its name can go.
    NameOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EraseReason {
    Protected,
    CardLocked,
    BatteryLow,
    Changed,
    CardDamaged,
    CardError,
    NoCard,
    Stopped,
    NotInThisImage,
    PictureBeingSaved,
    /// No picture is up, or it still loads.
    NotNow,
    /// A reason this version has no words for.
    Other,
}

/// What DISP/BACK chooses.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlaybackOverlay {
    Nothing,
    #[default]
    Details,
    Histogram,
}

/// What the action sheet offers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackAction {
    ErasePicture,
    EraseAll,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlaybackDialog {
    #[default]
    None,
    Actions(PlaybackAction),
    /// The player asks. `yes` is the focused answer.
    Question { action: PlaybackAction, yes: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackScreen {
    pub playing: Playing,
    pub overlay: PlaybackOverlay,
    pub dialog: PlaybackDialog,
    /// A picture is on its way to the card, and nothing can be erased.
    pub saving: bool,
}

impl PageSize {
    pub const fn columns(self) -> u8 {
        match self { Self::Nine => 3, Self::Hundred => 10 }
    }
    /// The player's cell on the panel.
    fn cell(self, index: u32) -> Rect {
        let columns = u32::from(self.columns());
        let (column, row) = ((index % columns) as i16, (index / columns) as i16);
        match self {
            Self::Nine => Rect::new(24 + 232 * column, 12 + 148 * row, 208, 136),
            Self::Hundred => Rect::new(40 + 64 * column, 8 + 43 * row, 64, 40),
        }
    }
}

impl PictureFile {
    pub(crate) fn name(self) -> Label {
        if self.number == 0 {
            return "".into();
        }
        let digits = |text: Short, number: u16| [1000, 100, 10].into_iter().filter(|size| number < *size).fold(text, |text, _| text.text("0")).number(number.into());
        digits(Short::default().number(self.folder.into()).text("-"), self.number).into()
    }
    const fn kind(self) -> &'static str {
        match (self.raw, self.jpeg) {
            (true, true) => "RAW+JPEG",
            (true, false) => "RAW",
            (false, _) => "",
        }
    }
}

fn player_words(reason: PlayerReason) -> &'static str {
    match reason {
        PlayerReason::NoCard => "There is no card in the camera.",
        PlayerReason::File => "The card cannot be read. Switch the camera off, then on.",
        PlayerReason::Damaged => "The file is damaged.",
        PlayerReason::TooLarge => "The picture is too large for this camera.",
        PlayerReason::Unsupported => "This camera cannot show the file.",
        PlayerReason::NoAnswer | PlayerReason::Display => "Playback failed. Try again.",
        PlayerReason::DeviceLost => "Playback failed. Switch the camera off, then on.",
    }
}

fn erase_words(reason: EraseReason) -> &'static str {
    match reason {
        EraseReason::Protected => "This picture is protected.",
        EraseReason::CardLocked => "The card is locked. Unlock it at its side.",
        EraseReason::BatteryLow => "The battery is too low to erase.",
        EraseReason::Changed => "The card or the picture has changed.",
        EraseReason::CardDamaged => "The card needs a check on a computer.",
        EraseReason::CardError => "The card has an error.",
        EraseReason::NoCard => "The card is gone.",
        EraseReason::Stopped => "Stopped.",
        EraseReason::NotInThisImage => "This version cannot erase it yet.",
        EraseReason::PictureBeingSaved => "A picture is still being saved. Try again.",
        EraseReason::NotNow => "The picture is not ready. Try again.",
        EraseReason::Other => "Nothing was erased.",
    }
}

fn counted(count: u32, what: &str) -> Short {
    Short::default().number(count).text(" ").text(what)
}

pub(crate) fn playback(list: &mut DisplayList, screen: &PlaybackScreen) {
    let playing = &screen.playing;
    match playing.display {
        PlayerDisplay::Nothing => {}
        PlayerDisplay::Loading | PlayerDisplay::Photo if playing.zoom.level > 0 => zoomed(list, playing.zoom),
        PlayerDisplay::Loading | PlayerDisplay::Photo => details(list, playing, screen.overlay),
        PlayerDisplay::Page(page) => cells(list, playing, page),
        PlayerDisplay::CannotShow(reason) => {
            title(list, playing);
            words(list, "CANNOT SHOW THE PICTURE", player_words(reason));
        }
        PlayerDisplay::NoPictures => words(list, "NO PICTURES", "There are no pictures on the card."),
    }
    if let Some(erase) = playing.erase {
        erasing(list, erase, screen.dialog, playing.file);
    }
    if screen.saving {
        list.fill(Rect::new(610, 6, 104, 32), Radius::new(6), BACKGROUND);
        list.text(at(700, 30), Align::End, ROW, ACCENT, "SAVING");
    }
}

fn words(list: &mut DisplayList, what: &'static str, why: &'static str) {
    band(list, 200, 90);
    list.text(at(360, 240), Align::Middle, ITEM, TEXT, what);
    list.text(at(360, 272), Align::Middle, ROW, TEXT, why);
}

fn title(list: &mut DisplayList, playing: &Playing) {
    band(list, 0, 44);
    list.text(at(20, 30), Align::Start, ROW, TEXT, playing.file.name());
    list.text(at(360, 30), Align::Middle, ROW, SECONDARY, place(playing));
    list.text(at(700, 30), Align::End, ROW, TEXT, playing.file.kind());
}

fn place(playing: &Playing) -> Short {
    Short::default().number(playing.place + 1).text(" / ").number(playing.count)
}

fn details(list: &mut DisplayList, playing: &Playing, overlay: PlaybackOverlay) {
    if overlay == PlaybackOverlay::Nothing {
        return;
    }
    title(list, playing);
    band(list, 396, 84);
    let exposed = &playing.exposed;
    let compensation = exposed.compensation.filter(|stops| *stops != Stops::ZERO);
    let values: [Option<Label>; 4] = [
        exposed.shutter.map(Choice::label),
        exposed.aperture.map(Choice::label),
        exposed.iso.map(|iso| Short::default().text("ISO ").text(iso.label().as_str()).into()),
        compensation.map(Choice::label),
    ];
    let mut left = 24;
    for value in values {
        match value {
            Some(value) => left = list.text(at(left, 432), Align::Start, ITEM, TEXT, value).x + 28,
            None => list.nothing(),
        }
    }
    let mut left = 24;
    for value in [exposed.date, exposed.time] {
        match value {
            Some(value) => left = list.text(at(left, 464), Align::Start, CAPTION, SECONDARY, value).x + 16,
            None => list.nothing(),
        }
    }
    if let (PlaybackOverlay::Histogram, Some(samples)) = (overlay, &playing.histogram) {
        const PLOT: Rect = Rect::new(500, 290, 204, 96);
        list.fill(PLOT, Radius::SQUARE, BAND);
        list.trace(Rect::new(PLOT.left + 6, PLOT.top + 6, PLOT.width() - 12, PLOT.height() - 12), TEXT, samples);
    }
}

/// The part in sight, inside the whole photo.
fn zoomed(list: &mut DisplayList, zoom: Zoom) {
    const WHOLE: Rect = Rect::new(600, 388, 96, 64);
    let [up, down, right, left] = zoom.moves.map(i16::from);
    let size = |whole: i16| whole / (i16::from(zoom.level) + 1);
    let start = |whole: i16, before: i16, after: i16| if before + after == 0 { (whole - size(whole)) / 2 } else { (whole - size(whole)) * before / (before + after) };
    list.fill(WHOLE, Radius::SQUARE, BAND);
    list.outline(WHOLE, Radius::SQUARE, Stroke(1), SECONDARY);
    let part = Rect::new(WHOLE.left + start(WHOLE.width(), left, right), WHOLE.top + start(WHOLE.height(), up, down), size(WHOLE.width()), size(WHOLE.height()));
    list.outline(part, Radius::SQUARE, Stroke(2), ACCENT);
}

fn cells(list: &mut DisplayList, playing: &Playing, page: Page) {
    let chosen = playing.place.saturating_sub(page.first);
    let count = u32::from(page.size.columns()).pow(2);
    list.outline(page.size.cell(chosen.min(count - 1)).grown(3), Radius::new(2), FOCUS_STROKE, ACCENT);
    for index in (0..count).filter(|index| page.failed[*index as usize / 32] >> (index % 32) & 1 != 0) {
        let cell = page.size.cell(index);
        list.text(at((cell.left + cell.right) / 2, (cell.top + cell.bottom) / 2 + 6), Align::Middle, ROW, SECONDARY, "?");
    }
    list.text(at(24, 472), Align::Start, CAPTION, TEXT, playing.file.name());
    list.text(at(130, 472), Align::Start, CAPTION, TEXT, playing.file.kind());
    list.text(at(360, 472), Align::Middle, CAPTION, SECONDARY, place(playing));
    list.text(at(696, 472), Align::End, CAPTION, SECONDARY, "OK: show   \u{b7}   sub-dial: 1, 9, 100");
}

fn erasing(list: &mut DisplayList, erase: Erase, dialog: PlaybackDialog, file: PictureFile) {
    const BOX: Rect = Rect::new(110, 150, 500, 190);
    let line = |list: &mut DisplayList, top: i16, face, colour, label: Label| { list.text(at(360, BOX.top + top), Align::Middle, face, colour, label); };
    let panel = |list: &mut DisplayList| list.fill(BOX, TILE_RADIUS, RAISED);
    let button = |list: &mut DisplayList, left: i16, focused: bool, colour, label: &'static str| {
        let rect = Rect::new(BOX.left + left, BOX.top + 116, 220, 52);
        list.fill(rect, TILE_RADIUS, SURFACE);
        list.text(at((rect.left + rect.right) / 2, rect.top + 33), Align::Middle, ROW, colour, label);
        if focused {
            list.outline(rect, TILE_RADIUS, FOCUS_STROKE, ACCENT);
        }
    };
    match (erase.stage, dialog) {
        (EraseStage::Working, _) => {
            panel(list);
            line(list, 60, ITEM, TEXT, "Erasing".into());
            line(list, 100, ROW, TEXT, Short::default().number(erase.erased).text(" of ").number(erase.wanted).into());
            line(list, 150, CAPTION, SECONDARY, "BACK: stop after this picture".into());
        }
        (EraseStage::Asking(EraseQuestion::NameOnly), PlaybackDialog::Question { yes, .. }) => {
            panel(list);
            line(list, 44, ITEM, TEXT, "Erase the name only?".into());
            line(list, 84, ROW, SECONDARY, "The card has an error at this picture.".into());
            button(list, 20, !yes, TEXT, "KEEP");
            button(list, 260, yes, FAULT, "ERASE");
        }
        (EraseStage::Asking(EraseQuestion::Pictures), PlaybackDialog::Question { action, yes }) => {
            panel(list);
            line(list, 44, ITEM, TEXT, match action {
                PlaybackAction::ErasePicture if erase.pair => "Erase RAW and JPEG?".into(),
                PlaybackAction::ErasePicture => Short::default().text("Erase ").text(file.name().as_str()).text("?").into(),
                PlaybackAction::EraseAll => "Erase all pictures?".into(),
            });
            line(list, 84, ROW, SECONDARY, match action {
                PlaybackAction::ErasePicture if erase.pair => file.name(),
                PlaybackAction::ErasePicture => file.kind().into(),
                PlaybackAction::EraseAll => counted(erase.wanted, "pictures").into(),
            });
            if action == PlaybackAction::EraseAll && erase.protected != 0 {
                line(list, 108, CAPTION, SECONDARY, counted(erase.protected, "protected").into());
            }
            button(list, 20, !yes, TEXT, "KEEP");
            button(list, 260, yes, FAULT, "ERASE");
        }
        (EraseStage::Refused(reason) | EraseStage::Ended(reason), PlaybackDialog::Question { .. }) => {
            panel(list);
            line(list, 70, ITEM, TEXT, match erase.stage {
                EraseStage::Refused(_) => "Not erased".into(),
                _ if erase.pair && erase.erased == 0 => "Only the RAW was erased".into(),
                _ => counted(erase.erased, "erased").into(),
            });
            line(list, 110, ROW, TEXT, erase_words(reason).into());
        }
        (EraseStage::Done, PlaybackDialog::Question { action: PlaybackAction::EraseAll, .. }) => {
            panel(list);
            line(list, 70, ITEM, TEXT, counted(erase.erased, "erased").into());
            line(list, 110, ROW, SECONDARY, match erase.protected { 0 => "".into(), stay => counted(stay, "protected").into() });
        }
        (_, PlaybackDialog::Actions(action)) => {
            panel(list);
            line(list, 44, ITEM, TEXT, "Erase".into());
            line(list, 84, CAPTION, SECONDARY, "You are asked again before anything is erased.".into());
            button(list, 20, action == PlaybackAction::ErasePicture, TEXT, "THIS PICTURE");
            button(list, 260, action == PlaybackAction::EraseAll, TEXT, "ALL PICTURES");
        }
        _ => {}
    }
}
