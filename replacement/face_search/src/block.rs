//! The block at `0xfff14000` that searches a picture for faces, and its four channels to memory.

use crate::aim::Orders;
use crate::hit::{Hit, Words};
use crate::settings::{pair, Classifiers, Item};
use crate::{Pair, GRID, HITS, SIZES};

/// An offset in the block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Register(pub u16);

const RESET: Register = Register(0x000);
const START: Register = Register(0x004);
const FORMAT: Register = Register(0x008);
const BURSTS: Register = Register(0x010);
const GAIN: Register = Register(0x014);
const CLASSIFIER_TABLES: Register = Register(0x020);
const PICTURE: Register = Register(0x040);
const LINES: Register = Register(0x048);
const WORK: Register = Register(0x04c);
const WORK_FORM: Register = Register(0x054);
const FILTERS: Register = Register(0x060);
const LEVELS: Register = Register(0x080);
const CLOSENESS: Register = Register(0x200);
const SIDES: Register = Register(0x204);
const ANGLES: [Register; 3] = [Register(0x210), Register(0x230), Register(0x250)];
const ORDER: Register = Register(0x274);
const WINDOWS: Register = Register(0x280);
const WINDOW_BYTES: u16 = 0x18;
const RESULTS: Register = Register(0x560);
const THRESHOLD: Register = Register(0x570);
const EFFORT: Register = Register(0x574);
const FLOOR: Register = Register(0x578);
const EXTRA: Register = Register(0x57c);
const COUNT: Register = Register(0x600);
const HIT_WORDS: Register = Register(0x610);
const INTERRUPT: Register = Register(0x8f4);
const INTERRUPT_ON: Register = Register(0x8f8);

impl Register {
    const fn plus(self, bytes: usize) -> Self {
        Self(self.0 + bytes as u16)
    }
}

pub trait Device {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    /// Waits until the bit is 0. False when it took too long.
    fn clear(&mut self, register: Register, bit: u32) -> bool;
    /// Everything written to memory so far is there for the block.
    fn settle_memory(&mut self);
}

/// A channel did not stop. Nothing may write the block again before the camera starts anew.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lost;

#[derive(Clone, Copy)]
struct Channel(u8);

impl Channel {
    /// In the order the channels are stopped and started.
    const ALL: [Self; 4] = [Self(1), Self(3), Self(0), Self(2)];
    const PICTURE: Self = Self(0);

    const RUN: u32 = 1;
    const INTERRUPT: u32 = 1 << 28;

    const fn register(self, offset: u16) -> Register {
        Register(0x800 + 0x80 * self.0 as u16 + offset)
    }

    const fn control(self) -> Register { self.register(0x04) }
    const fn acknowledge(self) -> Register { self.register(0x0c) }
    const fn busy(self) -> Register { self.register(0x10) }
    const fn form(self) -> Register { self.register(0x20) }

    fn change(self, device: &mut impl Device, register: Register, change: impl Fn(u32) -> u32) {
        let value = device.read(register);
        device.write(register, change(value));
    }

    fn halt(self, device: &mut impl Device) {
        self.change(device, self.control(), |control| control & !Self::RUN);
    }

    fn open(self, device: &mut impl Device, bursts: Bursts, last: u32) -> Result<(), Lost> {
        self.halt(device);
        if !(device.clear(self.busy(), 1) && device.clear(self.control(), Self::RUN)) {
            return Err(Lost);
        }
        device.write(self.register(0x00), 0);
        self.shape(device, bursts, last);
        Ok(())
    }

    /// `last` has no known meaning.
    fn shape(self, device: &mut impl Device, Bursts(bursts): Bursts, last: u32) {
        self.change(device, self.form(), |form| form & 0x8f8f_ffff | 0x3000 | u32::from(bursts[usize::from(self.0)]) << 20);
        device.write(self.control(), 0);
        device.write(self.register(0x28), 0x100);
        device.write(self.register(0x44), last);
    }

    fn start(self, device: &mut impl Device) {
        device.write(self.acknowledge(), 1);
        self.change(device, self.form(), |form| form & !Self::INTERRUPT);
        device.settle_memory();
        self.change(device, self.control(), |control| control | Self::RUN);
    }

    fn stop(self, device: &mut impl Device) -> Result<(), Lost> {
        device.write(self.acknowledge(), 1);
        self.halt(device);
        if !device.clear(self.busy(), 1) {
            return Err(Lost);
        }
        self.change(device, self.form(), |form| form & !Self::INTERRUPT);
        Ok(())
    }
}

/// Powers of two, by channel.
#[derive(Clone, Copy)]
struct Bursts([u8; 4]);

/// The pictures the block is set up for.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Format {
    #[default]
    Full,
    /// Every other line.
    Half,
    /// The picture as it is scaled for a wide screen.
    Wide,
}

impl Format {
    pub fn of(size: Pair) -> Option<Self> {
        match size.y {
            480 => Some(Self::Full),
            240 => Some(Self::Half),
            312 => Some(Self::Wide),
            _ => None,
        }
    }

    fn size(self) -> Pair {
        match self {
            Self::Full => Pair { x: 640, y: 480 },
            Self::Half => Pair { x: 640, y: 240 },
            Self::Wide => Pair { x: 416, y: 312 },
        }
    }

    fn bursts(self) -> Bursts {
        Bursts(match self {
            Self::Full | Self::Wide => [4; 4],
            Self::Half => [1; 4],
        })
    }

    /// `FILTERS` and on, across and down in turn.
    fn filters(self) -> [u32; 8] {
        match self {
            Self::Full => [0x38_00bc, 0x193_0191, 0x62_0004, 0x1fc_01fc, 0x1_0000, 0x282_027f, 0, 0],
            Self::Half => [0x28_00bc, 0xc9_0191, 0x69_0004, 0xfd_01fc, 0x20_0000, 0x140_027f, 0, 0],
            Self::Wide => [0x88_0006, 0x105_0105, 0x2b_0097, 0x14a_0149, 0x50_0000, 0x1a0_019f, 0, 0],
        }
    }

    fn work_form(self) -> u32 {
        match self {
            Self::Full | Self::Wide => 0x80_0100,
            Self::Half => 0x68_00d0,
        }
    }

    /// A level's row in the block's work memory: two pixels a byte, in whole bursts of the level's channel.
    pub const fn row(self, width: u16) -> u16 {
        let step = match self {
            Self::Full | Self::Wide => 128,
            Self::Half => 16,
        };
        (width + 1).next_multiple_of(step)
    }
}

/// The part of the grid of a size's own picture in which the block looks for it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Window {
    pub origin: Pair,
    pub extent: Pair,
}

const fn fixed(origin: Pair, extent: Pair) -> Window {
    Window { origin, extent }
}

impl Window {
    /// The whole picture, three by the configuration, and stock's own for a face that leans.
    pub const KINDS: usize = 5;

    /// The searched picture at the scale of each size.
    pub const SCALES: [Pair; SIZES] = {
        let mut scales = [GRID; SIZES];
        let mut size = 0;
        while size < SIZES {
            scales[size] = Level::ALL[size].size;
            size += 1;
        }
        scales
    };

    const STANDARD: [[Self; Self::KINDS]; SIZES] = [
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 408, y: 305 }), fixed(Pair { x: 60, y: 44 }, Pair { x: 288, y: 216 }), fixed(Pair { x: 32, y: 28 }, Pair { x: 340, y: 244 }), fixed(Pair { x: 60, y: 44 }, Pair { x: 288, y: 216 }), fixed(Pair { x: 60, y: 44 }, Pair { x: 288, y: 216 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 323, y: 242 }), fixed(Pair { x: 44, y: 32 }, Pair { x: 228, y: 172 }), fixed(Pair { x: 24, y: 24 }, Pair { x: 272, y: 192 }), fixed(Pair { x: 24, y: 24 }, Pair { x: 272, y: 192 }), fixed(Pair { x: 44, y: 32 }, Pair { x: 228, y: 172 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 257, y: 192 }), fixed(Pair { x: 36, y: 28 }, Pair { x: 184, y: 136 }), fixed(Pair { x: 20, y: 16 }, Pair { x: 216, y: 156 }), fixed(Pair { x: 20, y: 16 }, Pair { x: 216, y: 156 }), fixed(Pair { x: 20, y: 16 }, Pair { x: 216, y: 156 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 204, y: 152 }), fixed(Pair { x: 28, y: 20 }, Pair { x: 108, y: 144 }), fixed(Pair { x: 16, y: 12 }, Pair { x: 172, y: 124 }), fixed(Pair { x: 16, y: 12 }, Pair { x: 172, y: 124 }), fixed(Pair { x: 16, y: 12 }, Pair { x: 172, y: 124 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 161, y: 121 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 161, y: 121 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 161, y: 121 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 161, y: 121 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 161, y: 121 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 128, y: 96 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 128, y: 96 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 128, y: 96 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 128, y: 96 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 128, y: 96 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 102, y: 76 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 102, y: 76 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 102, y: 76 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 102, y: 76 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 102, y: 76 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 80, y: 60 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 80, y: 60 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 80, y: 60 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 80, y: 60 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 80, y: 60 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 64, y: 48 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 64, y: 48 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 64, y: 48 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 64, y: 48 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 64, y: 48 })],
        [fixed(Pair { x: 0, y: 0 }, Pair { x: 51, y: 38 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 51, y: 38 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 51, y: 38 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 51, y: 38 }), fixed(Pair { x: 0, y: 0 }, Pair { x: 51, y: 38 })],
    ];

    pub(crate) fn read(table: &mut [[Self; Self::KINDS]; SIZES], byte: &dyn Fn(Item) -> u8) {
        const CONFIGURED: u16 = 0xa0bb;
        table.copy_from_slice(&Self::STANDARD);
        let choice = [0xa093, 0xa094, 0xa095, 0xa096].map(|at| byte(Item(at)));
        for (size, windows) in table.iter_mut().enumerate().take(4) {
            for (window, choice) in windows[1..].iter_mut().zip(choice) {
                let given = |at: u16| Self { origin: pair(byte, at + 8 * size as u16), extent: pair(byte, at + 8 * size as u16 + 4) };
                *window = match choice >> (6 - 2 * size) & 3 {
                    1 => given(CONFIGURED),
                    2 => given(CONFIGURED + 0x20),
                    _ => fixed(Pair { x: 0, y: 0 }, GRID),
                };
            }
        }
    }

    /// In fours of pixels and with eight more, in bytes; without them above.
    fn line(self) -> u32 {
        let extent = i32::from(self.extent.x);
        let fours = ((extent - 36) / 4 + 1) as u32;
        let line = ((fours as u16 / 2) as u32 + (fours & 1) + 8) * 4;
        line | line.wrapping_sub(32) << 16
    }
}

/// The picture at one scale, in the block's work memory.
#[derive(Clone, Copy)]
struct Level {
    size: Pair,
    memory: u32,
    /// Not known. Stock's value.
    form: u16,
}

const fn level(x: u16, y: u16, memory: u32, form: u16) -> Level {
    Level { size: Pair { x, y }, memory, form }
}

/// The block writes here and nowhere else.
pub const WORK_MEMORY: core::ops::Range<u32> = 0x421a_1800..0x421f_0000;

impl Level {
    const ALL: [Self; 16] = [
        level(408, 305, 0x421b7c00, 0x3),
        level(323, 242, 0x421cad00, 0x4),
        level(257, 192, 0x421d6280, 0x5),
        level(204, 152, 0x421df280, 0x6),
        level(161, 121, 0x421e3e80, 0x7),
        level(128, 96, 0x421e7b00, 0x8),
        level(102, 76, 0x421eab00, 0x9),
        level(80, 60, 0x421ebe00, 0xa),
        level(64, 48, 0x421ecd00, 0xb),
        level(51, 38, 0x421ed900, 0xc),
        level(40, 30, 0x421ee280, 0xd),
        level(32, 24, 0x421eea00, 0xe),
        level(25, 19, 0x421ef000, 0xf),
        level(20, 15, 0x421ef4c0, 0x1f),
        level(16, 12, 0x421ef880, 0x1f),
        level(12, 9, 0x421efb80, 0x1f),
    ];

    const FIT: () = {
        let formats = [Format::Full, Format::Half, Format::Wide];
        let mut index = 0;
        while index < 16 * 3 {
            let level = Self::ALL[index % 16];
            let end = if index % 16 == 15 { WORK_MEMORY.end } else { Self::ALL[index % 16 + 1].memory };
            assert!(level.memory + formats[index / 16].row(level.size.x) as u32 / 2 * level.size.y as u32 <= end);
            index += 1;
        }
    };
}

/// What the block needs of each size's picture: how far a step there is in the largest one, and where it begins.
#[derive(Clone, Copy, Debug, Default)]
struct Step {
    step: u32,
    first: [u32; 2],
}

impl Step {
    const OCTAVE: [u32; 4] = [0, 5, 15, 35];

    fn of(size: usize) -> Self {
        let last = |pair: Pair| [u32::from(pair.x) - 1, u32::from(pair.y) - 1];
        let whole = last(GRID);
        let ratio = |level: usize| {
            let [x, y] = last(Level::ALL[level].size);
            ((whole[0] << 16) / (x << 8)).min((whole[1] << 16) / (y << 8))
        };
        let step = ratio(size);
        let border = ratio(size % 3) * Self::OCTAVE[size / 3] / 10;
        let level = last(Level::ALL[size].size);
        Self { step, first: [0, 1].map(|axis| border + ((whole[axis] << 8).wrapping_sub(level[axis] * step) >> 1)) }
    }
}

/// The offsets of a size's window registers.
struct WindowRegisters;

impl WindowRegisters {
    const ORIGIN: usize = 0x00;
    const EXTENT: usize = 0x04;
    const LINE: usize = 0x08;
    const STEP: usize = 0x0c;
    const FIRST: usize = 0x10;

    /// Before the first picture.
    const LINES: [u32; SIZES] = [0xbc00dc, 0x9000b0, 0x700090, 0x580078, 0x400060, 0x300050, 0x240044, 0x180038, 0x100030, 0x80028];
    const STEPS: [u32; SIZES] = [0x100, 0x142, 0x197, 0x201, 0x288, 0x333, 0x407, 0x526, 0x675, 0x823];
    const FIRSTS: [[u32; 2]; SIZES] = [[0x0, 0x0], [0xfe, 0x6f], [0x0, 0x2b], [0x9a, 0x134], [0x1a1, 0xc1], [0x124, 0xd4], [0x19e, 0x279], [0x207, 0x203], [0x27c, 0x2a4], [0x395, 0x4f8]];

    fn at(size: usize) -> Register {
        WINDOWS.plus(usize::from(WINDOW_BYTES) * size)
    }
}

#[derive(Debug)]
pub struct Block {
    format: Format,
    size: Pair,
    steps: [Step; SIZES],
    threshold: u8,
    /// The threshold of the last search before the start.
    floor: u8,
    /// The last word of an opened channel: 0 in stock before the first search, `SEARCHED` after it.
    channel_word: u32,
}

/// A picture to search.
#[derive(Clone, Copy, Debug)]
pub struct Search {
    pub picture: u32,
    pub origin: Pair,
    pub size: Pair,
    pub gain: u16,
    pub threshold: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    Format,
    Setting,
    Lost,
}

impl From<Lost> for Refused {
    fn from(Lost: Lost) -> Self {
        Self::Lost
    }
}

impl Block {
    const MOST_GAIN: u16 = 0x1000;
    const MOST_THRESHOLD: u8 = 0x20;
    const SEARCHED: u32 = 2;

    pub fn new() -> Self {
        const { Level::FIT };
        Self { format: Format::Full, size: Format::Full.size(), steps: core::array::from_fn(Step::of), threshold: 11, floor: 11, channel_word: 0 }
    }

    /// Sets the block up. Its clock runs and `classifiers` are in memory.
    pub fn start(&mut self, device: &mut impl Device, classifiers: Classifiers, threshold: u8) -> Result<(), Lost> {
        self.floor = self.threshold;
        self.set_bursts(device);
        device.write(FORMAT, 0x0100_0000);
        device.write(THRESHOLD, threshold.into());
        device.write(EXTRA, 0);
        self.set_picture(device);
        for (index, table) in CLASSIFIER_TABLE_ADDRESSES.into_iter().enumerate() {
            device.write(CLASSIFIER_TABLES.plus(4 * index), table);
        }
        load(device, classifiers);
        self.set_filters(device);
        self.set_work(device);
        device.write(RESULTS, 0x421a_fc00);
        device.write(RESULTS.plus(4), 0xffff);
        self.set_levels(device);
        for size in 0..15 {
            let window = Window::STANDARD.get(size).map_or(Window::default(), |window| window[0]);
            let given = |table: &[u32; SIZES]| table.get(size).copied().unwrap_or(0);
            let at = WindowRegisters::at(size);
            device.write(at.plus(WindowRegisters::ORIGIN), window.origin.word());
            device.write(at.plus(WindowRegisters::EXTENT), window.extent.word());
            device.write(at.plus(WindowRegisters::LINE), given(&WindowRegisters::LINES));
            device.write(at.plus(WindowRegisters::STEP), given(&WindowRegisters::STEPS));
            for axis in 0..2 {
                device.write(at.plus(WindowRegisters::FIRST + 4 * axis), WindowRegisters::FIRSTS.get(size).map_or(0, |first| first[axis]));
            }
        }
        self.open_channels(device)
    }

    fn set_bursts(&self, device: &mut impl Device) {
        let Bursts([picture, one, two, three]) = self.format.bursts();
        device.write(BURSTS, u32::from(picture) | u32::from(one) << 4 | u32::from(three) << 8 | u32::from(two) << 24);
    }

    fn set_picture(&self, device: &mut impl Device) {
        let size = self.format.size();
        device.write(PICTURE, size.word());
        device.write(PICTURE.plus(4), size.x.into());
    }

    fn set_filters(&self, device: &mut impl Device) {
        for (index, filter) in self.format.filters().into_iter().enumerate() {
            device.write(FILTERS.plus(4 * index), filter);
        }
    }

    fn set_work(&self, device: &mut impl Device) {
        device.write(WORK, WORK_MEMORY.start);
        device.write(WORK.plus(4), 0x421a_b000);
        device.write(WORK_FORM, self.format.work_form());
    }

    fn set_levels(&self, device: &mut impl Device) {
        for (index, level) in Level::ALL.iter().enumerate() {
            let at = LEVELS.plus(12 * index);
            device.write(at, level.size.word());
            device.write(at.plus(4), u32::from(self.format.row(level.size.x)) << 16 | u32::from(level.form));
            device.write(at.plus(8), level.memory);
        }
    }

    fn open_channels(&self, device: &mut impl Device) -> Result<(), Lost> {
        Channel::ALL.into_iter().try_for_each(|channel| channel.open(device, self.format.bursts(), self.channel_word))
    }

    fn release(device: &mut impl Device) {
        for channel in Channel::ALL {
            channel.halt(device);
        }
    }

    fn set_size(&mut self, device: &mut impl Device, size: Pair) -> Result<(), Refused> {
        if self.size == size {
            return Ok(());
        }
        self.format = Format::of(size).ok_or(Refused::Format)?;
        self.size = size;
        self.set_bursts(device);
        self.set_picture(device);
        self.set_work(device);
        self.set_filters(device);
        self.set_levels(device);
        Self::release(device);
        Ok(self.open_channels(device)?)
    }

    /// Starts a search. The block raises its interrupt when it is done.
    pub fn search(&mut self, device: &mut impl Device, search: &Search, orders: &Orders) -> Result<(), Refused> {
        const FARTHEST: u16 = 0x2000;
        let axes = [search.origin.x, search.origin.y, search.size.x.wrapping_sub(1), search.size.y.wrapping_sub(1)];
        if search.gain >= Self::MOST_GAIN || search.threshold >= Self::MOST_THRESHOLD || axes.into_iter().any(|axis| axis >= FARTHEST) {
            return Err(Refused::Setting);
        }
        self.set_size(device, search.size)?;
        self.threshold = search.threshold;
        device.write(GAIN, search.gain.into());
        device.write(THRESHOLD, search.threshold.into());
        self.order(device, orders);
        device.write(FLOOR, u32::from(self.floor) * 0x1_0001);
        device.write(LINES, search.picture);
        self.channel_word = Self::SEARCHED;
        Channel::PICTURE.shape(device, self.format.bursts(), self.channel_word);
        for channel in Channel::ALL {
            channel.start(device);
        }
        device.write(INTERRUPT_ON, 1 << 28);
        device.write(START, 1);
        Ok(())
    }

    fn order(&self, device: &mut impl Device, orders: &Orders) {
        for (index, order) in orders.order.0.into_iter().enumerate() {
            device.write(ORDER.plus(4 * index), order);
        }
        let mut sides = [0; 2];
        for size in 0..15 {
            let wanted = if size < usize::from(orders.front_only) { 1 } else { orders.sides };
            sides[size / 8] |= u32::from(wanted) << (4 * (size % 8));
        }
        for (index, sides) in sides.into_iter().enumerate() {
            device.write(SIDES.plus(4 * index), sides);
        }
        for register in ANGLES {
            device.write(register, orders.angles);
        }
        for (size, (window, step)) in orders.windows.iter().zip(&self.steps).enumerate() {
            let at = WindowRegisters::at(size);
            device.write(at.plus(WindowRegisters::ORIGIN), window.origin.word());
            device.write(at.plus(WindowRegisters::EXTENT), window.extent.word());
            device.write(at.plus(WindowRegisters::LINE), window.line());
            for (axis, origin) in [window.origin.x, window.origin.y].into_iter().enumerate() {
                device.write(at.plus(WindowRegisters::FIRST + 4 * axis), step.step.wrapping_mul(origin.into()).wrapping_add(step.first[axis]));
            }
        }
        device.write(EFFORT, orders.effort);
        device.write(CLOSENESS, if orders.coarse { 0x1101 } else { 0x101 });
    }

    /// From the interrupt.
    pub fn acknowledge(device: &mut impl Device) {
        device.write(INTERRUPT, 1);
    }

    /// The hits of the search that is done. The block may count more than it is asked for.
    pub fn collect(&self, device: &mut impl Device) -> Result<([Words; HITS], usize), Lost> {
        self.stop_channels(device)?;
        let count = (device.read(COUNT) as usize & 0x1f).min(HITS);
        let mut words = [Words::default(); HITS];
        for (index, Words(words)) in words.iter_mut().enumerate().take(count) {
            for (word, slot) in words.iter_mut().enumerate() {
                *slot = device.read(HIT_WORDS.plus(12 * index + 4 * word));
            }
        }
        Ok((words, count))
    }

    fn stop_channels(&self, device: &mut impl Device) -> Result<(), Lost> {
        Channel::ALL.into_iter().try_for_each(|channel| channel.stop(device))
    }

    /// Gives up the search that runs.
    pub fn cancel(&self, device: &mut impl Device) -> Result<(), Lost> {
        device.write(RESET, 1);
        self.stop_channels(device)
    }

    /// Before the block's clock stops.
    pub fn close(&mut self, device: &mut impl Device) {
        device.write(RESET, 1);
        Self::release(device);
        (self.format, self.size) = (Format::Full, Format::Full.size());
    }
}

impl Default for Block {
    fn default() -> Self {
        Self::new()
    }
}

pub fn hits(words: &[Words]) -> impl Iterator<Item = Hit> + '_ {
    words.iter().filter_map(|&words| Hit::read(words))
}

/// The maker's tables in the camera's image: two for all classifiers, and what each of the three has in the asset memory.
const CLASSIFIER_TABLE_ADDRESSES: [u32; 2] = [0x0106_f3e8, 0x0107_0408];

fn load(device: &mut impl Device, classifiers: Classifiers) {
    const LIMITS: [u16; 11] = [0x470, 0x480, 0x484, 0x4c0, 0x4c4, 0x4c8, 0x488, 0x4cc, 0x48c, 0x4d0, 0x4d4];
    const FEATURES: [u16; 15] = [0x474, 0x478, 0x47c, 0x490, 0x4a0, 0x4b0, 0x494, 0x4a4, 0x4b4, 0x498, 0x4a8, 0x4b8, 0x49c, 0x4ac, 0x4bc];
    const FEATURES_OF_SIDES: [u16; 18] = [
        0x4e0, 0x500, 0x520, 0x4e4, 0x504, 0x524, 0x4e8, 0x508, 0x528, 0x4ec, 0x50c, 0x52c, 0x4f0, 0x510, 0x530, 0x4f4, 0x514, 0x534,
    ];
    let (limits, features) = match classifiers {
        Classifiers::First => (
            [0x1e, 0x32_0258, 0x32_0258, 0x64_02ee, 0x64_02ee, 0x64_02ee, 0x3232, 0x32_3232, 0xc8_00c8, 0xc8_00c8, 0xc8],
            [0x5e6644, 0x5fe988, 0x5bc258, 0x5beb18, 0x5cdb24, 0x5bc000, 0x6010b0, 0x5d9e44, 0x601240, 0x5d8b84, 0x5e6798, 0x5cd548, 0x5c00c8, 0x5bc598, 0x5ff108],
        ),
        Classifiers::Second => (WITHOUT_SIDES, [0x5d2138, 0x5d0310, 0x5d2ea8, 0x5d0ce8, 0x5bc034, 0x5d0a90, 0x5d1fa8, 0x5d2228, 0x5bc000, 0x5c57f8, 0x5c6ab8, 0x5d00b8, 0x5c5634, 0x5d2ec8, 0x5c57c4]),
        Classifiers::Third => (WITHOUT_SIDES, [0x5bc000, 0x5d1de8, 0x5bcfc8, 0x5bdc68, 0x5bef5c, 0x5bcd70, 0x5d39b8, 0x5bc0f0, 0x5bef28, 0x5d26f8, 0x5c8590, 0x5d1b90, 0x5d2568, 0x5bcfe8, 0x5c855c]),
    };
    let mut write = |registers: &[u16], values: &[u32]| {
        for (&register, &value) in registers.iter().zip(values) {
            device.write(Register(register), value);
        }
    };
    write(&LIMITS, &limits);
    write(&FEATURES, &features);
    if classifiers == Classifiers::First {
        write(&FEATURES_OF_SIDES, &[0x5efd98, 0x5c19c8, 0x600dc0, 0x5ff13c, 0x5f1508, 0x5ff45c, 0x5c0258, 0x5daac4, 0x5bfdd8, 0x5bc278, 0x5ff4c0, 0x5e6734, 0x5d7414, 0x5f2e08, 0x5d7124, 0x5cd7a0, 0x5bd218, 0x5cdac0]);
    }
}

const WITHOUT_SIDES: [u32; 11] = [0x1e, 0x258, 0x258, 0, 0, 0, 0x3232, 0x32_3232, 0xc8_00c8, 0xc8_00c8, 0xc8];
