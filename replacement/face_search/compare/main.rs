//! `face-search-compare MEMORY SEED [CHECK=COUNT ...]`: stock's search for faces and the owned one, with the same hits from the block.

mod shared;

use std::collections::BTreeMap;
use std::process::ExitCode;

use shared::*;
use stock_compare::{Check, Random, Requests, Stock};
use xm1_face_search::aim::{Held, Quiet};
use xm1_face_search::answer;
use xm1_face_search::areas::{Purpose, Query, Rectangle};
use xm1_face_search::block::{Device, Register, Search};
use xm1_face_search::hit::Angle;
use xm1_face_search::session::{Camera, Request, Session};
use xm1_face_search::settings::{Classifiers, Item};
use xm1_face_search::Pair;

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 3] = [("live", live_check, 150), ("still", still_check, 100), ("settings", settings_check, 150)];

/// The block and the camera for the owned side.
#[derive(Default)]
struct Owned {
    registers: BTreeMap<u16, u32>,
    starts: Vec<Vec<u32>>,
    now: u32,
    held: u32,
    timer_fails: bool,
}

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
    let mut session = Session::default();
    session.begin(&|Item(at)| configuration[usize::from(at)], &mut camera);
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
                            answer::write(faces, purpose, &mut bytes);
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

fn theirs(stock: &Stock, steps: &[Step], configuration: &[u8], score: u8, timer_fails: bool) -> Result<Requests, stock_compare::Fault> {
    renew(stock, configuration);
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

fn live_check(random: &mut Random, stock: &Stock) -> Case {
    let steps = steps(random, false);
    compare(random, stock, steps, configured())
}

fn still_check(random: &mut Random, stock: &Stock) -> Case {
    let steps = steps(random, true);
    compare(random, stock, steps, configured())
}

fn settings_check(random: &mut Random, stock: &Stock) -> Case {
    let still = random.one_in(3);
    let steps = steps(random, still);
    let configuration = other_settings(random);
    compare(random, stock, steps, configuration)
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
