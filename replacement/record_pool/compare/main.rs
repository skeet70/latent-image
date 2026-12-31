//! `record-pool-compare MEMORY SEED [CHECK=COUNT ...]`: the pool set up, changed and closed by stock and by ours, over the same memory.

use std::process::ExitCode;

use stock_compare::{Check, Random, Requests, Stock};
use xm1_record_pool::{KernelError, Machine, Mode, Pool, RecordSlot, Semaphore};

type Case = stock_compare::Case<()>;

const CHECKS: [Check<()>; 2] = [("pool", pool, 3000), ("enlist", enlist, 500)];

const STATE: u32 = 0x0154_80b8;
const STATE_BYTES: usize = 0x4300;
/// The next free place in the list of calls, and the place at which a call fails.
const CALLS: u32 = 0x7000_0000;
const LIST: u32 = 0x7000_1000;
const REMOVED: u32 = u32::MAX;
const FAILURE: i32 = -33;

fn prepare(stock: &mut Stock) {
    // The current task, critical sections, a semaphore's wait and release, diagnostic text.
    for call in [0x0072_3cb8, 0x0072_35d8, 0x0072_36b0, 0x0072_4b68, 0x0072_4c00, 0x0072_6658] {
        stock.answer(call, 0);
    }
    // Lists its two arguments and answers with the failure at the wanted place.
    let list = [0xe59f_2020, 0xe592_3000, 0xe483_0004, 0xe483_1004, 0xe582_3000, 0xe592_2004, 0xe153_0002, 0x03e0_0020, 0x13a0_0000, 0xe12f_ff1e, CALLS];
    stock.write_words(0x0072_47ac, &list);
    stock.write_words(0x0072_4974, &[&[0xe3e0_1000], &list[..]].concat());
    for (from, to) in [(0x00e4_4ec0, 0x00e4_525c), (0x00e4_6c90, 0x00e4_6d40)] {
        stock.cover(from, to);
    }
}

struct Held<'a> {
    stock: &'a Stock,
    calls: Vec<u32>,
    fails_at: usize,
}
impl Held<'_> {
    fn call(&mut self, first: u32, second: u32) -> Result<(), KernelError> {
        self.calls.extend([first, second]);
        if self.calls.len() == self.fails_at { Err(KernelError(FAILURE)) } else { Ok(()) }
    }
}
impl Machine for Held<'_> {
    fn word(&self, at: u32) -> u32 { self.stock.words(at, 1)[0] }
    fn half(&self, at: u32) -> u16 { self.stock.halves(at, 1)[0] }
    fn put_word(&mut self, at: u32, value: u32) { self.stock.write_words(at, &[value]); }
    fn put_half(&mut self, at: u32, value: u16) { self.stock.write_halves(at, &[value]); }
    fn clear(&mut self, at: u32, bytes: u32) { self.stock.write(at, &vec![0; bytes as usize]); }
    fn make(&mut self, semaphore: Semaphore, count: u16) -> Result<(), KernelError> { self.call(semaphore.0, (count as i16) as u32) }
    fn remove(&mut self, semaphore: Semaphore) -> Result<(), KernelError> { self.call(semaphore.0, REMOVED) }
}

fn state(random: &mut Random, mode: u32) -> Vec<u8> {
    let mut before: Vec<u8> = (0..STATE_BYTES).map(|_| random.below(256) as u8).collect();
    before[0x1c..0x20].copy_from_slice(&mode.to_le_bytes());
    before
}

fn left(stock: &Stock, status: u32, calls: Vec<u32>) -> Requests {
    vec![vec![status], calls, stock.bytes(STATE, STATE_BYTES).into_iter().map(u32::from).collect()]
}

fn pool(random: &mut Random, stock: &Stock) -> Case {
    let mode = random.below(13);
    let before = state(random, mode);
    let (next, ordered) = (random.below(12), random.one_in(2));
    let step = random.below(3);
    let fails_at = if random.one_in(3) { 2 * random.within(1, 80) as usize } else { 0 };

    stock.write(STATE, &before);
    let mut ours = Pool(Held { stock, calls: Vec::new(), fails_at });
    let done = match step {
        0 => ours.set_up_records(),
        1 => ours.enter(Mode::new(next).unwrap(), ordered),
        _ => ours.close(),
    };
    let owned = left(stock, done.map_or_else(|error| error.0 as u32, |()| 0), ours.0.calls);

    stock.write(STATE, &before);
    stock.write_words(CALLS, &[LIST, if fails_at == 0 { 0 } else { LIST + 4 * fails_at as u32 }]);
    let run = || {
        let status = match step {
            0 => stock.call(0x00e4_5120, &[])?,
            1 => stock.call(0x00e4_4ec0, &[next, ordered.into()])?,
            _ => stock.call(0x00e4_5084, &[])?,
        };
        let count = (stock.words(CALLS, 1)[0] - LIST) / 4;
        Ok(left(stock, status, stock.words(LIST, count as usize)))
    };
    Case { input: format!("step {step}, from mode {mode} to {next}, ordered {ordered}, fails at {fails_at}"), owned: Ok(owned), stock: run() }
}

/// Stock takes the slot itself. It goes behind the owners that are in the list.
fn enlist(random: &mut Random, stock: &Stock) -> Case {
    let mut before = state(random, 11);
    before[0x20..0x24].copy_from_slice(&random.below(2).to_le_bytes());
    let count = random.below(200);
    before[0x1c + 0x28e4..][..4].copy_from_slice(&count.to_le_bytes());
    // The record groups' slots are free up to the wanted one.
    let slot = 1 + random.below(4);
    before[0x24] = 0xff << (9 - slot);
    let run = || {
        stock.write(STATE, &before);
        stock.write_words(CALLS, &[LIST, 0]);
        stock.call(0x00e4_6c90, &[LIST])?;
        Ok((stock.halves(LIST, 1)[0], left(stock, 0, Vec::new())))
    };
    let stocks = run();
    let taken = stocks.as_ref().map_or(0, |(slot, _)| *slot);
    // The slot's own mark is the lookup's work.
    let marks = stock.bytes(STATE + 0x24, 26);
    stock.write(STATE, &before);
    stock.write(STATE + 0x24, &marks);
    Pool(Held { stock, calls: Vec::new(), fails_at: 0 }).enlist(RecordSlot(taken));
    let owned = left(stock, 0, Vec::new());
    Case { input: format!("slot {slot}, {count} before it"), owned: Ok(owned), stock: stocks.map(|(_, after)| after) }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
