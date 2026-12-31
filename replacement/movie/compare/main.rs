//! `movie-compare MEMORY SEED [CHECK=COUNT ...]`: stock's clip header, video engine and sound drivers and the owned ones, on the same input.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::Duration;

use stock_compare::{Check, Fault, Random, Requests, Stock};
use xm1_clock_chip::chip::{self, Chip, Link, SoundRegister};
use xm1_movie::clip::{BusAddress, Part};
use xm1_movie::codec::{Level, Step, Steps};
use xm1_movie::engine::{self, register, Bank, Banks, Coder, CodingStep, Decoder, DecodingStep, FinishStep, Port, Register, Source};
use xm1_movie::file::{FileTime, Header, Indexes, ParameterSets, StoredLength, HEADER_BYTES, MOST_SECONDS};
use xm1_movie::format::{Format, Rate, Size};
use xm1_movie::sound::{self, Heard, Recording, Speed};

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 9] = [
    ("header", header_check, 300),
    ("start", start_check, 500),
    ("coding", coding_check, 1000),
    ("decoding", decoding_check, 1000),
    ("stop", stop_check, 200),
    ("converter", converter_check, 300),
    ("clock", clock_check, 300),
    ("sound", sound_check, 300),
    ("break", break_check, 100),
];

const ENGINE_PAGE: u32 = 0xfff6_0000;
const SOUND_PAGES: [u32; 4] = [0xfffa_0000, 0xfff8_8000, 0xfff9_8000, 0xfff0_2000];
/// No device of the camera: what the converter gets, waits in microseconds, which clock was set, and cleans of the cache.
const LOG: u32 = 0xfff7_0000;
const LOG_WAIT: u32 = LOG + 4;
const LOG_CLOCK: u32 = LOG + 8;
const LOG_CACHE: u32 = LOG + 12;
/// Free memory.
const BUFFER: u32 = 0x4010_0000;
const PARAMETERS: u32 = 0x7001_0000;
const CALLBACK: u32 = 0x7001_1000;
const RESULT: u32 = 0x7001_1100;
const TAGS: u32 = 0x7002_0000;
const CONFIGURATION: u32 = 0x41ac_d800;
/// Configuration bytes 0 to `0x3ff` for the sound.
const STORED: u32 = 0x7003_0000;

const AUDIO: u32 = 0x008f_aef0;
const STREAM: u32 = 0x0095_66b0;
const TRANSFER: u32 = 0x0093_b5f8;
const CHANNELS: u32 = 0x0091_8b98;
const CHANNEL_HANDLE: u32 = 0x5500_0002;
const UNIT_HANDLE: u32 = 0x6600_0001;
const TRANSFER_HANDLE: u32 = 0x4400_0001;
const SOUND_REQUEST: u32 = 0x014d_e8d8;

const WRITER: u32 = 0x014d_dd80;
const CONTEXT: u32 = 0x014d_e068;
const INDEX: u32 = 0x014d_e088;

fn prepare(stock: &mut Stock) {
    stock.add_devices(ENGINE_PAGE);
    // Clock and semaphore of the engine, two locks, the interrupt.
    for call in [0x0066_9a8c, 0x0066_9b18, 0x0072_35d8, 0x0072_36b0, 0x0064_e918, 0x0064_eb20] {
        stock.answer(call, 0);
    }
    // Lengths of the Exif parts.
    for call in [0x011c_14f0, 0x011c_170c, 0x011c_17cc, 0x011c_19c8, 0x011c_1b30, 0x011c_1d18, 0x011c_1e4c] {
        stock.answer(call, 0);
    }
    stock.keep_request(CALLBACK, RESULT);
    prepare_sound(stock);
}

fn prepare_sound(stock: &mut Stock) {
    for page in SOUND_PAGES.into_iter().chain([LOG]) {
        stock.add_devices(page);
    }
    stock.log_calls(0x006e_7858, LOG);
    stock.log_calls(0x0004_2634, LOG_CACHE);
    stock.log_calls(0x0072_3ffc, LOG_WAIT);
    // Semaphores, locks, handles taken and given back, what the writer's start sends to the sound task.
    for call in [0x0072_4b68, 0x0072_4c00, 0x0004_2574, 0x0004_257c, 0x0065_722c, 0x0065_744c, 0x006e_c570] {
        stock.answer(call, 0);
    }
    // The configuration byte `key`: ldr r1, [pc, #4]; ldrb r0, [r1, r0]; bx lr
    stock.write_words(0x0069_f8fc, &[0xe59f_1004, 0xe7d1_0000, 0xe12f_ff1e, STORED]);
    // The channel's status, enabled: mov r3, #4; str r3, [r1]; mov r0, #0; bx lr
    stock.write_words(0x0066_6014, &[0xe3a0_3004, 0xe581_3000, 0xe3a0_0000, 0xe12f_ff1e]);
    let handles = |first: u32, count: u32| (first..first + count).collect::<Vec<_>>();
    stock.write_words(CHANNELS + 0x40, &handles(CHANNEL_HANDLE - 1, 8));
    stock.write_words(0x0094_2d54, &handles(UNIT_HANDLE, 2));
    stock.write_words(0x409c_2588, &handles(0x3300_0001, 47));
}

fn formats() -> Vec<Format> {
    let sizes = [Size::Full, Size::Hd, Size::Vga];
    let rates = [Rate::Sixty, Rate::Thirty, Rate::TwentyFour];
    sizes.into_iter().flat_map(|size| rates.into_iter().filter_map(move |rate| Format::new(size, rate))).collect()
}

fn stock_size(size: Size) -> u32 {
    match size {
        Size::Full => 3,
        Size::Hd => 2,
        Size::Vga => 0,
    }
}

/// The place of the first difference and the bytes there, or the length.
fn summary(bytes: &[u8], other: &[u8]) -> Vec<u32> {
    let at = bytes.iter().zip(other).position(|(a, b)| a != b);
    match at {
        None => vec![bytes.len() as u32],
        Some(at) => [at as u32].into_iter().chain(bytes[at & !3..].iter().take(24).map(|&byte| byte.into())).collect(),
    }
}

fn header_check(random: &mut Random, stock: &Stock) -> Case {
    let format = random.pick(&formats());
    let rate = format.rate();
    let seconds = match random.below(20) {
        0 if matches!(format.size(), Size::Vga) => MOST_SECONDS - random.below(2),
        1..=4 => random.within(1, 600),
        _ => random.within(1, 30),
    };
    let extra = if seconds < MOST_SECONDS && random.one_in(2) { random.below(rate.pictures()) } else { 0 };
    let created = random.below(u32::MAX);
    let mut sets = ParameterSets { sequence: [0; 28], picture: [0; 4] };
    sets.sequence.iter_mut().chain(&mut sets.picture).for_each(|byte| *byte = random.below(256) as u8);
    let tags: Vec<u8> = (0..random.below(5000)).map(|_| random.below(256) as u8).collect();
    let largest = if seconds > 1000 { 9000 } else { 200_000 };
    let pictures: Vec<StoredLength> = (0..seconds * rate.pictures() + extra).map(|_| StoredLength::of(random.within(5, largest)).unwrap()).collect();

    let mut bytes = vec![0xa5; HEADER_BYTES];
    let mut header = Header::new((&mut bytes[..]).try_into().unwrap(), format, u32::MAX, Indexes::None);
    for &picture in &pictures {
        header.picture(picture).unwrap();
    }
    let owned = header.finish(FileTime(created), &sets, &tags).unwrap().to_vec();

    let write = || -> Result<Vec<u8>, Fault> {
        let sound = rate.sound_frames();
        stock.write(WRITER, &[0; 0xc00]);
        stock.write_words(WRITER, &[0, stock_size(format.size()), rate.pictures(), sound, 4]);
        stock.write_words(WRITER + 0x2c, &[BUFFER, 0x10_0000]);
        stock.write_words(WRITER + 0x27c, &[sound * 4]);
        stock.write_words(CONTEXT, &[0, 0, rate.pictures(), INDEX]);
        stock.write(BUFFER, &vec![0; HEADER_BYTES + 8]);
        stock.write_words(0x0096_ca50, &[CONFIGURATION]);
        stock.write(CONFIGURATION + 0x15c, b"X-M1\0");
        stock.write_words(0x014d_dc2c, &[0, 0]);
        stock.call(0x011c_b3f8, &[CONTEXT, BUFFER, 0x10_0000, WRITER + 0x294])?;
        let place = stock.words(WRITER + 0x294, 20);
        stock.write_words(WRITER + 0x290, &[place[19] - place[0]]);
        stock.call(0x011d_60ac, &[CONTEXT])?;
        for (index, picture) in pictures.iter().enumerate() {
            let number = index as u32 + 1;
            stock.call(0x011d_6e40, &[picture.bytes(), index as u32 % rate.pictures(), CONTEXT, number])?;
            if number % rate.pictures() == 0 {
                stock.call(0x011d_7068, &[CONTEXT])?;
            }
        }
        stock.call(0x011d_6fbc, &[CONTEXT])?;
        // ldr r2, [pc, #8]; str r2, [r1]; mov r0, #0; bx lr
        stock.write_words(0x006b_2014, &[0xe59f_2008, 0xe581_2000, 0xe3a0_0000, 0xe12f_ff1e, created]);
        stock.write(0x014c_5924, &sets.sequence);
        stock.write_halves(0x014c_591a, &[28]);
        stock.write(0x014c_5908, &sets.picture);
        stock.write_halves(0x014c_5900, &[4]);
        stock.write(TAGS, &tags);
        stock.write_words(WRITER + 0x128, &[TAGS]);
        stock.write_words(WRITER + 0x134, &[tags.len() as u32]);
        stock.call(0x011d_b370, &[CONTEXT, TAGS])?;
        stock.call(0x011d_6de0, &[CONTEXT, 1, 1])?;
        stock.call(0x011d_7154, &[CONTEXT])?;
        stock.call(0x011c_b4a0, &[CONTEXT, BUFFER, place[19] - place[0]])?;
        Ok(stock.bytes(BUFFER, HEADER_BYTES))
    };
    let theirs = write();
    let shown = theirs.as_ref().map_or_else(|_| Vec::new(), |theirs| summary(&owned, theirs));
    Case {
        input: format!("{format:?} seconds {seconds} extra {extra} tags {}", tags.len()),
        stock: theirs.map(|theirs| vec![summary(&theirs, &owned)]),
        owned: Ok(vec![shown]),
    }
}

/// The owned engine's registers, which keep what is written as stock's do.
struct Bench<'a> {
    stock: &'a Stock,
    registers: RefCell<BTreeMap<u32, u32>>,
    writes: RefCell<Requests>,
    now: Cell<u32>,
}

#[derive(Clone, Copy)]
struct Wires<'a>(&'a Bench<'a>);

impl Port for Wires<'_> {
    fn read(&mut self, register: Register) -> u32 {
        self.0.registers.borrow().get(&register.0).copied().unwrap_or(0)
    }

    fn write(&mut self, register: Register, value: u32) {
        self.0.registers.borrow_mut().insert(register.0, value);
        self.0.writes.borrow_mut().push(vec![register.0, value]);
    }

    fn fetch(&mut self, from: BusAddress, to: &mut [u8]) {
        to.copy_from_slice(&self.0.stock.bytes(from.0, to.len()));
    }

    fn clean_cache(&mut self) {
        self.0.note(vec![LOG_CACHE, 0]);
    }
}

impl<'a> Bench<'a> {
    fn new(stock: &'a Stock) -> Self {
        for offset in (0..0x1000).step_by(4) {
            stock.set_register(ENGINE_PAGE + offset, 0);
        }
        stock.take_writes();
        Self { stock, registers: RefCell::default(), writes: RefCell::default(), now: Cell::default() }
    }

    /// Both sides read `value` from now on.
    fn set(&self, register: Register, value: u32) {
        self.registers.borrow_mut().insert(register.0, value);
        self.stock.set_register(register.0, value);
    }

    fn note(&self, ours: Vec<u32>) {
        self.writes.borrow_mut().push(ours);
    }
}

/// Stock's writes, in order.
fn run(stock: &Stock, function: u32, arguments: &[u32]) -> Result<Requests, Fault> {
    stock.take_writes();
    stock.call(function, arguments)?;
    Ok(stock.take_writes().into_iter().map(|write| vec![write.address, write.value]).collect())
}

struct Engine {
    format: Format,
    limit: u16,
    banks: Banks,
}

fn any_banks(random: &mut Random) -> Banks {
    let part = |random: &mut Random, base: u32| Part { at: BusAddress(base + random.below(64) * 0x1000), bytes: random.within(1, 17) * 0x1_0000 };
    Banks { first: part(random, 0x4100_0000), second: part(random, 0x4200_0000) }
}

fn any_engine(random: &mut Random) -> Engine {
    Engine { format: random.pick(&formats()), limit: random.below(0x1_0000) as u16, banks: any_banks(random) }
}

fn start_stock(stock: &Stock, engine: &Engine) -> Result<Requests, Fault> {
    let (size, rate) = (engine.format.size(), engine.format.rate());
    let (first, second) = (engine.banks.first, engine.banks.second);
    let named_rate = match rate {
        Rate::Sixty => 59,
        Rate::Thirty => 29,
        Rate::TwentyFour => 24,
    };
    stock.write(0x014c_5900, &[0; 0xc0]);
    stock.call(0x00d9_a370, &[PARAMETERS])?;
    stock.write_words(PARAMETERS + 4, &[engine::level(engine.format).into(), named_rate, first.at.0, first.bytes, second.at.0, second.bytes]);
    stock.write_halves(PARAMETERS + 0x28, &[size.width()]);
    stock.write_halves(PARAMETERS + 0x30, &[size.coded_height()]);
    stock.write_words(PARAMETERS + 0x38, &[u32::from(size.coded_height() - size.height())]);
    stock.write_halves(PARAMETERS + 0x40, &[engine.limit, rate.pictures() as u16 / 2, rate.pictures() as u16]);
    run(stock, 0x00d9_a420, &[PARAMETERS, CALLBACK, 0])
}

fn start_check(random: &mut Random, stock: &Stock) -> Case {
    let engine = any_engine(random);
    let bench = Bench::new(stock);
    Coder::start(Wires(&bench), engine.format, engine.limit, engine.banks);
    let owned = Ok(bench.writes.take());
    Case { input: format!("{:?} limit {} {:?}", engine.format, engine.limit, engine.banks), owned, stock: start_stock(stock, &engine) }
}

fn part(banks: &Banks, bank: Bank) -> Part {
    match bank {
        Bank::First => banks.first,
        Bank::Second => banks.second,
    }
}

fn in_use(bank: Bank) -> u32 {
    0x1c | if bank == Bank::Second { 1 << 5 } else { 0 }
}

/// A place in the stream, and the one `bytes` further on.
fn after(banks: &Banks, (bank, offset): (Bank, u32), bytes: u32) -> (Bank, u32) {
    let size = part(banks, bank).bytes;
    if offset + bytes < size { (bank, offset + bytes) } else { (bank.other(), offset + bytes - size) }
}

fn any_place(random: &mut Random, banks: &Banks) -> (Bank, u32) {
    let bank = random.pick(&[Bank::First, Bank::Second]);
    let size = part(banks, bank).bytes;
    (bank, if random.one_in(2) { size - 4 * random.within(1, 60) } else { 4 * random.below(size / 8) })
}

fn put_stream(stock: &Stock, banks: &Banks, (bank, offset): (Bank, u32), stream: &[u8]) {
    let first = stream.len().min((part(banks, bank).bytes - offset) as usize);
    stock.write(part(banks, bank).at.0 + offset, &stream[..first]);
    stock.write(part(banks, bank.other()).at.0, &stream[first..]);
}

fn any_picture(random: &mut Random, sets: bool) -> Vec<u8> {
    let mut stream = Vec::new();
    let mut unit = |random: &mut Random, kind: u8, bytes: u32| {
        stream.extend([0, 0, 0, 1, kind]);
        stream.extend((1..bytes).map(|_| random.within(4, 256) as u8));
    };
    if sets {
        unit(random, 0x67, 28);
        unit(random, 0x68, 4);
    }
    let kind = random.pick(&[0x65, 0x41]);
    let bytes = random.within(2, 4000);
    unit(random, kind, bytes);
    stream
}

fn coding_check(random: &mut Random, stock: &Stock) -> Case {
    let engine = any_engine(random);
    let mut input = format!("{:?} {:?}", engine.format, engine.banks);
    let mut theirs = Vec::new();
    let bench = Bench::new(stock);
    let mut run_all = || -> Result<Result<(), String>, Fault> {
        let mut coder = Coder::start(Wires(&bench), engine.format, engine.limit, engine.banks);
        theirs.append(&mut start_stock(stock, &engine)?);
        for number in 0..3 {
            let place = if number == 0 { (Bank::First, 0) } else { any_place(random, &engine.banks) };
            let stream = any_picture(random, number == 0);
            let bytes = stream.len() as u32;
            put_stream(stock, &engine.banks, place, &stream);
            input += &format!(" {place:x?}+{bytes:#x}");
            bench.set(register::BLOCKS, random.below(u32::MAX));
            bench.set(register::BANKS, in_use(place.0));
            bench.set(register::OFFSET, place.1);
            let source = [0; 3].map(|_| BusAddress(random.below(u32::MAX) & !0xf));
            stock.write_words(PARAMETERS, &source.map(|address| address.0));
            let mut coding = coder.code(Source(source));
            theirs.append(&mut run(stock, 0x00d9_aa44, &[PARAMETERS, CALLBACK])?);

            let next = after(&engine.banks, place, bytes.next_multiple_of(4));
            let crossing = if next.0 == place.0 { 0 } else { random.pick(&[1 << 9, 1 << 10]) };
            bench.set(register::BANKS, in_use(next.0));
            bench.set(register::OFFSET, next.1);
            bench.set(register::BITS_LOW, bytes * 8 & 0xffff);
            bench.set(register::BITS_HIGH, bytes * 8 >> 16);
            let mut notices = crossing | 1 << 12 | random.pick(&[0, 1 << 15]);
            let (after, picture, done) = loop {
                bench.set(register::NOTICES, notices);
                let step = coding.interrupt();
                bench.set(register::NOTICES, notices);
                theirs.append(&mut run(stock, 0x00d9_9a90, &[])?);
                match step {
                    CodingStep::Busy(busy) => coding = busy,
                    CodingStep::Done { coder, picture, done } => break (coder, picture, done),
                }
                notices &= !crossing;
            };
            coder = after;
            match picture {
                Ok(picture) => bench.note(vec![picture.first.at.0, picture.first.bytes + picture.second.map_or(0, |part| part.bytes), done.is_some().into()]),
                Err(fault) => return Ok(Err(format!("{fault:?}"))),
            }
            theirs.push(stock.words(RESULT, 3));
            if let Some(done) = done {
                coder.release(done);
                theirs.append(&mut run(stock, 0x00d9_b1b0, &[(done == Bank::Second).into()])?);
            }
            let sets = coder.parameter_sets().unwrap();
            bench.note(sets.sequence.iter().chain(&sets.picture).map(|&byte| byte.into()).collect());
            theirs.push(stock.bytes(0x014c_5924, 28).into_iter().chain(stock.bytes(0x014c_5908, 4)).map(u32::from).collect());
        }
        Ok(Ok(()))
    };
    let result = run_all();
    let owned = bench.writes.take();
    match result {
        Ok(Ok(())) => Case { input, owned: Ok(owned), stock: Ok(theirs) },
        Ok(Err(refusal)) => Case { input, owned: Err(refusal), stock: Ok(theirs) },
        Err(fault) => Case { input, owned: Ok(owned), stock: Err(fault) },
    }
}

fn decoding_check(random: &mut Random, stock: &Stock) -> Case {
    const SLOT: usize = 4;
    let banks = any_banks(random);
    let pictures = [0; 3].map(|_| BusAddress(random.below(u32::MAX) & !0xf));
    let input = format!("{banks:x?} {pictures:x?}");
    let mut theirs = Vec::new();
    let bench = Bench::new(stock);
    let mut run_all = || -> Result<(), Fault> {
        stock.write(0x014c_5900, &[0; 0xc0]);
        stock.write(PARAMETERS, &[0; 0x68]);
        stock.write_words(PARAMETERS + 0x14, &[banks.first.at.0, banks.first.bytes, banks.second.at.0, banks.second.bytes, 3]);
        stock.write_words(PARAMETERS + 0x28, &pictures.map(|address| address.0));
        let mut decoder = Decoder::start(Wires(&bench), pictures, banks);
        let mut started = run(stock, 0x00d9_ad1c, &[PARAMETERS, 0, 0])?;
        // Stock never sets the byte that becomes bit 5.
        started.iter_mut().filter(|write| write[0] == register::BANKS.0).for_each(|write| write[1] &= !(1 << 5));
        theirs.append(&mut started);
        for _ in 0..3 {
            let place = any_place(random, &banks);
            bench.set(register::OFFSET, place.1);
            bench.set(register::BANKS, in_use(place.0));
            let mut decoding = decoder.decode();
            theirs.append(&mut run(stock, 0x00d9_b014, &[0, CALLBACK])?);
            let refill = random.pick(&[0, 1 << 9, 1 << 10, 1 << 9 | 1 << 10]);
            let mut notices = refill | 1 << 11;
            bench.set(register::DECODED, random.below(3) | random.below(16) << 8);
            loop {
                bench.set(register::NOTICES, notices);
                let step = decoding.interrupt();
                bench.set(register::NOTICES, notices);
                theirs.append(&mut run(stock, 0x00d9_9a90, &[])?);
                match step {
                    DecodingStep::Busy(busy) => decoding = busy,
                    DecodingStep::Refill { decoding: open, bank } => {
                        decoding = open;
                        decoding.refilled(bank);
                        theirs.append(&mut run(stock, 0x00d9_b1b0, &[(bank == Bank::Second).into()])?);
                    }
                    DecodingStep::Done { decoder: ready, picture } => {
                        bench.note(vec![picture.0]);
                        theirs.push(vec![stock.words(RESULT, SLOT + 1)[SLOT]]);
                        decoder = ready;
                        break;
                    }
                }
                let handled = 1 << notices.trailing_zeros();
                notices &= !handled;
            }
        }
        decoder.finish();
        stock.write_words(0x014c_591c, &[0x23]);
        theirs.append(&mut run(stock, 0x00d9_b130, &[])?);
        Ok(())
    };
    let result = run_all();
    Case { input, owned: Ok(bench.writes.take()), stock: result.map(|()| theirs) }
}

fn stop_check(random: &mut Random, stock: &Stock) -> Case {
    let engine = any_engine(random);
    let bench = Bench::new(stock);
    let mut theirs = Vec::new();
    let mut run_all = || -> Result<(), Fault> {
        let coder = Coder::start(Wires(&bench), engine.format, engine.limit, engine.banks);
        theirs.append(&mut start_stock(stock, &engine)?);
        stock.write_words(0x014c_591c, &[0x13]);
        let mut finishing = coder.finish();
        theirs.append(&mut run(stock, 0x00d9_ab84, &[0])?);
        for notices in [0, 1 << 15] {
            bench.set(register::NOTICES, notices);
            let step = finishing.interrupt();
            bench.set(register::NOTICES, notices);
            theirs.append(&mut run(stock, 0x00d9_9a90, &[])?);
            match step {
                FinishStep::Busy(busy) => finishing = busy,
                FinishStep::Done(_) => break,
            }
        }
        Ok(())
    };
    let result = run_all();
    Case { input: format!("{:?}", engine.format), owned: Ok(bench.writes.take()), stock: result.map(|()| theirs) }
}

impl sound::Port for Wires<'_> {
    fn read(&mut self, register: Register) -> u32 {
        Port::read(self, register)
    }

    fn write(&mut self, register: Register, value: u32) {
        Port::write(self, register, value);
    }

    fn change(&mut self, register: Register, clear: u32, set: u32) {
        let value = Port::read(self, register);
        Port::write(self, register, value & !clear | set);
    }

    fn clean_cache(&mut self) {
        Port::clean_cache(self);
    }

    fn now(&mut self) -> Duration {
        self.0.now.set(self.0.now.get() + 1);
        Duration::from_micros(self.0.now.get().into())
    }
}

fn speed_number(speed: Speed) -> u32 {
    match speed {
        Speed::Idle => 0,
        Speed::Recording => 1,
        Speed::RecordingFullThirty => 2,
    }
}

/// Waits that follow each other count as one.
fn joined(requests: Requests) -> Requests {
    let mut joined: Requests = Vec::new();
    for request in requests {
        match joined.last_mut() {
            Some(last) if last[0] == LOG_WAIT && request[0] == LOG_WAIT => last[1] += request[1],
            _ => joined.push(request),
        }
    }
    joined
}

/// Runs one of stock's lists from its first step: wait, function, next. The last function only reports the end.
fn run_list(stock: &Stock, list: u32, speed: Speed) -> Result<Requests, Fault> {
    let mut requests = Vec::new();
    let mut node = list;
    loop {
        let [wait, function, next] = stock.words(node, 3)[..] else { unreachable!() };
        if !requests.is_empty() {
            requests.push(vec![LOG_WAIT, wait * 1000]);
        }
        if next == 0 {
            return Ok(joined(requests));
        }
        match function {
            0x006e_745c | 0x006e_75fc => requests.push(vec![LOG_CLOCK, speed_number(if function == 0x006e_75fc { Speed::Idle } else { speed })]),
            _ => requests.append(&mut run(stock, function, &[])?),
        }
        node = next;
    }
}

/// The words that the chip's driver sends.
struct Words(Vec<u16>);

impl Link for Words {
    fn open(&mut self, part: chip::Part) -> Result<(), chip::Silent> {
        assert_eq!(part, chip::Part::Sound);
        Ok(())
    }

    fn transfer(&mut self, word: u16) -> Result<u8, chip::Silent> {
        self.0.push(word);
        Ok(0)
    }

    fn close(&mut self) {}
}

fn converter_check(random: &mut Random, stock: &Stock) -> Case {
    const CACHE: u32 = 0x0082_916c;
    /// Stock's image, registers 0 to 47.
    const AT_START: [u8; 48] = [
        0x20, 0x0c, 0, 0x01, 0x1b, 0x26, 0x18, 0, 0x60, 0xb0, 0x70, 0x28, 0, 0, 0, 0x2f, 0, 0, 0x01, 0, 0, 0, 0, 0, 0x38, 0x1c, 0x04, 0x0e, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0x77, 0, 0, 0,
    ];
    let mut stored: Vec<u8> = (0..0x400).map(|_| random.below(256) as u8).collect();
    stored[0x306] &= 3;
    stored[0x34e..0x352].iter_mut().for_each(|level| *level &= 0x7f);
    let configuration = |byte: xm1_movie::codec::ConfigurationByte| stored[usize::from(byte.0)];
    let cache: Vec<u16> = AT_START.iter().zip(0x80u16..).map(|(&value, address)| address << 8 | u16::from(value)).collect();
    stock.write(STORED, &stored);
    stock.write_halves(CACHE, &cache);
    stock.write_words(AUDIO + 0x1868, &[0, 0, 4, 0, 0, 0]);

    let requests = |steps: &mut dyn Iterator<Item = Step>| -> Requests {
        let request = |step| match step {
            Step::Write { to, value } => {
                let mut chip = Chip(Words(Vec::new()));
                chip.write_sound(SoundRegister::new(to.0).unwrap(), value).unwrap();
                let [word] = chip.0 .0[..] else { panic!("{} words", chip.0 .0.len()) };
                vec![LOG, word.into()]
            }
            Step::SetClock(speed) => vec![LOG_CLOCK, speed_number(speed)],
            Step::Wait(time) => vec![LOG_WAIT, time.as_micros() as u32],
        };
        joined(steps.map(request).collect())
    };
    let clips: Vec<(Level, Speed)> = (0..random.within(1, 3))
        .map(|_| (random.pick(&[Level::One, Level::Two, Level::Three, Level::Four]), random.pick(&[Speed::Recording, Speed::RecordingFullThirty])))
        .collect();
    let mut owned = requests(&mut Steps::start_up(configuration));
    for &(level, speed) in &clips {
        owned.append(&mut requests(&mut Steps::record(configuration, level, speed)));
        owned.append(&mut requests(&mut Steps::rest(configuration)));
    }
    owned.append(&mut requests(&mut Steps::off(configuration)));

    let run_all = || -> Result<Requests, Fault> {
        let mut theirs = run_list(stock, 0x0082_91cc, Speed::Idle)?;
        for &(level, speed) in &clips {
            stock.write_words(AUDIO + 0x1864, &[level as u32 + 1]);
            theirs.append(&mut run_list(stock, 0x007d_1c90, speed)?);
            theirs.append(&mut run_list(stock, 0x007d_1e80, Speed::Idle)?);
        }
        theirs.append(&mut run_list(stock, 0x007d_1b34, Speed::Idle)?);
        Ok(theirs)
    };
    Case { input: format!("{clips:?}"), owned: Ok(owned), stock: run_all() }
}

fn clock_check(random: &mut Random, stock: &Stock) -> Case {
    let format = random.pick(&formats());
    let recording = random.one_in(2);
    let bench = Bench::new(stock);
    for register in [sound::register::UNIT_CLOCK, sound::register::SOURCE, sound::register::GATES, sound::register::GENERATOR] {
        bench.set(register, random.below(u32::MAX) | if register == sound::register::GENERATOR { 1 << 24 } else { 0 });
    }
    let speed = if recording { Speed::of(format) } else { Speed::Idle };
    sound::set_clock(&mut Wires(&bench), speed).expect("the generator is steady");
    let run_stock = || -> Result<Requests, Fault> {
        stock.write_words(WRITER, &[0, stock_size(format.size()), format.rate().pictures()]);
        stock.call(0x011d_a7e8, &[stock_size(format.size()), 48_048])?;
        // The sound task's table at `0x6ec0a8`.
        let row = match stock.words(SOUND_REQUEST + 4, 1)[0] {
            3 => 1,
            4 => 2,
            5 => 3,
            6 => 4,
            _ => 0,
        };
        stock.write_words(AUDIO + 0x0c, &[0x3300_0001 + 31]);
        stock.write_words(AUDIO + 0x186c, &[row, 4, 0]);
        run(stock, if recording { 0x006e_745c } else { 0x006e_75fc }, &[])
    };
    Case { input: format!("{format:?} {speed:?}"), owned: Ok(bench.writes.take()), stock: run_stock() }
}

/// Stock's pieces of these buffers (`0x6eb680`).
fn stock_pieces(stock: &Stock, buffers: &[Part]) -> Result<Vec<[u32; 2]>, Fault> {
    const COMMAND: u32 = 0x7001_2000;
    stock.call(0x006e_b28c, &[])?;
    stock.write_words(STREAM + 0x28, &[COMMAND]);
    for buffer in buffers {
        stock.write_words(COMMAND, &[0x2e03, buffer.at.0, buffer.bytes, 1]);
        stock.call(0x006e_b680, &[])?;
    }
    let mut pieces = Vec::new();
    loop {
        let index = stock.call(0x006e_b368, &[0, 1])?;
        if index == u32::MAX {
            return Ok(pieces);
        }
        pieces.push([stock.call(0x006e_b2d8, &[index])?, stock.call(0x006e_b308, &[index])?]);
        stock.call(0x006e_b584, &[index])?;
        assert!(pieces.len() < 900, "stock's queue does not empty");
    }
}

fn sound_check(random: &mut Random, stock: &Stock) -> Case {
    const SPILL: Part = Part { at: BusAddress(0x0093_adf8), bytes: 2048 };
    const NEXT: usize = 10;
    /// Five buffers of at most 21.
    const MOST_PIECES: u32 = 5 * 21;
    const NOTHING: u32 = 0x006e_4c94;
    let count = random.within(2, 5);
    let buffers: Vec<Part> = (0..count)
        .map(|index| Part {
            at: BusAddress(0x4400_0000 + index * 0x40_0000),
            bytes: if random.one_in(2) { random.pick(&[Rate::Thirty, Rate::TwentyFour]).sound_bytes() } else { 4 * random.within(4800, 20_000) },
        })
        .collect();
    let bench = Bench::new(stock);
    for page in SOUND_PAGES {
        for offset in (0..0x200).step_by(4) {
            stock.set_register(page + offset, 0);
        }
    }
    let run_all = || -> Result<(Requests, Requests), Fault> {
        let mut pieces = stock_pieces(stock, &buffers)?.into_iter();
        stock.write_words(SOUND_REQUEST, &[2, 6, 1, 1, 0, 48_048, 0, 0]);
        stock.write_words(STREAM + 0x0c, &[SOUND_REQUEST]);
        stock.write_words(STREAM + 0x70, &[0, 0, 0, 0, 0, 0, NOTHING, NOTHING, 0]);
        stock.write_words(TRANSFER, &[0; 24]);
        stock.write_words(CHANNELS, &[0; 8]);
        bench.registers.borrow_mut().insert(sound::register::STATUS.0, 1 << 2);
        bench.registers.borrow_mut().insert(sound::register::DEVICES.0, 0);

        let mut theirs = run(stock, 0x006e_b10c, &[SOUND_REQUEST])?;
        stock.call(0x006e_58d0, &[STREAM + 0x70, STREAM + 0x94])?;
        stock.write_words(TRANSFER + 0x10, &[TRANSFER_HANDLE]);
        let mut give = |first: u32| -> Result<Option<Requests>, Fault> {
            let Some([at, bytes]) = pieces.next() else { return Ok(None) };
            let writes = run(stock, 0x006e_59e8, &[TRANSFER_HANDLE, at, bytes, 1, first])?;
            Ok(Some(writes))
        };
        theirs.append(&mut give(0)?.expect("a first piece"));
        theirs.append(&mut give(1)?.expect("a second piece"));

        let (mut recording, mut open) = match Recording::start(Wires(&bench), SPILL, buffers[0]) {
            Ok(recording) => (recording, buffers[1..].iter()),
            Err(_) => return Err(Fault("the owned channel did not start".into())),
        };
        recording.follow(*open.next().expect("two buffers")).map_err(|_| Fault("too late".into()))?;
        let mut left = buffers.len();
        for turn in 0.. {
            if left == 0 {
                break;
            }
            if turn > MOST_PIECES {
                return Err(Fault("the owned buffers never fill".into()));
            }
            let mut spilled = run(stock, 0x006e_5298, &[])?;
            theirs.append(&mut give(1)?.unwrap_or_else(|| spilled.split_off(spilled.len() - NEXT)));
            recording = match recording.interrupt() {
                Ok(Heard::More(recording)) => recording,
                Ok(Heard::Buffer(mut recording)) => {
                    left -= 1;
                    if let Some(&buffer) = open.next() {
                        recording.follow(buffer).map_err(|_| Fault("too late".into()))?;
                    }
                    recording
                }
                _ => return Err(Fault("the owned channel stopped".into())),
            };
        }
        theirs.append(&mut run(stock, 0x006e_5d4c, &[TRANSFER_HANDLE])?);
        recording.stop();
        theirs.append(&mut run(stock, 0x006e_5298, &[])?);
        let Ok(Heard::More(recording)) = recording.interrupt() else { return Err(Fault("the owned channel stopped too early".into())) };
        theirs.append(&mut run(stock, 0x006e_5298, &[])?);
        let Ok(Heard::End(_)) = recording.interrupt() else { return Err(Fault("the owned channel did not stop".into())) };
        Ok((bench.writes.take(), theirs))
    };
    let input = format!("{buffers:?}");
    match run_all() {
        Ok((owned, theirs)) => Case { input, owned: Ok(owned), stock: Ok(theirs) },
        Err(fault) => Case { input, owned: Ok(Vec::new()), stock: Err(fault) },
    }
}

fn break_check(random: &mut Random, stock: &Stock) -> Case {
    const IDLE: u32 = 0;
    const PAUSED_BUSY: u32 = 1 | 1 << 3;
    let status = random.pick(&[IDLE, PAUSED_BUSY]);
    let control = random.below(2);
    let bench = Bench::new(stock);
    bench.registers.borrow_mut().insert(sound::register::STATUS.0, 1 << 2);
    let part = Part { at: BusAddress(0x4400_0000), bytes: 9600 };
    let Ok(recording) = Recording::start(Wires(&bench), part, part) else { panic!("the channel is enabled") };
    bench.writes.take();
    bench.set(sound::register::STATUS, status);
    bench.set(sound::register::CONTROL, control);
    bench.set(sound::register::FORMAT, 1 << 16 | 2);
    recording.break_off();
    stock.write_words(CHANNELS, &[0, 2]);
    stock.write_words(CHANNELS + 0x60, &[0; 8]);
    let run_stock = || {
        let mut theirs = run(stock, 0x0066_5880, &[CHANNEL_HANDLE])?;
        theirs.append(&mut run(stock, 0x006e_6738, &[UNIT_HANDLE])?);
        Ok(theirs)
    };
    Case { input: format!("status {status:#x} control {control:#x}"), owned: Ok(bench.writes.take()), stock: run_stock() }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
