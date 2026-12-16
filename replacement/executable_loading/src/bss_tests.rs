use core::cell::Cell;
use std::vec;
use std::vec::Vec;

use crate::bss::{clear, Bss, ClearExpired, FillPorts};
use crate::nand::dma_read::{Deadline, Instant};

const BASE: u32 = 0x0146_0000;
const BSS: Bss = Bss { base: BASE, bytes: 96 * 1024 + 17 };
const PREFILL: u8 = 0xa5;

struct Ports<'a> {
    memory: Vec<u8>,
    clock: &'a Cell<u64>,
    cache_completed: bool,
}

impl<'a> Ports<'a> {
    fn new(clock: &'a Cell<u64>) -> Self {
        Self { memory: vec![PREFILL; BSS.bytes as usize + 2], clock, cache_completed: false }
    }

    fn run(&mut self, expires: u64) -> Result<(), ClearExpired> {
        let clock = self.clock;
        clear(BSS, self, Deadline::new(Instant::new(expires)).unwrap(), || Instant::new(clock.get()))
    }

    fn bss(&self) -> &[u8] {
        assert_eq!(self.memory[0], PREFILL);
        assert_eq!(self.memory[self.memory.len() - 1], PREFILL);
        &self.memory[1..self.memory.len() - 1]
    }
}

impl FillPorts for Ports<'_> {
    fn zero(&mut self, range: Bss) {
        let start = (range.base - BASE) as usize + 1;
        self.memory[start..start + range.bytes as usize].fill(0);
        self.clock.set(self.clock.get() + u64::from(range.bytes));
    }

    fn publish(&mut self) {
        assert!(self.bss().iter().all(|&byte| byte == 0));
        self.cache_completed = true;
        self.clock.set(self.clock.get() + 1);
    }
}

#[test]
fn clears_the_entire_extent_and_preserves_both_halos() {
    let clock = Cell::new(0);
    let mut ports = Ports::new(&clock);
    assert_eq!(ports.run(u64::from(BSS.bytes) + 2), Ok(()));
    assert!(ports.cache_completed);
    assert!(ports.bss().iter().all(|&byte| byte == 0));
}

#[test]
fn stops_partial_clear_at_the_original_deadline_without_cache_publication() {
    let clock = Cell::new(0);
    let mut ports = Ports::new(&clock);
    assert_eq!(ports.run(40 * 1024), Err(ClearExpired));
    let cleared = ports.bss().iter().take_while(|&&byte| byte == 0).count();
    assert!(cleared >= 40 * 1024 && cleared < BSS.bytes as usize);
    assert!(ports.bss()[cleared..].iter().all(|&byte| byte == PREFILL));
    assert!(!ports.cache_completed);
}

#[test]
fn neither_an_already_expired_clear_nor_a_late_cache_return_reports_success() {
    let clock = Cell::new(0);
    let mut ports = Ports::new(&clock);
    assert_eq!(ports.run(0), Err(ClearExpired));
    assert!(ports.bss().iter().all(|&byte| byte == PREFILL));
    assert!(!ports.cache_completed);

    assert_eq!(ports.run(u64::from(BSS.bytes) + 1), Err(ClearExpired));
    assert!(ports.cache_completed);
    assert!(ports.bss().iter().all(|&byte| byte == 0));
}
