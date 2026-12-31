//! The player on stock's queue 4: which messages it takes, and what each of its requests becomes.

use xm1_player::border::Frame;
use xm1_player::measure::MeasuredArea;
use xm1_player::photo_file::{PhotoFile, Sampling, HEAD_BYTES};
use xm1_player::pieces::{Piece, PieceKind};
use xm1_player::request::EdgeCompletion;
use crate::own::{Command as OwnCommand, Name, Numbered, Reason, Screen, State};
use xm1_player::session::{Action, Answer, Command, DecodeFailure, Device, DisplayBuffer, Event, Image, Lost, Page, PictureId, Player, ReadFailure, Report, RequestNumber};
use xm1_player::view::{Display, Grid, Step};
use xm1_player::zoom::{Direction, Zoom};
use xm1_player::{BusAddress, Orientation, ScaleRequest, Size};

pub const FILE_SOURCE: BusAddress = BusAddress(0x45fc_9c00);
const PREVIEW_SOURCE: BusAddress = BusAddress(0x4678_0c00);

/// The interface's number for a command. The notice that ends the command repeats it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Tag(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct FileHandle(pub u32);

/// One start of a device. Its answer can still lie in the queue when the device was reset and started again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Start(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    OnePicture,
    Zoom(ZoomKey),
    Other,
}

/// What a zoom view changes in the picture on the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomKey {
    Closer,
    FocusPoint,
    Farther,
    Move(Direction),
    /// The picture is shown whole on the output that is connected now.
    NewOutput,
}

/// What the interface draws beside a zoomed picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct ZoomMarks {
    /// 0 for the whole photo.
    pub level: u8,
    pub levels: u8,
    /// How often the part can still move up, down, right and left.
    pub moves: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAnswer {
    Found,
    Opened(FileHandle),
    Positioned,
    Read,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Show(Tag, View),
    /// From the owned interface.
    Own(Numbered),
    /// Stock's interface enters playback.
    Enter,
    Leave,
    /// Choosing a picture. Stock reads its record while ours may still draw.
    Choose,
    OtherCommand,
    File(Result<FileAnswer, ReadFailure>),
    Decoded(Start),
    DecoderInputNeeded(Start),
    DecoderLimit(Start),
    Drawn(Start),
    DrawingLimit(Start),
    FrameShown,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ours,
    Stock,
    /// Stock gets it once the player has let go of the devices.
    Later,
    /// The message held back is due now.
    OursThenHeld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    PreviewShown(Tag),
    Done(Tag),
    CannotDisplay(Tag),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeRequest {
    pub kind: PieceKind,
    pub sampling: Sampling,
    pub size: Size,
    pub source: BusAddress,
    pub bytes: u32,
    pub target: BusAddress,
}

pub trait Port {
    /// `None` for an output the player does not know.
    fn display(&self) -> Option<Display>;
    fn on_display(&self) -> DisplayBuffer;
    fn pictures(&self) -> u32;
    /// The place and the name of the picture that stock has chosen.
    fn chosen(&self) -> (u32, Name);
    /// Looks for the picture at a place. Its path is then the one that `open` uses. A chosen one is stock's choice too.
    fn find(&mut self, place: u32, choose: bool);
    /// The place and the name of what `find` found.
    fn found(&mut self) -> (u32, Name);
    /// Keeps the path of the picture that stock has chosen.
    fn keep_chosen_path(&mut self);
    /// Makes the kept path the one that `open` uses.
    fn take_kept_path(&mut self);
    fn open(&mut self);
    fn file_bytes(&mut self, file: FileHandle) -> Option<u32>;
    fn position(&mut self, file: FileHandle, offset: u32);
    fn read(&mut self, file: FileHandle, bytes: u32, target: BusAddress);
    fn close(&mut self, file: FileHandle, read: u32);
    fn head(&self, bytes: u32) -> &[u8];
    fn copy_from_head(&mut self, offset: u32, bytes: u32, target: BusAddress);

    fn start_decoder(&mut self, start: Start, request: &DecodeRequest);
    fn stop_decoder_limit(&mut self);
    fn resume_decoder(&mut self, start: Start, kind: PieceKind, source: BusAddress, bytes: u32);
    fn decoder_result(&self) -> Result<(), DecodeFailure>;
    fn release_decoder(&mut self);

    fn start_scaler(&mut self, start: Start, request: &ScaleRequest) -> Result<(), Refused>;
    fn start_turn(&mut self, start: Start, request: &ScaleRequest) -> Result<(), Refused>;
    fn drawing_result(&self, device: Device) -> Result<(), DeviceError>;
    fn release_drawing(&mut self, device: Device);
    fn abort_drawing(&mut self, device: Device);
    /// The device did not come out of a reset.
    fn lost(&self, device: Device) -> bool;
    fn complete(&mut self, edge: &EdgeCompletion);
    fn frame(&mut self, memory: BusAddress, frame: &Frame);

    fn show(&mut self, buffer: BusAddress);
    /// Counts the levels and marks the blown pairs; gives the place of both.
    fn measure(&mut self, memory: BusAddress, area: &MeasuredArea) -> u32;

    fn zoom_marks(&mut self, marks: ZoomMarks);
    /// Shows the state to the owned interface and wakes it.
    fn publish(&mut self, state: &State);
    fn notify(&mut self, notice: Notice);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceError;

/// The device did not take the request and is free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Head,
    /// The part of the first piece behind the head.
    Rest(Piece),
    Piece(Piece),
}

impl Part {
    fn place(self, file_bytes: u32) -> (u32, u32, BusAddress) {
        match self {
            Self::Head => (0, file_bytes.min(HEAD_BYTES), FILE_SOURCE),
            Self::Rest(piece) => (HEAD_BYTES, piece.bytes.saturating_sub(HEAD_BYTES), BusAddress(FILE_SOURCE.0 + HEAD_BYTES)),
            Self::Piece(piece) => (piece.offset, piece.bytes, FILE_SOURCE),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Finding,
    Opening,
    Positioning(FileHandle),
    Reading(FileHandle),
    Closing(Result<(), ReadFailure>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct File {
    request: RequestNumber,
    part: Part,
    step: Reading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Drawing {
    request: RequestNumber,
    start: Start,
    device: Device,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seat {
    Stock,
    Ours,
    Leaving,
}

pub struct Task {
    player: Player,
    seat: Seat,
    /// Stock's interface waits for the notice with this tag.
    owed: Option<Tag>,
    /// Between stock's entry and exit.
    entered: bool,
    /// The owned interface has taken over.
    own: bool,
    state: State,
    published: State,
    grid: Option<Grid>,
    names: [Name; Grid::Hundred.cells() as usize],
    picture: PictureId,
    file_bytes: u32,
    photo: Option<PhotoFile>,
    file: Option<File>,
    decoding: Option<(RequestNumber, Start)>,
    decoder_held: bool,
    drawing: Option<Drawing>,
    /// A decoder reset that waits for the end of a read.
    reset: Option<RequestNumber>,
    starts: u32,
    dropped: u32,
    stock_shows: u32,
}

/// Marks the number of a picture that the owned interface chose by its place.
const OWN: u32 = 1 << 31;

fn reset_done(request: RequestNumber, device: Device, port: &impl Port) -> Event {
    Event::Answer(request, Answer::Reset(if port.lost(device) { Err(Lost) } else { Ok(()) }))
}

impl Task {
    pub const fn new() -> Self {
        Self {
            player: Player::new(Display::Standard),
            seat: Seat::Stock,
            owed: None,
            entered: false,
            own: false,
            state: State::NOTHING,
            published: State::NOTHING,
            grid: None,
            names: [Name::NONE; Grid::Hundred.cells() as usize],
            picture: PictureId(0),
            file_bytes: 0,
            photo: None,
            file: None,
            decoding: None,
            decoder_held: false,
            drawing: None,
            reset: None,
            starts: 0,
            dropped: 0,
            stock_shows: 0,
        }
    }

    /// Answers that nobody waited for.
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    pub fn handle(&mut self, message: Message, port: &mut impl Port) -> Verdict {
        let verdict = self.take(message, port);
        if self.own && self.state != self.published {
            self.published = self.state;
            port.publish(&self.state);
        }
        verdict
    }

    fn take(&mut self, message: Message, port: &mut impl Port) -> Verdict {
        match message {
            Message::Own(Numbered(number, command)) => {
                if self.entered && self.seat != Seat::Leaving {
                    self.obey(number, command, port);
                } else {
                    self.dropped = self.dropped.saturating_add(1);
                }
                Verdict::Ours
            }
            Message::Enter => {
                self.entered = true;
                self.leave(port)
            }
            Message::Leave => {
                self.entered = false;
                self.leave(port)
            }
            Message::Show(_, View::OnePicture | View::Zoom(_)) if self.seat == Seat::Leaving => Verdict::Later,
            Message::Show(tag, View::OnePicture) => match port.display() {
                Some(display) => {
                    self.show(tag, display, port);
                    Verdict::Ours
                }
                None => self.leave(port),
            },
            Message::Show(tag, View::Zoom(key)) if self.seat == Seat::Ours => {
                self.zoom_for_stock(tag, key, port);
                Verdict::Ours
            }
            // Stock's own views would wait for a lost device without a limit.
            Message::Show(tag, _) if [Device::Decoder, Device::Scaler, Device::CopyEngine].into_iter().any(|device| port.lost(device)) => {
                port.notify(Notice::CannotDisplay(tag));
                Verdict::Ours
            }
            Message::Show(..) | Message::OtherCommand => self.leave(port),
            Message::Choose | Message::Unknown => Verdict::Stock,
            _ => {
                let before = self.seat;
                if let Some(event) = self.answer(message, port) {
                    self.run(event, port);
                }
                if before == Seat::Leaving && self.seat == Seat::Stock { Verdict::OursThenHeld } else { Verdict::Ours }
            }
        }
    }

    fn show(&mut self, tag: Tag, display: Display, port: &mut impl Port) {
        port.keep_chosen_path();
        self.owed = Some(tag);
        self.grid = None;
        (self.state.place, self.state.name) = port.chosen();
        self.sit(display, port);
        self.stock_shows = self.stock_shows.wrapping_add(1) & !OWN;
        self.picture = PictureId(self.stock_shows);
        self.run(Event::Command(Command::Show(self.picture)), port);
    }

    fn sit(&mut self, display: Display, port: &mut impl Port) {
        if self.seat == Seat::Stock {
            self.player.enter(display, port.on_display());
            self.seat = Seat::Ours;
        } else {
            self.run(Event::Command(Command::Output(display)), port);
        }
    }

    fn obey(&mut self, number: Tag, command: OwnCommand, port: &mut impl Port) {
        // Stock's interface would wait for a picture that nobody shows any more.
        if let Some(tag) = self.owed.take() {
            port.notify(Notice::Done(tag));
        }
        self.own = true;
        self.state.command = number.0;
        self.state.pictures = port.pictures();
        let Some(display) = port.display() else { return };
        self.sit(display, port);
        let Some(last) = self.state.pictures.checked_sub(1) else {
            self.state = State { command: number.0, screen: Screen::NoPictures, ..State::NOTHING };
            return;
        };
        let place = self.state.place.min(last);
        match (command, self.grid) {
            (OwnCommand::Page(grid, steps), _) | (OwnCommand::Step(steps), Some(grid)) => {
                self.page(grid, place.saturating_add_signed(steps).min(last), port);
            }
            (OwnCommand::Step(steps), None) => {
                let pictures = i64::from(self.state.pictures);
                self.single((i64::from(place) + i64::from(steps)).rem_euclid(pictures) as u32, port);
            }
            (OwnCommand::Single, Some(_)) => self.single(place, port),
            (OwnCommand::Zoom(key), None) => self.zoom(key, port),
            (OwnCommand::Details(on), _) => self.run(Event::Command(Command::Details(on)), port),
            (OwnCommand::Single, None) | (OwnCommand::Zoom(_), Some(_)) => {}
        }
    }

    fn single(&mut self, place: u32, port: &mut impl Port) {
        self.grid = None;
        self.state.place = place;
        self.picture = PictureId(OWN | place);
        self.run(Event::Command(Command::Show(self.picture)), port);
    }

    fn page(&mut self, grid: Grid, place: u32, port: &mut impl Port) {
        let cells = u32::from(grid.cells());
        let first = place - place % cells;
        self.state.place = place;
        if self.grid != Some(grid) || self.state.first != first {
            self.grid = Some(grid);
            self.names = [Name::NONE; Grid::Hundred.cells() as usize];
            self.state.load();
            (self.state.cells, self.state.first) = (cells, first);
            let pictures = (self.state.pictures - first).min(cells) as u8;
            self.run(Event::Command(Command::ShowPage(Page { grid, first: PictureId(OWN | first), pictures })), port);
        }
        self.state.name = self.names[(place - first) as usize];
    }

    fn zoom_for_stock(&mut self, tag: Tag, key: ZoomKey, port: &mut impl Port) {
        self.owed = Some(tag);
        if let Some(display) = port.display() {
            self.run(Event::Command(Command::Output(display)), port);
        }
        self.zoom(key, port);
        // A key without effect: at the whole photo, or on a picture that cannot be shown.
        if self.player.is_idle() {
            self.answer_stock(Notice::Done, port);
        }
    }

    fn zoom(&mut self, key: ZoomKey, port: &mut impl Port) {
        let command = match key {
            ZoomKey::Closer => Command::ZoomIn,
            ZoomKey::FocusPoint => Command::ZoomToFocusPoint,
            ZoomKey::Farther => Command::ZoomOut,
            ZoomKey::Move(direction) => Command::Move(direction),
            ZoomKey::NewOutput => Command::Show(self.picture),
        };
        self.run(Event::Command(command), port);
    }

    fn answer_stock(&mut self, notice: fn(Tag) -> Notice, port: &mut impl Port) {
        if let Some(tag) = self.owed.take() {
            port.notify(notice(tag));
        }
    }

    /// The interface offers no zoom while the levels are 0.
    fn mark_zoom(&mut self, zoom: Option<Zoom>, port: &mut impl Port) {
        let orientation = self.photo.map_or(Orientation::Upright, |photo| photo.orientation);
        let left = |direction| zoom.map_or(0, |zoom| zoom.moves_left(direction, orientation));
        self.state.zoom = ZoomMarks {
            level: zoom.map_or(0, Zoom::level),
            levels: self.player.zoom_levels(),
            moves: [Direction::Up, Direction::Down, Direction::Right, Direction::Left].map(left),
        };
        port.zoom_marks(self.state.zoom);
    }

    fn leave(&mut self, port: &mut impl Port) -> Verdict {
        if self.seat == Seat::Stock {
            return Verdict::Stock;
        }
        self.seat = Seat::Leaving;
        self.run(Event::Command(Command::Leave), port);
        if self.seat == Seat::Stock { Verdict::Stock } else { Verdict::Later }
    }

    fn run(&mut self, event: Event, port: &mut impl Port) {
        let mut next = self.perform(event, port);
        while let Some(event) = next {
            next = self.perform(event, port);
        }
    }

    /// The event that follows at once, if an action has one.
    fn perform(&mut self, event: Event, port: &mut impl Port) -> Option<Event> {
        let mut next = None;
        for action in self.player.handle(event).iter() {
            if let Some(event) = self.start(action, port) {
                next = Some(event);
            }
        }
        next
    }

    fn start(&mut self, action: Action, port: &mut impl Port) -> Option<Event> {
        match action {
            Action::Read(request, PictureId(picture)) if picture & OWN != 0 => {
                self.photo = None;
                self.file = Some(File { request, part: Part::Head, step: Reading::Finding });
                port.find(picture & !OWN, self.grid.is_none());
                None
            }
            Action::Read(request, _) => {
                port.take_kept_path();
                self.photo = None;
                self.open(request, Part::Head, port)
            }
            Action::Decode(request, _, Image::Preview, _) => {
                let preview = self.photo?.preview?;
                port.copy_from_head(preview.offset, preview.bytes, PREVIEW_SOURCE);
                let picture = self.photo?.header().preview?;
                self.decode(
                    request,
                    DecodeRequest {
                        kind: PieceKind::Whole,
                        sampling: preview.jpeg.sampling,
                        size: preview.jpeg.size,
                        source: PREVIEW_SOURCE,
                        bytes: preview.bytes,
                        target: picture.address,
                    },
                    port,
                )
            }
            Action::Decode(request, _, Image::Photo, piece) if piece.bytes > HEAD_BYTES => self.open(request, Part::Rest(piece), port),
            Action::Decode(request, _, Image::Photo, piece) => self.decode_photo(request, piece, port),
            Action::ReadPiece(request, _, piece) => self.open(request, Part::Piece(piece), port),
            Action::Resume(request, piece) => {
                let start = self.next_start();
                self.decoding = Some((request, start));
                port.resume_decoder(start, piece.kind, FILE_SOURCE, piece.bytes);
                None
            }
            Action::Draw(request, step) => self.draw(request, step, port),
            Action::Reset(request, Device::Decoder) => {
                self.decoding = None;
                if self.file.is_some() {
                    self.reset = Some(request);
                    return None;
                }
                self.release_decoder(port);
                Some(reset_done(request, Device::Decoder, port))
            }
            Action::Reset(request, device) => {
                if self.drawing.take().is_some() {
                    port.abort_drawing(device);
                }
                Some(reset_done(request, device, port))
            }
            Action::Display(buffer, _) => {
                port.show(buffer);
                None
            }
            // Stock's own way out takes the picture off the display.
            Action::DisplayOff => Some(Event::FrameInterruptsStopped),
            Action::Measure(request, memory, area) => {
                self.state.measured = port.measure(memory, &area);
                Some(Event::Answer(request, Answer::Measured))
            }
            Action::Report(report) => {
                self.report(report, port);
                None
            }
        }
    }

    fn report(&mut self, report: Report, port: &mut impl Port) {
        match report {
            Report::Loading(_) => self.state.load(),
            Report::Shown { picture, image: Image::Preview, .. } if picture == self.picture => {
                self.state.screen = Screen::Preview;
                if let Some(tag) = self.owed {
                    port.notify(Notice::PreviewShown(tag));
                }
            }
            Report::Shown { picture, zoom, .. } if picture == self.picture => {
                self.state.screen = Screen::Photo;
                self.state.measured = 0;
                self.mark_zoom(zoom, port);
                self.answer_stock(Notice::Done, port);
            }
            Report::CannotDisplay(picture, failure) if picture == self.picture => {
                (self.state.screen, self.state.reason) = (Screen::CannotDisplay, Reason::from(failure));
                self.mark_zoom(None, port);
                self.answer_stock(Notice::CannotDisplay, port);
            }
            Report::CellFailed(PictureId(picture), failure) => {
                let cell = (picture & !OWN) - self.state.first;
                self.state.failed[cell as usize / 32] |= 1 << (cell % 32);
                self.state.reason = failure.into();
            }
            Report::PageShown => self.state.screen = Screen::Page,
            Report::Left => {
                self.seat = Seat::Stock;
                self.state = State { command: self.state.command, ..State::NOTHING };
            }
            _ => {}
        }
    }

    fn name_found(&mut self, (place, name): (u32, Name)) {
        if self.grid.is_some() {
            if let Some(cell) = place.checked_sub(self.state.first).and_then(|cell| self.names.get_mut(cell as usize)) {
                *cell = name;
            }
        }
        if place == self.state.place {
            self.state.name = name;
        }
    }

    fn open(&mut self, request: RequestNumber, part: Part, port: &mut impl Port) -> Option<Event> {
        self.file = Some(File { request, part, step: Reading::Opening });
        port.open();
        None
    }

    fn decode_photo(&mut self, request: RequestNumber, piece: Piece, port: &mut impl Port) -> Option<Event> {
        let photo = self.photo?;
        self.decode(
            request,
            DecodeRequest {
                kind: piece.kind,
                sampling: photo.photo.sampling,
                size: photo.photo.size,
                source: BusAddress(FILE_SOURCE.0 + photo.jpeg_offset),
                bytes: piece.bytes.saturating_sub(photo.jpeg_offset),
                target: photo.header().photo.address,
            },
            port,
        )
    }

    fn decode(&mut self, request: RequestNumber, decode: DecodeRequest, port: &mut impl Port) -> Option<Event> {
        let start = self.next_start();
        self.decoding = Some((request, start));
        self.decoder_held = true;
        port.start_decoder(start, &decode);
        None
    }

    fn release_decoder(&mut self, port: &mut impl Port) {
        if core::mem::take(&mut self.decoder_held) {
            port.release_decoder();
        }
    }

    fn next_start(&mut self) -> Start {
        self.starts = self.starts.wrapping_add(1);
        Start(self.starts)
    }

    fn draw(&mut self, request: RequestNumber, step: Step, port: &mut impl Port) -> Option<Event> {
        let start = self.next_start();
        let (device, started) = match step {
            Step::Scale(scale) => (Device::Scaler, port.start_scaler(start, &scale)),
            Step::Turn(turn) => (Device::CopyEngine, port.start_turn(start, &turn)),
            Step::Complete(edge) => {
                port.complete(&edge);
                return Some(Event::Answer(request, Answer::Drawn));
            }
            Step::Frame { memory, frame } => {
                port.frame(memory, &frame);
                return Some(Event::Answer(request, Answer::Drawn));
            }
        };
        match started {
            Ok(()) => {
                self.drawing = Some(Drawing { request, start, device });
                None
            }
            Err(Refused) => Some(Event::Answer(request, Answer::LimitReached)),
        }
    }

    /// A frame that is gone before `run` starts.
    #[inline(never)]
    fn answer(&mut self, message: Message, port: &mut impl Port) -> Option<Event> {
        match message {
            Message::File(answer) if self.file.is_some() => return self.file_answer(answer, port),
            Message::FrameShown if self.seat != Seat::Stock => {
                // The library reports a frame after the picture has left the other buffer.
                self.run(Event::FrameInterrupt, port);
                return Some(Event::FrameInterrupt);
            }
            Message::Decoded(start) => {
                if let Some((request, _)) = self.decoding.take_if(|(_, running)| *running == start) {
                    let result = port.decoder_result();
                    self.release_decoder(port);
                    // The session then asks for a reset, whose answer says that the decoder is lost.
                    let lost = port.lost(Device::Decoder);
                    return Some(Event::Answer(request, if lost { Answer::LimitReached } else { Answer::Decoded(result) }));
                }
            }
            Message::DecoderInputNeeded(start) => {
                if let Some((request, _)) = self.decoding.take_if(|(_, running)| *running == start) {
                    port.stop_decoder_limit();
                    return Some(Event::Answer(request, Answer::InputNeeded));
                }
            }
            Message::DecoderLimit(start) => {
                if let Some((request, _)) = self.decoding.filter(|(_, running)| *running == start) {
                    return Some(Event::Answer(request, Answer::LimitReached));
                }
            }
            Message::Drawn(start) => {
                if let Some(Drawing { request, device, .. }) = self.drawing.filter(|drawing| drawing.start == start) {
                    if port.drawing_result(device).is_err() {
                        return Some(Event::Answer(request, Answer::LimitReached));
                    }
                    self.drawing = None;
                    port.release_drawing(device);
                    return Some(Event::Answer(request, Answer::Drawn));
                }
            }
            Message::DrawingLimit(start) => {
                if let Some(Drawing { request, .. }) = self.drawing.filter(|drawing| drawing.start == start) {
                    return Some(Event::Answer(request, Answer::LimitReached));
                }
            }
            _ => {}
        }
        self.dropped = self.dropped.saturating_add(1);
        None
    }

    fn file_answer(&mut self, answer: Result<FileAnswer, ReadFailure>, port: &mut impl Port) -> Option<Event> {
        let File { request, part, step } = self.file?;
        let (_, bytes, target) = part.place(self.file_bytes);
        let step = match (step, answer) {
            (Reading::Finding, Ok(FileAnswer::Found)) => {
                self.name_found(port.found());
                port.open();
                Reading::Opening
            }
            (Reading::Finding, Err(failure)) => return self.read_done(request, part, Err(failure), port),
            (Reading::Opening, Ok(FileAnswer::Opened(file))) => self.opened(file, part, port),
            (Reading::Opening, Err(failure)) => return self.read_done(request, part, Err(failure), port),
            (Reading::Positioning(file), Ok(FileAnswer::Positioned)) => {
                port.read(file, bytes, target);
                Reading::Reading(file)
            }
            (Reading::Reading(file), Ok(FileAnswer::Read)) => {
                port.close(file, bytes);
                Reading::Closing(Ok(()))
            }
            (Reading::Positioning(file) | Reading::Reading(file), Err(failure)) => {
                port.close(file, bytes);
                Reading::Closing(Err(failure))
            }
            (Reading::Closing(result), Ok(FileAnswer::Closed) | Err(_)) => return self.read_done(request, part, result, port),
            _ => {
                self.dropped = self.dropped.saturating_add(1);
                return None;
            }
        };
        self.file = Some(File { request, part, step });
        None
    }

    fn opened(&mut self, file: FileHandle, part: Part, port: &mut impl Port) -> Reading {
        let Some(file_bytes) = port.file_bytes(file) else {
            port.close(file, 0);
            return Reading::Closing(Err(ReadFailure::File));
        };
        self.file_bytes = file_bytes;
        let (offset, bytes, target) = part.place(file_bytes);
        if offset == 0 {
            port.read(file, bytes, target);
            Reading::Reading(file)
        } else {
            port.position(file, offset);
            Reading::Positioning(file)
        }
    }

    fn read_done(&mut self, request: RequestNumber, part: Part, result: Result<(), ReadFailure>, port: &mut impl Port) -> Option<Event> {
        self.file = None;
        if let Some(reset) = self.reset.take() {
            self.release_decoder(port);
            return Some(reset_done(reset, Device::Decoder, port));
        }
        let answer = match (part, result) {
            (Part::Head, Ok(())) => {
                self.photo = PhotoFile::read(port.head(self.file_bytes.min(HEAD_BYTES)), self.file_bytes).ok();
                if let (None, Some((offset, bytes))) = (self.grid, self.photo.and_then(|photo| photo.exif)) {
                    (self.state.exif, self.state.exif_bytes) = (FILE_SOURCE.0 + offset, bytes);
                }
                Answer::Read(self.photo.as_ref().map(PhotoFile::header).ok_or(ReadFailure::File))
            }
            (Part::Head, Err(failure)) => Answer::Read(Err(failure)),
            (Part::Rest(piece), Ok(())) => return self.decode_photo(request, piece, port),
            (Part::Rest(_) | Part::Piece(_), result) => Answer::PieceRead(result),
        };
        Some(Event::Answer(request, answer))
    }
}
