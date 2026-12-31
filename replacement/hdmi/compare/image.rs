//! `hdmi-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: the image's driver and stock's, from the cable to the picture.

mod shared;

use std::process::ExitCode;

use stock_compare::task::Task;
use stock_compare::{DeviceWrite, Fault, PlacedCheck, Random, Requests, Stock};
use xm1_hdmi::capabilities::BLOCK_BYTES;
use xm1_hdmi::transmitter::register;

use shared::{first_block, further_block, without_sound, STAGE, TRANSMITTER};

type Case = stock_compare::Case<Fault>;

const CHECKS: [PlacedCheck<Fault>; 1] = [("sessions", sessions_check, 1500)];

const PADS: u32 = 0xfff8_9000;
/// No device of the camera: calls are stored here.
const LOG: u32 = 0xfff7_0000;
const NOTIFIED: u32 = LOG;

const CABLE_CHANGED: u32 = 0x7001_3000;
const RESULT: u32 = CABLE_CHANGED + 0x10;
const CONFIGURATION: u32 = 0x7002_0000;

const STATE: u32 = 0x0093_a760;
const STATE_WORDS: usize = 43;

const CREATE: u32 = 0x006c_e82c;
const SHOW: u32 = 0x006c_e84c;
const HIDE: u32 = 0x006c_e860;
const SOURCE: u32 = 0x006c_e870;

const CABLE_PIN: u32 = PADS + 0x14;
const NO_CABLE: u32 = 1 << 1;
const SENSE: u32 = TRANSMITTER + 0x37c;
const RECEIVER: u32 = 1 << 6;
const OUTCOME: u32 = TRANSMITTER + 0x250;
const LINES: u32 = TRANSMITTER + 0x2dc;
const SEGMENT: u32 = TRANSMITTER + 0x310;
const OFFSET: u32 = TRANSMITTER + 0x314;
const WINDOW: u32 = STAGE + 0x200;

fn prepare(stock: &mut Stock) {
    const NO_ERROR: u32 = 0xe3a0_0000;
    const BACK: u32 = 0xe12f_ff1e;
    for page in [TRANSMITTER, STAGE, PADS, LOG] {
        stock.add_devices(page);
    }
    stock.write_words(0x0096_ca50, &[CONFIGURATION]);
    Task::prepare(stock);
    // The clock gate.
    stock.answer(0x0064_9c4c, 0);
    // ldr r3, [pc, #12]; ldr r2, [r0]; str r2, [r3]
    stock.write_words(0x0072_b680, &[0xe59f_300c, 0xe590_2000, 0xe583_2000, NO_ERROR, BACK, NOTIFIED]);
    // The handle becomes 1: ldr r0, [pc, #20]; str r1, [r0]; mov r0, #1; str r0, [r2]; mov r0, #0
    stock.write_words(0x0064_e918, &[0xe59f_0014, 0xe580_1000, 0xe3a0_0001, 0xe582_0000, NO_ERROR, BACK, 0, CABLE_CHANGED]);
    // ldr r1, [pc, #8]; mov r0, #0; str r0, [r1]
    stock.write_words(0x0064_eb20, &[0xe59f_1008, NO_ERROR, 0xe581_0000, BACK, CABLE_CHANGED]);
    for (call, log) in [(0x0072_3ffc, 8), (0x0069_b9c4, 12), (0x0072_3ce8, 16)] {
        stock.log_calls(call, LOG + log);
    }
}

#[derive(Clone, Debug)]
struct Television {
    blocks: Vec<[u8; BLOCK_BYTES]>,
    lines_free: bool,
    /// Requests that fail before one succeeds.
    failures: u32,
}

#[derive(Clone, Copy, Debug)]
enum Event {
    /// Polls with the television in this state.
    Polls { cable: bool, receiver: bool, count: u32 },
    CableChanged,
    Show,
    Hide,
}

struct Session<'a> {
    machine: &'a Stock,
    television: &'a Television,
    failures: u32,
    task: Task<'a>,
}

impl<'a> Session<'a> {
    fn new(machine: &'a Stock, television: &'a Television) -> Result<Self, Fault> {
        machine.write_words(STATE, &[0; STATE_WORDS]);
        machine.write_words(CABLE_CHANGED, &[0]);
        Ok(Self { machine, television, failures: television.failures, task: Task::new(machine, CREATE, &[0])? })
    }

    /// The writes since the last call. A request for a block is answered.
    fn settle(&mut self) -> Requests {
        let mut writes = Vec::new();
        for write in self.task.take_posts(self.machine.take_writes()) {
            match write.address {
                SEGMENT => {
                    self.answer();
                    writes.push(write);
                }
                // The sound's bit: stock lets the sound through.
                address if address == register::MUTE.0 => writes.push(DeviceWrite { value: write.value | 2, ..write }),
                _ => writes.push(write),
            }
        }
        without_sound(writes).into_iter().map(|write| vec![write.address, write.value]).collect()
    }

    fn answer(&mut self) {
        let index = 2 * self.machine.register(SEGMENT) as usize + self.machine.register(OFFSET) as usize / BLOCK_BYTES;
        let failed = self.failures > 0;
        self.failures = self.failures.saturating_sub(1);
        self.machine.set_register(OUTCOME, if failed { 2 } else { 4 });
        for (at, &byte) in self.television.blocks.get(index).into_iter().flatten().enumerate() {
            self.machine.set_register(WINDOW + 4 * at as u32, byte.into());
        }
    }

    fn deliver(&mut self) -> Result<Requests, Fault> {
        let mut seen = self.settle();
        while let Some(message) = self.task.next_message() {
            self.task.deliver(message)?;
            seen.extend(self.settle());
        }
        Ok(seen)
    }

    fn cable_handler(&self) -> Option<u32> {
        Some(self.machine.words(CABLE_CHANGED, 1)[0]).filter(|&handler| handler != 0)
    }

    fn event(&mut self, event: Event) -> Result<Requests, Fault> {
        let mut seen = Vec::new();
        match event {
            Event::Polls { cable, receiver, count } => {
                self.machine.set_register(CABLE_PIN, if cable { 0 } else { NO_CABLE });
                self.machine.set_register(SENSE, if receiver { RECEIVER } else { 0 });
                for _ in 0..count {
                    let Some((handler, _)) = self.task.timer() else { break };
                    self.machine.call_beside(handler, &[])?;
                    seen.extend(self.deliver()?);
                }
            }
            Event::CableChanged => {
                if let Some(handler) = self.cable_handler() {
                    self.machine.call_beside(handler, &[])?;
                    seen.extend(self.deliver()?);
                }
            }
            Event::Show | Event::Hide => {
                self.machine.call_beside(if matches!(event, Event::Show) { SHOW } else { HIDE }, &[])?;
                self.settle();
                seen.push(vec![self.machine.register(register::MUTE.0) | 2]);
            }
        }
        self.machine.call_beside(SOURCE, &[RESULT])?;
        seen.push(vec![self.machine.words(RESULT, 1)[0], self.task.timer().map_or(0, |(_, time)| time), self.cable_handler().is_some().into()]);
        Ok(seen)
    }
}

fn run(machine: &Stock, television: &Television, events: &[Event]) -> Result<Requests, Fault> {
    let mut session = Session::new(machine, television)?;
    let mut seen = session.deliver()?;
    for &event in events {
        seen.push(vec![]);
        seen.extend(session.event(event)?);
    }
    Ok(seen)
}

fn sessions_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let further = random.below(4) as u8;
    let blocks = std::iter::once(first_block(further, random)).chain((0..further).map(|index| further_block(index == 0, random)).collect::<Vec<_>>()).collect();
    let television = Television { blocks, lines_free: !random.one_in(6), failures: random.pick(&[0, 0, 0, 1, 3, 4, 5]) };
    let events: Vec<Event> = (0..random.within(2, 12))
        .map(|_| match random.below(8) {
            0 => Event::CableChanged,
            1 => Event::Show,
            2 => Event::Hide,
            3 => Event::Polls { cable: false, receiver: random.one_in(2), count: random.within(1, 8) },
            4 => Event::Polls { cable: true, receiver: false, count: random.within(1, 8) },
            _ => Event::Polls { cable: true, receiver: true, count: random.within(1, 30) },
        })
        .collect();
    let registers: Vec<(u32, u32)> = [TRANSMITTER, STAGE].iter().flat_map(|page| (0..0x400).step_by(4).map(move |offset| page + offset)).map(|address| (address, random.below(u32::MAX))).collect();
    let option = random.below(256) as u8;
    for machine in [stock, owned] {
        for &(address, value) in &registers {
            machine.set_register(address, value);
        }
        machine.set_register(LINES, if television.lines_free { 3 } else { 1 });
        machine.set_register(OUTCOME, 0);
        machine.write(CONFIGURATION + 0x1197, &[0]);
        machine.write(CONFIGURATION + 0x119a, &[option]);
        machine.take_writes();
    }
    Case { input: format!("{events:?} free {} failures {} further {further}", television.lines_free, television.failures), owned: run(owned, &television, &events), stock: run(stock, &television, &events) }
}

fn main() -> ExitCode {
    stock_compare::run_placed(&CHECKS, prepare)
}
