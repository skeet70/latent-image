//! A host model of the memory and devices the witness touches: word memory, the tick timer's count register
//! advancing on every read and at every tick, and the lamp's stores with the count they happened at.

use std::collections::HashMap;

use crate::bus::{Bus, LAMP, LAMP_DARK, LAMP_LIT, TICK_CELL, TIMER_COUNT, TIMER_RELOAD};
use crate::fault::{TIMER_CONTROL_WORD, TIMER_RELOAD_WORD};
use crate::form::Form;
use crate::page::core0;

/// Tick timer counts per second (`xm1_trace_wire::journal::CLOCK_HZ`).
pub const COUNTS_PER_SECOND: f64 = 2_996_400.0;
/// The first device address.
const DEVICES: u32 = 0xfff0_0000;
/// The control word the boot records write.
const BOOT_CONTROL: u32 = 0x63;

pub struct Machine {
    words: HashMap<u32, u32>,
    /// Tick timer counts since the model started. The boot records' timer (`boot_timer`) shows a sixteenth of them.
    pub counts: u64,
    /// Counts each read of the count register advances.
    pub read_step: u64,
    /// The count register holds still.
    pub timer_stopped: bool,
    /// The boot records' timer counts down.
    pub counts_down: bool,
    /// Lamp stores: (counts, lit).
    pub lamp: Vec<(u64, bool)>,
    /// Every store to a device but the lamp's own, in order.
    pub devices: Vec<(u32, u32)>,
    /// A device address whose stores and loads fault, as a panic of the model.
    pub faulting: Option<u32>,
    /// The tick cell and the panic line at each test terminal.
    pub terminals: Vec<(u32, u32)>,
    /// Whether the leaf runs in the outermost interrupt.
    pub outermost: bool,
    /// What `interrupted_lr` returns for any SPSR.
    pub interrupted_lr: u32,
    /// What `interrupted_pc` returns: the pc, and whether the tick is nested.
    pub interrupted_pc: (u32, bool),
    /// Core 1's MPU regions.
    pub regions: [[u32; 2]; 8],
    /// The count at which the other core stores 0, and where.
    pub release: Option<(u64, u32)>,
    /// The other core's next such store, after `release`'s.
    pub next_release: Option<(u64, u32)>,
}

impl Machine {
    pub fn new() -> Self {
        Self {
            words: HashMap::new(),
            counts: 0,
            read_step: 30,
            timer_stopped: false,
            counts_down: false,
            lamp: Vec::new(),
            devices: Vec::new(),
            faulting: None,
            terminals: Vec::new(),
            outermost: true,
            interrupted_lr: 0,
            interrupted_pc: (0, false),
            regions: crate::regions::SETTLED,
            release: None,
            next_release: None,
        }
    }

    /// The timer as the boot records leave it.
    pub fn boot_timer(&mut self) {
        self.put(TIMER_RELOAD_WORD, u32::MAX);
        self.put(TIMER_CONTROL_WORD, BOOT_CONTROL);
    }

    pub fn put(&mut self, address: u32, value: u32) {
        assert_eq!(address & 3, 0);
        self.words.insert(address, value);
    }

    pub fn get(&self, address: u32) -> u32 {
        self.words.get(&(address & !3)).copied().unwrap_or(0)
    }

    pub fn put_byte(&mut self, address: u32, value: u8) {
        let shift = 8 * (address & 3);
        let word = self.get(address) & !(0xff << shift) | (value as u32) << shift;
        self.put(address & !3, word);
    }

    pub fn put_half(&mut self, address: u32, value: u16) {
        assert_eq!(address & 1, 0);
        let shift = 8 * (address & 2);
        let word = self.get(address) & !(0xffff << shift) | (value as u32) << shift;
        self.put(address & !3, word);
    }

    /// Writes core 0's block header as a stager would.
    pub fn stage(&mut self, form: &Form, half_bit: u32, flags: u32, calibration_delay: u32, quiet: u32) {
        self.put(form.core0 + core0::MAGIC, crate::page::MAGIC_VALUE);
        self.put(form.core0 + core0::HALF_BIT, half_bit);
        self.put(form.core0 + core0::FLAGS, flags);
        self.put(form.core0 + core0::CALIBRATION_DELAY, calibration_delay);
        self.put(form.core0 + core0::QUIET, quiet);
    }

    /// Advances to the next tick boundary and, unless `frozen`, increments the tick cell as `0x40b50` does.
    pub fn advance_tick(&mut self, frozen: bool) {
        self.counts = (self.counts / TIMER_RELOAD as u64 + 1) * TIMER_RELOAD as u64;
        if !frozen {
            let tick = self.get(TICK_CELL);
            self.put(TICK_CELL, tick.wrapping_add(1));
        }
    }
}

impl Default for Machine {
    fn default() -> Self { Self::new() }
}

impl Bus for Machine {
    fn load32(&mut self, address: u32) -> u32 {
        assert_ne!(Some(address), self.faulting, "device fault");
        if address == TIMER_COUNT {
            if !self.timer_stopped {
                self.counts += self.read_step;
            }
            if let Some((_, address)) = self.release.take_if(|(at, _)| *at <= self.counts) {
                self.put(address, 0);
                self.release = self.next_release.take();
            }
            if self.get(TIMER_CONTROL_WORD) == BOOT_CONTROL {
                let count = (self.counts / 16) as u32;
                return if self.counts_down { count.wrapping_neg() } else { count };
            }
            return (self.counts % TIMER_RELOAD as u64) as u32;
        }
        self.get(address)
    }

    fn load16(&mut self, address: u32) -> u16 {
        (self.get(address) >> (8 * (address & 2))) as u16
    }

    fn load8(&mut self, address: u32) -> u8 {
        (self.get(address) >> (8 * (address & 3))) as u8
    }

    fn store32(&mut self, address: u32, value: u32) {
        assert_ne!(Some(address), self.faulting, "device fault");
        if address >= DEVICES && !(address == LAMP && (value == LAMP_LIT || value == LAMP_DARK)) {
            self.devices.push((address, value));
        }
        if address == LAMP {
            assert!(value == LAMP_LIT || value == LAMP_DARK || value >> 16 & LAMP_DARK == 0, "lamp store {value:#x}");
            if value >> 16 & LAMP_DARK == 0 {
                return;
            }
            self.lamp.push((self.counts, value == LAMP_LIT));
            return;
        }
        self.put(address, value);
    }

    fn anchor(&mut self, address: u32) -> u32 { address }
    fn reply_function(&mut self) -> u32 { crate::bus::SERVICE_REPLY + crate::bus::REPLY_FUNCTION }
    fn claim(&mut self, address: u32, value: u32) -> bool {
        if self.get(address) == 0 {
            self.put(address, value);
        }
        self.get(address) == value
    }

    fn dsb(&mut self) {}
    fn region(&mut self, region: u32) -> [u32; 2] { self.regions[region as usize] }

    fn test_terminal(&mut self, line: u32) {
        self.terminals.push((self.get(TICK_CELL), line));
    }

    fn outermost_tick(&mut self) -> bool {
        self.outermost
    }

    fn interrupted_lr(&mut self, _spsr: u32) -> u32 {
        self.interrupted_lr
    }

    fn interrupted_pc(&mut self) -> (u32, bool) {
        self.interrupted_pc
    }
}
