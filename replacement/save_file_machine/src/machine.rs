//! The overlay-46 save file machine: one message-registry
//! record that names and opens a file, writes a descriptor's scatter list into it, closes it and
//! calls the save completion, with the cancel and error paths of the stock state table.

pub const RECORD: u32 = 0x014d_dbfc;
pub const SAVED_PATH: u32 = 0x014d_dba8;
pub const PENDING: u32 = 0x014d_dbd8;
pub const OUTPUT_MODE: u32 = 0x014d_dbe4;

const STATE: u32 = 0x0c;
const MESSAGE: u32 = 0x18;
const OWNER: u32 = 0x1c;
const COMPLETION: u32 = 0x20;
const RESULT: u32 = 0x24;
const DESCRIPTOR: u32 = 0x28;

const MESSAGE_STATUS: u32 = 0x4;

const HANDLE: u32 = 0x0;
const KIND: u32 = 0x4;
const ENTRIES: u32 = 0x8;
const WRITE_INDEX: u32 = 0x88;
const NAME: u32 = 0x8c;
const PREFIX_SOURCE: u32 = 0x148;
const APPEND: u32 = 0x14c;

const NAME_BYTES: u32 = 48;
const ENTRY_COUNT: u32 = 16;
pub const MAX_SCATTER_SEGMENTS: usize = ENTRY_COUNT as usize - 1;
const LAST_CUT: u32 = if cfg!(sfm_control_name_cut_44) { 44 } else { 43 };
const LAST_APPEND_SLOT: u32 = if cfg!(sfm_control_append_full_at_14) { 13 } else { 14 };

const CODE_PREFIX_PROPERTY: u32 = 0x14f;
const VERSION_PREFIX_PROPERTY: u32 = 0x153;

/// The value of the record's state word.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum State {
    Idle = 0,
    Open = 1,
    Closing = 2,
    CancelledOpen = 3,
    CancelledClose = 4,
}

/// The registry worker a record registers with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Worker(pub u32);

impl Worker {
    pub const CANCEL: Worker = Worker(2);
}

/// The message codes the machine posts to itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Message {
    Start = 0x2b01,
    Cancel = 0x2b18,
    Opened = 0x2b15,
    Positioned = 0x2b17,
    Written = 0x2c38,
    Closed = 0x2b16,
    Deleted = 0x2c3c,
}

/// The dispatcher's event numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Event {
    Start = 6,
    Cancel = 7,
    Opened = 15,
    Positioned = 16,
    Closed = 18,
    Written = 19,
    Deleted = 21,
}

/// The event table in its stock order.
pub const EVENTS: [(Message, Event); 7] = [
    (Message::Start, Event::Start),
    (Message::Cancel, Event::Cancel),
    (Message::Opened, Event::Opened),
    (Message::Positioned, Event::Positioned),
    (Message::Written, Event::Written),
    (Message::Closed, Event::Closed),
    (Message::Deleted, Event::Deleted),
];

/// The extension strings in their stock order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Extension {
    Raf = 0,
    Jpg = 1,
    Mpo = 2,
    Raw = 3,
    Wav = 4,
}

pub const EXTENSIONS: [[u8; 8]; 5] = [*b".RAF\0\0\0\0", *b".JPG\0\0\0\0", *b".MPO\0\0\0\0", *b".RAW\0\0\0\0", *b".WAV\0\0\0\0"];

/// The descriptor's kind word.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileKind {
    Jpeg,
    Mpo,
    Raf,
    Raw,
    Named,
    Other,
}

impl FileKind {
    fn parse(word: u32) -> FileKind {
        match word {
            0 => FileKind::Jpeg,
            1 => FileKind::Mpo,
            3 => FileKind::Raf,
            6 => FileKind::Raw,
            7 => FileKind::Named,
            _ => FileKind::Other,
        }
    }

    fn extension(self) -> Extension {
        match self {
            FileKind::Jpeg => Extension::Jpg,
            FileKind::Mpo if cfg!(sfm_control_extension_swapped) => Extension::Raf,
            FileKind::Mpo => Extension::Mpo,
            FileKind::Raf if cfg!(sfm_control_extension_swapped) => Extension::Mpo,
            FileKind::Raf => Extension::Raf,
            FileKind::Raw => Extension::Raw,
            FileKind::Named | FileKind::Other => Extension::Wav,
        }
    }
}

/// The file service's open mode index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum OpenMode {
    Create = 1,
    Append = 2,
}

/// A request to the file service; each carries the machine's callback for its result.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    Open { name: u32, mode: OpenMode },
    Seek { handle: u32 },
    Write { handle: u32, size: u32, data: u32 },
    Close { handle: u32 },
    Release { handle: u32 },
    Delete { path: u32 },
}

/// The event code a failure reports through `0x726c74(1, code)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Fault {
    Open = 0x70,
    Transfer = 0x71,
    Close = 0x72,
}

/// A file-service completion status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Status(u32);

impl Status {
    const PREPARE: u32 = 3;

    fn failed(self) -> bool {
        self.0 != 0
    }

    /// The completion result of a failed open, seek or write; `other` is the result of any status
    /// but 3.
    fn result(self, other: i32) -> i32 {
        if self.0 == Status::PREPARE && !cfg!(sfm_control_status3_unmapped) {
            -4
        } else {
            other
        }
    }
}

/// The registry record a handler runs for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Task(pub u32);

pub trait Guest {
    fn r8(&self, address: u32) -> u8;
    fn r32(&self, address: u32) -> u32;
    fn w8(&mut self, address: u32, value: u8);
    fn w32(&mut self, address: u32, value: u32);
    /// `0x6e27ac` with the machine's event and state tables and the record as its own owner.
    fn register(&mut self, record: u32, worker: Worker);
    /// `0x6e2808`.
    fn unregister(&mut self, record: u32);
    /// `0x6e2b80(record, message, word2, word3, 0)`.
    fn post(&mut self, record: u32, message: Message, word2: u32, word3: u32);
    /// The file-service call for `request`; an open returns the handle.
    fn request(&mut self, request: Request) -> u32;
    fn report(&mut self, fault: Fault);
    /// `0x70fbfc(name, 0, prefix)`.
    fn prepare_name(&mut self, name: u32, prefix: Option<[u8; 5]>);
    /// `0x70f790`.
    fn set_prefix_mode(&mut self, mode: u32);
    /// `0x69f8fc`.
    fn property(&mut self, key: u32) -> u8;
    /// `strcpy`.
    fn copy_string(&mut self, destination: u32, source: u32);
    /// `strcat` of an extension string.
    fn append_extension(&mut self, destination: u32, extension: Extension);
    /// `memcpy`.
    fn copy_memory(&mut self, destination: u32, source: u32, length: u32);
    fn complete(&mut self, completion: u32, result: i32);
    fn run(&mut self, pending: u32);
}

fn owner(g: &impl Guest, task: Task) -> u32 {
    g.r32(task.0 + OWNER)
}

fn descriptor(g: &impl Guest, task: Task) -> u32 {
    g.r32(owner(g, task) + DESCRIPTOR)
}

fn status(g: &impl Guest, task: Task) -> Status {
    Status(g.r32(g.r32(task.0 + MESSAGE) + MESSAGE_STATUS))
}

fn set_state(g: &mut impl Guest, task: Task, state: State) {
    g.w32(task.0 + STATE, state as u32)
}

fn entry(descriptor: u32, index: u32) -> u32 {
    descriptor + ENTRIES + 8 * index
}

fn write_entry(g: &mut impl Guest, descriptor: u32, index: u32, handle: u32) {
    let at = entry(descriptor, index);
    let request = Request::Write { handle, size: g.r32(at + 4), data: g.r32(at) };
    g.request(request);
}

fn run_pending(g: &mut impl Guest) {
    let pending = g.r32(PENDING);
    if pending != 0 {
        g.run(pending);
        g.w32(PENDING, 0);
    }
}

// Entries -----------------------------------------------------------------------------------

/// `0x011d5600` (append 0) and `0x011d5688` (append 1).
pub fn begin(g: &mut impl Guest, worker: Worker, descriptor: u32, completion: u32, append: bool) {
    g.register(RECORD, worker);
    g.w32(descriptor + APPEND, append as u32);
    g.w32(RECORD + RESULT, 0);
    g.w32(RECORD + COMPLETION, completion);
    g.w32(RECORD + DESCRIPTOR, descriptor);
    g.post(RECORD, Message::Start, 0, 0);
}

/// `0x011d5714`.
pub fn request_cancel(g: &mut impl Guest, pending: u32) {
    if g.r32(RECORD + STATE) == State::Idle as u32 || cfg!(sfm_control_cancel_always_registers) {
        g.register(RECORD, Worker::CANCEL);
        g.w32(RECORD + RESULT, 0);
    }
    g.w32(PENDING, pending);
    g.post(RECORD, Message::Cancel, 0, 0);
}

/// `0x011d57ac`.
pub fn append_buffer(g: &mut impl Guest, descriptor: u32, data: u32, size: u32) -> i32 {
    for index in 0..ENTRY_COUNT {
        let at = entry(descriptor, index);
        if g.r32(at) != 0 || g.r32(at + 4) != 0 {
            continue;
        }
        if index > LAST_APPEND_SLOT {
            return -1;
        }
        g.w32(at, data);
        g.w32(at + 4, size);
        g.w32(at + 8, 0);
        g.w32(at + 12, 0);
        g.w32(descriptor + WRITE_INDEX, 0);
        return 0;
    }
    -1
}

/// `0x011d5830`.
pub fn output_mode(g: &impl Guest) -> u32 {
    g.r32(OUTPUT_MODE)
}

/// `0x011d5850`.
pub fn set_output_mode(g: &mut impl Guest, mode: u32) -> u32 {
    let prefix = match mode {
        0 | 1 => 0,
        2 => 1,
        3 if cfg!(sfm_control_output_mode_3_as_1) => 1,
        3 => 2,
        _ => return 0,
    };
    g.set_prefix_mode(prefix);
    g.w32(OUTPUT_MODE, mode);
    1
}

/// `0x011d58ac` (code) and `0x011d58e4` (version).
fn prefix(g: &mut impl Guest, first: u32) -> [u8; 5] {
    let mut text = [0; 5];
    for (index, byte) in text.iter_mut().take(4).enumerate() {
        *byte = g.property(first + index as u32);
    }
    text
}

/// `0x011d591c`.
pub fn copy_name(g: &mut impl Guest, buffer: u32, descriptor: u32) {
    g.copy_memory(buffer, descriptor + NAME, NAME_BYTES);
}

/// `0x011d5934`.
pub fn set_name(g: &mut impl Guest, text: u32, descriptor: u32) {
    let Some(cut) = (0..NAME_BYTES).find(|&index| g.r8(text + index) == b'.') else {
        return;
    };
    g.w8(text + cut, 0);
    if cut > LAST_CUT {
        return;
    }
    let extension = match g.r32(descriptor + KIND) {
        3 => Extension::Raf,
        0 => Extension::Jpg,
        _ => Extension::Mpo,
    };
    g.append_extension(text, extension);
    g.copy_memory(descriptor + NAME, text, NAME_BYTES);
    g.w32(descriptor + KIND, 7);
}

/// `0x011d59f4`.
fn build_name(g: &mut impl Guest, task: Task) {
    let file = descriptor(g, task);
    let source = if cfg!(sfm_control_prefix_version_for_source) { VERSION_PREFIX_PROPERTY } else { CODE_PREFIX_PROPERTY };
    let prefix = if g.r32(file + PREFIX_SOURCE) == 1 {
        Some(prefix(g, source))
    } else if output_mode(g) == 1 {
        Some(prefix(g, VERSION_PREFIX_PROPERTY))
    } else {
        None
    };
    g.prepare_name(file + NAME, prefix);
}

// Callbacks handed to the file service ------------------------------------------------------

/// `0x011d50d0`.
pub fn on_deleted(g: &mut impl Guest, status: u32) {
    g.post(RECORD, Message::Deleted, status, 0);
}

/// `0x011d5100`.
pub fn on_closed(g: &mut impl Guest, status: u32) {
    g.post(RECORD, Message::Closed, status, 0);
}

/// `0x011d5130`.
pub fn on_written(g: &mut impl Guest, status: u32, value: u32) {
    g.post(RECORD, Message::Written, status, value);
}

/// `0x011d5164`.
pub fn on_positioned(g: &mut impl Guest, status: u32, value: u32) {
    g.post(RECORD, Message::Positioned, status, value);
}

/// `0x011d5198`.
pub fn on_opened(g: &mut impl Guest, status: u32, value: u32) {
    g.post(RECORD, Message::Opened, status, value);
}

// Handlers --------------------------------------------------------------------------------------

/// An ordinary file-worker reply. The value is the worker's actual value, not a synthetic success
/// value; the save machine chooses its next action from the status (not the byte count).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileReply<T> {
    pub status: u32,
    pub value: T,
}

/// The portable file-service port. A service refusal is distinct from a translated callback status.
/// Release and delete are explicit operations: release is not an alias for a normal close.
pub trait SaveWorker {
    type Handle: Copy;
    type Error;

    fn open(&mut self, path: &str, mode: OpenMode) -> Result<FileReply<Option<Self::Handle>>, Self::Error>;
    fn seek_end(&mut self, handle: Self::Handle) -> Result<FileReply<u32>, Self::Error>;
    fn write(&mut self, handle: Self::Handle, data: &[u8]) -> Result<FileReply<u32>, Self::Error>;
    /// A delivered close/release status retires the handle, even when that status is nonzero.
    /// A refusal has no delivered status and may leave ownership indeterminate.
    fn close(&mut self, handle: Self::Handle) -> Result<FileReply<u32>, Self::Error>;
    fn release(&mut self, handle: Option<Self::Handle>) -> Result<FileReply<u32>, Self::Error>;
    fn delete(&mut self, path: &str) -> Result<FileReply<u32>, Self::Error>;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Operation {
    Open { mode: OpenMode, extension: Option<Extension> },
    Seek,
    Write(u32),
    Close,
    Release,
    DeleteSaved,
    DeleteCurrent,
}

/// Only the storage and effect boundary differs between the registry handler and the portable
/// session. All decisions, result mapping and ordering of the effects live in `transition`.
trait DecisionPort {
    type Error;
    type Callback: Copy;

    fn status(&self) -> Status;
    fn kind(&self) -> Option<FileKind>;
    fn is_append(&self) -> bool;
    fn index(&self) -> u32;
    fn set_index(&mut self, index: u32);
    fn end(&self, index: u32) -> bool;
    fn submit(&mut self, operation: Operation) -> Result<(), Self::Error>;
    fn set_state(&mut self, state: State);
    fn unregister(&mut self);
    fn callback(&self) -> Option<Self::Callback>;
    fn result(&self) -> i32;
    fn set_result(&mut self, result: i32);
    fn report(&mut self, fault: Fault);
    fn complete(&mut self, callback: Self::Callback, result: i32);
    fn has_saved_path(&self) -> bool;
    fn save_path(&mut self);
    fn clear_saved_path(&mut self);
    fn run_pending(&mut self);
}

fn fail(p: &mut impl DecisionPort, result: i32, fault: Fault) {
    let callback = p.callback();
    p.set_state(State::Idle);
    p.unregister();
    p.set_result(result);
    p.report(fault);
    if let Some(callback) = callback {
        p.complete(callback, p.result());
    }
}

#[inline]
fn transition<P: DecisionPort>(p: &mut P, state: State, event: Event) -> Result<bool, P::Error> {
    match (state, event) {
        (State::Idle, Event::Start) => {
            p.set_index(0);
            let kind = p.kind();
            let (mode, extension) = if kind == Some(FileKind::Named) {
                (OpenMode::Create, None)
            } else if p.is_append() {
                let mode = if cfg!(sfm_control_append_mode_create) { OpenMode::Create } else { OpenMode::Append };
                (mode, None)
            } else {
                (OpenMode::Create, kind.map(FileKind::extension))
            };
            p.submit(Operation::Open { mode, extension })?;
            p.set_state(State::Open);
        }
        (State::Idle, Event::Cancel) => {
            if p.has_saved_path() {
                p.submit(Operation::DeleteSaved)?;
            } else {
                p.run_pending();
            }
        }
        (State::Idle, Event::Deleted) => {
            p.clear_saved_path();
            p.unregister();
            p.run_pending();
        }
        (State::Open, Event::Opened) => {
            let status = p.status();
            if status.failed() {
                fail(p, status.result(-1), Fault::Open);
            } else if p.is_append() {
                p.submit(Operation::Seek)?;
            } else {
                p.submit(Operation::Write(p.index()))?;
            }
        }
        (State::Open, Event::Positioned) => {
            let status = p.status();
            if status.failed() {
                fail(p, status.result(-2), Fault::Transfer);
            } else {
                p.submit(Operation::Write(p.index()))?;
            }
        }
        (State::Open, Event::Written) => {
            let status = p.status();
            if status.failed() {
                if cfg!(sfm_control_write_error_completes) {
                    fail(p, status.result(-2), Fault::Transfer);
                } else {
                    p.set_result(status.result(-2));
                    p.report(Fault::Transfer);
                    p.submit(Operation::Release)?;
                    p.set_state(State::Closing);
                }
            } else {
                let index = p.index() + 1;
                if !cfg!(sfm_control_index_unadvanced) {
                    p.set_index(index);
                }
                if p.end(index) {
                    p.submit(Operation::Close)?;
                    p.set_state(State::Closing);
                } else {
                    p.submit(Operation::Write(index))?;
                }
            }
        }
        (State::Open, Event::Cancel) => {
            p.submit(Operation::Release)?;
            p.set_state(State::CancelledOpen);
        }
        (State::Closing, Event::Closed) => {
            if p.status().failed() {
                fail(p, -3, Fault::Close);
            } else {
                if !cfg!(sfm_control_path_unsaved) {
                    p.save_path();
                }
                p.set_state(State::Idle);
                let callback = p.callback();
                p.unregister();
                if let Some(callback) = callback {
                    p.complete(callback, p.result());
                }
            }
        }
        (State::Closing, Event::Cancel) => p.set_state(State::CancelledClose),
        (State::CancelledOpen, Event::Opened | Event::Written) => {
            if let Some(callback) = p.callback() {
                p.complete(callback, 0);
            }
        }
        (State::CancelledOpen, Event::Closed) => {
            p.set_state(State::Idle);
            p.unregister();
            p.run_pending();
        }
        (State::CancelledClose, Event::Closed) => p.submit(Operation::DeleteCurrent)?,
        (State::CancelledClose, Event::Deleted) => {
            p.clear_saved_path();
            p.set_state(State::Idle);
            let callback = p.callback();
            p.unregister();
            if let Some(callback) = callback {
                p.complete(callback, 0);
            }
            p.run_pending();
        }
        _ => return Ok(false),
    }
    Ok(true)
}

struct GuestPort<'a, G> {
    g: &'a mut G,
    task: Task,
    owner: u32,
    file: u32,
    status: Status,
    written_handle: Option<u32>,
}

impl<G: Guest> DecisionPort for GuestPort<'_, G> {
    type Error = core::convert::Infallible;
    type Callback = u32;

    fn status(&self) -> Status { self.status }
    fn kind(&self) -> Option<FileKind> { Some(FileKind::parse(self.g.r32(self.file + KIND))) }
    fn is_append(&self) -> bool { self.g.r32(self.file + APPEND) == 1 }
    fn index(&self) -> u32 { self.g.r32(self.file + WRITE_INDEX) }
    fn set_index(&mut self, index: u32) {
        self.g.w32(self.file + WRITE_INDEX, index);
    }
    fn end(&self, index: u32) -> bool {
        let at = entry(self.file, index);
        self.g.r32(at + if cfg!(sfm_control_terminator_by_size) { 4 } else { 0 }) == 0
    }
    fn submit(&mut self, operation: Operation) -> Result<(), Self::Error> {
        let file = self.file;
        let handle = || self.written_handle.unwrap_or_else(|| self.g.r32(file + HANDLE));
        let request = match operation {
            Operation::Open { mode, extension } => {
                let name = file + NAME;
                if let Some(extension) = extension {
                    build_name(self.g, self.task);
                    self.g.append_extension(name, extension);
                }
                let handle = self.g.request(Request::Open { name, mode });
                self.g.w32(file + HANDLE, handle);
                return Ok(());
            }
            Operation::Seek => Request::Seek { handle: handle() },
            Operation::Write(index) => {
                let handle = handle();
                write_entry(self.g, file, index, handle);
                return Ok(());
            }
            Operation::Close => Request::Close { handle: handle() },
            Operation::Release => Request::Release { handle: handle() },
            Operation::DeleteCurrent => Request::Delete { path: file + NAME },
            Operation::DeleteSaved => Request::Delete { path: SAVED_PATH },
        };
        self.g.request(request);
        Ok(())
    }
    fn set_state(&mut self, state: State) { set_state(self.g, self.task, state); }
    fn unregister(&mut self) { self.g.unregister(self.task.0); }
    fn callback(&self) -> Option<u32> {
        let callback = self.g.r32(self.owner + COMPLETION);
        (callback != 0).then_some(callback)
    }
    fn result(&self) -> i32 { self.g.r32(self.owner + RESULT) as i32 }
    fn set_result(&mut self, result: i32) {
        self.g.w32(self.owner + RESULT, result as u32);
    }
    fn report(&mut self, fault: Fault) { self.g.report(fault); }
    fn complete(&mut self, callback: u32, result: i32) { self.g.complete(callback, result); }
    fn has_saved_path(&self) -> bool { self.g.r8(SAVED_PATH) != 0 }
    fn save_path(&mut self) {
        self.g.copy_string(SAVED_PATH, self.file + NAME);
    }
    fn clear_saved_path(&mut self) { self.g.w8(SAVED_PATH, 0); }
    fn run_pending(&mut self) { run_pending(self.g); }
}

// The retained registry dispatcher supplies the state and event by its choice of handler.
// Snapshot the same guest words each original handler acquired before emitting effects. In
// particular, reporting a transfer fault must not cause the handle to be reloaded for release.
#[inline]
fn guest_transition(g: &mut impl Guest, task: Task, state: State, event: Event) {
    let has_file = matches!((state, event),
        (State::Idle, Event::Start) |
        (State::Open, Event::Opened | Event::Positioned | Event::Written | Event::Cancel) |
        (State::Closing | State::CancelledClose, Event::Closed));
    let owner = if has_file || matches!((state, event),
        (State::CancelledOpen, Event::Opened | Event::Written) | (State::CancelledClose, Event::Deleted)) {
        owner(g, task)
    } else { 0 };
    let file = if has_file { g.r32(owner + DESCRIPTOR) } else { 0 };
    let status = if matches!((state, event),
        (State::Open, Event::Opened | Event::Positioned | Event::Written) | (State::Closing, Event::Closed)) {
        status(g, task)
    } else { Status(0) };
    let written_handle = if (state, event) == (State::Open, Event::Written) {
        Some(g.r32(file + HANDLE))
    } else { None };
    let _ = transition(&mut GuestPort { g, task, owner, file, status, written_handle }, state, event).unwrap();
}

macro_rules! handlers {
    ($($handler:ident: $state:ident, $event:ident;)*) => {$(
        pub fn $handler(g: &mut impl Guest, task: Task) {
            guest_transition(g, task, State::$state, Event::$event);
        }
    )*};
}

handlers! {
    open: Idle, Start;
    cancel_idle: Idle, Cancel;
    deleted_idle: Idle, Deleted;
    opened: Open, Opened;
    positioned: Open, Positioned;
    written: Open, Written;
    cancel_open: Open, Cancel;
    closed: Closing, Closed;
    cancel_closing: Closing, Cancel;
    notify_owner: CancelledOpen, Opened;
    closed_after_cancel: CancelledOpen, Closed;
    delete_written: CancelledClose, Closed;
    deleted_after_cancel: CancelledClose, Deleted;
}

/// One worker reply awaiting delivery to the save machine. Values are preserved even where the
/// stock handler intentionally does not inspect them (e.g. the count on a failed write).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkerCompletion<H> {
    Opened(FileReply<Option<H>>),
    Positioned(FileReply<u32>),
    Written(FileReply<u32>),
    Closed(FileReply<u32>),
    Deleted(FileReply<u32>),
}

impl<H> WorkerCompletion<H> {
    fn event(&self) -> Event {
        match self {
            Self::Opened(_) => Event::Opened,
            Self::Positioned(_) => Event::Positioned,
            Self::Written(_) => Event::Written,
            Self::Closed(_) => Event::Closed,
            Self::Deleted(_) => Event::Deleted,
        }
    }

    fn status(&self) -> Status {
        Status(match self {
            Self::Opened(reply) => reply.status,
            Self::Positioned(reply) | Self::Written(reply) | Self::Closed(reply) | Self::Deleted(reply) => reply.status,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SaveSessionError<E> {
    InvalidScatter,
    AlreadyStarted,
    MissingHandle,
    UnsupportedDescriptor,
    InvalidPath,
    Worker(E),
    Blocked,
}

struct ResolvedName {
    bytes: [u8; NAME_BYTES as usize],
    len: usize,
}
impl ResolvedName {
    fn new(base: &str, extension: Extension) -> Option<Self> {
        let len = base.len().checked_add(4)?;
        let mut bytes = [0; NAME_BYTES as usize];
        if len > bytes.len() { return None; }
        bytes[..base.len()].copy_from_slice(base.as_bytes());
        bytes[base.len()..len].copy_from_slice(&EXTENSIONS[extension as usize][..4]);
        Some(Self { bytes, len })
    }
    fn as_str(&self) -> &str { core::str::from_utf8(&self.bytes[..self.len]).unwrap() }
}

enum SessionPath<'a> {
    Named(&'a str),
    Numbered { base: &'a str, kind: Option<FileKind>, name: Option<ResolvedName> },
}
impl SessionPath<'_> {
    fn resolved(&self) -> Option<&str> {
        match self {
            Self::Named(path) => Some(path),
            Self::Numbered { name, .. } => name.as_ref().map(ResolvedName::as_str),
        }
    }
    fn kind(&self) -> Option<FileKind> {
        match self { Self::Named(_) => None, Self::Numbered { kind, .. } => *kind }
    }
    fn resolve(&mut self, extension: Option<Extension>) -> Option<&str> {
        if let Self::Numbered { base, name, .. } = self {
            *name = Some(ResolvedName::new(base, extension?)?);
        }
        self.resolved()
    }
}

/// One save of a supplied name or a numbered base whose extension is decided at Create.
/// Data is borrowed; worker replies are delivered one at a time by `advance`.
pub struct SaveSession<'a, H: Copy> {
    path: SessionPath<'a>,
    buffers: &'a [&'a [u8]],
    append: bool,
    state: State,
    index: u32,
    handle: Option<H>,
    replies: [Option<WorkerCompletion<H>>; 2],
    last_completion: Option<WorkerCompletion<H>>,
    result: i32,
    completion: Option<i32>,
    fault: Option<Fault>,
    saved: bool,
    started: bool,
    registered: bool,
    blocked: bool,
    cancel_pending: bool,
    cancel_finished: bool,
}

impl<'a, H: Copy> SaveSession<'a, H> {
    pub fn new(path: &'a str, buffers: &'a [&'a [u8]], append: bool) -> Self {
        Self {
            path: SessionPath::Named(path), buffers, append, state: State::Idle, index: 0, handle: None,
            replies: [None; 2], last_completion: None, result: 0, completion: None,
            fault: None, saved: false, started: false, registered: false, blocked: false,
            cancel_pending: false, cancel_finished: false,
        }
    }

    pub fn new_numbered(base: &'a str, buffers: &'a [&'a [u8]]) -> Self {
        let mut session = Self::new(base, buffers, false);
        session.path = SessionPath::Numbered { base, kind: None, name: None };
        session
    }

    /// The mode written by the save facade, not a filename supplied by the caller.
    pub fn set_descriptor_mode(&mut self, word: u32) {
        if let SessionPath::Numbered { kind, .. } = &mut self.path {
            *kind = Some(FileKind::parse(word));
        }
    }

    pub fn state(&self) -> State { self.state }
    /// The last owner callback value, not necessarily a durable save (cancel can notify with 0).
    pub fn result(&self) -> Option<i32> { self.completion }
    pub fn fault(&self) -> Option<Fault> { self.fault }
    pub fn saved_path(&self) -> Option<&str> { if self.saved { self.path.resolved() } else { None } }
    pub fn resolved_path(&self) -> Option<&str> { self.path.resolved() }
    /// Last unretired handle; after a service refusal its actual validity is unknown.
    pub fn handle(&self) -> Option<H> { self.handle }
    pub fn last_completion(&self) -> Option<WorkerCompletion<H>> { self.last_completion }
    pub fn cancel_finished(&self) -> bool { self.cancel_finished }
    pub fn registered(&self) -> bool { self.registered }

    pub fn start<W: SaveWorker<Handle = H>>(&mut self, worker: &mut W) -> Result<(), SaveSessionError<W::Error>> {
        if self.started {
            return Err(SaveSessionError::AlreadyStarted);
        }
        if self.buffers.is_empty() || self.buffers.len() > MAX_SCATTER_SEGMENTS {
            return Err(SaveSessionError::InvalidScatter);
        }
        if matches!(self.path, SessionPath::Numbered { .. })
            && !matches!(self.path.kind(), Some(FileKind::Jpeg | FileKind::Raf | FileKind::Mpo)) {
            return Err(SaveSessionError::UnsupportedDescriptor);
        }
        self.started = true;
        self.registered = true;
        self.dispatch(worker, Event::Start).map(|_| ())
    }

    /// Consume the next actual worker reply. `false` means no reply is queued.
    pub fn advance<W: SaveWorker<Handle = H>>(&mut self, worker: &mut W) -> Result<bool, SaveSessionError<W::Error>> {
        if self.blocked {
            return Err(SaveSessionError::Blocked);
        }
        let Some(reply) = self.replies[0].take() else { return Ok(false) };
        self.replies[0] = self.replies[1].take();
        self.last_completion = Some(reply);
        self.dispatch(worker, reply.event())?;
        Ok(true)
    }

    /// Post a pending cancellation and dispatch it before the next queued worker callback.
    /// `cancel_finished` records the source's pending-call notification, separately from the owner
    /// completion. A repeated cancel while one is pending does not submit a second operation.
    pub fn cancel<W: SaveWorker<Handle = H>>(&mut self, worker: &mut W) -> Result<bool, SaveSessionError<W::Error>> {
        if self.blocked {
            return Err(SaveSessionError::Blocked);
        }
        if self.cancel_pending {
            return Ok(false);
        }
        if self.state == State::Idle {
            self.registered = true;
            self.result = 0;
        }
        self.cancel_pending = true;
        self.cancel_finished = false;
        self.dispatch(worker, Event::Cancel)
    }

    fn dispatch<W: SaveWorker<Handle = H>>(&mut self, worker: &mut W, event: Event) -> Result<bool, SaveSessionError<W::Error>> {
        let state = self.state;
        let result = transition(&mut SessionPort { session: self, worker }, state, event);
        if result.is_err() {
            // There is no grounded callback for a refused operation. Retain the handle/state and
            // prevent further dispatch rather than retrying effects or fabricating a completion.
            self.blocked = true;
        }
        result
    }

    fn enqueue(&mut self, completion: WorkerCompletion<H>) {
        if self.replies[0].is_none() {
            self.replies[0] = Some(completion);
        } else {
            // Only cancel during an outstanding open/seek/write submits another request before
            // consuming the first reply. Subsequent cancel events cannot enqueue another.
            self.replies[1] = Some(completion);
        }
    }
}

struct SessionPort<'a, 's, W: SaveWorker> {
    session: &'s mut SaveSession<'a, W::Handle>,
    worker: &'s mut W,
}

impl<W: SaveWorker> DecisionPort for SessionPort<'_, '_, W> {
    type Error = SaveSessionError<W::Error>;
    type Callback = ();

    fn status(&self) -> Status { self.session.last_completion.unwrap().status() }
    fn kind(&self) -> Option<FileKind> { self.session.path.kind() }
    fn is_append(&self) -> bool { self.session.append }
    fn index(&self) -> u32 { self.session.index }
    fn set_index(&mut self, index: u32) { self.session.index = index; }
    fn end(&self, index: u32) -> bool {
        match self.session.buffers.get(index as usize) {
            None => true,
            Some(buffer) => cfg!(sfm_control_terminator_by_size) && buffer.is_empty(),
        }
    }
    fn submit(&mut self, operation: Operation) -> Result<(), Self::Error> {
        let s = &mut self.session;
        let handle = || s.handle.ok_or(SaveSessionError::MissingHandle);
        let reply = match operation {
            Operation::Open { mode, extension } => {
                let path = s.path.resolve(extension).ok_or(SaveSessionError::InvalidPath)?;
                let reply = self.worker.open(path, mode).map_err(SaveSessionError::Worker)?;
                s.handle = reply.value;
                if reply.status == 0 && s.handle.is_none() {
                    return Err(SaveSessionError::MissingHandle);
                }
                WorkerCompletion::Opened(reply)
            }
            Operation::Seek => WorkerCompletion::Positioned(self.worker.seek_end(handle()?).map_err(SaveSessionError::Worker)?),
            Operation::Write(index) => WorkerCompletion::Written(self.worker.write(handle()?, s.buffers[index as usize]).map_err(SaveSessionError::Worker)?),
            Operation::Close => {
                let reply = self.worker.close(handle()?).map_err(SaveSessionError::Worker)?;
                s.handle = None;
                WorkerCompletion::Closed(reply)
            }
            Operation::Release => {
                let reply = self.worker.release(s.handle).map_err(SaveSessionError::Worker)?;
                s.handle = None;
                WorkerCompletion::Closed(reply)
            }
            Operation::DeleteSaved | Operation::DeleteCurrent => WorkerCompletion::Deleted(self.worker.delete(s.path.resolved().ok_or(SaveSessionError::InvalidPath)?).map_err(SaveSessionError::Worker)?),
        };
        s.enqueue(reply);
        Ok(())
    }
    fn set_state(&mut self, state: State) { self.session.state = state; }
    fn unregister(&mut self) { self.session.registered = false; }
    fn callback(&self) -> Option<()> { Some(()) }
    fn result(&self) -> i32 { self.session.result }
    fn set_result(&mut self, result: i32) { self.session.result = result; }
    fn report(&mut self, fault: Fault) { self.session.fault = Some(fault); }
    fn complete(&mut self, _: (), result: i32) { self.session.completion = Some(result); }
    fn has_saved_path(&self) -> bool { self.session.saved }
    fn save_path(&mut self) { self.session.saved = true; }
    fn clear_saved_path(&mut self) { self.session.saved = false; }
    fn run_pending(&mut self) {
        self.session.cancel_finished = self.session.cancel_pending;
        self.session.cancel_pending = false;
    }
}
