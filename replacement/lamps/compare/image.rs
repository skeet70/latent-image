//! `lamps-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: requests and timer ends on the image's lamps and on stock's.

use std::process::ExitCode;

use stock_compare::{Fault, PlacedCheck, Random, Requests, Stock};

type Case = stock_compare::Case<Fault>;

const CHECKS: [PlacedCheck<Fault>; 3] = [("frame", frame_check, 3000), ("lamps", |random, stock, owned| lamps_check(random, stock, owned, false), 4000), ("refused", |random, stock, owned| lamps_check(random, stock, owned, true), 1000)];

const PINS: u32 = 0xfff8_9000;
/// No device of the camera: calls are stored here.
const LOG: u32 = 0xfff7_0000;
const FREE: u32 = 0x7001_3000;
const TEMPERATURE: u32 = FREE;
const TEMPERATURE_VALUE: u32 = FREE + 0x40;
const RESULTS: u32 = FREE + 0x50;
/// By the low bits of the handle's address.
const ENDED: u32 = FREE + 0x100;
const CONFIGURATION: u32 = 0x7002_0000;
const CONFIGURATION_POINTER: u32 = 0x0096_ca50;
const FRONT: u32 = 0x0089_f780;
const STATE: u32 = 0x0091_6560;
const STATE_WORDS: usize = 49;

const INITIALIZE: u32 = 0x006a_4c20;
const STOP: u32 = 0x006a_4c94;
const START: u32 = 0x006a_4d84;

const RETURN: u32 = 0xe12f_ff1e;
const NO_ERROR: u32 = 0xe3a0_0000;

fn prepare(stock: &mut Stock) {
    for page in [PINS, LOG] {
        stock.add_devices(page);
    }
    stock.write_words(CONFIGURATION_POINTER, &[CONFIGURATION]);
    stock.answer(0x0072_3cb8, 1);
    // The interrupt mask: take and give.
    for call in [0x0004_2574, 0x0004_257c] {
        stock.answer(call, 0);
    }
    // ldr r3, [pc, #12]; str r0, [r3]; str r1, [r3, #4]
    stock.write_words(0x0072_6c74, &[0xe59f_300c, 0xe583_0000, 0xe583_1004, NO_ERROR, RETURN, LOG]);
    // The timer's start keeps the function under the handle's address, and the handle becomes 1:
    // ldr r12, [pc, #36]; str r0, [r12]; str r1, [r12, #4]; lsr r0, r3, #2; and r0, r0, #63; ldr r12, [pc, #20]
    // str r2, [r12, r0, lsl #2]; mov r0, #1; str r0, [r3]
    stock.write_words(
        0x0069_b328,
        &[0xe59f_c024, 0xe58c_0000, 0xe58c_1004, 0xe1a0_0123, 0xe200_003f, 0xe59f_c014, 0xe78c_2100, 0xe3a0_0001, 0xe583_0000, NO_ERROR, RETURN, LOG + 0x10, ENDED],
    );
    // ldr r3, [pc, #8]; str r0, [r3]
    for (entry, log) in [(0x0069_b7a4, 0x20), (0x0064_fcc0, 0x30)] {
        stock.write_words(entry, &[0xe59f_3008, 0xe583_0000, NO_ERROR, RETURN, LOG + log]);
    }
    // ldr r3, [pc, #20]; str r0, [r3]; mov r0, #7; str r0, [r1]; ldr r3, [pc, #8]; ldr r0, [r3]
    stock.write_words(0x0064_fbc4, &[0xe59f_3014, 0xe583_0000, 0xe3a0_0007, 0xe581_0000, 0xe59f_3008, 0xe593_0000, RETURN, LOG + 0x40, RESULTS]);
    // Handle, period, compare and mode.
    // ldr r3, [pc, #36]; str r0, [r3]; three of ldr r2, [r1, #n]; str r2, [r3, #n + 4]; ldr r3, [pc, #8]; ldr r0, [r3]
    stock.write_words(
        0x0065_0738,
        &[0xe59f_3024, 0xe583_0000, 0xe591_2000, 0xe583_2004, 0xe591_2004, 0xe583_2008, 0xe591_2008, 0xe583_200c, 0xe59f_3008, 0xe593_0000, RETURN, LOG + 0x50, RESULTS + 4],
    );
    // ldr r3, [pc, #12]; str r0, [r3]; ldr r3, [pc, #8]; ldr r0, [r3]
    stock.write_words(0x0065_2b90, &[0xe59f_300c, 0xe583_0000, 0xe59f_3008, 0xe593_0000, RETURN, LOG + 0x60, RESULTS + 8]);
    // ldr r3, [pc, #12]; ldr r2, [r3]; strb r2, [r0]; ldr r0, [r3, #4]
    stock.write_words(TEMPERATURE, &[0xe59f_300c, 0xe593_2000, 0xe5c0_2000, 0xe593_0004, RETURN, TEMPERATURE_VALUE]);
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Start([u32; 4]),
    Stop(u32),
    End(usize),
}

const ROWS: [u32; 13] = [0, 1, 1, 1, 1, 1, 2, 5, 7, 10, 11, 13, 16];
const PIN_15_1: u32 = 16;

fn step(random: &mut Random, refused: bool) -> Step {
    let row = if refused { random.below(20) } else { random.pick(&ROWS) };
    match random.below(6) {
        0 => Step::Stop(row),
        1 | 2 => Step::End(random.below(2) as usize),
        _ => {
            let look = random.below(if refused { 6 } else { 4 });
            // Stock's timer for pin 15.1 changes another light, so that light only gets steady requests here.
            let [lit, dark] = [(); 2].map(|()| random.pick(&[0, 1, 100, 250, 250, 0x7fff_ffff]));
            Step::Start([row, look, lit, if row == PIN_15_1 { 0 } else { dark }])
        }
    }
}

/// The handles' words of the status lamp and the front light.
fn handles(machine: Machine) -> [u32; 2] {
    match machine {
        Machine::Stock => [STATE + 8, STATE + 28 + 8],
        Machine::Owned => [STATE + 4, STATE + 8],
    }
}

#[derive(Clone, Copy)]
enum Machine {
    Stock,
    Owned,
}

fn run(side: Machine, machine: &Stock, steps: &[Step]) -> Result<Requests, Fault> {
    machine.take_writes();
    let mut seen = vec![vec![machine.call(INITIALIZE, &[])?, machine.call(INITIALIZE, &[])?]];
    for &step in steps {
        let answer = match step {
            Step::Start(request) => machine.call(START, &request)?,
            Step::Stop(row) => machine.call(STOP, &[row])?,
            Step::End(channel) => {
                let handle = handles(side)[channel];
                if machine.words(handle, 1)[0] != 0 {
                    machine.call(machine.words(ENDED + (handle >> 2 & 0x3f) * 4, 1)[0], &[])?;
                }
                0
            }
        };
        seen.push(vec![answer]);
        seen.extend(machine.take_writes().into_iter().map(|write| vec![write.address, write.value]));
        seen.push(machine.words(FRONT, 1));
    }
    Ok(seen)
}

fn lamps_check(random: &mut Random, stock: &Stock, owned: &Stock, refused: bool) -> Case {
    let configuration: Vec<u8> = (0..0x40).map(|_| if random.one_in(4) { random.pick(&[0, 1, 0xff]) } else { random.below(256) as u8 }).collect();
    let results = [(); 3].map(|()| if random.one_in(8) { 0xffff_ff01 } else { 0 });
    let temperature = [random.below(256), u32::from(!random.one_in(6))];
    let reader = if random.one_in(8) { 0 } else { TEMPERATURE };
    let pins = random.below(0x1_0000);
    let steps: Vec<Step> = (0..random.within(1, 24)).map(|_| step(random, refused)).collect();
    for machine in [stock, owned] {
        machine.write(CONFIGURATION + 0x288, &configuration);
        machine.write_words(RESULTS, &results);
        machine.write_words(TEMPERATURE_VALUE, &temperature);
        machine.write_words(FRONT, &[0, 0, 0, reader, 0]);
        machine.write_words(STATE, &[0; STATE_WORDS]);
        machine.set_register(PINS + 0x3c0, pins);
    }
    Case { input: format!("{steps:?}"), owned: run(Machine::Owned, owned, &steps), stock: run(Machine::Stock, stock, &steps) }
}

/// Beside a frame the status lamp's pins get no store. Otherwise the lamps work as stock's.
fn frame_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    const WITNESS: u32 = 0x40b2_0600;
    const OWNER: u32 = WITNESS + 0x34;
    const PHASE: u32 = WITNESS + 0x20;
    const MAGIC: u32 = u32::from_le_bytes(*b"WTN1");
    let (magic, owner, phase) = (if random.one_in(5) { 0 } else { MAGIC }, random.pick(&[0, 0, 1, 2]), random.below(6));
    let frame = magic == MAGIC && (owner != 0 || [0, 2, 4].contains(&phase));
    owned.write_words(WITNESS, &[magic]);
    owned.write_words(OWNER, &[owner]);
    owned.write_words(PHASE, &[phase]);
    let mut case = lamps_check(random, stock, owned, false);
    owned.write_words(WITNESS, &[0]);
    if frame {
        const STATUS_PINS: u32 = 5 << 16;
        let stores = |side: &Requests| side.iter().filter(|seen| seen[0] == PINS + 0x3c0 && seen[1] & STATUS_PINS != 0).count() as u32;
        case = Case { input: case.input, owned: case.owned.map(|side| vec![vec![stores(&side)]]), stock: case.stock.map(|_| vec![vec![0]]) };
    }
    Case { input: format!("magic {magic:#x} owner {owner} phase {phase} {}", case.input), ..case }
}

fn main() -> ExitCode {
    stock_compare::run_placed(&CHECKS, prepare)
}
