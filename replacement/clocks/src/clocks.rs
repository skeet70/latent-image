use crate::gates::{Bank, Gate, LINES};

/// One of the ten clocks with a level, by its register's place from `0xfff88000`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Clock(u8);
impl Clock {
    pub(crate) const COUNT: usize = 10;
    pub(crate) const PERFORMANCE: [Self; 2] = [Self(0), Self(1)];
    pub(crate) const fn new(number: u32) -> Option<Self> { if number < Self::COUNT as u32 { Some(Self(number as u8)) } else { None } }
    pub(crate) const fn index(self) -> usize { self.0 as usize }
    /// Clock 9's register also holds the display's and the sensor's selections.
    const fn shift(self) -> u32 { if self.0 == 9 { 28 } else { 0 } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Level(u8);
impl Level {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const FULL: Self = Self(8);
    pub(crate) const fn new(number: u32) -> Option<Self> { if number < 12 { Some(Self(number as u8)) } else { None } }
}

/// One of the 37 places in a clock's list of requests. The highest request up to the clock's limit decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Requester(u8);
impl Requester {
    const COUNT: usize = 37;
    pub(crate) const PERFORMANCE: Self = Self(0);
    pub(crate) const fn new(number: u32) -> Option<Self> { if number < Self::COUNT as u32 { Some(Self(number as u8)) } else { None } }
}

/// One of the 19 places in the list of requests that decides the performance request of `Clock::PERFORMANCE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PerformanceUser(u8);
impl PerformanceUser {
    const COUNT: usize = 19;
    pub(crate) const fn new(number: u32) -> Option<Self> { if number < Self::COUNT as u32 { Some(Self(number as u8)) } else { None } }
}

type Field = Option<u8>;
const ___: Field = None;
const F0: Field = Some(0);
const F1: Field = Some(1);
const F2: Field = Some(2);
const F3: Field = Some(3);
const F4: Field = Some(4);
const F5: Field = Some(5);
const F6: Field = Some(6);
const F7: Field = Some(7);
/// Stock's table at `0x7a20d4`: a clock's three-bit field by level, `None` for a level it does not have.
const FIELDS: [[Field; 12]; Clock::COUNT] = [
    [F7, F6, F5, ___, F4, F3, F2, F1, F0, ___, ___, ___],
    [F7, F6, F5, ___, F4, F3, F2, F1, F0, ___, ___, ___],
    [F7, F6, F5, ___, F4, F3, F2, F1, F0, ___, ___, ___],
    [F7, ___, F6, ___, F5, F4, F3, F2, F1, F0, ___, ___],
    [F7, F6, F5, ___, F4, F3, F2, F1, F0, ___, ___, ___],
    [F6, ___, ___, F5, ___, F4, F3, F2, F1, ___, F0, ___],
    [F5, ___, ___, F4, ___, F3, F2, F1, F0, ___, ___, ___],
    [F7, F6, F5, ___, F4, F3, F2, F1, F0, ___, ___, ___],
    [F7, F6, F5, ___, F4, F3, F2, F1, F0, ___, ___, ___],
    [F7, ___, ___, F6, ___, F5, F4, F3, F2, ___, F1, F0],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Error {
    Argument = -30,
    Handle = -20,
    NotReady = -255,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Register {
    Level(Clock),
    Gates(Bank),
    /// Bit 28 requests the clock, bit 24 answers.
    AvClock,
}
impl Register {
    #[cfg(target_arch = "arm")]
    pub(crate) const fn offset(self) -> u32 {
        match self {
            Self::Level(clock) => 4 * clock.0 as u32,
            Self::Gates(Bank::First) => 0x2c,
            Self::Gates(Bank::Second) => 0x30,
            Self::AvClock => 0x48,
        }
    }
}

/// An open gate, never 0.
pub(crate) type Handle = u32;

/// Called with interrupts masked and the cross-core lock held.
pub(crate) trait Board {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    /// Gives the free place `gate` of `handles` a handle no other has.
    fn allocate(&mut self, gate: Gate, handles: &mut [Handle; LINES.len()]);
    /// Whether stock has asked for the gates to stay open, which it does once and for good.
    fn keeps_gates_open(&mut self) -> bool;
    /// Counts of 1/3 us since `earlier`, which was read less than 10 ms before, and the count now.
    fn elapsed(&mut self, earlier: u32) -> (u32, u32);
    fn count(&mut self) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AvUser { Sensor = 0, Display = 1 }
impl AvUser {
    pub(crate) const fn new(number: u32) -> Option<Self> { match number { 0 => Some(Self::Sensor), 1 => Some(Self::Display), _ => None } }
}
const AV_REQUEST: u32 = 1 << 28;
const AV_READY: u32 = 1 << 24;
/// 100 ms. No ready time has been measured on a camera; `AvWaits::longest` measures it.
const AV_WAIT: u32 = 300_000;
/// Polls without a count, which a running timer ends after a few.
const STILL_POLLS: u32 = 1_000;

/// What the AV clock's waits showed, read over USB.
#[repr(C)]
pub(crate) struct AvWaits { magic: u32, pub(crate) waits: u32, pub(crate) longest: u32, pub(crate) longest_polls: u32, pub(crate) not_ready: [u32; 2] }
/// "CLK1".
const MAGIC: u32 = 0x314b_4c43;

#[repr(C)]
pub(crate) struct Clocks {
    pub(crate) av_waits: AvWaits,
    handles: [Handle; LINES.len()],
    requests: [[Level; Requester::COUNT]; Clock::COUNT],
    performance: [Level; PerformanceUser::COUNT],
    limits: [Level; Clock::COUNT],
    current: [Level; Clock::COUNT],
    av_users: [bool; 2],
}
impl Clocks {
    #[cfg(test)]
    pub(crate) fn started() -> Self {
        let mut clocks = Self {
            av_waits: AvWaits { magic: 0, waits: 0, longest: 0, longest_polls: 0, not_ready: [0; 2] },
            handles: [0; LINES.len()],
            requests: [[Level::NONE; Requester::COUNT]; Clock::COUNT],
            performance: [Level::NONE; PerformanceUser::COUNT],
            limits: [Level::NONE; Clock::COUNT],
            current: [Level::NONE; Clock::COUNT],
            av_users: [false; 2],
        };
        clocks.start();
        clocks
    }
    /// From cleared state. Clocks 0, 1 and 7 run at `Level::FULL` already.
    pub(crate) fn start(&mut self) {
        self.av_waits.magic = MAGIC;
        self.limits = [Level::FULL; Clock::COUNT];
        for (clock, level) in [(3, 9), (5, 10), (9, 11)] { self.limits[clock] = Level(level); }
        for clock in [0, 1, 7] { self.current[clock] = Level::FULL; }
    }

    pub(crate) fn request(&mut self, board: &mut impl Board, clock: Clock, requester: Requester, level: Level) -> Result<(), Error> {
        self.requests[clock.index()][requester.0 as usize] = level;
        self.apply(board, clock)
    }
    /// `level` is at most `Level::FULL`.
    pub(crate) fn request_performance(&mut self, board: &mut impl Board, user: PerformanceUser, level: Level) {
        self.performance[user.0 as usize] = level;
        let highest = self.performance.iter().copied().fold(Level::NONE, Level::max);
        // Stock drops these results too: a level these clocks do not have changes nothing.
        for clock in Clock::PERFORMANCE { let _ = self.request(board, clock, Requester::PERFORMANCE, highest); }
    }
    pub(crate) fn set_limit(&mut self, board: &mut impl Board, clock: Clock, level: Level) -> Result<(), Error> {
        self.limits[clock.index()] = level;
        self.apply(board, clock)
    }
    fn apply(&mut self, board: &mut impl Board, clock: Clock) -> Result<(), Error> {
        let level = self.requests[clock.index()].iter().copied().fold(Level::NONE, Level::max).min(self.limits[clock.index()]);
        let field = FIELDS[clock.index()][level.0 as usize].ok_or(Error::Argument)?;
        if self.current[clock.index()] == level { return Ok(()); }
        let register = Register::Level(clock);
        let others = board.read(register) & !(7 << clock.shift());
        board.write(register, others | u32::from(field) << clock.shift());
        self.current[clock.index()] = level;
        Ok(())
    }

    pub(crate) fn open(&mut self, board: &mut impl Board, gate: Gate) -> Result<Handle, Error> {
        if self.handles[gate.index()] != 0 { return Err(Error::Handle); }
        board.allocate(gate, &mut self.handles);
        let line = gate.line();
        let register = Register::Gates(line.bank);
        let open = board.read(register) | line.mask();
        board.write(register, open);
        Ok(self.handles[gate.index()])
    }
    pub(crate) fn close(&mut self, board: &mut impl Board, handle: Handle) -> Result<(), Error> {
        let index = if handle == 0 { None } else { self.handles.iter().position(|open| *open == handle) };
        let index = index.ok_or(Error::Handle)?;
        self.handles[index] = 0;
        if board.keeps_gates_open() { return Ok(()); }
        let line = LINES[index];
        let shared = self.handles.iter().zip(&LINES).any(|(open, other)| *open != 0 && *other == line);
        let register = Register::Gates(line.bank);
        let gates = board.read(register);
        board.write(register, if shared { gates } else { gates & !line.mask() });
        Ok(())
    }

    /// `NotReady` leaves the clock and `user` as before the call.
    pub(crate) fn set_av_clock(&mut self, board: &mut impl Board, user: AvUser, on: bool) -> Result<(), Error> {
        self.av_users[user as usize] = on;
        let wanted = self.av_users.contains(&true);
        if wanted == (board.read(Register::AvClock) & AV_REQUEST != 0) { return Ok(()); }
        let value = board.read(Register::AvClock);
        if !wanted {
            board.write(Register::AvClock, value & !AV_REQUEST);
            return Ok(());
        }
        board.write(Register::AvClock, value | AV_REQUEST);
        if self.await_av_clock(board) { return Ok(()); }
        self.av_waits.not_ready[user as usize] += 1;
        self.av_users[user as usize] = false;
        let value = board.read(Register::AvClock);
        board.write(Register::AvClock, value & !AV_REQUEST);
        Err(Error::NotReady)
    }
    /// The kernel's tick does not run here.
    #[inline(never)]
    fn await_av_clock(&mut self, board: &mut impl Board) -> bool {
        let (mut waited, mut polls, mut still, mut last) = (0, 0, 0, board.count());
        let ready = loop {
            polls += 1;
            if board.read(Register::AvClock) & AV_READY != 0 { break true; }
            if waited >= AV_WAIT || still >= STILL_POLLS { break false; }
            let (elapsed, now) = board.elapsed(last);
            waited += elapsed;
            still = if elapsed == 0 { still + 1 } else { 0 };
            last = now;
        };
        let waits = &mut self.av_waits;
        waits.waits += 1;
        waits.longest = waits.longest.max(waited);
        waits.longest_polls = waits.longest_polls.max(polls);
        ready
    }
}
