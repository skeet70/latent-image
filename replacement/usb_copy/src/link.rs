//! What the copy task asks of the camera: the player's memory, the file service, the card writer's lists, and the driver.

use crate::order::{Answer, EraseOrder, Identity, Listed, Listing, ASK_LIST, LISTED_BYTES, LISTING_BYTES};
use crate::services::Camera as Controller;
use crate::with_unit;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use xm1_usb::copy::{Buffer, CardError, FileHandle, Message, Port, PIECE_BYTES};
use xm1_usb::device::{Transfer, TransferState};
use xm1_usb::list::{Entry, List};
use xm1_usb::port::BusAddress;
use xm1_usb::ptp::{Battery, Camera, File, Space, Taken};

type FileCallback = extern "C" fn(i32, u32);
type StatusCallback = extern "C" fn(i32);

/// Stock's record of a picture. It starts with the path.
const PATH_BYTES: usize = 188;
type Path = [u8; PATH_BYTES];

unsafe extern "C" {
    fn usb_send(queue: u32, message: *const Header) -> i32;
    fn usb_file_open(done: FileCallback, path: *const Path, mode: u32);
    fn usb_file_position(done: FileCallback, file: FileHandle, offset: u64, origin: u32);
    fn usb_file_read(done: FileCallback, file: FileHandle, bytes: u32, to: u32);
    fn usb_file_close(done: FileCallback, file: FileHandle, read: u32, name: u32);
    /// It reaches the worker that `usb_order` belongs to.
    fn usb_file_delete(done: StatusCallback, path: *const Path);
    static mut usb_order: EraseOrder;
}

/// The player lends it, past the cache. Two buffers, in which the lists of a folder also come, and the list of the session.
const LENT: u32 = 0x45fc_9c00;
const LENT_END: u32 = 0x4678_0c00;
const FILES: u32 = LENT + 2 * PIECE_BYTES;
const FILE_COUNT: usize = 20_000;
const FOLDERS: u32 = FILES + (FILE_COUNT * size_of::<File>()) as u32;
/// DCF's numbers run from 100 to 999.
const FOLDER_COUNT: usize = 900;
const _: () = assert!(FOLDERS + (FOLDER_COUNT * 8) as u32 <= LENT_END && FILES % align_of::<File>() as u32 == 0);

/// Answers go out before the player lends anything. Holds the number of every file.
const FRONT_BYTES: usize = 4 * FILE_COUNT + 128;
#[repr(align(64))]
struct Front([u8; FRONT_BYTES]);
#[unsafe(link_section = ".copy.front")]
static mut FRONT: Front = Front([0; FRONT_BYTES]);

/// Once.
pub fn front() -> &'static mut [u8] {
    unsafe { &mut (*addr_of_mut!(FRONT)).0 }
}

/// Once. The list touches the memory during a session alone.
pub fn list() -> List<'static> {
    unsafe { List::new(core::slice::from_raw_parts_mut(FOLDERS as *mut _, FOLDER_COUNT), core::slice::from_raw_parts_mut(FILES as *mut _, FILE_COUNT)) }
}

const USB: u8 = 36;
const PLAYBACK: u8 = 4;
/// To the player, `//replacement/playback_task`.
const BORROW: u16 = 0x14ea;
const RETURNED: u16 = 0x14eb;

/// Codes that no stock task sends to queue 36.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Code {
    Look = 0x34f0,
    /// From the player, with the next one.
    Lent = 0x34f1,
    Recalled = 0x34f2,
    Listed = 0x34f3,
    Opened = 0x34f4,
    Positioned = 0x34f5,
    Read = 0x34f6,
    Closed = 0x34f7,
}

const CODES: [Code; 8] = [Code::Look, Code::Lent, Code::Recalled, Code::Listed, Code::Opened, Code::Positioned, Code::Read, Code::Closed];

#[repr(C)]
struct Header {
    code: u16,
    sender: u8,
    receiver: u8,
    bytes: u32,
    payload: u32,
}

/// The message that task 36 has received.
#[repr(C)]
struct Record {
    code: u16,
    sender: u8,
    receiver: u8,
    bytes: u32,
    payload: u32,
    words: [u32; 2],
}
const RECEIVED: *const Record = 0x0146_9cd0 as *const Record;

pub struct Received {
    pub code: Code,
    words: [u32; 2],
}

impl Received {
    pub fn ours() -> Option<Self> {
        let code = unsafe { read_volatile(addr_of!((*RECEIVED).code)) };
        let code = CODES.into_iter().find(|&own| own as u16 == code)?;
        Some(Self { code, words: unsafe { read_volatile(addr_of!((*RECEIVED).words)) } })
    }
}

fn send(queue: u8, code: u16, payload: [u32; 2]) -> bool {
    unsafe { usb_send(queue.into(), &Header { code, sender: USB, receiver: queue, bytes: 8, payload: payload.as_ptr() as u32 }) == 0 }
}

pub fn post(code: Code, payload: [u32; 2]) -> bool {
    send(USB, code as u16, payload)
}

extern "C" fn listed(status: i32) {
    post(Code::Listed, [status as u32, 0]);
}

extern "C" fn opened(status: i32, file: u32) {
    post(Code::Opened, [status as u32, file]);
}

extern "C" fn positioned(status: i32, _: u32) {
    post(Code::Positioned, [status as u32, 0]);
}

extern "C" fn read(status: i32, _: u32) {
    post(Code::Read, [status as u32, 0]);
}

extern "C" fn closed(status: i32, _: u32) {
    post(Code::Closed, [status as u32, 0]);
}

/// `C:\DCIM\`, then the parts one after the other.
fn path(parts: [&[u8]; 2]) -> Path {
    let mut path = [0; PATH_BYTES];
    for (to, &byte) in path.iter_mut().zip(br"C:\DCIM\".iter().chain(parts[0]).chain(br"\").chain(parts[1])) {
        *to = byte;
    }
    path
}

fn taken(written: u32) -> Taken {
    let part = |from: u32, bits: u32| (written >> from & ((1 << bits) - 1)) as u8;
    Taken { year: 1980 + u16::from(part(25, 7)), month: part(21, 4), day: part(16, 5), hour: part(11, 5), minute: part(5, 6), second: part(0, 5) * 2 }
}

const fn place(buffer: Buffer) -> u32 {
    match buffer {
        Buffer::First => LENT,
        Buffer::Second => LENT + PIECE_BYTES,
    }
}

/// A list in the lent memory, and how far it was read.
struct Entries {
    next: u32,
    left: u32,
}

enum Waiting {
    Nothing,
    /// The list of `DCIM` that comes with a claim.
    Claim,
    Folder,
}

enum Ready {
    Claimed(bool),
    Found(Result<Option<Entry>, CardError>),
}

pub struct Link {
    waiting: Waiting,
    ready: Option<Ready>,
    space: Option<Space>,
    entries: Entries,
}

impl Link {
    pub const fn new() -> Self {
        Self { waiting: Waiting::Nothing, ready: None, space: None, entries: Entries { next: 0, left: 0 } }
    }

    pub fn take(&mut self, received: &Received) -> Option<Message<'static>> {
        let [status, word] = received.words;
        let done = if status == 0 { Ok(()) } else { Err(CardError) };
        Some(match received.code {
            Code::Look => return None,
            Code::Lent if status == 0 => Message::Claimed(false),
            Code::Lent => {
                self.waiting = Waiting::Claim;
                order([0; 11]);
                return None;
            }
            Code::Recalled => Message::CardOut,
            Code::Listed => {
                let listing = done.and_then(|()| self.entries());
                match core::mem::replace(&mut self.waiting, Waiting::Nothing) {
                    Waiting::Nothing => return None,
                    Waiting::Claim => {
                        self.space = listing.ok().map(|listing| {
                            let bytes = |clusters| u64::from(clusters) * u64::from(listing.cluster_bytes);
                            Space { capacity: bytes(listing.clusters), free: bytes(listing.free) }
                        });
                        Message::Claimed(true)
                    }
                    Waiting::Folder => Message::Found(listing.map(|_| self.next())),
                }
            }
            Code::Opened => Message::Opened(done.map(|()| FileHandle(word))),
            Code::Positioned => Message::Positioned(done),
            Code::Read => Message::Read(done),
            Code::Closed => Message::Closed,
        })
    }

    /// What was asked for and is there already.
    pub fn answer(&mut self) -> Option<Message<'static>> {
        self.ready.take().map(|ready| match ready {
            Ready::Claimed(ours) => Message::Claimed(ours),
            Ready::Found(found) => Message::Found(found),
        })
    }

    fn entries(&mut self) -> Result<Listing, CardError> {
        let (answer, at) = unsafe { (read_volatile(addr_of!(usb_order.answer)), read_volatile(addr_of!(usb_order.identity.first))) };
        if answer != Answer::Identified as u32 {
            return Err(CardError);
        }
        let listing = Listing::from_bytes(unsafe { &*(at as *const [u8; LISTING_BYTES]) });
        self.entries = Entries { next: at + LISTING_BYTES as u32, left: listing.count };
        Ok(listing)
    }

    fn next(&mut self) -> Option<Entry> {
        self.entries.left = self.entries.left.checked_sub(1)?;
        let Listed { name, bytes, written, folder } = Listed::from_bytes(unsafe { &*(self.entries.next as *const [u8; LISTED_BYTES]) });
        self.entries.next += LISTED_BYTES as u32;
        Some(Entry { name, folder, bytes, written: taken(written) })
    }
}

fn order(folder: [u8; 11]) {
    unsafe {
        let order = addr_of_mut!(usb_order);
        write_volatile(addr_of_mut!((*order).identity), Identity { folder, ..Identity::NONE });
        write_volatile(addr_of_mut!((*order).answer), 0);
        write_volatile(addr_of_mut!((*order).memory), LENT);
        write_volatile(addr_of_mut!((*order).memory_bytes), 2 * PIECE_BYTES);
        write_volatile(addr_of_mut!((*order).ask), ASK_LIST);
        usb_file_delete(listed, &path([b"100_FUJI", b"DSCF0001.JPG"]));
    }
}

/// After a refusal the driver reports the reset that caused it.
fn start(transfer: Transfer) {
    let _ = with_unit(|unit| unit.device.send(&mut Controller, transfer));
}

impl Port for Link {
    /// The player's answer to the claim decides.
    fn camera(&self) -> Camera {
        Camera::Free
    }

    fn battery(&self) -> Battery {
        const LEVEL: *const u32 = 0x0095_039c as *const u32;
        match unsafe { read_volatile(LEVEL) } {
            0 | 4 => Battery::Full,
            1 => Battery::Medium,
            2 => Battery::Low,
            _ => Battery::Empty,
        }
    }

    fn space(&self) -> Option<Space> {
        self.space
    }

    fn packet_bytes(&self) -> usize {
        with_unit(|unit| unit.device.packet_bytes(&mut Controller))
    }

    fn claim(&mut self) {
        if !send(PLAYBACK, BORROW, [0; 2]) {
            self.ready = Some(Ready::Claimed(false));
        }
    }

    fn release(&mut self) {
        send(PLAYBACK, RETURNED, [0; 2]);
    }

    fn find(&mut self, folder: Option<[u8; 8]>) {
        match folder {
            // It came with the claim.
            None => self.find_next(),
            Some(name) => {
                let mut padded = [b' '; 11];
                padded[..8].copy_from_slice(&name);
                self.waiting = Waiting::Folder;
                order(padded);
            }
        }
    }

    fn find_next(&mut self) {
        self.ready = Some(Ready::Found(Ok(self.next())));
    }

    fn open(&mut self, folder: [u8; 8], name: [u8; 12]) {
        unsafe { usb_file_open(opened, &path([&folder, &name]), 0) };
    }

    fn position(&mut self, file: FileHandle, offset: u32) {
        unsafe { usb_file_position(positioned, file, offset.into(), 0) };
    }

    fn read(&mut self, file: FileHandle, bytes: u32, to: Buffer) {
        unsafe { usb_file_read(read, file, bytes, place(to)) };
    }

    fn close(&mut self, file: FileHandle) {
        unsafe { usb_file_close(closed, file, 1, 0) };
    }

    fn copy_from(&self, buffer: Buffer, to: &mut [u8]) {
        unsafe { core::ptr::copy_nonoverlapping(place(buffer) as *const u8, to.as_mut_ptr(), to.len()) };
    }

    fn send_front(&mut self, bytes: &[u8], empty_packet: bool) {
        start(Transfer { at: BusAddress(bytes.as_ptr() as u32), bytes: bytes.len() as u32, empty_packet });
    }

    fn send(&mut self, buffer: Buffer, bytes: u32, empty_packet: bool) {
        start(Transfer { at: BusAddress(place(buffer)), bytes, empty_packet });
    }

    fn drop_transfers(&mut self) {
        with_unit(|unit| unit.device.drop_transfers(&mut Controller));
    }

    fn halt(&mut self) {
        with_unit(|unit| unit.device.halt_bulk(&mut Controller));
    }

    fn ready(&mut self) {
        with_unit(|unit| unit.device.set_transfer_state(TransferState::Ready));
    }

    fn notify(&mut self, notice: &[u8; 16]) {
        with_unit(|unit| unit.device.notify(&mut Controller, notice));
    }
}
