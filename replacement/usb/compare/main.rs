//! `usb-compare MEMORY SEED [CHECK=COUNT ...]`: gives stock's functions and the device the same registers and requests.
//!
//! MEMORY is a copy of the camera's memory from address 0. Compared are the register writes, the waits, the clock requests
//! and the cleans of the cache in their order, without the writes that take causes back or hide them; the causes taken back and shown at the end are compared as sets.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::Duration;

use stock_compare::{Check, DeviceWrite, Random, Requests, Stock};
use xm1_usb::descriptors::Personality;
use xm1_usb::device::{Device, Transfer};
use xm1_usb::port::register::*;
use xm1_usb::port::{put_packet, BusAddress, Half, Port, ToHost, Word};
use xm1_usb::readback::{Abort, Areas, Build, Memory, Window};

const PAGES: [u32; 2] = [0xfff5_4000, 0xfff5_5000];
const CLOCK: u32 = 0xfff5_4ff0;
const WAITS: u32 = 0xfff5_4ff4;
const CACHE: u32 = 0xfff5_4ff8;

/// The driver's words, and those of the request being answered.
const DRIVER: u32 = 0x0146_9750;
const DRIVER_WORDS: usize = 0x80;
const CONTROLLER: u32 = 0x0146_9768;
const CONTROL_BLOCK: u32 = 0x0146_97b0;
const SESSION: u32 = 0x0146_9810;

const CALLBACKS: u32 = 0x7001_0000;
const SOURCE: u32 = 0x7001_1000;
const REQUEST: u32 = 0x7001_2000;
const ANSWER: u32 = 0x7001_3000;
const PACKET: u32 = 0x7001_4000;

const PTP: u32 = 2;

type Case = stock_compare::Case<()>;

const CHECKS: [Check<()>; 9] = [
    ("packet", packet_check, 2000),
    ("start", start_check, 200),
    ("connect", connect_check, 200),
    ("leave", leave_check, 200),
    ("reset", reset_check, 500),
    ("transfer", transfer_check, 1000),
    ("finish", finish_check, 500),
    ("empty", empty_check, 200),
    ("request", request_check, 20000),
];

struct NoMemory;

impl Memory for NoMemory {
    fn copy(&self, _: Window, _: &mut [u8]) -> Result<(), Abort> {
        Err(Abort)
    }
}

/// Registers that keep what is written to them, as the harness gives them to stock.
#[derive(Default)]
struct Registers {
    values: BTreeMap<u32, u32>,
    writes: Vec<DeviceWrite>,
    setup: Vec<u32>,
}

impl Registers {
    fn write(&mut self, address: u32, value: u32) {
        self.values.insert(address, value);
        self.writes.push(DeviceWrite { address, value });
    }

    fn get(&self, address: u32) -> u32 {
        self.values.get(&address).copied().unwrap_or(0)
    }
}

impl Port for Registers {
    fn half(&mut self, register: Half) -> u16 {
        self.get(register.0) as u16
    }

    fn set_half(&mut self, register: Half, value: u16) {
        self.write(register.0, value.into());
    }

    fn word(&mut self, register: Word) -> u32 {
        match register {
            SETUP => self.setup.remove(0),
            _ => self.get(register.0),
        }
    }

    fn set_word(&mut self, register: Word, value: u32) {
        self.write(register.0, value);
    }

    fn wait(&mut self, time: Duration) {
        self.write(WAITS, time.as_micros() as u32);
    }

    fn clock(&mut self, on: bool) {
        self.write(CLOCK, if on { 11 } else { 0 });
    }

    fn clean_cache(&mut self) {
        self.write(CACHE, 0);
    }
}

fn prepare(stock: &mut Stock) {
    PAGES.into_iter().for_each(|page| stock.add_devices(page));
    stock.log_calls(0x0072_3ffc, WAITS);
    stock.log_calls(0x0004_2634, CACHE);
    // Stores its third argument.
    stock.write_words(0x0064_99d0, &[0xe59f_c004, 0xe58c_2000, 0xe12f_ff1e, CLOCK]);
    // Messages, timers, interrupts, the channels' lock, and the wait for a loose plug.
    for function in [0x00d8_1480, 0x00d8_14f4, 0x00d8_1598, 0x00d8_15c0, 0x0072_4b68, 0x0072_3ce8, 0x0072_35d8, 0x0072_36b0, 0x0064_eb20, 0x0072_4c00] {
        stock.answer(function, 0);
    }
    stock.answer(0x0064_e918, 0);
    // The source of data: gives the two words at REQUEST as address and length, and says "send".
    stock.write_words(SOURCE, &[0xe59f_c014, 0xe59c_2000, 0xe580_2000, 0xe59c_2004, 0xe581_2000, 0xe3a0_0403, 0xe12f_ff1e, REQUEST]);
}

/// Both sides stand in a session at rest, at a random speed.
fn session(random: &mut Random, stock: &Stock) -> (Device<NoMemory>, Registers) {
    let mut registers = Registers::default();
    registers.values.insert(LINK.0, 1 << 31);
    let mut device = Device::new(Personality::Camera, Build(0), Areas::new(&[]), NoMemory);
    device.start(&mut registers);
    registers.values.insert(LINK.0, 1 << 31);
    [0, 1000, 1005].into_iter().for_each(|time| device.tick(&mut registers, Duration::from_millis(time)));

    stock.write(DRIVER, &[0; DRIVER_WORDS * 4]);
    stock.write_words(CONTROLLER + 0x0c, &[CALLBACKS]);
    stock.write_words(CONTROLLER + 0x18, &[0x7ffb_dfe8, 0xffff_afbd]);
    stock.write_words(CONTROLLER + 0x10, &[0x8181_0303]);
    stock.write_words(CONTROLLER + 0x20, &[1]);
    stock.write_words(CALLBACKS, &[0, 0, 0, 0, 0, SOURCE, 0, 0]);
    // Both channels are free.
    stock.write_words(0x0146_97d4, &[0; 12]);

    let known = [
        HOLD.0, CONTROL.0, PATHS[0].0, PATHS[1].0, PATHS[2].0, POWER.0, ENDPOINTS_LOW.0, ENDPOINTS_HIGH.0, TRANSFER.0, CHANNEL_KIND.0, CONTROLLER_RESET.0,
        CHANNEL_RUN[0].0, CHANNEL_RUN[1].0,
    ];
    let halves = known.map(|register| (register, if register < PAGES[1] || register == CONTROLLER_RESET.0 { random.below(0x1_0000) } else { random.below(1 << 31) }));
    let speed = [(SPEED.0, random.below(2) << 14)];
    for &(register, value) in halves.iter().chain(&speed).chain(&[(LINK.0, 1 << 31), (CHANNEL_STATE.0, 0)]) {
        registers.values.insert(register, value);
        stock.set_register(register, value);
    }
    registers.writes.clear();
    stock.take_writes();
    (device, registers)
}

fn cause(stock: &Stock, registers: &mut Registers, bit: u32) {
    for (index, register) in CAUSES.into_iter().enumerate() {
        let value = if bit as usize / 16 == index { 1 << (bit % 16) } else { 0 };
        registers.values.insert(register.0, value);
        stock.set_register(register.0, value);
    }
}

const PUMP: u32 = 0x00d7_d154;

/// Ours waits for data before it listens to "asked for data", so that bit is left out.
const ASKED: u64 = 1 << 18;

fn effects(writes: Vec<DeviceWrite>) -> Requests {
    let place = |registers: [Half; 3], address| registers.iter().position(|register| register.0 == address);
    let mut answered = 0u64;
    let mut hidden = [0u32; 3];
    let mut rest = Vec::new();
    for DeviceWrite { address, value } in writes {
        if let Some(index) = place(ANSWERS, address) {
            answered |= u64::from(!value as u16) << (16 * index);
        } else if let Some(index) = place(MASKS, address) {
            hidden[index] = value;
        } else if address != LINK_INTERRUPTS.0 {
            rest.push(vec![address, value]);
        }
    }
    answered &= !ASKED;
    hidden[1] |= (ASKED >> 16) as u32;
    rest.push(vec![answered as u32, (answered >> 32) as u32]);
    rest.push(hidden.to_vec());
    rest
}

fn case(input: String, registers: Registers, stock: &Stock, ran: Result<u32, stock_compare::Fault>) -> Case {
    Case { input, owned: Ok(effects(registers.writes)), stock: ran.map(|_| effects(stock.take_writes())) }
}

fn packet_check(random: &mut Random, stock: &Stock) -> Case {
    let (to, endpoint, longest) = random.pick(&[(ToHost::Control, 0, 64), (ToHost::Bulk, 1, 512), (ToHost::Bulk, 2, 512), (ToHost::Notice, 3, 32)]);
    let bytes: Vec<u8> = (0..random.below(longest + 1)).map(|_| random.below(256) as u8).collect();
    stock.write(PACKET, &bytes);
    stock.take_writes();
    let ran = stock.call(0x00d7_af90, &[PACKET, bytes.len() as u32, endpoint]);
    let mut registers = Registers::default();
    put_packet(&mut registers, to, &bytes);
    case(format!("{to:?} {}", bytes.len()), registers, stock, ran)
}

/// The harness gives back what was written, so the cable is always out after the first write to its register.
fn start_check(random: &mut Random, stock: &Stock) -> Case {
    let (_, mut registers) = session(random, stock);
    stock.write(DRIVER, &[0; DRIVER_WORDS * 4]);
    let ran = stock.call(0x00d7_b2bc, &[]);
    Device::new(Personality::Camera, Build(0), Areas::new(&[]), NoMemory).start(&mut registers);
    case(String::new(), registers, stock, ran)
}

fn connect_check(random: &mut Random, stock: &Stock) -> Case {
    let (_, mut registers) = session(random, stock);
    let mut device = Device::new(Personality::Camera, Build(0), Areas::new(&[]), NoMemory);
    let mut before = Registers::default();
    device.start(&mut before);
    for register in CAUSES {
        let value = random.below(0x1_0000);
        registers.values.insert(register.0, value);
        stock.set_register(register.0, value);
    }
    stock.write_words(CONTROLLER + 0x28, &[1]);
    let ran = stock.call(0x00d7_b42c, &[]);
    [0, 1000, 1005].into_iter().for_each(|time| device.tick(&mut registers, Duration::from_millis(time)));
    // Stock asks for the clock elsewhere (0xd81538), and waits 20 times 250 us with interrupts off.
    registers.writes.retain(|write| write.address != CLOCK);
    let mut stocks = stock.take_writes();
    stocks.retain(|write| *write != DeviceWrite { address: WAITS, value: 250 });
    Case { input: String::new(), owned: Ok(effects(registers.writes)), stock: ran.map(|_| effects(stocks)) }
}

fn leave_check(random: &mut Random, stock: &Stock) -> Case {
    let (mut device, mut registers) = session(random, stock);
    stock.write_words(CONTROLLER, &[0, 0, 0]);
    let ran = stock.call(0x00d7_c790, &[]);
    device.stop(&mut registers);
    [2000, 2001, 2101, 2102, 2201].into_iter().for_each(|time| device.tick(&mut registers, Duration::from_millis(time)));
    registers.writes.retain(|write| write.address != CLOCK && !MASKS.iter().any(|mask| mask.0 == write.address));
    case(String::new(), registers, stock, ran)
}

fn configure(device: &mut Device<NoMemory>, registers: &mut Registers) {
    for setup in [[0x0009_0500, 0], [0x0001_0900, 0]] {
        registers.setup = setup.to_vec();
        registers.values.insert(CAUSES[0].0, 1 << 13);
        registers.values.insert(CAUSES[1].0, 0);
        registers.values.insert(CAUSES[2].0, 0);
        device.interrupt(registers);
    }
}

/// Brings both sides to a transfer that has been started. The writes up to there are dropped if `dropped`.
fn transfer(random: &mut Random, stock: &Stock, dropped: bool) -> (Device<NoMemory>, Registers, String, Result<u32, stock_compare::Fault>) {
    let (mut device, mut registers) = session(random, stock);
    let known = registers.values.clone();
    configure(&mut device, &mut registers);
    registers.values.extend(known);
    let bytes = random.within(1, 0x10_0001);
    let at = 0x4000_0000 | random.below(0x0200_0000) & !3;
    stock.write_words(REQUEST, &[at, bytes]);
    device.send(&mut registers, Transfer { at: BusAddress(at), bytes, empty_packet: false }).expect("the device is configured");
    registers.writes.clear();
    cause(stock, &mut registers, 18);
    let ran = stock.call(PUMP, &[]);
    device.interrupt(&mut registers);
    if dropped {
        registers.writes.clear();
        stock.take_writes();
    }
    (device, registers, format!("{at:#x} {bytes}"), ran)
}

fn transfer_check(random: &mut Random, stock: &Stock) -> Case {
    let (_, registers, input, ran) = transfer(random, stock, false);
    case(input, registers, stock, ran)
}

/// The transfer unit's interrupt and what the task does about it.
fn finish_check(random: &mut Random, stock: &Stock) -> Case {
    let (mut device, mut registers, input, ran) = transfer(random, stock, true);
    let ran = ran.and_then(|_| stock.call(0x00d7_b200, &[])).and_then(|_| stock.call(PUMP, &[]));
    device.transfer_interrupt(&mut registers);
    case(input, registers, stock, ran)
}

fn reset_check(random: &mut Random, stock: &Stock) -> Case {
    let (mut device, mut registers, input, ran) = if random.one_in(2) {
        transfer(random, stock, true)
    } else {
        let (device, registers) = session(random, stock);
        (device, registers, "at rest".into(), Ok(0))
    };
    cause(stock, &mut registers, 44);
    let ran = ran.and_then(|_| stock.call(PUMP, &[]));
    device.interrupt(&mut registers);
    case(input, registers, stock, ran)
}

fn empty_check(random: &mut Random, stock: &Stock) -> Case {
    let (mut device, mut registers, _, ran) = transfer(random, stock, true);
    let ran = ran.and_then(|_| stock.call(0x00d7_b200, &[])).and_then(|_| stock.call(PUMP, &[]));
    device.transfer_interrupt(&mut registers);
    cause(stock, &mut registers, 38);
    let ran = ran.and_then(|_| stock.call(PUMP, &[]));
    device.interrupt(&mut registers);
    let whole = Transfer { at: BusAddress(0), bytes: 512, empty_packet: true };
    device.send(&mut registers, whole).expect("the last transfer has gone");
    for bit in [18, 0, 38] {
        if bit == 0 {
            device.transfer_interrupt(&mut registers);
        } else {
            cause(stock, &mut registers, bit);
            device.interrupt(&mut registers);
        }
    }
    registers.writes.clear();
    stock.take_writes();
    stock.write_words(REQUEST, &[PACKET, 0]);
    cause(stock, &mut registers, 18);
    let ran = ran.and_then(|_| stock.call(PUMP, &[]));
    device.interrupt(&mut registers);
    case(String::new(), registers, stock, ran)
}

/// A standard request in the states "addressed" and "configured". Stock's answer is the handler's, then its effect.
fn request_check(random: &mut Random, stock: &Stock) -> Case {
    let (mut device, mut registers) = session(random, stock);
    let configured = random.one_in(2);
    configure(&mut device, &mut registers);
    if !configured {
        registers.setup = vec![0x0000_0900, 0];
        device.interrupt(&mut registers);
    }
    for register in [HOLD.0, CONTROL.0, ENDPOINTS_HIGH.0, ENDPOINTS_LOW.0, PATHS[2].0, FROM_HOST_HALT.0, TO_HOST_HALT.0, NOTICE_HALT.0] {
        let halt = [FROM_HOST_HALT.0, TO_HOST_HALT.0, NOTICE_HALT.0].contains(&register);
        let value = if halt { random.below(2) } else { random.below(0x1_0000) };
        registers.values.insert(register, value);
        stock.set_register(register, value);
    }
    for (register, value) in [(ADDRESS.0, 9), (CONFIGURATION.0, configured.into())] {
        registers.values.insert(register, value);
        stock.set_register(register, value);
    }

    let table = random.pick(&[(0u32, 2u32), (2, 0), (2, 1), (2, 9), (6, 0), (6, 1), (7, 0), (3, 0), (3, 5), (4, 0), (0, 0)]);
    let (kind, request) = random.pick(&[
        (0x80, 0), (0x81, 0), (0x82, 0), (0, 1), (2, 1), (2, 3), (0, 3), (0, 5), (0x80, 6), (0x80, 6), (0x80, 6), (0x80, 8), (0, 9), (0x81, 10), (1, 11), (0, 7), (0x82, 12), (0, 2), (0x21, 9), (0, 13),
    ]);
    let value = match request {
        6 => table.0 << 8 | table.1,
        5 => random.pick(&[0, 1, 77, 127]),
        1 | 3 => random.pick(&[0, 0, 1, 2]),
        9 => random.pick(&[0, 1, 1, 256]),
        _ => random.pick(&[0, 0, 0, 1]),
    };
    let index = match (kind & 0xf, request) {
        // Stock leaves the length of the control endpoint's state as it was.
        (2, 0) => random.pick(&[1, 0x82, 0x83, 4]),
        // Before the configuration stock refuses the second name of the control endpoint.
        (2, _) if configured => random.pick(&[0, 0x80, 1, 0x82, 0x83, 4]),
        (2, _) => random.pick(&[0, 1, 0x82, 0x83, 4]),
        (0, 3) => random.pick(&[0, 0x100, 0x200, 0x300, 0x400, 0x500, 1]),
        _ => random.pick(&[0, 0, 0, 1]),
    };
    let length = match request {
        6 => random.pick(&[4, 9, 18, 39, 255]),
        _ if random.one_in(4) => random.below(4),
        0 => 2,
        8 | 10 => 1,
        _ => 0,
    };
    let input = format!("{kind:#x} {request} {value:#x} {index:#x} {length} {}", if configured { "configured" } else { "addressed" });

    registers.writes.clear();
    stock.take_writes();
    registers.setup = vec![kind | request << 8 | value << 16, index | length << 16];
    cause(stock, &mut registers, 13);
    device.interrupt(&mut registers);
    let owned = if registers.writes.iter().any(|write| *write == DeviceWrite { address: CONTROL.0, value: 16 }) { Err(()) } else { Ok(answer(registers.writes)) };

    stock.write_words(SESSION, &[PTP]);
    stock.write_words(REQUEST, &[kind | request << 8, value, index, length]);
    stock.write_words(ANSWER, &[0, 0]);
    stock.write_words(CONTROL_BLOCK, &[0; 9]);
    let ran = stock.call(0x00d7_e910, &[REQUEST, ANSWER, ANSWER + 4]).and_then(|code| {
        if code & 15 == 2 {
            return Err(stock_compare::Fault("refused".into()));
        }
        stock.call(0x00d7_c20c, &[code, 0])
    });
    let stock = ran.map(|_| {
        let [at, bytes] = stock.words(ANSWER, 2)[..] else { unreachable!() };
        let mut writes = stock.take_writes();
        let bytes = stock.bytes(at, (bytes as u16).min(length as u16).into());
        let mut packet = Registers::default();
        put_packet(&mut packet, ToHost::Control, if kind & 0x80 == 0 { &[] } else { &bytes[..bytes.len().min(64)] });
        writes.extend(packet.writes);
        answer(writes)
    });
    Case { input, owned, stock }
}

/// The causes are the pump's, not the handler's.
fn answer(writes: Vec<DeviceWrite>) -> Requests {
    let mut effects = effects(writes);
    effects.truncate(effects.len() - 2);
    effects
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
