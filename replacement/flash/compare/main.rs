//! `flash-compare MEMORY SEED [CHECK=COUNT ...]`: stock's pulse length and timer counts and the owned ones, on the same table.

use std::process::ExitCode;

use stock_compare::{Check, Random, Requests, Stock};
use xm1_flash::light::{Light, PulseTable, POINTS};

type Case = stock_compare::Case<String>;

const CHECKS: [Check<String>; 2] = [("length", length_check, 100_000), ("count", count_check, 20_000)];

const READ_ITEM: u32 = 0x0069_f8fc;
/// Free memory: the configuration, one byte an item.
const ITEMS: u32 = 0x7001_0000;
const ENTRY: u32 = 0x7000_0000;
const REQUEST: u32 = 0x7000_1000;

const TABLES: [u32; 2] = [0x13bc, 0x1447];

/// Between the choice of the table and the store of the length, in the calculation at `0xfafecc`.
const LOOK_UP: u32 = 0x00fb_0788;
const LOOKED_UP: u32 = 0x00fb_09c4;

const PROGRAM_PULSE: u32 = 0x0074_39a0;
const PROGRAM_TIMER: u32 = 0x0065_4cc4;
const PULSE: u32 = 0x23;
const PULSE_STATE: u32 = 0x0095_5bec + PULSE * 12 + 8;
const TAKEN: u32 = 2;
const NANOSECONDS: u32 = 2;

fn prepare(stock: &mut Stock) {
    // ldr r1, [pc, #4]; ldrb r0, [r1, r0]; bx lr
    stock.write_words(READ_ITEM, &[0xe59f_1004, 0xe7d1_0000, 0xe12f_ff1e, ITEMS]);
    // push {r4-r11, lr}; mov r11, sp; sub sp, sp, #0x200; mov r5, r0; mov r6, r0; mov r8, r1; ldr pc, [pc, #-4]
    stock.write_words(ENTRY, &[0xe92d_4ff0, 0xe1a0_b00d, 0xe24d_dc02, 0xe1a0_5000, 0xe1a0_6000, 0xe1a0_8001, 0xe51f_f004, LOOK_UP]);
    // mov r0, r5; mov sp, r11; pop {r4-r11, pc}
    stock.write_words(LOOKED_UP, &[0xe1a0_0005, 0xe1a0_d00b, 0xe8bd_8ff0]);
    stock.keep_request(PROGRAM_TIMER, REQUEST);
}

fn random_table(random: &mut Random) -> [u8; POINTS * 3] {
    let mut bytes = [0; POINTS * 3];
    let most = if random.one_in(4) { 1 << 24 } else { 500_001 };
    let mut point = random.within(1, most);
    for bytes in bytes.chunks_exact_mut(3) {
        bytes.copy_from_slice(&point.to_le_bytes()[..3]);
        if !random.one_in(4) {
            point = random.within(1, point + 1);
        }
    }
    bytes
}

fn random_light(random: &mut Random) -> Light {
    let edge = if random.one_in(4) { 32_768 } else { 1400 };
    Light((random.below(2 * edge) as i32 - edge as i32) as i16)
}

fn length_check(random: &mut Random, stock: &Stock) -> Case {
    let (table, light, choice) = (random_table(random), random_light(random), random.below(2));
    stock.write(ITEMS + TABLES[choice as usize], &table);
    let owned = PulseTable::read(&table).map(|table| vec![vec![table.length(light).nanoseconds()]]).map_err(|error| format!("{error:?}"));
    let stock = stock.call(ENTRY, &[(i32::from(light.0) * 10) as u32, choice]).map(|length| vec![vec![length]]);
    Case { input: format!("{light:?} table {choice} {table:?}"), owned, stock }
}

fn count_check(random: &mut Random, stock: &Stock) -> Case {
    let (table, light) = (random_table(random), random_light(random));
    let table = PulseTable::read(&table).expect("a falling table");
    let length = table.length(light);
    let count = length.count();
    let owned: Requests = vec![vec![count.divider as u32, count.counts.into(), count.counts.into()]];
    stock.write_words(PULSE_STATE, &[TAKEN]);
    let answer = stock.call(PROGRAM_PULSE, &[PULSE, length.nanoseconds(), NANOSECONDS, 0]).map(|_| {
        let (divider, counts) = (stock.words(REQUEST, 1)[0] & 7, stock.halves(REQUEST + 16, 2));
        vec![vec![divider, counts[0].into(), counts[1].into()]]
    });
    Case { input: format!("{length:?}"), owned: Ok(owned), stock: answer }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
