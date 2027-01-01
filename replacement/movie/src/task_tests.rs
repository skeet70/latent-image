use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use crate::clip::{BusAddress, Coded, End, Part, Ring, SAFE_FROM_CUTS};
use crate::engine::{self, register as video, Banks, Register, Source};
use crate::file::{FileTime, Header, Indexes, ParameterSets, StoredLength, FIRST_DATA_BYTES, HEADER_BYTES, LENGTH_SECTOR, SECTOR};
use crate::format::{Format, Rate, Size};
use crate::sound::{self, register as audio};
use crate::task::{CardOutcome, CardWork, Converter, Devices, Event, Opening, Question, Status, Task};

const SLOTS: usize = 4;
const RING: Ring = Ring { at: BusAddress(0x10_0000), slot_bytes: 0x8_0000 };
const BANKS: Banks = Banks { first: Part { at: BusAddress(0x1_0000), bytes: 0x4000 }, second: Part { at: BusAddress(0x2_0000), bytes: 0x4000 } };
const SPILL: Part = Part { at: BusAddress(0x100), bytes: 2048 };
const MEMORY: usize = 0x40_0000;
const PICTURES: u32 = 30;
const SETS: ParameterSets = ParameterSets { sequence: [0x67; 28], picture: [0x68; 4] };
const CREATED: FileTime = FileTime(7);
const TAGS: [u8; 100] = [0x55; 100];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Due {
    Engine,
    /// A notice that comes by itself.
    Late(u32),
    Thumbnail,
    Copied,
    Card(CardOutcome),
}

/// The devices, the card and what the recording task was told.
#[derive(Default)]
struct Lab {
    registers: BTreeMap<u32, u32>,
    memory: Vec<u8>,
    due: VecDeque<Due>,
    /// Bytes of the stream since the engine's start.
    stream: usize,
    pictures: Vec<Vec<u8>>,
    /// The banks that the engine may fill.
    free: [bool; 2],
    engine_dead: bool,
    /// What the engine reports once more when it has coded a picture, and when it has finished.
    late_when_coded: u32,
    late_when_finished: u32,
    piece: Option<(u32, u32)>,
    sound: Vec<u8>,
    converter: Vec<Converter>,
    file: Vec<u8>,
    named: usize,
    closed: bool,
    dropped: bool,
    cards: u32,
    card_fault: Option<(u32, CardOutcome)>,
    /// After the file's beginning the card answers only when nothing else happens.
    slow_card: bool,
    answers: Vec<(Question, Status)>,
    now: Duration,
}

impl Lab {
    fn get(&self, register: Register) -> u32 {
        self.registers.get(&register.0).copied().unwrap_or(0)
    }

    fn code(&mut self) {
        let number = self.pictures.len();
        let unit = vec![number as u8; 700 + 13 * number];
        let sets = [&[0, 0, 0, 1][..], &SETS.sequence, &[0, 0, 0, 1], &SETS.picture].concat();
        let picture = [&[0, 0, 0, 1, 0x65][..], &unit].concat();
        let coded = if number == 0 { [sets, picture.clone()].concat() } else { picture.clone() };
        let bank = BANKS.first.bytes as usize;
        let mut crossed = None;
        for (index, byte) in coded.iter().enumerate() {
            let at = (self.stream + index) % (2 * bank);
            let place = if at < bank { BANKS.first.at.0 as usize + at } else { BANKS.second.at.0 as usize + at - bank };
            self.memory[place] = *byte;
            if index > 0 && at % bank == 0 {
                let left = usize::from(at == 0);
                assert!(self.free[1 - left], "the engine fills a bank that was not given back");
                self.free[left] = false;
                crossed = Some(9 + left as u32);
            }
        }
        self.stream += coded.len();
        self.registers.insert(video::BITS_LOW.0, 8 * coded.len() as u32);
        self.registers.insert(video::NOTICES.0, 1 << 12 | crossed.map_or(0, |bit| 1 << bit));
        self.pictures.push(picture);
        self.due.extend(crossed.map(|_| Due::Engine).into_iter().chain([Due::Engine]));
        if self.late_when_coded != 0 {
            self.due.push_back(Due::Late(self.late_when_coded));
        }
    }

    fn position(&mut self) {
        let at = self.stream % (2 * BANKS.first.bytes as usize);
        let second = at >= BANKS.first.bytes as usize;
        self.registers.insert(video::OFFSET.0, at as u32 % BANKS.first.bytes);
        let banks = self.get(video::BANKS) & !(1 << 5) | u32::from(second) << 5;
        self.registers.insert(video::BANKS.0, banks);
    }

    /// The channel fills its part and goes on with the next.
    fn hear(&mut self) {
        let (at, bytes) = self.piece.take().expect("the channel runs");
        for offset in 0..bytes {
            let value = (self.sound.len() / 7) as u8;
            self.sound.push(value);
            self.memory[(at + offset) as usize] = value;
        }
        let mode = self.get(audio::MODE);
        if mode & 1 << 28 != 0 {
            self.piece = Some((self.get(audio::NEXT_TO), self.get(audio::NEXT_BYTES)));
            self.registers.insert(audio::MODE.0, mode & !(1 << 28));
        }
    }

    /// `told` answers have reached the recording task.
    fn take_due(&mut self, told: usize) -> Option<Due> {
        if !self.slow_card || self.cards == 1 {
            return self.due.pop_front();
        }
        let other = self.due.iter().position(|due| !matches!(due, Due::Card(_)));
        let card_waits = self.piece.is_some() || self.answers.len() > told;
        match other {
            Some(index) => self.due.remove(index),
            None if card_waits => None,
            None => self.due.pop_front(),
        }
    }

    fn write(&mut self, bytes: &[u8], at: Option<usize>) {
        let at = at.unwrap_or(self.file.len());
        self.file.resize(self.file.len().max(at + bytes.len()), 0);
        self.file[at..][..bytes.len()].copy_from_slice(bytes);
    }
}

#[derive(Clone, Default)]
struct Bench(Rc<RefCell<Lab>>);

impl engine::Port for Bench {
    fn read(&mut self, register: Register) -> u32 {
        self.0.borrow_mut().position();
        self.0.borrow().get(register)
    }

    fn write(&mut self, register: Register, value: u32) {
        let mut lab = self.0.borrow_mut();
        if register == video::NOTICES {
            let left = lab.get(register) & !value;
            lab.registers.insert(register.0, left);
            return;
        }
        lab.registers.insert(register.0, value);
        if register == video::BANKS {
            lab.free[0] |= value & 1 << 2 != 0;
            lab.free[1] |= value & 1 << 3 != 0;
        }
        if register != video::COMMAND || lab.engine_dead {
            return;
        }
        match value {
            0x8000 => lab.code(),
            0x2000 => {
                let late = lab.late_when_finished;
                lab.registers.insert(video::NOTICES.0, 1 << 13 | late);
                lab.due.push_back(Due::Engine);
                if late != 0 {
                    lab.due.push_back(Due::Late(late));
                }
            }
            _ => {}
        }
    }

    fn fetch(&mut self, from: BusAddress, to: &mut [u8]) {
        to.copy_from_slice(&self.0.borrow().memory[from.0 as usize..][..to.len()]);
    }

    fn clean_cache(&mut self) {}
}

impl sound::Port for Bench {
    fn read(&mut self, register: Register) -> u32 {
        let lab = self.0.borrow();
        if register == audio::STATUS { u32::from(lab.piece.is_some()) * 0b101 } else { lab.get(register) }
    }

    fn write(&mut self, register: Register, value: u32) {
        let mut lab = self.0.borrow_mut();
        lab.registers.insert(register.0, value);
        if register == audio::CONTROL {
            lab.piece = (value == 1).then(|| (lab.get(audio::TO), lab.get(audio::BYTES)));
        }
    }

    fn change(&mut self, register: Register, clear: u32, set: u32) {
        let value = sound::Port::read(self, register);
        sound::Port::write(self, register, value & !clear | set);
    }

    fn now(&mut self) -> Duration {
        self.0.borrow_mut().now += Duration::from_micros(100);
        self.0.borrow().now
    }

    fn clean_cache(&mut self) {}
}

impl Devices for Bench {
    type Engine = Self;
    type Sound = Self;

    fn engine(&mut self) -> Self {
        self.clone()
    }

    fn sound(&mut self) -> Self {
        self.clone()
    }

    fn converter(&mut self, list: Converter) {
        self.0.borrow_mut().converter.push(list);
    }

    fn make_thumbnail(&mut self) {
        self.0.borrow_mut().due.push_back(Due::Thumbnail);
    }

    fn copy(&mut self, from: Coded, to: BusAddress, stored: StoredLength) {
        let mut lab = self.0.borrow_mut();
        let mut bytes: Vec<u8> = [Some(from.first), from.second].into_iter().flatten().flat_map(|part| lab.memory[part.at.0 as usize..][..part.bytes as usize].to_vec()).collect();
        bytes.resize(stored.bytes() as usize, 0);
        bytes[..4].copy_from_slice(&stored.prefix());
        lab.memory[to.0 as usize..][..bytes.len()].copy_from_slice(&bytes);
        lab.due.push_back(Due::Copied);
    }

    fn card(&mut self, work: CardWork) {
        let mut lab = self.0.borrow_mut();
        assert!(!lab.due.iter().any(|due| matches!(due, Due::Card(_))), "{work:?} beside another");
        lab.cards += 1;
        let outcome = lab.card_fault.filter(|fault| lab.cards >= fault.0).map_or(CardOutcome::Done, |fault| fault.1);
        lab.due.push_back(Due::Card(outcome));
        if outcome != CardOutcome::Done {
            lab.closed |= work == CardWork::Close;
            lab.dropped |= work == CardWork::Drop;
            return;
        }
        match work {
            CardWork::Begin(header) => lab.write(header, None),
            CardWork::Append { from, bytes } => {
                let piece = lab.memory[from.0 as usize..][..bytes as usize].to_vec();
                lab.write(&piece, None);
            }
            CardWork::AppendIndex(index) => lab.write(index, None),
            CardWork::Commit => lab.named = lab.file.len(),
            CardWork::LengthSector(sector) => lab.write(sector, Some(LENGTH_SECTOR)),
            CardWork::Header(header) => lab.write(&header[SECTOR..LENGTH_SECTOR], Some(SECTOR)),
            CardWork::FirstSector(header) => lab.write(&header[..SECTOR], Some(0)),
            CardWork::Close => lab.closed = true,
            CardWork::Drop => lab.dropped = true,
        }
    }

    fn answer(&mut self, to: Question, status: Status) {
        let mut lab = self.0.borrow_mut();
        assert!(to != Question::Picture || !lab.due.contains(&Due::Copied), "the next picture would come too early");
        assert!(to != Question::Stop || !lab.due.iter().any(|due| matches!(due, Due::Card(_))), "the clip is still being written");
        lab.answers.push((to, status));
    }
}

/// The recording task's side: `pictures` pictures, then the stop and the close, each after its answer.
struct Run {
    lab: Rc<RefCell<Lab>>,
    end: End,
}

fn run(indexes: Indexes, pictures: u32, prepare: impl FnOnce(&mut Lab)) -> Run {
    let bench = Bench::default();
    let lab = bench.0.clone();
    lab.borrow_mut().memory = vec![0; MEMORY];
    prepare(&mut lab.borrow_mut());
    let (mut header, mut index, mut sector) = (vec![0; HEADER_BYTES], vec![0; 0x2_0000], [0; SECTOR]);
    let mut task: Task<Bench, SLOTS> = Task::new(bench, Opening {
        format: Format::new(Size::Hd, Rate::Thirty).unwrap(),
        limit: 17_879,
        banks: BANKS,
        spill: SPILL,
        ring: RING,
        header: (&mut header[..]).try_into().unwrap(),
        index: &mut index,
        sector: &mut sector,
        indexes,
        most_seconds: 1679,
        most_bytes: u32::MAX,
        created: CREATED,
    });
    task.event(Event::Open);
    let (mut told, mut given) = (0, 0);
    let mut heard = 0;
    while !task.is_done() {
        let due = lab.borrow_mut().take_due(told);
        match due {
            // As the camera's side does: until no notice is left.
            Some(Due::Engine) => {
                let mut events = 0;
                while events == 0 || lab.borrow().get(video::NOTICES) != 0 {
                    task.event(Event::EngineNotice);
                    events += 1;
                    assert!(events < 9, "a notice stays");
                }
            }
            Some(Due::Late(notices)) => {
                lab.borrow_mut().registers.insert(video::NOTICES.0, notices);
                let mut events = 0;
                while lab.borrow().get(video::NOTICES) != 0 {
                    task.event(Event::EngineNotice);
                    events += 1;
                    assert!(events < 9, "a notice stays");
                }
            }
            Some(Due::Thumbnail) => task.event(Event::Thumbnail),
            Some(Due::Copied) => task.event(Event::Copied),
            Some(Due::Card(outcome)) => task.event(Event::Card(outcome)),
            None => {
                let answers = lab.borrow().answers.clone();
                // 20 pieces of sound are one second and two hundredths.
                let too_early = given * 20 > heard * PICTURES && lab.borrow().piece.is_some();
                if answers.len() > told && !too_early {
                    let (question, status) = answers[told];
                    told += 1;
                    let ends = given == pictures || status != Status::DONE;
                    match question {
                        Question::Open if ends => task.event(Event::Stop),
                        Question::Open => task.event(Event::Start),
                        Question::Start | Question::Picture if ends => task.event(Event::Stop),
                        Question::Start | Question::Picture => {
                            given += 1;
                            task.event(Event::Picture(Source([BusAddress(given); 3])));
                        }
                        Question::Stop => task.event(Event::Close { created: CREATED, tags: &TAGS }),
                        Question::Close => panic!("the task is done"),
                    }
                    continue;
                }
                // Nothing else to do: time passes.
                let silent = lab.borrow().engine_dead && given > 0;
                if silent && heard == 5 {
                    heard += 1;
                    task.event(Event::EngineLate);
                } else if lab.borrow().piece.is_some() {
                    lab.borrow_mut().hear();
                    heard += 1;
                    task.event(Event::SoundPiece);
                } else if silent {
                    task.event(Event::EngineLate);
                } else {
                    panic!("nothing happens after {answers:?}");
                }
            }
        }
    }
    Run { end: task.end(), lab }
}

fn questions(run: &Run) -> Vec<Question> {
    run.lab.borrow().answers.iter().map(|answer| answer.0).collect()
}

/// The seconds that belong into the file, from what the engine and the microphones gave.
fn pieces(lab: &Lab, seconds: usize) -> Vec<u8> {
    let sound = Rate::Thirty.sound_bytes() as usize;
    let mut bytes = Vec::new();
    for second in 0..seconds {
        bytes.extend_from_slice(&lab.sound[second * sound..][..sound]);
        for picture in &lab.pictures[second * PICTURES as usize..][..PICTURES as usize] {
            let stored = StoredLength::of(picture.len() as u32).unwrap();
            let start = bytes.len();
            bytes.extend_from_slice(picture);
            bytes.resize(start + stored.bytes() as usize, 0);
            bytes[start..][..4].copy_from_slice(&stored.prefix());
        }
    }
    bytes
}

#[test]
fn a_clip_without_indexes_is_the_header_and_each_second_in_turn() {
    let run = run(Indexes::None, 3 * PICTURES, |_| {});
    let lab = run.lab.borrow();
    let mut bytes = vec![0; HEADER_BYTES];
    let mut header = Header::new((&mut bytes[..]).try_into().unwrap(), Format::new(Size::Hd, Rate::Thirty).unwrap(), u32::MAX, Indexes::None);
    for picture in &lab.pictures {
        header.picture(StoredLength::of(picture.len() as u32).unwrap()).unwrap();
    }
    header.finish(CREATED, &SETS, &TAGS).unwrap();
    assert_eq!(lab.pictures.len(), 90);
    assert!(lab.file[..HEADER_BYTES] == bytes[..], "the header differs");
    assert!(lab.file[HEADER_BYTES..] == pieces(&lab, 3)[..], "the data differs");
    assert!(lab.closed && !lab.dropped);
    assert_eq!(lab.converter, [Converter::Record(sound::Speed::Recording), Converter::Rest]);
}

#[test]
fn each_question_gets_one_answer_in_its_turn() {
    let run = run(Indexes::None, PICTURES, |_| {});
    let expected: Vec<_> = [Question::Open, Question::Start].into_iter().chain([Question::Picture; 30]).chain([Question::Stop, Question::Close]).collect();
    assert_eq!(questions(&run), expected);
    assert!(run.lab.borrow().answers.iter().all(|answer| answer.1 == Status::DONE));
}

#[test]
fn a_clip_with_indexes_has_its_name_before_its_end() {
    let run = run(SAFE_FROM_CUTS, 2 * PICTURES, |_| {});
    let lab = run.lab.borrow();
    assert!(lab.closed && lab.named == lab.file.len());
    let first: &[u8; FIRST_DATA_BYTES] = lab.file[HEADER_BYTES..][..FIRST_DATA_BYTES].try_into().unwrap();
    assert_eq!(first[..], lab.sound[..FIRST_DATA_BYTES], "the sector with the length covered the first sound");
    assert!(pieces(&lab, 2)[Rate::Thirty.sound_bytes() as usize..].starts_with(&lab.file[HEADER_BYTES + Rate::Thirty.sound_bytes() as usize..][..1000]));
}

#[test]
fn every_card_fault_ends_the_clip_with_all_questions_answered() {
    for (outcome, end, status) in [
        (CardOutcome::Failed, End::WriteFailed, Status::CARD_FAULT),
        (CardOutcome::Out, End::CardOut, Status::CARD_FAULT),
        (CardOutcome::Full, End::CardFull, Status::FULL),
    ] {
        let cards = run(SAFE_FROM_CUTS, 2 * PICTURES, |_| {}).lab.borrow().cards;
        for from in 1..cards {
            let run = run(SAFE_FROM_CUTS, 2 * PICTURES, |lab| lab.card_fault = Some((from, outcome)));
            let answers = run.lab.borrow().answers.clone();
            let reported = answers.iter().map(|answer| answer.1).find(|&status| status != Status::DONE);
            assert_eq!(answers.last().map(|answer| answer.0), Some(Question::Close), "from {from}");
            assert_eq!((run.end, reported), (end, Some(status)), "from {from}");
            let lab = run.lab.borrow();
            assert!(lab.closed || lab.dropped);
        }
    }
}

#[test]
fn the_stop_is_answered_when_a_slow_card_has_every_second() {
    let run = run(Indexes::None, 3 * PICTURES, |lab| lab.slow_card = true);
    let lab = run.lab.borrow();
    assert_eq!(run.end, End::Button);
    assert!(lab.file[HEADER_BYTES..] == pieces(&lab, 3)[..], "the data differs");
}

#[test]
fn a_silent_engine_ends_the_clip_and_leaves_no_file() {
    let run = run(SAFE_FROM_CUTS, 2 * PICTURES, |lab| lab.engine_dead = true);
    let lab = run.lab.borrow();
    assert_eq!((run.end, lab.dropped), (End::EngineSilent, true));
    assert_eq!(lab.answers.last().map(|answer| answer.0), Some(Question::Close));
    assert_eq!(lab.converter.last(), Some(&Converter::Rest));
}

#[test]
fn notices_that_nobody_waits_for_end_nothing() {
    const CODED: u32 = 1 << 12;
    const FINISHED: u32 = 1 << 13 | 1 << 15;
    for (coded, finished) in [(CODED, 0), (0, CODED), (0, FINISHED), (CODED | FINISHED, CODED | FINISHED)] {
        let run = run(Indexes::None, 2 * PICTURES, |lab| (lab.late_when_coded, lab.late_when_finished) = (coded, finished));
        let lab = run.lab.borrow();
        assert_eq!(run.end, End::Button, "{coded:#x} {finished:#x}");
        assert!(lab.closed && lab.file[HEADER_BYTES..] == pieces(&lab, 2)[..], "{coded:#x} {finished:#x}");
    }
}
