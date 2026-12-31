//! `clock-chip-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: the image's entries and stock's, on the same input.

#[allow(dead_code)]
mod link;

use std::process::ExitCode;

use stock_compare::{Fault, PlacedCheck, Random, Requests, Stock};

type Case = stock_compare::Case<Fault>;

const CHECKS: [PlacedCheck<Fault>; 11] = [
    ("field", field_check, 5000),
    ("write", write_check, 3000),
    ("refused", refused_check, 2000),
    ("silent", silent_check, 200),
    ("kind", kind_check, 20_000),
    ("date", date_check, 20_000),
    ("set", set_check, 3000),
    // Of the link that sets the clock, instead of `set`.
    ("clock", clock_check, 0),
    ("off", off_check, 500),
    ("ports", ports_check, 500),
    ("answers", answers_check, 200),
];

const PINS: u32 = 0xfff8_9000;
const POWER_PAGE: u32 = 0xfff8_8000;
const TICK_PAGE: u32 = 0xfff9_1000;
const POWER: u32 = POWER_PAGE + 0x84;
const RELOAD: u32 = TICK_PAGE + 4;

const RESULT: u32 = 0x7001_1000;
const CONFIGURATION: u32 = 0x7002_0000;
const CONFIGURATION_POINTER: u32 = 0x0096_ca50;
const BOOT_RECORD: u32 = 0x400a_0000;

const READ: u32 = 0x006a_5920;
const WRITE: u32 = 0x006a_59b8;
const KIND: u32 = 0x006a_5ff0;

/// Field, value, and 1 to keep the register's other bits.
const POWER_WRITES: [[u32; 3]; 9] = [[0, 2, 0], [1, 2, 0], [2, 0xf0, 0], [3, 0xe, 0], [4, 2, 0], [34, 0, 0], [7, 0, 1], [5, 0xf0, 0], [5, 0xf4, 0]];

fn prepare(stock: &mut Stock) {
    for page in [PINS, POWER_PAGE, TICK_PAGE] {
        stock.add_devices(page);
    }
    link::prepare(stock);
    stock.set_register(RELOAD, 1000);
    // The interrupt mask: take and give.
    for call in [0x0004_2574, 0x0004_257c] {
        stock.answer(call, 0);
    }
    stock.write_words(CONFIGURATION_POINTER, &[CONFIGURATION]);
    // The unit's state, as a start clears it.
    stock.write_words(0x0089_f814, &[0; 7]);
}

fn chip(random: &mut Random, machines: [&Stock; 2]) {
    let mut registers = [0; 128];
    registers.fill_with(|| random.below(256) as u8);
    for machine in machines {
        link::set_registers(machine, &registers);
        machine.take_writes();
    }
}

/// An answer, everything written to devices, and the chip's registers.
fn observed(machine: &Stock, answer: Result<u32, Fault>) -> Result<Requests, Fault> {
    answer.map(|answer| {
        let writes = machine.take_writes().into_iter().map(|write| vec![write.address, write.value]);
        [vec![vec![answer]], writes.collect(), vec![link::registers(machine)]].concat()
    })
}

fn both(input: String, stock: &Stock, owned: &Stock, run: impl Fn(&Stock) -> Result<u32, Fault>) -> Case {
    Case { input, owned: observed(owned, run(owned)), stock: observed(stock, run(stock)) }
}

fn field_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    chip(random, [stock, owned]);
    let field = random.within(5, 40);
    both(format!("field {field}"), stock, owned, |machine| machine.call(READ, &[field]))
}

fn write_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    chip(random, [stock, owned]);
    let write = random.pick(&POWER_WRITES);
    both(format!("write {write:?}"), stock, owned, |machine| machine.call(WRITE, &write))
}

/// Stock would make the write.
fn refused_check(random: &mut Random, _: &Stock, owned: &Stock) -> Case {
    chip(random, [owned, owned]);
    let write = loop {
        let write = [random.below(35), random.pick(&[0, 1, 2, 0xe, 0xf0, 0xf4, 0xff]), random.below(2)];
        if !POWER_WRITES.contains(&write) {
            break write;
        }
    };
    let nothing = Ok(vec![vec![0], link::registers(owned)]);
    Case { input: format!("write {write:?}"), owned: observed(owned, owned.call(WRITE, &write)), stock: nothing }
}

/// Stock would wait for ever.
fn silent_check(random: &mut Random, _: &Stock, owned: &Stock) -> Case {
    chip(random, [owned, owned]);
    let field = random.within(5, 16);
    link::answer(owned, false);
    let answer = owned.call(READ, &[field]);
    link::answer(owned, true);
    let writes = owned.take_writes();
    let closed = writes.last().map(|write| write.address) == Some(link::LOG + 0x20);
    Case { input: format!("field {field}"), owned: answer.map(|answer| vec![vec![answer, closed.into()]]), stock: Ok(vec![vec![0, 1]]) }
}

fn kind_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    chip(random, [stock, owned]);
    let (status, pins, again) = (random.below(256), random.below(u32::MAX), random.below(2));
    for machine in [stock, owned] {
        machine.write_words(BOOT_RECORD, &[pins]);
        machine.write_words(BOOT_RECORD + 0xc0, &[status]);
    }
    let mut case = both(format!("status {status:#x} pins {pins:#x} again {again}"), stock, owned, |machine| machine.call(KIND, &[again]));
    // The start-up journal reads the status from the driver's state.
    for (requests, machine) in [(&mut case.owned, owned), (&mut case.stock, stock)] {
        if let Ok(requests) = requests {
            requests.push(machine.words(0x0089_f824, 1));
        }
    }
    case
}

/// Through stock's calendar, which takes its default for a year after 2050 and keeps the old date for other faults.
fn date_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    const STARTED: u32 = 0x0096_b588;
    const CURRENT: u32 = 0x409c_34b8;
    const LAST: u32 = 0x601e_1fff;
    chip(random, [stock, owned]);
    let seconds = if random.one_in(5) { LAST.saturating_add(random.below(0x4000_0000)) } else { random.below(LAST) };
    let mut registers: Vec<u8> = link::registers(stock).into_iter().flat_map(u32::to_le_bytes).collect();
    registers[0x41..0x45].copy_from_slice(&seconds.to_le_bytes());
    let case = both(format!("{seconds} s"), stock, owned, |machine| {
        link::set_registers(machine, registers[..].try_into().unwrap());
        machine.write_words(STARTED, &[1]);
        let answer = machine.call(0x006b_1178, &[])?;
        machine.write(RESULT, &machine.bytes(CURRENT, 6));
        // The number of transfers is not compared: only the first and the last.
        let _ = machine.take_writes();
        Ok(answer)
    });
    let date = |machine: &Stock| machine.bytes(CURRENT, 6).into_iter().map(u32::from).collect::<Vec<_>>();
    let with = |side: Result<Requests, Fault>, machine: &Stock| side.map(|side| [side, vec![date(machine)]].concat());
    Case { input: case.input, owned: with(case.owned, owned), stock: with(case.stock, stock) }
}

/// Stock's own guard is not in this memory, so stock writes the clock. The owned side writes nothing and answers alike.
fn set_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    chip(random, [stock, owned]);
    let date = [random.below(51), random.below(14), random.below(33), random.below(24), random.below(60), random.below(60)].map(|part| part as u8);
    let before = link::registers(owned);
    let answers = [stock, owned].map(|machine| {
        machine.write(RESULT, &date);
        machine.call(0x006a_5ed0, &[RESULT])
    });
    let [stock_answer, owned_answer] = answers;
    stock.take_writes();
    let untouched = owned.take_writes().is_empty() && link::registers(owned) == before;
    Case { input: format!("{date:?}"), owned: owned_answer.map(|answer| vec![vec![answer, untouched.into()]]), stock: stock_answer.map(|answer| vec![vec![answer, 1]]) }
}

fn clock_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    chip(random, [stock, owned]);
    let date = [random.below(51), random.below(14), random.below(33), random.below(24), random.below(60), random.below(60)].map(|part| part as u8);
    both(format!("{date:?}"), stock, owned, |machine| {
        machine.write(RESULT, &date);
        machine.call(0x006a_5ed0, &[RESULT])
    })
}

/// The sleep's announcement, the switch-off's, then the ports and the power hold.
fn off_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    chip(random, [stock, owned]);
    let power = random.below(u32::MAX);
    for machine in [stock, owned] {
        machine.set_register(POWER, power);
    }
    both(format!("power {power:#x}"), stock, owned, |machine| {
        machine.call(0x006a_5be8, &[])?;
        machine.call(0x006a_5c08, &[])?;
        machine.call(0x0065_68ec, &[]).map(|_| 0)
    })
}

fn ports_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let bytes: Vec<u8> = (0..72).map(|_| random.below(256) as u8).collect();
    for machine in [stock, owned] {
        machine.write(CONFIGURATION + 0x9b00, &bytes);
        machine.take_writes();
    }
    both(format!("{bytes:x?}"), stock, owned, |machine| machine.call(0x0065_6788, &[]).map(|_| 0))
}

/// The entries that do nothing, and the two flags of the two-wire bus.
fn answers_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let (entry, argument) = (random.pick(&[0x34, 0x4c, 0x64, 0x7c, 0x94, 0xac, 0xdc, 0x10c, 0x124]), random.below(u32::MAX));
    let (signal, wait) = random.pick(&[(0x006a_602c, 0x006a_60b4), (0x006a_6050, 0x006a_6074)]);
    both(format!("{entry:#x}"), stock, owned, |machine| {
        machine.call(signal, &[])?;
        machine.call(wait, &[])?;
        machine.call(0x006a_5600 + entry, &[argument])
    })
}

fn main() -> ExitCode {
    stock_compare::run_placed(&CHECKS, prepare)
}
