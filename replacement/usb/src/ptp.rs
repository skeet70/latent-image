//! The picture transfer protocol, reading only. Stock's tables: `0xd8d1c8`, `0xd93654`.

use crate::device::Transaction;

pub(crate) const HEAD: usize = 12;

const STORE: u32 = 0x0001_0001;
const EVERYTHING: u32 = 0xffff_ffff;
const FOLDERS: u32 = 0x4000_0000;

/// All a computer can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Operation {
    DeviceInformation = 0x1001,
    OpenSession = 0x1002,
    CloseSession = 0x1003,
    Stores = 0x1004,
    StoreInformation = 0x1005,
    Count = 0x1006,
    Handles = 0x1007,
    Information = 0x1008,
    File = 0x1009,
    Thumbnail = 0x100a,
    /// Always refused. libgphoto2 2.5.34 tells its user of no refusal when the operation is not listed.
    Delete = 0x100b,
    PropertyDescription = 0x1014,
    PropertyValue = 0x1015,
    PartOfFile = 0x101b,
}

impl Operation {
    pub const ALL: [Self; 14] = [
        Self::DeviceInformation,
        Self::OpenSession,
        Self::CloseSession,
        Self::Stores,
        Self::StoreInformation,
        Self::Count,
        Self::Handles,
        Self::Information,
        Self::File,
        Self::Thumbnail,
        Self::Delete,
        Self::PropertyDescription,
        Self::PropertyValue,
        Self::PartOfFile,
    ];

    fn read(code: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|&operation| operation as u16 == code)
    }

    const fn parameters(self) -> usize {
        match self {
            Self::DeviceInformation | Self::CloseSession | Self::Stores => 0,
            Self::Count | Self::Handles | Self::PartOfFile => 3,
            Self::Delete => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Outcome {
    Done = 0x2001,
    GeneralError = 0x2002,
    NoSession = 0x2003,
    NotSupported = 0x2005,
    ParameterNotSupported = 0x2006,
    NoSuchStore = 0x2008,
    NoSuchObject = 0x2009,
    NoSuchProperty = 0x200a,
    /// Stock's answer to a delete on a write-protected card (`0xd8c000`).
    StoreReadOnly = 0x200e,
    AccessDenied = 0x200f,
    NoThumbnail = 0x2010,
    StoreNotThere = 0x2013,
    Busy = 0x2019,
    BadParameter = 0x201d,
    AlreadyOpen = 0x201e,
}

const BATTERY: u16 = 0x5001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Kind {
    Folder = 0x3001,
    Photo = 0x3801,
    Raw = 0xb103,
    Clip = 0x300d,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Folder, Self::Photo, Self::Raw, Self::Clip];
}

const THUMBNAIL_KIND: u16 = 0x3808;

/// Stands for the length in the list, which is made without opening a file. 0 would say that there is none.
const LONGEST_THUMBNAIL: u32 = 0xffff;

/// From 0 to 3, as stock's (`0xd82178`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Battery {
    Empty = 0,
    Low = 1,
    Medium = 2,
    Full = 3,
}

/// What the camera is doing when a computer asks for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    Free,
    /// A save, a clip, a self-timer, brackets, an armed word, the switch-off.
    Occupied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub capacity: u64,
    pub free: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderIndex(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIndex(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File {
    pub folder: FolderIndex,
    pub kind: Kind,
    /// `DSCF0001.JPG`.
    pub name: [u8; 12],
    pub bytes: u64,
    pub taken: Taken,
    /// May hold a picture of 160 x 120.
    pub thumbnail: bool,
}

/// The list that was made when the session opened.
pub trait Card {
    fn space(&self) -> Option<Space>;
    fn folders(&self) -> u16;
    /// `100_FUJI`.
    fn folder(&self, index: FolderIndex) -> Option<[u8; 8]>;
    fn files(&self) -> u32;
    fn file(&self, index: FileIndex) -> Option<File>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Object {
    Root,
    Folder(FolderIndex),
    File(FileIndex),
}

impl Object {
    const fn handle(self) -> u32 {
        match self {
            Self::Root => FOLDERS,
            Self::Folder(FolderIndex(index)) => FOLDERS + 1 + index as u32,
            Self::File(FileIndex(index)) => index + 1,
        }
    }

    fn read<C: Card>(handle: u32, card: &C) -> Option<Self> {
        match handle.checked_sub(FOLDERS) {
            Some(0) => Some(Self::Root),
            Some(number) => {
                let index = FolderIndex(u16::try_from(number - 1).ok()?);
                card.folder(index).map(|_| Self::Folder(index))
            }
            None => {
                let index = FileIndex(handle.checked_sub(1)?);
                card.file(index).map(|_| Self::File(index))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub file: FileIndex,
    pub from: u32,
    pub bytes: u32,
}

/// What the task does next. Nothing here changes the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// The front of the buffer goes to the computer.
    Send { bytes: usize },
    /// Drop what is on its way to the computer, get ready, make the list, then `opened`.
    Open,
    /// Go back to live view, and send the front of the buffer.
    Close { bytes: usize },
    /// The front of the buffer is the head of the data; the part of the file follows.
    File(Part),
    /// Put the thumbnail behind `HEAD` bytes of the buffer, then `thumbnail`.
    Thumbnail(FileIndex),
    /// Both bulk endpoints refuse.
    Halt { session_over: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Opening { id: u32 },
    Thumbnail,
    Data { answer: Outcome, value: Option<u32> },
    Answer,
}

pub struct Session {
    open: Option<u32>,
    transaction: Transaction,
    phase: Phase,
    refused: bool,
    unwanted: Option<u32>,
    bad_packets: u8,
}

const MOST_BAD_PACKETS: u8 = 3;

struct Command {
    code: u16,
    transaction: Transaction,
    parameters: [u32; 5],
}

struct Head {
    bytes: u32,
    kind: u16,
    code: u16,
    transaction: Transaction,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

impl Head {
    fn read(packet: &[u8]) -> Option<Self> {
        (packet.len() >= HEAD).then(|| Self {
            bytes: word(packet, 0),
            kind: u16::from_le_bytes([packet[4], packet[5]]),
            code: u16::from_le_bytes([packet[6], packet[7]]),
            transaction: Transaction(word(packet, 8)),
        })
    }

    fn command(&self, packet: &[u8]) -> Option<Command> {
        let parameters = &packet[HEAD..];
        if self.kind != 1 || self.bytes as usize != packet.len() || parameters.len() % 4 != 0 || parameters.len() > 20 {
            return None;
        }
        let mut words = [0; 5];
        for (place, bytes) in words.iter_mut().zip(parameters.chunks_exact(4)) {
            *place = word(bytes, 0);
        }
        Some(Command { code: self.code, transaction: self.transaction, parameters: words })
    }
}

impl Session {
    pub const fn new() -> Self {
        Self { open: None, transaction: Transaction(0), phase: Phase::Idle, refused: false, unwanted: None, bad_packets: 0 }
    }

    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// From `Step::Open` to the end of the session.
    pub const fn needs_camera(&self) -> bool {
        self.open.is_some() || matches!(self.phase, Phase::Opening { .. })
    }

    /// The computer broke off, or the bus went. A session survives only a cancel.
    ///
    /// `false`: the cancelled transaction is not the last one, and what is under way goes on.
    pub fn broken_off(&mut self, cancelled: Option<Transaction>) -> bool {
        match cancelled {
            Some(transaction) if transaction != self.transaction => return false,
            Some(_) => {
                self.phase = Phase::Idle;
                self.unwanted = None;
            }
            None => *self = Self::new(),
        }
        true
    }

    /// `packet` came on the bulk endpoint, whose packets have `longest` bytes.
    pub fn packet<C: Card>(&mut self, packet: &[u8], longest: usize, camera: Camera, battery: Battery, card: &C, to: &mut [u8]) -> Step {
        if let Some(left) = self.unwanted {
            let left = left.saturating_sub(packet.len() as u32);
            self.unwanted = (left > 0 && packet.len() == longest).then_some(left);
            return Step::Nothing;
        }
        let head = Head::read(packet);
        if let Some(head) = &head {
            if head.kind == 2 && self.refused && head.transaction == self.transaction {
                let left = head.bytes.saturating_sub(packet.len() as u32);
                self.refused = false;
                self.unwanted = (left > 0 && packet.len() == longest).then_some(left);
                return Step::Nothing;
            }
        }
        match head.and_then(|head| head.command(packet)) {
            // The program that waited for the last answer is gone. Halted, libgphoto2 2.5.34 loses 8 seconds before it resets.
            Some(command) if self.phase != Phase::Idle && command.code == Operation::OpenSession as u16 => {
                *self = Self::new();
                self.command(&command, camera, battery, card, to)
            }
            Some(command) if self.phase == Phase::Idle => {
                self.bad_packets = 0;
                self.command(&command, camera, battery, card, to)
            }
            _ => self.bad_packet(),
        }
    }

    fn bad_packet(&mut self) -> Step {
        self.phase = Phase::Idle;
        self.bad_packets += 1;
        let session_over = self.bad_packets >= MOST_BAD_PACKETS;
        if session_over {
            *self = Self::new();
        }
        Step::Halt { session_over }
    }

    fn command<C: Card>(&mut self, command: &Command, camera: Camera, battery: Battery, card: &C, to: &mut [u8]) -> Step {
        self.transaction = command.transaction;
        self.refused = false;
        let [first, second, third, ..] = command.parameters;
        let Some(operation) = Operation::read(command.code) else {
            self.refused = true;
            return self.answer(Outcome::NotSupported, None, to);
        };
        let without_session = matches!(operation, Operation::DeviceInformation | Operation::OpenSession);
        if self.open.is_none() && !without_session {
            return self.answer(Outcome::NoSession, None, to);
        }
        if command.parameters[operation.parameters()..].iter().any(|&parameter| parameter != 0) {
            return self.answer(Outcome::ParameterNotSupported, None, to);
        }
        let code = command.code;
        match operation {
            Operation::DeviceInformation => self.data(code, to, device),
            Operation::OpenSession => {
                let refusal = match (first, self.open, camera) {
                    (0, ..) => Outcome::BadParameter,
                    (_, Some(_), _) => Outcome::AlreadyOpen,
                    (_, None, Camera::Occupied) => Outcome::Busy,
                    (_, None, Camera::Free) => {
                        self.phase = Phase::Opening { id: first };
                        return Step::Open;
                    }
                };
                self.answer(refusal, None, to)
            }
            Operation::Delete => self.answer(Outcome::StoreReadOnly, None, to),
            Operation::CloseSession => {
                self.open = None;
                match self.answer(Outcome::Done, None, to) {
                    Step::Send { bytes } => Step::Close { bytes },
                    step => step,
                }
            }
            Operation::Stores => self.data(code, to, |to| match card.space() {
                Some(_) => to.words(&[1, STORE]),
                None => to.word(0),
            }),
            Operation::StoreInformation => match (first == STORE, card.space()) {
                (false, _) => self.answer(Outcome::NoSuchStore, None, to),
                (true, None) => self.answer(Outcome::StoreNotThere, None, to),
                (true, Some(space)) => self.data(code, to, |to| store(space, to)),
            },
            Operation::Count | Operation::Handles => {
                if first != STORE && first != EVERYTHING {
                    return self.answer(Outcome::NoSuchStore, None, to);
                }
                if card.space().is_none() {
                    return self.answer(Outcome::StoreNotThere, None, to);
                }
                let Some(within) = Within::read(third, card) else { return self.answer(Outcome::NoSuchObject, None, to) };
                let wanted = objects(card).filter(|&object| within.holds(object, card) && (second == 0 || second == u32::from(kind(object, card) as u16)));
                if operation == Operation::Count {
                    let count = wanted.count() as u32;
                    return self.answer(Outcome::Done, Some(count), to);
                }
                self.data(code, to, |to| {
                    let place = to.used;
                    to.word(0);
                    let mut count = 0;
                    for object in wanted {
                        to.word(object.handle());
                        count += 1;
                    }
                    to.replace(place, count);
                })
            }
            Operation::Information => match Object::read(first, card) {
                Some(object) => self.data(code, to, |to| information(object, card, to)),
                None => self.answer(Outcome::NoSuchObject, None, to),
            },
            Operation::File | Operation::PartOfFile => {
                let Some(Object::File(index)) = Object::read(first, card) else { return self.answer(Outcome::NoSuchObject, None, to) };
                let Some(file) = card.file(index) else { return self.answer(Outcome::NoSuchObject, None, to) };
                let Some(all) = u32::try_from(file.bytes).ok().filter(|&bytes| bytes <= LONGEST_FILE) else {
                    return self.answer(Outcome::AccessDenied, None, to);
                };
                let (from, bytes) = match operation {
                    Operation::File => (0, all),
                    _ if second > all => return self.answer(Outcome::BadParameter, None, to),
                    _ => (second, third.min(all - second)),
                };
                put_head(to, HEAD as u32 + bytes, 2, code, self.transaction);
                self.phase = Phase::Data { answer: Outcome::Done, value: (operation == Operation::PartOfFile).then_some(bytes) };
                Step::File(Part { file: index, from, bytes })
            }
            Operation::Thumbnail => match Object::read(first, card) {
                Some(Object::File(index)) if card.file(index).is_some_and(|file| file.thumbnail) => {
                    self.phase = Phase::Thumbnail;
                    Step::Thumbnail(index)
                }
                Some(_) => self.answer(Outcome::NoThumbnail, None, to),
                None => self.answer(Outcome::NoSuchObject, None, to),
            },
            Operation::PropertyDescription | Operation::PropertyValue if first != u32::from(BATTERY) => self.answer(Outcome::NoSuchProperty, None, to),
            Operation::PropertyValue => self.data(code, to, |to| to.bytes(&[battery as u8])),
            Operation::PropertyDescription => self.data(code, to, |to| {
                to.half(BATTERY);
                to.half(2);
                to.bytes(&[0, Battery::Full as u8, battery as u8, 1, Battery::Empty as u8, Battery::Full as u8, 1]);
            }),
        }
    }

    /// After `Step::Open`.
    pub fn opened(&mut self, outcome: Outcome, to: &mut [u8]) -> Step {
        let Phase::Opening { id } = self.phase else { return Step::Nothing };
        if outcome == Outcome::Done {
            self.open = Some(id);
        }
        self.answer(outcome, None, to)
    }

    /// After `Step::Thumbnail`. `None`: it could not be read.
    pub fn thumbnail(&mut self, bytes: Option<usize>, to: &mut [u8]) -> Step {
        if self.phase != Phase::Thumbnail {
            return Step::Nothing;
        }
        match bytes {
            Some(bytes) if bytes <= to.len() - HEAD => {
                put_head(to, (HEAD + bytes) as u32, 2, Operation::Thumbnail as u16, self.transaction);
                self.phase = Phase::Data { answer: Outcome::Done, value: None };
                Step::Send { bytes: HEAD + bytes }
            }
            _ => self.answer(Outcome::NoThumbnail, None, to),
        }
    }

    /// The last of the data or the answer has gone.
    pub fn sent(&mut self, to: &mut [u8]) -> Step {
        match self.phase {
            Phase::Data { answer, value } => self.answer(answer, value, to),
            Phase::Answer => {
                self.phase = Phase::Idle;
                Step::Nothing
            }
            _ => Step::Nothing,
        }
    }

    /// The card failed in the middle of a file.
    pub fn failed(&mut self) -> Step {
        self.phase = Phase::Idle;
        Step::Halt { session_over: false }
    }

    fn answer(&mut self, outcome: Outcome, value: Option<u32>, to: &mut [u8]) -> Step {
        self.phase = Phase::Answer;
        let bytes = HEAD + if value.is_some() { 4 } else { 0 };
        put_head(to, bytes as u32, 3, outcome as u16, self.transaction);
        if let Some(value) = value {
            to[HEAD..bytes].copy_from_slice(&value.to_le_bytes());
        }
        Step::Send { bytes }
    }

    fn data(&mut self, code: u16, to: &mut [u8], fill: impl FnOnce(&mut Writer)) -> Step {
        let mut writer = Writer { to, used: HEAD, full: false };
        fill(&mut writer);
        let Writer { used, full, .. } = writer;
        if full {
            return self.answer(Outcome::GeneralError, None, to);
        }
        put_head(to, used as u32, 2, code, self.transaction);
        self.phase = Phase::Data { answer: Outcome::Done, value: None };
        Step::Send { bytes: used }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

fn put_head(to: &mut [u8], bytes: u32, kind: u16, code: u16, transaction: Transaction) {
    to[..4].copy_from_slice(&bytes.to_le_bytes());
    to[4..6].copy_from_slice(&kind.to_le_bytes());
    to[6..8].copy_from_slice(&code.to_le_bytes());
    to[8..HEAD].copy_from_slice(&transaction.0.to_le_bytes());
}

/// The card's only store has been taken out.
pub fn store_removed() -> [u8; 16] {
    let mut event = [0; 16];
    put_head(&mut event, 16, 4, 0x4005, Transaction(0xffff_ffff));
    event[HEAD..].copy_from_slice(&STORE.to_le_bytes());
    event
}

struct Writer<'a> {
    to: &'a mut [u8],
    used: usize,
    full: bool,
}

impl Writer<'_> {
    fn bytes(&mut self, bytes: &[u8]) {
        match self.to.get_mut(self.used..self.used + bytes.len()) {
            Some(place) => {
                place.copy_from_slice(bytes);
                self.used += bytes.len();
            }
            None => self.full = true,
        }
    }

    fn half(&mut self, value: u16) {
        self.bytes(&value.to_le_bytes());
    }

    fn word(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    fn words(&mut self, values: &[u32]) {
        values.iter().for_each(|&value| self.word(value));
    }

    fn replace(&mut self, at: usize, value: u32) {
        if let Some(place) = self.to.get_mut(at..at + 4) {
            place.copy_from_slice(&value.to_le_bytes());
        }
    }

    fn list(&mut self, values: impl ExactSizeIterator<Item = u16>) {
        self.word(values.len() as u32);
        values.for_each(|value| self.half(value));
    }

    fn text(&mut self, letters: impl ExactSizeIterator<Item = u8>) {
        let count = letters.len();
        if count == 0 {
            self.bytes(&[0]);
            return;
        }
        self.bytes(&[count as u8 + 1]);
        letters.for_each(|letter| self.half(letter.into()));
        self.half(0);
    }

    fn time(&mut self, taken: Taken) {
        let digits = |value: u16, count: u32| (0..count).rev().map(move |place| b'0' + (value / 10u16.pow(place) % 10) as u8);
        let mut text = [b'T'; 15];
        let date = digits(taken.year, 4).chain(digits(taken.month.into(), 2)).chain(digits(taken.day.into(), 2));
        text.iter_mut().zip(date).for_each(|(place, digit)| *place = digit);
        let time = digits(taken.hour.into(), 2).chain(digits(taken.minute.into(), 2)).chain(digits(taken.second.into(), 2));
        text[9..].iter_mut().zip(time).for_each(|(place, digit)| *place = digit);
        self.text(text.into_iter());
    }
}

fn device(to: &mut Writer) {
    to.half(100);
    to.word(0);
    to.half(0);
    to.text([].into_iter());
    to.half(0);
    to.list(Operation::ALL.into_iter().map(|operation| operation as u16));
    to.list([0x4005].into_iter());
    to.list([BATTERY].into_iter());
    to.list([].into_iter());
    to.list(Kind::ALL.into_iter().map(|kind| kind as u16));
    to.text("FUJIFILM".bytes());
    to.text("X-M1".bytes());
    to.text("latent-image".bytes());
    to.text([].into_iter());
}

fn store(space: Space, to: &mut Writer) {
    /// Removable, as DCF lays it out, read only.
    const PROPERTIES: [u16; 3] = [4, 3, 1];
    PROPERTIES.into_iter().for_each(|property| to.half(property));
    to.bytes(&space.capacity.to_le_bytes());
    to.bytes(&space.free.to_le_bytes());
    to.word(EVERYTHING);
    to.text("SD card".bytes());
    to.text([].into_iter());
}

fn information<C: Card>(object: Object, card: &C, to: &mut Writer) {
    let kind = kind(object, card);
    let file = match object {
        Object::File(index) => card.file(index),
        _ => None,
    };
    let bytes = file.map_or(0, |file| u32::try_from(file.bytes).unwrap_or(u32::MAX));
    to.word(STORE);
    to.half(kind as u16);
    to.half(1);
    to.word(bytes);
    if file.is_some_and(|file| file.thumbnail) {
        to.half(THUMBNAIL_KIND);
        to.words(&[LONGEST_THUMBNAIL, 160, 120]);
    } else {
        to.half(0);
        to.words(&[0; 3]);
    }
    to.words(&[0; 3]);
    to.word(parent(object, card));
    to.half(u16::from(kind == Kind::Folder));
    to.words(&[0; 2]);
    match (object, file) {
        (Object::Folder(index), _) => to.text(card.folder(index).unwrap_or_default().into_iter()),
        (_, Some(file)) => to.text(file.name.into_iter()),
        _ => to.text("DCIM".bytes()),
    }
    match file {
        Some(file) => {
            to.time(file.taken);
            to.time(file.taken);
        }
        None => {
            to.text([].into_iter());
            to.text([].into_iter());
        }
    }
    to.text([].into_iter());
}

fn kind<C: Card>(object: Object, card: &C) -> Kind {
    match object {
        Object::File(index) => card.file(index).map_or(Kind::Photo, |file| file.kind),
        _ => Kind::Folder,
    }
}

fn parent<C: Card>(object: Object, card: &C) -> u32 {
    match object {
        Object::Root => 0,
        Object::Folder(_) => Object::Root.handle(),
        Object::File(index) => card.file(index).map_or(0, |file| Object::Folder(file.folder).handle()),
    }
}

fn objects<C: Card>(card: &C) -> impl Iterator<Item = Object> {
    let folders = (0..card.folders()).map(|index| Object::Folder(FolderIndex(index)));
    let files = (0..card.files()).map(|index| Object::File(FileIndex(index)));
    core::iter::once(Object::Root).chain(folders).chain(files)
}

#[derive(Clone, Copy)]
enum Within {
    Card,
    TopOnly,
    Folder(u32),
}

impl Within {
    fn read<C: Card>(parameter: u32, card: &C) -> Option<Self> {
        match parameter {
            0 => Some(Self::Card),
            EVERYTHING => Some(Self::TopOnly),
            handle => match Object::read(handle, card)? {
                Object::File(_) => None,
                _ => Some(Self::Folder(handle)),
            },
        }
    }

    fn holds<C: Card>(self, object: Object, card: &C) -> bool {
        match self {
            Self::Card => true,
            Self::TopOnly => object == Object::Root,
            Self::Folder(handle) => parent(object, card) == handle,
        }
    }
}

/// Its length with the head still fits the 32 bits of a container.
pub const LONGEST_FILE: u32 = u32::MAX - HEAD as u32;

/// The first transfer: the head and what fills a packet of 512.
pub const FIRST_BYTES: u32 = 512 - HEAD as u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub from: u32,
    pub bytes: u32,
    /// Twelve bytes stand before it.
    pub head: bool,
    pub empty_packet: bool,
}

/// Cuts a file's data into transfers from buffers of `buffer` bytes, a multiple of 512.
pub const fn pieces(part: Part, buffer: u32, packet: usize) -> Pieces {
    let ends_full = (HEAD as u64 + part.bytes as u64) % packet as u64 == 0;
    Pieces { from: part.from, left: part.bytes, head: true, ends_full, buffer }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pieces {
    from: u32,
    left: u32,
    head: bool,
    ends_full: bool,
    buffer: u32,
}

impl Iterator for Pieces {
    type Item = Piece;

    fn next(&mut self) -> Option<Piece> {
        if !self.head && self.left == 0 {
            return None;
        }
        let bytes = self.left.min(if self.head { FIRST_BYTES } else { self.buffer });
        let piece = Piece { from: self.from, bytes, head: self.head, empty_packet: self.ends_full && bytes == self.left };
        self.from += bytes;
        self.left -= bytes;
        self.head = false;
        Some(piece)
    }
}

/// The notice that the card is out.
pub const STORE_REMOVED: [u8; 16] = [16, 0, 0, 0, 4, 0, 0x05, 0x40, 0, 0, 0, 0, 1, 0, 1, 0];

/// Whether an answer of `bytes` ends with an empty packet.
pub const fn ends_full(bytes: usize, packet: usize) -> bool {
    bytes % packet == 0
}
