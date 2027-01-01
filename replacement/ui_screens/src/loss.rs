//! Files of pictures that did not get onto the card.

use crate::playback::PictureFile;
use crate::screens::at;
use crate::theme::*;
use ui_drawing::{Align, DisplayList, Radius, Rect, Short};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LossReason {
    CardFull,
    CardLocked,
    CardRemoved,
    WriteError,
    CardNeedsCheck,
    Unknown,
    DevelopmentFailed,
    DeviceSilent,
}

impl LossReason {
    const fn from_word(word: u32) -> Option<Self> {
        Some(match word {
            1 => Self::CardFull,
            2 => Self::CardLocked,
            3 => Self::CardRemoved,
            4 => Self::WriteError,
            5 => Self::CardNeedsCheck,
            6 => Self::Unknown,
            7 => Self::DevelopmentFailed,
            8 => Self::DeviceSilent,
            _ => return None,
        })
    }
    const fn words(self) -> &'static str {
        match self {
            Self::CardFull => "The card is full.",
            Self::CardLocked => "The card is locked.",
            Self::CardRemoved => "The card was taken out.",
            Self::WriteError => "Write error, or the card was taken out.",
            Self::CardNeedsCheck => "The card needs a check on a computer.",
            Self::Unknown => "The cause is not known.",
            Self::DevelopmentFailed => "The camera could not develop it.",
            Self::DeviceSilent => "Part of the camera did not answer.",
        }
    }
}

/// What the message can name. A lost picture has no number: the next one gets the same.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Missing {
    /// Both files, or the only one.
    Picture,
    Jpeg { raw_file: PictureFile },
    Raw { jpeg_file: PictureFile },
    /// One file, and whether the picture has another is not known.
    File,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Losses {
    /// Since the start.
    pub count: u32,
    pub last: Missing,
    pub reason: LossReason,
}

/// Development's words from `0x139ff04` on: the file that is on the card, what was due and what is there with the
/// reason, and the count of incomplete pictures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureReport(pub [u32; 3]);

impl PictureReport {
    /// Whether the image has a development that reports. Then its report is the only one that counts.
    pub fn is_kept(self) -> bool {
        self.0 == [0; 3] || self.losses().is_some()
    }

    pub fn losses(self) -> Option<Losses> {
        const JPEG_DUE: u32 = 1;
        const RAW_DUE: u32 = 2;
        const SAVED: u32 = 2;
        let [file, state, count] = self.0;
        let (due, saved) = (state & 3, state >> SAVED & 3);
        let reason = LossReason::from_word(state >> 8)?;
        let file = PictureFile { folder: (file >> 16) as u16, number: file as u16, ..PictureFile::default() };
        let last = match (due & !saved, saved) {
            (JPEG_DUE, RAW_DUE) => Missing::Jpeg { raw_file: file },
            (RAW_DUE, JPEG_DUE) => Missing::Raw { jpeg_file: file },
            (1.., 0) => Missing::Picture,
            _ => return None,
        };
        (count != 0 && state & 0xf0 == 0).then_some(Losses { count, last, reason })
    }
}

/// The card writer's `picture_lost`: files since the start, then folder, number and reason of the last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileReport(pub [u32; 4]);

impl FileReport {
    /// `None` before the first loss, and where an image without the card writer has other words.
    pub fn losses(self) -> Option<Losses> {
        let [count, folder, number, reason] = self.0;
        let named = (100..=999).contains(&folder) && (1..=9999).contains(&number);
        Some(Losses { count, last: Missing::File, reason: LossReason::from_word(reason).filter(|_| named && count != 0)? })
    }
}

impl Losses {
    /// Those the owner has not seen yet. `None` for none.
    pub fn after(self, seen: u32) -> Option<Self> {
        let count = self.count.checked_sub(seen).filter(|count| *count != 0)?;
        Some(Self { count, ..self })
    }

    /// Adds the message to a screen.
    pub fn lay_over(&self, list: &mut DisplayList) {
        list.fill(Rect::new(0, 0, Rect::PANEL.right, 84), Radius::SQUARE, FAULT);
        let count = Short::default().number(self.count);
        let after_count = 32 + ITEM.width(count.as_str());
        let (left, title) = match (self.count, self.last) {
            (1, Missing::Picture) => (20, "PICTURE LOST"),
            (1, Missing::Jpeg { .. }) => (20, "JPEG NOT SAVED"),
            (1, Missing::Raw { .. }) => (20, "RAW NOT SAVED"),
            (1, Missing::File) => (20, "FILE NOT SAVED"),
            (_, Missing::File) => (after_count, "FILES NOT SAVED"),
            _ => (after_count, "PICTURES NOT COMPLETE"),
        };
        if self.count != 1 {
            list.text(at(20, 36), Align::Start, ITEM, TEXT, count);
        }
        list.text(at(left, 36), Align::Start, ITEM, TEXT, title);
        list.text(at(20, 68), Align::Start, ROW, TEXT, self.reason.words());
        match self.last {
            Missing::Jpeg { raw_file: file } | Missing::Raw { jpeg_file: file } => {
                list.text(at(540, 36), Align::End, ROW, TEXT, "On the card:");
                list.text(at(700, 36), Align::End, ROW, TEXT, file.name());
            }
            Missing::Picture | Missing::File => {}
        }
        list.text(at(700, 68), Align::End, ROW, TEXT, "Any key: close");
    }
}
