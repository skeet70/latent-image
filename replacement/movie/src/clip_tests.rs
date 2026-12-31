use crate::clip::{BusAddress, Clip, Coded, Command, End, Part, Ring, Taken, SAFE_FROM_CUTS};
use crate::file::{FileTime, ParameterSets, FIRST_DATA_BYTES, HEADER_BYTES, LENGTH_SECTOR, SECTOR};
use crate::format::{Format, Rate, Size};

const SLOTS: usize = 4;
const RING: Ring = Ring { at: BusAddress(0x5000_0000), slot_bytes: 0x40_0000 };
const PICTURES: u32 = 30;
const SETS: ParameterSets = ParameterSets { sequence: [0x67; 28], picture: [0x68; 4] };

fn coded(bytes: u32) -> Coded {
    Coded { first: Part { at: BusAddress(0x4000_0000), bytes }, second: None }
}

/// The file on the card. A power cut leaves its first `length` bytes.
#[derive(Default)]
struct File {
    bytes: Vec<u8>,
    length: usize,
}

impl File {
    fn put(&mut self, at: usize, bytes: &[u8]) {
        assert_eq!((at % SECTOR, bytes.len() % SECTOR), (0, 0));
        self.bytes[at..][..bytes.len()].copy_from_slice(bytes);
    }

    /// What ordinary software finds after a cut: the seconds of the first index, all of whose pieces are there.
    fn seconds(&self) -> u32 {
        let file = &self.bytes[..self.length];
        let word = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap());
        let (mut at, mut data) = (0, 0..0);
        while at < file.len() {
            let end = at + word(at) as usize;
            match &file[at + 4..at + 8] {
                b"moov" => {
                    let table = |tag: &[u8; 4], from: usize| from + file[from..end].windows(4).position(|name| name == tag).unwrap();
                    let lengths = table(b"stsz", at);
                    let pieces = table(b"stco", lengths);
                    let seconds = word(pieces + 8);
                    assert_eq!(word(lengths + 12), seconds * PICTURES);
                    let reach = |second: u32| word(pieces + 12 + 4 * second as usize) as usize;
                    let last: u32 = (0..PICTURES).map(|picture| word(lengths + 16 + 4 * ((seconds - 1) * PICTURES + picture) as usize)).sum();
                    assert!(reach(0) > HEADER_BYTES && reach(seconds - 1) + last as usize <= file.len());
                    assert!((1..seconds).all(|second| reach(second) > reach(second - 1)));
                    return seconds;
                }
                b"mdat" => data = at..end,
                b"ftyp" | b"free" => {}
                other => panic!("{other:?} at {at:#x} behind {data:?}"),
            }
            at = end;
        }
        panic!("no index")
    }
}

/// Devices and a card around the clip. Each command is answered after its number of pictures.
struct Bench<'a> {
    clip: Clip<'a, SLOTS>,
    now: u32,
    engine_time: u32,
    picture_bytes: u32,
    write_time: u32,
    fail_write: Option<u32>,
    /// This request for sound comes too late.
    late_sound: Option<u32>,
    sounds_asked: u32,
    writes: u32,
    coding: Option<u32>,
    sounds: Vec<(u32, BusAddress)>,
    writing: Option<u32>,
    pieces: u32,
    file: File,
    stopped: bool,
    last: Option<Command>,
}

impl<'a> Bench<'a> {
    fn new(header: &'a mut [u8; HEADER_BYTES], seconds: u32, bytes: u32) -> Self {
        let format = Format::new(Size::Hd, Rate::Thirty).unwrap();
        Self {
            clip: Clip::new(header, format, RING, seconds, bytes, SAFE_FROM_CUTS),
            now: 0,
            engine_time: 0,
            picture_bytes: 1000,
            write_time: 3,
            fail_write: None,
            late_sound: None,
            sounds_asked: 0,
            writes: 0,
            coding: None,
            sounds: Vec::new(),
            writing: None,
            pieces: 0,
            file: File::default(),
            stopped: false,
            last: None,
        }
    }

    fn work(&mut self) {
        while let Some(command) = self.clip.next() {
            assert!(self.last.is_none(), "{command:?} after {:?}", self.last);
            match command {
                Command::WriteHeaderSpace => {
                    self.file.bytes = self.clip.beginning().to_vec();
                    self.write();
                }
                Command::RecordSound { to, .. } => {
                    assert!(!self.stopped);
                    self.sounds_asked += 1;
                    if self.late_sound == Some(self.sounds_asked) {
                        self.clip.sound_late();
                        continue;
                    }
                    let start = self.sounds.last().map_or(self.now, |sound| sound.0);
                    self.sounds.push((start + PICTURES, to));
                }
                Command::Store { .. } => {
                    assert!(!self.stopped);
                    self.clip.stored();
                }
                Command::Write { from, piece } => {
                    assert!(self.sounds.iter().all(|sound| sound.0 <= self.now || sound.1 != from), "written while it is filled");
                    assert_eq!(piece.at as usize, self.file.bytes.len());
                    self.file.bytes.resize(piece.end() as usize, 0);
                    self.pieces += 1;
                    self.write();
                    self.writing = Some(self.now + self.write_time);
                }
                Command::WriteIndex { seconds } => {
                    let mut buffer = vec![0xa5; 0x2_0000];
                    self.file.bytes.extend_from_slice(self.clip.index(seconds, FileTime(1), &SETS, &mut buffer));
                    self.write();
                }
                Command::Commit => {
                    self.file.length = self.file.bytes.len();
                    self.write();
                }
                Command::WriteLength { seconds } => {
                    let mut sector = [0; SECTOR];
                    self.clip.length_sector(seconds, &[0; FIRST_DATA_BYTES], &mut sector);
                    self.file.put(LENGTH_SECTOR, &sector);
                    self.write();
                }
                Command::StopDevices => {
                    self.stopped = true;
                    self.sounds.clear();
                    self.coding = None;
                }
                Command::WriteHeader => {
                    let header = self.clip.header(FileTime(1), &SETS, &[]).unwrap();
                    self.file.put(SECTOR, &header[SECTOR..LENGTH_SECTOR]);
                    self.write();
                }
                Command::WriteFirstSector => {
                    self.file.put(0, &self.clip.beginning()[..SECTOR]);
                    self.write();
                }
                Command::WriteLastLength => {
                    let mut sector = [0; SECTOR];
                    sector[..SECTOR - FIRST_DATA_BYTES].copy_from_slice(&self.clip.beginning()[LENGTH_SECTOR..]);
                    self.file.put(LENGTH_SECTOR, &sector);
                    self.write();
                }
                Command::Close | Command::Drop => self.last = Some(command),
            }
        }
    }

    fn write(&mut self) {
        self.writing = Some(self.now + self.write_time.min(3));
        if self.file.length > 0 {
            self.file.seconds();
        }
    }

    /// The time of one picture.
    fn step(&mut self) {
        if self.writing.is_some_and(|end| end <= self.now) {
            self.writing = None;
            self.writes += 1;
            if self.fail_write == Some(self.writes) {
                self.clip.write_failed();
            } else {
                self.clip.written();
            }
        }
        self.work();
        while self.sounds.first().is_some_and(|sound| sound.0 <= self.now) {
            self.sounds.remove(0);
            self.clip.sound_done();
            self.work();
        }
        if self.coding.is_some_and(|end| end <= self.now) {
            self.coding = None;
            self.clip.coded(coded(self.picture_bytes));
            self.work();
        }
        if self.clip.picture() == Taken::Code {
            self.coding = Some(self.now + self.engine_time);
            if self.engine_time == 0 {
                self.coding = None;
                self.clip.coded(coded(self.picture_bytes));
            }
        }
        self.work();
        self.now += 1;
    }

    fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn run_out(&mut self) {
        for _ in 0..100_000 {
            if self.clip.is_done() {
                return;
            }
            self.step();
        }
        panic!("the clip never ends");
    }

    fn seconds_in_file(&self) -> u32 {
        self.file.seconds()
    }
}

fn header() -> Box<[u8; HEADER_BYTES]> {
    vec![0u8; HEADER_BYTES].into_boxed_slice().try_into().unwrap()
}

#[test]
fn a_clip_ends_with_its_second() {
    for stop in [1, 29, 30, 31, 75] {
        let mut header = header();
        let mut bench = Bench::new(&mut header, 100, u32::MAX);
        while bench.clip.seconds() * PICTURES < stop && bench.now < stop + 4 {
            bench.step();
        }
        bench.clip.finish(End::Button);
        bench.run_out();
        assert_eq!((bench.last, bench.clip.end()), (Some(Command::Close), End::Button));
        assert_eq!(bench.seconds_in_file(), bench.pieces);
        assert!(bench.pieces <= stop / PICTURES + 1);
        assert!(bench.stopped);
    }
}

#[test]
fn time_limit() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 7, u32::MAX);
    bench.run_out();
    assert_eq!((bench.clip.end(), bench.seconds_in_file()), (End::TimeLimit, 7));
}

#[test]
fn full_card_keeps_the_seconds_that_fit() {
    let second = 192_192 + 30 * 1024;
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, HEADER_BYTES as u32 + 3 * second + second / 2);
    bench.run_out();
    assert_eq!((bench.clip.end(), bench.seconds_in_file()), (End::CardFull, 3));
}

#[test]
fn slow_card_ends_the_clip_and_loses_nothing() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, u32::MAX);
    bench.write_time = 45;
    bench.run_out();
    assert_eq!(bench.clip.end(), End::CardTooSlow);
    assert_eq!(bench.seconds_in_file(), bench.pieces);
    assert!(bench.pieces > SLOTS as u32);
}

#[test]
fn a_second_too_large_for_its_slot_keeps_the_ones_before_it() {
    for whole in 0..3 {
        let mut header = header();
        let mut bench = Bench::new(&mut header, 100, u32::MAX);
        bench.write_time = 25;
        while bench.clip.seconds() < whole {
            bench.step();
        }
        bench.picture_bytes = RING.slot_bytes / 8;
        bench.run_out();
        assert_eq!(bench.clip.end(), End::SecondTooLarge);
        match whole {
            0 => assert_eq!(bench.last, Some(Command::Drop)),
            _ => assert_eq!((bench.last, bench.seconds_in_file()), (Some(Command::Close), whole)),
        }
    }
}

#[test]
fn sound_with_a_gap_ends_the_clip_before_it() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, u32::MAX);
    bench.late_sound = Some(4);
    bench.run_out();
    assert_eq!((bench.last, bench.clip.end(), bench.seconds_in_file()), (Some(Command::Close), End::CardTooSlow, 3));
}

#[test]
fn slow_engine_ends_the_clip() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, u32::MAX);
    bench.engine_time = 2;
    bench.run_out();
    assert_eq!((bench.last, bench.clip.end(), bench.seconds_in_file()), (Some(Command::Close), End::CardTooSlow, 1));
}

#[test]
fn every_failed_write_leaves_the_seconds_of_an_index() {
    // Beginning, first second, its index, its length, its name, four seconds, index, length of the file, its length, and
    // the header in three writes.
    for failed in 1..=15 {
        let mut header = header();
        let mut bench = Bench::new(&mut header, 5, u32::MAX);
        bench.fail_write = Some(failed);
        bench.run_out();
        assert_eq!(bench.clip.end(), End::WriteFailed);
        match failed {
            1..=5 => assert_eq!(bench.last, Some(Command::Drop)),
            _ => assert_eq!((bench.last, bench.seconds_in_file()), (Some(Command::Close), if failed < 12 { 1 } else { 5 })),
        }
    }
}

#[test]
fn a_long_clip_is_named_every_ten_seconds() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 35, u32::MAX);
    let mut named = Vec::new();
    while !bench.clip.is_done() {
        bench.step();
        if bench.file.length > 0 && named.last() != Some(&bench.seconds_in_file()) {
            named.push(bench.seconds_in_file());
        }
    }
    assert_eq!(named, [1, 10, 20, 30, 35]);
}

#[test]
fn a_card_that_is_out_gets_no_write() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, u32::MAX);
    bench.run(100);
    let writes = bench.pieces;
    bench.clip.card_out();
    bench.writing = None;
    bench.run_out();
    assert_eq!((bench.last, bench.clip.end()), (Some(Command::Close), End::CardOut));
    assert_eq!((bench.pieces, bench.seconds_in_file()), (writes, 1));
}

#[test]
fn silent_devices_keep_what_is_on_the_card() {
    for silent in (5..140).step_by(5) {
        let mut header = header();
        let mut bench = Bench::new(&mut header, 100, u32::MAX);
        bench.write_time = 12;
        bench.run(silent);
        bench.clip.silent();
        bench.run_out();
        assert_eq!(bench.clip.end(), End::EngineSilent);
        match bench.pieces {
            0 => assert_eq!(bench.last, Some(Command::Drop)),
            pieces => assert_eq!(bench.seconds_in_file(), pieces),
        }
    }
}

#[test]
fn stop_before_the_first_picture_leaves_no_file() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, u32::MAX);
    bench.work();
    bench.clip.finish(End::Button);
    bench.run_out();
    assert_eq!((bench.last, bench.file.length), (Some(Command::Drop), 0));
}
