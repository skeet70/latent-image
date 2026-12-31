use crate::descriptor::{Descriptor, Port, Select, Width, DESCRIPTORS, DMA_PORT};
use core::cell::UnsafeCell;

/// A word other tasks, stock's DMA part and its completion handlers also change.
#[repr(transparent)]
pub(crate) struct Word(UnsafeCell<u32>);
// SAFETY: every access is one aligned volatile word.
unsafe impl Sync for Word {}
impl Word {
    pub(crate) fn get(&self) -> u32 { unsafe { self.0.get().read_volatile() } }
    pub(crate) fn set(&self, value: u32) { unsafe { self.0.get().write_volatile(value) } }
    #[cfg(target_arch = "arm")]
    pub(crate) fn address(&self) -> *mut u32 { self.0.get() }
    #[cfg(test)]
    const CLEAR: Self = Self(UnsafeCell::new(0));
}

/// A DMA program, as `0x665ac4` reads it.
#[repr(C)]
pub(crate) struct Transfer {
    control: Word,
    register34: Word,
    register30: Word,
    source: Word,
    destination: Word,
    unwritten: [Word; 5],
    priority: Word,
}

/// Stock's `0x409c2644`, which the DMA part at `0x64c61c` and its handlers share. Only `DMA_PORT`'s programs are in use.
#[repr(C)]
pub(crate) struct Table {
    states: [Word; 4],
    descriptors: [Word; 4],
    handles: [Word; 4],
    pub(crate) transmit_channels: [Word; 4],
    pub(crate) receive_channels: [Word; 4],
    /// The most busy reads one wait for each port has made, in port 0's unused transmit program.
    longest_waits: [Word; 4],
    unused_before_transmit: [Word; 18],
    transmit: Transfer,
    unused_before_receive: [Word; 33],
    receive: Transfer,
    unused_after_receive: [Word; 11],
    completions: [Word; 4],
}
const _: () = assert!(core::mem::size_of::<Table>() == 0x1c0);
const _: () = assert!(core::mem::offset_of!(Table, transmit) == 0x50 + 0x2c * DMA_PORT.index());
const _: () = assert!(core::mem::offset_of!(Table, receive) == 0x100 + 0x2c * DMA_PORT.index());

const CLOSED: u32 = 0;
const OPEN: u32 = 1;
const STARTED: u32 = 2;
const NO_DESCRIPTOR: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Error {
    Argument = -30,
    Handle = -20,
    NotOpen = -12,
    NotStarted = -11,
    Closed = -10,
    Kernel = -255,
}

/// A status word stock's DMA driver returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DmaStatus(pub(crate) i32);
impl DmaStatus {
    pub(crate) const OK: Self = Self(0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Opened {
    pub(crate) handle: u32,
    /// The port is open and held whatever this is.
    pub(crate) dma: DmaStatus,
}

/// Control bit 6 is clear in the one mode `1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    One,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Register {
    /// Bit 0 busy, bit 7 enable.
    Control = 0x00,
    Clock = 0x04,
    Interrupts = 0x08,
    /// The low half acknowledges on a one.
    Fifo = 0x0c,
    TransmitLevel = 0x10,
    ReceiveLevel = 0x14,
    Receive = 0x18,
    Transmit = 0x1c, #[cfg(feature = "exchange")] DmaRequests = 0x20,
}
const ENABLE: u32 = 0x80;
const BUSY: u32 = 1;
const FIFO_RESET: u32 = 0x1000_0000;
const ACKNOWLEDGE: [u32; 6] = [0x0001, 0x0010, 0x0100, 0x0200, 0x1000, 0x2000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum DmaKind {
    Transmit = 3,
    Receive = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refused;

/// Loop rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pause(pub(crate) u32);
/// With these, and a round counted as one instruction, no two register writes of a transfer are closer than stock's.
const BEFORE_UPDATE: Pause = Pause(16);
const BEFORE_FORMAT_UPDATE: Pause = Pause(28);
const BEFORE_CONFIGURE: Pause = Pause(90);
const BEFORE_SELECT: Pause = Pause(152);
const BEFORE_ACKNOWLEDGE: Pause = Pause(92);
const BEFORE_WORD: Pause = Pause(6);
const AFTER_STATUS: Pause = Pause(106);
const AFTER_RECEIVE: Pause = Pause(66);
const BEFORE_STOP: Pause = Pause(56);
const BEFORE_DESELECT: Pause = Pause(80);
const BEFORE_CLOSE: Pause = Pause(56);

/// What `mask` returned, for `unmask`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Interrupts(pub(crate) u32);

pub(crate) trait Platform {
    fn mask(&mut self) -> Interrupts;
    fn unmask(&mut self, saved: Interrupts);
    fn read(&mut self, port: Port, register: Register) -> u32;
    fn write(&mut self, port: Port, register: Register, value: u32);
    fn drive(&mut self, select: Select, high: bool);
    fn delay(&mut self, microseconds: u8);
    fn pause(&mut self, pause: Pause);
    fn acquire(&mut self, port: Port) -> Result<(), Refused>;
    /// Stock's wait for port 4, on the word after its semaphore numbers. The kernel refuses it and logs.
    fn acquire_missing_port(&mut self);
    fn release(&mut self, port: Port) -> Result<(), Refused>;
    /// Fills the port's handle word unless it is taken.
    fn allocate(&mut self, port: Port, handles: &[Word; 4]) -> Result<(), Refused>;
    fn dma_open(&mut self, kind: DmaKind, channel: &Word) -> DmaStatus;
    fn dma_close(&mut self, channel: &Word);
    fn dma_stop(&mut self, channel: &Word);
}

fn update(platform: &mut impl Platform, port: Port, register: Register, clear: u32, set: u32) {
    let old = platform.read(port, register);
    platform.write(port, register, old & !clear | set);
}

fn update_masked(platform: &mut impl Platform, port: Port, pause: Pause, register: Register, clear: u32, set: u32) {
    platform.pause(pause);
    let saved = platform.mask();
    update(platform, port, register, clear, set);
    platform.unmask(saved);
}

#[cfg(test)]
impl Default for Table {
    fn default() -> Self {
        let words = || [Word::CLEAR; 4];
        let transfer = || Transfer { control: Word::CLEAR, register34: Word::CLEAR, register30: Word::CLEAR, source: Word::CLEAR, destination: Word::CLEAR,
            unwritten: [Word::CLEAR; 5], priority: Word::CLEAR };
        Self { states: words(), descriptors: words(), handles: words(), transmit_channels: words(), receive_channels: words(), longest_waits: words(),
            unused_before_transmit: [Word::CLEAR; 18], transmit: transfer(), unused_before_receive: [Word::CLEAR; 33], receive: transfer(),
            unused_after_receive: [Word::CLEAR; 11], completions: words() }
    }
}

impl Transfer {
    fn prepare(&self, kind: DmaKind, width: Width) {
        let (direction, priority, end, register) = match kind {
            DmaKind::Transmit => (0x0320_0168, 5, &self.destination, Register::Transmit),
            DmaKind::Receive => (0x0210_0160, 4, &self.source, Register::Receive),
        };
        self.register34.set(0);
        self.register30.set(0);
        self.control.set(direction | (width as u32) << 12 | (width as u32) << 16);
        self.priority.set(priority + 2 * DMA_PORT as u32);
        end.set(address(DMA_PORT, register));
    }
}

pub(crate) const fn address(port: Port, register: Register) -> u32 { 0xfff8_4000 + 0x40 * port as u32 + register as u32 }

impl Table {
    fn port(&self, handle: u32) -> Result<Port, Error> {
        if handle == 0 { return Err(Error::Handle); }
        Port::ALL.into_iter().find(|port| self.handles[port.index()].get() == handle).ok_or(Error::Handle)
    }
    fn usable(&self, handle: u32) -> Result<Port, Error> {
        let port = self.port(handle)?;
        if self.states[port.index()].get() == CLOSED { Err(Error::Closed) } else { Ok(port) }
    }
    fn select(&self, port: Port) -> Option<Select> {
        DESCRIPTORS.get(self.descriptors[port.index()].get() as usize).copied().flatten()?.select
    }

    fn disable(&self, platform: &mut impl Platform, port: Port) {
        update_masked(platform, port, BEFORE_UPDATE, Register::Control, ENABLE, 0);
        let mut waited = 0u32;
        while platform.read(port, Register::Control) & BUSY != 0 { waited = waited.wrapping_add(1); }
        let longest = &self.longest_waits[port.index()];
        if waited > longest.get() { longest.set(waited); }
    }

    pub(crate) fn open(&self, platform: &mut impl Platform, number: u32, mode: Mode) -> Result<Opened, Error> {
        let Some(descriptor) = DESCRIPTORS.get(number as usize).ok_or(Error::Argument)? else {
            platform.acquire_missing_port();
            return Err(Error::Kernel);
        };
        let port = descriptor.port;
        platform.acquire(port).map_err(|Refused| Error::Kernel)?;
        platform.allocate(port, &self.handles).map_err(|Refused| Error::Handle)?;
        let handle = self.handles[port.index()].get();
        self.states[port.index()].set(OPEN);
        self.descriptors[port.index()].set(number);
        platform.pause(BEFORE_CONFIGURE);
        configure(platform, descriptor, mode);
        let dma = if descriptor.dma { self.open_dma(platform, port, descriptor.width) } else { DmaStatus::OK };
        Ok(Opened { handle, dma })
    }

    fn open_dma(&self, platform: &mut impl Platform, port: Port, width: Width) -> DmaStatus {
        let (transmit, receive) = (&self.transmit_channels[port.index()], &self.receive_channels[port.index()]);
        let mut status = platform.dma_open(DmaKind::Transmit, transmit);
        if status == DmaStatus::OK {
            status = platform.dma_open(DmaKind::Receive, receive);
            if status != DmaStatus::OK { platform.dma_close(transmit); }
        }
        self.transmit.prepare(DmaKind::Transmit, width);
        self.receive.prepare(DmaKind::Receive, width);
        status
    }

    pub(crate) fn close(&self, platform: &mut impl Platform, handle: u32) -> Result<(), Error> {
        let port = self.port(handle)?;
        platform.pause(BEFORE_CLOSE);
        self.disable(platform, port);
        self.descriptors[port.index()].set(NO_DESCRIPTOR);
        self.states[port.index()].set(CLOSED);
        for channel in [&self.transmit_channels[port.index()], &self.receive_channels[port.index()]] {
            if channel.get() != 0 {
                platform.dma_close(channel);
                channel.set(0);
            }
        }
        self.handles[port.index()].set(0);
        platform.release(port).map_err(|Refused| Error::Kernel)
    }

    pub(crate) fn start(&self, platform: &mut impl Platform, handle: u32, delay: u8) -> Result<(), Error> {
        let port = self.port(handle)?;
        if self.states[port.index()].get() != OPEN { return Err(Error::NotOpen); }
        self.states[port.index()].set(STARTED);
        platform.pause(BEFORE_SELECT);
        if let Some(select) = self.select(port) { platform.drive(select, false); }
        if delay != 0 { platform.delay(delay); }
        update_masked(platform, port, BEFORE_UPDATE, Register::Control, 0, ENABLE);
        Ok(())
    }

    pub(crate) fn stop(&self, platform: &mut impl Platform, handle: u32) -> Result<(), Error> {
        let port = self.port(handle)?;
        if self.states[port.index()].get() == OPEN { return Err(Error::NotStarted); }
        self.states[port.index()].set(OPEN);
        platform.pause(BEFORE_STOP);
        self.disable(platform, port);
        if let Some(select) = self.select(port) {
            platform.pause(BEFORE_DESELECT);
            platform.drive(select, true);
        }
        for channel in [&self.transmit_channels[port.index()], &self.receive_channels[port.index()]] {
            if channel.get() != 0 { platform.dma_stop(channel); }
        }
        Ok(())
    }

    pub(crate) fn send(&self, platform: &mut impl Platform, handle: u32, value: u16) -> Result<(), Error> {
        let port = self.usable(handle)?;
        platform.pause(BEFORE_ACKNOWLEDGE);
        update(platform, port, Register::Fifo, 0xffff, ACKNOWLEDGE.into_iter().fold(0, |all, flag| all | flag));
        platform.pause(BEFORE_WORD);
        platform.write(port, Register::Transmit, u32::from(value));
        Ok(())
    }

    pub(crate) fn receive(&self, platform: &mut impl Platform, handle: u32) -> Result<u16, Error> {
        let port = self.usable(handle)?;
        let word = platform.read(port, Register::Receive) as u16;
        platform.pause(AFTER_RECEIVE);
        Ok(word)
    }

    /// FIFO flags 8, 9 and 12, the two FIFO levels, and interrupt flags 18 and 26.
    pub(crate) fn status(&self, platform: &mut impl Platform, handle: u32) -> Result<[u32; 7], Error> {
        let port = self.usable(handle)?;
        let bit = |word: u32, bit: u32| word >> bit & 1;
        let fifo = platform.read(port, Register::Fifo);
        let transmit = platform.read(port, Register::TransmitLevel) & 0x1f;
        let receive = platform.read(port, Register::ReceiveLevel) & 0x1f;
        let first = bit(platform.read(port, Register::Interrupts), 18);
        let second = bit(platform.read(port, Register::Interrupts), 26);
        platform.pause(AFTER_STATUS);
        Ok([bit(fifo, 8), bit(fifo, 9), bit(fifo, 12), transmit, receive, first, second])
    }
}

fn configure(platform: &mut impl Platform, descriptor: &Descriptor, mode: Mode) {
    let mut update = |pause, register, clear, set| update_masked(platform, descriptor.port, pause, register, clear, set);
    for bit in [28, 16, 19, 24, 27, 0, 4, 8, 9, 12, 13] { update(BEFORE_UPDATE, Register::Interrupts, 1 << bit, 0); }
    let (clear, set) = match mode { Mode::One => (0x40, 0), Mode::Other => (0, 0x40) };
    let flags = u32::from(descriptor.clock_flags);
    update(BEFORE_UPDATE, Register::Control, clear, set);
    update(BEFORE_FORMAT_UPDATE, Register::Control, 0x10, u32::from(descriptor.phase) << 4);
    update(BEFORE_FORMAT_UPDATE, Register::Control, 0x20, (descriptor.width as u32) << 5);
    update(BEFORE_FORMAT_UPDATE, Register::Control, 0xf0000, 0);
    update(BEFORE_FORMAT_UPDATE, Register::Clock, 0x7ffe, u32::from(descriptor.divider) << 1);
    update(BEFORE_FORMAT_UPDATE, Register::Clock, 0x10000, flags << 16);
    update(BEFORE_FORMAT_UPDATE, Register::Clock, 0x20000, flags << 17);
    update(BEFORE_UPDATE, Register::Clock, 0x8000, 0);
    update(BEFORE_UPDATE, Register::Interrupts, 0, FIFO_RESET);
    update(BEFORE_UPDATE, Register::Interrupts, FIFO_RESET, 0);
    for flag in ACKNOWLEDGE { update(BEFORE_UPDATE, Register::Fifo, 0, flag); }
    update(BEFORE_UPDATE, Register::TransmitLevel, 0x1f, 1);
    update(BEFORE_UPDATE, Register::ReceiveLevel, 0x1f, 1);
}

#[cfg(feature = "exchange")]
#[path = "exchange.rs"]
pub(crate) mod exchange;
