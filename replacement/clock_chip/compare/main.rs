//! `clock-chip-compare MEMORY SEED [CHECK=COUNT ...]`: stock's clock and power functions and the owned ones, on the same input.

use std::process::ExitCode;
use std::time::Duration;

use stock_compare::{Check, DeviceWrite, Random, Requests, Stock};
use xm1_clock_chip::calendar::{Counter, DateTime, Difference};
use xm1_clock_chip::chip::{register, Chip, Port, Register, SoundRegister, Status, Switch};
use xm1_clock_chip::requests::PowerSwitch;
use xm1_clock_chip::start::{start, BootPins, Start};

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 10] = [
    ("date", date_check, 40_000),
    ("counter", counter_check, 20_000),
    ("local", local_check, 20_000),
    ("start", start_check, 20_000),
    ("switch", switch_check, 2000),
    ("read", read_check, 1000),
    ("set", set_check, 500),
    ("acknowledge", acknowledge_check, 500),
    ("off", off_check, 500),
    ("sound", sound_check, 500),
];

const UNIT_PAGE: u32 = 0xfff8_4000;
const PINS_PAGE: u32 = 0xfff8_9000;
/// No device of the camera; the waits and field writes are stored here.
const LOG: u32 = 0xfff7_0000;
const FIELD_WRITE: u32 = LOG + 8;

const READ_FIELD: u32 = 0x006a_5920;
const WRITE_FIELD: u32 = 0x006a_59b8;
/// Free memory: what a field read answers, one byte each.
const FIELDS: u32 = 0x7001_0000;
const RESULT: u32 = 0x7001_1000;

const SECONDS_FIELDS: [u32; 4] = [9, 10, 11, 12];
const POWER_FIELD: u32 = 5;
const START_FIELD: u32 = 7;
const WHOLE: u32 = 0;
const MASKED: u32 = 1;

fn prepare(stock: &mut Stock) {
    for page in [UNIT_PAGE, PINS_PAGE, LOG] {
        stock.add_devices(page);
    }
    stock.log_calls(0x0072_3ffc, LOG);
    // The unit's semaphore, and two interrupt locks: take and give.
    for call in [0x0072_4b68, 0x0072_4c00, 0x0004_2574, 0x0004_257c, 0x0072_35d8, 0x0072_36b0] {
        stock.answer(call, 0);
    }
    stock.write_words(0x409c_2644, &[0, 0, 0, 0, u32::MAX, u32::MAX, u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
}

fn answer_fields(stock: &Stock) {
    // ldr r1, [pc, #4]; ldrb r0, [r1, r0]; bx lr
    stock.write_words(READ_FIELD, &[0xe59f_1004, 0xe7d1_0000, 0xe12f_ff1e, FIELDS]);
}

fn log_field_writes(stock: &Stock) {
    // ldr r3, [pc, #12]; str r0, [r3]; str r1, [r3]; mov r0, #0; bx lr
    stock.write_words(WRITE_FIELD, &[0xe59f_300c, 0xe583_0000, 0xe583_1000, 0xe3a0_0000, 0xe12f_ff1e, FIELD_WRITE]);
}

fn any_counter(random: &mut Random) -> Counter {
    const DAY: u32 = 86_400;
    loop {
        let day = random.below(18_628);
        let second = if random.one_in(3) { random.pick(&[0, 1, 59, 60, 3599, 3600, DAY - 1]) } else { random.below(DAY) };
        if let Some(counter) = Counter::new(day * DAY + second) {
            return counter;
        }
    }
}

fn date_check(random: &mut Random, stock: &Stock) -> Case {
    const YEAR_TO_SECOND: [u32; 6] = [46, 45, 44, 43, 42, 41];
    answer_fields(stock);
    let counter = any_counter(random);
    let bytes = counter.seconds().to_le_bytes();
    stock.write(FIELDS + SECONDS_FIELDS[0], &bytes);
    let run = || YEAR_TO_SECOND.iter().map(|&part| stock.call(0x006a_5ce8, &[part])).collect::<Result<Vec<u32>, _>>();
    Case { input: format!("{counter:?}"), owned: Ok(vec![DateTime::from(counter).fields().map(u32::from).to_vec()]), stock: run().map(|fields| vec![fields]) }
}

fn counter_check(random: &mut Random, stock: &Stock) -> Case {
    log_field_writes(stock);
    let date = DateTime::from(any_counter(random));
    stock.write(RESULT, &date.fields());
    let run = || {
        stock.take_writes();
        assert_eq!(stock.call(0x006a_5ed0, &[RESULT])?, 0, "stock knows the date");
        let writes = stock.take_writes();
        Ok(vec![writes.chunks(2).filter(|write| SECONDS_FIELDS.contains(&write[0].value)).map(|write| write[1].value).collect()])
    };
    Case { input: format!("{date:?}"), owned: Ok(vec![date.counter().seconds().to_le_bytes().map(u32::from).to_vec()]), stock: run() }
}

fn local_check(random: &mut Random, stock: &Stock) -> Case {
    const CURRENT: u32 = 0x409c_34b8;
    const DIRECTION: u32 = 0x409c_281c + 0x5b;
    const HOURS: u32 = 0x409c_281c + 0x28;
    const QUARTERS: u32 = 0x409c_281c + 0x20;
    let home = any_counter(random);
    let (hours, quarters, earlier) = (random.below(24) as u8, random.below(4) as u8, random.one_in(2));
    let difference = Difference::new(hours, quarters).unwrap();
    let local = if earlier { home.minus(difference) } else { home.plus(difference) };
    stock.write(CURRENT, &DateTime::from(home).fields());
    stock.write(DIRECTION, &[u8::from(earlier) << 7]);
    stock.write(HOURS, &[hours]);
    stock.write(QUARTERS, &[quarters << 6]);
    let run = || {
        stock.call(0x006b_1770, &[RESULT])?;
        Ok(vec![stock.bytes(RESULT, 6).into_iter().map(u32::from).collect()])
    };
    Case {
        input: format!("{:?} {difference:?} earlier {earlier}", DateTime::from(home)),
        owned: Ok(vec![DateTime::from(local).fields().map(u32::from).to_vec()]),
        stock: run(),
    }
}

fn start_check(random: &mut Random, stock: &Stock) -> Case {
    const BOOT_RECORD: u32 = 0x400a_0000;
    log_field_writes(stock);
    let status = random.below(256);
    let pins = random.pick(&[0, 1 << 2, 1 << 5, 1 << 2 | 1 << 5]) | random.below(u32::MAX) & !(1 << 2 | 1 << 5);
    stock.write_words(BOOT_RECORD, &[pins]);
    stock.write_words(BOOT_RECORD + 0xc0, &[status]);
    let owned = match start(Status(status as u8), BootPins(pins)) {
        Start::SetUpChip => 0,
        Start::Run => 1,
        Start::RunIfHeld => 2,
        Start::SwitchOff => 3,
    };
    let run = || {
        Ok(vec![vec![match stock.call(0x006a_5ff0, &[1])? {
            0 => 0,
            1 | 2 => 1,
            3 if pins & 1 << 2 == 0 => 2,
            _ => 3,
        }]])
    };
    Case { input: format!("status {status:#x} pins {pins:#x}"), owned: Ok(vec![vec![owned]]), stock: run() }
}

/// The settled switch after each scan of a bouncing one.
fn switch_check(random: &mut Random, stock: &Stock) -> Case {
    const ROW: u32 = 0x0082_8120 + 11 * 28;
    const SETTLED: u32 = RESULT + 0x15;
    const SAMPLE: u32 = RESULT + 0x16;
    // What a settled key sets off.
    for call in [0x006a_2d7c, 0x006a_0ff4, 0x006a_1250, 0x006a_13e4] {
        stock.answer(call, 0);
    }
    let steadiness = random.within(2, 8);
    let mut on = true;
    let scans: Vec<bool> = (0..60)
        .map(|_| {
            on ^= random.one_in(steadiness);
            on
        })
        .collect();
    let status = |on: bool| Status(0x12 | u8::from(!on));

    let (mut switch, mut settled) = (PowerSwitch::new(status(true)), Switch::On);
    let owned = scans.iter().map(|&on| {
        settled = switch.scan(true, || Ok::<_, ()>(status(on))).unwrap_or(settled);
        u32::from(settled == Switch::On)
    });
    let owned = Ok(vec![owned.collect()]);
    let run = || {
        let mut row = stock.bytes(ROW, 28);
        // Settled, sampled and previous: on. The count is full.
        let threshold = row[0x14];
        row[0x15..0x19].copy_from_slice(&[1, 1, 1, threshold]);
        stock.write(RESULT, &row);
        let mut after = Vec::new();
        for &on in &scans {
            stock.write(SAMPLE, &[on.into(), stock.bytes(SAMPLE, 1)[0]]);
            stock.call(0x006a_2fa8, &[RESULT])?;
            after.push(stock.bytes(SETTLED, 1)[0].into());
        }
        Ok(vec![after])
    };
    Case { input: format!("{scans:?}"), owned, stock: run() }
}

/// The owned side: registers that keep what is written, as on stock's.
struct Unit<'a> {
    stock: &'a Stock,
    writes: Vec<DeviceWrite>,
    now: Duration,
}

impl Port for Unit<'_> {
    fn read(&mut self, register: Register) -> u32 {
        self.writes.iter().rev().find(|write| write.address == register.0).map_or_else(|| self.stock.register(register.0), |write| write.value)
    }

    fn write(&mut self, register: Register, value: u32) {
        self.writes.push(DeviceWrite { address: register.0, value });
    }

    fn hold(&mut self, time: Duration) {
        self.writes.push(DeviceWrite { address: LOG, value: time.as_micros() as u32 });
    }

    fn now(&mut self) -> Duration {
        self.now += Duration::from_micros(1);
        self.now
    }
}

fn requests(writes: Vec<DeviceWrite>) -> Requests {
    writes.into_iter().map(|write| vec![write.address, write.value]).collect()
}

/// The unit's registers start at random, with the busy bit clear. The chip answers every read with `received`.
fn trace(random: &mut Random, stock: &Stock, received: u8, owned: impl FnOnce(&mut Chip<Unit>), run: impl FnOnce() -> Result<(), stock_compare::Fault>) -> Case {
    for offset in (0..0x20).step_by(4) {
        stock.set_register(register::CONTROL.0 + offset, random.below(u32::MAX));
    }
    stock.set_register(register::CONTROL.0, stock.register(register::CONTROL.0) & !1);
    stock.set_register(register::RECEIVE.0, received.into());
    let mut chip = Chip(Unit { stock, writes: Vec::new(), now: Duration::ZERO });
    owned(&mut chip);
    stock.take_writes();
    let stock_writes = run().map(|()| requests(stock.take_writes()));
    Case { input: format!("received {received:#x}"), owned: Ok(requests(chip.0.writes)), stock: stock_writes }
}

/// Status, then the counter: whether it runs, and two equal readings.
fn read_check(random: &mut Random, stock: &Stock) -> Case {
    const RUNNING: u32 = 13;
    let received = random.below(0x60) as u8 | 1;
    let run = || {
        for field in [POWER_FIELD, RUNNING].into_iter().chain(SECONDS_FIELDS).chain(SECONDS_FIELDS) {
            stock.call(READ_FIELD, &[field])?;
        }
        Ok(())
    };
    let owned = |chip: &mut Chip<Unit>| {
        assert_eq!(chip.status(), Ok(Status(received)));
        assert_eq!(chip.clock().unwrap().seconds(), u32::from_le_bytes([received; 4]));
    };
    trace(random, stock, received, owned, run)
}

fn set_check(random: &mut Random, stock: &Stock) -> Case {
    let counter = any_counter(random);
    stock.write(RESULT, &DateTime::from(counter).fields());
    let received = random.below(256) as u8;
    trace(random, stock, received, |chip| chip.set_clock(counter).unwrap(), || stock.call(0x006a_5ed0, &[RESULT]).map(drop))
}

fn acknowledge_check(random: &mut Random, stock: &Stock) -> Case {
    let received = random.below(256) as u8;
    trace(random, stock, received, |chip| chip.acknowledge_start().unwrap(), || stock.call(WRITE_FIELD, &[START_FIELD, 0, MASKED]).map(drop))
}

fn off_check(random: &mut Random, stock: &Stock) -> Case {
    let received = random.below(256) as u8;
    trace(random, stock, received, |chip| chip.announce_power_off().unwrap(), || stock.call(WRITE_FIELD, &[POWER_FIELD, 0xf0, WHOLE]).map(drop))
}

fn sound_check(random: &mut Random, stock: &Stock) -> Case {
    let (address, value) = (random.below(0x30) as u8, random.below(256) as u8);
    let register = SoundRegister::new(address).unwrap();
    let received = random.below(256) as u8;
    trace(random, stock, received, |chip| chip.write_sound(register, value).unwrap(), || stock.call(0x006e_7858, &[0x8000 | u32::from(address) << 8 | u32::from(value)]).map(drop))
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
