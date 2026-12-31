//! `face-search-compare MEMORY SEED [CHECK=COUNT ...]`: stock's search for faces and the owned one, with the same hits from the block.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::process::ExitCode;

use stock_compare::{Check, Random, Requests, Stock};
use xm1_face_search::aim::{Held, Quiet};
use xm1_face_search::answer;
use xm1_face_search::areas::{Purpose, Query, Rectangle};
use xm1_face_search::block::{Device, Register, Search};
use xm1_face_search::hit::Angle;
use xm1_face_search::session::{Camera, Request, Session};
use xm1_face_search::settings::{Classifiers, Item, Settings};
use xm1_face_search::Pair;

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 3] = [("live", live_check, 150), ("still", still_check, 100), ("settings", settings_check, 150)];

const BLOCK: u32 = 0xfff1_4000;
/// No device of the camera: the answers to completions.
const ANSWERS: u32 = 0xfff7_0000;
const COMPLETION: u32 = 0x03f0_0000;
const NOW: u32 = 0x03f0_0100;
const TIMER: u32 = 0x03f0_0104;
const HOLD: u32 = 0x0089_f7e8;
const CONFIGURATION: u32 = 0x41ac_d800;
const CONFIGURATION_BYTES: usize = 0x1_0000;
const SPACE: u32 = 0x03f0_1000;

/// Stock's state and the tables it changes.
const STATE: [(u32, usize); 6] =
    [(0x0106_5740, 0xaf0), (0x0106_f324, 4), (0x0106_f350, 8), (0x0106_f398, 4), (0x0107_1b40, 0x68), (0x014d_85f0, 0x5560)];
const COMMON: (u32, usize) = (0x4171_6304, 0x2e0);

thread_local! {
    static KEPT: OnceCell<Vec<Vec<u8>>> = const { OnceCell::new() };
    static CONFIGURED: OnceCell<Vec<u8>> = const { OnceCell::new() };
}

fn prepare(stock: &mut Stock) {
    for page in [BLOCK, ANSWERS] {
        stock.add_devices(page);
    }
    KEPT.with(|kept| {
        let _ = kept.set(STATE.iter().map(|&(address, count)| stock.bytes(address, count)).collect());
    });
    CONFIGURED.with(|configured| {
        let _ = configured.set(stock.bytes(CONFIGURATION & 0x3ff_ffff, CONFIGURATION_BYTES));
    });
    stock.log_calls(COMPLETION, ANSWERS);
    stock.write_words(0x0072_57a8, &[0xe59f_1008, 0xe591_1000, 0xe580_1000, 0xe12f_ff1e, NOW]);
    stock.write_words(0x0072_57e0, &[0xe59f_1010, 0xe591_1000, 0xe041_0000, 0xe080_0100, 0xe1a0_0080, 0xe12f_ff1e, NOW]);
    stock.write_words(0x0069_b328, &[0xe59f_0004, 0xe590_0000, 0xe12f_ff1e, TIMER]);
    // The critical section, the barrier, the classifiers, the clock, the interrupt, the timer's end, the names' lock, the queue.
    for call in [0x0072_35d8, 0x0072_36b0, 0x0004_2634, 0x006a_a838, 0x0073_aca4, 0x0064_99d0, 0x0064_9c4c, 0x0064_9ddc, 0x0064_e918, 0x0064_eb20, 0x0069_b7a4, 0x0072_4b68, 0x0072_4c00, 0x0072_503c] {
        stock.answer(call, 0);
    }
    stock.answer(0x0072_5214, 1);
}

/// The block and the camera for the owned side.
#[derive(Default)]
struct Owned {
    registers: BTreeMap<u16, u32>,
    starts: Vec<Vec<u32>>,
    now: u32,
    held: u32,
    timer_fails: bool,
}

/// Without the registers that hold 0 or the hits.
fn snapshot(registers: &BTreeMap<u16, u32>) -> Vec<u32> {
    registers.iter().filter(|(&at, &value)| value != 0 && !(0x600..0x700).contains(&at)).flat_map(|(&at, &value)| [at.into(), value]).collect()
}

const START: u16 = 0x004;

impl Device for Owned {
    fn read(&mut self, register: Register) -> u32 {
        self.registers.get(&register.0).copied().unwrap_or(0)
    }

    fn write(&mut self, register: Register, value: u32) {
        self.registers.insert(register.0, value);
        if register.0 == START {
            self.starts.push(snapshot(&self.registers));
        }
    }

    fn clear(&mut self, register: Register, bit: u32) -> bool {
        self.read(register) & bit == 0
    }

    fn settle_memory(&mut self) {}
}

impl Quiet for Owned {
    fn start(&mut self, _: u8) -> bool {
        !self.timer_fails
    }

    fn stop(&mut self) {}
}

impl Camera for Owned {
    fn ticks(&mut self) -> u32 {
        self.now
    }

    fn held(&mut self) -> Held {
        match self.held {
            1 => Angle::new(0),
            2 => Angle::new(9),
            3 => Angle::new(6),
            4 => Angle::new(3),
            _ => None,
        }
    }

    fn load(&mut self, _: Classifiers) -> bool {
        true
    }

    fn open_clock(&mut self) -> bool {
        true
    }

    fn close_clock(&mut self) {}
    fn attach_interrupt(&mut self) {}
    fn detach_interrupt(&mut self) {}
}

/// Stock's side: its registers and its searches.
struct Theirs<'a> {
    stock: &'a Stock,
    registers: BTreeMap<u16, u32>,
    starts: Vec<Vec<u32>>,
}

impl Theirs<'_> {
    fn call(&mut self, function: u32, arguments: &[u32]) -> Result<u32, stock_compare::Fault> {
        let answer = self.stock.call(function, arguments)?;
        for write in self.stock.take_writes().into_iter().filter(|write| write.address & 0xffff_f000 == BLOCK) {
            let at = (write.address - BLOCK) as u16;
            self.registers.insert(at, write.value);
            if at == START {
                self.starts.push(snapshot(&self.registers));
            }
        }
        Ok(answer)
    }
}

#[derive(Clone, Debug)]
enum Step {
    Start { classifiers: u32, front_only: bool },
    Picture { request: [u32; 5], size: Pair, origin: Pair, hits: Vec<[u32; 3]>, more: u32 },
    Cancelled { size: Pair },
    List { purpose: u32, query: [u16; 12] },
    Quiet,
    Held(u32),
    Later(u32),
    Reset,
    Close,
}

struct Face {
    x: i32,
    y: i32,
    size: u32,
    angle: u32,
    side: u32,
}

const HALF: [i32; 10] = [2048, 2690, 3313, 4160, 5338, 6646, 8384, 10635, 13312, 16832];

impl Face {
    fn new(random: &mut Random) -> Self {
        Self { x: random.below(35000) as i32, y: random.below(25000) as i32, size: random.below(10), angle: random.below(12), side: random.below(3) }
    }

    fn step(&mut self, random: &mut Random, restless: u32) {
        let mut near = |value: i32, by: u32| value + random.below(2 * by + 1) as i32 - by as i32;
        self.x = near(self.x, restless);
        self.y = near(self.y, restless);
        if near(0, 6) == 3 {
            self.size = near(self.size as i32, 1).clamp(0, 9) as u32;
        }
        if near(0, 6) == 3 {
            self.angle = near(self.angle as i32, 2).rem_euclid(12) as u32;
        }
        if near(0, 20) == 3 {
            self.side = near(self.side as i32, 1).clamp(0, 2) as u32;
        }
    }

    /// Scores differ, so that no two faces are equal in every key.
    fn words(&self, score: u32) -> [u32; 3] {
        let edge = 2 * HALF[self.size as usize];
        [self.size | self.angle << 8 | self.side << 12 | score << 16, self.x.clamp(0, 408 * 128 - edge) as u32, self.y.clamp(0, 305 * 128 - edge) as u32]
    }
}

const SIZES: [Pair; 3] = [Pair { x: 640, y: 480 }, Pair { x: 640, y: 240 }, Pair { x: 416, y: 312 }];

fn steps(random: &mut Random, still: bool) -> Vec<Step> {
    let mut steps = vec![Step::Held(random.below(6))];
    let mut score = 0;
    for _ in 0..1 + random.below(2) {
        steps.push(Step::Start { classifiers: random.below(3), front_only: random.one_in(4) });
        let size = random.pick(&SIZES);
        let crowd = if random.one_in(4) { 12 } else { 5 };
        let mut faces: Vec<Face> = (0..random.below(crowd)).map(|_| Face::new(random)).collect();
        let restless = random.pick(&[0, 40, 300, 3000]);
        for _ in 0..random.within(5, 60) {
            steps.push(Step::Later(random.pick(&[1, 3, 10, 80])));
            if random.one_in(12) {
                faces = (0..random.below(crowd)).map(|_| Face::new(random)).collect();
            }
            let mut hits: Vec<[u32; 3]> = Vec::new();
            for face in &mut faces {
                face.step(random, restless);
                if !random.one_in(5) {
                    score = (score + 1) % 60;
                    hits.push(face.words(score * 40 + random.below(40)));
                }
            }
            while random.one_in(3) || random.one_in(30) && hits.len() < 14 {
                score = (score + 1) % 60;
                hits.push(Face::new(random).words(score * 40 + random.below(40)));
            }
            let size = if random.one_in(25) { random.pick(&SIZES) } else { size };
            let request = [u32::from(still), u32::from(!random.one_in(4)), 0x4210_0000 + random.below(0x100) * 0x40, random.below(0x1000), random.below(32)];
            steps.push(Step::Picture { request, size, origin: Pair { x: random.below(2) as u16, y: 0 }, hits, more: random.below(8) << 5 });
            // The shown areas, in 16ths of the grid.
            steps.push(Step::List { purpose: Purpose::Enlarged as u32, query: [0, 0, 3264, 2440, 3264, 2440, 0, 0, 3264, 2440, 1, 1] });
            for _ in 0..random.below(3) {
                steps.push(Step::List { purpose: random.below(9), query: query(random) });
            }
            match random.below(40) {
                0 => steps.push(Step::Quiet),
                1 => steps.push(Step::Held(random.below(6))),
                2 => steps.push(Step::Reset),
                3 => steps.push(Step::Cancelled { size }),
                _ => {}
            }
        }
        steps.push(Step::Close);
    }
    steps
}

fn query(random: &mut Random) -> [u16; 12] {
    let mut within = |low, high| random.within(low, high) as u16;
    let size = [within(320, 6000), within(240, 4000)];
    let part = [within(0, 200), within(0, 100), within(100, 4000), within(80, 3000)];
    let visible = if within(0, 3) == 0 { part } else { [0, 0, size[0], size[1]] };
    let enlarged = [within(0, 300), within(0, 200), within(100, 2000), within(80, 1500)];
    let [x, y, width, height] = visible;
    let [left, top, wide, high] = enlarged;
    [x, y, width, height, size[0], size[1], left, top, wide, high, within(320, 6000), within(240, 4000)]
}

fn compare(random: &mut Random, stock: &Stock, steps: Vec<Step>, configuration: Vec<u8>) -> Case {
    let threshold = random.below(256) as u8;
    let timer_fails = random.one_in(8);
    let owned = owned(&steps, &configuration, threshold, timer_fails);
    let theirs = theirs(stock, &steps, &configuration, threshold, timer_fails);
    let (mut owned, mut theirs) = (Ok::<_, String>(owned), theirs);
    let mut input = format!("{} steps", steps.len());
    // Up to the first difference: later ones follow from it.
    if let (Ok(ours), Ok(stock)) = (&mut owned, &mut theirs) {
        if let Some(at) = ours.iter().zip(stock.iter()).position(|(ours, stock)| ours != stock) {
            input = format!("step {at} of {}: {:?}, before it {:?}", steps.len(), steps[at], &steps[at.saturating_sub(2)..at]);
            for side in [ours, stock] {
                *side = vec![side[at].clone()];
            }
            if let (Ok(ours), Ok(stock)) = (&mut owned, &mut theirs) {
                let (one, other) = (ours[0].clone(), stock[0].clone());
                let differs = |from: &[u32], than: &[u32]| from.iter().enumerate().filter(|(at, value)| than.get(*at) != Some(value)).map(|(at, value)| [at as u32, *value]).take(12).flatten().collect::<Vec<_>>();
                *ours = vec![vec![one.len() as u32], differs(&one, &other)];
                *stock = vec![vec![other.len() as u32], differs(&other, &one)];
            }
        }
    }
    Case { input, owned, stock: theirs }
}

fn owned(steps: &[Step], configuration: &[u8], score: u8, timer_fails: bool) -> Requests {
    let mut camera = Owned { now: 50_000, timer_fails, ..Owned::default() };
    let settings = Settings::read(|Item(at)| configuration[usize::from(at)]);
    let mut session = Session::new(settings, &mut camera);
    let status = |result: Result<(), xm1_face_search::session::Refusal>| if result.is_ok() { 0 } else { 0xffff_ff01 };
    steps
        .iter()
        .map(|step| {
            let mut answers = match step {
                Step::Held(held) => {
                    camera.held = *held;
                    vec![]
                }
                Step::Later(ticks) => {
                    camera.now += ticks;
                    vec![]
                }
                Step::Start { classifiers, front_only } => {
                    let classifiers = [Classifiers::First, Classifiers::Second, Classifiers::Third][*classifiers as usize];
                    vec![status(session.start(&mut camera, classifiers, *front_only))]
                }
                Step::Picture { request, size, origin, hits, more } => {
                    let started = session.search(&mut camera, search(request, *size, *origin, score));
                    camera.registers.insert(0x600, hits.len() as u32 | more);
                    for (index, word) in hits.iter().flatten().enumerate() {
                        camera.registers.insert(0x610 + 4 * index as u16, *word);
                    }
                    session.collect(&mut camera);
                    vec![status(started)]
                }
                Step::Cancelled { size } => {
                    let started = session.search(&mut camera, search(&[0, 1, 0x4210_0000, 0, 3], *size, Pair::default(), score));
                    session.cancel(&mut camera);
                    vec![status(started)]
                }
                Step::List { purpose, query } => {
                    let purpose = Purpose::new(*purpose).unwrap();
                    let [x, y, width, height, all, down, left, top, wide, high, cut, cut_down] = *query;
                    let query = Query {
                        visible: Rectangle { corner: Pair { x, y }, extent: Pair { x: width, y: height } },
                        size: Pair { x: all, y: down },
                        enlarged: Rectangle { corner: Pair { x: left, y: top }, extent: Pair { x: wide, y: high } },
                        cut_to: Pair { x: cut, y: cut_down },
                    };
                    let mut bytes = [0; answer::BYTES];
                    match session.list(purpose, &query) {
                        Ok(faces) => {
                            answer::write(&faces, purpose, &mut bytes);
                            words(&bytes)
                        }
                        Err(_) => vec![0xffff_fff5],
                    }
                }
                Step::Quiet => {
                    session.quiet();
                    vec![]
                }
                Step::Reset => vec![status(session.reset(&mut camera))],
                Step::Close => vec![status(session.close(&mut camera))],
            };
            answers.extend(camera.starts.drain(..).flatten());
            if matches!(step, Step::Start { .. } | Step::Close | Step::Cancelled { .. }) {
                answers.extend(snapshot(&camera.registers));
            }
            answers
        })
        .collect()
}

fn search(request: &[u32; 5], size: Pair, origin: Pair, score: u8) -> Request {
    let [still, together, picture, gain, threshold] = *request;
    Request {
        search: Search { picture, origin, size, gain: gain as u16, threshold: threshold as u8 },
        still: still != 0,
        together: together != 0,
        score,
    }
}

fn words(bytes: &[u8]) -> Vec<u32> {
    let used = 4 + usize::from(bytes[0]) * 0x58;
    bytes[..used].chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}

fn theirs(stock: &Stock, steps: &[Step], configuration: &[u8], score: u8, timer_fails: bool) -> Result<Requests, stock_compare::Fault> {
    KEPT.with(|kept| {
        for (&(address, _), bytes) in STATE.iter().zip(kept.get().unwrap()) {
            stock.write(address, bytes);
        }
    });
    stock.write(COMMON.0, &vec![0; COMMON.1]);
    stock.write(0x014d_85f0, &vec![0; 0x5560]);
    stock.write(CONFIGURATION, configuration);
    stock.write_words(NOW, &[50_000, u32::from(timer_fails)]);
    let mut now = 50_000;
    let mut theirs = Theirs { stock, registers: BTreeMap::new(), starts: Vec::new() };
    theirs.call(0x0106_c0c4, &[])?;
    theirs.call(0x0106_5644, &[])?;
    stock.write_words(0x4171_65b8, &[3]);
    let last_answer = || stock.register(ANSWERS);
    let picture = |request: &[u32; 5], size: Pair, origin: Pair| {
        let [still, together, picture, gain, threshold] = *request;
        stock.write_words(SPACE, &[still, together, 0, score.into(), 0, 0]);
        stock.write_words(SPACE + 0x40, &[picture, origin.word(), size.word(), gain | threshold << 16]);
    };
    steps
        .iter()
        .map(|step| {
            let mut answers = match step {
                Step::Held(held) => {
                    stock.write_words(HOLD, &[1, *held]);
                    vec![]
                }
                Step::Later(ticks) => {
                    now += ticks;
                    stock.write_words(NOW, &[now]);
                    vec![]
                }
                Step::Start { classifiers, front_only } => {
                    stock.write_words(SPACE, &[COMPLETION, u32::from(*front_only), 0, *classifiers]);
                    theirs.call(0x0106_d7e0, &[SPACE])?;
                    vec![last_answer()]
                }
                Step::Picture { request, size, origin, hits, more } => {
                    picture(request, *size, *origin);
                    let started = theirs.call(0x0106_636c, &[SPACE, SPACE + 0x40, COMPLETION])?;
                    stock.set_register(BLOCK + 0x600, hits.len() as u32 | more);
                    for (index, word) in hits.iter().flatten().enumerate() {
                        stock.set_register(BLOCK + 0x610 + 4 * index as u32, *word);
                    }
                    theirs.call(0x0106_f124, &[])?;
                    vec![started]
                }
                Step::Cancelled { size } => {
                    picture(&[0, 1, 0x4210_0000, 0, 3], *size, Pair::default());
                    let started = theirs.call(0x0106_636c, &[SPACE, SPACE + 0x40, COMPLETION])?;
                    stock.write_words(SPACE, &[0]);
                    theirs.call(0x0106_d8c8, &[SPACE])?;
                    vec![started]
                }
                Step::List { purpose, query } => {
                    stock.write_halves(SPACE, query);
                    stock.write(SPACE + 0x100, &[0; 0x400]);
                    match theirs.call(0x0106_638c, &[*purpose, SPACE, SPACE + 0x100])? {
                        0 => words(&stock.bytes(SPACE + 0x100, answer::BYTES)),
                        refused => vec![refused],
                    }
                }
                Step::Quiet => {
                    theirs.call(0x0106_9084, &[])?;
                    vec![]
                }
                Step::Reset => vec![theirs.call(0x0106_637c, &[])?],
                Step::Close => vec![theirs.call(0x0106_635c, &[])?],
            };
            answers.extend(theirs.starts.drain(..).flatten());
            if matches!(step, Step::Start { .. } | Step::Close | Step::Cancelled { .. }) {
                answers.extend(snapshot(&theirs.registers));
            }
            Ok(answers)
        })
        .collect()
}

fn configured() -> Vec<u8> {
    CONFIGURED.with(|configured| configured.get().unwrap().clone())
}

fn live_check(random: &mut Random, stock: &Stock) -> Case {
    let steps = steps(random, false);
    compare(random, stock, steps, configured())
}

fn still_check(random: &mut Random, stock: &Stock) -> Case {
    let steps = steps(random, true);
    compare(random, stock, steps, configured())
}

/// Other settings than the camera's, within what the code allows.
fn settings_check(random: &mut Random, stock: &Stock) -> Case {
    let still = random.one_in(3);
    let steps = steps(random, still);
    let mut configuration = configured();
    let choices: [(usize, &[u8]); 34] = [
        (0xa020, &[0, 1, 2]), (0xa024, &[0, 1]), (0xa026, &[0, 1]), (0xa027, &[0, 1]), (0xa028, &[0, 3, 10]), (0xa02f, &[0, 3, 5, 9]), (0xa030, &[0, 7]),
        (0xa031, &[0, 1, 5]), (0xa033, &[0, 6, 12]), (0xa034, &[0, 8, 16]), (0xa035, &[4, 12, 30]), (0xa036, &[1, 2, 5]), (0xa05b, &[20, 50, 100]),
        (0xa05c, &[1, 3, 9]), (0xa05d, &[1, 5]), (0xa05e, &[1, 3]), (0xa060, &[0, 1]), (0xa061, &[0, 10, 60]), (0xa063, &[1, 4, 10]), (0xa065, &[0, 1]),
        (0xa067, &[5, 200]), (0xa075, &[0, 3]), (0xa076, &[1, 3, 255]), (0xa07b, &[0, 2]), (0xa07c, &[0, 1]), (0xa07e, &[8, 255]), (0xa081, &[3, 9, 254, 255]),
        (0xa08e, &[3, 254, 255]), (0xa08c, &[2, 255]), (0xa08b, &[0, 2]), (0xa082, &[1, 5, 60]), (0xa083, &[1, 20]), (0xa084, &[1, 40]), (0xa085, &[0, 1, 3]),
    ];
    for (at, values) in choices {
        if random.one_in(2) {
            configuration[at] = random.pick(values);
        }
    }
    for at in 0xa093..0xa097 {
        if random.one_in(4) {
            configuration[at] = random.below(256) as u8;
        }
    }
    compare(random, stock, steps, configuration)
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
