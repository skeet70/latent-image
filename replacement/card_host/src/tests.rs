use crate::sectors::*;

const SECTOR: usize = 512;
const MEMORY: u32 = 0x4000_0000;
const MEMORY_BYTES: usize = 0x1_0000;
const BOUNCE: Address = Address(MEMORY + 0xf000);
const CARD_ADDRESS: u16 = 0x1234;
const CARD_SECTORS: u32 = 64;
const READY: u32 = 0x900;
const DATA_CRC: u16 = 1 << 5;

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    DataCrc,
    /// The error status is set, but the posted status has no summary bit.
    UnsummarizedCrc,
    NoInterrupt,
    /// This read and the next commands end as `loss` says.
    Lost { loss: Loss, next: u32 },
}

#[derive(Clone, Copy, PartialEq)]
enum Loss {
    NoInterrupt,
    CommandTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Store {
    Half(Half, u16),
    Word(Word, u32),
}

/// A card behind a controller that stops SDMA at every 4 KiB boundary until its address is stored again.
struct Camera {
    memory_at: u32,
    memory: Vec<u8>,
    stores: Vec<Store>,
    card: Vec<u8>,
    byte_addressed: bool,
    registers: [u16; 0x20],
    faults: Vec<Fault>,
    lost: Option<(Loss, u32)>,
    elapsed: u32,
    busy_answers: u32,
    /// CMD12 gets no response, as from a card in transfer state.
    refuses_stop: bool,
    /// CMD13 answers that carry the illegal-command bit.
    illegal_answers: u32,
    reads: u32,
    powered: bool,
    clocked: bool,
    connected: bool,
    errors: u16,
    event: Option<u16>,
    pending: Option<Transfer>,
    incidents: Vec<Incident>,
    root_in_danger: bool,
    busy_after_write: bool,
    /// CMD13 answers after a write that say it was not stored.
    write_errors: u32,
    /// The second write is not stored either.
    fail_again: bool,
    /// A write moves one buffer in each wait and ends no wait before the last.
    slow: bool,
    direction: Direction,
}

struct Transfer {
    writes: bool,
    card_at: usize,
    memory_at: usize,
    left: usize,
    resumed: bool,
}

impl Camera {
    fn new() -> Self {
        Camera {
            memory_at: MEMORY,
            memory: vec![0xee; MEMORY_BYTES],
            stores: Vec::new(),
            card: (0..CARD_SECTORS as usize * SECTOR).map(|at| (at / SECTOR * 7 + at % 251) as u8).collect(),
            byte_addressed: false,
            registers: [0; 0x20],
            faults: Vec::new(),
            lost: None,
            elapsed: 0,
            busy_answers: 0,
            refuses_stop: false,
            illegal_answers: 0,
            reads: 0,
            powered: true,
            clocked: false,
            connected: false,
            errors: 0,
            event: None,
            pending: None,
            incidents: Vec::new(),
            root_in_danger: false,
            busy_after_write: false,
            write_errors: 0,
            fail_again: false,
            slow: false,
            direction: Direction::FromCard,
        }
    }

    fn read(&mut self, first: u32, count: u32, buffer: Address) -> Result<(), TransferError> {
        let addressing = if self.byte_addressed { Addressing::Bytes } else { Addressing::Sectors };
        read(self, Request { first: Sector(first), count: SectorCount(count), buffer, addressing })
    }

    fn write(&mut self, first: u32, count: u32, buffer: Address) -> Result<(), TransferError> {
        let addressing = if self.byte_addressed { Addressing::Bytes } else { Addressing::Sectors };
        self.direction = Direction::ToCard;
        write(self, Request { first: Sector(first), count: SectorCount(count), buffer, addressing })
    }

    fn sectors(&self, first: usize, count: usize) -> &[u8] {
        &self.card[first * SECTOR..(first + count) * SECTOR]
    }

    fn bytes(&self, at: Address, sectors: usize) -> &[u8] {
        let at = (at.0 - self.memory_at) as usize;
        &self.memory[at..at + sectors * SECTOR]
    }

    fn raise(&mut self, status: u16, errors: u16) {
        self.registers[0x18] |= status;
        self.registers[0x19] |= errors;
        if self.registers[0x18] & self.registers[0x1c] != 0 || self.registers[0x19] & self.registers[0x1d] != 0 {
            assert!(self.connected, "an interrupt without a handler");
            interrupt(self);
        }
    }

    fn answer(&mut self, response: u32) {
        self.registers[8] = response as u16;
        self.registers[9] = (response >> 16) as u16;
    }

    fn start(&mut self, command: u32) {
        assert!(self.clocked, "a command without the card clock");
        let argument = u32::from(self.registers[4]) | u32::from(self.registers[5]) << 16;
        if let Some((loss, left)) = self.lost {
            self.lost = (left > 1).then_some((loss, left - 1));
            return self.lose(loss);
        }
        match command {
            0x0cdb_0000 if self.refuses_stop => self.lose(Loss::CommandTimeout),
            0x0cdb_0000 => {
                self.pending = None;
                self.answer(READY);
                self.raise(2, 0);
            }
            0x0d1a_0000 => {
                assert_eq!(argument, u32::from(CARD_ADDRESS) << 16);
                if self.reads > 0 && self.illegal_answers > 0 {
                    self.illegal_answers -= 1;
                    self.answer(READY | 1 << 22);
                    return self.raise(1, 0);
                }
                if self.reads > 0 && self.write_errors > 0 {
                    self.write_errors -= 1;
                    self.answer(READY | 1 << 21);
                    return self.raise(1, 0);
                }
                let busy = self.busy_answers > 0;
                self.busy_answers = self.busy_answers.saturating_sub(1);
                self.answer(if busy { 0xe00 } else { READY });
                self.raise(1, 0);
            }
            0x123a_0037 | 0x193a_0027 => {
                self.reads += 1;
                if self.reads == 2 && self.fail_again { self.write_errors = 1; }
                if command == 0x193a_0027 && self.busy_after_write {
                    self.busy_answers = u32::MAX;
                    self.answer(0xe00);
                } else {
                    self.answer(READY);
                }
                let fault = if self.faults.is_empty() { None } else { Some(self.faults.remove(0)) };
                match fault {
                    Some(Fault::DataCrc) => self.raise(0x8000, DATA_CRC),
                    Some(Fault::UnsummarizedCrc) => {
                        self.registers[Half::BlockCount as usize / 2] = 0;
                        self.raise(3, DATA_CRC);
                    }
                    Some(Fault::NoInterrupt) => {}
                    Some(Fault::Lost { loss, next }) => {
                        self.lost = Some((loss, next));
                        self.lose(loss);
                    }
                    None => {
                        let memory_at = (u32::from(self.registers[0]) | u32::from(self.registers[1]) << 16) - self.memory_at;
                        assert_eq!(self.registers[2] & 0xfff, 512);
                        self.pending = Some(Transfer {
                            card_at: argument as usize * if self.byte_addressed { 1 } else { SECTOR },
                            memory_at: memory_at as usize,
                            writes: command == 0x193a_0027,
                            left: usize::from(self.registers[3]) * SECTOR,
                            resumed: true,
                        });
                        if !self.slow { self.run_transfer(); }
                    }
                }
            }
            other => panic!("the unit issued {other:#x}"),
        }
    }

    fn lose(&mut self, loss: Loss) {
        if loss == Loss::CommandTimeout {
            self.raise(0x8000, 1);
        }
    }

    fn run_transfer(&mut self) {
        while let Some(mut transfer) = self.pending.take_if(|transfer| transfer.resumed) {
            let length = transfer.left.min(4096 - transfer.memory_at % 4096);
            let (card, memory) = (&mut self.card[transfer.card_at..][..length], &mut self.memory[transfer.memory_at..][..length]);
            if transfer.writes { card.copy_from_slice(memory) } else { memory.copy_from_slice(card) }
            transfer.card_at += length;
            transfer.memory_at += length;
            transfer.left -= length;
            transfer.resumed = false;
            let next = self.memory_at + transfer.memory_at as u32;
            self.registers[0] = next as u16;
            self.registers[1] = (next >> 16) as u16;
            self.registers[3] = transfer.left.div_ceil(SECTOR) as u16;
            if transfer.left == 0 {
                self.raise(3, 0);
            } else {
                self.pending = Some(transfer);
                self.raise(9, 0);
                if self.slow { return; }
            }
        }
    }
}

impl Registers for Camera {
    fn half(&mut self, register: Half) -> u16 {
        self.registers[register as usize / 2]
    }
    fn set_half(&mut self, register: Half, value: u16) {
        self.stores.push(Store::Half(register, value));
        let slot = &mut self.registers[register as usize / 2];
        match register {
            Half::Status | Half::Errors => *slot &= !value,
            Half::Reset => *slot = value & 0xff,
            _ => *slot = value,
        }
    }
    fn word(&mut self, register: Word) -> u32 {
        let at = register as usize / 2;
        u32::from(self.registers[at]) | u32::from(self.registers[at + 1]) << 16
    }
    fn set_word(&mut self, register: Word, value: u32) {
        self.stores.push(Store::Word(register, value));
        let at = register as usize / 2;
        self.registers[at] = value as u16;
        self.registers[at + 1] = (value >> 16) as u16;
        match register {
            Word::Command => self.start(value),
            Word::DmaAddress => {
                if let Some(transfer) = &mut self.pending {
                    transfer.resumed = true;
                }
            }
        }
    }
}

impl Notify for Camera {
    fn latch_errors(&mut self, errors: u16) {
        self.errors = errors;
    }
    fn notify(&mut self, status: u16) {
        self.event = Some(status);
    }
}

impl Platform for Camera {
    type Route = ();

    fn connect(&mut self) -> Result<(), CommandFailed> {
        self.event = None;
        self.connected = true;
        Ok(())
    }
    fn disconnect(&mut self, (): ()) -> Result<(), CommandFailed> {
        self.connected = false;
        Ok(())
    }
    fn wait(&mut self, timeout: Ticks) -> Wait {
        if self.slow && self.pending.is_some() {
            self.run_transfer();
            if self.event.is_some() { self.elapsed += timeout.0; }
        }
        self.event.take().map_or_else(
            || {
                self.elapsed += timeout.0;
                Wait::Expired
            },
            Wait::Status,
        )
    }
    fn latched_errors(&mut self) -> u16 {
        self.errors
    }
    fn usable(&mut self) -> bool {
        self.powered
    }
    fn card_address(&mut self) -> CardAddress {
        CardAddress(CARD_ADDRESS)
    }
    fn capacity(&mut self) -> SectorCount {
        SectorCount((self.card.len() / SECTOR) as u32)
    }
    fn bounce(&mut self) -> Address {
        BOUNCE
    }
    fn copy_sector(&mut self, to: Address, from: Address) {
        let (to, from) = ((to.0 - self.memory_at) as usize, (from.0 - self.memory_at) as usize);
        self.memory.copy_within(from..from + SECTOR, to);
    }
    fn clean_invalidate_cache(&mut self) {}
    fn sleep(&mut self, time: Ticks) {
        self.elapsed += time.0;
    }
    fn delay(&mut self, time: Ticks) {
        self.elapsed += time.0;
    }
    fn clock(&mut self, clock: CardClock) {
        self.clocked = clock == CardClock::Selected;
    }
    fn record(&mut self, direction: Direction, incident: Incident) {
        assert_eq!(direction, self.direction);
        self.incidents.push(incident);
    }
    fn endangers_root(&mut self, request: Request) -> bool {
        self.root_in_danger && request.count.0 != 0
    }
}

#[test]
fn a_read_across_dma_boundaries_delivers_the_card_bytes() {
    let mut camera = Camera::new();
    let buffer = Address(MEMORY + 0xe00);
    assert_eq!(camera.read(5, 20, buffer), Ok(()));
    assert_eq!(camera.bytes(buffer, 20), camera.sectors(5, 20));
    assert!(camera.memory[0xe00 + 20 * SECTOR..0xf000].iter().all(|byte| *byte == 0xee));
    assert!(!camera.clocked);
}

#[test]
fn a_buffer_dma_cannot_reach_gets_the_same_bytes() {
    for offset in [1, 2, 4] {
        let mut camera = Camera::new();
        let buffer = Address(MEMORY + 0x100 + offset);
        assert_eq!(camera.read(9, 3, buffer), Ok(()));
        assert_eq!(camera.bytes(buffer, 3), camera.sectors(9, 3));
    }
}

#[test]
fn a_byte_addressed_card_returns_the_requested_sectors() {
    let mut camera = Camera::new();
    camera.byte_addressed = true;
    assert_eq!(camera.read(7, 2, Address(MEMORY)), Ok(()));
    assert_eq!(camera.bytes(Address(MEMORY), 2), camera.sectors(7, 2));
}

#[test]
fn a_range_past_the_last_sector_is_refused_without_a_transfer() {
    for (first, count) in [(CARD_SECTORS, 1), (CARD_SECTORS - 1, 2), (u32::MAX, 2)] {
        let mut camera = Camera::new();
        assert_eq!(camera.read(first, count, Address(MEMORY)), Err(TransferError::OutOfRange));
        assert_eq!(camera.reads, 0);
    }
    assert_eq!(Camera::new().read(CARD_SECTORS - 1, 1, Address(MEMORY)), Ok(()));
}

#[test]
fn a_passing_fault_is_retried_to_the_right_bytes() {
    for (fault, failure) in [
        (Fault::DataCrc, CommandFailed::Reported(DATA_CRC)),
        (Fault::UnsummarizedCrc, CommandFailed::Reported(DATA_CRC)),
        (Fault::NoInterrupt, CommandFailed::Silent),
    ] {
        let mut camera = Camera::new();
        camera.faults = vec![fault, fault];
        assert_eq!(camera.read(3, 4, Address(MEMORY)), Ok(()));
        assert_eq!(camera.bytes(Address(MEMORY), 4), camera.sectors(3, 4));
        assert_eq!(camera.incidents, [Incident::Failed(failure); 2]);
    }
}

/// Stock's 0x6f3dd4 returns its last ready poll here, so 0x6f4910 reports success with the buffer unread.
#[test]
fn four_failed_transfers_are_an_error_although_the_card_answers_ready() {
    let mut camera = Camera::new();
    camera.faults = vec![Fault::DataCrc; 4];
    assert_eq!(camera.read(3, 4, Address(MEMORY)), Err(TransferError::Failed));
    assert!(!camera.clocked);
    assert_eq!(camera.incidents.iter().filter(|incident| **incident == Incident::RefusedWhileReady).count(), 1);
}

#[test]
fn a_card_that_stops_answering_is_given_up_soon() {
    for (loss, longest) in [(Loss::NoInterrupt, 20_010 + 1_500), (Loss::CommandTimeout, 50)] {
        let mut camera = Camera::new();
        camera.faults = vec![Fault::Lost { loss, next: u32::MAX }];
        assert_eq!(camera.read(3, 4, Address(MEMORY)), Err(TransferError::Failed));
        assert!(camera.elapsed <= longest, "{} ticks", camera.elapsed);
        assert_eq!(camera.incidents.last(), Some(&Incident::NeverReady));
        assert!(!camera.clocked);
    }
}

#[test]
fn a_card_that_answers_again_after_two_line_resets_is_read() {
    for loss in [Loss::NoInterrupt, Loss::CommandTimeout] {
        let mut camera = Camera::new();
        camera.faults = vec![Fault::Lost { loss, next: 8 }];
        assert_eq!(camera.read(3, 4, Address(MEMORY)), Ok(()));
        assert_eq!(camera.bytes(Address(MEMORY), 4), camera.sectors(3, 4));
    }
}

#[test]
fn answers_with_an_error_bit_do_not_count_as_silence() {
    let mut camera = Camera::new();
    camera.faults = vec![Fault::DataCrc];
    camera.refuses_stop = true;
    camera.illegal_answers = 9;
    assert_eq!(camera.read(3, 4, Address(MEMORY)), Ok(()));
    assert_eq!(camera.bytes(Address(MEMORY), 4), camera.sectors(3, 4));
}

#[test]
fn a_busy_card_is_waited_for() {
    let mut camera = Camera::new();
    camera.busy_answers = 2;
    assert_eq!(camera.read(0, 1, Address(MEMORY)), Ok(()));
    camera.busy_answers = u32::MAX;
    assert_eq!(camera.read(0, 1, Address(MEMORY)), Err(TransferError::Failed));
}

#[test]
fn a_device_without_power_is_an_error() {
    let mut camera = Camera::new();
    camera.powered = false;
    assert_eq!(camera.read(0, 1, Address(MEMORY)), Err(TransferError::Failed));
}

/// Stock's stores to the controller for one read of 16 sectors at 0x850 to 0x42183e08, recorded in the emulator on PLAY,
/// without the clock's.
const STOCK_READ: [Store; 40] = [
    Store::Half(Half::Status, 0xffff),
    Store::Half(Half::StatusEnable, 0xee01),
    Store::Half(Half::StatusSignal, 0xee01),
    Store::Half(Half::ErrorSignal, 0x17ff),
    Store::Half(Half::Errors, 0xffff),
    Store::Half(Half::ErrorEnable, 0xffff),
    Store::Half(Half::ArgumentLow, 0x0),
    Store::Half(Half::ArgumentHigh, 0x1234),
    Store::Word(Word::Command, 0xd1a0000),
    Store::Half(Half::Status, 0x1),
    Store::Half(Half::Status, 0xffff),
    Store::Half(Half::StatusEnable, 0x0),
    Store::Half(Half::Errors, 0xffff),
    Store::Half(Half::ErrorEnable, 0x0),
    Store::Half(Half::StatusSignal, 0x0),
    Store::Half(Half::ErrorSignal, 0x0),
    Store::Half(Half::BlockCount, 0x10),
    Store::Half(Half::BlockSize, 0x200),
    Store::Half(Half::HostControl, 0xfc2),
    Store::Word(Word::DmaAddress, 0x42183e08),
    Store::Half(Half::Status, 0xffff),
    Store::Half(Half::StatusEnable, 0xee0a),
    Store::Half(Half::StatusSignal, 0xee0a),
    Store::Half(Half::ErrorSignal, 0x17ff),
    Store::Half(Half::Errors, 0xffff),
    Store::Half(Half::ErrorEnable, 0xffff),
    Store::Half(Half::ArgumentLow, 0x850),
    Store::Half(Half::ArgumentHigh, 0x0),
    Store::Word(Word::Command, 0x123a0037),
    Store::Half(Half::Status, 0x9),
    Store::Word(Word::DmaAddress, 0x42184000),
    Store::Half(Half::Status, 0x9),
    Store::Word(Word::DmaAddress, 0x42185000),
    Store::Half(Half::Status, 0x3),
    Store::Half(Half::Status, 0xffff),
    Store::Half(Half::StatusEnable, 0x0),
    Store::Half(Half::Errors, 0xffff),
    Store::Half(Half::ErrorEnable, 0x0),
    Store::Half(Half::StatusSignal, 0x0),
    Store::Half(Half::ErrorSignal, 0x0),
];

#[test]
fn a_dma_read_makes_stocks_register_stores() {
    let mut camera = Camera::new();
    camera.memory_at = 0x4218_0000;
    camera.card = vec![0x5a; 0x860 * SECTOR];
    camera.registers[Half::HostControl as usize / 2] = 0xfc2;
    camera.registers[Half::BlockSize as usize / 2] = 0x200;
    assert_eq!(camera.read(0x850, 16, Address(0x4218_3e08)), Ok(()));
    assert_eq!(camera.stores, STOCK_READ);
}

/// Memory with a pattern, and the card's sectors after a write of `count` from `first`.
fn written(camera: &mut Camera, first: u32, count: u32, buffer: Address) -> Result<(), TransferError> {
    for (at, byte) in camera.memory.iter_mut().enumerate() { *byte = (at / 3 + at % 249) as u8; }
    let before = camera.card.clone();
    let result = camera.write(first, count, buffer);
    let (from, to) = (first as usize * SECTOR, (first + count) as usize * SECTOR);
    assert_eq!((&camera.card[..from], &camera.card[to..]), (&before[..from], &before[to..]), "a sector outside the request changed");
    if result.is_ok() {
        let at = (buffer.0 - camera.memory_at) as usize;
        assert_eq!(camera.card[from..to], camera.memory[at..at + (to - from)]);
    }
    result
}

#[test]
fn a_write_puts_the_bytes_of_any_buffer_on_the_card() {
    for offset in [0, 8, 1, 2, 4] {
        for byte_addressed in [false, true] {
            let mut camera = Camera::new();
            camera.byte_addressed = byte_addressed;
            assert_eq!(written(&mut camera, 5, 20, Address(MEMORY + 0xe00 + offset)), Ok(()), "{offset}");
            assert!(!camera.clocked);
        }
    }
}

#[test]
fn a_write_that_fails_once_is_repeated_and_one_that_fails_twice_is_an_error() {
    for (fault, failure) in [
        (Fault::DataCrc, CommandFailed::Reported(DATA_CRC)),
        (Fault::UnsummarizedCrc, CommandFailed::Reported(DATA_CRC)),
        (Fault::NoInterrupt, CommandFailed::Silent),
    ] {
        let mut camera = Camera::new();
        camera.faults = vec![fault];
        assert_eq!(written(&mut camera, 3, 4, Address(MEMORY)), Ok(()));
        assert_eq!(camera.incidents, [Incident::Failed(failure)]);
        let mut camera = Camera::new();
        camera.faults = vec![fault; 2];
        assert_eq!(written(&mut camera, 3, 4, Address(MEMORY)), Err(TransferError::Failed));
        assert_eq!(camera.incidents.last(), Some(&Incident::RefusedWhileReady));
        assert!(!camera.clocked);
    }
}

#[test]
fn a_dead_card_ends_a_write_within_four_seconds() {
    for loss in [Loss::NoInterrupt, Loss::CommandTimeout] {
        let mut camera = Camera::new();
        camera.faults = vec![Fault::Lost { loss, next: u32::MAX }];
        assert_eq!(written(&mut camera, 3, 4, Address(MEMORY)), Err(TransferError::Failed));
        assert!(camera.elapsed <= 4_000, "{} ticks", camera.elapsed);
        assert_eq!(camera.incidents.last(), Some(&Incident::NeverReady));
    }
}

#[test]
fn a_card_that_stays_busy_after_a_write_is_an_error_within_four_seconds() {
    let mut camera = Camera::new();
    camera.busy_after_write = true;
    assert_eq!(written(&mut camera, 3, 4, Address(MEMORY)), Err(TransferError::Failed));
    assert!(camera.elapsed <= 4_000, "{} ticks", camera.elapsed);
}

#[test]
fn a_write_outside_the_card_or_over_the_root_folder_issues_no_command() {
    for (first, count) in [(CARD_SECTORS, 1), (CARD_SECTORS - 1, 2), (u32::MAX, 2)] {
        let mut camera = Camera::new();
        assert_eq!(camera.write(first, count, Address(MEMORY)), Err(TransferError::OutOfRange));
        assert!(camera.stores.is_empty());
    }
    let mut camera = Camera::new();
    camera.root_in_danger = true;
    assert_eq!(camera.write(1, 1, Address(MEMORY)), Err(TransferError::Failed));
    assert!(camera.stores.is_empty());
    assert_eq!(camera.incidents, [Incident::RootEndangered]);
}

/// Recorded as the read, in a photo's save: one write of 16 sectors at 0x860 from 0x42183e08. Stock cleans the cache at
/// the same place in both directions (0x6f3268).
#[test]
fn a_dma_write_makes_stocks_register_stores() {
    let mut camera = Camera::new();
    camera.memory_at = 0x4218_0000;
    camera.card = vec![0x5a; 0x870 * SECTOR];
    camera.registers[Half::HostControl as usize / 2] = 0xfc2;
    camera.registers[Half::BlockSize as usize / 2] = 0x200;
    let mut stores = STOCK_READ;
    stores[26] = Store::Half(Half::ArgumentLow, 0x860);
    stores[28] = Store::Word(Word::Command, 0x193a_0027);
    assert_eq!(camera.write(0x860, 16, Address(0x4218_3e08)), Ok(()));
    assert_eq!(camera.stores[..40], stores);
    // Stock takes the write's own response for the card's answer and asks no more.
    assert_eq!(camera.stores[40..], STOCK_READ[..16]);
}

#[test]
fn a_slow_card_that_moves_on_is_waited_for() {
    let mut camera = Camera::new();
    camera.slow = true;
    assert_eq!(written(&mut camera, 3, 40, Address(MEMORY)), Ok(()));
    assert!(camera.elapsed > 4_000 && camera.incidents.is_empty(), "{} ticks", camera.elapsed);
}

#[test]
fn a_write_the_card_did_not_store_is_repeated_once() {
    for (errors, result) in [(1, Ok(())), (2, Err(TransferError::Failed))] {
        let mut camera = Camera::new();
        // The settling between the two writes also asks for the status.
        camera.write_errors = 1;
        camera.fail_again = errors == 2;
        assert_eq!(written(&mut camera, 3, 4, Address(MEMORY)), result);
        assert_eq!(camera.incidents[0], Incident::Failed(CommandFailed::Reported(0)));
    }
}

#[test]
fn the_controller_is_reset_between_a_failed_write_and_the_next() {
    for faults in [vec![Fault::DataCrc], vec![Fault::NoInterrupt], vec![Fault::DataCrc; 2], vec![Fault::NoInterrupt; 2]] {
        let mut camera = Camera::new();
        let given_up = faults.len() == 2;
        camera.faults = faults;
        assert_eq!(written(&mut camera, 3, 4, Address(MEMORY)).is_err(), given_up);
        if given_up { assert_eq!(written(&mut camera, 9, 1, Address(MEMORY)), Ok(())); }
        let write = Store::Word(Word::Command, 0x193a_0027);
        let mut between = camera.stores.split(|store| *store == write).skip(if given_up { 2 } else { 1 });
        let between = between.next().unwrap();
        for line in [1 << 9, 1 << 10] {
            assert!(between.iter().any(|store| matches!(store, Store::Half(Half::Reset, value) if value & line != 0)));
        }
    }
}
