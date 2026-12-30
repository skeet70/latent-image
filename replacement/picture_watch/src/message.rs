use xm1_picture_sequence::{CardError, FrameEvent, Input, RequestId};

/// A message as the recording task's receive leaves it.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub code: u16,
    pub payload: &'a [u32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Half,
    Single,
    /// The full press for a burst or a bracket.
    Series,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meaning {
    Pressed(Press, RequestId),
    Released,
    /// The interface asks the task to stop recording.
    Stop(RequestId),
    /// The power task asks for the task's part of a switch-off. It comes twice.
    PowerPart,
    Picture(Input),
    Other,
}

/// Requests with another key take no picture.
const FULL_PRESS: u32 = 0x87;

impl Message<'_> {
    fn word(&self, index: usize) -> Option<u32> { self.payload.get(index).copied() }
    fn number(&self, index: usize) -> Option<RequestId> { self.word(index).map(RequestId) }

    pub fn meaning(&self) -> Meaning { self.parsed().unwrap_or(Meaning::Other) }

    fn parsed(&self) -> Option<Meaning> {
        let frame = |event| Some(Meaning::Picture(Input::Frame(event)));
        match self.code {
            0x204 => Some(Meaning::Pressed(Press::Half, self.number(3)?)),
            0x206 if self.word(0)? == FULL_PRESS => Some(Meaning::Pressed(Press::Single, self.number(6)?)),
            0x207 => Some(Meaning::Pressed(Press::Series, self.number(6)?)),
            0x205 | 0x20a => Some(Meaning::Released),
            0x201 => Some(Meaning::Stop(self.number(4)?)),
            0x13e7 => Some(Meaning::PowerPart),
            0x134f => frame(FrameEvent::Accepted),
            0x1351 => frame(FrameEvent::ExposureSent),
            0x1353 => frame(FrameEvent::ExposureEnded),
            0x1354 => frame(FrameEvent::RawTaken(self.number(5)?)),
            0x135d => frame(FrameEvent::SensorFree(self.number(0)?)),
            0x1368 => frame(FrameEvent::DisplayReady(self.number(0)?)),
            0x136a => frame(FrameEvent::Saved(self.number(0)?)),
            0x136c => frame(FrameEvent::SaveFailed(self.number(1)?, CardError::new(self.word(0)?)?)),
            0x9334 => frame(FrameEvent::Ended(self.number(0)?)),
            0x13a4 => Some(Meaning::Picture(Input::LiveViewRuns)),
            0xac27 => Some(Meaning::Picture(Input::FreeSpaceRead)),
            _ => None,
        }
    }
}
