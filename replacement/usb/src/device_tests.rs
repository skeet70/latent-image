use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use crate::control::Bus;
use crate::descriptors::{Personality, Speed};
use crate::device::{Device, Event, Link, SendError, Then, Transaction, Transfer, TransferState};
use crate::port::register::*;
use crate::port::{BusAddress, Half, Port, ToHost, Word};
use crate::readback::{Abort, Area, Areas, Build, Memory, Window};

const AREAS: Areas = Areas::new(&[Area { start: 0x1000, end: 0x3000 }, Area { start: 0x3000, end: 0x3010 }, Area { start: 0x8000, end: 0xa000 }]);
const BAD_MEMORY: u32 = 0x9000;
const TO_HOST_BUFFERS: [ToHost; 3] = [ToHost::Control, ToHost::Bulk, ToHost::Notice];

fn byte_at(address: u32) -> u8 {
    (address ^ address >> 7 ^ address >> 13) as u8
}

/// The other tasks' last writes still lie in the cache.
type Dirty = Rc<Cell<bool>>;

struct Pattern(Dirty);

impl Memory for Pattern {
    fn copy(&self, window: Window, to: &mut [u8]) -> Result<(), Abort> {
        let start = window.address() & 0x3fff_ffff;
        if (start..start + window.bytes() as u32).contains(&BAD_MEMORY) {
            return Err(Abort);
        }
        let old = self.0.replace(true);
        to.iter_mut().zip(start..).for_each(|(place, address)| *place = if old { !byte_at(address) } else { byte_at(address) });
        Ok(())
    }
}

/// The controller as stock's code and the emulator's model describe it.
struct Controller {
    halves: BTreeMap<u32, u16>,
    words: BTreeMap<u32, u32>,
    causes: u64,
    transfer_line: bool,
    setup: VecDeque<u32>,
    control_data: VecDeque<u8>,
    bulk_data: VecDeque<u8>,
    part: usize,
    filling: [Vec<u8>; 3],
    packets: [VecDeque<Vec<u8>>; 3],
    refused: bool,
    cable: bool,
    stuck: bool,
    looks: u32,
    clock: bool,
    dirty: Dirty,
    speed: Speed,
}

impl Controller {
    fn new(speed: Speed) -> Self {
        Self {
            halves: BTreeMap::new(),
            words: BTreeMap::new(),
            causes: 0,
            transfer_line: false,
            setup: VecDeque::new(),
            control_data: VecDeque::new(),
            bulk_data: VecDeque::new(),
            part: 4,
            filling: Default::default(),
            packets: Default::default(),
            refused: false,
            cable: false,
            stuck: false,
            looks: 0,
            clock: false,
            dirty: Rc::new(Cell::new(true)),
            speed,
        }
    }

    fn get(&self, register: Half) -> u16 {
        self.halves.get(&register.0).copied().unwrap_or(0)
    }

    fn raise(&mut self, bit: u8) {
        self.causes |= 1 << bit;
    }

    fn waiting(&self) -> bool {
        let hidden = MASKS.into_iter().rev().fold(0, |bits, mask| bits << 16 | u64::from(self.get(mask)));
        self.causes & !hidden != 0
    }

    fn take(from: &mut VecDeque<u8>) -> u32 {
        u32::from_le_bytes(core::array::from_fn(|_| from.pop_front().unwrap_or(0)))
    }

    fn run_transfer(&mut self) {
        let word = |register: Word| self.words.get(&register.0).copied().unwrap_or(0);
        let (address, bytes) = (word(CHANNEL_ADDRESS), word(TO_HOST_BYTES));
        assert_eq!(word(CHANNEL_RUN[0]) & 1, 1, "the channel runs");
        assert!(!self.dirty.replace(true), "the computer gets what memory held before");
        assert_eq!(word(CHANNEL_BYTES), bytes.next_multiple_of(64));
        assert_eq!(word(CHANNEL_KIND) & 0x9070_3000, 0x9040_1000);
        let data: Vec<u8> = (address..address + bytes).map(byte_at).collect();
        self.packets[1].extend(data.chunks(self.speed.bulk_packet()).map(<[u8]>::to_vec));
        self.transfer_line = true;
        self.raise(38);
    }
}

impl Port for Controller {
    fn half(&mut self, register: Half) -> u16 {
        match register {
            SPEED => u16::from(self.speed == Speed::High) << 14,
            CONTROL_PACKET_BYTES => self.control_data.len() as u16,
            BULK_PACKET_BYTES => self.bulk_data.len() as u16,
            _ => match CAUSES.iter().position(|&cause| cause == register) {
                Some(index) => (self.causes >> (16 * index)) as u16,
                None => self.get(register),
            },
        }
    }

    fn set_half(&mut self, register: Half, value: u16) {
        self.halves.insert(register.0, value);
        if let Some(index) = ANSWERS.iter().position(|&answer| answer == register) {
            self.causes &= !(u64::from(!value) << (16 * index));
        }
        match register {
            PACKET_READY => {
                let index = value.trailing_zeros() as usize;
                let packet = core::mem::take(&mut self.filling[index]);
                assert!(packet.len() <= [64, self.speed.bulk_packet(), 32][index]);
                self.packets[index].push_back(packet);
            }
            CONTROL if value == 16 => self.refused = true,
            EMPTY if value & 1 != 0 => self.control_data.clear(),
            EMPTY if value & 8 != 0 => self.bulk_data.clear(),
            EMPTY if value & 32 != 0 => self.packets[1].clear(),
            _ => {}
        }
    }

    fn word(&mut self, register: Word) -> u32 {
        match register {
            LINK => u32::from(self.cable) << 31,
            SETUP => self.setup.pop_front().expect("two reads for a setup packet"),
            CONTROL_PACKET_WORDS => Self::take(&mut self.control_data),
            BULK_PACKET => {
                let word = Self::take(&mut self.bulk_data);
                if self.bulk_data.is_empty() {
                    self.causes &= !(1 << 2);
                }
                word
            }
            CHANNEL_STATE => {
                self.looks += 1;
                assert!(self.looks < 100_000, "the wait for a channel ends");
                u32::from(self.stuck)
            }
            _ => self.words.get(&register.0).copied().unwrap_or(0),
        }
    }

    fn set_word(&mut self, register: Word, value: u32) {
        self.words.insert(register.0, value);
        if let Some(index) = TO_HOST_BUFFERS.iter().position(|buffer| buffer.packet() == register) {
            self.filling[index].extend(&value.to_le_bytes()[..self.part]);
        }
        match register {
            PART_WORD => self.part = [4, 3, 2, 1][(value >> 17 & 7).checked_sub(4).map_or(0, |part| [1, 1, 2, 3][part as usize])],
            TRANSFER_START if value == 1 => self.run_transfer(),
            CHANNEL_DONE => self.transfer_line = false,
            _ => {}
        }
    }

    fn wait(&mut self, _: Duration) {}

    fn clock(&mut self, on: bool) {
        self.clock = on;
    }

    fn clean_cache(&mut self) {
        self.dirty.set(false);
    }
}

struct Computer {
    camera: Device<Pattern>,
    controller: Controller,
    now: Duration,
}

const fn milliseconds(count: u64) -> Duration {
    Duration::from_millis(count)
}

impl Computer {
    fn unplugged(personality: Personality, speed: Speed) -> Self {
        let controller = Controller::new(speed);
        let memory = Pattern(controller.dirty.clone());
        let mut computer = Self { camera: Device::new(personality, Build(0x0123_abcd), AREAS, memory), controller, now: Duration::ZERO };
        computer.camera.start(&mut computer.controller);
        computer
    }

    fn plugged(personality: Personality, speed: Speed) -> Self {
        let mut computer = Self::unplugged(personality, speed);
        computer.controller.cable = true;
        computer.pass(milliseconds(1100));
        assert!(matches!(computer.camera.link(), Link::On { .. }));
        computer
    }

    fn configured(personality: Personality, speed: Speed) -> Self {
        let mut computer = Self::plugged(personality, speed);
        computer.configure();
        computer
    }

    fn configure(&mut self) {
        assert_eq!(self.ask([0, 5, 9, 0, 0, 0, 0, 0]), Some(vec![]));
        assert_eq!(self.ask([0, 9, 1, 0, 0, 0, 0, 0]), Some(vec![]));
        while self.camera.event().is_some() {}
    }

    fn pass(&mut self, time: Duration) {
        let end = self.now + time;
        while self.now < end {
            self.now += milliseconds(1);
            self.camera.tick(&mut self.controller, self.now);
            self.settle();
        }
    }

    fn settle(&mut self) {
        for _ in 0..1000 {
            if self.controller.transfer_line {
                self.camera.transfer_interrupt(&mut self.controller);
            } else if self.controller.waiting() {
                self.camera.interrupt(&mut self.controller);
            } else {
                return;
            }
        }
        panic!("the interrupts do not end");
    }

    fn begin(&mut self, setup: [u8; 8]) {
        self.controller.refused = false;
        self.controller.packets[0].clear();
        self.controller.setup = setup.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
        self.controller.raise(13);
        self.settle();
        assert!(self.controller.setup.is_empty());
    }

    fn end(&mut self) {
        self.controller.raise(33);
        self.settle();
    }

    /// `None`: refused.
    fn ask(&mut self, setup: [u8; 8]) -> Option<Vec<u8>> {
        self.begin(setup);
        if self.controller.refused {
            assert!(self.controller.packets[0].is_empty());
            return None;
        }
        let length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        let mut data = Vec::new();
        loop {
            let packet = self.controller.packets[0].pop_front().expect("a packet is ready");
            data.extend(&packet);
            if setup[0] & 0x80 != 0 {
                self.controller.raise(1);
                self.settle();
            }
            if packet.len() < 64 || data.len() >= length {
                break;
            }
        }
        assert!(self.controller.packets[0].is_empty(), "nothing after the end");
        self.end();
        Some(data)
    }

    fn cancel(&mut self, data: &[u8]) -> bool {
        self.begin([0x21, 0x64, 0, 0, 0, 0, 6, 0]);
        assert_eq!(self.controller.get(HOLD) & 4, 0);
        self.controller.control_data = data.iter().copied().collect();
        self.controller.raise(0);
        self.settle();
        let accepted = self.controller.packets[0].pop_front() == Some(vec![]);
        self.end();
        accepted
    }

    fn read(&mut self, address: u32, bytes: u16) -> Option<Vec<u8>> {
        let [a, b, c, d] = address.to_le_bytes();
        let [low, high] = bytes.to_le_bytes();
        self.ask([0xc0, b'M', a, b, c, d, low, high])
    }

    /// Until a short packet.
    fn receive(&mut self) -> Vec<u8> {
        let mut data = Vec::new();
        loop {
            self.controller.raise(18);
            self.settle();
            let Some(packet) = self.controller.packets[1].pop_front() else { panic!("nothing to receive") };
            data.extend(&packet);
            if self.controller.packets[1].is_empty() {
                self.controller.raise(3);
                self.settle();
            }
            if packet.len() < self.controller.speed.bulk_packet() {
                return data;
            }
        }
    }

    fn give(&mut self, packet: &[u8]) {
        self.controller.bulk_data = packet.iter().copied().collect();
        self.controller.raise(2);
        self.settle();
    }
}

const BOTH: [Speed; 2] = [Speed::Full, Speed::High];

#[test]
fn a_cable_counts_after_a_second_and_a_loose_plug_starts_again() {
    let mut computer = Computer::unplugged(Personality::Camera, Speed::High);
    assert!(!computer.controller.clock);
    computer.controller.cable = true;
    computer.pass(milliseconds(900));
    computer.controller.cable = false;
    computer.pass(milliseconds(1));
    computer.controller.cable = true;
    computer.pass(milliseconds(900));
    assert_eq!(computer.controller.get(POWER) & 6, 0);
    computer.pass(milliseconds(200));
    assert_eq!(computer.controller.get(POWER) & 6, 6);
    assert!(computer.controller.clock);
}

#[test]
fn a_cable_in_at_the_start_needs_no_second_plugging() {
    let mut computer = Computer { controller: Controller { cable: true, ..Controller::new(Speed::High) }, ..Computer::unplugged(Personality::Camera, Speed::High) };
    computer.camera = Device::new(Personality::Camera, Build(1), AREAS, Pattern(computer.controller.dirty.clone()));
    computer.camera.start(&mut computer.controller);
    assert!(computer.controller.clock);
    computer.pass(milliseconds(1100));
    computer.configure();
}

#[test]
fn a_pulled_cable_ends_everything_and_the_next_one_works() {
    for by_interrupt in [true, false] {
        let mut computer = Computer::configured(Personality::Camera, Speed::High);
        computer.controller.cable = false;
        if by_interrupt {
            computer.controller.raise(46);
            computer.settle();
        } else {
            computer.pass(milliseconds(150));
            assert_eq!(computer.camera.bus(), Bus::Configured);
            computer.pass(milliseconds(20));
        }
        assert_eq!(computer.camera.bus(), Bus::Default);
        assert_eq!(computer.camera.event(), Some(Event::Reset));
        computer.pass(milliseconds(210));
        assert_eq!(computer.camera.link(), Link::Absent);
        assert!(!computer.controller.clock);
        assert_eq!(computer.controller.get(POWER), 0);
        computer.controller.cable = true;
        computer.pass(milliseconds(1100));
        computer.configure();
        assert_eq!(computer.read(0x1000, 4).unwrap().len(), 4);
    }
}

#[test]
fn the_switch_off_leaves_the_bus_in_every_state_for_good() {
    let states: [fn(&mut Computer); 4] = [
        |computer| computer.controller.cable = false,
        |computer| computer.pass(milliseconds(500)),
        |computer| computer.pass(milliseconds(1002)),
        |computer| computer.pass(milliseconds(1100)),
    ];
    for enter in states {
        let mut computer = Computer::unplugged(Personality::Camera, Speed::High);
        computer.controller.cable = true;
        computer.pass(milliseconds(1));
        enter(&mut computer);
        computer.camera.stop(&mut computer.controller);
        computer.pass(milliseconds(2000));
        assert_eq!(computer.camera.link(), Link::Off);
        assert_eq!(computer.controller.get(POWER) & 6, 0);
        assert!(!computer.controller.clock || computer.controller.get(CONTROL) & 2 != 0);
    }
}

fn stocks_configuration(speed: Speed) -> Vec<u8> {
    let (from_host, notice) = if speed == Speed::High { (1, 11) } else { (0, 100) };
    let [low, high] = (speed.bulk_packet() as u16).to_le_bytes();
    let mut bytes = vec![9, 2, 0x27, 0, 1, 1, 0, 0xc0, 0x19, 9, 4, 0, 0, 3, 6, 1, 1, 0];
    bytes.extend([7, 5, 0x01, 2, low, high, from_host, 7, 5, 0x82, 2, low, high, 0, 7, 5, 0x83, 3, 0x20, 0, notice]);
    bytes
}

#[test]
fn a_computer_reads_the_descriptors_of_both_devices() {
    for speed in BOTH {
        let mut camera = Computer::plugged(Personality::Camera, speed);
        let device = camera.ask([0x80, 6, 0, 1, 0, 0, 64, 0]).unwrap();
        assert_eq!(device, [18, 1, 0, 2, 0, 0, 0, 64, 0xcb, 4, 0xb6, 2, 2, 0x5a, 0, 2, 0, 1]);
        assert_eq!(camera.ask([0x80, 6, 0, 2, 0, 0, 255, 0]).unwrap(), stocks_configuration(speed));
        assert_eq!(camera.ask([0x80, 6, 0, 2, 0, 0, 9, 0]).unwrap(), stocks_configuration(speed)[..9]);
        let mut other = stocks_configuration(if speed == Speed::High { Speed::Full } else { Speed::High });
        other[1] = 7;
        assert_eq!(camera.ask([0x80, 6, 0, 7, 0, 0, 255, 0]).unwrap(), other);
        assert_eq!(camera.ask([0x80, 6, 0, 6, 0, 0, 10, 0]).unwrap(), [10, 6, 0, 2, 0, 0, 0, 64, 1, 0]);
        assert_eq!(camera.ask([0x80, 6, 0, 3, 0, 0, 255, 0]).unwrap(), [4, 3, 9, 4]);
        let name = camera.ask([0x80, 6, 2, 3, 9, 4, 255, 0]).unwrap();
        assert_eq!(usize::from(name[0]), name.len());
        assert_eq!(name[2..].chunks(2).map(|pair| char::from(pair[0])).collect::<String>(), "X-M1 latent-image 0123abcd");
        assert_eq!(camera.ask([0x80, 6, 1, 3, 9, 4, 255, 0]), None);

        let mut readback = Computer::plugged(Personality::Readback, speed);
        assert_eq!(readback.ask([0x80, 6, 0, 1, 0, 0, 18, 0]).unwrap()[8..14], [0xcb, 4, 0x80, 0xff, 1, 0x5a]);
        assert_eq!(readback.ask([0x80, 6, 0, 2, 0, 0, 255, 0]).unwrap(), [9, 2, 18, 0, 1, 1, 0, 0xc0, 25, 9, 4, 0, 0, 0, 255, 255, 255, 0]);
    }
}

#[test]
fn memory_comes_back_whole_at_every_length_and_edge() {
    for (personality, speed) in [(Personality::Readback, Speed::High), (Personality::Camera, Speed::Full)] {
        let mut computer = Computer::plugged(personality, speed);
        for bytes in (1..=200).chain([255, 256, 1000, 4032, 4095, 4096]) {
            for start in [0x1000, 0x1001, 0x3000 - u32::from(bytes), 0x4000_1000] {
                let expected: Vec<u8> = (start & 0xffff..).take(bytes.into()).map(byte_at).collect();
                assert_eq!(computer.read(start, bytes), Some(expected), "{start:#x} {bytes}");
            }
        }
        for (start, bytes) in [
            (0x0fff, 2),
            (0x1000, 0),
            (0x1000, 4097),
            (0x2fff, 2),
            (0x3000, 17),
            (0x7fff, 1),
            (0xa000, 1),
            (0x9fff, 2),
            (0x4000_0fff, 2),
            (0x8000_1000, 1),
            (0xfff5_4000, 4),
            (0xffff_ffff, 2),
        ] {
            assert_eq!(computer.read(start, bytes), None, "{start:#x} {bytes}");
        }
        let reads = computer.camera.record().reads;
        assert_eq!((reads.refused, reads.aborted), (12, 0));
        assert_eq!(computer.read(BAD_MEMORY - 4, 8), None);
        assert_eq!(computer.camera.record().reads.aborted, 1);
        assert_eq!(computer.read(BAD_MEMORY - 4, 4).unwrap().len(), 4);
    }
}

#[test]
fn a_computer_learns_who_answers_and_what_it_may_read() {
    let mut computer = Computer::plugged(Personality::Readback, Speed::High);
    computer.read(0x1000, 8);
    computer.read(0, 8);
    let identity = computer.ask([0xc0, b'I', 0, 0, 0, 0, 32, 0]).unwrap();
    assert_eq!(identity[..8], *b"XM1READ1");
    let words: Vec<u32> = identity[8..].chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
    assert_eq!(words, [0x0123_abcd, 4096, 2, 1, 0, 0]);
    let areas = computer.ask([0xc0, b'T', 0, 0, 0, 0, 0, 16]).unwrap();
    assert_eq!(areas.len(), 24);
    assert_eq!(areas[16..], [0, 0x80, 0, 0, 0, 0xa0, 0, 0]);
}

#[test]
fn the_control_endpoint_is_held_after_an_answer() {
    let mut computer = Computer::plugged(Personality::Readback, Speed::High);
    for by_one in [true, false] {
        computer.begin([0xc0, b'M', 0, 0x10, 0, 0, 8, 0]);
        computer.controller.raise(1);
        if by_one {
            computer.settle();
        }
        computer.controller.raise(33);
        computer.settle();
        assert_ne!(computer.controller.get(HOLD) & 4, 0);
    }
}

#[test]
fn eight_areas_end_with_an_empty_packet() {
    static ROWS: [Area; 8] = {
        let mut rows = [Area { start: 0, end: 4 }; 8];
        let mut row = 0;
        while row < 8 {
            rows[row] = Area { start: 16 * row as u32, end: 16 * row as u32 + 4 };
            row += 1;
        }
        rows
    };
    let mut computer = Computer::plugged(Personality::Readback, Speed::High);
    let mut camera = Device::new(Personality::Readback, Build(1), Areas::new(&ROWS), Pattern(computer.controller.dirty.clone()));
    camera.start(&mut computer.controller);
    computer.camera = camera;
    computer.pass(milliseconds(1100));
    assert_eq!(computer.ask([0xc0, b'T', 0, 0, 0, 0, 0, 16]).unwrap().len(), 64);
}

#[test]
fn only_the_known_requests_are_answered() {
    let states: [(fn() -> Computer, bool); 3] = [
        (|| Computer::plugged(Personality::Camera, Speed::High), false),
        (|| Computer::configured(Personality::Camera, Speed::High), true),
        (|| Computer::configured(Personality::Readback, Speed::High), false),
    ];
    for (make, copying) in states {
        let mut computer = make();
        let configured = computer.camera.bus() == Bus::Configured;
        for kind in 0..=255u8 {
            for request in 0..=255u8 {
                let length = match (kind, request) {
                    (0x80 | 0x81, 0) => 2,
                    (0x80, 8) | (0x81, 10) => 1,
                    (0x80, 6) | (0xc0, _) | (_, b'M' | b'I' | b'T') => 32,
                    (0xa1, _) => 4,
                    _ => 0,
                };
                // The test signal, the address and the configuration change what follows.
                if matches!((kind, request), (0, 3 | 5 | 9)) {
                    continue;
                }
                let value = match (kind, request) {
                    (0, 1) => [2, 0],
                    (0x80, 6) => [0, 1],
                    (_, b'M') => [0, 0x10],
                    _ => [0, 0],
                };
                computer.pass(milliseconds(1));
                let answered = computer.ask([kind, request, value[0], value[1], 0, 0, length, 0]).is_some();
                let expected = matches!((kind, request), (0x80, 0 | 6) | (0, 1) | (0xc0, b'M' | b'I' | b'T'))
                    || configured && matches!((kind, request), (0x80, 8) | (0x81, 0 | 10) | (2, 1 | 3) | (1, 11))
                    || copying && matches!((kind, request), (0x21, 0x66) | (0xa1, 0x67));
                assert_eq!(answered, expected, "{kind:#x} {request:#x}");
            }
        }
    }
}

#[test]
fn a_halted_endpoint_says_so_until_it_is_cleared() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    for endpoint in [0x01, 0x82, 0x83] {
        assert_eq!(computer.ask([2, 3, 0, 0, endpoint, 0, 0, 0]), Some(vec![]));
        assert_eq!(computer.ask([0x82, 0, 0, 0, endpoint, 0, 2, 0]), Some(vec![1, 0]));
        assert_eq!(computer.ask([2, 1, 0, 0, endpoint, 0, 0, 0]), Some(vec![]));
        assert_eq!(computer.ask([0x82, 0, 0, 0, endpoint, 0, 2, 0]), Some(vec![0, 0]));
    }
    assert_eq!(computer.ask([2, 3, 0, 0, 0x02, 0, 0, 0]), None);
}

fn transfer(at: u32, bytes: u32, speed: Speed) -> Transfer {
    Transfer { at: BusAddress(0x4000_0000 | at), bytes, empty_packet: bytes as usize % speed.bulk_packet() == 0 }
}

#[test]
fn bulk_data_arrives_whole_with_an_empty_packet_after_a_full_one() {
    for speed in BOTH {
        let mut computer = Computer::configured(Personality::Camera, speed);
        for bytes in [1, 12, 63, 64, 65, 500, 511, 512, 513, 1024, 4000, 0x10_0000] {
            computer.camera.send(&mut computer.controller, transfer(0x100, bytes, speed)).unwrap();
            assert_eq!(computer.camera.send(&mut computer.controller, transfer(0x100, 1, speed)), Err(SendError::Busy));
            assert_eq!(computer.camera.event(), None);
            let expected: Vec<u8> = (0x100..0x100 + bytes).map(byte_at).collect();
            assert_eq!(computer.receive(), expected);
            assert_eq!(computer.camera.event(), Some(Event::Sent));
            computer.controller.raise(3);
            assert!(!computer.controller.waiting(), "an empty buffer costs no interrupts");
        }
        for bad in [Transfer { at: BusAddress(2), bytes: 4, empty_packet: false }, transfer(0, 0, speed), transfer(0, 0x10_0001, speed)] {
            assert_eq!(computer.camera.send(&mut computer.controller, bad), Err(SendError::BadTransfer));
        }
    }
}

#[test]
fn a_waiting_computer_costs_no_interrupts() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    computer.controller.raise(18);
    assert!(!computer.controller.waiting());
    computer.camera.send(&mut computer.controller, transfer(0, 100, Speed::High)).unwrap();
    assert!(computer.controller.waiting());
}

#[test]
fn a_packet_waits_for_the_one_before_it() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    computer.give(&[1, 2, 3]);
    computer.give(&[4; 512]);
    assert_eq!(computer.camera.packet(), Some(&[1, 2, 3][..]));
    computer.camera.release_packet(&mut computer.controller);
    computer.settle();
    assert_eq!(computer.camera.packet(), Some(&[4; 512][..]));
    computer.camera.release_packet(&mut computer.controller);
    assert_eq!(computer.camera.packet(), None);
}

#[test]
fn reads_go_on_beside_a_transfer() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    computer.camera.send(&mut computer.controller, transfer(0x200, 3000, Speed::High)).unwrap();
    assert_eq!(computer.read(0x2000, 300).unwrap().len(), 300);
    assert_eq!(computer.receive().len(), 3000);
}

#[test]
fn a_bus_reset_or_no_configuration_at_any_moment_leaves_a_device_that_can_be_used_again() {
    let moments: [fn(&mut Computer); 5] = [
        |_| {},
        |computer| computer.begin([0xc0, b'M', 0, 0x10, 0, 0, 0, 16]),
        |computer| computer.begin([0x21, 0x64, 0, 0, 0, 0, 6, 0]),
        |computer| {
            computer.camera.send(&mut computer.controller, transfer(0, 5000, Speed::High)).unwrap();
            computer.controller.raise(18);
            computer.settle();
        },
        |computer| computer.give(&[1; 40]),
    ];
    for (moment, by_request) in moments.into_iter().flat_map(|moment| [(moment, false), (moment, true)]) {
        let mut computer = Computer::configured(Personality::Camera, Speed::High);
        moment(&mut computer);
        if by_request {
            assert_eq!(computer.ask([0, 9, 0, 0, 0, 0, 0, 0]), Some(vec![]));
            assert_eq!(computer.camera.bus(), Bus::Addressed);
        } else {
            computer.controller.raise(44);
            computer.settle();
            assert_eq!(computer.camera.bus(), Bus::Default);
            computer.controller.packets[0].clear();
            computer.controller.raise(1);
            computer.settle();
            assert!(computer.controller.packets[0].is_empty(), "the old answer is gone");
        }
        assert_eq!(computer.camera.event(), Some(Event::Reset));
        assert_eq!(computer.camera.packet(), None);
        assert_eq!(computer.camera.send(&mut computer.controller, transfer(0, 4, Speed::High)), Err(SendError::NotConfigured));
        computer.controller.packets = Default::default();
        computer.configure();
        computer.camera.send(&mut computer.controller, transfer(0, 77, Speed::High)).unwrap();
        assert_eq!(computer.receive().len(), 77);
    }
}

#[test]
fn a_cancel_drops_the_transfer_and_names_the_transaction() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    computer.camera.set_transfer_state(TransferState::Busy);
    assert_eq!(computer.ask([0xa1, 0x67, 0, 0, 0, 0, 20, 0]), Some(vec![4, 0, 0x19, 0x20]));
    computer.camera.send(&mut computer.controller, transfer(0, 5000, Speed::High)).unwrap();
    assert!(computer.cancel(&[1, 0x40, 9, 0, 0, 0x80]));
    assert_eq!(computer.camera.event(), Some(Event::Cancelled(Transaction(0x8000_0009))));
    assert_eq!(computer.camera.event(), None);
    assert_eq!(computer.ask([0xa1, 0x67, 0, 0, 0, 0, 4, 0]), Some(vec![4, 0, 0x1f, 0x20]));
    computer.camera.send(&mut computer.controller, transfer(0, 5, Speed::High)).unwrap();
    assert_eq!(computer.receive().len(), 5);
    assert!(!computer.cancel(&[1, 0x40, 9]));
    assert_eq!(computer.camera.event(), Some(Event::Sent));
    assert_eq!(computer.camera.event(), None);
}

#[test]
fn a_channel_that_does_not_stop_costs_one_new_start_and_then_usb() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    let reset_in_a_transfer = |computer: &mut Computer| {
        computer.camera.send(&mut computer.controller, transfer(0, 5000, Speed::High)).unwrap();
        computer.controller.stuck = true;
        computer.controller.raise(18);
        computer.camera.interrupt(&mut computer.controller);
        computer.controller.raise(44);
        computer.camera.interrupt(&mut computer.controller);
        computer.controller.stuck = false;
        computer.controller.causes = 0;
        computer.settle();
    };
    reset_in_a_transfer(&mut computer);
    assert!(matches!(computer.camera.link(), Link::Leaving { then: Then::Wait, .. }));
    computer.pass(milliseconds(1500));
    computer.configure();
    reset_in_a_transfer(&mut computer);
    computer.pass(milliseconds(5000));
    assert_eq!(computer.camera.link(), Link::Off);
    assert!(!computer.controller.clock);
    assert_eq!(computer.camera.record().stuck_channels, 2);
}

#[test]
fn a_storm_of_interrupts_ends_with_usb_off_and_the_line_quiet() {
    let mut computer = Computer::configured(Personality::Readback, Speed::High);
    for _ in 0..=10_000 {
        computer.controller.raise(31);
        computer.camera.interrupt(&mut computer.controller);
    }
    assert!(!computer.controller.waiting());
    computer.pass(milliseconds(3000));
    assert_eq!(computer.camera.link(), Link::Off);
    assert_eq!(computer.camera.record().storms, 1);
}

#[test]
fn a_notice_is_lost_while_the_last_one_waits() {
    let mut computer = Computer::configured(Personality::Camera, Speed::High);
    assert!(computer.camera.notify(&mut computer.controller, &[7; 16]));
    assert!(!computer.camera.notify(&mut computer.controller, &[8; 16]));
    assert_eq!(computer.controller.packets[2].pop_front(), Some(vec![7; 16]));
    computer.controller.raise(4);
    computer.settle();
    assert!(computer.camera.notify(&mut computer.controller, &[9; 16]));
}
