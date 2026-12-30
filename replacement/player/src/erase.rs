//! Erasing one picture or all of them, one delete at a time.

use crate::session::PictureId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deletion {
    Done,
    Protected,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Finished,
    Stopped,
    Failed(PictureId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Count {
    pub erased: u32,
    pub protected: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Delete(PictureId),
    Ended(End, Count),
}

#[derive(Clone, Debug)]
pub struct Erase<Pictures> {
    pictures: Pictures,
    count: Count,
    stopped: bool,
}

impl<Pictures: Iterator<Item = PictureId>> Erase<Pictures> {
    pub fn start(pictures: Pictures) -> (Self, Next) {
        let mut erase = Self { pictures, count: Count::default(), stopped: false };
        let next = erase.next();
        (erase, next)
    }

    /// Takes effect after the delete in work.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    pub fn deleted(&mut self, picture: PictureId, outcome: Deletion) -> Next {
        match outcome {
            Deletion::Done => self.count.erased += 1,
            Deletion::Protected => self.count.protected += 1,
            Deletion::Failed => return Next::Ended(End::Failed(picture), self.count),
        }
        self.next()
    }

    fn next(&mut self) -> Next {
        if self.stopped {
            return Next::Ended(End::Stopped, self.count);
        }
        self.pictures.next().map_or(Next::Ended(End::Finished, self.count), Next::Delete)
    }
}
