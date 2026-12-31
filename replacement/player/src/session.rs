//! The player from PLAY to the return to shooting: one request at a time, each with a number and an end.

use crate::border::PixelPair;
use crate::geometry::Picture;
use crate::measure::MeasuredArea;
use crate::pieces::Piece;
use crate::view::{Display, Drawing, Grid, Source, Step, BLACK, GREY};
use crate::zoom::{Direction, PartShape, Zoom};
use crate::{BusAddress, Orientation, Refusal, Size};

/// Stock's two picture buffers. It draws into the second one first.
const DISPLAY_BUFFERS: [BusAddress; 2] = [BusAddress(0x42e4_0000), BusAddress(0x4323_c000)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayBuffer {
    First,
    Second,
}

/// A buffer leaves the display after the second frame interrupt: the first can fall between two of the plane's
/// register writes.
const INTERRUPTS_TO_CHANGE: u8 = 2;

/// 4896x3264, the largest picture this camera takes.
const DECODER_OUTPUT_PIXELS: u32 = 4896 * 3264;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct PictureId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct RequestNumber(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Decoder,
    Scaler,
    CopyEngine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub preview: Option<Picture>,
    pub photo: Picture,
    pub photo_bytes: u32,
    pub orientation: Orientation,
    pub focus_point: Option<(u16, u16)>,
}

/// `pictures` with numbers from `first` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub grid: Grid,
    pub first: PictureId,
    pub pictures: u8,
}

impl Page {
    fn picture(&self, cell: u8) -> Option<PictureId> {
        (cell < self.pictures.min(self.grid.cells())).then(|| PictureId(self.first.0 + u32::from(cell)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Show(PictureId),
    ShowPage(Page),
    ZoomIn,
    ZoomToFocusPoint,
    ZoomOut,
    Move(Direction),
    Output(Display),
    /// Whether a histogram and the blown highlights follow each whole photo.
    Details(bool),
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    NoCard,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeFailure {
    Damaged,
    TooLarge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Read(Result<Header, ReadFailure>),
    /// The decoder has used up the piece it was given.
    InputNeeded,
    /// To a `Decode`, an error says that its piece could not be read and the decoder was not started.
    PieceRead(Result<(), ReadFailure>),
    Decoded(Result<(), DecodeFailure>),
    Drawn,
    Measured,
    LimitReached,
    Reset(Result<(), Lost>),
}

/// The device did not come out of its reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Command(Command),
    Answer(RequestNumber, Answer),
    /// The scanout wrote its registers for a frame.
    FrameInterrupt,
    FrameInterruptsStopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Image {
    Preview,
    Photo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Read(ReadFailure),
    Decode(DecodeFailure),
    Request(Refusal),
    NoAnswer(Device),
    Unusable(Device),
    Display,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Loading(PictureId),
    Shown { picture: PictureId, image: Image, zoom: Option<Zoom> },
    Measured(PictureId),
    CannotDisplay(PictureId, Failure),
    CellFailed(PictureId, Failure),
    PageShown,
    /// Nobody may use the device until the camera is switched off and on.
    DeviceLost(Device),
    /// Live view may have the devices and the memory, except what a lost device may still write.
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read(RequestNumber, PictureId),
    Decode(RequestNumber, PictureId, Image, Piece),
    ReadPiece(RequestNumber, PictureId, Piece),
    /// Gives the waiting decoder its next piece.
    Resume(RequestNumber, Piece),
    Draw(RequestNumber, Step),
    Measure(RequestNumber, BusAddress, MeasuredArea),
    Reset(RequestNumber, Device),
    Display(BusAddress, Display),
    DisplayOff,
    Report(Report),
}

const MOST_ACTIONS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Actions {
    list: [Option<Action>; MOST_ACTIONS],
    used: usize,
}

impl Actions {
    fn push(&mut self, action: Action) {
        self.list[self.used] = Some(action);
        self.used += 1;
    }

    pub fn iter(&self) -> impl Iterator<Item = Action> + '_ {
        self.list.iter().flatten().copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wanted {
    Nothing,
    Picture(PictureId),
    Page,
    Zoom(Zoom),
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Idle,
    Reading(RequestNumber),
    Decoding(RequestNumber, Image, Piece),
    ReadingPiece(RequestNumber, Image, Piece),
    Drawing { request: RequestNumber, image: Image, drawing: Drawing, step: usize },
    Measuring(RequestNumber),
    Resetting(RequestNumber, Device, Failure),
    Displaying { image: Image, measured: Option<MeasuredArea>, interrupts: u8 },
    Leaving { interrupts: u8 },
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    Nothing,
    Picture { id: PictureId, header: Option<Header>, decoded: bool, zoom: Option<Zoom> },
    /// The display is blanked before the failure is reported.
    Failed { id: PictureId, failure: Failure },
    /// `cell` is `None` while the page is still blank.
    Page { cell: Option<u8>, header: Option<Header> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct LostDevices {
    decoder: bool,
    scaler: bool,
    copy_engine: bool,
}

impl LostDevices {
    fn of(&mut self, device: Device) -> &mut bool {
        match device {
            Device::Decoder => &mut self.decoder,
            Device::Scaler => &mut self.scaler,
            Device::CopyEngine => &mut self.copy_engine,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Player {
    display: Display,
    wanted: Wanted,
    page: Page,
    subject: Subject,
    work: Work,
    back: usize,
    last_number: u32,
    lost: LostDevices,
    stale_answers: u32,
    details: bool,
    /// The whole photo on the display, until its measurement starts.
    unmeasured: Option<(BusAddress, MeasuredArea)>,
}

impl Header {
    fn image(&self, image: Image) -> (Picture, Source) {
        match (image, self.preview) {
            (Image::Preview, Some(preview)) => (preview, Source::Preview),
            _ => (self.photo, Source::Photo),
        }
    }
}

/// Stock counts its three 16:9 picture sizes, two of which are a little narrower than 16:9.
fn is_wide(photo: Size) -> bool {
    matches!((photo.width, photo.height), (4896, 2760) | (2496, 1408)) || u32::from(photo.width) * 9 >= u32::from(photo.height) * 16
}

const fn device_of(step: &Step) -> Option<Device> {
    match step {
        Step::Scale(_) => Some(Device::Scaler),
        Step::Turn(_) => Some(Device::CopyEngine),
        Step::Complete(_) | Step::Frame { .. } => None,
    }
}

fn check_size(picture: &Picture) -> Result<(), Refusal> {
    let pixels = (u32::from(picture.size.width) + u32::from(picture.slack)) * u32::from(picture.size.height);
    if pixels == 0 {
        Err(Refusal::EmptyPicture)
    } else if pixels > DECODER_OUTPUT_PIXELS {
        Err(Refusal::Shape)
    } else {
        Ok(())
    }
}

impl Player {
    pub const fn new(display: Display) -> Self {
        Self {
            display,
            wanted: Wanted::Nothing,
            page: Page { grid: Grid::Nine, first: PictureId(0), pictures: 0 },
            subject: Subject::Nothing,
            work: Work::Idle,
            back: 1,
            last_number: 0,
            lost: LostDevices { decoder: false, scaler: false, copy_engine: false },
            stale_answers: 0,
            details: false,
            unmeasured: None,
        }
    }

    /// Starts again after `Report::Left`. Lost devices stay lost. `on_display` is the buffer the display reads now.
    pub fn enter(&mut self, display: Display, on_display: DisplayBuffer) {
        self.display = display;
        self.back = 1 - on_display as usize;
        self.wanted = Wanted::Nothing;
        self.subject = Subject::Nothing;
        self.work = Work::Idle;
        self.unmeasured = None;
    }

    pub const fn stale_answers(&self) -> u32 {
        self.stale_answers
    }

    /// How far the photo on the display can be magnified, 0 for none.
    pub fn zoom_levels(&self) -> u8 {
        match self.subject {
            Subject::Picture { header: Some(header), .. } => {
                Zoom::start(header.photo.size, self.part_shape(&header), None).map_or(0, Zoom::levels)
            }
            _ => 0,
        }
    }

    /// Nothing is under way, so no report follows.
    pub fn is_idle(&self) -> bool {
        self.work == Work::Idle
    }

    pub fn handle(&mut self, event: Event) -> Actions {
        let mut actions = Actions::default();
        match event {
            Event::Command(command) => self.command(command, &mut actions),
            Event::Answer(number, answer) => self.answer(number, answer, &mut actions),
            Event::FrameInterrupt => self.interrupt(&mut actions),
            Event::FrameInterruptsStopped => match self.work {
                Work::Displaying { .. } => self.fail(Failure::Display, &mut actions),
                Work::Leaving { .. } => self.finish_leaving(&mut actions),
                _ => {}
            },
        }
        actions
    }

    fn command(&mut self, command: Command, actions: &mut Actions) {
        if self.wanted == Wanted::Leave || self.work == Work::Left {
            return;
        }
        match command {
            Command::Show(picture) => {
                self.wanted = Wanted::Picture(picture);
                actions.push(Action::Report(Report::Loading(picture)));
            }
            Command::ShowPage(page) => {
                self.page = page;
                self.wanted = Wanted::Page;
            }
            Command::Leave => self.wanted = Wanted::Leave,
            Command::Details(details) => self.details = details,
            Command::Output(display) if display == self.display => {}
            Command::Output(display) => {
                self.display = display;
                self.wanted = match (self.wanted, self.subject) {
                    (Wanted::Nothing, Subject::Picture { id, .. } | Subject::Failed { id, .. }) => Wanted::Picture(id),
                    (Wanted::Nothing, Subject::Page { .. }) => Wanted::Page,
                    (Wanted::Zoom(_), Subject::Picture { id, .. }) => Wanted::Picture(id),
                    (wanted, _) => wanted,
                };
            }
            Command::ZoomIn => self.zoom(|zoom, header, shape| match zoom {
                Some(zoom) => Some(zoom.closer()),
                None => Zoom::start(header.photo.size, shape, None).ok(),
            }),
            Command::ZoomToFocusPoint => {
                self.zoom(|_, header, shape| Zoom::start(header.photo.size, shape, header.focus_point).ok().map(Zoom::closest))
            }
            Command::Move(direction) => self.zoom(|zoom, header, _| zoom.map(|zoom| zoom.moved(direction, header.orientation))),
            Command::ZoomOut => {
                if let Subject::Picture { id, .. } = self.subject {
                    match self.current_zoom().map(Zoom::farther) {
                        Some(Some(zoom)) => self.wanted = Wanted::Zoom(zoom),
                        Some(None) => self.wanted = Wanted::Picture(id),
                        None => {}
                    }
                }
            }
        }
        self.supersede(actions);
    }

    fn current_zoom(&self) -> Option<Zoom> {
        match (self.wanted, self.subject) {
            (Wanted::Zoom(zoom), _) => Some(zoom),
            (Wanted::Nothing, Subject::Picture { zoom, .. }) => zoom,
            _ => None,
        }
    }

    fn part_shape(&self, header: &Header) -> PartShape {
        match (self.display, header.orientation.is_quarter()) {
            (Display::High { fill }, false) if fill || is_wide(header.photo.size) => PartShape::SixteenToNine,
            (Display::High { .. }, _) | (_, false) => PartShape::ThreeToTwo,
            (_, true) => PartShape::TwoToThree,
        }
    }

    /// Zooming needs the photo in memory; before that the key has no effect.
    fn zoom(&mut self, change: impl FnOnce(Option<Zoom>, &Header, PartShape) -> Option<Zoom>) {
        let Subject::Picture { header: Some(header), decoded: true, .. } = self.subject else { return };
        if !matches!(self.wanted, Wanted::Nothing | Wanted::Zoom(_)) {
            return;
        }
        if let Some(zoom) = change(self.current_zoom(), &header, self.part_shape(&header)) {
            self.wanted = Wanted::Zoom(zoom);
        }
    }

    fn supersede(&mut self, actions: &mut Actions) {
        match self.work {
            Work::Idle => self.start(actions),
            Work::Decoding(..) if self.wanted != Wanted::Nothing => self.reset(Device::Decoder, Failure::NoAnswer(Device::Decoder), actions),
            _ => {}
        }
    }

    fn number(&mut self) -> RequestNumber {
        self.last_number = self.last_number.wrapping_add(1);
        RequestNumber(self.last_number)
    }

    fn reset(&mut self, device: Device, reason: Failure, actions: &mut Actions) {
        let number = self.number();
        self.work = Work::Resetting(number, device, reason);
        actions.push(Action::Reset(number, device));
    }

    fn start(&mut self, actions: &mut Actions) {
        self.work = Work::Idle;
        match core::mem::replace(&mut self.wanted, Wanted::Nothing) {
            Wanted::Nothing => self.measure(actions),
            Wanted::Leave => {
                self.wanted = Wanted::Leave;
                self.work = Work::Leaving { interrupts: 0 };
                actions.push(Action::DisplayOff);
            }
            Wanted::Zoom(wanted) => {
                if let Subject::Picture { zoom, .. } = &mut self.subject {
                    *zoom = Some(wanted);
                    self.draw(Image::Photo, actions);
                }
            }
            Wanted::Picture(picture) => match &mut self.subject {
                Subject::Picture { id, decoded: true, zoom, .. } if *id == picture => {
                    *zoom = None;
                    self.draw(Image::Photo, actions);
                }
                _ => {
                    self.subject = Subject::Picture { id: picture, header: None, decoded: false, zoom: None };
                    self.read(picture, actions);
                }
            },
            Wanted::Page => {
                self.start_page(actions);
            }
        }
    }

    fn start_page(&mut self, actions: &mut Actions) {
        self.subject = Subject::Page { cell: None, header: None };
        self.draw_blank(BLACK, actions);
    }

    #[inline(never)]
    fn draw_blank(&mut self, colour: PixelPair, actions: &mut Actions) {
        let blank = Drawing::blank(self.display, DISPLAY_BUFFERS[self.back], colour);
        self.draw_step(Image::Preview, &blank, 0, actions);
    }

    fn measure(&mut self, actions: &mut Actions) {
        if !self.details {
            return;
        }
        if let Some((memory, area)) = self.unmeasured.take() {
            let number = self.number();
            self.work = Work::Measuring(number);
            actions.push(Action::Measure(number, memory, area));
        }
    }

    fn read(&mut self, picture: PictureId, actions: &mut Actions) {
        let number = self.number();
        self.work = Work::Reading(number);
        actions.push(Action::Read(number, picture));
    }

    fn next_cell(&mut self, last: Option<u8>, actions: &mut Actions) {
        let cell = last.map_or(0, |last| last + 1);
        self.subject = Subject::Page { cell: Some(cell), header: None };
        match self.page.picture(cell) {
            Some(picture) => self.read(picture, actions),
            None => self.show(Image::Preview, None, actions),
        }
    }

    fn picture(&self) -> Option<PictureId> {
        match self.subject {
            Subject::Nothing => None,
            Subject::Picture { id, .. } | Subject::Failed { id, .. } => Some(id),
            Subject::Page { cell, .. } => self.page.picture(cell?),
        }
    }

    fn fail(&mut self, failure: Failure, actions: &mut Actions) {
        self.work = Work::Idle;
        if self.wanted != Wanted::Nothing {
            return self.start(actions);
        }
        let Some(picture) = self.picture() else { return };
        match self.subject {
            Subject::Page { cell, .. } => {
                actions.push(Action::Report(Report::CellFailed(picture, failure)));
                if failure == Failure::Read(ReadFailure::NoCard) {
                    self.show(Image::Preview, None, actions);
                } else {
                    self.next_cell(cell, actions);
                }
            }
            _ if failure == Failure::Display => actions.push(Action::Report(Report::CannotDisplay(picture, failure))),
            _ => {
                self.subject = Subject::Failed { id: picture, failure };
                self.draw_blank(GREY, actions);
            }
        }
    }

    fn decode(&mut self, image: Image, actions: &mut Actions) {
        let Some(picture) = self.picture() else { return };
        if self.lost.decoder {
            return self.fail(Failure::Unusable(Device::Decoder), actions);
        }
        let piece = Piece::first(match (image, self.header()) {
            (Image::Photo, Some(header)) => header.photo_bytes,
            _ => 0,
        });
        let number = self.number();
        self.work = Work::Decoding(number, image, piece);
        actions.push(Action::Decode(number, picture, image, piece));
    }

    /// A separate frame: the task has 4 KiB of stack.
    #[inline(never)]
    fn drawing(&self, image: Image) -> Option<Result<Drawing, Refusal>> {
        let back = DISPLAY_BUFFERS[self.back];
        match self.subject {
            Subject::Picture { header: Some(header), zoom, .. } => {
                let (picture, source) = header.image(image);
                Some(match zoom {
                    Some(zoom) => {
                        let shape = self.part_shape(&header);
                        Drawing::zoomed(&picture, zoom.part(), shape, self.display, header.orientation, back)
                    }
                    None => Drawing::single(&picture, source, self.display, header.orientation, back),
                })
            }
            Subject::Page { cell: Some(cell), header: Some(header) } => {
                let (picture, source) = header.image(image);
                Some(Drawing::tile(&picture, source, self.page.grid.tile(cell, self.display), self.display, back))
            }
            _ => None,
        }
    }

    fn draw(&mut self, image: Image, actions: &mut Actions) {
        match self.drawing(image) {
            Some(Ok(drawing)) => self.draw_step(image, &drawing, 0, actions),
            Some(Err(refusal)) => self.fail(Failure::Request(refusal), actions),
            None => {}
        }
    }

    fn draw_step(&mut self, image: Image, drawing: &Drawing, step: usize, actions: &mut Actions) {
        let Some(next) = drawing.step(step) else {
            return match self.subject {
                Subject::Page { cell, .. } => self.next_cell(cell, actions),
                _ => self.show(image, drawing.measured(), actions),
            };
        };
        if let Some(device) = device_of(&next).filter(|&device| *self.lost.of(device)) {
            return self.fail(Failure::Unusable(device), actions);
        }
        let request = self.number();
        self.work = Work::Drawing { request, image, drawing: *drawing, step };
        actions.push(Action::Draw(request, next));
    }

    fn show(&mut self, image: Image, measured: Option<MeasuredArea>, actions: &mut Actions) {
        self.unmeasured = None;
        self.work = Work::Displaying { image, measured, interrupts: 0 };
        actions.push(Action::Display(DISPLAY_BUFFERS[self.back], self.display));
    }

    fn answer(&mut self, number: RequestNumber, answer: Answer, actions: &mut Actions) {
        match (self.work, answer) {
            (Work::Reading(request), Answer::Read(result)) if request == number => self.read_done(result, actions),
            (Work::Decoding(request, image, _), Answer::Decoded(result)) if request == number => match result {
                Ok(()) => self.decoded(image, actions),
                Err(failure) => self.fail(Failure::Decode(failure), actions),
            },
            (Work::Decoding(request, ..), Answer::PieceRead(Err(failure))) if request == number => self.fail(Failure::Read(failure), actions),
            (Work::Decoding(request, ..), Answer::LimitReached) if request == number => {
                self.reset(Device::Decoder, Failure::NoAnswer(Device::Decoder), actions)
            }
            (Work::Decoding(request, image, piece), Answer::InputNeeded) if request == number => self.input_needed(image, piece, actions),
            (Work::ReadingPiece(request, image, piece), Answer::PieceRead(result)) if request == number => match result {
                Err(failure) => self.reset(Device::Decoder, Failure::Read(failure), actions),
                Ok(()) if self.wanted != Wanted::Nothing => self.reset(Device::Decoder, Failure::NoAnswer(Device::Decoder), actions),
                Ok(()) => {
                    let number = self.number();
                    self.work = Work::Decoding(number, image, piece);
                    actions.push(Action::Resume(number, piece));
                }
            },
            (Work::Measuring(request), Answer::Measured) if request == number => {
                if let Some(picture) = self.picture() {
                    actions.push(Action::Report(Report::Measured(picture)));
                }
                self.start(actions);
            }
            (Work::Drawing { request, image, drawing, step }, Answer::Drawn) if request == number => {
                if self.wanted == Wanted::Nothing {
                    self.draw_step(image, &drawing, step + 1, actions);
                } else {
                    self.start(actions);
                }
            }
            (Work::Drawing { request, drawing, step, .. }, Answer::LimitReached) if request == number => {
                if let Some(device) = drawing.step(step).as_ref().and_then(device_of) {
                    self.reset(device, Failure::NoAnswer(device), actions);
                }
            }
            (Work::Resetting(request, device, reason), Answer::Reset(result)) if request == number => {
                if result.is_err() {
                    *self.lost.of(device) = true;
                    actions.push(Action::Report(Report::DeviceLost(device)));
                }
                self.fail(reason, actions);
            }
            _ => self.stale_answers = self.stale_answers.saturating_add(1),
        }
    }

    fn header(&self) -> Option<Header> {
        match self.subject {
            Subject::Nothing | Subject::Failed { .. } => None,
            Subject::Picture { header, .. } | Subject::Page { header, .. } => header,
        }
    }

    fn input_needed(&mut self, image: Image, piece: Piece, actions: &mut Actions) {
        let next = self.header().and_then(|header| piece.next(header.photo_bytes));
        match (self.picture(), next) {
            (Some(picture), Some(next)) if self.wanted == Wanted::Nothing => {
                let number = self.number();
                self.work = Work::ReadingPiece(number, image, next);
                actions.push(Action::ReadPiece(number, picture, next));
            }
            _ => self.reset(Device::Decoder, Failure::Decode(DecodeFailure::Damaged), actions),
        }
    }

    fn read_done(&mut self, result: Result<Header, ReadFailure>, actions: &mut Actions) {
        if self.wanted != Wanted::Nothing {
            return self.start(actions);
        }
        let read = match result {
            Ok(read) => read,
            Err(failure) => return self.fail(Failure::Read(failure), actions),
        };
        if let Err(refusal) = check_size(&read.photo).and_then(|()| read.preview.as_ref().map_or(Ok(()), check_size)) {
            return self.fail(Failure::Request(refusal), actions);
        }
        if let Subject::Picture { header, .. } | Subject::Page { header, .. } = &mut self.subject {
            *header = Some(read);
        }
        self.decode(if read.preview.is_some() { Image::Preview } else { Image::Photo }, actions);
    }

    fn decoded(&mut self, image: Image, actions: &mut Actions) {
        if let (Subject::Picture { decoded, .. }, Image::Photo) = (&mut self.subject, image) {
            *decoded = true;
        }
        self.draw(image, actions);
    }

    fn interrupt(&mut self, actions: &mut Actions) {
        match &mut self.work {
            Work::Displaying { interrupts, .. } | Work::Leaving { interrupts } => {
                *interrupts += 1;
                if *interrupts < INTERRUPTS_TO_CHANGE {
                    return;
                }
            }
            _ => return,
        }
        match self.work {
            Work::Displaying { image, measured, .. } => self.displayed(image, measured, actions),
            _ => self.finish_leaving(actions),
        }
    }

    fn displayed(&mut self, image: Image, measured: Option<MeasuredArea>, actions: &mut Actions) {
        if image == Image::Photo {
            self.unmeasured = measured.map(|area| (DISPLAY_BUFFERS[self.back], area));
        }
        self.back = 1 - self.back;
        self.work = Work::Idle;
        match self.subject {
            Subject::Picture { id, zoom, .. } => actions.push(Action::Report(Report::Shown { picture: id, image, zoom })),
            Subject::Failed { id, failure } => actions.push(Action::Report(Report::CannotDisplay(id, failure))),
            _ => actions.push(Action::Report(Report::PageShown)),
        }
        let photo_follows = image == Image::Preview && matches!(self.subject, Subject::Picture { .. });
        if self.wanted == Wanted::Nothing && photo_follows {
            self.decode(Image::Photo, actions);
        } else {
            self.start(actions);
        }
    }

    fn finish_leaving(&mut self, actions: &mut Actions) {
        self.work = Work::Left;
        actions.push(Action::Report(Report::Left));
    }
}
