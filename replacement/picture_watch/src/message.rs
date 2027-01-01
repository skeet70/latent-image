use xm1_picture_sequence::{CardError, FrameEvent, Input, RequestId};

use crate::closing::Part;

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
    /// The full press of a mode whose pictures this unit does not follow.
    Special,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerStep {
    First,
    Second,
    /// Stock ends the parts in another way for 2 and 3. No run has shown them.
    Unrecorded(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meaning {
    Pressed(Press, RequestId),
    /// With a number, the interface waits for its end.
    Released(Option<RequestId>),
    /// The interface asks the task to stop recording.
    Stop(RequestId),
    /// Any other request whose end the interface waits for.
    Request(RequestId),
    /// The power task asks for the task's part of a switch-off.
    PowerPart(PowerStep),
    Ended(Part),
    Picture(Input),
    Other,
}

const FULL_PRESS: u32 = 0x87;
/// The interface sends it after every failed picture, and the stop only after its end.
const WITHOUT_PICTURE: u32 = 0x40;

/// The interface numbers its requests to this task in this range.
pub(crate) const REQUEST_NUMBERS: core::ops::Range<u32> = 0x2000..0x3000;

impl Message<'_> {
    /// Whether the interface sent it.
    pub fn is_request(&self) -> bool { self.code & 0xff00 == 0x200 }
    fn word(&self, index: usize) -> Option<u32> { self.payload.get(index).copied() }
    fn number(&self, index: usize) -> Option<RequestId> { self.word(index).map(RequestId) }
    fn request(&self, index: usize) -> Option<RequestId> { self.word(index).filter(|number| REQUEST_NUMBERS.contains(number)).map(RequestId) }

    pub fn meaning(&self) -> Meaning { self.parsed().unwrap_or(Meaning::Other) }

    fn parsed(&self) -> Option<Meaning> {
        let frame = |event| Some(Meaning::Picture(Input::Frame(event)));
        match self.code {
            0x204 => Some(Meaning::Pressed(Press::Half, self.number(3)?)),
            0x206 => {
                let number = self.number(6)?;
                Some(match self.word(0)? {
                    FULL_PRESS => Meaning::Pressed(Press::Single, number),
                    WITHOUT_PICTURE => Meaning::Request(number),
                    _ => Meaning::Pressed(Press::Special, number),
                })
            }
            0x207 => Some(Meaning::Pressed(Press::Series, self.number(6)?)),
            0x205 => Some(Meaning::Released(self.request(0))),
            0x20a => Some(Meaning::Released(None)),
            0x212 => None,
            0x201 => Some(Meaning::Stop(self.request(4)?)),
            0x200..=0x213 => Some(Meaning::Request(self.request(self.payload.len().checked_sub(1)?)?)),
            0x13e7 => Some(Meaning::PowerPart(match self.word(0)? { 1 => PowerStep::First, 0 => PowerStep::Second, other => PowerStep::Unrecorded(other) })),
            0x139d => Some(Meaning::Ended(Part::LiveView)),
            0x139a => Some(Meaning::Ended(Part::Lens)),
            0x1395 => Some(Meaning::Ended(Part::LensControl)),
            0x13ea => Some(Meaning::Ended(Part::LensLink)),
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
