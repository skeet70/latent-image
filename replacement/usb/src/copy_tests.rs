use std::collections::VecDeque;
use std::sync::LazyLock;

use crate::copy::*;
use crate::device::Transaction;
use crate::list::{Entry, List};
use crate::ptp::*;

const TAKEN: Taken = Taken { year: 2026, month: 12, day: 30, hour: 7, minute: 5, second: 9 };

enum CardOrder {
    Find(Option<[u8; 8]>),
    FindNext,
    Open([u8; 8], [u8; 12]),
    Position(u32),
    Read(u32, Buffer),
    Close,
}

enum Transfer {
    Front(Vec<u8>, bool),
    Buffer(Buffer, u32, bool),
}

struct Fake {
    entries: Vec<(Option<[u8; 8]>, Entry, Vec<u8>)>,
    space: Option<Space>,
    camera: Camera,
    packet_bytes: usize,

    claiming: bool,
    claimed: bool,
    card: Option<CardOrder>,
    found: VecDeque<Entry>,
    open: Option<usize>,
    position: u32,
    opens: usize,
    buffers: [Vec<u8>; 2],

    transfer: Option<Transfer>,
    sent: Vec<u8>,
    /// Where the container on its way begins in `sent`.
    container: usize,
    halts: usize,
    notices: Vec<[u8; 16]>,
}

impl Port for Fake {
    fn camera(&self) -> Camera {
        self.camera
    }
    fn battery(&self) -> Battery {
        Battery::Full
    }
    fn space(&self) -> Option<Space> {
        self.space
    }
    fn packet_bytes(&self) -> usize {
        self.packet_bytes
    }
    fn claim(&mut self) {
        assert!(!self.claimed && !self.claiming);
        self.claiming = true;
    }
    fn release(&mut self) {
        assert!(self.claimed && self.card.is_none() && self.open.is_none());
        self.claimed = false;
    }
    fn find(&mut self, folder: Option<[u8; 8]>) {
        self.order(CardOrder::Find(folder));
    }
    fn find_next(&mut self) {
        self.order(CardOrder::FindNext);
    }
    fn open(&mut self, folder: [u8; 8], name: [u8; 12]) {
        assert!(self.open.is_none());
        self.order(CardOrder::Open(folder, name));
    }
    fn position(&mut self, _: FileHandle, offset: u32) {
        assert!(self.open.is_some());
        self.order(CardOrder::Position(offset));
    }
    fn read(&mut self, _: FileHandle, bytes: u32, to: Buffer) {
        assert!(self.open.is_some() && bytes > 0 && bytes <= PIECE_BYTES);
        self.order(CardOrder::Read(bytes, to));
    }
    fn close(&mut self, _: FileHandle) {
        assert!(self.open.is_some());
        self.order(CardOrder::Close);
    }
    fn copy_from(&self, buffer: Buffer, to: &mut [u8]) {
        to.copy_from_slice(&self.buffers[buffer as usize][..to.len()]);
    }
    fn send_front(&mut self, bytes: &[u8], empty_packet: bool) {
        self.start(Transfer::Front(bytes.to_vec(), empty_packet));
    }
    fn send(&mut self, buffer: Buffer, bytes: u32, empty_packet: bool) {
        self.start(Transfer::Buffer(buffer, bytes, empty_packet));
    }
    fn drop_transfers(&mut self) {
        self.transfer = None;
        self.sent.clear();
        self.container = 0;
    }
    fn halt(&mut self) {
        self.halts += 1;
    }
    fn ready(&mut self) {}
    fn notify(&mut self, notice: &[u8; 16]) {
        self.notices.push(*notice);
    }
}

impl Fake {
    fn order(&mut self, order: CardOrder) {
        assert!(self.claimed && self.card.is_none());
        self.card = Some(order);
    }

    fn start(&mut self, transfer: Transfer) {
        assert!(self.transfer.is_none());
        self.transfer = Some(transfer);
    }

    fn answer(&mut self, fails: bool) -> Message<'static> {
        let failed = if fails { Err(CardError) } else { Ok(()) };
        match self.card.take().unwrap() {
            CardOrder::Find(folder) => {
                self.found = self.entries.iter().filter(|(within, ..)| *within == folder).map(|(_, entry, _)| *entry).collect();
                Message::Found(failed.map(|()| self.found.pop_front()))
            }
            CardOrder::FindNext => Message::Found(failed.map(|()| self.found.pop_front())),
            CardOrder::Open(folder, name) => {
                self.opens += 1;
                self.open = self.entries.iter().position(|(within, entry, _)| *within == Some(folder) && entry.name == name).filter(|_| !fails);
                self.position = 0;
                Message::Opened(self.open.map(|_| FileHandle(7)).ok_or(CardError))
            }
            CardOrder::Position(offset) => {
                self.position = offset;
                Message::Positioned(failed)
            }
            CardOrder::Read(bytes, to) => {
                let from = self.position as usize;
                let data = &self.entries[self.open.unwrap()].2[from..from + bytes as usize];
                self.buffers[to as usize][..data.len()].copy_from_slice(data);
                self.position += bytes;
                Message::Read(failed)
            }
            CardOrder::Close => {
                self.open = None;
                Message::Closed
            }
        }
    }

    fn carry(&mut self) {
        let (data, empty_packet) = match self.transfer.take().unwrap() {
            Transfer::Front(data, empty) => (data, empty),
            Transfer::Buffer(buffer, bytes, empty) => (self.buffers[buffer as usize][..bytes as usize].to_vec(), empty),
        };
        let full = data.len() % self.packet_bytes == 0;
        self.sent.extend(data);
        let bytes = self.sent.len() - self.container;
        if bytes == word(&self.sent, self.container) as usize {
            assert_eq!(empty_packet, full);
            self.container = self.sent.len();
        } else {
            assert!(full && !empty_packet);
        }
    }
}

/// The data of a file of `SIZES`.
fn data(number: usize) -> &'static [u8] {
    static ALL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
        let mut random = Random(1);
        SIZES.map(|bytes| (0..bytes).map(|_| random.next() as u8).collect()).to_vec()
    });
    &ALL[number]
}

struct Random(u32);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 >> 3
    }
}

fn entry(name: &str, folder: bool, bytes: usize) -> Entry {
    let mut text = [0; 12];
    text[..name.len()].copy_from_slice(name.as_bytes());
    Entry { name: text, folder, bytes: bytes as u32, written: TAKEN }
}

const PIECE: usize = PIECE_BYTES as usize;
const SIZES: [usize; 9] = [0, 1, 500, 501, 1012, PIECE + 500, PIECE + 501, 2 * PIECE + 500, 3 * PIECE + 77];

fn card() -> Vec<(Option<[u8; 8]>, Entry, Vec<u8>)> {
    let mut entries = vec![];
    for name in [".", "100_FUJI", "MISC", "101_FUJI", "012_FUJI", "102_FUJI"] {
        entries.push((None, entry(name, true, 0), vec![]));
    }
    entries.push((None, entry("DSCF0001.JPG", false, 3), vec![1; 3]));
    for (number, bytes) in SIZES.into_iter().enumerate() {
        let (folder, ending) = if number % 2 == 0 { (*b"100_FUJI", "MOV") } else { (*b"102_FUJI", "RAF") };
        entries.push((Some(folder), entry(&format!("DSCF{number:04}.{ending}"), false, bytes), data(number).to_vec()));
    }
    entries.push((Some(*b"100_FUJI"), entry("SOUND.WAV", false, 9), vec![0; 9]));
    entries.push((Some(*b"100_FUJI"), entry("..", true, 0), vec![]));
    entries
}

struct Bench {
    task: Task<'static>,
    port: Fake,
    random: Random,
    transaction: u32,
    /// Each may fail, counted down.
    fails_at: Option<usize>,
}

#[derive(Debug, PartialEq)]
struct Answer {
    code: u16,
    data: Vec<u8>,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn words(bytes: &[u8]) -> Vec<u32> {
    (0..bytes.len() / 4).map(|place| word(bytes, 4 * place)).collect()
}

const EMPTY: File = File { folder: FolderIndex(0), kind: Kind::Photo, name: [0; 12], bytes: 0, taken: TAKEN, thumbnail: false };

impl Bench {
    fn new(seed: u32) -> Self {
        Self::with(card(), 20, seed)
    }

    fn with(entries: Vec<(Option<[u8; 8]>, Entry, Vec<u8>)>, files: usize, seed: u32) -> Self {
        let list = List::new(vec![[0; 8]; 5].leak(), vec![EMPTY; files].leak());
        let port = Fake {
            entries,
            space: Some(Space { capacity: 64 << 30, free: 5 << 30 }),
            camera: Camera::Free,
            packet_bytes: 512,
            claiming: false,
            claimed: false,
            card: None,
            found: VecDeque::new(),
            open: None,
            position: 0,
            opens: 0,
            buffers: [vec![0; PIECE], vec![0; PIECE]],
            transfer: None,
            sent: vec![],
            container: 0,
            halts: 0,
            notices: vec![],
        };
        Self { task: Task::new(list, vec![0; 0x2_0000].leak()), port, random: Random(seed), transaction: 0, fails_at: None }
    }

    fn handle(&mut self, message: Message) {
        self.task.handle(message, &mut self.port);
    }

    /// One answer of the card, the computer or the camera, whichever comes first.
    fn advance(&mut self) -> bool {
        let both = self.port.card.is_some() && self.port.transfer.is_some();
        if self.port.claiming {
            self.port.claiming = false;
            self.port.claimed = true;
            self.handle(Message::Claimed(true));
        } else if self.port.card.is_some() && !(both && self.random.next() % 2 == 0) {
            let fails = self.fails_at == Some(0);
            self.fails_at = self.fails_at.and_then(|left| left.checked_sub(1));
            let answer = self.port.answer(fails);
            self.handle(answer);
        } else if self.port.transfer.is_some() {
            self.port.carry();
            self.handle(Message::Sent);
        } else {
            return false;
        }
        true
    }

    fn command(&mut self, code: u16, parameters: &[u32]) {
        self.port.sent.clear();
        self.port.container = 0;
        self.transaction = if code == 0x1002 { 0 } else { self.transaction + 1 };
        let mut packet = (12 + 4 * parameters.len() as u32).to_le_bytes().to_vec();
        packet.extend([1, 0]);
        packet.extend(code.to_le_bytes());
        packet.extend(self.transaction.to_le_bytes());
        parameters.iter().for_each(|parameter| packet.extend(parameter.to_le_bytes()));
        self.handle(Message::Packet(&packet));
    }

    /// `None`: halted.
    fn ask(&mut self, code: u16, parameters: &[u32]) -> Option<Answer> {
        let halts = self.port.halts;
        self.command(code, parameters);
        while self.advance() {}
        if self.port.halts != halts {
            return None;
        }
        let mut sent = std::mem::take(&mut self.port.sent);
        let first = word(&sent, 0) as usize;
        let mut data = vec![];
        if sent[4] == 2 {
            data = sent[12..first].to_vec();
            sent.drain(..first);
        }
        assert_eq!((word(&sent, 0) as usize, sent[4], word(&sent, 8)), (sent.len(), 3, self.transaction));
        Some(Answer { code: u16::from_le_bytes([sent[6], sent[7]]), data })
    }

    fn files(&mut self) -> Vec<u32> {
        let handles = self.ask(0x1007, &[u32::MAX, 0, 0]).unwrap();
        assert_eq!(handles.code, 0x2001);
        words(&handles.data)[1..].iter().copied().filter(|&handle| handle < 0x4000_0000).collect()
    }

    /// A whole copy, compared with the card.
    fn copies(&mut self) {
        assert_eq!(self.ask(0x1002, &[1]).unwrap().code, 0x2001);
        let files = self.files();
        assert_eq!(files.len(), SIZES.len());
        for handle in files {
            let information = self.ask(0x1008, &[handle]).unwrap().data;
            let number: usize = (0..4).fold(0, |number, digit| number * 10 + usize::from(information[53 + 2 * (4 + digit)] - b'0'));
            assert_eq!(word(&information, 8) as usize, SIZES[number]);
            let file = self.ask(0x1009, &[handle]).unwrap();
            assert!(file.code == 0x2001 && file.data == data(number), "{number}");
        }
        assert_eq!(self.ask(0x1003, &[]).unwrap().code, 0x2001);
        assert!(!self.port.claimed);
    }
}

#[test]
fn every_file_of_the_card_reaches_the_computer_in_any_order_of_events() {
    for seed in 1..=6 {
        for packet_bytes in [64, 512] {
            let mut bench = Bench::new(seed);
            bench.port.packet_bytes = packet_bytes;
            bench.copies();
            bench.copies();
        }
    }
}

#[test]
fn parts_of_one_file_come_from_one_opening() {
    let mut bench = Bench::new(3);
    bench.ask(0x1002, &[1]);
    let handle = *bench.files().last().unwrap();
    let number = SIZES.iter().position(|&bytes| bytes == PIECE + 501).unwrap();
    let handle = (1..=handle).find(|&handle| word(&bench.ask(0x1008, &[handle]).unwrap().data, 8) as usize == PIECE + 501).unwrap();
    let whole = data(number);
    let mut copied = vec![];
    while copied.len() < whole.len() {
        copied.extend(bench.ask(0x101b, &[handle, copied.len() as u32, 300_000]).unwrap().data);
    }
    assert_eq!(copied, whole);
    assert_eq!(bench.port.opens, 1);
}

/// Its EXIF part names 9 bytes at 56 as the small picture.
fn photo() -> Vec<u8> {
    let mut photo = b"\xff\xd8\xff\xe1\0\x49Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x04\0\x01\0\0\0\x01\0\0\0\x1a\0\0\0\x02\0".to_vec();
    photo.extend(b"\x01\x02\x04\0\x01\0\0\0\x38\0\0\0\x02\x02\x04\0\x01\0\0\0\x09\0\0\0\0\0\0\0\xff\xd8small\xff\xd9");
    photo.resize(PIECE, 7);
    photo
}

#[test]
fn a_small_picture_comes_from_its_own_photo_also_after_a_cancelled_copy() {
    let mut entries = card();
    entries.push((Some(*b"100_FUJI"), entry("ABCD0001.JPG", false, PIECE), photo()));
    entries.push((Some(*b"100_FUJI"), entry("ABCD0002.JPG", false, 0), vec![]));
    for moment in 0..12 {
        let mut bench = Bench::with(entries.clone(), 20, 5);
        bench.ask(0x1002, &[1]);
        let handle = bench.files().into_iter().find(|&handle| word(&bench.ask(0x1008, &[handle]).unwrap().data, 8) as usize == PIECE).unwrap();
        bench.command(0x1009, &[handle - 1]);
        for _ in 0..moment {
            bench.advance();
        }
        bench.handle(Message::Cancelled(Transaction(bench.transaction)));
        assert_eq!(bench.ask(0x100a, &[handle]), Some(Answer { code: 0x2001, data: b"\xff\xd8small\xff\xd9".to_vec() }));
        for without in [handle - 1, handle + 1] {
            assert_eq!(bench.ask(0x100a, &[without]).unwrap().code, 0x2010);
        }
    }
}

#[test]
fn a_file_that_failed_is_whole_when_it_is_asked_for_again() {
    for moment in 0..5 {
        let mut bench = Bench::new(moment as u32 + 1);
        bench.ask(0x1002, &[1]);
        let whole = bench.ask(0x1009, &[5]).unwrap();
        bench.ask(0x1009, &[1]);
        bench.fails_at = Some(moment);
        assert_eq!(bench.ask(0x1009, &[5]), None);
        bench.fails_at = None;
        assert!(bench.ask(0x1009, &[5]).unwrap() == whole);
    }
}

#[test]
fn a_session_after_another_card_shows_that_card() {
    for moment in 0..12 {
        let mut bench = Bench::new(moment + 1);
        bench.ask(0x1002, &[1]);
        bench.command(0x1009, &[9]);
        for _ in 0..moment {
            bench.advance();
        }
        bench.handle(Message::CardOut);
        for (within, ..) in &mut bench.port.entries {
            *within = within.map(|folder| if folder == *b"102_FUJI" { *b"OLD_CARD" } else { folder });
        }
        assert_eq!(bench.ask(0x1002, &[1]).unwrap().code, 0x2001);
        assert_eq!(bench.files().len(), SIZES.len().div_ceil(2));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    Cancel,
    Reset,
    Restart,
    CardOut,
    CardFails,
}

#[test]
fn a_whole_copy_follows_whatever_breaks_off_a_session_and_whenever() {
    for event in [Break::Cancel, Break::Reset, Break::Restart, Break::CardOut, Break::CardFails] {
        for moment in 0..40 {
            for file in [1, 9] {
                let mut bench = Bench::new(moment as u32 + 1);
                if event == Break::CardFails {
                    bench.fails_at = Some(moment);
                }
                let mut left = moment;
                bench.command(0x1002, &[1]);
                while left > 0 && bench.advance() {
                    left -= 1;
                }
                if left > 0 {
                    bench.command(0x1009, &[file]);
                    while left > 0 && bench.advance() {
                        left -= 1;
                    }
                }
                match event {
                    Break::Cancel => bench.handle(Message::Cancelled(Transaction(bench.transaction))),
                    Break::Reset => bench.handle(Message::Reset),
                    Break::CardOut => bench.handle(Message::CardOut),
                    Break::Restart => {}
                    Break::CardFails => while bench.advance() {},
                }
                if event == Break::Cancel {
                    while bench.advance() {}
                }
                bench.fails_at = None;
                bench.command(0x1002, &[5]);
                while bench.advance() {}
                assert_ne!(bench.ask(0x1003, &[]).unwrap().code, 0x2003);
                bench.copies();
            }
        }
    }
}

#[test]
fn a_reset_or_a_card_that_is_out_gives_the_camera_back() {
    for message in [Message::Reset, Message::CardOut] {
        for moment in 0..60 {
            let mut bench = Bench::new(9);
            bench.command(0x1002, &[1]);
            while bench.advance() {}
            bench.command(0x1009, &[9]);
            for _ in 0..moment {
                bench.advance();
            }
            let sent = bench.port.sent.len();
            bench.handle(message);
            while bench.advance() {}
            assert!(!bench.port.claimed);
            assert!(bench.port.sent.len() <= sent);
            assert_eq!(bench.port.notices.len(), usize::from(message == Message::CardOut));
        }
    }
}

#[test]
fn an_occupied_camera_and_a_card_without_a_list_open_no_session() {
    let mut bench = Bench::new(1);
    bench.port.camera = Camera::Occupied;
    assert_eq!(bench.ask(0x1002, &[1]).unwrap().code, 0x2019);
    bench.port.camera = Camera::Free;
    bench.command(0x1002, &[1]);
    bench.port.claiming = false;
    bench.handle(Message::Claimed(false));
    while bench.advance() {}
    assert_eq!(bench.port.sent[6..8], [0x19, 0x20]);
    for moment in 0..15 {
        bench.fails_at = Some(moment);
        assert_eq!(bench.ask(0x1002, &[1]).unwrap().code, 0x2013);
        assert!(!bench.port.claimed);
    }
    bench.fails_at = None;
    bench.copies();

    let mut small = Bench::with(card(), SIZES.len() - 1, 1);
    assert_eq!(small.ask(0x1002, &[1]).unwrap().code, 0x2002);
    assert!(!small.port.claimed);
}

#[test]
fn a_camera_without_a_card_opens_a_session_without_a_store() {
    let mut bench = Bench::new(1);
    bench.port.space = None;
    assert_eq!(bench.ask(0x1002, &[1]).unwrap().code, 0x2001);
    assert_eq!(bench.ask(0x1004, &[]).unwrap().data, [0; 4]);
    assert_eq!(bench.ask(0x1003, &[]).unwrap().code, 0x2001);
    bench.port.space = Some(Space { capacity: 1, free: 0 });
    bench.copies();
}
