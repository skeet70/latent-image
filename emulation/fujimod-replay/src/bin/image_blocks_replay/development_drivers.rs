//! The cases of development's register drivers: every entry over what stock takes, on registers that hold anything, and each
//! value that stock stops at.
use super::*;

const MODE: u32 = 0x67_48a8;
const OFFSETS: u32 = 0x67_4978;
const BOUNDS: u32 = 0x67_4a4c;
const PLANES: u32 = 0x67_4d8c;
const COLOURS: u32 = 0x67_50c4;
const TABLES: u32 = 0x67_57c8;
const EXTRA: u32 = 0x67_5cbc;
const PADDING: u32 = 0x67_5cf0;
const PRIMARY: u32 = 0x68_8f58;
const FIRST: u32 = 0x68_b858;
const SECOND: u32 = 0x68_bab0;
const THIRD: u32 = 0x68_bd4c;
const COMMIT: u32 = 0x68_be84;
/// The switches with one value, then those with two.
const SINGLE: [u32; 8] = [0x68_8ff0, 0x68_9048, 0x68_90a0, 0x68_90f8, 0x68_9240, 0x68_b750, 0x68_b7a8, 0x68_b800];
const DOUBLE: [u32; 2] = [0x68_9150, 0x68_91c8];
const PRIMARY_FILTER: u32 = 0x68_9298;
const SECOND_FILTER: u32 = 0x68_93f4;
const THIRD_FILTER: u32 = 0x68_949c;
const FOURTH_FILTER: u32 = 0x68_9604;
const FIFTH_FILTER: u32 = 0x68_99fc;
const LOOKUP: u32 = 0x68_9fe8;
const LARGE: u32 = 0x68_ae24;
const CENTRES: [u32; 2] = [0x68_f5b0, 0x68_ecf8];
const REFUSALS: u32 = 0x68_ae20;

pub(super) const UNIT: Block = Block {
    unit: &[(0x67_48a8, 0x67_566c), (0x67_57c8, 0x67_5ff8), (0x68_8f58, 0x68_b674), (0x68_b750, 0x68_bf44), (0x68_ecf8, 0x68_edb0), (0x68_f5b0, 0x68_f668)],
    registers: 0xfff3_0000,
    size: 0x1_5000,
    state: &[(REFUSALS, 4)],
    record: None,
    calls: &[],
    reply: entered,
    counts: None,
    silent: &[],
    memory: &[],
    held: &[],
    start_up: 0,
    open: 0,
    start: 0,
    // Stock answers nothing.
    without_result: &[MODE, OFFSETS, EXTRA, PRIMARY, COMMIT, SINGLE[0], SINGLE[1], SINGLE[2], SINGLE[3], SINGLE[4], SINGLE[5], SINGLE[6], SINGLE[7], DOUBLE[0], DOUBLE[1], CENTRES[0], CENTRES[1]],
    answers_alone: &[BOUNDS, PLANES, COLOURS, TABLES, PADDING, FIRST, SECOND, THIRD, PRIMARY_FILTER, SECOND_FILTER, THIRD_FILTER, FOURTH_FILTER, FIFTH_FILTER, LOOKUP, LARGE],
    reports_and_goes_on: &[],
    routes: &[],
    // Stock reads the registers of tables that are not given too.
    reads_less: &[TABLES],
    stops_halfway: &[],
    // Development alone uses the registers.
    one_writer: |_| true,
    // Stock leaves its stack between the two halves of a centre.
    shown: |offset| if [0x1_1004, 0x1_4730].contains(&offset) { 0x1fff_1fff } else { u32::MAX },
    stored: |_, _, _| {},
    settle: |_, _| {},
    resting: &[],
    pending: |_, _| {},
    telemetry: REFUSALS,
    tables: true,
    scenarios,
    different,
    leftovers: (leftovers, &[0x4d2_1fff, 0x4d2_1fff]),
};

/// The largest value of each word of a record that stock takes, or that it takes any.
type Record = &'static [Option<u32>];
const ANY: Option<u32> = None;
const fn up_to(last: u32) -> Option<u32> { Some(last) }
const PLANE: Record = &[ANY, up_to(0xffff)];
const COLOUR: Record = &[up_to(0x7f), up_to(0xff), up_to(0x3ff), up_to(0x1fff), up_to(0x1fff), up_to(0x1fff), up_to(0x1fff)];
const INPUT: Record = &[ANY, ANY, ANY, up_to(1)];
const OUTPUT: Record = &[ANY, up_to(0xff), ANY, ANY, up_to(1), ANY];
const VALUES: Record = &[up_to(0x7f); 3];
/// Given by themselves: an entry, the words before the record, and the record.
const ALONE: [(u32, usize, Record); 11] = [
    (MODE, 1, &[ANY; 3]), (OFFSETS, 0, &[ANY; 5]), (BOUNDS, 1, &[up_to(512), up_to(512), ANY, ANY, up_to(0x1fff), up_to(0x1fff)]), (FIRST, 0, &[up_to(0x1fff); 8]),
    (SECOND, 0, &{ let mut words = [up_to(0x3fff); 33]; words[0] = up_to(0x1fff); words[1] = up_to(0x1fff); words[2] = up_to(63); words[3] = up_to(63); words[4] = up_to(0x1fff); words }),
    (THIRD, 0, &[up_to(0x7fff), up_to(0x7fff), up_to(0x7fff), up_to(0xfff)]),
    (PRIMARY_FILTER, 0, &[ANY, ANY, up_to(0x3fff), up_to(0x3fff), up_to(0x3fff), up_to(0xff), up_to(0xff)]),
    (SECOND_FILTER, 0, &[ANY, ANY, up_to(0x1fff), up_to(0x3ff)]), (THIRD_FILTER, 0, &[up_to(0xff); 8]),
    // Stock checks only the first 33 words of the curve.
    (FOURTH_FILTER, 0, &{
        let mut words = [ANY; 75];
        let first = [ANY, up_to(0xff), up_to(0xff), up_to(3), up_to(0x7fff), up_to(0x7fff), up_to(0x7fff), up_to(0x1fff), up_to(0x1fff), up_to(0x1fff), up_to(0x1fff)];
        let mut at = 0;
        while at < 44 { words[at] = if at < first.len() { first[at] } else { up_to(0x1fff) }; at += 1; }
        words
    }),
    (LOOKUP, 0, &{
        let mut words = [ANY; 25 + 3 * 256];
        let first = [ANY, ANY, up_to(0x1fff), up_to(0x1fff), up_to(63), up_to(63), up_to(0x7ff), up_to(0x7ff), up_to(0x3fff)];
        let mut at = 0;
        while at < 25 { words[at] = if at < first.len() { first[at] } else if at < 17 { up_to(3) } else { up_to(63) }; at += 1; }
        words
    }),
];
/// The fifth filter's record: the size of each value and its largest.
const FIFTH: [(usize, u32); 35] = [
    (4, u32::MAX), (2, 0xfff), (1, 7), (1, 7), (1, 7), (1, 0x7f), (2, 0x3ff), (2, 0x3ff), (1, 0xff), (1, 15), (1, 15), (1, 15), (2, 0xfff), (1, 7), (1, 7), (1, 7), (1, 0x7f), (2, 0x3ff), (2, 0x3ff),
    (1, 0xff), (1, 15), (1, 15), (1, 15), (1, 15), (1, 0xff), (1, 0xff), (1, 15), (1, 0xff), (1, 0xff), (1, 15), (1, 0xff), (1, 0xff), (1, 0xff), (1, 0xff), (1, 0xff),
];
/// A byte with a sign, of which stock takes 7 at most.
const SIGNED: [usize; 2] = [5, 16];
fn fifth(dice: &mut Dice) -> Vec<(usize, u32)> {
    FIFTH.iter().enumerate().map(|(at, (bytes, last))| (*bytes, if SIGNED.contains(&at) { dice.of(&[0, 1, 5, 7, 0x80, 0xff, 0xf3]) } else { value(up_to(*last), dice) })).collect()
}
/// The large filter's first words and its 42 tables of 256 halves.
const LARGE_FIRST: Record = &[ANY, ANY, up_to(0x1fff), up_to(0x1fff), up_to(0x7ff), up_to(0x7ff), up_to(63), up_to(63)];
const LARGE_ENTRIES: usize = 42 * 256;
fn large(dice: &mut Dice) -> Vec<u32> {
    let mut words = made_up(LARGE_FIRST, dice);
    words.extend((0..LARGE_ENTRIES / 2).map(|_| dice.word() & 0x3ff_03ff));
    words
}
/// Several records, each of which may be missing.
const SEVERAL: [(u32, &[Record]); 4] = [(PLANES, &[PLANE; 6]), (COLOURS, &[COLOUR; 3]), (TABLES, &[INPUT, INPUT, OUTPUT, OUTPUT, OUTPUT]), (PADDING, &[VALUES; 3])];
const FEATURES: [u32; 9] = [0x80, 0x40, 0xc0, 0, 1, 0x20, 0x81, 0xffff_ffff, 0x4000_0000];

fn value(last: Option<u32>, dice: &mut Dice) -> u32 {
    match last {
        Some(last) => match dice.below(5) { 0 => 0, 1 => last, 2 => 1, _ => dice.word() & u32::MAX.checked_shr(last.leading_zeros()).unwrap_or(0) & last },
        None => match dice.below(5) { 0 => 0, 1 => u32::MAX, 2 => 1, _ => dice.word() },
    }
}
fn leftovers(guest: &mut Guest) -> Result<Vec<u32>> {
    guest.reset()?;
    guest.state.get_mut().leftovers.clear();
    for entry in CENTRES { guest.run(&call(entry, &[0xffff, 0x4d2]))?; }
    Ok(std::mem::take(&mut guest.state.get_mut().leftovers))
}
fn made_up(record: Record, dice: &mut Dice) -> Vec<u32> { record.iter().map(|last| value(*last, dice)).collect() }
/// A call with its records one after another in the block, and their places as its arguments or, for `PLANES`, as a list.
fn with_records(entry: u32, records: &[Option<Vec<u32>>], last: u32) -> Step {
    let list = if entry == PLANES { records.len() } else { 0 };
    let mut block = vec![0; list];
    let mut places = Vec::new();
    for record in records {
        places.push(record.as_ref().map_or(0, |_| BLOCK + 4 * block.len() as u32));
        block.extend(record.iter().flatten());
    }
    if list > 0 {
        block[..list].copy_from_slice(&places);
        return Step::Call(entry, vec![Argument::Block(block)]);
    }
    // The records lie there before the arguments name them.
    let mut arguments: Vec<Argument> = places.into_iter().map(Argument::Word).collect();
    while arguments.len() < 5 { arguments.push(Argument::Word(0)); }
    arguments.extend([Argument::Word(last), Argument::Block(block)]);
    Step::Call(entry, arguments)
}
fn alone(entry: u32, before: usize, features: u32, record: Vec<u32>) -> Step {
    let mut arguments = vec![Argument::Word(features); before];
    arguments.push(Argument::Block(record));
    Step::Call(entry, arguments)
}

fn scenarios() -> Vec<Vec<Step>> {
    let dice = &mut Dice(0x6d65_7276);
    (0..24u32).map(|round| {
        let mut steps = Vec::new();
        for _ in 0..40 {
            steps.push(Step::Registers(match round { 0 => 0, 1 => u32::MAX, _ => dice.word() | 2 }));
            for (entry, before, record) in ALONE { if entry != LOOKUP || dice.once_in(8) { let features = dice.of(&FEATURES); steps.push(alone(entry, before, features, made_up(record, dice))); } }
            for (entry, records) in SEVERAL {
                let given: Vec<_> = records.iter().map(|record| (!dice.once_in(3)).then(|| made_up(record, dice))).collect();
                let last = value(ANY, dice);
                steps.push(with_records(entry, &given, last));
            }
            steps.push(alone(FIFTH_FILTER, 0, 0, packed(&fifth(dice))));
            if dice.once_in(20) { steps.push(alone(LARGE, 0, 0, large(dice))); }
            steps.push(call(EXTRA, &[dice.word()]));
            let mut words = |count| (0..count).map(|_| value(ANY, dice)).collect::<Vec<_>>();
            steps.push(call(PRIMARY, &words(3)));
            steps.push(call(COMMIT, &words(2)));
            for entry in SINGLE { steps.push(call(entry, &words(1))); }
            for entry in DOUBLE { steps.push(call(entry, &words(2))); }
            for entry in CENTRES { steps.push(call(entry, &words(2))); }
        }
        steps
    }).collect()
}

/// Where stock stops for good the owned unit writes nothing, counts it and answers 1.
fn different(guest: &mut Guest) -> Result<()> {
    let dice = &mut Dice(0x7a);
    let mut refused = Vec::new();
    // The field that says whether a table is used only takes part if it is 1.
    let checked = |record: Record| record.iter().enumerate().filter_map(|(at, last)| last.filter(|last| *last != 1).map(|last| (at, last))).collect::<Vec<_>>();
    let used = |record: Record, mut words: Vec<u32>| { for (word, last) in words.iter_mut().zip(record) { if *last == up_to(1) { *word = 1; } } words };
    for (entry, before, record) in ALONE {
        for (at, last) in checked(record) {
            for wrong in [last + 1, u32::MAX, 0x1_0000 << (last > 0xffff) as u32] {
                for features in FEATURES { let mut words = made_up(record, dice); words[at] = wrong; refused.push(alone(entry, before, features, words)); }
            }
        }
    }
    for (at, (bytes, last)) in FIFTH.iter().enumerate().skip(1) {
        let last = if SIGNED.contains(&at) { 7 } else { *last };
        if last == 0xff { continue; }
        for wrong in [last + 1, if SIGNED.contains(&at) { 0x7f } else { (1 << (8 * bytes)) - 1 }] { let mut values = fifth(dice); values[at].1 = wrong; refused.push(alone(FIFTH_FILTER, 0, 0, packed(&values))); }
    }
    for (at, last) in checked(LARGE_FIRST) { for wrong in [last + 1, u32::MAX] { let mut words = large(dice); words[at] = wrong; refused.push(alone(LARGE, 0, 0, words)); } }
    for table in 0..42 {
        for entry in [0, 255, dice.below(256)] {
            let (at, mut words) = (table * 256 + entry, large(dice));
            words[LARGE_FIRST.len() + at / 2] |= 0x400 << (16 * (at % 2));
            refused.push(alone(LARGE, 0, 0, words));
        }
    }
    for (entry, records) in SEVERAL {
        for (number, record) in records.iter().enumerate() {
            for (at, last) in checked(record) {
                for wrong in [last + 1, u32::MAX] {
                    let mut given: Vec<_> = records.iter().map(|record| Some(used(record, made_up(record, dice)))).collect();
                    given[number].as_mut().unwrap()[at] = wrong;
                    refused.push(with_records(entry, &given, 1));
                }
            }
        }
    }
    for step in refused {
        let seen = begun(guest, vec![Step::Registers(3), step.clone()])?;
        if seen[1].result != 1 || !seen[1].effects.is_empty() || refusals(guest) != 1 { return Err(format!("{step:x?}: {:x?}, counts {}", seen[1], refusals(guest))); }
    }
    // An output that is not used is not looked at.
    let unused = vec![0, 0x100, 0, 0, 0, 0];
    let seen = begun(guest, vec![with_records(TABLES, &[None, None, Some(unused.clone()), Some(unused.clone()), Some(unused)], 1)])?;
    if seen[0].result != 0 || !seen[0].effects.is_empty() { return Err(format!("tables that are not used: {seen:x?}")); }
    Ok(())
}
