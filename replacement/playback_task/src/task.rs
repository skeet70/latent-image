//! The player on stock's queue 4: which messages it takes, and what each of its requests becomes.

use xm1_player::border::Frame;
use xm1_player::measure::MeasuredArea;
use xm1_player::photo_file::{PhotoFile, Sampling, HEAD_BYTES};
use xm1_player::pieces::{Piece, PieceKind};
use xm1_player::request::EdgeCompletion;
use crate::erase::{Erase, Next, Target, Why};
use crate::order::{self, Answer as Erased, Ask};
use crate::own::{Command as OwnCommand, Name, Numbered, Reason, Screen, State};
use xm1_player::session::{Action, Answer, Command, DecodeFailure, Device, DisplayBuffer, Event, Image, Lost, Page, PictureId, Player, ReadFailure, Report, RequestNumber};
use xm1_player::view::{Display, Grid, Step};
use xm1_player::zoom::{Direction, Zoom};
use xm1_player::{BusAddress, Orientation, ScaleRequest, Size};

pub const FILE_SOURCE: BusAddress = BusAddress(0x45fc_9c00);
pub const PREVIEW_SOURCE: BusAddress = BusAddress(0x4678_0c00);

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
    Page(Grid),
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
    Enter(Entry),
    CatalogOpened,
    FilesListed,
    OutputDark,
    /// The planes have their new output for two frames.
    OutputSettled,
    OutputReady,
    Choose(Tag, Choice),
    Chosen(Result<(), ReadFailure>),
    Show(Tag, Output, View),
    /// A television came or went.
    Connect(Tag, Output),
    /// A command of stock's interface that 0.1 does not have.
    Refused(Tag),
    Leave(Tag),
    OutputLeft,
    OutputCleared,
    /// From the owned interface.
    Own(Numbered),
    File(Result<FileAnswer, ReadFailure>),
    /// The card's worker has answered an order.
    Ordered,
    /// The task that copies to a computer asks for the files' memory. It gets `lend`.
    Borrow,
    /// It has given the memory back.
    Returned,
    Decoded(Start),
    DecoderInputNeeded(Start),
    DecoderLimit(Start),
    Drawn(Start),
    DrawingLimit(Start),
    FrameShown,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub tag: Tag,
    pub numbering: Numbering,
    pub output: Output,
}

/// The device whose file numbering `0x00711118` selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Numbering(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Newest,
    /// Stock's path of the picture.
    Named(BusAddress),
    Step(i32),
}

/// A row of stock's output table at `0x0121c80c`, and whether the photo fills the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub row: u32,
    /// The interface's code of the HDMI resolution, `0xd1` to `0xd9`.
    pub resolution: u32,
    pub fill: bool,
}

impl Output {
    pub const fn display(self) -> Option<Display> {
        Some(match self.row {
            0 | 1 | 2 | 5 => Display::Standard,
            3 | 4 | 8 => Display::Letterbox,
            6 | 9 => Display::High { fill: self.fill },
            7 => Display::Vga,
            _ => return None,
        })
    }
}

/// Why no picture of the card can be chosen, by the notice that stock's interface knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum CardFault {
    NoCard = 0x901,
    /// Bit 3 of the card's word.
    Unusable = 0x903,
    Unreadable = 0x904,
}

/// The card's word from `0x007101e4`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct CardWord(pub u8);

impl CardWord {
    pub const WRITE_PROTECTED: u8 = 1 << 4;
    pub const UNREADABLE: u8 = 1 << 1;

    pub const fn is_clear(self) -> bool {
        self.0 & !Self::WRITE_PROTECTED == 0
    }

    /// What `0x00ec6934` makes of the word.
    pub const fn state(self) -> u32 {
        match self.fault() {
            Ok(()) => 1,
            Err(CardFault::NoCard) => 2,
            Err(CardFault::Unusable) => 3,
            Err(CardFault::Unreadable) => 4,
        }
    }

    pub const fn fault(self) -> Result<(), CardFault> {
        if self.0 & 1 != 0 {
            Err(CardFault::NoCard)
        } else if self.0 & 6 != 0 {
            Err(CardFault::Unreadable)
        } else if self.0 & 8 != 0 {
            Err(CardFault::Unusable)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Entered,
    CardFault(Tag, CardFault),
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
    /// Asks for `CatalogOpened`.
    fn open_catalog(&mut self);
    /// Asks for `OutputDark` when the change to the output would show; false when it would not.
    fn darken_output(&mut self) -> bool;
    /// Gives the planes to the output. Asks for `OutputSettled`.
    fn set_output(&mut self);
    /// Asks for `OutputReady`.
    fn confirm_output(&mut self);
    /// Asks for `FilesListed`; false without a readable card.
    fn list_files(&mut self, numbering: Numbering) -> bool;
    fn examine_card(&mut self) -> Result<(), CardFault>;
    /// Asks for `Chosen`.
    fn choose(&mut self, choice: Choice);
    /// Tells the other tasks and the interface which picture is chosen.
    fn announce_choice(&mut self);
    /// Asks for `OutputLeft`.
    fn leave_output(&mut self);
    /// Asks for `OutputCleared`.
    fn clear_output(&mut self);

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
    /// The image has the worker that erases.
    fn erases(&self) -> bool;
    /// Gives an order for the picture of the path. Asks for `Ordered`.
    fn order(&mut self, ask: Ask);
    /// The worker's answer, the identity it found, and whether another file goes with it.
    fn ordered(&mut self) -> (Option<Erased>, order::Identity, bool);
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

    /// The output of the next entry.
    fn connect(&mut self, output: Output);
    fn show(&mut self, buffer: BusAddress, display: Display);
    /// Counts the levels and marks the blown pairs; gives the place of both.
    fn measure(&mut self, memory: BusAddress, area: &MeasuredArea) -> u32;

    fn zoom_marks(&mut self, marks: ZoomMarks);
    /// Answers `Borrow`. `true`: the memory and the order record are the borrower's until `Returned`.
    fn lend(&mut self, lent: bool);
    /// Asks the borrower for `Returned`.
    fn recall(&mut self);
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
    Free,
    Ours,
    Leaving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visit {
    Outside,
    Entering { entry: Entry, files: bool, output: bool },
    Inside,
    Choosing(Tag),
    Connecting(Tag),
    Leaving(Tag, Exit),
    Lending { shown: bool },
    /// `shown`: a picture or a page comes back afterwards.
    Lent { shown: bool },
}

/// What the exit waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit {
    Devices,
    Output,
    Planes,
}

pub struct Task {
    player: Player,
    visit: Visit,
    display: Display,
    seat: Seat,
    /// Stock's interface waits for the notice with this tag.
    owed: Option<Tag>,
    /// The owned interface has taken over.
    own: bool,
    state: State,
    published: State,
    grid: Option<Grid>,
    names: [Name; Grid::Hundred.cells() as usize],
    picture: PictureId,
    file_bytes: u32,
    photo: Option<PhotoFile>,
    /// Size and digest of the file on the display.
    shown: Option<(u32, u32)>,
    file: Option<File>,
    erase: Erase,
    numbering: Numbering,
    listing: Listing,
    /// Stock's way out or another output, until the erase has ended.
    later: Option<Message>,
    decoding: Option<(RequestNumber, Start)>,
    decoder_held: bool,
    drawing: Option<Drawing>,
    /// A decoder reset that waits for the end of a read.
    reset: Option<RequestNumber>,
    starts: u32,
    dropped: u32,
    /// Commands with a tag that got no more than their notice.
    refused: u32,
    stock_shows: u32,
}

/// Marks the number of a picture that the owned interface chose by its place.
const OWN: u32 = 1 << 31;

/// How often the card was listed. A place holds another picture after each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Listing(u8);
impl Listing {
    const PLACE_BITS: u32 = 24;

    fn next(self) -> Self {
        Self((self.0 + 1) % 128)
    }
    fn picture(self, place: u32) -> PictureId {
        PictureId(OWN | u32::from(self.0) << Self::PLACE_BITS | place)
    }
}

/// `None` for a picture that stock chose.
fn place_of(PictureId(picture): PictureId) -> Option<u32> {
    (picture & OWN != 0).then_some(picture & ((1 << Listing::PLACE_BITS) - 1))
}

fn reset_done(request: RequestNumber, device: Device, port: &impl Port) -> Event {
    Event::Answer(request, Answer::Reset(if port.lost(device) { Err(Lost) } else { Ok(()) }))
}

fn prepare_output(port: &mut impl Port) {
    if !port.darken_output() {
        port.set_output();
    }
}

impl Task {
    pub const fn new() -> Self {
        Self {
            player: Player::new(Display::Standard),
            visit: Visit::Outside,
            seat: Seat::Free,
            display: Display::Standard,
            owed: None,
            own: false,
            state: State::NOTHING,
            published: State::NOTHING,
            grid: None,
            names: [Name::NONE; Grid::Hundred.cells() as usize],
            picture: PictureId(0),
            file_bytes: 0,
            photo: None,
            shown: None,
            file: None,
            erase: Erase::new(),
            numbering: Numbering(0),
            listing: Listing(0),
            later: None,
            decoding: None,
            decoder_held: false,
            drawing: None,
            reset: None,
            starts: 0,
            dropped: 0,
            refused: 0,
            stock_shows: 0,
        }
    }

    /// Answers that nobody waited for.
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    pub fn handle(&mut self, message: Message, port: &mut impl Port) {
        self.take(message, port);
        if let (Visit::Lending { shown }, Seat::Free) = (self.visit, self.seat) {
            let lent = self.later.is_none();
            self.visit = if lent { Visit::Lent { shown } } else { Visit::Inside };
            port.lend(lent);
        }
        let away = self.erase.is_working() || matches!(self.visit, Visit::Lending { .. } | Visit::Lent { .. });
        if let Some(later) = self.later.take_if(|_| !away) {
            self.take(later, port);
        }
        self.state.erase = self.erase.progress;
        if let (Visit::Leaving(tag, Exit::Devices), Seat::Free) = (self.visit, self.seat) {
            self.visit = Visit::Leaving(tag, Exit::Output);
            port.leave_output();
        }
        if self.own && self.state != self.published {
            self.published = self.state;
            port.publish(&self.state);
        }
    }

    fn take(&mut self, message: Message, port: &mut impl Port) {
        if let Message::Choose(..) | Message::Show(..) | Message::Connect(..) | Message::Leave(_) = message {
            self.erase.cancel_question();
        }
        match (message, self.visit) {
            (Message::Enter(entry), Visit::Outside) => {
                if let Some(display) = self.connect(entry.output, port) {
                    self.display = display;
                }
                self.numbering = entry.numbering;
                port.open_catalog();
                prepare_output(port);
                port.notify(Notice::Entered);
                self.visit = Visit::Entering { entry, files: false, output: false };
            }
            (Message::CatalogOpened, Visit::Entering { entry, .. }) => {
                if !port.list_files(entry.numbering) {
                    self.arrive(true, false, port);
                }
            }
            (Message::FilesListed, Visit::Entering { .. }) => self.arrive(true, false, port),
            (Message::OutputDark, Visit::Entering { .. } | Visit::Connecting(_)) => port.set_output(),
            (Message::OutputSettled, Visit::Entering { .. } | Visit::Connecting(_)) => port.confirm_output(),
            (Message::OutputReady, Visit::Entering { .. }) => self.arrive(false, true, port),
            (Message::Choose(tag, choice), Visit::Inside) => {
                port.choose(choice);
                self.visit = Visit::Choosing(tag);
            }
            (Message::Chosen(result), Visit::Choosing(tag)) => {
                self.visit = Visit::Inside;
                if result.is_ok() {
                    port.announce_choice();
                }
                port.notify(if result.is_ok() { Notice::Done(tag) } else { Notice::CannotDisplay(tag) });
            }
            (Message::Show(tag, output, view), Visit::Inside) => match (self.connect(output, port), view) {
                (Some(display), View::OnePicture) => self.show(tag, display, port),
                (Some(display), View::Page(grid)) => self.page_for_stock(tag, grid, display, port),
                (Some(display), View::Zoom(key)) if self.seat == Seat::Ours => self.zoom_for_stock(tag, key, display, port),
                _ => port.notify(Notice::CannotDisplay(tag)),
            },
            (Message::Connect(tag, output), Visit::Inside) => match self.connect(output, port) {
                Some(display) => {
                    self.display = display;
                    self.visit = Visit::Connecting(tag);
                    prepare_output(port);
                }
                None => port.notify(Notice::CannotDisplay(tag)),
            },
            (Message::OutputReady, Visit::Connecting(tag)) => {
                self.visit = Visit::Inside;
                port.notify(Notice::Done(tag));
                if self.seat == Seat::Ours {
                    self.run(Event::Command(Command::Output(self.display)), port);
                }
            }
            (Message::Own(Numbered(number, command)), Visit::Inside) => self.obey(number, command, port),
            (Message::Leave(_), _) if self.erase.is_working() => {
                self.erase.stop();
                if let Some(Message::Connect(tag, _)) = self.later.replace(message) {
                    port.notify(Notice::CannotDisplay(tag));
                }
            }
            (Message::Connect(..), _) if self.erase.is_working() && self.later.is_none() => self.later = Some(message),
            (Message::Ordered, _) if self.erase.is_working() => {
                let (answer, identity, pair) = port.ordered();
                let next = self.erase.answered(answer, &identity, pair, self.shown);
                self.erase_next(next, port);
            }
            (Message::File(answer), _) if self.erase.is_finding() => {
                let next = self.erase.found(answer.is_ok());
                self.erase_next(next, port);
            }
            (Message::FilesListed, _) if self.erase.is_working() => self.listed_anew(port),
            (Message::Choose(tag, _) | Message::Show(tag, ..) | Message::Connect(tag, _), _) if self.erase.is_working() => {
                self.refused = self.refused.saturating_add(1);
                port.notify(Notice::CannotDisplay(tag));
            }
            (Message::Borrow, Visit::Inside) if !self.erase.is_working() && self.owed.is_none() => {
                let shown = self.seat == Seat::Ours;
                self.visit = Visit::Lending { shown };
                if shown {
                    self.seat = Seat::Leaving;
                    self.run(Event::Command(Command::Leave), port);
                }
            }
            (Message::Borrow, _) => port.lend(false),
            (Message::Returned, Visit::Lent { shown }) => {
                self.visit = Visit::Inside;
                if shown && self.later.is_none() {
                    self.show_again(port);
                }
            }
            (Message::Leave(_), Visit::Lending { .. } | Visit::Lent { .. }) => {
                self.later = Some(message);
                if let Visit::Lent { .. } = self.visit {
                    port.recall();
                }
            }
            (Message::Leave(tag), Visit::Entering { .. } | Visit::Inside | Visit::Choosing(_) | Visit::Connecting(_)) => {
                self.visit = Visit::Leaving(tag, Exit::Devices);
                if self.seat == Seat::Ours {
                    self.seat = Seat::Leaving;
                    self.run(Event::Command(Command::Leave), port);
                }
            }
            (Message::OutputLeft, Visit::Leaving(tag, Exit::Output)) => {
                self.visit = Visit::Leaving(tag, Exit::Planes);
                port.clear_output();
            }
            (Message::OutputCleared, Visit::Leaving(tag, Exit::Planes)) => {
                self.visit = Visit::Outside;
                self.own = false;
                port.notify(Notice::Done(tag));
            }
            (Message::Enter(Entry { tag, .. }) | Message::Choose(tag, _) | Message::Show(tag, ..) | Message::Connect(tag, _) | Message::Refused(tag), _) => {
                self.refused = self.refused.saturating_add(1);
                port.notify(Notice::CannotDisplay(tag));
            }
            (message, _) => {
                if let Some(event) = self.answer(message, port) {
                    self.run(event, port);
                }
            }
        }
    }

    fn connect(&self, output: Output, port: &mut impl Port) -> Option<Display> {
        port.connect(output);
        output.display()
    }

    fn arrive(&mut self, files_now: bool, output_now: bool, port: &mut impl Port) {
        let Visit::Entering { entry, files, output } = self.visit else { return };
        let (files, output) = (files | files_now, output | output_now);
        if !(files && output) {
            self.visit = Visit::Entering { entry, files, output };
            return;
        }
        self.visit = Visit::Inside;
        self.state = State { pictures: port.pictures(), ..State::NOTHING };
        let card = port.examine_card();
        port.notify(card.map_or_else(|fault| Notice::CardFault(entry.tag, fault), |()| Notice::Done(entry.tag)));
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

    fn show_again(&mut self, port: &mut impl Port) {
        self.sit(self.display, port);
        match self.grid.take() {
            Some(grid) => self.page(grid, self.state.place, port),
            None => self.run(Event::Command(Command::Show(self.picture)), port),
        }
    }

    fn page_for_stock(&mut self, tag: Tag, grid: Grid, display: Display, port: &mut impl Port) {
        port.keep_chosen_path();
        self.owed = Some(tag);
        self.state.pictures = port.pictures();
        let (place, _) = port.chosen();
        self.sit(display, port);
        self.page(grid, place, port);
        if self.player.is_idle() {
            self.answer_stock(Notice::Done, port);
        }
    }

    fn sit(&mut self, display: Display, port: &mut impl Port) {
        self.display = display;
        if self.seat == Seat::Free {
            self.player.enter(display, port.on_display());
            self.seat = Seat::Ours;
        } else {
            self.run(Event::Command(Command::Output(display)), port);
        }
    }

    fn erase_next(&mut self, next: Next, port: &mut impl Port) {
        // A device that did not come out of its reset may still write into the memory an order lends.
        let lost = [Device::Decoder, Device::Scaler, Device::CopyEngine].into_iter().any(|device| port.lost(device));
        match next {
            Next::Order(_) if lost => {
                let next = self.erase.give_up();
                self.erase_next(next, port);
            }
            Next::Order(ask) => port.order(ask),
            Next::Find(place) => port.find(place, false),
            Next::ListAnew => {
                self.shown = None;
                self.state.screen = Screen::Loading;
                if !port.list_files(self.numbering) {
                    self.listed_anew(port);
                }
            }
            Next::Nothing => {}
        }
    }

    fn listed_anew(&mut self, port: &mut impl Port) {
        self.listing = self.listing.next();
        self.erase.listed();
        self.state.pictures = port.pictures();
        match (self.state.pictures.checked_sub(1), self.grid) {
            (None, _) => {
                self.grid = None;
                self.state = State { command: self.state.command, screen: Screen::Loading, ..State::NOTHING };
                let empty = Page { grid: Grid::Nine, first: self.listing.picture(0), pictures: 0 };
                self.run(Event::Command(Command::ShowPage(empty)), port);
            }
            (Some(last), None) => self.single(self.state.place.min(last), port),
            (Some(last), Some(grid)) => {
                self.grid = None;
                self.page(grid, self.state.place.min(last), port);
            }
        }
    }

    fn ask_to_erase(&mut self, number: Tag, target: Target, port: &mut impl Port) {
        let shown = self.grid.is_none() && self.shown.is_some() && matches!(self.state.screen, Screen::Photo | Screen::CannotDisplay);
        let why = if !port.erases() {
            Why::NotInImage
        } else if !self.player.is_idle() || target == Target::Shown && !shown {
            Why::NotNow
        } else {
            let next = self.erase.ask(number, target, if target == Target::Shown { 1 } else { self.state.pictures });
            return self.erase_next(next, port);
        };
        self.erase.refuse(why);
    }

    fn obey(&mut self, number: Tag, command: OwnCommand, port: &mut impl Port) {
        if self.erase.is_working() {
            if command == OwnCommand::StopErasing {
                self.state.command = number.0;
                self.erase.stop();
            }
            return;
        }
        // Stock's interface would wait for a picture that nobody shows any more.
        if let Some(tag) = self.owed.take() {
            port.notify(Notice::Done(tag));
        }
        self.own = true;
        self.state.command = number.0;
        self.state.pictures = port.pictures();
        self.sit(self.display, port);
        let Some(last) = self.state.pictures.checked_sub(1) else {
            self.state = State { command: number.0, screen: Screen::NoPictures, ..State::NOTHING };
            return;
        };
        let place = self.state.place.min(last);
        if !matches!(command, OwnCommand::EraseConfirmed(_)) {
            self.erase.cancel();
        }
        match (command, self.grid) {
            (OwnCommand::Erase(target), _) => self.ask_to_erase(number, target, port),
            (OwnCommand::EraseConfirmed(_), _) if !self.player.is_idle() => self.erase.cancel_question(),
            (OwnCommand::EraseConfirmed(asked), _) => {
                let next = self.erase.confirm(asked);
                self.erase_next(next, port);
            }
            (OwnCommand::StopErasing, _) => {}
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
        self.picture = self.listing.picture(place);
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
            self.run(Event::Command(Command::ShowPage(Page { grid, first: self.listing.picture(first), pictures })), port);
        }
        self.state.name = self.names[(place - first) as usize];
    }

    fn zoom_for_stock(&mut self, tag: Tag, key: ZoomKey, display: Display, port: &mut impl Port) {
        self.owed = Some(tag);
        self.sit(display, port);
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
            Action::Read(request, picture) if place_of(picture).is_some() => {
                (self.photo, self.shown) = (None, None);
                self.file = Some(File { request, part: Part::Head, step: Reading::Finding });
                port.find(place_of(picture)?, self.grid.is_none());
                None
            }
            Action::Read(request, _) => {
                port.take_kept_path();
                (self.photo, self.shown) = (None, None);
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
                port.show(buffer, self.display);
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
            Report::CellFailed(picture, failure) => {
                let Some(cell) = place_of(picture).and_then(|place| place.checked_sub(self.state.first)) else { return };
                self.state.failed[cell as usize / 32] |= 1 << (cell % 32);
                self.state.reason = failure.into();
            }
            Report::PageShown => {
                self.state.screen = if self.grid.is_some() { Screen::Page } else { Screen::NoPictures };
                self.answer_stock(Notice::Done, port);
            }
            Report::Left => {
                self.seat = Seat::Free;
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
            Message::FrameShown if self.seat != Seat::Free => {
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
                let head = port.head(self.file_bytes.min(HEAD_BYTES));
                self.photo = PhotoFile::read(head, self.file_bytes).ok();
                let start = &head[..head.len().min(order::HEAD_BYTES as usize)];
                self.shown = Some((self.file_bytes, order::digest(order::NO_BYTES, start)));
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
