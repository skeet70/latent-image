//! What the keys and the dials do over the player's pictures.

use input::{Dial, InputKind, Key, KeyChange};
use ui_screens::{EraseStage, Page, PageSize, PlaybackAction, PlaybackDialog, PlaybackOverlay, PlayerDisplay, Playing};

use crate::signed;

/// What the player is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerCommand {
    /// Pictures on, over both ends of the card.
    Step(i8),
    /// Opens the page, or moves its selection by so many pictures.
    Page(PageSize, i8),
    Single,
    ZoomIn,
    ZoomOut,
    ZoomToFocusPoint,
    Move(Toward),
    /// Whether the player measures each photo.
    Details(bool),
    /// Only makes the player check and ask.
    Erase(PlaybackAction),
    /// The answer to the last `Erase`.
    EraseConfirmed,
    StopErasing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Toward {
    Up,
    Down,
    Right,
    Left,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PlaybackControls {
    pub overlay: PlaybackOverlay,
    pub dialog: PlaybackDialog,
}

const fn toward(key: Key) -> Option<Toward> {
    Some(match key {
        Key::Up => Toward::Up,
        Key::Down => Toward::Down,
        Key::Right => Toward::Right,
        Key::Left => Toward::Left,
        _ => return None,
    })
}

const fn other(action: PlaybackAction) -> PlaybackAction {
    match action {
        PlaybackAction::ErasePicture => PlaybackAction::EraseAll,
        PlaybackAction::EraseAll => PlaybackAction::ErasePicture,
    }
}

impl PlaybackControls {
    /// `saving` while a picture is on its way to the card, which refuses an erase then.
    pub fn handle(&mut self, input: InputKind, playing: &Playing, saving: bool) -> Option<PlayerCommand> {
        let stage = playing.erase.map_or(EraseStage::None, |erase| erase.stage);
        let pressed = match input {
            InputKind::Key(key, KeyChange::Pressed) => Some(key),
            _ => None,
        };
        if stage == EraseStage::Working {
            return (pressed == Some(Key::DispBack)).then_some(PlayerCommand::StopErasing);
        }
        // Nothing is left to say when one picture is gone, and the key does what it always does.
        if stage == EraseStage::Done && matches!(self.dialog, PlaybackDialog::Question { action: PlaybackAction::ErasePicture, .. }) {
            self.dialog = PlaybackDialog::None;
        }
        let turned = matches!(input, InputKind::Turn { .. } | InputKind::Key(Key::Left | Key::Right, KeyChange::Pressed));
        match self.dialog {
            PlaybackDialog::None => match playing.display {
                PlayerDisplay::Page(page) => self.in_page(input, page),
                _ if playing.zoom.level > 0 => self.zoomed(input),
                _ => self.whole(input, playing, saving),
            },
            PlaybackDialog::Actions(action) => {
                match pressed {
                    Some(Key::MenuOk) if saving => {}
                    Some(Key::MenuOk) => {
                        self.dialog = PlaybackDialog::Question { action, yes: false };
                        return Some(PlayerCommand::Erase(action));
                    }
                    Some(Key::DispBack) => self.dialog = PlaybackDialog::None,
                    _ if turned => self.dialog = PlaybackDialog::Actions(other(action)),
                    _ => {}
                }
                None
            }
            PlaybackDialog::Question { action, yes } => match (stage, pressed) {
                (EraseStage::Asking(_), Some(Key::MenuOk)) if yes && saving => None,
                (EraseStage::Asking(_), Some(Key::MenuOk)) if yes => {
                    // A second question can follow, and starts with NO again.
                    self.dialog = PlaybackDialog::Question { action, yes: false };
                    Some(PlayerCommand::EraseConfirmed)
                }
                (EraseStage::Asking(_), Some(Key::MenuOk | Key::DispBack)) | (EraseStage::None | EraseStage::Checking, Some(Key::DispBack)) => Some(self.keep()),
                (EraseStage::Asking(_), _) if turned => {
                    self.dialog = PlaybackDialog::Question { action, yes: !yes };
                    None
                }
                (EraseStage::Refused(_) | EraseStage::Done | EraseStage::Ended(_), Some(_)) => {
                    self.dialog = PlaybackDialog::None;
                    None
                }
                _ => None,
            },
        }
    }

    /// Any other command withdraws the question.
    fn keep(&mut self) -> PlayerCommand {
        self.dialog = PlaybackDialog::None;
        self.details()
    }
    pub fn details(&self) -> PlayerCommand {
        PlayerCommand::Details(self.overlay == PlaybackOverlay::Histogram)
    }

    fn whole(&mut self, input: InputKind, playing: &Playing, saving: bool) -> Option<PlayerCommand> {
        match input {
            InputKind::Turn { dial: Dial::Main, direction, steps } => Some(PlayerCommand::Step(signed(direction, steps.get()))),
            InputKind::Turn { dial: Dial::Sub, direction, .. } => {
                if signed(direction, 1) < 0 { Some(PlayerCommand::Page(PageSize::Nine, 0)) } else { (playing.zoom.levels > 0).then_some(PlayerCommand::ZoomIn) }
            }
            InputKind::Key(Key::Left, KeyChange::Pressed | KeyChange::Repeated) => Some(PlayerCommand::Step(-1)),
            InputKind::Key(Key::Right, KeyChange::Pressed | KeyChange::Repeated) => Some(PlayerCommand::Step(1)),
            InputKind::Key(Key::SubDial, KeyChange::Pressed) => (playing.zoom.levels > 0).then_some(PlayerCommand::ZoomToFocusPoint),
            InputKind::Key(Key::DispBack, KeyChange::Pressed) => {
                self.overlay = match self.overlay {
                    PlaybackOverlay::Nothing => PlaybackOverlay::Details,
                    PlaybackOverlay::Details => PlaybackOverlay::Histogram,
                    PlaybackOverlay::Histogram => PlaybackOverlay::Nothing,
                };
                (self.overlay != PlaybackOverlay::Details).then(|| self.details())
            }
            InputKind::Key(Key::MenuOk | Key::Up, KeyChange::Pressed) => {
                let shown = matches!(playing.display, PlayerDisplay::Photo | PlayerDisplay::CannotShow(_));
                if shown && playing.erase.is_some() && !saving {
                    self.dialog = PlaybackDialog::Actions(PlaybackAction::ErasePicture);
                }
                None
            }
            _ => None,
        }
    }

    fn zoomed(&mut self, input: InputKind) -> Option<PlayerCommand> {
        match input {
            InputKind::Turn { dial: Dial::Main, direction, steps } => Some(PlayerCommand::Step(signed(direction, steps.get()))),
            InputKind::Turn { dial: Dial::Sub, direction, .. } => Some(if signed(direction, 1) < 0 { PlayerCommand::ZoomOut } else { PlayerCommand::ZoomIn }),
            InputKind::Key(Key::DispBack, KeyChange::Pressed) => Some(PlayerCommand::ZoomOut),
            InputKind::Key(key, KeyChange::Pressed | KeyChange::Repeated) => toward(key).map(PlayerCommand::Move),
            _ => None,
        }
    }

    fn in_page(&mut self, input: InputKind, page: Page) -> Option<PlayerCommand> {
        let row = page.size.columns() as i8;
        let step = |by: i8| Some(PlayerCommand::Page(page.size, by));
        match input {
            InputKind::Turn { dial: Dial::Main, direction, steps } => step(signed(direction, steps.get())),
            InputKind::Turn { dial: Dial::Sub, direction, .. } => match (page.size, signed(direction, 1) < 0) {
                (PageSize::Nine, true) => Some(PlayerCommand::Page(PageSize::Hundred, 0)),
                (PageSize::Hundred, true) => None,
                (PageSize::Nine, false) => Some(PlayerCommand::Single),
                (PageSize::Hundred, false) => Some(PlayerCommand::Page(PageSize::Nine, 0)),
            },
            InputKind::Key(Key::MenuOk | Key::SubDial | Key::DispBack, KeyChange::Pressed) => Some(PlayerCommand::Single),
            InputKind::Key(key, KeyChange::Pressed | KeyChange::Repeated) => match toward(key)? {
                Toward::Up => step(-row),
                Toward::Down => step(row),
                Toward::Right => step(1),
                Toward::Left => step(-1),
            },
            _ => None,
        }
    }
}
