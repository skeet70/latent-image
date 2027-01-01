//! The camera on the bus: cable, reset, control endpoint, bulk data. Stock's pump: `0xd7d154`.

use core::time::Duration;

use crate::control::{Bus, Halted, Request, Setup};
use crate::descriptors::{Personality, Speed, CONTROL_PACKET, LONGEST, LONGEST_PACKET};
use crate::port::register::*;
use crate::port::{put_packet, take_packet, BusAddress, Half, Port, ToHost};
use crate::readback::{identity, Areas, Build, Memory, Reads, LONGEST_READ};

const SETTLING: Duration = Duration::from_secs(1);
const LOOSE: Duration = Duration::from_millis(160);
const LINK_PULSE: Duration = Duration::from_millis(5);
const RESET_PULSE: Duration = Duration::from_millis(100);
const REST: Duration = Duration::from_millis(100);

/// Looks at a channel that has to stop. Stock has no limit (`0xd7c13c`).
const STOP_LOOKS: u32 = 10_000;
/// Interrupts between two ticks.
const STORM: u32 = 10_000;

const CABLE: u32 = 1 << 31;
const LINK_INTERRUPTS_ON: u32 = 0x8181_0303;
const REFUSE: u16 = 16;
const OFF_BUS: u16 = 2;
const HOLD_CONTROL: u16 = 1 << 2;
const HOLD_BULK: u16 = 1 << 3;
const LINE: u32 = 1 << 28;

/// Bit in the three cause registers taken together, in stock's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    CableOut = 46,
    BusReset = 44,
    /// Stock only takes it back.
    Unknown = 31,
    ControlEnd = 33,
    Setup = 13,
    FromHost = 0,
    ToHostTaken = 1,
    NoticeTaken = 4,
    TransferTaken = 38,
    EmptyTaken = 3,
    Packet = 2,
    Asked = 18,
}

impl Cause {
    const ALL: [Self; 12] = [
        Self::CableOut,
        Self::BusReset,
        Self::Unknown,
        Self::ControlEnd,
        Self::Setup,
        Self::FromHost,
        Self::ToHostTaken,
        Self::NoticeTaken,
        Self::TransferTaken,
        Self::EmptyTaken,
        Self::Packet,
        Self::Asked,
    ];

    const fn bit(self) -> u64 {
        1 << self as u8
    }
}

/// A one hides the cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Masks(u64);

impl Masks {
    const HIDDEN: Self = Self(0xffff_ffff_ffff);

    fn at_rest() -> Self {
        let shown = Cause::ALL.iter().filter(|cause| !matches!(cause, Cause::EmptyTaken | Cause::Asked)).fold(0, |bits, cause| bits | cause.bit());
        Self(Self::HIDDEN.0 & !shown)
    }

    fn show(&mut self, cause: Cause) {
        self.0 &= !cause.bit();
    }

    fn hide(&mut self, cause: Cause) {
        self.0 |= cause.bit();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// `start` has not run.
    Unknown,
    Absent,
    Settling { since: Duration },
    Pulse { since: Duration },
    On { missing_since: Option<Duration> },
    Leaving { since: Option<Duration>, then: Then },
    Resting { since: Duration, then: Then },
    /// Until the next start of the camera.
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    Wait,
    StayOff,
}

/// Data for the computer. `at` is a multiple of 4, and 63 bytes after the end may be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub at: BusAddress,
    pub bytes: u32,
    /// The container ends with it on a full packet.
    pub empty_packet: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sending {
    Nothing,
    Waiting(Transfer),
    Running { empty_packet: bool },
    EmptyWaiting,
    EmptyRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    ToHost { sent: usize, bytes: usize, empty_packet: bool },
    CancelData,
}

enum Reply {
    Refuse,
    Done,
    /// From the front of `answer`.
    Bytes(usize),
    CancelData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transaction(pub u32);

/// Answer to a request for the transfer's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferState {
    Ready,
    Busy,
    Cancelled,
}

impl TransferState {
    pub const fn code(self) -> u16 {
        match self {
            Self::Ready => 0x2001,
            Self::Busy => 0x2019,
            Self::Cancelled => 0x201f,
        }
    }
}

/// For the task that serves the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Any session is over, and so is everything queued.
    Reset,
    Cancelled(Transaction),
    Sent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub reads: Reads,
    pub bus_resets: u32,
    pub refused_requests: u32,
    pub dropped_packets: u32,
    pub stuck_channels: u32,
    pub storms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    NotConfigured,
    Busy,
    BadTransfer,
}

struct Stuck;

pub struct Device<M> {
    personality: Personality,
    build: Build,
    areas: Areas,
    memory: M,
    link: Link,
    off_bus: bool,
    channels_open: bool,
    bus: Bus,
    masks: Masks,
    stage: Stage,
    sending: Sending,
    notice_waits: bool,
    transfer_state: TransferState,
    reset: bool,
    cancelled: Option<Transaction>,
    sent: bool,
    packet_bytes: Option<usize>,
    packet: [u8; LONGEST_PACKET],
    answer: [u8; LONGEST_READ],
    interrupts: u32,
    record: Record,
}

impl<M: Memory> Device<M> {
    pub const fn new(personality: Personality, build: Build, areas: Areas, memory: M) -> Self {
        Self {
            personality,
            build,
            areas,
            memory,
            link: Link::Unknown,
            off_bus: false,
            channels_open: false,
            bus: Bus::Default,
            masks: Masks::HIDDEN,
            stage: Stage::Idle,
            sending: Sending::Nothing,
            notice_waits: false,
            transfer_state: TransferState::Ready,
            reset: false,
            cancelled: None,
            sent: false,
            packet_bytes: None,
            packet: [0; LONGEST_PACKET],
            answer: [0; LONGEST_READ],
            interrupts: 0,
            record: Record { reads: Reads { answered: 0, refused: 0, aborted: 0 }, bus_resets: 0, refused_requests: 0, dropped_packets: 0, stuck_channels: 0, storms: 0 },
        }
    }

    pub const fn link(&self) -> Link {
        self.link
    }

    pub const fn bus(&self) -> Bus {
        self.bus
    }

    pub const fn record(&self) -> Record {
        self.record
    }

    /// Once, before the first tick. Takes about half a millisecond. Stock `0xd7b2bc`.
    pub fn start<P: Port>(&mut self, port: &mut P) {
        port.clock(true);
        port.wait(Duration::from_micros(150));
        port.set_word(LINK_RESET, 1);
        port.wait(Duration::from_micros(1));
        port.set_word(LINK, 0x001e_cbc7);
        port.wait(Duration::from_micros(150));
        port.set_half(POWER, 1);
        port.wait(Duration::from_micros(1));
        port.set_half(FIRST_CLEAR, 0x3fff);
        set_endpoints(port, 0x0001_00c0);
        if !cable(port) {
            self.go_off_bus(port);
        }
        self.link = Link::Absent;
    }

    fn go_off_bus<P: Port>(&mut self, port: &mut P) {
        set_bits(port, CONTROL, OFF_BUS);
        port.clock(false);
        self.off_bus = true;
    }

    /// `now` never goes back.
    pub fn tick<P: Port>(&mut self, port: &mut P, now: Duration) {
        self.interrupts = 0;
        match self.link {
            Link::Unknown | Link::Off => {}
            Link::Absent => {
                if cable(port) {
                    self.link = Link::Settling { since: now };
                }
            }
            Link::Settling { .. } if !cable(port) => {
                if !self.off_bus {
                    self.go_off_bus(port);
                }
                self.link = Link::Absent;
            }
            Link::Settling { since } => {
                if now - since >= SETTLING {
                    port.clock(true);
                    if self.off_bus {
                        let transfer = port.word(TRANSFER);
                        port.set_word(TRANSFER, transfer | 1 << 16);
                        self.link = Link::Pulse { since: now };
                    } else {
                        self.connect(port);
                    }
                }
            }
            Link::Pulse { since } => {
                if now - since >= LINK_PULSE {
                    let transfer = port.word(TRANSFER);
                    port.set_word(TRANSFER, transfer & !(1 << 16));
                    self.off_bus = false;
                    self.connect(port);
                }
            }
            Link::On { missing_since } => match (cable(port), missing_since) {
                (true, _) => self.link = Link::On { missing_since: None },
                (false, None) => self.link = Link::On { missing_since: Some(now) },
                (false, Some(since)) if now - since >= LOOSE => self.leave(port, Then::Wait),
                (false, Some(_)) => {}
            },
            Link::Leaving { since: None, then } => self.link = Link::Leaving { since: Some(now), then },
            Link::Leaving { since: Some(since), then } => {
                if now - since >= RESET_PULSE {
                    clear_bits(port, CONTROLLER_RESET, 1);
                    self.link = Link::Resting { since: now, then };
                }
            }
            Link::Resting { since, then } => {
                if now - since >= REST {
                    port.set_half(POWER, 0);
                    self.go_off_bus(port);
                    self.link = match then {
                        Then::Wait => Link::Absent,
                        Then::StayOff => Link::Off,
                    };
                }
            }
        }
    }

    /// Takes the camera off the bus until the next `start`, for the switch-off.
    pub fn stop<P: Port>(&mut self, port: &mut P) {
        match self.link {
            Link::Unknown | Link::Off => {}
            Link::Leaving { since, .. } => self.link = Link::Leaving { since, then: Then::StayOff },
            Link::Resting { since, .. } => self.link = Link::Resting { since, then: Then::StayOff },
            Link::Absent | Link::Settling { .. } => self.link = Link::Off,
            Link::Pulse { .. } | Link::On { .. } => self.leave(port, Then::StayOff),
        }
    }

    /// Stock `0xd7b4b8`.
    fn connect<P: Port>(&mut self, port: &mut P) {
        for (cause, answer) in CAUSES.into_iter().zip(ANSWERS) {
            let waiting = port.half(cause);
            port.set_half(answer, !waiting);
        }
        self.masks = Masks::at_rest();
        self.write_masks(port);
        port.set_word(LINK_INTERRUPTS, LINK_INTERRUPTS_ON);
        port.set_word(TRANSFER_CLEAR, 0x101);
        port.wait(Duration::from_micros(1));
        set_bits(port, HOLD, HOLD_CONTROL);
        set_bits(port, HOLD, HOLD_BULK);
        for (path, value) in PATHS.into_iter().zip([0x10d, 0x2083, 0]) {
            port.set_half(path, value);
        }
        port.set_half(EMPTY, 0xfff);
        self.forget();
        self.link = Link::On { missing_since: None };
        set_bits(port, POWER, 6);
    }

    /// Stock `0xd7c790`.
    fn leave<P: Port>(&mut self, port: &mut P, then: Then) {
        self.masks = Masks::HIDDEN;
        self.write_masks(port);
        // The reset below stops a channel that does not.
        let _ = self.stop_channels(port);
        set_bits(port, CONTROLLER_RESET, 1);
        self.forget();
        self.reset = true;
        self.link = Link::Leaving { since: None, then };
    }

    fn forget(&mut self) {
        self.bus = Bus::Default;
        self.stage = Stage::Idle;
        self.forget_transfers();
    }

    fn forget_transfers(&mut self) {
        self.sending = Sending::Nothing;
        self.notice_waits = false;
        self.transfer_state = TransferState::Ready;
        self.cancelled = None;
        self.sent = false;
        self.packet_bytes = None;
    }

    fn write_masks<P: Port>(&self, port: &mut P) {
        for (register, shift) in MASKS.into_iter().zip([0, 16, 32]) {
            port.set_half(register, (self.masks.0 >> shift) as u16);
        }
    }

    /// Interrupt 84.
    pub fn interrupt<P: Port>(&mut self, port: &mut P) {
        if !matches!(self.link, Link::On { .. }) {
            self.masks = Masks::HIDDEN;
            self.write_masks(port);
            return;
        }
        self.interrupts += 1;
        if self.interrupts > STORM {
            self.record.storms += 1;
            self.leave(port, Then::StayOff);
            return;
        }
        let [low, middle, high] = CAUSES.map(|register| u64::from(port.half(register)));
        let waiting = (low | middle << 16 | high << 32) & !self.masks.0;
        let Some(cause) = Cause::ALL.into_iter().find(|cause| waiting & cause.bit() != 0) else { return };
        let done = match cause {
            Cause::CableOut => {
                answer(port, &[cause]);
                port.set_word(LINK_INTERRUPTS, LINK_INTERRUPTS_ON);
                self.leave(port, Then::Wait);
                Ok(())
            }
            Cause::BusReset => {
                answer(port, &[cause]);
                self.bus_reset(port)
            }
            Cause::Unknown => {
                port.half(BUS_STATE);
                answer(port, &[cause]);
                Ok(())
            }
            Cause::ControlEnd => {
                answer(port, &[cause, Cause::ToHostTaken]);
                if matches!(self.stage, Stage::ToHost { .. }) {
                    set_bits(port, HOLD, HOLD_CONTROL);
                }
                self.stage = Stage::Idle;
                Ok(())
            }
            Cause::Setup => {
                answer(port, &[cause]);
                self.setup(port)
            }
            Cause::FromHost | Cause::ToHostTaken => {
                answer(port, &[cause]);
                self.control_data(port)
            }
            Cause::NoticeTaken => {
                answer(port, &[cause]);
                self.notice_waits = false;
                Ok(())
            }
            Cause::TransferTaken => {
                answer(port, &[cause]);
                self.transfer_taken();
                Ok(())
            }
            Cause::EmptyTaken => {
                answer(port, &[cause]);
                self.masks.hide(cause);
                if self.sending == Sending::EmptyRunning {
                    self.sending = Sending::Nothing;
                    self.sent = true;
                }
                Ok(())
            }
            Cause::Packet => {
                self.bulk_packet(port);
                Ok(())
            }
            Cause::Asked => {
                self.asked(port);
                answer(port, &[cause]);
                Ok(())
            }
        };
        match done {
            Err(Stuck) => self.stuck(port),
            Ok(()) if matches!(self.link, Link::On { .. }) => {
                port.set_word(LINK_INTERRUPTS, LINK_INTERRUPTS_ON);
                self.write_masks(port);
            }
            Ok(()) => {}
        }
    }

    /// Interrupt 85: the transfer unit has read the memory. Stock `0xd7b200` and `0xd7d174`.
    pub fn transfer_interrupt<P: Port>(&mut self, port: &mut P) {
        port.set_word(CHANNEL_DONE, 1);
        if !matches!(self.link, Link::On { .. }) {
            return;
        }
        if self.stop_channels(port).is_err() {
            self.stuck(port);
            return;
        }
        change_paths(port, 1, 0);
        self.masks.show(Cause::TransferTaken);
        self.write_masks(port);
    }

    /// Stock `0xd7c0f4` and `0xd7bf24`.
    fn stop_channels<P: Port>(&mut self, port: &mut P) -> Result<(), Stuck> {
        if !core::mem::take(&mut self.channels_open) {
            return Ok(());
        }
        port.set_word(CHANNEL_DONE, 1);
        port.set_word(CHANNEL_RUN[0], 1 << 16);
        switch_off_channels(port, 1);
        if !(0..STOP_LOOKS).any(|_| port.word(CHANNEL_STATE) & 7 == 0) {
            return Err(Stuck);
        }
        let kind = port.word(CHANNEL_KIND);
        port.set_word(CHANNEL_KIND, kind & !LINE);
        switch_off_channels(port, 2);
        Ok(())
    }

    fn stuck<P: Port>(&mut self, port: &mut P) {
        self.record.stuck_channels += 1;
        let then = if self.record.stuck_channels > 1 { Then::StayOff } else { Then::Wait };
        self.leave(port, then);
    }

    fn bus_reset<P: Port>(&mut self, port: &mut P) -> Result<(), Stuck> {
        self.record.bus_resets += 1;
        self.masks = Masks::at_rest();
        self.forget();
        self.reset = true;
        self.stop_channels(port)?;
        port.set_word(TRANSFER_START, 0);
        change_paths(port, 3, 0);
        set_bits(port, HOLD, HOLD_CONTROL);
        set_bits(port, HOLD, HOLD_BULK);
        port.set_word(TRANSFER_CLEAR, 0x101);
        port.wait(Duration::from_micros(1));
        port.set_half(EMPTY, 0xfff);
        answer(port, &[Cause::EmptyTaken, Cause::Packet]);
        let transfer = port.word(TRANSFER) & !(1 << 12);
        let high = speed(port) == Speed::High;
        port.set_word(TRANSFER, transfer | u32::from(high) << 12);
        Ok(())
    }

    /// Stock `0xd7c544`.
    fn reset_transfers<P: Port>(&mut self, port: &mut P) -> Result<(), Stuck> {
        self.forget_transfers();
        self.reset = true;
        self.stop_channels(port)?;
        port.set_word(TRANSFER_START, 0);
        change_paths(port, 3, 0);
        clear_bits(port, HOLD, HOLD_BULK);
        port.set_word(TRANSFER_CLEAR, 0x101);
        port.wait(Duration::from_micros(1));
        for buffer in [4, 8, 16, 32] {
            port.set_half(EMPTY, buffer);
        }
        answer(port, &[Cause::EmptyTaken, Cause::Packet]);
        self.masks.show(Cause::Packet);
        self.masks.show(Cause::TransferTaken);
        self.masks.hide(Cause::Asked);
        self.masks.hide(Cause::EmptyTaken);
        Ok(())
    }

    fn setup<P: Port>(&mut self, port: &mut P) -> Result<(), Stuck> {
        let mut bytes = [0; 8];
        take_packet(port, SETUP, &mut bytes);
        let setup = Setup::parse(bytes);
        self.stage = Stage::Idle;
        let reply = match Request::read(&setup, self.bus, self.personality) {
            Some(request) => self.reply(port, request, &setup)?,
            None => Reply::Refuse,
        };
        match reply {
            Reply::Refuse => {
                self.record.refused_requests += 1;
                port.set_half(CONTROL, REFUSE);
            }
            Reply::Done => put_packet(port, ToHost::Control, &[]),
            Reply::Bytes(bytes) => {
                let asked = usize::from(setup.length);
                let bytes = bytes.min(asked);
                let first = bytes.min(CONTROL_PACKET);
                put_packet(port, ToHost::Control, &self.answer[..first]);
                let empty_packet = (1..asked).contains(&bytes) && bytes % CONTROL_PACKET == 0;
                self.stage = Stage::ToHost { sent: first, bytes, empty_packet };
            }
            Reply::CancelData => {
                self.stage = Stage::CancelData;
                clear_bits(port, HOLD, HOLD_CONTROL);
                port.set_half(CONTROL_HALT, 0);
            }
        }
        Ok(())
    }

    /// Stock `0xd7cf50`.
    fn control_data<P: Port>(&mut self, port: &mut P) -> Result<(), Stuck> {
        match self.stage {
            Stage::ToHost { sent, bytes, empty_packet } if sent < bytes || empty_packet => {
                let next = bytes.min(sent + CONTROL_PACKET);
                put_packet(port, ToHost::Control, &self.answer[sent..next]);
                self.stage = Stage::ToHost { sent: next, bytes, empty_packet: empty_packet && sent < bytes };
            }
            Stage::CancelData => {
                self.stage = Stage::Idle;
                set_bits(port, HOLD, HOLD_CONTROL);
                let mut bytes = [0; 6];
                if usize::from(port.half(CONTROL_PACKET_BYTES)) != bytes.len() {
                    port.set_half(EMPTY, 1);
                    port.set_half(CONTROL, REFUSE);
                    return Ok(());
                }
                take_packet(port, CONTROL_PACKET_WORDS, &mut bytes);
                let [_, _, transaction @ ..] = bytes;
                self.reset_transfers(port)?;
                self.reset = false;
                self.cancelled = Some(Transaction(u32::from_le_bytes(transaction)));
                self.transfer_state = TransferState::Cancelled;
                put_packet(port, ToHost::Control, &[]);
            }
            Stage::ToHost { .. } | Stage::Idle => clear_bits(port, HOLD, HOLD_CONTROL),
        }
        Ok(())
    }

    fn reply<P: Port>(&mut self, port: &mut P, request: Request, setup: &Setup) -> Result<Reply, Stuck> {
        Ok(match request {
            Request::DeviceStatus => self.say(&[1, 0]),
            Request::InterfaceStatus | Request::ControlStatus => self.say(&[0, 0]),
            Request::EndpointStatus(endpoint) => {
                let halted = port.half(halt(endpoint)) & 1;
                self.say(&[halted as u8, 0])
            }
            Request::Halt(endpoint) => {
                port.set_half(halt(endpoint), 1);
                Reply::Done
            }
            Request::Resume(endpoint) => {
                self.resume(port, endpoint);
                Reply::Done
            }
            Request::NoChange => Reply::Done,
            Request::Test(signal) => {
                let control = port.half(CONTROL) & 0xf1ff | signal.number() << 9;
                port.set_half(CONTROL, control);
                port.set_half(CONTROL, control | 0x100);
                Reply::Done
            }
            Request::Address(address) => {
                port.set_half(ADDRESS, address.into());
                self.bus = if address == 0 { Bus::Default } else { Bus::Addressed };
                Reply::Done
            }
            Request::Describe(what) => {
                let mut place = [0; LONGEST];
                let speed = speed(port);
                match self.personality.describe(what, speed, self.build, &mut place) {
                    Some(bytes) => self.say(&place[..bytes]),
                    None => Reply::Refuse,
                }
            }
            Request::Configuration => self.say(&[u8::from(self.bus == Bus::Configured)]),
            Request::Configure => {
                port.set_half(CONFIGURATION, 1);
                self.bus = Bus::Configured;
                if self.personality.endpoints() > 0 {
                    clear_bits(port, HOLD, HOLD_BULK);
                    set_endpoints(port, 1 << 24);
                    self.resume_all(port)?;
                }
                Reply::Done
            }
            Request::Deconfigure => {
                if self.bus == Bus::Configured {
                    port.set_half(CONFIGURATION, 0);
                    let address = port.half(ADDRESS);
                    port.set_half(ADDRESS, address);
                    self.bus = Bus::Addressed;
                    self.forget_transfers();
                    self.reset = true;
                    self.masks.hide(Cause::Asked);
                    self.stop_channels(port)?;
                }
                Reply::Done
            }
            Request::Alternative => self.say(&[0]),
            Request::ChooseAlternative => {
                if self.personality.endpoints() > 0 {
                    self.resume_all(port)?;
                }
                Reply::Done
            }
            Request::Cancel => Reply::CancelData,
            Request::ResetTransfer => {
                self.resume_all(port)?;
                Reply::Done
            }
            Request::TransferState => {
                let [low, high] = self.transfer_state.code().to_le_bytes();
                self.say(&[4, 0, low, high])
            }
            Request::Memory { address } => self.read_memory(port, address, setup.length.into()),
            Request::Identity => {
                self.record.reads.answered += 1;
                let identity = identity(self.build, self.record.reads);
                self.say(&identity)
            }
            Request::Areas => Reply::Bytes(self.areas.list(&mut self.answer)),
        })
    }

    fn say(&mut self, bytes: &[u8]) -> Reply {
        self.answer[..bytes.len()].copy_from_slice(bytes);
        Reply::Bytes(bytes.len())
    }

    /// What this core wrote through its cache shows past it only after the clean. Core 1's cache stays out of reach.
    fn read_memory<P: Port>(&mut self, port: &mut P, address: u32, bytes: usize) -> Reply {
        let reads = &mut self.record.reads;
        let Some(window) = self.areas.admit(address, bytes) else {
            reads.refused += 1;
            return Reply::Refuse;
        };
        if !cfg!(usb_control_no_clean) {
            port.clean_cache();
        }
        match self.memory.copy(window, &mut self.answer[..bytes]) {
            Ok(()) => {
                reads.answered += 1;
                Reply::Bytes(bytes)
            }
            Err(_) => {
                reads.aborted += 1;
                Reply::Refuse
            }
        }
    }

    /// The write of a one before the zero is stock's (`0xd7c338`).
    fn resume<P: Port>(&mut self, port: &mut P, endpoint: Halted) {
        let register = halt(endpoint);
        if port.half(register) & 1 == 0 {
            port.set_half(register, 1);
        }
        port.set_half(register, 0);
    }

    fn resume_all<P: Port>(&mut self, port: &mut P) -> Result<(), Stuck> {
        for endpoint in [Halted::FromHost, Halted::ToHost, Halted::Notice] {
            self.resume(port, endpoint);
        }
        self.reset_transfers(port)
    }

    fn bulk_packet<P: Port>(&mut self, port: &mut P) {
        if self.packet_bytes.is_some() {
            self.masks.hide(Cause::Packet);
            return;
        }
        set_bits(port, HOLD, HOLD_BULK);
        let bytes = usize::from(port.half(BULK_PACKET_BYTES));
        if bytes <= speed(port).bulk_packet() && port.half(FROM_HOST_HALT) & 1 == 0 {
            take_packet(port, BULK_PACKET, &mut self.packet[..bytes]);
            self.packet_bytes = Some(bytes);
        } else {
            self.record.dropped_packets += 1;
            port.set_half(EMPTY, 4);
            port.set_half(EMPTY, 8);
        }
        clear_bits(port, HOLD, HOLD_BULK);
    }

    /// The length of a full bulk packet.
    pub fn packet_bytes<P: Port>(&self, port: &mut P) -> usize {
        speed(port).bulk_packet()
    }

    /// The packet stays until `release_packet`.
    pub fn packet(&self) -> Option<&[u8]> {
        self.packet_bytes.map(|bytes| &self.packet[..bytes])
    }

    pub fn release_packet<P: Port>(&mut self, port: &mut P) {
        if self.packet_bytes.take().is_some() && matches!(self.link, Link::On { .. }) {
            self.masks.show(Cause::Packet);
            self.write_masks(port);
        }
    }

    pub fn event(&mut self) -> Option<Event> {
        if core::mem::take(&mut self.reset) {
            return Some(Event::Reset);
        }
        if let Some(transaction) = self.cancelled.take() {
            return Some(Event::Cancelled(transaction));
        }
        core::mem::take(&mut self.sent).then_some(Event::Sent)
    }

    pub fn set_transfer_state(&mut self, state: TransferState) {
        self.transfer_state = state;
    }

    /// Ends with `Event::Sent` unless a reset or a cancel comes first.
    pub fn send<P: Port>(&mut self, port: &mut P, transfer: Transfer) -> Result<(), SendError> {
        if self.bus != Bus::Configured || self.personality.endpoints() == 0 {
            return Err(SendError::NotConfigured);
        }
        if self.sending != Sending::Nothing {
            return Err(SendError::Busy);
        }
        if transfer.bytes == 0 || transfer.at.0 & 3 != 0 || transfer.bytes > LONGEST_TRANSFER {
            return Err(SendError::BadTransfer);
        }
        self.sending = Sending::Waiting(transfer);
        self.masks.show(Cause::Asked);
        self.write_masks(port);
        Ok(())
    }

    /// Drops what is queued for the computer and what came from it.
    pub fn drop_transfers<P: Port>(&mut self, port: &mut P) {
        if self.bus != Bus::Configured || self.personality.endpoints() == 0 {
            return;
        }
        let state = self.transfer_state;
        if self.reset_transfers(port).is_err() {
            self.stuck(port);
            return;
        }
        self.reset = false;
        self.transfer_state = state;
        self.write_masks(port);
    }

    /// Both bulk endpoints refuse until the computer clears them.
    pub fn halt_bulk<P: Port>(&mut self, port: &mut P) {
        if self.bus == Bus::Configured && self.personality.endpoints() > 0 {
            port.set_half(FROM_HOST_HALT, 1);
            port.set_half(TO_HOST_HALT, 1);
        }
    }

    /// Lost if the computer has not taken the last one.
    pub fn notify<P: Port>(&mut self, port: &mut P, notice: &[u8; 16]) -> bool {
        let free = self.bus == Bus::Configured && self.personality.endpoints() > 0 && !self.notice_waits;
        if free {
            put_packet(port, ToHost::Notice, notice);
            self.notice_waits = true;
        }
        free
    }

    fn asked<P: Port>(&mut self, port: &mut P) {
        self.masks.hide(Cause::Asked);
        match self.sending {
            Sending::Waiting(_) | Sending::EmptyWaiting if port.half(TO_HOST_HALT) & 1 != 0 => self.masks.show(Cause::Asked),
            Sending::Waiting(transfer) => {
                self.masks.hide(Cause::TransferTaken);
                run_transfer(port, &transfer);
                self.channels_open = true;
                self.sending = Sending::Running { empty_packet: transfer.empty_packet };
            }
            Sending::EmptyWaiting => {
                answer(port, &[Cause::EmptyTaken]);
                self.masks.show(Cause::EmptyTaken);
                put_packet(port, ToHost::Bulk, &[]);
                self.sending = Sending::EmptyRunning;
            }
            Sending::Nothing | Sending::Running { .. } | Sending::EmptyRunning => {}
        }
    }

    fn transfer_taken(&mut self) {
        match self.sending {
            Sending::Running { empty_packet: true } => {
                self.sending = Sending::EmptyWaiting;
                self.masks.show(Cause::Asked);
            }
            Sending::Running { empty_packet: false } => {
                self.sending = Sending::Nothing;
                self.sent = true;
            }
            _ => {}
        }
    }
}

const LONGEST_TRANSFER: u32 = 0x10_0000;

fn switch_off_channels<P: Port>(port: &mut P, count: usize) {
    for run in CHANNEL_RUN.into_iter().take(count) {
        let value = port.word(run);
        port.set_word(run, value & !1);
    }
}

/// Stock `0xd7c9d0`, `0xd7c858`, `0xd7bfc4`.
fn run_transfer<P: Port>(port: &mut P, transfer: &Transfer) {
    switch_off_channels(port, 2);
    let kind = port.word(CHANNEL_KIND) & 0xef8f_cfff | 0x8040_1000;
    port.set_word(CHANNEL_KIND, kind);
    port.set_word(CHANNEL_RUN[0], 1 << 16);
    port.set_word(CHANNEL_ADDRESS, transfer.at.0 & 0x3fff_fffc);
    port.set_word(CHANNEL_BYTES, transfer.bytes.next_multiple_of(64));
    port.set_word(CHANNEL_DONE, 1);
    port.set_word(CHANNEL_CLEAR, 1);
    port.set_word(CHANNEL_KIND, kind | LINE);
    if !cfg!(usb_control_no_clean) {
        port.clean_cache();
    }
    let run = port.word(CHANNEL_RUN[0]);
    port.set_word(CHANNEL_RUN[0], run | 1);

    port.set_word(TRANSFER_CLEAR, 0x101);
    port.wait(Duration::from_micros(1));
    change_paths(port, 0, 2);
    port.set_half(EMPTY, 16);
    port.set_half(EMPTY, 32);
    port.set_word(TO_HOST_BYTES, transfer.bytes);
    let mode = port.word(TRANSFER);
    port.set_word(TRANSFER, (mode | 1) & !(1 << 4));
    port.set_word(TRANSFER_START, 1);
}

fn answer<P: Port>(port: &mut P, causes: &[Cause]) {
    let answered = causes.iter().fold(Masks::HIDDEN.0, |bits, cause| bits & !cause.bit());
    for (register, shift) in ANSWERS.into_iter().zip([0, 16, 32]) {
        port.set_half(register, (answered >> shift) as u16);
    }
}

fn cable<P: Port>(port: &mut P) -> bool {
    port.word(LINK) & CABLE != 0
}

fn speed<P: Port>(port: &mut P) -> Speed {
    if port.half(SPEED) & 1 << 14 != 0 {
        Speed::High
    } else {
        Speed::Full
    }
}

const fn halt(endpoint: Halted) -> Half {
    match endpoint {
        Halted::FromHost => FROM_HOST_HALT,
        Halted::ToHost => TO_HOST_HALT,
        Halted::Notice => NOTICE_HALT,
    }
}

fn set_bits<P: Port>(port: &mut P, register: Half, bits: u16) {
    let value = port.half(register);
    port.set_half(register, value | bits);
}

/// In the third register. Stock writes all three back.
fn change_paths<P: Port>(port: &mut P, clear: u16, set: u16) {
    let [low, middle, high] = PATHS.map(|register| port.half(register));
    for (register, value) in PATHS.into_iter().zip([low, middle, high & !clear | set]) {
        port.set_half(register, value);
    }
}

fn set_endpoints<P: Port>(port: &mut P, bits: u32) {
    let [low, high] = [ENDPOINTS_LOW, ENDPOINTS_HIGH].map(|register| port.half(register));
    port.set_half(ENDPOINTS_LOW, low | bits as u16);
    port.set_half(ENDPOINTS_HIGH, high | (bits >> 16) as u16);
}

fn clear_bits<P: Port>(port: &mut P, register: Half, bits: u16) {
    let value = port.half(register);
    port.set_half(register, value & !bits);
}
