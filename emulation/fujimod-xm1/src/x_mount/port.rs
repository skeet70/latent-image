//! Serial port 2 with its two DMA channels: a transfer runs both ways at once and ends with one interrupt.

use super::BYTE_TICKS;
use serde::{Deserialize, Serialize};

pub(crate) const PORT: u64 = 0xfff8_4080;
pub(crate) const PORT_BYTES: u64 = 0x24;
const CHANNELS: [u64; 2] = [0xfff0_2080, 0xfff0_20c0];
pub(crate) const CHANNEL_BYTES: u64 = 0x40;
pub(crate) const TRANSMIT_CHANNEL: u64 = CHANNELS[0];
pub(crate) const RECEIVE_CHANNEL: u64 = CHANNELS[1];

const CONTROL: u64 = 0;
const CLOCK: u64 = 4;
const INTERRUPTS: u64 = 8;
const FLAGS: u64 = 0xc;
const LEVELS: [u64; 2] = [0x10, 0x14];
const RECEIVE: u64 = 0x18;
const TRANSMIT: u64 = 0x1c;
const REQUESTS: u64 = 0x20;
const ENABLE: u32 = 0x80;
const BUSY: u32 = 1;
const FIFO_RESET: u32 = 0x1000_0000;

/// Control, clock, interrupts and DMA requests as stock's descriptor 13 and its transfer at `0x64c61c` set them.
const LENS_FORMAT: [(u64, u32, u32); 4] = [(CONTROL, !0x81, 0x40), (CLOCK, u32::MAX, 8), (INTERRUPTS, 0x0909_0000, 0x0909_0000), (REQUESTS, 0x700, 0x400)];

const COUNT: usize = 2;
const STATUS: usize = 9;
const COMMAND: usize = 10;
const MODE: usize = 11;
const RUNS: u32 = 5;
const DONE: u32 = 0x40;
const HALT: u32 = 0x108;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction { Transmit, Receive }
impl Direction {
    const ALL: [Self; 2] = [Self::Transmit, Self::Receive];
    /// The channel's number stands in the lowest three bits.
    fn mode(self) -> u32 {
        match self { Self::Transmit => 0x0320_0168 | 2, Self::Receive => 0x0210_0160 | 3 }
    }
    /// The word that names the port, and the port's register.
    fn port_end(self) -> (usize, u32) {
        match self { Self::Transmit => (1, (PORT + TRANSMIT) as u32), Self::Receive => (0, (PORT + RECEIVE) as u32) }
    }
    fn memory_end(self) -> usize { 1 - self.port_end().0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Register { Port(u64), Channel(Direction, usize) }
impl Register {
    pub(crate) fn at(address: u64, width: u8) -> Option<Self> {
        if width != 4 || address % 4 != 0 { return None; }
        if (PORT..PORT + PORT_BYTES).contains(&address) { return Some(Self::Port(address - PORT)); }
        Direction::ALL.into_iter().zip(CHANNELS).find(|(_, base)| (*base..base + CHANNEL_BYTES).contains(&address))
            .map(|(direction, base)| Self::Channel(direction, ((address - base) / 4) as usize))
    }
    /// The mode word that gives channel 2 to this port, or takes it away.
    pub(crate) fn claims(self, value: u32) -> Option<bool> { (self == Self::Channel(Direction::Transmit, MODE)).then(|| value == Direction::Transmit.mode()) }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Transfer {
    begin: u64,
    pub(crate) source: u64,
    pub(crate) target: u64,
    pub(crate) bytes: usize,
    /// Bytes from here on have no lens behind them.
    cut: Option<usize>,
}
impl Transfer {
    pub(crate) fn due(&self) -> u64 { self.begin + self.bytes as u64 * BYTE_TICKS }
    pub(crate) fn middle(&self) -> u64 { self.begin + (self.bytes / 2) as u64 * BYTE_TICKS }
    pub(crate) fn cut_at(&mut self, now: u64) { self.cut.get_or_insert(((now - self.begin) / BYTE_TICKS) as usize); }
    pub(crate) fn whole(&self) -> usize { self.cut.unwrap_or(self.bytes) }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct SerialPort {
    registers: [u32; 9],
    channels: [[u32; 16]; 2],
    transfer: Option<Transfer>,
    transfers: u64,
}

impl SerialPort {
    pub(crate) fn transfer(&self) -> Option<&Transfer> { self.transfer.as_ref() }
    pub(crate) fn transfer_mut(&mut self) -> Option<&mut Transfer> { self.transfer.as_mut() }
    pub(crate) fn transfers(&self) -> u64 { self.transfers }

    pub(crate) fn read(&self, register: Register) -> Result<u32, String> {
        Ok(match register {
            Register::Port(CONTROL) => self.registers[0] | if self.transfer.is_some() { BUSY } else { 0 },
            Register::Port(offset @ (RECEIVE | TRANSMIT)) => return Err(format!("the lens port's data register {offset:#x} is read by the processor")),
            Register::Port(offset) => self.registers[(offset / 4) as usize],
            Register::Channel(direction, word) => self.channels[direction as usize][word],
        })
    }

    pub(crate) fn write(&mut self, now: u64, register: Register, value: u32) -> Result<(), String> {
        match register {
            Register::Port(RECEIVE | TRANSMIT) => return Err("the lens port's data register is written by the processor".into()),
            Register::Port(FLAGS) => self.registers[3] &= !(value & 0xffff),
            Register::Port(offset) => {
                self.registers[(offset / 4) as usize] = value & !if offset == CONTROL { BUSY } else { 0 };
                if offset == CONTROL && value & ENABLE == 0 || offset == INTERRUPTS && value & FIFO_RESET != 0 { self.transfer = None; }
            }
            Register::Channel(direction, COMMAND) => {
                let channel = &mut self.channels[direction as usize];
                channel[COMMAND] = value;
                if value & HALT != 0 {
                    channel[STATUS] = 0;
                    self.transfer = None;
                } else if value == 1 {
                    channel[STATUS] = RUNS;
                } else {
                    return Err(format!("DMA command {value:#x} on a lens channel is unknown"));
                }
            }
            Register::Channel(_, STATUS) => return Err("a DMA status is written".into()),
            Register::Channel(direction, word) => {
                let channel = &mut self.channels[direction as usize];
                if channel[STATUS] == RUNS { return Err("a running lens channel is programmed".into()); }
                channel[word] = value;
            }
        }
        self.start(now)
    }

    fn start(&mut self, now: u64) -> Result<(), String> {
        if self.transfer.is_some() || self.registers[0] & ENABLE == 0 || self.channels.iter().any(|channel| channel[STATUS] != RUNS) { return Ok(()); }
        if let Some((offset, ..)) = LENS_FORMAT.iter().find(|(offset, mask, value)| self.registers[(offset / 4) as usize] & mask != *value) {
            return Err(format!("a transfer of the lens port starts with {:#x} in register {offset:#x}", self.registers[(offset / 4) as usize]));
        }
        if LEVELS.iter().any(|offset| self.registers[(offset / 4) as usize] & 0x1f != 1) { return Err("a transfer of the lens port starts with other FIFO levels".into()); }
        for direction in Direction::ALL {
            let channel = &self.channels[direction as usize];
            let (word, register) = direction.port_end();
            if channel[MODE] != direction.mode() || channel[word] != register || [3, 4, 5, 12, 13, 14].iter().any(|word| channel[*word] != 0) {
                return Err(format!("a lens channel starts with {channel:x?}"));
            }
        }
        let [transmit, receive] = &self.channels;
        if transmit[COUNT] != receive[COUNT] || transmit[COUNT] == 0 { return Err(format!("the lens port sends {:#x} bytes and takes {:#x}", transmit[COUNT], receive[COUNT])); }
        self.transfer = Some(Transfer {
            begin: now, source: transmit[Direction::Transmit.memory_end()].into(), target: receive[Direction::Receive.memory_end()].into(), bytes: transmit[COUNT] as usize, cut: None,
        });
        Ok(())
    }

    pub(crate) fn finish(&mut self, now: u64) -> Option<Transfer> {
        let transfer = self.transfer.take_if(|transfer| transfer.due() <= now)?;
        for (direction, channel) in Direction::ALL.into_iter().zip(&mut self.channels) {
            channel[STATUS] = DONE;
            channel[COUNT] = 0;
            channel[direction.memory_end()] += transfer.bytes as u32;
        }
        self.transfers += 1;
        Some(transfer)
    }
}
