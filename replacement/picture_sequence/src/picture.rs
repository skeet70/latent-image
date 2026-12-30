use core::num::NonZeroU32;

use crate::time::{Limits, Tick, Ticks};

/// The interface's number for a request, which every notice about it carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(pub u32);

/// The answer about the next file name, asked at the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextName {
    Free,
    NotFree,
}

/// The fault path's word for the shutter. It ends by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutterWord {
    Set,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: RequestId,
    pub exposure: Ticks,
    pub next_name: NextName,
}

/// The media task's status of a write that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardError(NonZeroU32);

impl CardError {
    pub const fn new(status: u32) -> Option<Self> { match NonZeroU32::new(status) { Some(status) => Some(Self(status)), None => None } }
    pub const fn status(self) -> u32 { self.0.get() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameEvent {
    Accepted,
    /// Task 43 has sent the capture command. Nothing need have moved yet.
    ExposureSent,
    ExposureEnded,
    /// The raw frame is in memory and the shutter is back.
    RawTaken(RequestId),
    SensorFree(RequestId),
    DisplayReady(RequestId),
    /// Every file of the picture is closed.
    Saved(RequestId),
    SaveFailed(RequestId, CardError),
    Ended(RequestId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExposureFailure {
    /// The capture command was not taken, or given back before the shutter's first drive.
    NotStarted,
    /// Every status that is not known to mean `NotStarted`.
    AfterMovement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Request(Request),
    Frame(FrameEvent),
    /// Task 43's negative reply to the capture command.
    ExposureFailed(ExposureFailure),
    /// Task 43's answer when live view runs again.
    LiveViewRuns,
    /// The media task's answer to `Action::AskFreeSpace`.
    FreeSpaceRead,
    /// Stock's end notice, while stock's handlers still act.
    EndedByStock(RequestId),
}

/// Why no further picture is taken until the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The shutter's position is unknown.
    NoRawFrame,
    LiveViewLost,
    FileOverdue,
    FreeSpaceOverdue,
    EndOverdue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum File {
    Closed,
    /// Failed, never begun, or left open: it may be incomplete.
    NotSaved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Busy,
    Fault(Fault),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Saved,
    CardFailed,
    NotTaken,
    /// No further picture until the next start.
    GivenUp(Fault, File),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Accepted,
    Refused,
    ExposureSent,
    Taken,
    DisplayReady,
    FileClosed,
    DisplayReleased,
    Ended(Ending),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Notify(Notice),
    /// Stock's notice that the live record has changed.
    RefreshRecord,
    HoldFlashCharge,
    AllowFlashCharge,
    TakePicture,
    AllowDevelopment,
    /// Task 43 starts live view on this.
    ReleaseHalfPress,
    ReleaseDisplay,
    CountTaken,
    CountStored,
    AskFreeSpace,
    ShowFreeSpace,
}

/// What to do now, in this order.
#[derive(Clone, Copy, Debug)]
pub struct Actions {
    pub id: RequestId,
    first: &'static [Action],
    ending: Option<Ending>,
}

impl Actions {
    const fn new(id: RequestId, first: &'static [Action]) -> Self { Self { id, first, ending: None } }
    const fn ended(id: RequestId, ending: Ending) -> Self { Self { id, first: &[], ending: Some(ending) } }

    /// The flash charge stays held after a picture that was given up.
    pub fn iter(self) -> impl Iterator<Item = Action> {
        let flash = self.ending.filter(|ending| !matches!(ending, Ending::GivenUp(..))).map(|_| Action::AllowFlashCharge);
        self.first.iter().copied().chain(self.ending.map(|ending| Action::Notify(Notice::Ended(ending)))).chain(flash)
    }
}

const START: &[Action] = &[Action::Notify(Notice::Accepted), Action::RefreshRecord, Action::TakePicture, Action::HoldFlashCharge];
const REFUSE: &[Action] = &[Action::Notify(Notice::Refused)];
const TAKEN: &[Action] = &[Action::CountTaken, Action::Notify(Notice::Taken), Action::AllowDevelopment];
const TAKEN_WITH_SENSOR_FREE: &[Action] = &[Action::CountTaken, Action::Notify(Notice::Taken), Action::AllowDevelopment, Action::ReleaseHalfPress];
const NOT_STARTED: &[Action] = &[Action::ReleaseHalfPress];
const FILE_CLOSED: &[Action] = &[Action::CountStored, Action::AskFreeSpace, Action::Notify(Notice::FileClosed)];
/// Stock leaves the notice out when the card failed.
const RELEASE_DISPLAY: &[Action] = &[Action::ReleaseDisplay, Action::Notify(Notice::DisplayReleased)];
const RELEASE_DISPLAY_AFTER_ERROR: &[Action] = &[Action::ReleaseDisplay];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exposure { Requested, Sent, Ended }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveView { SensorInUse { until: Tick }, Starting { until: Tick }, Runs, Lost }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saving {
    Open { until: Tick },
    Counting { result: Result<(), CardError>, until: Tick },
    Settled(Result<(), CardError>),
    Lost(Fault, File),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// Without a limit of its own while live view or the file is still open.
    Open { until: Option<Tick> },
    Reached,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Closing { live_view: LiveView, file: Saving, end: End }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Taking { exposure: Exposure, sensor_free: bool, until: Tick },
    Closing(Closing),
    /// Back to live view after an exposure that never started.
    Returning { until: Tick },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture { id: RequestId, phase: Phase }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Free, Busy(Picture), Out(Fault) }

#[derive(Debug)]
pub struct Sequence {
    state: State,
    limits: Limits,
    strays: u32,
    overruled: u32,
}

impl Sequence {
    pub const fn new(limits: Limits) -> Self { Self { state: State::Free, limits, strays: 0, overruled: 0 } }

    /// Whether a half or a full press may go on.
    pub const fn admits(&self) -> Result<(), Refusal> {
        match self.state { State::Free => Ok(()), State::Busy(_) => Err(Refusal::Busy), State::Out(fault) => Err(Refusal::Fault(fault)) }
    }

    /// Answers that belonged to no open wait.
    pub const fn strays(&self) -> u32 { self.strays }

    /// Pictures that stock ended before this sequence did.
    pub const fn overruled(&self) -> u32 { self.overruled }

    /// The next tick at which `expire` has something to do.
    pub fn deadline(&self) -> Option<Tick> {
        let State::Busy(picture) = self.state else { return None };
        match picture.phase {
            Phase::Taking { until, .. } | Phase::Returning { until } => Some(until),
            Phase::Closing(closing) => closing.deadline(),
        }
    }

    pub fn take(&mut self, input: Input, now: Tick) -> Option<Actions> {
        match (input, self.state) {
            (Input::Request(request @ Request { next_name: NextName::Free, .. }), State::Free) => {
                let until = now.after(self.limits.taking.plus(request.exposure));
                let phase = Phase::Taking { exposure: Exposure::Requested, sensor_free: false, until };
                self.state = State::Busy(Picture { id: request.id, phase });
                Some(Actions::new(request.id, START))
            }
            (Input::Request(request), _) => Some(Actions::new(request.id, REFUSE)),
            (Input::EndedByStock(id), State::Busy(picture)) if picture.id == id => {
                self.state = State::Free;
                self.overruled = self.overruled.saturating_add(1);
                None
            }
            (Input::EndedByStock(_), _) => None,
            (Input::ExposureFailed(failure), State::Busy(Picture { id, phase: Phase::Taking { exposure, .. } })) => Some(match (failure, exposure) {
                (ExposureFailure::NotStarted, Exposure::Requested) => {
                    let phase = Phase::Returning { until: now.after(self.limits.live_view) };
                    self.state = State::Busy(Picture { id, phase });
                    Actions::new(id, NOT_STARTED)
                }
                (ExposureFailure::NotStarted, Exposure::Sent | Exposure::Ended) | (ExposureFailure::AfterMovement, _) => self.give_up(id, Fault::NoRawFrame),
            }),
            (Input::LiveViewRuns, State::Busy(Picture { id, phase: Phase::Returning { .. } })) => {
                self.state = State::Free;
                Some(Actions::ended(id, Ending::NotTaken))
            }
            (_, State::Busy(picture)) => {
                let done = match picture.phase {
                    Phase::Taking { exposure, sensor_free, until } => self.taking(picture.id, input, now, exposure, sensor_free, until),
                    Phase::Closing(closing) => self.closing(picture.id, input, now, closing),
                    Phase::Returning { .. } => None,
                };
                if done.is_none() { self.strays = self.strays.saturating_add(1); }
                done.map(|step| self.settle(picture.id, step, now))
            }
            (_, State::Free | State::Out(_)) => { self.strays = self.strays.saturating_add(1); None }
        }
    }

    pub fn expire(&mut self, now: Tick, shutter: ShutterWord) -> Option<Actions> {
        if !self.deadline()?.reached(now) { return None; }
        let State::Busy(picture) = self.state else { return None };
        match picture.phase {
            Phase::Taking { exposure, sensor_free, .. } if shutter == ShutterWord::Set => {
                let phase = Phase::Taking { exposure, sensor_free, until: now.after(Ticks::ONE) };
                self.state = State::Busy(Picture { id: picture.id, phase });
                None
            }
            Phase::Taking { .. } => Some(self.give_up(picture.id, Fault::NoRawFrame)),
            Phase::Returning { .. } => Some(self.give_up(picture.id, Fault::LiveViewLost)),
            Phase::Closing(closing) => Some(self.settle(picture.id, (Phase::Closing(closing.expired(now)), &[]), now)),
        }
    }

    fn give_up(&mut self, id: RequestId, fault: Fault) -> Actions {
        self.state = State::Out(fault);
        Actions::ended(id, Ending::GivenUp(fault, File::NotSaved))
    }

    fn taking(&self, id: RequestId, input: Input, now: Tick, exposure: Exposure, sensor_free: bool, until: Tick) -> Option<(Phase, &'static [Action])> {
        let phase = |exposure| Phase::Taking { exposure, sensor_free, until };
        let Input::Frame(event) = input else { return None };
        match event {
            FrameEvent::Accepted => Some((phase(exposure), &[])),
            FrameEvent::ExposureSent if exposure == Exposure::Requested => Some((phase(Exposure::Sent), &[Action::Notify(Notice::ExposureSent)])),
            FrameEvent::ExposureEnded if exposure != Exposure::Ended => Some((phase(Exposure::Ended), &[])),
            FrameEvent::SensorFree(of) if of == id => Some((Phase::Taking { exposure, sensor_free: true, until }, &[])),
            FrameEvent::RawTaken(of) if of == id => {
                let live_view = LiveView::SensorInUse { until: now.after(self.limits.live_view) };
                let file = Saving::Open { until: now.after(self.limits.file) };
                let closing = Closing { live_view, file, end: End::Open { until: None } };
                Some(if sensor_free { (Phase::Closing(self.sensor_freed(closing, now)), TAKEN_WITH_SENSOR_FREE) } else { (Phase::Closing(closing), TAKEN) })
            }
            _ => None,
        }
    }

    fn sensor_freed(&self, closing: Closing, now: Tick) -> Closing {
        Closing { live_view: LiveView::Starting { until: now.after(self.limits.live_view) }, ..closing }
    }

    fn closing(&self, id: RequestId, input: Input, now: Tick, closing: Closing) -> Option<(Phase, &'static [Action])> {
        let file = |result| Closing { file: Saving::Counting { result, until: now.after(self.limits.free_space) }, ..closing };
        let (closing, actions): (Closing, &[Action]) = match (input, closing.live_view, closing.file) {
            (Input::Frame(FrameEvent::SensorFree(of)), LiveView::SensorInUse { .. }, _) if of == id =>
                (self.sensor_freed(closing, now), &[Action::ReleaseHalfPress]),
            (Input::LiveViewRuns, LiveView::Starting { .. }, file) => {
                let failed = matches!(file, Saving::Counting { result: Err(_), .. } | Saving::Settled(Err(_)));
                (Closing { live_view: LiveView::Runs, ..closing }, if failed { RELEASE_DISPLAY_AFTER_ERROR } else { RELEASE_DISPLAY })
            }
            (Input::Frame(FrameEvent::DisplayReady(of)), _, _) if of == id => (closing, &[Action::Notify(Notice::DisplayReady)]),
            (Input::Frame(FrameEvent::Saved(of)), _, Saving::Open { .. }) if of == id => (file(Ok(())), FILE_CLOSED),
            (Input::Frame(FrameEvent::SaveFailed(of, error)), _, Saving::Open { .. }) if of == id => (file(Err(error)), FILE_CLOSED),
            (Input::FreeSpaceRead, _, Saving::Counting { result, .. }) => (Closing { file: Saving::Settled(result), ..closing }, &[Action::ShowFreeSpace]),
            (Input::Frame(FrameEvent::Ended(of)), _, _) if of == id && closing.end != End::Reached => (Closing { end: End::Reached, ..closing }, &[]),
            _ => return None,
        };
        Some((Phase::Closing(closing), actions))
    }

    fn settle(&mut self, id: RequestId, (phase, first): (Phase, &'static [Action]), now: Tick) -> Actions {
        let (phase, ending) = match phase {
            Phase::Closing(closing) => (Phase::Closing(closing.await_end(now, self.limits.end)), closing.outcome()),
            Phase::Taking { .. } | Phase::Returning { .. } => (phase, None),
        };
        self.state = match ending {
            None => State::Busy(Picture { id, phase }),
            Some(Ending::GivenUp(fault, _)) => State::Out(fault),
            Some(Ending::Saved | Ending::CardFailed | Ending::NotTaken) => State::Free,
        };
        Actions { id, first, ending }
    }
}

const fn file_of(result: Result<(), CardError>) -> File { match result { Ok(()) => File::Closed, Err(_) => File::NotSaved } }

impl Closing {
    fn deadline(self) -> Option<Tick> {
        let live_view = match self.live_view { LiveView::SensorInUse { until } | LiveView::Starting { until } => Some(until), LiveView::Runs | LiveView::Lost => None };
        let file = match self.file { Saving::Open { until } | Saving::Counting { until, .. } => Some(until), Saving::Settled(_) | Saving::Lost(..) => None };
        let end = match self.end { End::Open { until } => until, End::Reached | End::Lost => None };
        [live_view, file, end].into_iter().flatten().reduce(Tick::earlier)
    }

    fn expired(self, now: Tick) -> Self {
        let live_view = match self.live_view {
            LiveView::SensorInUse { until } | LiveView::Starting { until } if until.reached(now) => LiveView::Lost,
            other => other,
        };
        let file = match self.file {
            Saving::Open { until } if until.reached(now) => Saving::Lost(Fault::FileOverdue, File::NotSaved),
            Saving::Counting { result, until } if until.reached(now) => Saving::Lost(Fault::FreeSpaceOverdue, file_of(result)),
            other => other,
        };
        let end = match self.end { End::Open { until: Some(until) } if until.reached(now) => End::Lost, other => other };
        Self { live_view, file, end }
    }

    fn await_end(self, now: Tick, limit: Ticks) -> Self {
        match self {
            Self { live_view: LiveView::Runs, file: Saving::Settled(_), end: End::Open { until: None } } => Self { end: End::Open { until: Some(now.after(limit)) }, ..self },
            other => other,
        }
    }

    /// `None` while something is awaited. A lost part leaves the others their time.
    fn outcome(self) -> Option<Ending> {
        match (self.live_view, self.file, self.end) {
            (LiveView::SensorInUse { .. } | LiveView::Starting { .. }, _, _) | (_, Saving::Open { .. } | Saving::Counting { .. }, _) => None,
            (_, Saving::Lost(fault, file), _) => Some(Ending::GivenUp(fault, file)),
            (LiveView::Lost, Saving::Settled(result), _) => Some(Ending::GivenUp(Fault::LiveViewLost, file_of(result))),
            (LiveView::Runs, Saving::Settled(result), End::Lost) => Some(Ending::GivenUp(Fault::EndOverdue, file_of(result))),
            (LiveView::Runs, Saving::Settled(_), End::Open { .. }) => None,
            (LiveView::Runs, Saving::Settled(Ok(())), End::Reached) => Some(Ending::Saved),
            (LiveView::Runs, Saving::Settled(Err(_)), End::Reached) => Some(Ending::CardFailed),
        }
    }
}
