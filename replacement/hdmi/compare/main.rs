//! `hdmi-compare MEMORY SEED [CHECK=COUNT ...]`: stock's HDMI driver and the owned one, on the same television and registers.

mod shared;

use std::process::ExitCode;
use std::time::Duration;

use calibration_liveview::{CalibrationByte, CalibrationOffset};
use display_scanout::bootstrap::{bootstrap, ClockHardware, ClockRegister, ClockState, ClockWord};
use display_scanout::timing::{CalibrationRead, TimingMode};
use stock_compare::{Check, DeviceWrite, Random, Requests, Stock};
use xm1_hdmi::capabilities::{further_blocks, Capabilities};
use xm1_hdmi::transmitter::{show_picture, start, stop, Port, Register, StageOption};
use xm1_hdmi::{Format, Link, Signal};

use shared::{first_block, further_block, without_sound, STAGE, TRANSMITTER};

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 5] = [
    ("format", format_check, 4000),
    ("start", start_check, 600),
    ("show", show_check, 300),
    ("stop", stop_check, 300),
    ("clock", clock_check, 1000),
];

const CLOCK: u32 = 0xfff6_8000;
/// No device of the camera; the waits are stored here.
const WAITS: u32 = 0xfff7_0000;
const HOLD_MICROSECONDS: u32 = WAITS;
const SLEEP_MILLISECONDS: u32 = WAITS + 4;
const SLEEP_TICKS: u32 = WAITS + 8;

const CONFIGURATION: u32 = 0x41ac_d800;
const CONFIGURATION_BYTES: usize = 0x2000;

const DRIVER: u32 = 0x0093_a760;
const LINK_STATE: u32 = DRIVER + 0x14;
const SOURCE: u32 = DRIVER + 0x18;
const STEREO: u32 = DRIVER + 0x28;
const CODE: u32 = DRIVER + 0x30;
const MULTIPLIER: u32 = DRIVER + 0x34;
const HDMI_MARK: u32 = DRIVER + 0x4c;
const RUNNING: u32 = 7;

const BLOCK_WINDOW: u32 = STAGE + 0x200;

fn prepare(stock: &mut Stock) {
    for page in [TRANSMITTER, STAGE, CLOCK, WAITS] {
        stock.add_devices(page);
    }
    stock.write(CONFIGURATION, &stock.bytes(CONFIGURATION & 0x3ff_ffff, CONFIGURATION_BYTES));
    stock.log_calls(0x0072_3ffc, HOLD_MICROSECONDS);
    stock.log_calls(0x0069_b9c4, SLEEP_MILLISECONDS);
    stock.log_calls(0x0072_3ce8, SLEEP_TICKS);
    // Messages, interrupt and timer of the hot-plug detection, the interface's notice, the error report.
    for call in [0x006d_5b30, 0x006d_5a80, 0x006d_5dc0, 0x006d_5ab4, 0x0072_b680, 0x006d_4a3c] {
        stock.answer(call, 0);
    }
}

fn configuration_byte(stock: &Stock, offset: u32) -> u8 {
    stock.bytes(CONFIGURATION + offset, 1)[0]
}

fn source(format: Format) -> u32 {
    match format {
        Format::Interlaced1080At60 => 5,
        Format::Interlaced1080At50 => 6,
        Format::Progressive480 => 0,
    }
}

/// The multiplier of `0x6d540c`.
fn multiplier(format: Format) -> u32 {
    match format {
        Format::Interlaced1080At60 | Format::Interlaced1080At50 => 4,
        Format::Progressive480 => 1,
    }
}

fn format_check(random: &mut Random, stock: &Stock) -> Case {
    let count = random.below(4) as u8;
    let first = first_block(count, random);
    let further: Vec<_> = (0..count).map(|index| further_block(index == 0, random)).collect();
    let owned = || {
        assert_eq!(further_blocks(&first)?, count);
        let signal = further.iter().try_fold(Capabilities::default(), |found, block| found.add(block))?.signal();
        let link = u32::from(signal.link == Link::Hdmi);
        Ok(vec![vec![signal.format.code().into(), link, source(signal.format), multiplier(signal.format)]])
    };
    let run = || {
        stock.write(DRIVER, &[0; 0xac]);
        stock.write_words(STEREO, &[0]);
        for block in std::iter::once(&first).chain(&further) {
            for (index, &byte) in block.iter().enumerate() {
                stock.set_register(BLOCK_WINDOW + 4 * index as u32, byte.into());
            }
            stock.call(0x006d_658c, &[])?;
        }
        assert_eq!(stock.words(LINK_STATE, 1), [6], "stock wants another block");
        let word = |address| stock.words(address, 1)[0];
        Ok(vec![vec![word(CODE), word(HDMI_MARK), word(SOURCE), word(MULTIPLIER)]])
    };
    let owned: Result<_, xm1_hdmi::capabilities::BlockFault> = owned();
    Case { input: format!("{further:02x?}"), owned: owned.map_err(|fault| format!("{fault:?}")), stock: run() }
}

/// The owned side: registers that keep what is written, as on stock's.
struct Registers<'a> {
    stock: &'a Stock,
    writes: Vec<DeviceWrite>,
}

impl Registers<'_> {
    fn log(&mut self, address: u32, value: u32) {
        self.writes.push(DeviceWrite { address, value });
    }

    fn requests(self) -> Requests {
        requests(self.writes)
    }
}

impl Port for Registers<'_> {
    fn read(&mut self, register: Register) -> u32 {
        self.writes.iter().rev().find(|write| write.address == register.0).map_or_else(|| self.stock.register(register.0), |write| write.value)
    }

    fn write(&mut self, register: Register, value: u32) {
        self.log(register.0, value);
    }

    fn hold(&mut self, time: Duration) {
        self.log(HOLD_MICROSECONDS, time.as_micros() as u32);
    }

    fn sleep(&mut self, time: Duration) {
        self.log(SLEEP_MILLISECONDS, time.as_millis() as u32);
    }

    fn sleep_tick(&mut self) {
        self.log(SLEEP_TICKS, 1);
    }
}

fn requests(writes: impl IntoIterator<Item = DeviceWrite>) -> Requests {
    writes.into_iter().map(|write| vec![write.address, write.value]).collect()
}

/// Random registers first, then the owned writes, then stock's from the same registers.
fn trace(input: String, random: &mut Random, stock: &Stock, owned: impl Fn(&mut Registers), run: impl Fn() -> Result<Requests, stock_compare::Fault>) -> Case {
    for page in [TRANSMITTER, STAGE] {
        for offset in (0..0x400).step_by(4) {
            stock.set_register(page + offset, random.below(u32::MAX));
        }
    }
    let mut registers = Registers { stock, writes: Vec::new() };
    owned(&mut registers);
    let owned = registers.requests();
    stock.take_writes();
    Case { input, owned: Ok(owned), stock: run() }
}

fn start_check(random: &mut Random, stock: &Stock) -> Case {
    let signal = Signal { format: random.pick(&Format::ALL), link: random.pick(&[Link::Hdmi, Link::Dvi]) };
    let option = random.below(256) as u8;
    stock.write(CONFIGURATION + 0x119a, &[option]);
    let run = || {
        stock.write_words(CODE, &[signal.format.code().into(), multiplier(signal.format)]);
        stock.write_words(HDMI_MARK, &[(signal.link == Link::Hdmi).into()]);
        stock.write_words(STEREO, &[0]);
        // The colour and sample settings that the driver's task stores at its start, `0x6d6c9c`.
        stock.write_words(DRIVER + 0x20, &[2, 2]);
        stock.call(0x006d_6b50, &[])?;
        Ok(requests(without_sound(stock.take_writes())))
    };
    trace(format!("{signal:?} option {option:#x}"), random, stock, |port| start(signal, StageOption(option & 1 != 0), port), run)
}

fn show_check(random: &mut Random, stock: &Stock) -> Case {
    let run = || {
        stock.write_words(LINK_STATE, &[RUNNING]);
        stock.call(0x006d_6e2c, &[1, 0])?;
        Ok(requests(stock.take_writes()))
    };
    trace(String::new(), random, stock, |port| show_picture(port), run)
}

fn stop_check(random: &mut Random, stock: &Stock) -> Case {
    let run = || {
        stock.call(0x006d_5df4, &[])?;
        Ok(requests(stock.take_writes()))
    };
    trace(String::new(), random, stock, |port| stop(port), run)
}

struct Configuration<'a>(&'a Stock);

impl CalibrationRead for Configuration<'_> {
    fn read_byte(&mut self, offset: CalibrationOffset) -> CalibrationByte {
        CalibrationByte(configuration_byte(self.0, offset.byte_offset() as u32))
    }
}

struct Clocks {
    words: [ClockWord; 7],
    pending: bool,
}

fn replace(word: &mut ClockWord, mask: u32, shift: u32, value: u32) {
    word.0 = word.0 & !(mask << shift) | value << shift;
}

impl ClockState for Clocks {
    fn select_mode(&mut self, _: TimingMode) {}

    fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    fn pending(&self) -> bool {
        self.pending
    }

    fn clear_activity(&mut self) {}

    fn word(&self, register: ClockRegister) -> ClockWord {
        self.words[register.index()]
    }

    fn put_word(&mut self, register: ClockRegister, value: ClockWord) {
        self.words[register.index()] = value;
    }

    fn put_byte(&mut self, register: ClockRegister, byte: usize, value: u8) {
        replace(&mut self.words[register.index()], 0xff, 8 * byte as u32, value.into());
    }

    fn put_half(&mut self, register: ClockRegister, upper: bool, value: u16) {
        replace(&mut self.words[register.index()], 0xffff, if upper { 16 } else { 0 }, value.into());
    }
}

struct ClockPort<'a>(Registers<'a>);

impl ClockHardware for ClockPort<'_> {
    fn control(&mut self) -> ClockWord {
        ClockWord(self.0.read(Register(CLOCK)))
    }

    fn write(&mut self, register: ClockRegister, value: ClockWord) {
        self.0.log(CLOCK + 4 * register.index() as u32, value.0);
    }
}

/// The display's clock words for each format, with the camera's configuration or a random one.
fn clock_check(random: &mut Random, stock: &Stock) -> Case {
    const CLOCK_KEYS: u32 = 0x1080;
    const CLOCK_KEY_COUNT: u32 = 0x120;
    /// The cached words, `0x974310`: mode, seven words, pending.
    const CACHE: u32 = 0x0097_4310;
    const REQUEST: u32 = 0x7001_0000;
    let format = random.pick(&Format::ALL);
    let mode = match format {
        Format::Progressive480 => 2,
        Format::Interlaced1080At60 => 5,
        Format::Interlaced1080At50 => 6,
    };
    let own = random.one_in(4);
    let keys: Vec<u8> = if own {
        stock.bytes((CONFIGURATION & 0x3ff_ffff) + CLOCK_KEYS, CLOCK_KEY_COUNT as usize)
    } else {
        (0..CLOCK_KEY_COUNT).map(|_| random.below(256) as u8).collect()
    };
    stock.write(CONFIGURATION + CLOCK_KEYS, &keys);
    stock.set_register(CLOCK, random.below(u32::MAX));
    stock.write(CACHE, &[0; 40]);

    let mut state = Clocks { words: [ClockWord(0); 7], pending: false };
    let mut port = ClockPort(Registers { stock, writes: Vec::new() });
    bootstrap(TimingMode::parse(mode).unwrap(), &mut state, &mut Configuration(stock), &mut port);
    let owned = Ok(port.0.requests());
    let run = || {
        stock.take_writes();
        stock.write_words(REQUEST, &[mode, 1, 1]);
        stock.call(0x006c_7b1c, &[REQUEST])?;
        Ok(requests(stock.take_writes()))
    };
    Case { input: format!("{format:?}, {} configuration", if own { "the camera's" } else { "a random" }), owned, stock: run() }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
