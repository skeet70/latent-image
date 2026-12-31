//! Erasing: which order goes to the card's worker, and what the owned interface learns. The player shows nothing new meanwhile.

use crate::order::{Answer, Ask, Identity};
use crate::Tag;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Stage {
    None = 0,
    Checking = 1,
    /// With [`Why::CardDamaged`] and one picture the question is whether its name alone may go.
    Ask = 2,
    Refused = 3,
    Working = 4,
    Done = 5,
    EndedEarly = 6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Why {
    None = 0,
    Protected = 1,
    WriteProtected = 2,
    SupplyLow = 3,
    Changed = 4,
    CardDamaged = 5,
    CardError = 6,
    CardGone = 7,
    Stopped = 8,
    /// The image has no worker, or the card is one it does not write.
    NotInImage = 9,
    /// A file is open on the card, a picture that is being saved.
    Saving = 10,
    /// No single picture is on the display, or one still loads.
    NotNow = 11,
}

impl From<Answer> for Why {
    fn from(answer: Answer) -> Self {
        match answer {
            Answer::Protected => Self::Protected,
            Answer::WriteProtected => Self::WriteProtected,
            Answer::SupplyLow => Self::SupplyLow,
            Answer::Changed | Answer::Pair => Self::Changed,
            Answer::HalfErasedCardClosed | Answer::ChainDamaged | Answer::CardClosed | Answer::ErasedCardClosed | Answer::FolderDamaged | Answer::TableDamaged => Self::CardDamaged,
            Answer::CardGone => Self::CardGone,
            Answer::Unsupported => Self::NotInImage,
            Answer::FileOpen => Self::Saving,
            Answer::HalfErased | Answer::ReadFailed | Answer::NotErased | Answer::Identified | Answer::CardSound | Answer::Erased | Answer::ErasedSpaceKept => Self::CardError,
        }
    }
}

/// The erase fields of the interface's record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Progress {
    pub stage: Stage,
    pub why: Why,
    pub pictures: u32,
    pub erased: u32,
    pub protected: u32,
    /// 1: the question is about a RAW and its JPEG.
    pub pair: u32,
}
impl Progress {
    pub const NONE: Self = Self { stage: Stage::None, why: Why::None, pictures: 0, erased: 0, protected: 0, pair: 0 };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Shown,
    /// From the last place down, so that no erase moves a place still to come.
    All,
}

/// What the task has to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Order(Ask),
    /// The picture at this place becomes the one an order names.
    Find(u32),
    /// The card's pictures have changed.
    ListAnew,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Idle,
    Checking(Target),
    Asking { target: Target, number: Tag, ask: Ask },
    Finding(u32),
    Identifying(u32),
    Erasing { target: Target, ask: Ask, place: u32 },
    /// The card's list is made anew before the interface learns the end.
    Listing(Stage, Why),
}

#[derive(Debug)]
pub struct Erase {
    step: Step,
    /// The command whose question is open.
    number: Tag,
    /// The card a list was asked about.
    insertions: u32,
    stopped: bool,
    pub progress: Progress,
}

impl Erase {
    pub const fn new() -> Self {
        Self { step: Step::Idle, number: Tag(0), insertions: 0, stopped: false, progress: Progress::NONE }
    }

    /// The card's worker has an order, or gets the next one.
    pub fn is_working(&self) -> bool {
        !matches!(self.step, Step::Idle | Step::Asking { .. })
    }
    pub fn is_finding(&self) -> bool {
        matches!(self.step, Step::Finding(_))
    }

    pub fn ask(&mut self, number: Tag, target: Target, pictures: u32) -> Next {
        (self.number, self.stopped) = (number, false);
        self.progress = Progress { stage: Stage::Checking, pictures, ..Progress::NONE };
        self.step = Step::Checking(target);
        Next::Order(match target {
            Target::Shown => Ask::Identify,
            Target::All => Ask::CheckCard,
        })
    }

    pub fn refuse(&mut self, why: Why) {
        self.step = Step::Idle;
        self.progress = Progress { stage: Stage::Refused, why, ..Progress::NONE };
    }

    /// Another command: the question is off, and a result has been read.
    pub fn cancel(&mut self) {
        self.step = Step::Idle;
        self.progress = Progress::NONE;
    }

    /// Something else gets the display. A result stays.
    pub fn cancel_question(&mut self) {
        if let Step::Asking { .. } = self.step {
            self.cancel();
        }
    }

    /// No order can be given now.
    pub fn give_up(&mut self) -> Next {
        self.end(if self.progress.erased > 0 { Stage::EndedEarly } else { Stage::Refused }, Why::NotNow)
    }

    pub fn confirm(&mut self, number: Tag) -> Next {
        let Step::Asking { target, number: asked, ask } = self.step else { return Next::Nothing };
        if asked != number {
            return Next::Nothing;
        }
        (self.progress.stage, self.progress.why) = (Stage::Working, Why::None);
        match target {
            Target::Shown => {
                self.step = Step::Erasing { target, ask, place: 0 };
                Next::Order(ask)
            }
            Target::All => self.go_on(self.progress.pictures),
        }
    }

    /// Takes effect after the picture in work.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// The pictures below `place` are left.
    fn go_on(&mut self, place: u32) -> Next {
        match place.checked_sub(1) {
            None => self.end(Stage::Done, Why::None),
            Some(_) if self.stopped => self.end(Stage::EndedEarly, Why::Stopped),
            Some(place) => {
                self.step = Step::Finding(place);
                Next::Find(place)
            }
        }
    }

    fn end(&mut self, stage: Stage, why: Why) -> Next {
        if self.progress.erased > 0 {
            return self.end_anew(stage, why);
        }
        self.step = Step::Idle;
        (self.progress.stage, self.progress.why) = (stage, why);
        Next::Nothing
    }

    /// The card has changed.
    fn end_anew(&mut self, stage: Stage, why: Why) -> Next {
        self.step = Step::Listing(stage, why);
        Next::ListAnew
    }

    pub fn listed(&mut self) {
        if let Step::Listing(stage, why) = self.step {
            self.step = Step::Idle;
            (self.progress.stage, self.progress.why) = (stage, why);
        }
    }

    pub fn found(&mut self, found: bool) -> Next {
        let Step::Finding(place) = self.step else { return Next::Nothing };
        if !found {
            return self.end(Stage::EndedEarly, Why::CardError);
        }
        self.step = Step::Identifying(place);
        Next::Order(Ask::Identify)
    }

    /// `shown` is the size and the digest of the file on the display.
    pub fn answered(&mut self, answer: Option<Answer>, identity: &Identity, pair: bool, shown: Option<(u32, u32)>) -> Next {
        // Stock's service gave the order back before it reached the worker.
        let answer = answer.unwrap_or(Answer::CardGone);
        match (self.step, answer) {
            (Step::Checking(Target::Shown), Answer::Identified) if shown != Some((identity.bytes, identity.head)) => self.refused(Why::Changed),
            (Step::Checking(target), Answer::Identified | Answer::CardSound) => {
                self.progress.stage = Stage::Ask;
                self.insertions = identity.insertions;
                self.progress.pair = u32::from(pair && target == Target::Shown);
                self.step = Step::Asking { target, number: self.number, ask: Ask::Erase };
                Next::Nothing
            }
            (Step::Checking(_), answer) => self.refused(answer.into()),
            (Step::Identifying(_), Answer::Identified) if identity.insertions != self.insertions => self.end(Stage::EndedEarly, Why::Changed),
            (Step::Identifying(place), Answer::Identified) => {
                self.step = Step::Erasing { target: Target::All, ask: Ask::Erase, place };
                Next::Order(Ask::Erase)
            }
            (Step::Identifying(place), Answer::Protected) => {
                self.progress.protected += 1;
                self.go_on(place)
            }
            (Step::Erasing { target: Target::Shown, ask: Ask::Erase, .. }, Answer::ChainDamaged) => {
                (self.progress.stage, self.progress.why) = (Stage::Ask, Why::CardDamaged);
                self.step = Step::Asking { target: Target::Shown, number: self.number, ask: Ask::EraseNameOnly };
                Next::Nothing
            }
            (Step::Erasing { target, place, .. }, answer) if answer.erased() => {
                self.progress.erased += 1;
                match (answer, target) {
                    (Answer::ErasedCardClosed, _) => self.end(Stage::EndedEarly, Why::CardDamaged),
                    (_, Target::Shown) => self.end(Stage::Done, Why::None),
                    (Answer::Erased, Target::All) => self.go_on(place),
                    (_, Target::All) => self.end(Stage::EndedEarly, Why::CardError),
                }
            }
            (Step::Erasing { .. }, Answer::HalfErased | Answer::HalfErasedCardClosed) => self.end_anew(Stage::EndedEarly, answer.into()),
            (Step::Erasing { target: Target::Shown, .. }, answer) => self.refused(answer.into()),
            (Step::Identifying(_) | Step::Erasing { .. }, answer) => self.end(Stage::EndedEarly, answer.into()),
            _ => Next::Nothing,
        }
    }

    fn refused(&mut self, why: Why) -> Next {
        self.step = Step::Idle;
        (self.progress.stage, self.progress.why) = (Stage::Refused, why);
        Next::Nothing
    }
}
