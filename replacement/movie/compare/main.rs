//! `movie-compare MEMORY SEED [CHECK=COUNT ...]`: stock's clip header and video engine driver and the owned ones, on the same input.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::process::ExitCode;

use stock_compare::{Check, Fault, Random, Requests, Stock};
use xm1_movie::clip::{BusAddress, Part};
use xm1_movie::engine::{self, register, Bank, Banks, Coder, CodingStep, Decoder, DecodingStep, FinishStep, Port, Register, Source};
use xm1_movie::file::{FileTime, Header, ParameterSets, StoredLength, HEADER_BYTES, MOST_SECONDS};
use xm1_movie::format::{Format, Rate, Size};

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 5] =
    [("header", header_check, 300), ("start", start_check, 500), ("coding", coding_check, 1000), ("decoding", decoding_check, 1000), ("stop", stop_check, 200)];

const ENGINE_PAGE: u32 = 0xfff6_0000;
/// Free memory.
const BUFFER: u32 = 0x4010_0000;
const PARAMETERS: u32 = 0x7001_0000;
const CALLBACK: u32 = 0x7001_1000;
const RESULT: u32 = 0x7001_1100;
const TAGS: u32 = 0x7002_0000;
const CONFIGURATION: u32 = 0x41ac_d800;

const WRITER: u32 = 0x014d_dd80;
const CONTEXT: u32 = 0x014d_e068;
const INDEX: u32 = 0x014d_e088;

fn prepare(stock: &mut Stock) {
    stock.add_devices(ENGINE_PAGE);
    // Clock and semaphore of the engine, two locks, a cache clean, the interrupt.
    for call in [0x0066_9a8c, 0x0066_9b18, 0x0072_35d8, 0x0072_36b0, 0x0004_2634, 0x0064_e918, 0x0064_eb20] {
        stock.answer(call, 0);
    }
    // Lengths of the Exif parts.
    for call in [0x011c_14f0, 0x011c_170c, 0x011c_17cc, 0x011c_19c8, 0x011c_1b30, 0x011c_1d18, 0x011c_1e4c] {
        stock.answer(call, 0);
    }
    stock.keep_request(CALLBACK, RESULT);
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
    let extra = if random.one_in(2) { random.below(rate.pictures()) } else { 0 };
    let created = random.below(u32::MAX);
    let mut sets = ParameterSets { sequence: [0; 28], picture: [0; 4] };
    sets.sequence.iter_mut().chain(&mut sets.picture).for_each(|byte| *byte = random.below(256) as u8);
    let tags: Vec<u8> = (0..random.below(5000)).map(|_| random.below(256) as u8).collect();
    let largest = if seconds > 1000 { 9000 } else { 200_000 };
    let pictures: Vec<StoredLength> = (0..seconds * rate.pictures() + extra).map(|_| StoredLength::of(random.within(5, largest)).unwrap()).collect();

    let mut bytes = vec![0xa5; HEADER_BYTES];
    let mut header = Header::new((&mut bytes[..]).try_into().unwrap(), format, u32::MAX);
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
}

impl<'a> Bench<'a> {
    fn new(stock: &'a Stock) -> Self {
        for offset in (0..0x1000).step_by(4) {
            stock.set_register(ENGINE_PAGE + offset, 0);
        }
        stock.take_writes();
        Self { stock, registers: RefCell::default(), writes: RefCell::default() }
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

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
