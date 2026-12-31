//! Message `0x3c0c`: finds mains flicker from the brightness of 16 rows of one frame after the other. For each mains
//! frequency it records which rows grew brighter, and looks for a pattern that repeats with the frequency's period.

/// The mains frequencies, as indices of the state's pairs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mains { Hz50, Hz60 }

impl Mains {
    const fn other(self) -> Self { match self { Self::Hz50 => Self::Hz60, Self::Hz60 => Self::Hz50 } }
}

/// The answer's first word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct Status(pub u32);

impl Status {
    pub const OUT_OF_RANGE: Self = Self(0);
    pub const TESTING_50: Self = Self(1);
    pub const TESTING_60: Self = Self(2);
    pub const FOUND_50: Self = Self(3);
    pub const FOUND_60: Self = Self(4);
    pub const NEITHER: Self = Self(5);

    const fn testing(mains: Mains) -> Self { match mains { Mains::Hz50 => Self::TESTING_50, Mains::Hz60 => Self::TESTING_60 } }
    const fn found(mains: Mains) -> Self { match mains { Mains::Hz50 => Self::FOUND_50, Mains::Hz60 => Self::FOUND_60 } }
    fn tested(self) -> Option<Mains> {
        match self { Self::TESTING_50 => Some(Mains::Hz50), Self::TESTING_60 => Some(Mains::Hz60), _ => None }
    }
}

/// Configuration bytes.
pub mod key {
    /// Bit 0 turns the detector on.
    pub const SWITCHES: u32 = 0x11400;
    /// 1 starts every search at 50 Hz, 2 at 60 Hz.
    pub const FIRST: u32 = 0x11401;
    /// 1 to 5 is the answer itself.
    pub const FORCED: u32 = 0x11402;
    pub const PATIENCE: u32 = 0x11403;
    pub const LEVEL_ABOVE: u32 = 0x11404;
    pub const LEVEL_BELOW: u32 = 0x11405;
    pub const MARGIN_NEITHER: u32 = 0x11406;
    pub const MARGIN_FOUND: u32 = 0x11407;
    pub const MARGIN_OUT_OF_RANGE: u32 = 0x11408;
    pub const FIRST_COLUMN: u32 = 0x11409;
    pub const LAST_COLUMN: u32 = 0x1140a;
    pub const FIRST_ROW: u32 = 0x1140b;
    pub const LAST_ROW: u32 = 0x1140c;
    pub const COLOUR: u32 = 0x1140d;
    pub const LEAST_ROWS: u32 = 0x1140e;
}

/// The two tables of configuration bytes chosen by frame mode, rate and frequency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing { Period, Repeats }

pub trait Stock {
    fn key(&self, key: u32) -> u8;
    fn timing(&self, table: Timing, mode: u32, rate: u8, mains: Mains) -> u8;
    /// One of the four colour sums of a cell.
    fn sum(&self, colour: usize, cell: usize) -> u32;
    /// A red or blue sum scaled to the share green has in a cell (`0xef5690`).
    fn scaled(&self, sum: u32) -> u32;
}

/// The request without its callback.
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Request {
    pub selection: u32,
    pub mode: u32,
    pub level: u16,
    pub _10: u16,
    pub sample_mode: u32,
    pub rate: u8,
    pub _17: [u8; 3],
    pub exposure: u32,
    pub sample_level: u16,
    pub sample_reference: u16,
    pub _28: u32,
    pub reference: u16,
    pub _34: u16,
    pub statistics: u32,
    pub statistics_bytes: u32,
    pub adjustment: u32,
    pub status: Status,
    /// 3 or 4: the status the search is expected to end with.
    pub expected: Status,
    pub controllers: u32,
    pub search: u32,
    pub refresh: u32,
    pub profile_mode: u32,
    pub hold: u32,
}

const RECORDED: usize = 100;
const ROWS: usize = 16;
const COLUMNS: usize = 16;

/// Stock's state at `0x16d5554`, with the pairs in the order of `Mains`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct State {
    /// One word a frame, the newest first; bit n is set when row n grew brighter.
    history: [[u16; RECORDED]; 2],
    repeating: [u16; 2],
    /// The newest frame's distance from the oldest, -1 before the first.
    recorded: [i16; 2],
    decided: [u32; 2],
    patience: u16,
    misses: [u16; 2],
    _1a6: u16,
    seen: [u32; 2],
    repeats: [u8; 2],
    period: [u8; 2],
    length: [u8; 2],
    _1b6: [u16; 35],
    rows_before: [u32; ROWS],
    rows: [u32; ROWS],
    level_above: i16,
    level_below: i16,
    margin: i16,
    columns: [u8; 2],
    lines: [u8; 2],
    _286: u16,
    status: Status,
    level_before: i16,
    level: i16,
    least_rows: u8,
    _291: [u8; 3],
    settled: u32,
    restart: u32,
    rate: u8,
    _29d: [u8; 3],
    held: u32,
}

const _: () = {
    assert!(size_of::<State>() == 0x2a4 && size_of::<Request>() == 76);
    assert!(core::mem::offset_of!(State, rows_before) == 0x1fc && core::mem::offset_of!(State, status) == 0x288);
};

/// The answer: the status and, for each frequency, the newest history word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer { pub status: Status, pub newest: Option<[u16; 2]> }

pub type Plane = [u32; ROWS * COLUMNS];

impl State {
    pub const EMPTY: Self = Self {
        history: [[0; RECORDED]; 2], repeating: [0; 2], recorded: [0; 2], decided: [0; 2], patience: 0, misses: [0; 2], _1a6: 0,
        seen: [0; 2], repeats: [0; 2], period: [0; 2], length: [0; 2], _1b6: [0; 35], rows_before: [0; ROWS], rows: [0; ROWS],
        level_above: 0, level_below: 0, margin: 0, columns: [0; 2], lines: [0; 2], _286: 0, status: Status::OUT_OF_RANGE,
        level_before: 0, level: 0, least_rows: 0, _291: [0; 3], settled: 0, restart: 0, rate: 0, _29d: [0; 3], held: 0,
    };

    /// The state before the first frame. Everything else in it must be zero.
    pub fn start(&mut self, request: &Request, stock: &impl Stock) {
        let tens = |key| i16::from(stock.key(key)) * 10;
        let span = |first, last| {
            let last = stock.key(last).min(15);
            [stock.key(first).min(last), last]
        };
        (self.level_above, self.level_below) = (tens(key::LEVEL_ABOVE), tens(key::LEVEL_BELOW));
        self.least_rows = stock.key(key::LEAST_ROWS);
        self.columns = span(key::FIRST_COLUMN, key::LAST_COLUMN);
        self.lines = span(key::FIRST_ROW, key::LAST_ROW);
        self.forget(request, stock);
        self.status = Status::TESTING_50;
    }

    /// `plane` keeps its content when the frame is not measured.
    pub fn frame(&mut self, request: &Request, plane: &mut Plane, stock: &impl Stock) -> Answer {
        self.time(request, stock);
        if request.hold == 1 {
            if self.status.tested().is_none() { return Answer { status: request.status, newest: None }; }
            self.held = 1;
            return Answer { status: request.expected, newest: None };
        }
        if self.held == 1 {
            self.status = if request.expected == Status::FOUND_60 { Status::TESTING_60 } else { Status::TESTING_50 };
            self.held = 0;
        }
        if stock.key(key::SWITCHES) & 1 == 0 { return Answer { status: Status::OUT_OF_RANGE, newest: None }; }
        self.level = request.level.wrapping_sub(request.reference) as i16;
        let forced = stock.key(key::FORCED);
        if matches!(request.mode, 7..=9 | 28..=30) {
            self.restart = 1;
            self.status = Status::NEITHER;
        } else if forced != 0 {
            if forced <= 5 { self.status = Status(u32::from(forced)); }
        } else if self.level_below < self.level && self.level < self.level_above {
            brightness(plane, stock);
            self.measure(request, plane, stock);
        } else {
            self.level_before = self.level;
            self.status = Status::OUT_OF_RANGE;
        }
        Answer { status: self.status, newest: Some([self.history[0][0], self.history[1][0]]) }
    }

    fn measure(&mut self, request: &Request, plane: &Plane, stock: &impl Stock) {
        if self.status.tested().is_none() {
            let margin = match self.status {
                Status::OUT_OF_RANGE => key::MARGIN_OUT_OF_RANGE,
                Status::NEITHER => key::MARGIN_NEITHER,
                _ => key::MARGIN_FOUND,
            };
            self.margin = i16::from(stock.key(margin)) * 10;
            let change = (i32::from(self.level_before) - i32::from(self.level)).unsigned_abs() as i16;
            if change < self.margin && self.restart != 1 { return; }
            self.forget(request, stock);
            (self.settled, self.restart) = (0, 0);
        }
        let expected = match (stock.key(key::FIRST), request.expected) {
            (1, _) => Some(Mains::Hz50),
            (2, _) => Some(Mains::Hz60),
            (_, Status::FOUND_50) => Some(Mains::Hz50),
            (_, Status::FOUND_60) => Some(Mains::Hz60),
            _ => None,
        };
        if let (0, Some(mains)) = (self.settled, expected) { self.status = Status::testing(mains); }
        if self.rate != request.rate || self.level_before != self.level {
            self.forget(request, stock);
            // Only the expected frequency is searched for.
            if let Some(mains) = expected.filter(|mains| self.status == Status::testing(mains.other())) { self.decided[mains as usize] = 1; }
        } else {
            self.sum_rows(plane);
        }
        self.record();
        self.decide(Mains::Hz50);
        self.decide(Mains::Hz60);
    }

    fn time(&mut self, request: &Request, stock: &impl Stock) {
        for mains in [Mains::Hz50, Mains::Hz60] {
            let index = mains as usize;
            self.period[index] = stock.timing(Timing::Period, request.mode, self.rate, mains);
            self.repeats[index] = stock.timing(Timing::Repeats, request.mode, self.rate, mains).clamp(1, 10);
            self.length[index] = self.repeats[index].wrapping_mul(self.period[index]);
        }
        self.patience = u16::from(self.period[0].max(self.period[1])) * u16::from(stock.key(key::PATIENCE));
    }

    fn forget(&mut self, request: &Request, stock: &impl Stock) {
        self.history = [[0; RECORDED]; 2];
        (self.decided, self.recorded, self.misses) = ([0; 2], [-1; 2], [0; 2]);
        self.rate = request.rate;
        self.time(request, stock);
    }

    fn sum_rows(&mut self, plane: &Plane) {
        let [first, last] = self.columns.map(usize::from);
        let columns = last.wrapping_sub(first).wrapping_add(1);
        for (row, cells) in self.rows.iter_mut().zip(plane.chunks_exact(COLUMNS)) {
            let sum: u64 = cells.iter().skip(first).take(columns).map(|cell| u64::from(*cell)).sum();
            *row = sum.checked_div(columns as u64).unwrap_or(0) as u32;
        }
    }

    /// Adds the rows that grew brighter to the tested frequency's history.
    fn record(&mut self) {
        let brighter = self.rows.iter().zip(&self.rows_before).enumerate()
            .fold(0u16, |bits, (row, (now, before))| bits | u16::from(now > before) << row);
        if let Some(mains) = self.status.tested() {
            let index = mains as usize;
            if self.decided[index] != 1 {
                let newest = self.recorded[index];
                let mut word = brighter;
                for entry in self.history[index].iter_mut().take((i32::from(newest) + 1) as usize) { core::mem::swap(entry, &mut word); }
                if i32::from(newest) < i32::from(self.length[index]) - 1 && newest <= 98 { self.recorded[index] = newest + 1; }
            }
            self.recorded[mains.other() as usize] = -1;
        }
        self.level_before = self.level;
        self.rows_before = self.rows;
    }

    /// Ends the test for a frequency once its history is full.
    fn decide(&mut self, mains: Mains) {
        let (index, other) = (mains as usize, mains.other() as usize);
        let newest = i32::from(self.recorded[index]);
        if newest == -1 || newest < i32::from(self.length[index]) - 1 { return; }
        self.evaluate(mains);
        if self.seen[index] == 1 {
            self.status = Status::found(mains);
            (self.decided[index], self.settled) = (1, 1);
        } else if self.misses[index] >= self.patience {
            self.decided[index] = 1;
            if self.decided[other] == 1 && self.seen[other] != 1 {
                self.status = Status::NEITHER;
            } else {
                self.status = Status::testing(mains.other());
                self.settled = 1;
            }
        }
    }

    /// Counts the rows whose brightness repeats with the frequency's period and changes within it.
    fn evaluate(&mut self, mains: Mains) {
        let index = mains as usize;
        let period = usize::from(self.period[index]);
        let frames = &self.history[index][..period.saturating_mul(usize::from(self.repeats[index])).min(RECORDED)];
        let (mut repeating, mut rows) = (0u16, 0u8);
        for row in self.lines[0]..=self.lines[1] {
            let bit = |word: &u16| word >> row & 1;
            let repeats = frames.iter().zip(frames.iter().skip(period)).all(|(now, later)| bit(now) == bit(later));
            let changes = frames.iter().take(period).any(|word| bit(word) != bit(&self.history[index][0]));
            if repeats && changes { (repeating, rows) = (repeating | 1 << row, rows + 1); }
        }
        self.repeating[index] = repeating;
        let seen = rows >= self.least_rows;
        self.seen[index] = u32::from(seen);
        self.misses[index] = if seen { 0 } else { self.misses[index].wrapping_add(1) };
    }
}

fn brightness(plane: &mut Plane, stock: &impl Stock) {
    let colour = stock.key(key::COLOUR);
    for (cell, value) in plane.iter_mut().enumerate() {
        let sum = |index| stock.sum(index, cell);
        *value = match colour {
            1 => sum(1),
            2 => stock.scaled(sum(2)),
            3 => sum(3),
            4 => sum(3).wrapping_add(sum(1)),
            5 => {
                let green = sum(3).wrapping_add(sum(1));
                stock.scaled(sum(2)).wrapping_add(green << 1).wrapping_add(stock.scaled(sum(0)).wrapping_mul(3))
            }
            _ => stock.scaled(sum(0)),
        };
    }
}
