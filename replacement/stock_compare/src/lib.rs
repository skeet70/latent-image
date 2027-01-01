//! Gives stock's functions, run in Unicorn, and owned Rust the same random input.

mod stock;
pub mod task;

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::process::ExitCode;
use std::rc::Rc;

use stock::{Suspended, RETURN};
pub use stock::{DeviceWrite, Fault, Reached, Stock};

pub struct Random(u64);

impl Random {
    pub fn below(&mut self, bound: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % u64::from(bound)) as u32
    }

    pub fn within(&mut self, low: u32, high: u32) -> u32 {
        low + self.below(high - low)
    }

    pub fn one_in(&mut self, times: u32) -> bool {
        self.below(times) == 0
    }

    pub fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u32) as usize]
    }
}

pub type Requests = Vec<Vec<u32>>;

pub struct Case<Refusal> {
    pub input: String,
    pub owned: Result<Requests, Refusal>,
    pub stock: Result<Requests, Fault>,
}

/// Name, comparison and its usual number of cases.
pub type Check<Refusal> = (&'static str, fn(&mut Random, &Stock) -> Case<Refusal>, u32);
/// The same with the machine that has the owned link over stock's code as the last argument.
pub type PlacedCheck<Refusal> = (&'static str, fn(&mut Random, &Stock, &Stock) -> Case<Refusal>, u32);

/// Runs `COMMAND MEMORY SEED [CHECK=COUNT ...] [--unreached=FROM-TO,...]`. MEMORY is a copy of the camera's memory from address 0.
///
/// `prepare` sees each check's machine before its first case. `--unreached` lists the runs of stock's code in these ranges that
/// no case of any check entered. An instruction whose condition was false counts as entered.
pub fn run<Refusal: Debug>(checks: &[Check<Refusal>], prepare: fn(&mut Stock)) -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, memory, seed, wanted @ ..] = &arguments[..] else {
        eprintln!("{} MEMORY SEED [CHECK=COUNT ...]", arguments[0]);
        return ExitCode::from(2);
    };
    let memory = std::fs::read(memory).expect("MEMORY is readable");
    let (wanted, unreached) = Unreached::asked(wanted);
    let outcome = run_checks(checks, seed, &wanted, |check| {
        let mut stock = Stock::new(&memory);
        prepare(&mut stock);
        unreached.watch(&mut stock);
        move |random| check(random, &stock)
    });
    unreached.print();
    outcome
}

/// Runs `COMMAND MEMORY ELF SEED [CHECK=COUNT ...] [--unreached=FROM-TO,...]`: stock's functions and those of the ELF's image, both in Unicorn.
pub fn run_placed<Refusal: Debug>(checks: &[PlacedCheck<Refusal>], prepare: fn(&mut Stock)) -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, memory, elf, seed, wanted @ ..] = &arguments[..] else {
        eprintln!("{} MEMORY ELF SEED [CHECK=COUNT ...]", arguments[0]);
        return ExitCode::from(2);
    };
    let memory = std::fs::read(memory).expect("MEMORY is readable");
    let elf = std::fs::read(elf).expect("ELF is readable");
    let (wanted, unreached) = Unreached::asked(wanted);
    let outcome = run_checks(checks, seed, &wanted, |check| {
        let [mut stock, mut owned] = [(); 2].map(|()| Stock::new(&memory));
        owned.place(&elf);
        prepare(&mut stock);
        prepare(&mut owned);
        unreached.watch(&mut stock);
        move |random| check(random, &stock, &owned)
    });
    unreached.print();
    outcome
}

#[derive(Default)]
struct Unreached {
    ranges: Vec<(u32, u32)>,
    reached: Rc<Reached>,
}

impl Unreached {
    fn asked(arguments: &[String]) -> (Vec<String>, Self) {
        let mut unreached = Self::default();
        let mut others = arguments.to_vec();
        others.retain(|argument| {
            let Some(ranges) = argument.strip_prefix("--unreached=") else { return true };
            let address = |text: &str| u32::from_str_radix(text.trim_start_matches("0x"), 16).expect("an address in hexadecimal");
            unreached.ranges.extend(ranges.split(',').map(|range| range.split_once('-').expect("FROM-TO")).map(|(from, to)| (address(from), address(to))));
            false
        });
        (others, unreached)
    }

    fn watch(&self, stock: &mut Stock) {
        if !self.ranges.is_empty() {
            stock.watch(self.reached.clone());
        }
    }

    fn print(&self) {
        let mut missed = 0;
        for &(from, to) in &self.ranges {
            let mut at = from;
            for (&start, &bytes) in self.reached.borrow().range(..to).filter(|&(&start, &bytes)| start + bytes > from) {
                if start > at {
                    println!("unreached {at:#010x} to {start:#010x}");
                    missed += start - at;
                }
                at = at.max(start + bytes);
            }
            if at < to {
                println!("unreached {at:#010x} to {to:#010x}");
                missed += to - at;
            }
        }
        if !self.ranges.is_empty() {
            println!("unreached: {missed} bytes, constants between functions included");
        }
    }
}

fn run_checks<Compare: Copy, Refusal: Debug, Run: FnMut(&mut Random) -> Case<Refusal>>(
    checks: &[(&'static str, Compare, u32)],
    seed: &str,
    wanted: &[String],
    mut machine: impl FnMut(Compare) -> Run,
) -> ExitCode {
    let seed: u64 = seed.parse().expect("SEED is a number");
    let wanted: BTreeMap<&str, u32> =
        wanted.iter().map(|check| check.split_once('=').expect("CHECK=COUNT")).map(|(name, count)| (name, count.parse().expect("COUNT is a number"))).collect();
    assert!(wanted.keys().all(|name| checks.iter().any(|(check, ..)| check == name)), "unknown check");

    let mut different = 0;
    for &(name, check, usual) in checks {
        let count = if wanted.is_empty() { usual } else { wanted.get(name).copied().unwrap_or(0) };
        if count == 0 {
            continue;
        }
        let mut random = Random((seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut run = machine(check);
        let (mut equal, mut refused, mut both, mut wrong) = (0, 0, 0, 0);
        for _ in 0..count {
            let case = run(&mut random);
            match (&case.owned, &case.stock) {
                (Ok(owned), Ok(stock)) if owned == stock => equal += 1,
                (Err(_), Ok(_)) => refused += 1,
                (Err(_), Err(_)) => both += 1,
                _ => {
                    wrong += 1;
                    if wrong <= 3 {
                        println!("{name}: {}\n  owned {:x?}\n  stock {:x?}", case.input, case.owned, case.stock.as_ref().map_err(|fault| &fault.0));
                    }
                }
            }
        }
        println!("{name}: {count} cases, {equal} equal, {wrong} different, {both} refused by both, {refused} refused only by ours");
        different += wrong;
    }
    ExitCode::from(u8::from(different != 0))
}
