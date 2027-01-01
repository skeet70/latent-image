//! `face-search-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: the image's search and stock's, from the task's creation, by the entries the camera calls.

mod shared;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::process::ExitCode;

use shared::*;
use stock_compare::task::Task;
use stock_compare::{Fault, PlacedCheck, Random, Requests, Stock};
use xm1_face_search::answer;
use xm1_face_search::Pair;

type Case = stock_compare::Case<Fault>;

const CHECKS: [PlacedCheck<Fault>; 3] = [("live", live_check, 60), ("still", still_check, 40), ("settings", settings_check, 200)];

const CREATE: u32 = 0x0106_6280;
const START: u32 = 0x0106_631c;
const CLOSE: u32 = 0x0106_635c;
const SEARCH: u32 = 0x0106_636c;
const RESET: u32 = 0x0106_637c;
const LIST: u32 = 0x0106_638c;
/// The same two as the owned Root calls them.
const ROOT_LIST: u32 = 0x0106_a2f0;
const ROOT_RESET: u32 = 0x0106_d02c;
const CANCEL: u32 = 0x0106_639c;
const FIND_NAMES: u32 = 0x0106_63d0;
const LOAD: u32 = 0x0106_63e0;

/// Behind `TIMER`, which is not 0 if timers fail.
const TIMER_ENDED: u32 = TIMER + 8;
const INTERRUPT: u32 = TIMER + 12;
/// The loader's answer.
const LOADED: u32 = TIMER + 16;
/// Which classifiers the loader is asked for.
const ASKED: u32 = ANSWERS + 4;
const REFUSED: u32 = 0xffff_ff01;

/// The task's, and that of the calls beside it.
const STACKS: [u32; 2] = [0x701f_0000, 0x7017_0000];
const STACK_BYTES: usize = 0x6000;
const UNUSED: u32 = 0xa5a5_a5a5;

thread_local! {
    /// The most bytes used of each stack, by stock and by the image.
    static USED: [[Cell<usize>; 2]; 2] = const { [const { [const { Cell::new(0) }; 2] }; 2] };
}

fn prepare_tasks(stock: &mut Stock) {
    const BACK: u32 = 0xe12f_ff1e;
    prepare(stock);
    Task::prepare(stock);
    for (call, value) in [(0x0072_3cb8, 3), (0x0072_3ffc, 0), (0x0072_3ce8, 0)] {
        stock.answer(call, value);
    }
    // The timer's start and end, then the interrupt's: ldr r12, [pc, #]; the handler at its place, or 0; the handle is not 0.
    stock.write_words(0x0069_b328, &[0xe59f_c010, 0xe59c_0000, 0xe350_0000, 0x058c_2008, 0x0583_c000, BACK, TIMER]);
    stock.write_words(0x0069_b7a4, &[0xe59f_c008, 0xe3a0_0000, 0xe58c_0008, BACK, TIMER]);
    stock.write_words(0x0064_e918, &[0xe59f_c00c, 0xe58c_100c, 0xe3a0_0000, 0xe582_c000, BACK, TIMER]);
    // ldr r1, [pc, #12]; str r0, [r1]; ldr r1, [pc, #8]; ldr r0, [r1]
    stock.write_words(0x006a_a838, &[0xe59f_100c, 0xe581_0000, 0xe59f_1008, 0xe591_0000, BACK, ASKED, LOADED]);
    stock.write_words(0x0064_eb20, &[0xe59f_c008, 0xe3a0_0000, 0xe58c_000c, BACK, TIMER]);
}

struct Camera<'a> {
    machine: &'a Stock,
    task: Task<'a>,
    registers: BTreeMap<u16, u32>,
    seen: Vec<u32>,
    /// Stock gives a cancel's completion no result.
    without_result: bool,
}

impl Camera<'_> {
    /// Calls an entry, and lets the task take what is posted.
    fn call(&mut self, entry: u32, arguments: &[u32]) -> Result<u32, Fault> {
        let result = self.machine.call_beside(entry, arguments)?;
        self.settle();
        while let Some(message) = self.task.next_message() {
            self.task.deliver(message)?;
            self.settle();
        }
        Ok(result)
    }

    fn settle(&mut self) {
        for write in self.task.take_posts(self.machine.take_writes()) {
            match write.address {
                ANSWERS => self.seen.extend([ANSWERS, if self.without_result { 0 } else { write.value }]),
                ASKED => self.seen.extend([ASKED, write.value]),
                address if address & 0xffff_f000 == BLOCK => {
                    let at = (address - BLOCK) as u16;
                    self.registers.insert(at, write.value);
                    if at == shared::START {
                        self.seen.extend(snapshot(&self.registers));
                    }
                }
                _ => {}
            }
        }
    }

    fn search(&mut self, request: &[u32; 5], size: Pair, origin: Pair, score: u8) -> Result<u32, Fault> {
        let [still, together, picture, gain, threshold] = *request;
        self.machine.write_words(SPACE, &[still, together, 0, score.into(), 0, 0]);
        self.machine.write_words(SPACE + 0x40, &[picture, origin.word(), size.word(), gain | threshold << 16]);
        self.call(SEARCH, &[SPACE, SPACE + 0x40, COMPLETION])
    }

    fn step(&mut self, step: &Step, now: &mut u32, score: u8) -> Result<Vec<u32>, Fault> {
        let mut answers = match step {
            Step::Held(held) => {
                self.machine.write_words(HOLD, &[1, *held]);
                vec![]
            }
            Step::Later(ticks) => {
                *now += ticks;
                self.machine.write_words(NOW, &[*now]);
                vec![]
            }
            Step::Start { classifiers, front_only } => {
                self.machine.write_words(LOADED, &[if *now % 7 == 0 { REFUSED } else { 0 }]);
                let loaded = if classifiers % 2 == 0 { self.call(LOAD, &[*classifiers, COMPLETION])? } else { 0 };
                self.machine.write_words(SPACE, &[u32::from(*front_only), 0, *classifiers]);
                vec![loaded, self.call(START, &[SPACE, COMPLETION])?]
            }
            Step::Picture { request, size, origin, hits, more } => {
                let started = self.search(request, *size, *origin, score)?;
                self.machine.set_register(BLOCK + 0x600, hits.len() as u32 | more);
                for (index, word) in hits.iter().flatten().enumerate() {
                    self.machine.set_register(BLOCK + 0x610 + 4 * index as u32, *word);
                }
                if started == 0 {
                    self.call(self.machine.words(INTERRUPT, 1)[0], &[])?;
                }
                vec![started]
            }
            Step::Cancelled { size } => {
                let started = self.search(&[0, 1, 0x4210_0000, 0, 3], *size, Pair::default(), score)?;
                self.without_result = true;
                let asked = self.call(CANCEL, &[COMPLETION])?;
                self.without_result = false;
                vec![started, asked]
            }
            Step::List { purpose, query } => {
                self.machine.write_halves(SPACE, query);
                self.machine.write(SPACE + 0x100, &[0; 0x400]);
                match self.call(if query[0] % 2 == 0 { LIST } else { ROOT_LIST }, &[*purpose, SPACE, SPACE + 0x100])? {
                    0 => words(&self.machine.bytes(SPACE + 0x100, answer::BYTES)),
                    refused => vec![refused],
                }
            }
            Step::Quiet => {
                match self.machine.words(TIMER_ENDED, 1)[0] {
                    0 => {}
                    ended => {
                        self.machine.write_words(TIMER_ENDED, &[0]);
                        self.call(ended, &[])?;
                    }
                }
                vec![]
            }
            Step::Reset => vec![self.call(if *now % 2 == 0 { RESET } else { ROOT_RESET }, &[])?],
            Step::Close => vec![self.call(CLOSE, &[])?],
        };
        answers.append(&mut self.seen);
        if matches!(step, Step::Start { .. } | Step::Close | Step::Cancelled { .. }) {
            answers.extend(snapshot(&self.registers));
        }
        Ok(answers)
    }
}

fn run(side: usize, machine: &Stock, steps: &[Step], configuration: &[u8], score: u8, timer_fails: bool) -> Result<Requests, Fault> {
    renew(machine, configuration);
    machine.take_writes();
    for stack in STACKS {
        machine.write_words(stack - STACK_BYTES as u32, &[UNUSED; STACK_BYTES / 4]);
    }
    let mut now = 50_000;
    machine.write_words(NOW, &[now, u32::from(timer_fails), 0, 0]);
    let mut camera = Camera { machine, task: Task::new(machine, CREATE, &[])?, registers: BTreeMap::new(), seen: Vec::new(), without_result: false };
    let mut answers = Vec::new();
    // Stock calls itself started when its start has failed. Its callers close it then, and ours needs no closing.
    let mut failed = false;
    for step in steps {
        if failed && !matches!(step, Step::Start { .. } | Step::Held(_) | Step::Later(_)) {
            answers.push(vec![]);
            continue;
        }
        let answer = camera.step(step, &mut now, score)?;
        failed = matches!(step, Step::Start { .. }) && answer.windows(2).any(|pair| pair == [ANSWERS, REFUSED]) || failed && !matches!(step, Step::Start { .. });
        if failed && matches!(step, Step::Start { .. }) {
            camera.call(CLOSE, &[])?;
            camera.seen.clear();
        }
        answers.push(answer);
    }
    answers.push(vec![camera.call(FIND_NAMES, &[SPACE, 0])?]);
    USED.with(|used| {
        for (used, stack) in used[side].iter().zip(STACKS) {
            let free = machine.words(stack - STACK_BYTES as u32, STACK_BYTES / 4).iter().take_while(|&&word| word == UNUSED).count();
            used.set(used.get().max(STACK_BYTES - 4 * free));
        }
    });
    Ok(answers)
}

fn compare(random: &mut Random, stock: &Stock, owned: &Stock, steps: Vec<Step>, configuration: Vec<u8>) -> Case {
    let score = random.below(256) as u8;
    let timer_fails = random.one_in(8);
    let mut both = [(0, stock), (1, owned)].map(|(side, machine)| run(side, machine, &steps, &configuration, score, timer_fails));
    let mut input = format!("{} steps", steps.len());
    // Up to the first difference: later ones follow from it.
    if let [Ok(theirs), Ok(ours)] = &mut both {
        if let Some(at) = ours.iter().zip(theirs.iter()).position(|(ours, theirs)| ours != theirs) {
            input = format!("step {at} of {}: {:?}, before it {:?}", steps.len(), steps.get(at), &steps[at.saturating_sub(2)..at]);
            for side in [ours, theirs] {
                *side = vec![side[at].clone()];
            }
        }
    }
    let [stock, owned] = both;
    Case { input, owned, stock }
}

fn live_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let steps = steps(random, false);
    compare(random, stock, owned, steps, configured())
}

fn still_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let steps = steps(random, true);
    compare(random, stock, owned, steps, configured())
}

fn settings_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let still = random.one_in(3);
    let steps = steps(random, still);
    let configuration = other_settings(random);
    compare(random, stock, owned, steps, configuration)
}

fn main() -> ExitCode {
    let outcome = stock_compare::run_placed(&CHECKS, prepare_tasks);
    USED.with(|used| println!("stack, the task and its callers: stock {:?}, the image {:?}", used[0], used[1]));
    outcome
}
