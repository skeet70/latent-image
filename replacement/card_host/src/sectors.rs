//! Sector reads and writes of the SD card through the host controller at 0xfff50000.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sector(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SectorCount(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address(pub u32);

/// The unit of 0x7243a8's timeout and of both delays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticks(pub u32);

/// The address the card published, which CMD13 carries in its argument's high half.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardAddress(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Half {
    BlockSize = 0x04,
    BlockCount = 0x06,
    ArgumentLow = 0x08,
    ArgumentHigh = 0x0a,
    ResponseLow = 0x10,
    ResponseHigh = 0x12,
    HostControl = 0x28,
    Reset = 0x2e,
    Status = 0x30,
    Errors = 0x32,
    StatusEnable = 0x34,
    ErrorEnable = 0x36,
    StatusSignal = 0x38,
    ErrorSignal = 0x3a,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Word {
    DmaAddress = 0x00,
    Command = 0x0c,
}

pub trait Registers {
    fn half(&mut self, register: Half) -> u16;
    fn set_half(&mut self, register: Half, value: u16);
    fn word(&mut self, register: Word) -> u32;
    fn set_word(&mut self, register: Word, value: u32);
}

pub trait Notify: Registers {
    fn latch_errors(&mut self, errors: u16);
    fn notify(&mut self, status: u16);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Status(u16),
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandFailed {
    /// The device lost power, an abort was requested or the interrupt could not be routed.
    Unusable,
    /// No interrupt before the timeout.
    Silent,
    /// An error interrupt or an error response, with the controller's error status.
    Reported(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incident {
    Failed(CommandFailed),
    /// The card answered ready after the last failed try; stock reports this transfer as good.
    RefusedWhileReady,
    /// The card did not answer ready before, between or after transfers.
    NeverReady,
    /// Stock loops forever here.
    RootEndangered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    FromCard,
    ToCard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardClock {
    Off,
    Selected,
}

pub trait Platform: Registers {
    type Route;
    /// Makes the calling task the one `notify` wakes.
    fn connect(&mut self) -> Result<Self::Route, CommandFailed>;
    fn disconnect(&mut self, route: Self::Route) -> Result<(), CommandFailed>;
    fn wait(&mut self, timeout: Ticks) -> Wait;
    fn latched_errors(&mut self) -> u16;
    /// False once the device lost power or an abort was requested.
    fn usable(&mut self) -> bool;
    fn card_address(&mut self) -> CardAddress;
    fn capacity(&mut self) -> SectorCount;
    fn bounce(&mut self) -> Address;
    fn copy_sector(&mut self, to: Address, from: Address);
    fn clean_invalidate_cache(&mut self);
    /// The driver's delay 0x6ee51c.
    fn sleep(&mut self, time: Ticks);
    /// The kernel's delay 0x723ce8.
    fn delay(&mut self, time: Ticks);
    fn clock(&mut self, clock: CardClock);
    /// Whether a write of these sectors with these bytes would damage the root folder.
    fn endangers_root(&mut self, request: Request) -> bool;
    fn record(&mut self, command: Direction, incident: Incident);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum TransferError {
    OutOfRange = 6,
    Failed = 11,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addressing {
    Bytes,
    Sectors,
}

#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub first: Sector,
    pub count: SectorCount,
    pub buffer: Address,
    pub addressing: Addressing,
}

const SECTOR_BYTES: u32 = 512;
const LONGEST_READ: u32 = 65536;
/// Bounds the time to an error.
const LONGEST_WRITE: u32 = 2048;

const COMMAND_COMPLETE: u16 = 1;
const TRANSFER_COMPLETE: u16 = 1 << 1;
const DMA_BOUNDARY: u16 = 1 << 3;
const ERROR_SUMMARY: u16 = 1 << 15;
const RESERVED_STATUS: u16 = 0xee00;
const SIGNALLED_ERRORS: u16 = 0x17ff;

const RESET_ALL: u16 = 1 << 8;
const RESET_COMMAND: u16 = 1 << 9;
const RESET_DATA: u16 = 1 << 10;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Command {
    Stop = 0x0cdb_0000,
    SendStatus = 0x0d1a_0000,
    /// CMD18 by SDMA, with the host's own CMD12 after the last block.
    ReadSectors = 0x123a_0037,
    /// CMD25, as the read.
    WriteSectors = 0x193a_0027,
}

impl Command {
    fn completion(self) -> u16 {
        match self {
            Command::Stop => TRANSFER_COMPLETE,
            Command::SendStatus => COMMAND_COMPLETE,
            Command::ReadSectors | Command::WriteSectors => TRANSFER_COMPLETE | DMA_BOUNDARY,
        }
    }

    fn timeout(self) -> Ticks {
        match self {
            Command::Stop | Command::SendStatus => Ticks(110),
            Command::ReadSectors => Ticks(20_010),
            // Of the time without progress. The card may take 500 ms for one block.
            Command::WriteSectors => Ticks(2_000),
        }
    }

    fn writes(self) -> bool {
        self == Command::WriteSectors
    }

    fn direction(self) -> Direction {
        if self.writes() { Direction::ToCard } else { Direction::FromCard }
    }

    fn moves_data(word: u32) -> bool {
        word == Command::ReadSectors as u32 || word == Command::WriteSectors as u32
    }
}

/// An R1 response without error bits.
#[derive(Clone, Copy)]
struct CardStatus(u32);

impl CardStatus {
    const ERRORS: u32 = 0x7ff9_8008;

    fn parse(response: u32) -> Result<Self, CommandFailed> {
        if response & Self::ERRORS == 0 { Ok(Self(response)) } else { Err(CommandFailed::Reported(0)) }
    }

    fn ready(&self) -> bool {
        self.0 & 1 << 8 != 0
    }

    fn in_transfer_state(&self) -> bool {
        self.0 >> 9 & 15 == 4
    }
}

impl Address {
    fn takes_dma(self) -> bool {
        const UNCACHED_ALIAS: u32 = 1 << 30;
        self.0 & if self.0 & UNCACHED_ALIAS != 0 { 7 } else { 31 } == 0
    }
}

/// The interrupt handler for the commands [`read`] and [`write`] issue.
pub fn interrupt(host: &mut impl Notify) {
    let status = host.half(Half::Status);
    let errors = host.half(Half::Errors);
    if status & ERROR_SUMMARY != 0 {
        host.set_half(Half::Errors, errors);
    }
    host.set_half(Half::Status, status);
    host.latch_errors(errors);
    if status & ERROR_SUMMARY == 0 && Command::moves_data(host.word(Word::Command)) {
        if host.half(Half::BlockCount) != 0 {
            // The store restarts SDMA after a buffer boundary.
            if !cfg!(card_control_no_resume) {
                let next = host.word(Word::DmaAddress);
                host.set_word(Word::DmaAddress, next);
            }
            return;
        }
        if status & TRANSFER_COMPLETE == 0 {
            return;
        }
    }
    host.notify(status);
}

fn open_interrupts(host: &mut impl Platform, status: u16) {
    host.set_half(Half::Status, u16::MAX);
    host.set_half(Half::StatusEnable, status);
    host.set_half(Half::StatusSignal, status);
    host.set_half(Half::ErrorSignal, SIGNALLED_ERRORS);
    host.set_half(Half::Errors, u16::MAX);
    host.set_half(Half::ErrorEnable, u16::MAX);
}

fn close_interrupts(host: &mut impl Platform) {
    host.set_half(Half::Status, u16::MAX);
    host.set_half(Half::StatusEnable, 0);
    host.set_half(Half::Errors, u16::MAX);
    host.set_half(Half::ErrorEnable, 0);
    host.set_half(Half::StatusSignal, 0);
    host.set_half(Half::ErrorSignal, 0);
}

/// A write that moves on may take as long as stock allows. [`interrupt`] stores the DMA address at every buffer boundary.
fn await_interrupt(host: &mut impl Platform, command: Command, mut write_at: Option<u32>) -> Result<u16, CommandFailed> {
    const PERIODS: u32 = 10;
    for _ in 0..PERIODS {
        if let Wait::Status(status) = host.wait(command.timeout()) {
            return Ok(status);
        }
        let Some(before) = write_at else { break };
        let now = host.word(Word::DmaAddress);
        if now == before {
            break;
        }
        write_at = Some(now);
    }
    Err(CommandFailed::Silent)
}

fn issue(host: &mut impl Platform, command: Command, argument: u32) -> Result<CardStatus, CommandFailed> {
    if !host.usable() {
        return Err(CommandFailed::Unusable);
    }
    host.set_half(Half::ArgumentLow, argument as u16);
    host.set_half(Half::ArgumentHigh, (argument >> 16) as u16);
    let start = (command.writes()).then(|| host.word(Word::DmaAddress));
    host.set_word(Word::Command, command as u32);
    let status = await_interrupt(host, command, start)?;
    if !host.usable() {
        return Err(CommandFailed::Unusable);
    }
    let errors = host.latched_errors();
    if status & ERROR_SUMMARY != 0 || status & command.completion() == 0 || errors & SIGNALLED_ERRORS != 0 {
        return Err(CommandFailed::Reported(errors));
    }
    let response = u32::from(host.half(Half::ResponseHigh)) << 16 | u32::from(host.half(Half::ResponseLow));
    CardStatus::parse(response)
}

fn ask_status(host: &mut impl Platform) -> Result<CardStatus, CommandFailed> {
    let CardAddress(card) = host.card_address();
    execute(host, Command::SendStatus, u32::from(card) << 16)
}

fn execute(host: &mut impl Platform, command: Command, argument: u32) -> Result<CardStatus, CommandFailed> {
    let route = host.connect()?;
    open_interrupts(host, RESERVED_STATUS | command.completion());
    let outcome = issue(host, command, argument);
    close_interrupts(host);
    host.disconnect(route)?;
    outcome
}

fn stop(host: &mut impl Platform) -> Option<CardStatus> {
    execute(host, Command::Stop, 0).ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Poll {
    Ready,
    Busy,
    /// [`UNANSWERED`] CMD13 in a row got no response.
    Unanswered,
}

const UNANSWERED: u32 = 3;

/// `answer`, the last command's response, takes the place of the first CMD13.
fn poll_ready(host: &mut impl Platform, tries: u32, answer: Option<CardStatus>) -> Poll {
    let mut answer = answer;
    let mut unanswered = 0;
    for attempt in 0..tries {
        let status = answer.take().map_or_else(|| ask_status(host), Ok);
        match status {
            Ok(status) if status.ready() => return Poll::Ready,
            // `Reported(0)` is a response with error bits, as after an illegal CMD12.
            Ok(_) | Err(CommandFailed::Reported(0)) => unanswered = 0,
            Err(_) => {
                unanswered += 1;
                if unanswered == UNANSWERED {
                    return Poll::Unanswered;
                }
            }
        }
        if attempt != 0 {
            host.sleep(Ticks(1));
        }
    }
    Poll::Busy
}

fn await_ready(host: &mut impl Platform, tries: u32, answer: Option<CardStatus>) -> Result<(), Incident> {
    if poll_ready(host, tries, answer) == Poll::Ready { Ok(()) } else { Err(Incident::NeverReady) }
}

/// The end of a write. The write's own response came before its data, so only a later answer tells of an error with them.
fn await_stored(host: &mut impl Platform) -> Result<(), CommandFailed> {
    const TRIES: u32 = 1000;
    let mut unanswered = 0;
    for _ in 0..TRIES {
        match ask_status(host) {
            Ok(status) if status.ready() && status.in_transfer_state() => return Ok(()),
            Ok(_) => unanswered = 0,
            Err(failure @ (CommandFailed::Reported(0) | CommandFailed::Unusable)) => return Err(failure),
            Err(failure) => {
                unanswered += 1;
                if unanswered == UNANSWERED {
                    return Err(failure);
                }
            }
        }
        host.sleep(Ticks(1));
    }
    Err(CommandFailed::Silent)
}

fn reset(host: &mut impl Platform, line: u16) {
    const POLLS: u32 = 5;
    let kept = host.half(Half::Reset) & !(RESET_ALL | RESET_COMMAND | RESET_DATA);
    host.set_half(Half::Reset, kept | line);
    for _ in 0..POLLS {
        host.sleep(Ticks(1));
        if host.half(Half::Reset) & line == 0 {
            break;
        }
    }
}

fn reset_lines(host: &mut impl Platform) {
    reset(host, RESET_COMMAND);
    reset(host, RESET_DATA);
}

fn settle(host: &mut impl Platform) -> Result<(), Incident> {
    const ROUNDS: u32 = 10;
    const CONSECUTIVE: u32 = 5;
    const UNANSWERED_ROUNDS: u32 = 3;
    let (mut ready, mut unanswered) = (0, 0);
    for _ in 0..ROUNDS {
        let answer = stop(host);
        let poll = poll_ready(host, 100, answer);
        if poll == Poll::Ready {
            unanswered = 0;
            ready += 1;
            if ready == CONSECUTIVE {
                return Ok(());
            }
            continue;
        }
        reset_lines(host);
        host.sleep(Ticks(1));
        ready = 0;
        unanswered = if poll == Poll::Unanswered { unanswered + 1 } else { 0 };
        if unanswered == UNANSWERED_ROUNDS {
            break;
        }
    }
    Err(Incident::NeverReady)
}

/// The block count register holds [`LONGEST_READ`] as 0.
fn transfer(host: &mut impl Platform, command: Command, argument: u32, count: SectorCount, memory: Address) -> Option<CardStatus> {
    const BLOCK_SIZE: u16 = 0xfff;
    const DMA_SELECT: u16 = 3 << 3;
    host.set_half(Half::BlockCount, count.0 as u16);
    let size = host.half(Half::BlockSize);
    host.set_half(Half::BlockSize, size & !BLOCK_SIZE | SECTOR_BYTES as u16);
    let control = host.half(Half::HostControl);
    host.set_half(Half::HostControl, control & !DMA_SELECT);
    host.set_word(Word::DmaAddress, memory.0);
    host.clean_invalidate_cache();
    let outcome = execute(host, command, argument).and_then(|status| {
        if command.writes() {
            await_stored(host)?;
        }
        Ok(status)
    });
    match outcome {
        Ok(status) => Some(status),
        Err(failure) => {
            host.record(command.direction(), Incident::Failed(failure));
            None
        }
    }
}

fn transfer_with_retries(host: &mut impl Platform, command: Command, argument: u32, count: SectorCount, memory: Address) -> Result<(), Incident> {
    let writes = command.writes();
    let retries = if writes { 1 } else { 3 };
    let mut answer = transfer(host, command, argument, count, memory);
    if answer.is_none() {
        settle(host)?;
        // The controller may still hold the failed write's data.
        if writes {
            reset_lines(host);
        }
        let mut settled = Err(Incident::NeverReady);
        for _ in 0..retries {
            host.delay(Ticks(50));
            answer = transfer(host, command, argument, count, memory);
            if answer.is_some() {
                break;
            }
            let stopped = stop(host);
            settled = await_ready(host, 100, stopped);
        }
        if answer.is_none() {
            settled?;
            return Err(Incident::RefusedWhileReady);
        }
    }
    if writes { Ok(()) } else { await_ready(host, 4000, answer) }
}

fn move_all(host: &mut impl Platform, command: Command, request: Request) -> Result<(), Incident> {
    const READY_BEFORE: u32 = 3;
    let writes = command.writes();
    await_ready(host, READY_BEFORE, None)?;
    let (mut done, mut memory) = (0, request.buffer);
    while done < request.count.0 {
        let sector = request.first.0 + done;
        let argument = match request.addressing {
            Addressing::Sectors => sector,
            Addressing::Bytes => sector * SECTOR_BYTES,
        };
        let count = if memory.takes_dma() {
            let count = (request.count.0 - done).min(if writes { LONGEST_WRITE } else { LONGEST_READ });
            transfer_with_retries(host, command, argument, SectorCount(count), memory)?;
            count
        } else {
            let bounce = host.bounce();
            if writes {
                host.copy_sector(bounce, memory);
            }
            transfer_with_retries(host, command, argument, SectorCount(1), bounce)?;
            if !writes {
                host.copy_sector(memory, bounce);
            }
            1
        };
        done += count;
        memory = Address(memory.0.wrapping_add(count * SECTOR_BYTES));
    }
    Ok(())
}

fn run(host: &mut impl Platform, command: Command, request: Request) -> Result<(), TransferError> {
    host.clock(CardClock::Selected);
    let outcome = move_all(host, command, request);
    if let Err(incident) = outcome {
        if host.usable() {
            host.record(command.direction(), incident);
        }
        stop(host);
        if command.writes() {
            reset_lines(host);
        }
    }
    host.clock(CardClock::Off);
    outcome.map_err(|_| TransferError::Failed)
}

fn within(host: &mut impl Platform, request: Request) -> Result<(), TransferError> {
    match request.first.0.checked_add(request.count.0) {
        Some(end) if end <= host.capacity().0 => Ok(()),
        _ => Err(TransferError::OutOfRange),
    }
}

pub fn read(host: &mut impl Platform, request: Request) -> Result<(), TransferError> {
    within(host, request)?;
    run(host, Command::ReadSectors, request)
}

/// After an error the sectors may hold old bytes, new bytes or both.
pub fn write(host: &mut impl Platform, request: Request) -> Result<(), TransferError> {
    if host.endangers_root(request) {
        host.record(Direction::ToCard, Incident::RootEndangered);
        return Err(TransferError::Failed);
    }
    within(host, request)?;
    run(host, Command::WriteSectors, request)
}
