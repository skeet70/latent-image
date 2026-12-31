//! `movie-task-compare MEMORY ELF SEED [CHECK=COUNT ...]`: our file task and stock's get the same requests, and the devices
//! give them the same pictures and sound. Compared are the answers, the engine's registers and the finished file.
//! `clip` has the pictures and sound of the clip that `XM1_CLIP` names, and stock's file has to have that clip's pieces.
//! `format` has any format, banks, picture sizes and seconds.
use std::collections::{BTreeMap, VecDeque};
use std::process::ExitCode;
use std::sync::LazyLock;

use stock_compare::{Case, PlacedCheck, Random, Requests, Stock};

const HEADER_BYTES: usize = 0xf_85c0;
const PICTURES: usize = 30;
/// Of a second at 30 or 60 pictures.
const SOUND_BYTES: usize = 192_192;

/// What the devices give: each picture as the engine codes it, and each second's sound.
struct Film {
    size: u32,
    rate: usize,
    bank_bytes: usize,
    /// The picture that is started behind the end: whether the engine still codes it.
    codes_behind_the_end: bool,
    sets: Vec<u8>,
    pictures: Vec<Vec<u8>>,
    /// All of one length.
    sounds: Vec<Vec<u8>>,
    /// The four tag parts of the close request. The last one may be missing.
    tags: Vec<u8>,
    has_last_part: bool,
    thumbnail: Vec<u8>,
    /// Pictures, and what the screen is told: 0 as asked, 1 card full.
    limit: u32,
    told: u32,
}
impl Film { fn sound_bytes(&self) -> usize { self.sounds[0].len() } }
struct Clip { sets: Vec<u8>, pictures: Vec<Vec<u8>>, sounds: Vec<Vec<u8>>, data: Vec<u8> }
static CLIP: LazyLock<Clip> = LazyLock::new(|| {
    let file = std::fs::read(std::env::var("XM1_CLIP").expect("XM1_CLIP names a clip of stock's")).expect("the clip is readable");
    let find = |tag: &[u8]| file.windows(tag.len()).position(|window| window == tag).unwrap() + tag.len();
    let word = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let (configuration, sizes) = (find(b"avcC"), find(b"stsz") + 8);
    let sets = [&[0, 0, 0, 1][..], &file[configuration + 8..configuration + 36], &[0, 0, 0, 1], &file[configuration + 39..configuration + 43]].concat();
    let (mut at, mut pictures, mut sounds) = (HEADER_BYTES, Vec::new(), Vec::new());
    for index in 0..word(sizes) {
        if index % PICTURES == 0 {
            sounds.push(file[at..at + SOUND_BYTES].to_vec());
            at += SOUND_BYTES;
        }
        let stored = &file[at..at + word(sizes + 4 + 4 * index)];
        let coded = stored.iter().rposition(|&byte| byte != 0).unwrap() + 1;
        pictures.push([&[0, 0, 0, 1], &stored[4..coded]].concat());
        at += stored.len();
    }
    Clip { sets, pictures, sounds, data: file[HEADER_BYTES..].to_vec() }
});

/// `Stock::call` starts here.
const STACK_TOP: u32 = 0x701f_0000;
/// Task 29's.
const STACK_BYTES: u32 = 3072;
/// Stock's writer takes up to 1,236. The rest is for the services that a stand-in answers here.
const MOST_STACK: u32 = 1536;

const NOTES: u32 = 0x7001_0000;
const MESSAGE: u32 = 0x7003_0000;
const REQUEST: u32 = 0x7003_1000;
const TAG_PARTS: u32 = 0x7004_0000;
const TAG_PART_BYTES: u32 = 0x400;
const THUMBNAIL: u32 = 0x7007_0000;
const ANSWERS: [(&str, u32); 5] = [("open", 0x7005_0000), ("start", 0x7005_0010), ("picture", 0x7005_0020), ("stop", 0x7005_0030), ("close", 0x7005_0040)];
/// Stock's readers find the configuration here. The copy has it in the cached view alone.
const CONFIGURATION_PLACE: u32 = 0x0096_ca50;
const CONFIGURATION: u32 = 0x01ac_d800;

const POST: u32 = 0x6e_2b80;
const ENTER: u32 = 0x6e_27ac;
const ATTACH: u32 = 0x64_e918;
const COPY: u32 = 0x11d_7ef8;
const CREATE: u32 = 0x71_c648;
const WRITE: u32 = 0x71_c75c;
const SEEK: u32 = 0x71_c8d8;
const CLOSE: u32 = 0x71_c7bc;
const DROP: u32 = 0x71_c938;
const CODE_THUMBNAIL: u32 = 0x11d_aab8;
const SOUND_START: u32 = 0x6e_c570;
const SOUND_STOP: u32 = 0x6e_c630;
const SOUND_BUFFER: u32 = 0x6e_c694;
/// Each with the number of its arguments.
const NOTED: [(u32, u32); 12] = [
    (POST, 5), (ATTACH, 3), (CREATE, 3), (WRITE, 4), (SEEK, 5), (CLOSE, 2), (DROP, 2), (CODE_THUMBNAIL, 3), (SOUND_START, 4), (SOUND_STOP, 1), (SOUND_BUFFER, 3), (ENTER, 1),
];
/// They answer 0, and what they do shows elsewhere or not at all.
const SILENT: [u32; 25] = [
    0x64_eb20, 0x69_b328, 0x69_b7a4, 0x72_3ffc, 0x72_3ce8, 0x04_2634, 0x66_9a8c, 0x66_9b18, 0x6f_ae80, 0x72_6c74, 0x6e_2c70, 0x72_35d8, 0x72_36b0, 0x64_a65c, 0x64_bd1c,
    0x64_bf40, 0x64_c1cc, 0x64_c4e0, 0xed_5d38, 0xd9_9138, 0x70_fbfc, 0x6e_c520, 0x6e_c554, 0x71_ce84, 0x6e_2808,
];

const ENGINE: u32 = 0xfff6_0000;
/// Stock's table: line, priority and kind of each source.
const INTERRUPTS: u32 = 0x007c_9124;
const ENGINE_LINE: u32 = 0x4b;
const SOUND_LINE: u32 = 0x5c;
const COMMAND: u32 = ENGINE + 0xc00;
const NOTICES: u32 = ENGINE + 0xc24;
const TIMER: u32 = 0xfff9_1000;
const CHANNEL: u32 = 0xfff0_2040;
const GENERATOR: u32 = 0xfff8_8040;
/// The second follows it: stock copies a picture that goes from the first to the second in one piece.
const FIRST_BANK: u32 = 0x4693_d200;
const BANK_CONTROL: u32 = ENGINE + 0x4a4;
const SECOND_IN_USE: u32 = 1 << 5;

fn note(machine: &Stock, words: &[u32]) {
    let used = machine.words(NOTES, 1)[0];
    machine.write_words(NOTES + 4 + 4 * used, words);
    machine.write_words(NOTES, &[used + words.len() as u32]);
}
fn noted<const INDEX: usize>(machine: &Stock) -> u32 {
    let (function, count) = NOTED[INDEX];
    let mut words = [function, 0, 0, 0, 0, 0];
    for index in 0..count { words[1 + index as usize] = machine.argument(index); }
    note(machine, &words);
    0
}
fn answered<const INDEX: usize>(machine: &Stock) -> u32 {
    note(machine, &[ANSWERS[INDEX].1, machine.argument(0), 0, 0, 0, 0]);
    0
}

fn prepare(machine: &mut Stock) {
    for page in [ENGINE, 0xfffa_0000, 0xfff8_8000, 0xfff9_8000, 0xfff0_2000, TIMER] { machine.add_devices(page); }
    for (base, bytes) in [(0x0600_0000, 0x0a00_0000), (0x1000_0000, 0x1000_0000)] { machine.add_memory(base, bytes); }
    machine.count_readings(TIMER);
    machine.hold_bits(GENERATOR, 1 << 24);
    machine.set_register(TIMER + 4, 1000);
    // Enabled and not busy.
    machine.set_register(CHANNEL + 0x24, 1 << 2);
    machine.write_words(NOTES, &[0]);
    machine.write_words(CONFIGURATION_PLACE, &[CONFIGURATION]);
    for function in SILENT { machine.stand_in(function, |_| 0); }
    machine.stand_in(NOTED[0].0, noted::<0>);
    machine.stand_in(NOTED[1].0, noted::<1>);
    machine.stand_in(NOTED[3].0, noted::<3>);
    machine.stand_in(NOTED[4].0, noted::<4>);
    machine.stand_in(NOTED[5].0, noted::<5>);
    machine.stand_in(NOTED[6].0, noted::<6>);
    machine.stand_in(NOTED[7].0, noted::<7>);
    machine.stand_in(NOTED[8].0, noted::<8>);
    machine.stand_in(NOTED[9].0, noted::<9>);
    machine.stand_in(NOTED[10].0, noted::<10>);
    // The machine's words, as the general code leaves them.
    machine.stand_in(ENTER, |machine| {
        let [this, list, _, limit, state, codes, states, data] = std::array::from_fn(|index| machine.argument(index as u32));
        machine.write_words(this, &[list, 0, limit, state, codes, states, 0, data]);
        note(machine, &[ENTER, this, 0, 0, 0, 0]);
        0
    });
    machine.stand_in(CREATE, |machine| {
        if machine.argument(0) == WAITED_FOR[0] { machine.write_words(0x014d_dc40, &[FILE, 0, 0, 0, 0]); }
        noted::<2>(machine)
    });
    machine.stand_in(0x64_d29c, |machine| {
        machine.write_words(machine.argument(1), &[1; 7]);
        0
    });
    machine.stand_in(0x6b_2014, |machine| {
        machine.write_words(machine.argument(1), &[0xc1d2_e3f4]);
        0
    });
    machine.stand_in(COPY, |machine| {
        let [to, from, bytes, zeros] = std::array::from_fn(|index| machine.argument(index as u32));
        machine.write(to, &[machine.bytes(from, bytes as usize), vec![0; zeros as usize]].concat());
        bytes + zeros
    });
    machine.stand_in(ANSWERS[0].1, answered::<0>);
    machine.stand_in(ANSWERS[1].1, answered::<1>);
    machine.stand_in(ANSWERS[2].1, answered::<2>);
    machine.stand_in(ANSWERS[3].1, answered::<3>);
    machine.stand_in(ANSWERS[4].1, answered::<4>);
}

/// Stock waits for these four of its callbacks, so what they do is there when the call returns: the file's handle and no error.
const WAITED_FOR: [u32; 4] = [0x11d_8794, 0x11d_8758, 0x11d_8748, 0x11d_8738];
const FILE: u32 = 0x77;

enum Later { Call(u32, Vec<u32>), Engine(u32) }

struct Side<'a> {
    film: &'a Film,
    is_stock: bool,
    machine: &'a Stock,
    this: u32,
    messages: VecDeque<[u32; 4]>,
    later: VecDeque<Later>,
    handlers: BTreeMap<u32, u32>,
    answers: Vec<(&'static str, u32)>,
    engine: Vec<Vec<u32>>,
    notices: u32,
    file: Vec<u8>,
    place: usize,
    closed: bool,
    bank: usize,
    offset: usize,
    free: [bool; 2],
    coded: usize,
    finishing: bool,
    finished: bool,
    buffers: usize,
    piece: Option<(u32, u32)>,
    heard: usize,
}

impl<'a> Side<'a> {
    fn new(machine: &'a Stock, is_stock: bool, film: &'a Film) -> Self {
        Self { film, is_stock, machine, this: 0, messages: VecDeque::new(), later: VecDeque::new(), handlers: BTreeMap::new(), answers: Vec::new(), engine: Vec::new(), notices: 0, file: Vec::new(), place: 0,
            closed: false, bank: 0, offset: 0, free: [false; 2], coded: 0, finishing: false, finished: false, buffers: 0, piece: None, heard: 0 }
    }

    fn call(&mut self, function: u32, arguments: &[u32]) -> u32 {
        const UNTOUCHED: u8 = 0xa5;
        self.machine.write(STACK_TOP - STACK_BYTES, &[UNTOUCHED; STACK_BYTES as usize]);
        let result = self.machine.call(function, arguments).unwrap_or_else(|fault| panic!("{function:#x}: {}", fault.0));
        let stack = self.machine.bytes(STACK_TOP - STACK_BYTES, STACK_BYTES as usize);
        let used = STACK_BYTES - stack.iter().position(|&byte| byte != UNTOUCHED).map_or(STACK_BYTES, |at| at as u32);
        assert!(used <= MOST_STACK, "{function:#x} takes {used} bytes of stack");
        self.look();
        result
    }

    /// What the call asked the devices, the card and the machine's queue for.
    fn look(&mut self) {
        for write in self.machine.take_writes() {
            match write.address {
                ENGINE..=0xfff6_0fff => {
                    // Stock clears one notice at a time, ours all that it takes.
                    let bits = if write.address == NOTICES { (0..32).map(|bit| write.value & 1 << bit).filter(|&bit| bit != 0).collect() } else { vec![write.value] };
                    self.engine.extend(bits.into_iter().map(|value| vec![write.address, value]));
                    if write.address == NOTICES { self.notices &= !write.value; }
                    if write.address == BANK_CONTROL {
                        for bank in 0..2 { self.free[bank] |= write.value & 4 << bank != 0; }
                        self.show_position();
                    }
                    if write.address == COMMAND && write.value & 0xa000 != 0 { self.later.push_back(Later::Engine(write.value)); }
                }
                address if address == CHANNEL + 0x28 && write.value == 1 => self.piece = Some((self.machine.register(CHANNEL + 4), self.machine.register(CHANNEL + 8))),
                _ => {}
            }
        }
        let count = self.machine.words(NOTES, 1)[0] as usize;
        let notes = self.machine.words(NOTES + 4, count);
        self.machine.write_words(NOTES, &[0]);
        for note in notes.chunks(6) {
            let &[function, a, b, c, d, e] = note else { unreachable!() };
            match function {
                ENTER => self.this = a,
                POST if a == self.this => self.messages.push_back([b, c, d, e]),
                POST => {}
                ATTACH => { self.handlers.insert(self.machine.words(INTERRUPTS + 12 * a, 1)[0], b); }
                CREATE | SEEK | CLOSE if self.is_stock => {
                    assert!(WAITED_FOR.contains(&a));
                    if function == SEEK { self.place = c as usize; }
                    self.closed |= function == CLOSE;
                }
                CREATE => self.later.push_back(Later::Call(a, vec![0, FILE])),
                WRITE => {
                    assert_eq!(b, FILE);
                    let bytes = self.machine.bytes(d, c as usize);
                    self.file.resize(self.file.len().max(self.place + bytes.len()), 0);
                    self.file[self.place..][..bytes.len()].copy_from_slice(&bytes);
                    self.place += bytes.len();
                    self.later.push_back(Later::Call(a, vec![0, c]));
                }
                SEEK => {
                    self.place = c as usize;
                    self.later.push_back(Later::Call(a, vec![0, c]));
                }
                CLOSE => {
                    self.closed = true;
                    self.later.push_back(Later::Call(a, vec![0, 0]));
                }
                CODE_THUMBNAIL => self.later.push_back(Later::Call(c, vec![0])),
                // Stock's sound task answers through the writer's function: 0 runs, 3 stopped.
                SOUND_START => self.later.push_back(Later::Call(d, vec![0])),
                SOUND_STOP => self.later.push_back(Later::Call(0x11d_a768, vec![3])),
                SOUND_BUFFER => {
                    if let Some(sound) = self.film.sounds.get(self.buffers) { self.machine.write(a, &sound[..b as usize]); }
                    self.buffers += 1;
                }
                _ => {
                    let (name, _) = ANSWERS.iter().find(|answer| answer.1 == function).unwrap_or_else(|| panic!("{note:x?}"));
                    self.answers.push((name, a));
                }
            }
        }
    }

    fn receive(&mut self, message: [u32; 4]) {
        let machine = self.machine;
        machine.write_words(MESSAGE, &message);
        machine.write_words(self.this + 0x18, &[MESSAGE]);
        let [state, codes, states] = machine.words(self.this + 12, 3)[..] else { unreachable!() };
        let event = self.call(0x6e_2834, &[MESSAGE, codes]);
        let reactions = machine.words(states + 4 * state, 1)[0];
        self.call(0x6e_28ac, &[self.this, event, reactions]);
    }

    fn engine_answers(&mut self, command: u32) {
        let machine = self.machine;
        // It clears itself.
        machine.set_register(COMMAND, 0);
        let codes = command & 0x8000 != 0;
        if !codes && self.film.codes_behind_the_end && !self.finishing {
            self.finishing = true;
            self.later.push_back(Later::Engine(command));
            return;
        }
        if codes && self.finished { return; }
        if codes {
            let picture = &self.film.pictures[self.coded.min(self.film.pictures.len() - 1)];
            let bytes = if self.coded == 0 { [&self.film.sets[..], picture].concat() } else { picture.clone() };
            machine.set_register(ENGINE + 0xd88, 8 * bytes.len() as u32 & 0xffff);
            machine.set_register(ENGINE + 0xd8c, 8 * bytes.len() as u32 >> 16);
            self.coded += 1;
            self.notices |= 1 << 12;
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                assert!(self.free[self.bank], "the engine fills a bank that was not given back");
                let (now, later) = rest.split_at(rest.len().min(self.film.bank_bytes - self.offset));
                machine.write(FIRST_BANK + (self.bank * self.film.bank_bytes + self.offset) as u32, now);
                self.offset += now.len();
                rest = later;
                if self.offset == self.film.bank_bytes {
                    self.free[self.bank] = false;
                    self.notices |= 1 << (9 + self.bank);
                    (self.bank, self.offset) = (1 - self.bank, 0);
                }
            }
            self.show_position();
        } else {
            self.finished = true;
            self.notices |= 1 << 15;
        }
        // The line stays up until all are cleared.
        for _ in 0..4 {
            machine.set_register(NOTICES, self.notices);
            if self.notices == 0 { return; }
            self.call(self.handlers[&ENGINE_LINE], &[]);
        }
        panic!("a notice stays");
    }

    fn show_position(&self) {
        let control = self.machine.register(BANK_CONTROL) & !SECOND_IN_USE;
        self.machine.set_register(BANK_CONTROL, if self.bank == 1 { control | SECOND_IN_USE } else { control });
        self.machine.set_register(ENGINE + 0x4ac, self.offset as u32);
    }

    fn sound_piece(&mut self) {
        let Some((at, bytes)) = self.piece.take() else { return };
        let sound: Vec<u8> = (self.heard..self.heard + bytes as usize).map(|index| self.film.sounds.get(index / self.film.sound_bytes()).map_or(0, |second| second[index % self.film.sound_bytes()])).collect();
        self.machine.write(at, &sound);
        self.heard += bytes as usize;
        if self.machine.register(CHANNEL + 0x2c) & 1 << 28 != 0 {
            self.piece = Some((self.machine.register(CHANNEL + 0x10), self.machine.register(CHANNEL + 0x14)));
        }
        self.call(self.handlers[&SOUND_LINE], &[]);
        if self.machine.register(0xfffa_0008) & 1 << 16 == 0 { self.piece = None; }
    }

    /// Until nothing is under way but the sound.
    fn settle(&mut self) {
        loop {
            if let Some(message) = self.messages.pop_front() {
                self.receive(message);
            } else if let Some(later) = self.later.pop_front() {
                match later {
                    Later::Call(function, arguments) => { self.call(function, &arguments); }
                    Later::Engine(command) => self.engine_answers(command),
                }
            } else {
                return;
            }
        }
    }

    /// Time goes on until this question has its answer.
    fn until(&mut self, count: usize) {
        self.settle();
        for _ in 0..200 {
            if self.answers.len() >= count { return; }
            assert!(self.piece.is_some(), "no answer after {:?}", self.answers.last());
            self.sound_piece();
            self.settle();
        }
        panic!("no answer after {} and {:?}", self.answers.len(), self.answers.last());
    }

    fn ask(&mut self, entry: u32, request: &[u32]) {
        self.machine.write_words(REQUEST, request);
        self.call(entry, &[REQUEST]);
    }

    fn record(&mut self) {
        let pictures = self.film.pictures.len();
        let answer = |name: &str| ANSWERS.iter().find(|answer| answer.0 == name).unwrap().1;
        let bank_bytes = self.film.bank_bytes as u32;
        self.machine.write(TAG_PARTS, &self.film.tags);
        self.machine.write(THUMBNAIL, &self.film.thumbnail);
        let mut open = vec![0, self.film.size, self.film.rate as u32, self.film.sound_bytes() as u32 / 4, 2, FIRST_BANK, bank_bytes, FIRST_BANK + bank_bytes, bank_bytes, 0x4733_7200, 0x1857_a8e0, 0x1f8b_dfc0, 1 << 20, 0x4733_5200, 0x1000, 0x4733_6200, 0x1000];
        open.push(answer("open"));
        self.machine.write_words(REQUEST, &open);
        self.call(0x11d_886c, &[1, REQUEST]);
        self.until(1);
        self.call(0x11d_8900, &[]);
        self.settle();
        let mut start = vec![0; 84];
        start[0] = answer("start");
        start[2] = 0x4363_8000;
        start[46] = THUMBNAIL;
        start[49] = self.film.thumbnail.len() as u32;
        self.ask(0x11d_8938, &start);
        self.until(2);
        for index in 0..pictures {
            let references = [0x46b3_d200, 0x46f3_9200];
            let latest = if index == 0 { 0 } else { references[(index + 1) % 2] };
            self.ask(0x11d_8a38, &[latest, 0x4100_0000 + 0x40_0000 * (index as u32 % 5), references[index % 2], index as u32 + 1, answer("picture")]);
            self.until(3 + index);
            // 20 pieces are a second and two hundredths.
            while self.piece.is_some() && self.heard * self.film.rate < (index + 1) * self.film.sound_bytes() { self.sound_piece(); self.settle(); }
        }
        self.ask(0x11d_8b28, &[answer("stop"), 0, 0]);
        self.until(3 + pictures);
        let parts: [u32; 4] = std::array::from_fn(|part| TAG_PARTS + TAG_PART_BYTES * part as u32);
        self.ask(0x11d_8b78, &[parts[0], parts[1], parts[2], if self.film.has_last_part { parts[3] } else { 0 }, 0, answer("close")]);
        self.until(4 + pictures);
        self.settle();
    }
}

/// One word for each 4 KiB, for files too long to print.
fn digest(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks(4096).map(|chunk| chunk.iter().fold(0x811c_9dc5u32, |hash, &byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))).collect()
}

fn record<'a>(film: &'a Film, stock: &'a Stock, owned: &'a Stock) -> [Side<'a>; 2] {
    [(stock, true), (owned, false)].map(|(machine, is_stock)| {
        let mut side = Side::new(machine, is_stock, film);
        machine.set_register(BANK_CONTROL, 0);
        side.show_position();
        let clips = machine.words(ENDED + 4, 1)[0];
        machine.write_words(LAST_PICTURE, &[film.limit]);
        side.record();
        assert!(is_stock || machine.words(ENDED, 2) == [film.told, clips + 1], "the screen is told {:?}", machine.words(ENDED, 2));
        side
    })
}

/// Our words for the screen: ended as asked, and once more.
const ENDED: u32 = 0x006e_b120;
/// The recording task's: the picture after which the clip ends.
const LAST_PICTURE: u32 = 0x0157_bdf0 + 0x81d8;

fn requests(side: Side) -> Requests {
    let answers = side.answers.iter().map(|(name, status)| vec![name.len() as u32, *status]);
    let file = vec![vec![side.file.len() as u32, side.closed.into()], digest(&side.file)];
    // Ours gives a bank back when the picture is copied, stock's when the next one has started.
    let (banks, engine): (Vec<_>, Vec<_>) = side.engine.into_iter().partition(|write| write[0] == BANK_CONTROL);
    answers.chain(engine).chain(banks).chain(file).collect()
}

fn bytes(random: &mut Random, count: u32) -> Vec<u8> { (0..count).map(|_| random.below(256) as u8).collect() }

fn clip(random: &mut Random, stock: &Stock, owned: &Stock) -> Case<()> {
    let seconds = random.within(1, CLIP.sounds.len() as u32 + 1) as usize;
    let film = Film {
        size: 3,
        rate: PICTURES,
        bank_bytes: 1 << 20,
        codes_behind_the_end: random.within(0, 2) == 1,
        sets: CLIP.sets.clone(),
        pictures: CLIP.pictures[..seconds * PICTURES].to_vec(),
        limit: (seconds * PICTURES) as u32,
        told: 1,
        sounds: CLIP.sounds[..seconds].to_vec(),
        tags: bytes(random, 4 * TAG_PART_BYTES),
        has_last_part: random.within(0, 2) == 1,
        thumbnail: { let count = random.within(100, 9000); bytes(random, count) },
    };
    let sides = record(&film, stock, owned);
    let pieces = sides[0].file.len() - HEADER_BYTES;
    assert!(sides[0].file[HEADER_BYTES..] == CLIP.data[..pieces], "stock's side does not give the recorded clip");
    let [theirs, ours] = sides.map(requests);
    Case { input: format!("{seconds} seconds"), owned: Ok(ours), stock: Ok(theirs) }
}

fn format(random: &mut Random, stock: &Stock, owned: &Stock) -> Case<()> {
    let (size, rate) = [(3, 60), (3, 30), (3, 24), (2, 60), (2, 30), (2, 24), (0, 30)][random.within(0, 7) as usize];
    // The recording task stops at the end of a second.
    let count = random.within(1, 4) * rate as u32;
    let sound_bytes = if rate == 24 { 192_000 } else { SOUND_BYTES };
    let largest = [40, 3000, 60_000][random.within(0, 3) as usize];
    let picture = |index: u32, bytes: u32| -> Vec<u8> {
        let kind = if index as usize * 2 % rate == 0 { 0x65 } else { 0x41 };
        [0, 0, 0, 1, kind].into_iter().chain((0..bytes).map(|at| ((at / 7 + index) % 255 + 1) as u8)).collect()
    };
    let film = Film {
        size,
        rate,
        bank_bytes: 0x100 * random.within(0x200, 0x1001) as usize,
        codes_behind_the_end: random.within(0, 2) == 1,
        sets: CLIP.sets.clone(),
        limit: count + rate as u32,
        told: 0,
        pictures: (0..count).map(|index| picture(index, random.within(1, largest))).collect(),
        sounds: (0..count.div_ceil(rate as u32)).map(|second| (0..sound_bytes).map(|at| (at as u32 / 5 + 31 * second) as u8).collect()).collect(),
        tags: bytes(random, 4 * TAG_PART_BYTES),
        has_last_part: random.within(0, 2) == 1,
        thumbnail: { let count = random.within(100, 9000); bytes(random, count) },
    };
    let sides = record(&film, stock, owned);
    let [theirs, ours] = sides.map(requests);
    Case { input: format!("size {size}, {rate} a second, {count} pictures up to {largest}, banks {:#x}", film.bank_bytes), owned: Ok(ours), stock: Ok(theirs) }
}

const CHECKS: [PlacedCheck<()>; 2] = [("clip", clip, 5), ("format", format, 20)];

fn main() -> ExitCode { stock_compare::run_placed(&CHECKS, prepare) }
