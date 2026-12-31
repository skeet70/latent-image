use crate::clip::{BusAddress, Clip, Coded, Command, End, Part, Ring, Taken};
use crate::file::{FileTime, ParameterSets, Piece, HEADER_BYTES};
use crate::format::{Format, Rate, Size};

const SLOTS: usize = 4;
const RING: Ring = Ring { at: BusAddress(0x5000_0000), slot_bytes: 0x40_0000 };
const PICTURES: u32 = 30;
const SETS: ParameterSets = ParameterSets { sequence: [0x67; 28], picture: [0x68; 4] };

fn coded(bytes: u32) -> Coded {
    Coded { first: Part { at: BusAddress(0x4000_0000), bytes }, second: None }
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
    pieces: Vec<Piece>,
    file: Option<Vec<u8>>,
    stopped: bool,
    last: Option<Command>,
}

impl<'a> Bench<'a> {
    fn new(header: &'a mut [u8; HEADER_BYTES], seconds: u32, bytes: u32) -> Self {
        let format = Format::new(Size::Hd, Rate::Thirty).unwrap();
        Self {
            clip: Clip::new(header, format, RING, seconds, bytes),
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
            pieces: Vec::new(),
            file: None,
            stopped: false,
            last: None,
        }
    }

    fn work(&mut self) {
        while let Some(command) = self.clip.next() {
            assert!(self.last.is_none(), "{command:?} after {:?}", self.last);
            match command {
                Command::WriteHeaderSpace => self.writing = Some(self.now + self.write_time),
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
                    assert_eq!(piece.at, self.pieces.last().map_or(HEADER_BYTES as u32, |piece| piece.end()));
                    self.pieces.push(piece);
                    self.writing = Some(self.now + self.write_time);
                }
                Command::StopDevices => {
                    self.stopped = true;
                    self.sounds.clear();
                    self.coding = None;
                }
                Command::WriteHeader => {
                    self.file = self.clip.header(FileTime(1), &SETS, &[]).map(|file| file.to_vec());
                    self.writing = Some(self.now + self.write_time);
                }
                Command::Close | Command::Delete => self.last = Some(command),
            }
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
        let file = self.file.as_ref().unwrap();
        let data = u32::from_be_bytes(file[HEADER_BYTES - 8..][..4].try_into().unwrap()) - 8;
        data / (192_192 + 30 * 1024)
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
        assert_eq!(bench.seconds_in_file(), bench.pieces.len() as u32);
        assert!(bench.pieces.len() as u32 <= stop / PICTURES + 1);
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
    assert_eq!(bench.seconds_in_file(), bench.pieces.len() as u32);
    assert!(bench.pieces.len() > SLOTS);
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
            0 => assert_eq!(bench.last, Some(Command::Delete)),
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
fn every_failed_write_leaves_the_seconds_before_it() {
    for failed in 1..=6 {
        let mut header = header();
        let mut bench = Bench::new(&mut header, 5, u32::MAX);
        bench.fail_write = Some(failed);
        bench.run_out();
        assert_eq!(bench.clip.end(), End::WriteFailed);
        match failed {
            1 | 2 => assert_eq!(bench.last, Some(Command::Delete)),
            _ => assert_eq!((bench.last, bench.seconds_in_file()), (Some(Command::Close), failed - 2)),
        }
    }
}

#[test]
fn a_card_that_is_out_gets_no_write() {
    let mut header = header();
    let mut bench = Bench::new(&mut header, 100, u32::MAX);
    bench.run(100);
    let writes = bench.pieces.len();
    bench.clip.card_out();
    bench.writing = None;
    bench.run_out();
    assert_eq!((bench.last, bench.clip.end()), (Some(Command::Close), End::CardOut));
    assert_eq!((bench.pieces.len(), bench.file.is_none()), (writes, true));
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
        match bench.pieces.len() as u32 {
            0 => assert_eq!(bench.last, Some(Command::Delete)),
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
    assert_eq!((bench.last, bench.file.is_none()), (Some(Command::Delete), true));
}
