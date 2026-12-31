//! The cases of the pulse unit at `0xfffa9000` and of the periodic timers at `0xfff91000`, two blocks of one link.
use super::*;

const UNIT: &[(u32, u32)] = &[(0x64_fbc4, 0x65_1400), (0x65_2b90, 0x65_2ce0), (0x65_4cc4, 0x65_5084), (0x65_5b28, 0x65_6788)];
const REFUSED_COUNT: u32 = 0x65_0734;
/// Stock's log of a handle that is refused.
const LOG: u32 = 0x72_6c74;
/// Stock keeps interrupts of its own core out of a register's change; the unit takes the cross-core section.
const MASK: [u32; 2] = [0x4_2574, 0x4_257c];
/// The unit counts every answer but 0.
fn counts(result: u32) -> u32 { (result != 0).into() }

const ACQUIRE: u32 = 0x64_fbc4;
const RELEASE: u32 = 0x64_fcc0;
const INTERVAL: u32 = 0x64_fd68;
const TRAIN: u32 = 0x65_0738;
const WAVE: u32 = 0x65_4cc4;
const STOP: u32 = 0x65_2b90;
pub(super) const PULSES: Block = Block {
    unit: UNIT,
    registers: 0xfffa_9000,
    size: 0x1000,
    state: &[(0x95_5a00, 0xc4), (REFUSED_COUNT, 4)],
    record: None,
    calls: &[],
    reply: entered,
    counts: Some(counts),
    silent: &[LOG, MASK[0], MASK[1]],
    memory: &[],
    // Stock's owners and the owned unit's, as the image loads them.
    held: &[(0x95_5a00, &[0; 49])],
    start_up: 0,
    open: ACQUIRE,
    start: 0,
    without_result: &[],
    answers_alone: &[],
    reports_and_goes_on: &[],
    routes: &[],
    reads_less: &[],
    stops_halfway: &[INTERVAL, TRAIN, WAVE],
    one_writer: |_| false,
    shown: |_| u32::MAX,
    stored: |_, _, _| {},
    settle: |_, _| {},
    resting: &[],
    pending: |_, _| {},
    telemetry: REFUSED_COUNT,
    tables: true,
    scenarios: pulses,
    different: other_pulses,
    leftovers: (|_| Ok(Vec::new()), &[]),
};

const FIRST_USE: [usize; 12] = [5, 4, 2, 7, 1, 8, 9, 0, 14, 3, 37, 39];
const FAIL: Answers = Answers { attach: false, detach: false, ..PROMPT };
fn acquire(entry: u32, number: u32) -> Step { Step::Call(entry, vec![Argument::Word(number), Argument::Block(vec![0x5a5a_5a5a])]) }
fn of(entry: u32, number: usize) -> Step { Step::Call(entry, vec![Argument::Handle(number)]) }
fn asked(entry: u32, number: usize, words: &[u32]) -> Step { Step::Call(entry, vec![Argument::Handle(number), Argument::Block(words.to_vec())]) }
/// Counts of milliseconds, microseconds and nanoseconds around the limits of the four dividers, and others.
fn times(unit: u32) -> Vec<u32> {
    let one = [1_000_000, 1_000, 1][unit.min(2) as usize];
    let limits = [2_730_624u32, 21_844_999, 87_379_999, 349_519_999];
    let mut times: Vec<u32> = limits.iter().flat_map(|limit| [limit / one, limit / one + 1, (limit / one).wrapping_sub(1), limit / one / 2, limit / one / 3]).collect();
    times.extend([0, 1, 2, 3, 41, 42, 43, 125, 126, 333, 334, 1_333, 5_333, 5_334, 40_000, 0x7fff_ffff, u32::MAX]);
    times
}
fn pulses() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x7a11_0c5e_33d9_4b17);
    let mut all = Vec::new();
    // Every use on a free block and on a taken one.
    let mut steps = Vec::new();
    for number in (0..=41).chain([0x100, u32::MAX]) {
        steps.extend([acquire(ACQUIRE, number), acquire(ACQUIRE, number)]);
        let number = number.min(40) as usize;
        steps.extend([asked(TRAIN, number, &[9, 5, 1, 0, 0]), of(STOP, number), of(RELEASE, number), of(RELEASE, number)]);
    }
    for number in 0..=40 { steps.push(acquire(ACQUIRE, number)); }
    for unknown in [0, 1, u32::MAX] { for entry in [RELEASE, STOP] { steps.push(call(entry, &[unknown])); } steps.push(Step::Call(INTERVAL, vec![Argument::Word(unknown), Argument::Block(vec![1, 1, 0, 0, 0, 0, 0])])); }
    all.push(steps);
    // Every time.
    for (seed, number) in FIRST_USE.into_iter().enumerate() {
        let mut steps = vec![acquire(ACQUIRE, number as u32)];
        for unit in 0..4 {
            for (at, time) in times(unit).into_iter().enumerate() {
                steps.push(Step::Registers([0, u32::MAX, (seed * 100 + at + 2) as u32][at % 3]));
                let repeats = dice.of(&[0, 1, 0, 1, 2]);
                steps.extend([asked(INTERVAL, number, &[time, unit, repeats, 0, 0, 0x6d, dice.of(&[0, CALLBACKS[0]])]), of(STOP, number)]);
                let edge = dice.of(&[time, time / 2, time / 3, 0, time.wrapping_add(1), u32::MAX]);
                steps.extend([asked(TRAIN, number, &[time, edge, unit, 0, 0]), of(STOP, number)]);
            }
        }
        for divider in 0..4 {
            for counts in [0, 1, 2, 0x7fff, 0xffff] { steps.extend([Step::Registers(dice.word()), asked(WAVE, number, &[0xe800 | divider, 0, 0, 0, counts << 16 | counts, 1, 0x71, dice.of(&[0, CALLBACKS[1]])]), of(STOP, number)]); }
        }
        all.push(steps);
    }
    // The channels beside each other, refused interrupts, and what an owner leaves to the next.
    for _ in 0..24 {
        let mut steps = Vec::new();
        for _ in 0..400 {
            let number = dice.of(&FIRST_USE);
            steps.push(match dice.below(12) {
                0..=2 => acquire(ACQUIRE, number as u32),
                3 if dice.once_in(2) => of(RELEASE, number),
                4 | 5 => asked(INTERVAL, number, &[dice.below(40_000) as u32, 1, dice.below(2) as u32, 0, 0, dice.word() & 0x7f, dice.of(&[0, CALLBACKS[0]])]),
                6 => asked(TRAIN, number, &[1_000, dice.below(1_000) as u32, dice.below(3) as u32, 0, 0]),
                7 => asked(WAVE, number, &[0xe801, 0, 0, 0, 0x33_0033, 1, dice.word() & 0x7f, dice.of(&[0, CALLBACKS[2]])]),
                8 => Step::Device(dice.of(&[PROMPT, PROMPT, FAIL])),
                _ => of(STOP, number),
            });
        }
        all.push(steps);
    }
    all
}
/// What no caller of stock asks for: an inverted output, a group of channels, a wave of another form.
fn other_pulses(guest: &mut Guest) -> Result<()> {
    let refused = [
        (INTERVAL, vec![100, 1, 0, 1, 0, 0x6d, 0]), (INTERVAL, vec![100, 1, 0, 0, 1, 0x6d, 0]), (TRAIN, vec![100, 50, 1, 1, 0]), (TRAIN, vec![100, 50, 1, 0, 1]),
        (WAVE, vec![0xe800, 1, 0, 0, 0x5_0005, 1, 0, 0]), (WAVE, vec![0xe800, 0, 1, 0, 0x5_0005, 1, 0, 0]), (WAVE, vec![0xe800, 0, 0, 1, 0x5_0005, 1, 0, 0]),
        (WAVE, vec![0xe800, 0, 0, 0, 0x5_0006, 1, 0, 0]), (WAVE, vec![0xe800, 0, 0, 0, 0x5_0005, 2, 0, 0]), (WAVE, vec![0x8800, 0, 0, 0, 0x5_0005, 1, 0, 0]), (WAVE, vec![0xe804, 0, 0, 0, 0x5_0005, 1, 0, 0]),
    ];
    let mut steps = vec![acquire(ACQUIRE, 1)];
    steps.extend(refused.iter().map(|(entry, words)| asked(*entry, 1, words)));
    let results = vec![(REFUSED, vec![]); refused.len()];
    expect(guest, "requests of no caller", steps, &results, [results.len() as u32, 0])?;
    let start = |number: usize| asked(INTERVAL, number, &[100, 1, 0, 0, 0, 0x6d, CALLBACKS[0]]);
    given_away(guest, 0x95_5a00, STOP, [(5, 0), (1, 4), (39, 11)], |number| acquire(ACQUIRE, number as u32), start, |channel| vec![(0, 0x1_0000 << channel)])
}
/// A channel that its owner stops on one core while the other core releases it for him, and gives it to another who starts it.
/// Stock marks the channel as at rest then, so its new owner could not stop it. Nothing else may change either.
fn given_away(guest: &mut Guest, handles: u32, stop: u32, numbers: [(usize, usize); 3], acquired: impl Fn(usize) -> Step, started: impl Fn(usize) -> Step, halt: impl Fn(usize) -> Vec<(u32, u32)>) -> Result<()> {
    const NEW: u32 = 0x7700;
    const LOW: usize = 0x2000;
    // Its last effect is the interrupt's detachment.
    let halted = |seen: &Seen, channel: usize| seen.effects.split_last().is_some_and(|(_, before)| before == stores(&halt(channel)));
    for (given, channel) in numbers {
        for new in [0, NEW] {
            let name = format!("channel {channel}, given to {new:#x} while it stops");
            let steps = numbers.iter().flat_map(|(number, _)| [acquired(*number), started(*number)]).collect();
            begun(guest, steps)?;
            let low = vec![0x5a5a_5a5a; LOW / 4];
            put(&*guest.cpu, 0, &low)?;
            put(&*guest.cpu, OTHER_CORE, &[handles + 4 * channel as u32, new])?;
            let seen = guest.run(&of(stop, given))?;
            if seen.result != 0 || !halted(&seen, channel) { return Err(format!("{name}: {seen:x?}")); }
            if words(&*guest.cpu, 0, LOW)? != low { return Err(format!("{name}: other memory changed")); }
            let stopped = guest.run(&call(stop, &[NEW]))?;
            let expected = if new == NEW { (0, stores(&halt(channel))) } else { (-20i32 as u32, vec![]) };
            if (stopped.result, stopped.effects) != expected { return Err(format!("{name}: the new owner's stop, {:x}", stopped.result)); }
            for (number, other) in numbers.iter().filter(|(number, _)| *number != given) {
                let seen = guest.run(&of(stop, *number))?;
                if seen.result != 0 || !halted(&seen, *other) { return Err(format!("{name}: channel {other} beside it, {seen:x?}")); }
            }
        }
    }
    Ok(())
}

const PERIODIC_ACQUIRE: u32 = 0x65_5b28;
const PERIODIC_RELEASE: u32 = 0x65_5c24;
const PERIODIC_START: u32 = 0x65_5ccc;
const PERIODIC_STOP: u32 = 0x65_5fe8;
/// In the unit's state, behind what each interrupt does.
const PERIODIC_HANDLES: u32 = 0x94_447c;
const INTERRUPTS: [u32; 4] = [0x65_6128, 0x65_6178, 0x65_61c8, 0x65_6218];
pub(super) const PERIODIC: Block = Block {
    registers: TIMER,
    state: &[(0x94_446c, 0x60), (REFUSED_COUNT, 4)],
    held: &[(0x94_446c, &[0; 24])],
    open: PERIODIC_ACQUIRE,
    without_result: &INTERRUPTS,
    stops_halfway: &[PERIODIC_START],
    scenarios: periodic,
    different: untold,
    ..PULSES
};
fn periods(unit: u32) -> Vec<u32> {
    let limits: &[u32] = match unit {
        0 => &[0x5_7619, 0xa_ec33, 0x15_d867, 0x2b_b0cf, 0x57_619e, 0xae_c33d, 0x15d_867b, 0x2bb_0cf7],
        1 => &[0x1555_5554, 0x2aaa_aaaa, 0x5555_5554, 0xaaaa_aaa9],
        _ => &[0x1555_5555],
    };
    let mut periods: Vec<u32> = limits.iter().flat_map(|limit| [limit - 1, *limit, limit + 1, limit + 2, limit / 3]).collect();
    periods.extend([0, 1, 2, 3, 9, 10, 83, 84, 999, 2_500, 0x7fff_ffff, u32::MAX]);
    periods
}
fn periodic() -> Vec<Vec<Step>> {
    let mut dice = Dice(0x1d5c_9e07_b3a4_6f21);
    let mut all = Vec::new();
    let mut steps = Vec::new();
    for number in (0..=4).chain([0x100, u32::MAX]) { steps.extend([acquire(PERIODIC_ACQUIRE, number), acquire(PERIODIC_ACQUIRE, number)]); }
    for unknown in [0, 1, u32::MAX] { for entry in [PERIODIC_RELEASE, PERIODIC_STOP] { steps.push(call(entry, &[unknown])); } }
    for number in 0..4 { steps.extend([of(PERIODIC_STOP, number), of(PERIODIC_RELEASE, number), of(PERIODIC_RELEASE, number)]); }
    all.push(steps);
    for number in 0..4 {
        let mut steps = vec![acquire(PERIODIC_ACQUIRE, number as u32)];
        for unit in 0..4 {
            for period in periods(unit) {
                let callback = dice.of(&[0, CALLBACKS[0], CALLBACKS[1]]);
                steps.push(asked(PERIODIC_START, number, &[period, unit, dice.of(&[0, 1, 5]), callback]));
                steps.push(of(PERIODIC_STOP, number));
            }
        }
        all.push(steps);
    }
    for _ in 0..24 {
        // Every timer has told an owner once before its interrupt comes.
        let mut steps = Vec::new();
        for number in 0..4 { steps.extend([acquire(PERIODIC_ACQUIRE, number as u32), asked(PERIODIC_START, number, &[10, 0, dice.below(2) as u32, CALLBACKS[2]]), call(INTERRUPTS[number], &[])]); }
        for _ in 0..400 {
            let number = dice.below(4);
            steps.push(match dice.below(12) {
                0..=2 => acquire(PERIODIC_ACQUIRE, number as u32),
                3 if dice.once_in(2) => of(PERIODIC_RELEASE, number),
                4..=6 => asked(PERIODIC_START, number, &[dice.below(5_000) as u32, dice.below(2) as u32, dice.below(3) as u32, dice.of(&[0, CALLBACKS[0], CALLBACKS[1], CALLBACKS[2]])]),
                7 | 8 => call(INTERRUPTS[number], &[]),
                9 => Step::Device(dice.of(&[PROMPT, PROMPT, FAIL])),
                _ => of(PERIODIC_STOP, number),
            });
        }
        all.push(steps);
    }
    all
}
/// Stock jumps to address 0 there.
fn untold(guest: &mut Guest) -> Result<()> {
    expect(guest, "an interrupt without an owner to tell", INTERRUPTS.map(|entry| call(entry, &[])).into(), &[0; 4].map(|result| (result, vec![])), [0, 0])?;
    let start = |number: usize| asked(PERIODIC_START, number, &[10, 0, 1, CALLBACKS[0]]);
    given_away(guest, PERIODIC_HANDLES, PERIODIC_STOP, [(1, 1), (2, 2), (3, 3)], |number| acquire(PERIODIC_ACQUIRE, number as u32), start, |timer| vec![(0x10 * timer as u32 + 8, 0), (0x10 * timer as u32 + 4, 0)])
}
