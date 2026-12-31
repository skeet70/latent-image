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
    /// The request was accepted, and nothing was started for it.
    NotBegun,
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
    NotBegun,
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
}

/// A picture that ends with a fault, after which none is taken until the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenUp {
    pub id: RequestId,
    pub fault: Fault,
    pub file: File,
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

    pub fn iter(self) -> impl Iterator<Item = Action> {
        let flash = self.ending.map(|_| Action::AllowFlashCharge);
        self.first.iter().copied().chain(self.ending.map(|ending| Action::Notify(Notice::Ended(ending)))).chain(flash)
    }
}

const START: &[Action] = &[Action::Notify(Notice::Accepted), Action::RefreshRecord, Action::TakePicture, Action::HoldFlashCharge];
const REFUSE: &[Action] = &[Action::Notify(Notice::Refused)];
const TAKEN: &[Action] = &[Action::CountTaken, Action::Notify(Notice::Taken), Action::AllowDevelopment];
const TAKEN_WITH_SENSOR_FREE: &[Action] = &[Action::CountTaken, Action::Notify(Notice::Taken), Action::AllowDevelopment, Action::ReleaseHalfPress];
const NOT_STARTED: &[Action] = &[Action::ReleaseHalfPress];
const FILE_CLOSED: &[Action] = &[Action::CountStored, Action::AskFreeSpace, Action::Notify(Notice::FileClosed)];
const EARLIER_FILE_CLOSED: &[Action] = &[Action::CountStored, Action::Notify(Notice::FileClosed)];
/// Stock leaves the notice out when the card failed.
const RELEASE_DISPLAY: &[Action] = &[Action::ReleaseDisplay, Action::Notify(Notice::DisplayReleased)];
const RELEASE_DISPLAY_AFTER_ERROR: &[Action] = &[Action::ReleaseDisplay];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exposure { Requested, Sent, Ended }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveView { SensorInUse { until: Tick }, Starting { until: Tick }, Runs, Lost }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saving {
    /// The file of an earlier picture is still open.
    Waiting,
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
    Ended(Ending),
    Lost(Fault),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Picture { id: RequestId, phase: Phase }

/// With nothing saved stock takes in twelve pictures in FINE and ten in FINE + RAW. Then live view stays away until one is.
pub const PICTURES: usize = 12;

#[derive(Debug)]
pub struct Sequence {
    /// Oldest first, without a gap. Only the newest can still be without live view.
    pictures: [Option<Picture>; PICTURES],
    out: Option<Fault>,
    limits: Limits,
    strays: u32,
    overruled: u32,
}

#[derive(Clone, Copy)]
enum Outcome { Goes, Ends(Ending), Lost(Fault, File) }

type Step = Option<(Phase, &'static [Action])>;

impl Sequence {
    pub const fn new(limits: Limits) -> Self { Self { pictures: [None; PICTURES], out: None, limits, strays: 0, overruled: 0 } }

    fn under_way(&self) -> impl Iterator<Item = &Picture> { self.pictures.iter().map_while(Option::as_ref) }

    /// Whether a half or a full press may go on.
    pub fn admits(&self) -> Result<(), Refusal> {
        if let Some(fault) = self.out.or_else(|| self.lost().next().map(|lost| lost.fault)) { return Err(Refusal::Fault(fault)); }
        if self.pictures[PICTURES - 1].is_none() && self.under_way().all(|picture| !picture.phase.holds_the_camera()) { Ok(()) } else { Err(Refusal::Busy) }
    }

    /// Whether every picture has ended.
    pub fn is_at_rest(&self) -> bool { self.pictures[0].is_none() }

    /// Answers that belonged to no open wait.
    pub const fn strays(&self) -> u32 { self.strays }

    /// Pictures that stock ended before this sequence did.
    pub const fn overruled(&self) -> u32 { self.overruled }

    /// The next tick at which `expire` has something to do.
    pub fn deadline(&self) -> Option<Tick> {
        let mut first: Option<Tick> = None;
        let may_wait = self.live_view_may_wait();
        for picture in self.under_way() {
            if let Some(due) = picture.phase.deadline(may_wait) { first = Some(match first { Some(first) => first.earlier(due), None => due }); }
        }
        first
    }

    pub fn take(&mut self, input: Input, now: Tick) -> Option<Actions> {
        if let Input::Request(request) = input { return Some(self.request(request, now)); }
        let found = self.under_way().enumerate().find(|(_, picture)| picture.awaits(input)).map(|(index, picture)| (index, *picture));
        if let Input::EndedByStock(_) = input {
            let (index, _) = found?;
            self.remove(index, now);
            self.open_next_file(now);
            self.overruled = self.overruled.saturating_add(1);
            return None;
        }
        let step = found.and_then(|(index, picture)| {
            let newest = self.pictures.get(index + 1).is_none_or(Option::is_none);
            Some((index, picture.id, picture.phase.take(input, now, newest, &self.limits)?))
        });
        let Some((index, id, (phase, first))) = step else { self.strays = self.strays.saturating_add(1); return None };
        Some(Actions { id, first, ending: self.settle(index, phase, now) })
    }

    fn request(&mut self, request: Request, now: Tick) -> Actions {
        let admitted = request.next_name == NextName::Free && self.admits().is_ok();
        let Some(place) = self.pictures.iter_mut().find(|place| place.is_none()).filter(|_| admitted) else { return Actions::new(request.id, REFUSE) };
        let until = now.after(self.limits.taking.plus(request.exposure));
        *place = Some(Picture { id: request.id, phase: Phase::Taking { exposure: Exposure::Requested, sensor_free: false, until } });
        Actions::new(request.id, START)
    }

    pub fn expire(&mut self, now: Tick, shutter: ShutterWord) {
        let may_wait = self.live_view_may_wait();
        let Some((index, picture)) = self.under_way().enumerate().find(|(_, picture)| picture.phase.deadline(may_wait).is_some_and(|due| due.reached(now))) else { return };
        let phase = picture.phase.expired(now, shutter, may_wait);
        self.settle(index, phase, now);
    }

    fn settle(&mut self, index: usize, phase: Phase, now: Tick) -> Option<Ending> {
        let phase = phase.await_end(now, self.limits.end);
        if let Some(Some(picture)) = self.pictures.get_mut(index) { picture.phase = phase; }
        let ending = match phase.outcome() {
            Outcome::Ends(ending) => { self.remove(index, now); Some(ending) }
            Outcome::Goes | Outcome::Lost(..) => None,
        };
        self.open_next_file(now);
        ending
    }

    fn remove(&mut self, index: usize, now: Tick) {
        for place in index..PICTURES {
            let next = self.pictures.get(place + 1).copied().flatten();
            if let Some(place) = self.pictures.get_mut(place) { *place = next; }
        }
        let limit = now.after(self.limits.live_view);
        for picture in self.pictures.iter_mut().flatten() {
            if let Phase::Closing(Closing { live_view: LiveView::SensorInUse { until } | LiveView::Starting { until }, .. }) = &mut picture.phase { *until = limit; }
        }
    }

    /// One file is open at a time. After one that never closed no further one is written.
    fn open_next_file(&mut self, now: Tick) {
        let until = now.after(self.limits.file);
        let mut stuck = false;
        for picture in self.pictures.iter_mut().flatten() {
            let Phase::Closing(closing) = &mut picture.phase else { continue };
            match closing.file {
                Saving::Open { .. } => return,
                Saving::Waiting if stuck => closing.file = Saving::Lost(Fault::FileOverdue, File::NotSaved),
                Saving::Waiting => { closing.file = Saving::Open { until }; return; }
                Saving::Lost(Fault::FileOverdue, _) => stuck = true,
                Saving::Counting { .. } | Saving::Settled(_) | Saving::Lost(..) => {}
            }
        }
    }

    /// For the memory of an earlier picture that is still being saved.
    fn live_view_may_wait(&self) -> bool { self.under_way().any(|picture| !picture.phase.holds_the_camera() && matches!(picture.phase.outcome(), Outcome::Goes)) }

    /// The pictures lost so far, oldest first.
    pub fn lost(&self) -> impl Iterator<Item = GivenUp> + '_ {
        self.under_way().filter_map(|picture| match picture.phase.outcome() { Outcome::Lost(fault, file) => Some(GivenUp { id: picture.id, fault, file }), Outcome::Goes | Outcome::Ends(_) => None })
    }

    /// Pictures whose files are not closed yet. A lost one does not count.
    pub fn unsaved(&self) -> u32 { (self.under_way().count() - self.lost().count()) as u32 }

    /// Whether only lost pictures are left.
    pub fn is_lost(&self) -> bool { !self.is_at_rest() && self.under_way().all(|picture| matches!(picture.phase.outcome(), Outcome::Lost(..))) }

    /// The oldest picture, if only lost ones are left. Each is given once.
    pub fn give_up(&mut self, now: Tick) -> Option<GivenUp> {
        if !self.is_lost() { return None; }
        let lost = self.lost().next()?;
        self.out.get_or_insert(lost.fault);
        self.remove(0, now);
        Some(lost)
    }
}

const fn file_of(result: Result<(), CardError>) -> File { match result { Ok(()) => File::Closed, Err(_) => File::NotSaved } }

impl Picture {
    fn awaits(&self, input: Input) -> bool {
        match input {
            Input::Frame(FrameEvent::RawTaken(of) | FrameEvent::SensorFree(of) | FrameEvent::DisplayReady(of) | FrameEvent::Saved(of) | FrameEvent::SaveFailed(of, _) | FrameEvent::Ended(of))
            | Input::EndedByStock(of) => of == self.id,
            Input::FreeSpaceRead => matches!(self.phase, Phase::Closing(Closing { file: Saving::Counting { .. }, .. })),
            _ => self.phase.holds_the_camera(),
        }
    }
}

impl Phase {
    /// Until live view runs again no other picture can be taken.
    fn holds_the_camera(&self) -> bool { !matches!(self, Self::Closing(Closing { live_view: LiveView::Runs, .. })) }

    fn deadline(&self, live_view_may_wait: bool) -> Option<Tick> {
        match *self {
            Self::Taking { until, .. } | Self::Returning { until } => Some(until),
            Self::Closing(closing) => closing.deadline(live_view_may_wait),
            Self::Ended(_) | Self::Lost(_) => None,
        }
    }

    fn expired(self, now: Tick, shutter: ShutterWord, live_view_may_wait: bool) -> Self {
        match self {
            Self::Taking { exposure, sensor_free, .. } if shutter == ShutterWord::Set => Self::Taking { exposure, sensor_free, until: now.after(Ticks::ONE) },
            Self::Taking { .. } => Self::Lost(Fault::NoRawFrame),
            Self::Returning { .. } => Self::Lost(Fault::LiveViewLost),
            Self::Closing(closing) => Self::Closing(closing.expired(now, live_view_may_wait)),
            Self::Ended(_) | Self::Lost(_) => self,
        }
    }

    fn await_end(self, now: Tick, limit: Ticks) -> Self {
        match self {
            Self::Closing(closing @ Closing { live_view: LiveView::Runs, file: Saving::Settled(_), end: End::Open { until: None } }) => Self::Closing(Closing { end: End::Open { until: Some(now.after(limit)) }, ..closing }),
            other => other,
        }
    }

    fn outcome(self) -> Outcome {
        match self {
            Self::Taking { .. } | Self::Returning { .. } => Outcome::Goes,
            Self::Ended(ending) => Outcome::Ends(ending),
            Self::Lost(fault) => Outcome::Lost(fault, File::NotSaved),
            Self::Closing(closing) => closing.outcome(),
        }
    }

    fn take(self, input: Input, now: Tick, newest: bool, limits: &Limits) -> Step {
        match (self, input) {
            (Self::Taking { exposure, sensor_free, until }, Input::Frame(event)) => Self::taking(event, now, exposure, sensor_free, until, limits),
            (Self::Taking { exposure: Exposure::Requested, .. }, Input::ExposureFailed(ExposureFailure::NotStarted)) => Some((Self::Returning { until: now.after(limits.live_view) }, NOT_STARTED)),
            (Self::Taking { .. }, Input::ExposureFailed(_)) => Some((Self::Lost(Fault::NoRawFrame), &[])),
            (Self::Taking { .. }, Input::NotBegun) => Some((Self::Lost(Fault::NotBegun), &[])),
            (Self::Returning { .. }, Input::LiveViewRuns) => Some((Self::Ended(Ending::NotTaken), &[])),
            (Self::Closing(closing), _) => closing.take(input, now, newest, limits).map(|(closing, actions)| (Self::Closing(closing), actions)),
            _ => None,
        }
    }

    fn taking(event: FrameEvent, now: Tick, exposure: Exposure, sensor_free: bool, until: Tick, limits: &Limits) -> Step {
        let phase = |exposure| Self::Taking { exposure, sensor_free, until };
        match event {
            FrameEvent::Accepted => Some((phase(exposure), &[])),
            FrameEvent::ExposureSent if exposure == Exposure::Requested => Some((phase(Exposure::Sent), &[Action::Notify(Notice::ExposureSent)])),
            FrameEvent::ExposureEnded if exposure != Exposure::Ended => Some((phase(Exposure::Ended), &[])),
            FrameEvent::SensorFree(_) => Some((Self::Taking { exposure, sensor_free: true, until }, &[])),
            FrameEvent::RawTaken(_) => {
                let until = now.after(limits.live_view);
                let (live_view, actions) = if sensor_free { (LiveView::Starting { until }, TAKEN_WITH_SENSOR_FREE) } else { (LiveView::SensorInUse { until }, TAKEN) };
                Some((Self::Closing(Closing { live_view, file: Saving::Waiting, end: End::Open { until: None } }), actions))
            }
            _ => None,
        }
    }
}

impl Closing {
    fn deadline(self, live_view_may_wait: bool) -> Option<Tick> {
        let live_view = match self.live_view { LiveView::SensorInUse { until } | LiveView::Starting { until } if !live_view_may_wait => Some(until), _ => None };
        let file = match self.file { Saving::Open { until } | Saving::Counting { until, .. } => Some(until), Saving::Waiting | Saving::Settled(_) | Saving::Lost(..) => None };
        let end = match self.end { End::Open { until } => until, End::Reached | End::Lost => None };
        [live_view, file, end].into_iter().flatten().reduce(Tick::earlier)
    }

    fn expired(self, now: Tick, live_view_may_wait: bool) -> Self {
        let live_view = match self.live_view {
            LiveView::SensorInUse { until } | LiveView::Starting { until } if until.reached(now) && !live_view_may_wait => LiveView::Lost,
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

    /// `newest`: stock asks for the free space only after the newest picture.
    fn take(self, input: Input, now: Tick, newest: bool, limits: &Limits) -> Option<(Self, &'static [Action])> {
        let closed = |result| {
            let (file, actions) = if newest { (Saving::Counting { result, until: now.after(limits.free_space) }, FILE_CLOSED) } else { (Saving::Settled(result), EARLIER_FILE_CLOSED) };
            Some((Self { file, ..self }, actions))
        };
        match (input, self.live_view, self.file) {
            (Input::Frame(FrameEvent::SensorFree(_)), LiveView::SensorInUse { .. }, _) => Some((Self { live_view: LiveView::Starting { until: now.after(limits.live_view) }, ..self }, &[Action::ReleaseHalfPress])),
            (Input::LiveViewRuns, LiveView::Starting { .. }, file) => {
                let failed = matches!(file, Saving::Counting { result: Err(_), .. } | Saving::Settled(Err(_)));
                Some((Self { live_view: LiveView::Runs, ..self }, if failed { RELEASE_DISPLAY_AFTER_ERROR } else { RELEASE_DISPLAY }))
            }
            (Input::Frame(FrameEvent::DisplayReady(_)), ..) => Some((self, &[Action::Notify(Notice::DisplayReady)])),
            (Input::Frame(FrameEvent::Saved(_)), _, Saving::Open { .. } | Saving::Waiting) => closed(Ok(())),
            (Input::Frame(FrameEvent::SaveFailed(_, error)), _, Saving::Open { .. } | Saving::Waiting) => closed(Err(error)),
            (Input::FreeSpaceRead, _, Saving::Counting { result, .. }) => Some((Self { file: Saving::Settled(result), ..self }, &[Action::ShowFreeSpace])),
            (Input::Frame(FrameEvent::Ended(_)), ..) if self.end != End::Reached => Some((Self { end: End::Reached, ..self }, &[])),
            _ => None,
        }
    }

    /// A lost part leaves the others their time.
    fn outcome(self) -> Outcome {
        match (self.live_view, self.file, self.end) {
            (LiveView::SensorInUse { .. } | LiveView::Starting { .. }, _, _) | (_, Saving::Waiting | Saving::Open { .. } | Saving::Counting { .. }, _) => Outcome::Goes,
            (_, Saving::Lost(fault, file), _) => Outcome::Lost(fault, file),
            (LiveView::Lost, Saving::Settled(result), _) => Outcome::Lost(Fault::LiveViewLost, file_of(result)),
            (LiveView::Runs, Saving::Settled(result), End::Lost) => Outcome::Lost(Fault::EndOverdue, file_of(result)),
            (LiveView::Runs, Saving::Settled(_), End::Open { .. }) => Outcome::Goes,
            (LiveView::Runs, Saving::Settled(Ok(())), End::Reached) => Outcome::Ends(Ending::Saved),
            (LiveView::Runs, Saving::Settled(Err(_)), End::Reached) => Outcome::Ends(Ending::CardFailed),
        }
    }
}
