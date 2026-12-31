//! Serves a computer's session from the card. It takes one message at a time and waits for nothing.

use crate::device::Transaction;
use crate::list::{Entry, List};
use crate::ptp::{ends_full, pieces, Battery, Camera, Card, FileIndex, FolderIndex, Outcome, Piece, Pieces, Session, Space, Step, HEAD, STORE_REMOVED};
use crate::thumbnail;

/// The most that one of the two buffers takes.
pub const PIECE_BYTES: u32 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct FileHandle(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffer {
    First,
    Second,
}

impl Buffer {
    const fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}

/// The card or the file could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message<'a> {
    /// One packet from the computer.
    Packet(&'a [u8]),
    /// The last `send` or `send_front` has gone.
    Sent,
    Cancelled(Transaction),
    /// The bus or the computer's reset request.
    Reset,
    CardOut,
    /// The answer to `claim`. `false`: the camera is occupied after all.
    Claimed(bool),
    /// `None` behind the last entry.
    Found(Result<Option<Entry>, CardError>),
    Opened(Result<FileHandle, CardError>),
    Positioned(Result<(), CardError>),
    Read(Result<(), CardError>),
    Closed,
}

/// Each order to the card asks for one message. A second order waits for it.
pub trait Port {
    fn camera(&self) -> Camera;
    fn battery(&self) -> Battery;
    fn space(&self) -> Option<Space>;
    fn packet_bytes(&self) -> usize;

    /// Closes playback and menu. Asks for `Claimed`.
    fn claim(&mut self);
    /// Live view returns.
    fn release(&mut self);

    /// Asks for `Found`. `None`: the entries of `DCIM`.
    fn find(&mut self, folder: Option<[u8; 8]>);
    /// Asks for `Found`.
    fn find_next(&mut self);
    /// Asks for `Opened`.
    fn open(&mut self, folder: [u8; 8], name: [u8; 12]);
    /// Asks for `Positioned`.
    fn position(&mut self, file: FileHandle, offset: u32);
    /// Asks for `Read`.
    fn read(&mut self, file: FileHandle, bytes: u32, to: Buffer);
    /// Asks for `Closed`.
    fn close(&mut self, file: FileHandle);
    /// The front of the buffer.
    fn copy_from(&self, buffer: Buffer, to: &mut [u8]);

    /// Asks for `Sent`, and `bytes` stay until then.
    fn send_front(&mut self, bytes: &[u8], empty_packet: bool);
    /// Asks for `Sent`.
    fn send(&mut self, buffer: Buffer, bytes: u32, empty_packet: bool);
    /// No `Sent` comes after it for what was on its way.
    fn drop_transfers(&mut self);
    /// Both bulk endpoints refuse until the computer clears them.
    fn halt(&mut self);
    /// The computer that cancelled may go on.
    fn ready(&mut self);
    fn notify(&mut self, notice: &[u8; 16]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seat {
    Camera,
    Asked,
    Listing(Option<FolderIndex>),
    Ours,
    /// Its list is worth nothing any more.
    Leaving,
}

/// The number of a piece of work. An order for an older one has no effect any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Number(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    Find,
    Open(Number, FileIndex),
    Position(Number, u32),
    Read(Number, u32),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Open {
    file: FileIndex,
    handle: FileHandle,
    /// `None` after a failure.
    position: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    Empty,
    Filling(Piece),
    Full(Piece),
    Sending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Copying {
    file: FileIndex,
    next: Option<Piece>,
    rest: Pieces,
    loads: [Load; 2],
    fills: Buffer,
    sends: Buffer,
}

impl Copying {
    fn load(&mut self, buffer: Buffer) -> &mut Load {
        &mut self.loads[buffer as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Nothing,
    Answer,
    Thumbnail(FileIndex),
    File(Copying),
}

struct Wanted {
    file: FileIndex,
    from: u32,
    bytes: u32,
    to: Buffer,
}

pub struct Task<'a> {
    session: Session,
    list: List<'a>,
    /// Answers, and the front of a file with its head.
    front: &'a mut [u8],
    seat: Seat,
    work: Work,
    number: Number,
    order: Option<Order>,
    open: Option<Open>,
}

impl<'a> Task<'a> {
    /// `front` has room for the head of a photo and for the numbers of all files that the list can take.
    pub fn new(list: List<'a>, front: &'a mut [u8]) -> Self {
        let (session, seat, work) = (Session::new(), Seat::Camera, Work::Nothing);
        Self { session, list, front, seat, work, number: Number(0), order: None, open: None }
    }

    pub fn handle<P: Port>(&mut self, message: Message, port: &mut P) {
        match message {
            Message::Packet(packet) => {
                let camera = if self.seat == Seat::Camera { port.camera() } else { Camera::Free };
                let step = self.session.packet(packet, port.packet_bytes(), camera, port.battery(), &self.list, self.front);
                self.step(step, port);
            }
            Message::Sent => self.sent(port),
            Message::Cancelled(transaction) => {
                if self.session.broken_off(Some(transaction)) {
                    self.break_off(port);
                }
                port.ready();
            }
            Message::Reset => {
                self.session.broken_off(None);
                self.break_off(port);
            }
            Message::CardOut => {
                if self.seat == Seat::Ours {
                    self.seat = Seat::Leaving;
                }
                if self.session.needs_camera() {
                    self.session.broken_off(None);
                    self.break_off(port);
                    port.notify(&STORE_REMOVED);
                    port.halt();
                }
            }
            Message::Claimed(ours) => self.claimed(ours, port),
            Message::Found(found) => self.found(found, port),
            Message::Opened(opened) => {
                let Some(Order::Open(number, file)) = self.order.take() else { return };
                match opened {
                    Ok(handle) => self.open = Some(Open { file, handle, position: Some(0) }),
                    Err(CardError) => self.failed(number, port),
                }
            }
            Message::Positioned(done) => {
                let Some(Order::Position(number, offset)) = self.order.take() else { return };
                self.moved(done.map(|()| offset), number, port);
            }
            Message::Read(done) => {
                let Some(Order::Read(number, to)) = self.order.take() else { return };
                self.moved(done.map(|()| to), number, port);
                if done.is_ok() && number == self.number {
                    self.filled(port);
                }
            }
            Message::Closed => {
                self.order = None;
                self.open = None;
            }
        }
        self.go_on(port);
    }

    fn step<P: Port>(&mut self, step: Step, port: &mut P) {
        match step {
            Step::Nothing => {}
            Step::Send { bytes } | Step::Close { bytes } => {
                self.begin(Work::Answer);
                port.send_front(&self.front[..bytes], ends_full(bytes, port.packet_bytes()));
            }
            Step::Open => {
                self.break_off(port);
                if self.seat == Seat::Ours {
                    self.opened(Outcome::Done, port);
                }
            }
            Step::File(part) => {
                let mut rest = pieces(part, PIECE_BYTES, port.packet_bytes());
                let next = rest.next();
                let mut copying = Copying { file: part.file, next, rest, loads: [Load::Empty; 2], fills: Buffer::First, sends: Buffer::First };
                if let Some(empty) = copying.next.take_if(|piece| piece.bytes == 0) {
                    *copying.load(Buffer::First) = Load::Full(empty);
                }
                self.begin(Work::File(copying));
            }
            Step::Thumbnail(file) => {
                self.begin(Work::Thumbnail(file));
                if self.list.file(file).is_none_or(|file| file.bytes == 0) {
                    self.failed(self.number, port);
                }
            }
            Step::Halt { .. } => {
                self.break_off(port);
                port.halt();
            }
        }
    }

    fn begin(&mut self, work: Work) {
        self.work = work;
        self.number.0 = self.number.0.wrapping_add(1);
    }

    fn break_off<P: Port>(&mut self, port: &mut P) {
        self.begin(Work::Nothing);
        port.drop_transfers();
    }

    fn opened<P: Port>(&mut self, outcome: Outcome, port: &mut P) {
        let step = self.session.opened(outcome, self.front);
        self.step(step, port);
    }

    fn claimed<P: Port>(&mut self, ours: bool, port: &mut P) {
        if self.seat != Seat::Asked {
            return;
        }
        if !ours {
            self.seat = Seat::Camera;
            self.opened(Outcome::Busy, port);
            return;
        }
        let space = port.space();
        self.list.clear(space);
        if space.is_some() {
            self.seat = Seat::Listing(None);
            self.order = Some(Order::Find);
            port.find(None);
        } else {
            self.seat = Seat::Ours;
            self.opened(Outcome::Done, port);
        }
    }

    fn found<P: Port>(&mut self, found: Result<Option<Entry>, CardError>, port: &mut P) {
        self.order = None;
        let Seat::Listing(within) = self.seat else { return };
        if !self.session.needs_camera() {
            self.seat = Seat::Leaving;
            return;
        }
        let folder = match found {
            Ok(Some(entry)) => match self.list.add(within, &entry) {
                Ok(()) => {
                    self.order = Some(Order::Find);
                    return port.find_next();
                }
                Err(_) => return self.not_listed(Outcome::GeneralError, port),
            },
            Ok(None) => FolderIndex(within.map_or(0, |FolderIndex(index)| index + 1)),
            Err(CardError) => return self.not_listed(Outcome::StoreNotThere, port),
        };
        match self.list.folder(folder) {
            Some(name) => {
                self.seat = Seat::Listing(Some(folder));
                self.order = Some(Order::Find);
                port.find(Some(name));
            }
            None => {
                self.seat = Seat::Ours;
                self.opened(Outcome::Done, port);
            }
        }
    }

    fn not_listed<P: Port>(&mut self, outcome: Outcome, port: &mut P) {
        self.seat = Seat::Leaving;
        self.opened(outcome, port);
    }

    fn moved<P: Port>(&mut self, position: Result<u32, CardError>, number: Number, port: &mut P) {
        if let Some(open) = &mut self.open {
            open.position = position.ok();
        }
        if position.is_err() {
            self.failed(number, port);
        }
    }

    fn failed<P: Port>(&mut self, number: Number, port: &mut P) {
        if number != self.number {
            return;
        }
        let step = match self.work {
            Work::Thumbnail(_) => self.session.thumbnail(None, self.front),
            Work::File(_) => self.session.failed(),
            Work::Nothing | Work::Answer => Step::Nothing,
        };
        self.step(step, port);
    }

    fn filled<P: Port>(&mut self, port: &mut P) {
        match &mut self.work {
            Work::File(copying) => {
                let buffer = copying.fills;
                if let Load::Filling(piece) = *copying.load(buffer) {
                    *copying.load(buffer) = Load::Full(piece);
                    copying.fills = buffer.other();
                }
            }
            &mut Work::Thumbnail(file) => {
                let Some(file) = self.list.file(file) else { return };
                let head = &mut self.front[..head_bytes(file.bytes) as usize];
                port.copy_from(Buffer::First, head);
                let bytes = thumbnail::find(head, file.kind).map(|place| {
                    let bytes = place.len();
                    self.front.copy_within(place, HEAD);
                    bytes
                });
                let step = self.session.thumbnail(bytes, self.front);
                self.step(step, port);
            }
            Work::Nothing | Work::Answer => {}
        }
    }

    fn sent<P: Port>(&mut self, port: &mut P) {
        let done = match &mut self.work {
            Work::File(copying) => {
                let buffer = copying.sends;
                *copying.load(buffer) = Load::Empty;
                copying.sends = buffer.other();
                copying.next.is_none() && copying.loads == [Load::Empty; 2]
            }
            Work::Answer => true,
            Work::Nothing | Work::Thumbnail(_) => false,
        };
        if done {
            self.begin(Work::Nothing);
            let step = self.session.sent(self.front);
            self.step(step, port);
        }
    }

    fn go_on<P: Port>(&mut self, port: &mut P) {
        self.send_next(port);
        if self.order.is_some() {
            return;
        }
        match (self.seat, self.session.needs_camera()) {
            (Seat::Camera, true) => {
                self.seat = Seat::Asked;
                port.claim();
            }
            (Seat::Ours, true) => {
                if let Some(wanted) = self.wanted() {
                    self.order_card(&wanted, port);
                }
            }
            (Seat::Ours, false) | (Seat::Leaving, _) => match self.open {
                Some(open) => self.close(open, port),
                None => {
                    self.seat = Seat::Camera;
                    port.release();
                    if self.session.needs_camera() {
                        self.seat = Seat::Asked;
                        port.claim();
                    }
                }
            },
            (Seat::Camera, false) | (Seat::Asked | Seat::Listing(_), _) => {}
        }
    }

    fn send_next<P: Port>(&mut self, port: &mut P) {
        let Work::File(copying) = &mut self.work else { return };
        let buffer = copying.sends;
        let Load::Full(piece) = *copying.load(buffer) else { return };
        *copying.load(buffer) = Load::Sending;
        if piece.head {
            let bytes = piece.bytes as usize;
            port.copy_from(buffer, &mut self.front[HEAD..HEAD + bytes]);
            port.send_front(&self.front[..HEAD + bytes], piece.empty_packet);
        } else {
            port.send(buffer, piece.bytes, piece.empty_packet);
        }
    }

    fn wanted(&self) -> Option<Wanted> {
        match &self.work {
            Work::File(copying) if copying.loads[copying.fills as usize] == Load::Empty => {
                let piece = copying.next?;
                Some(Wanted { file: copying.file, from: piece.from, bytes: piece.bytes, to: copying.fills })
            }
            &Work::Thumbnail(file) => Some(Wanted { file, from: 0, bytes: head_bytes(self.list.file(file)?.bytes), to: Buffer::First }),
            _ => None,
        }
    }

    fn order_card<P: Port>(&mut self, wanted: &Wanted, port: &mut P) {
        let number = self.number;
        match self.open {
            Some(open @ Open { file, position, .. }) if file != wanted.file || position.is_none() => self.close(open, port),
            Some(Open { handle, position, .. }) if position != Some(wanted.from) => {
                self.order = Some(Order::Position(number, wanted.from));
                port.position(handle, wanted.from);
            }
            Some(Open { handle, .. }) => {
                self.order = Some(Order::Read(number, wanted.from + wanted.bytes));
                if let Work::File(copying) = &mut self.work {
                    if let Some(piece) = copying.next {
                        *copying.load(wanted.to) = Load::Filling(piece);
                        copying.next = copying.rest.next();
                    }
                }
                port.read(handle, wanted.bytes, wanted.to);
            }
            None => {
                let Some(file) = self.list.file(wanted.file) else { return };
                let Some(folder) = self.list.folder(file.folder) else { return };
                self.order = Some(Order::Open(number, wanted.file));
                port.open(folder, file.name);
            }
        }
    }

    fn close<P: Port>(&mut self, open: Open, port: &mut P) {
        self.order = Some(Order::Close);
        port.close(open.handle);
    }
}

fn head_bytes(file: u64) -> u32 {
    file.min(thumbnail::HEAD_BYTES.into()) as u32
}
