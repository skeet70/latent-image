//! Our handlers of the recording task's machine against stock's on the same memory, with the same answers from the
//! functions they call: what they call, with which arguments, their result, and the task's memory afterwards.
use std::process::ExitCode;

use stock_compare::{Case, Fault, PlacedCheck, Random, Requests, Stock};

const RECORD: u32 = 0x0157_bdf0;
/// The state of the machine's module, the task's memory and the clip's data in it.
const MEMORY: (u32, u32) = (0x0157_bd00, 0x015a_e000);
/// Where the task's functions read and write when no picture or no reference is in the state they ask for.
const NO_PICTURE: (u32, u32) = (RECORD + 0x17090 + 56 * 0xffff, 14);
const NO_REFERENCE: (u32, u32) = (RECORD + 0x18e54 + 4 * 0xffff, 1);

const LOG: u32 = 0x7001_0000;
const ANSWERS: u32 = 0x7001_8000;
const SETTINGS: u32 = 0x7002_0000;
const SETTINGS_BYTES: u32 = 0x2300;
const MESSAGE: u32 = 0x7002_8000;
const MESSAGE_BYTES: usize = 268;
const NOTICE: u32 = 0x7003_0000;
const WORK: u32 = 0x7003_1000;
const TASK: u32 = 0x7003_1004;

/// Functions of stock's that only answer, and how many arguments they take.
const CALLEES: [(u32, u32); 40] = [
    (0x723a14, 2),
    (0x72d334, 1),
    (0xe4e744, 1),
    (0xe6da30, 0),
    (0xe6dff8, 1),
    (0xe6e014, 1),
    (0xe719d4, 0),
    (0xe71a54, 0),
    (0xe71b7c, 0),
    (0xe71ba8, 0),
    (0xe71c60, 0),
    (0xe71da8, 0),
    (0xe71ea4, 0),
    (0xe72164, 0),
    (0xe721e4, 0),
    (0xe72218, 0),
    (0xe726a4, 0),
    (0xe726bc, 0),
    (0xe7278c, 0),
    (0xe7283c, 0),
    (0xe86dec, 0),
    (0xe87404, 0),
    (0xe87dd4, 0),
    (0xe881e8, 0),
    (0xe88220, 1),
    (0xe8897c, 2),
    (0xeab384, 5),
    (0xeb0498, 4),
    (0xeb0d1c, 2),
    (0xeb0ea0, 2),
    (0xef97f4, 1),
    (0x11d5850, 1),
    (0x11d886c, 2),
    (0x11d8938, 1),
    (0x11d8988, 5),
    (0x11d8a38, 1),
    (0x11d8b28, 1),
    (0x11d8b78, 1),
    (0x11db3bc, 5),
    (0x11dbe40, 0),
];
const SELECT_WORK: u32 = 0xe8_71c4;
const SETTINGS_OF_WORK: u32 = 0xe8_7ad4;
const COPY_MESSAGE: u32 = 0xe8_8e1c;
const OPEN_WORK: u32 = 0xe8_0e10;
const THIS_TASK: u32 = 0x72_3cb8;
const RECORDING_TASK: u32 = 0xe8_6d30;
const POST: u32 = 0x72_503c;
const TAKE_RECORDING_POST: u32 = 0xe8_659c;
/// Names the task's work for a trace. Ours leaves it out.
const TRACE: u32 = 0x72_6658;

/// Each handler's word in stock's table.
const HANDLERS: [(&str, u32); 21] = [
    ("requested", 0xe6bc2c),
    ("status_then_pictures", 0xe6bc38),
    ("status_then_stop", 0xe6bc3c),
    ("ended", 0xe6bc48),
    ("view_runs", 0xe6bc50),
    ("view_runs_at_the_end", 0xe6bc54),
    ("arrived", 0xe6bc58),
    ("arrived_at_the_end", 0xe6bc5c),
    ("started", 0xe6bc64),
    ("started_at_the_end", 0xe6bc68),
    ("coded", 0xe6bc6c),
    ("coded_at_the_end", 0xe6bc70),
    ("rest_then_empty", 0xe6bc74),
    ("stopped", 0xe6bc78),
    ("closed", 0xe6bc7c),
    ("emptied", 0xe6bc80),
    ("view_has_stopped", 0xe6bc84),
    ("view_is_asked_to_end", 0xe6bc88),
    ("last_view", 0xe6bc8c),
    ("numbered", 0xe6bc98),
    ("status_then_rest", 0xe6bc9c),
];
/// Entries that keep stock's address, and their arguments.
const ENTRIES: [(&str, u32, usize); 8] = [
    ("begin", 0xe6_6d00, 4), ("end", 0xe6_72cc, 1), ("end from inside", 0xe6_7388, 0),
    ("answer closed", 0xe6_ce98, 1), ("answer stopped", 0xe6_cef4, 1), ("answer coded", 0xe6_cf50, 1), ("answer opened", 0xe6_cfac, 1), ("answer started", 0xe6_d008, 1),
];

/// Stock's code for them without its literals and jump tables, and without what only the high-speed kinds 5 and 7 to 9
/// reach, at `0xe731f8`, `0xe73448`, `0xe73480`, `0xe82a28` and `0xe82b4c`. `0xe734ac` waits for a word that setup has just cleared.
const FOLLOWED: &[(u32, u32)] = &[
    (0xe66d00, 0xe66dac),
    (0xe672cc, 0xe67330),
    (0xe67388, 0xe673e0),
    (0xe69d24, 0xe69d38),
    (0xe69d7c, 0xe69dac),
    (0xe69dd8, 0xe69ec0),
    (0xe69ed4, 0xe69f7c),
    (0xe69f90, 0xe6a318),
    (0xe6a340, 0xe6a374),
    (0xe6ce98, 0xe6d060),
    (0xe72874, 0xe7293c),
    (0xe72940, 0xe72f30),
    (0xe72f34, 0xe731f8),
    (0xe73290, 0xe733f8),
    (0xe733fc, 0xe73410),
    (0xe73430, 0xe73448),
    (0xe73464, 0xe73480),
    (0xe73494, 0xe734ac),
    (0xe734b0, 0xe73504),
    (0xe73514, 0xe735c0),
    (0xe735c4, 0xe736e4),
    (0xe736f0, 0xe737d0),
    (0xe737f8, 0xe73830),
    (0xe73880, 0xe739ac),
    (0xe82854, 0xe82a28),
    (0xe82a48, 0xe82b4c),
    (0xe82c38, 0xe83040),
];

fn log(machine: &Stock, words: &[u32]) {
    let count = machine.words(LOG, 1)[0];
    machine.write_words(LOG + 4 + 4 * count, words);
    machine.write_words(LOG, &[count + words.len() as u32]);
}

fn log_arguments(machine: &Stock, function: u32, count: u32) {
    let arguments: Vec<u32> = [function].into_iter().chain((0..count).map(|index| machine.argument(index))).collect();
    log(machine, &arguments);
}

fn plain<const INDEX: usize>(machine: &Stock) -> u32 {
    let (function, arguments) = CALLEES[INDEX];
    log_arguments(machine, function, arguments);
    machine.words(ANSWERS + 4 * INDEX as u32, 1)[0]
}

fn log_post(machine: &Stock, function: u32, post: u32) {
    let [head, bytes, body] = machine.words(post, 3)[..] else { unreachable!() };
    let words = bytes.div_ceil(4);
    let mut body = if bytes == 0 { vec![body] } else { machine.words(body, words as usize) };
    if bytes % 4 != 0 { *body.last_mut().unwrap() &= (1 << (8 * (bytes % 4))) - 1; }
    log(machine, &[&[function, head, bytes], &body[..]].concat());
}

fn prepare(machine: &mut Stock) {
    machine.write_words(ANSWERS, &[0; CALLEES.len()]);
    machine.stand_in(CALLEES[0].0, plain::<0>);
    machine.stand_in(CALLEES[1].0, plain::<1>);
    machine.stand_in(CALLEES[2].0, plain::<2>);
    machine.stand_in(CALLEES[3].0, plain::<3>);
    machine.stand_in(CALLEES[4].0, plain::<4>);
    machine.stand_in(CALLEES[5].0, plain::<5>);
    machine.stand_in(CALLEES[6].0, plain::<6>);
    machine.stand_in(CALLEES[7].0, plain::<7>);
    machine.stand_in(CALLEES[8].0, plain::<8>);
    machine.stand_in(CALLEES[9].0, plain::<9>);
    machine.stand_in(CALLEES[10].0, plain::<10>);
    machine.stand_in(CALLEES[11].0, plain::<11>);
    machine.stand_in(CALLEES[12].0, plain::<12>);
    machine.stand_in(CALLEES[13].0, plain::<13>);
    machine.stand_in(CALLEES[14].0, plain::<14>);
    machine.stand_in(CALLEES[15].0, plain::<15>);
    machine.stand_in(CALLEES[16].0, plain::<16>);
    machine.stand_in(CALLEES[17].0, plain::<17>);
    machine.stand_in(CALLEES[18].0, plain::<18>);
    machine.stand_in(CALLEES[19].0, plain::<19>);
    machine.stand_in(CALLEES[20].0, plain::<20>);
    machine.stand_in(CALLEES[21].0, plain::<21>);
    machine.stand_in(CALLEES[22].0, plain::<22>);
    machine.stand_in(CALLEES[23].0, plain::<23>);
    machine.stand_in(CALLEES[24].0, plain::<24>);
    machine.stand_in(CALLEES[25].0, plain::<25>);
    machine.stand_in(CALLEES[26].0, plain::<26>);
    machine.stand_in(CALLEES[27].0, plain::<27>);
    machine.stand_in(CALLEES[28].0, plain::<28>);
    machine.stand_in(CALLEES[29].0, plain::<29>);
    machine.stand_in(CALLEES[30].0, plain::<30>);
    machine.stand_in(CALLEES[31].0, plain::<31>);
    machine.stand_in(CALLEES[32].0, plain::<32>);
    machine.stand_in(CALLEES[33].0, plain::<33>);
    machine.stand_in(CALLEES[34].0, plain::<34>);
    machine.stand_in(CALLEES[35].0, plain::<35>);
    machine.stand_in(CALLEES[36].0, plain::<36>);
    machine.stand_in(CALLEES[37].0, plain::<37>);
    machine.stand_in(CALLEES[38].0, plain::<38>);
    machine.stand_in(CALLEES[39].0, plain::<39>);
    machine.stand_in(SELECT_WORK, |machine| {
        log_arguments(machine, SELECT_WORK, 1);
        machine.words(WORK, 1)[0]
    });
    machine.stand_in(SETTINGS_OF_WORK, |_| SETTINGS);
    machine.stand_in(COPY_MESSAGE, |machine| {
        log_arguments(machine, COPY_MESSAGE, 1);
        machine.write(machine.argument(1), &machine.bytes(MESSAGE, MESSAGE_BYTES));
        0
    });
    machine.stand_in(OPEN_WORK, |machine| {
        log(machine, &[OPEN_WORK]);
        machine.write_words(machine.argument(0), &machine.words(WORK, 1));
        machine.write_words(machine.argument(1), &[SETTINGS]);
        0
    });
    machine.stand_in(THIS_TASK, |machine| machine.words(TASK, 1)[0]);
    machine.stand_in(RECORDING_TASK, |machine| machine.words(TASK + 4, 1)[0]);
    machine.stand_in(POST, |machine| {
        log(machine, &[machine.argument(0)]);
        log_post(machine, POST, machine.argument(1));
        machine.words(TASK + 8, 1)[0]
    });
    machine.stand_in(TAKE_RECORDING_POST, |machine| {
        log_post(machine, TAKE_RECORDING_POST, machine.argument(0));
        0
    });
    machine.stand_in(TRACE, |_| 0);
    machine.stand_in(NOTICE, |machine| {
        log_arguments(machine, NOTICE, 3);
        0
    });
    for &(begin, end) in FOLLOWED { machine.follow(begin, end); }
}

fn any(random: &mut Random) -> u32 { random.below(1 << 16) << 16 | random.below(1 << 16) }

/// The words and bytes that the functions read.
fn scene(random: &mut Random) -> Vec<(u32, Vec<u8>)> {
    let mut scene = Vec::new();
    let mut word = |address: u32, value: u32| scene.push((address, value.to_le_bytes().to_vec()));
    let record = |offset: u32| RECORD + offset;
    let work = random.below(3);
    word(WORK, work);
    word(TASK, random.below(256));
    word(TASK + 4, random.below(256));
    word(TASK + 8, random.pick(&[0, 0, 1, 0xffff_ffff]));
    for index in 0..CALLEES.len() as u32 { word(ANSWERS + 4 * index, random.pick(&[0, 0, 1, 1, 2, 0x100])); }

    let [sensor_rate, file_rate] = [(); 2].map(|()| random.pick(&[30, 60]));
    let second = random.below(40);
    let next = match random.below(5) {
        0 => sensor_rate + 1,
        1 => sensor_rate + 2,
        2 => sensor_rate * second + 1,
        3 => file_rate * second,
        _ => random.below(3000),
    };
    let arrived = random.pick(&[0, 0, 1, next, next.wrapping_add(3)]);
    let pictures = random.pick(&[0, 1, 5, 5, 5, 34]);
    word(record(0x1e18), random.pick(&[0, 5, 5, 0x1234]));
    word(record(0x81d4), next);
    word(record(0x81d8), random.below(3000));
    word(record(0x81dc), sensor_rate);
    word(record(0x81e0), file_rate);
    for offset in [0x81e8, 0x81ec, 0x81f0] { word(record(offset), any(random)); }
    word(record(0x81f4), random.pick(&[0, 0, 1, 1, 2]));
    word(record(0x17084), random.below(3));
    word(record(0x17088), random.below(6));
    word(record(0x1708c), pictures);
    word(record(0x18e50), random.pick(&[0, 1, 2, 2, 2]));
    for offset in [0x18e54, 0x18e58] { word(record(offset), random.below(4)); }
    word(record(0x18e5c), arrived);
    word(record(0x18e60), random.pick(&[0, 0, 1, 2]));
    word(record(0x18e68), random.pick(&[0xffff, 0, 1, 2, 4]));
    for offset in [0x18e70, 0x192b0] { word(record(offset), random.pick(&[arrived.wrapping_sub(1), arrived, 7])); }
    for offset in [0x31d64, 0x196f0] { word(record(offset), any(random)); }
    word(0x0157_bde8, random.pick(&[0, 8, 9, 10]));
    word(0x0157_bd24, any(random));
    for picture in (0..pictures).map(|index| record(0x17090 + 56 * index)).chain([NO_PICTURE.0]) {
        word(picture + 4, any(random));
        word(picture + 0x1c, random.pick(&[0, 1, 2, 2, 3, 3]));
        word(picture + 0x20, random.below(3));
        word(picture + 0x28, any(random));
        word(picture + 0x2c, random.pick(&[0, 0, 1, 2, 3, 4, 500, 0xffff_ffff]));
    }
    word(NO_REFERENCE.0, any(random));
    let place = record(0x1a000 + 464 * work);
    word(place + 0xa04, random.pick(&[0, NOTICE, NOTICE, NOTICE]));
    word(place + 0xa08, random.below(2000));
    word(place + 0xa0c, any(random));

    word(SETTINGS + 0x4ec, random.pick(&[3, 4, 6, 6]));
    word(SETTINGS + 0x4f0, random.below(3));
    word(SETTINGS + 0x510, random.below(5));
    word(SETTINGS + 0x600, random.below(3));
    word(SETTINGS + 0x690, any(random));
    word(SETTINGS + 0x167c, random.pick(&[0, 1, 7]));
    word(SETTINGS + 0x220c, any(random));

    for index in 0..MESSAGE_BYTES as u32 / 4 { word(MESSAGE + 4 * index, any(random)); }
    word(MESSAGE, any(random) << 16 | random.pick(&[0xab00, 0xab0a, 0xab0c, 0xab0c, 0xab0d, 0xab0f, 0xab13, 0xab13, 0xab0e, 0xab12, 0xab14, 0xaaff, 0x1234]));
    if random.one_in(2) { word(MESSAGE + 12, random.below(16)); }
    if random.one_in(2) { word(MESSAGE + 16, random.below(2000)); }
    for offset in [0x1f44, 0x1f45, 0x81d0, 0x81d1, 0x81d2, 0x18e64, 0x18e65] { scene.push((record(offset), vec![random.below(3) as u8])); }
    scene
}

fn noise(random: &mut Random) -> Vec<u8> {
    let mut state = u64::from(any(random)) << 32 | 1;
    (0..(MEMORY.1 - MEMORY.0) / 8).flat_map(|_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()
    }).collect()
}

fn seen(machine: &Stock, function: u32, arguments: &[u32], returns: bool) -> Result<Vec<u32>, Fault> {
    machine.write_words(LOG, &[0]);
    let result = machine.call(function, arguments)?;
    let count = machine.words(LOG, 1)[0] as usize;
    Ok(if returns { [result].into_iter().chain(machine.words(LOG + 4, count)).collect() } else { machine.words(LOG + 4, count) })
}

const COMPARED: [(u32, usize); 4] = [
    (MEMORY.0, (MEMORY.1 - MEMORY.0) as usize), (NO_PICTURE.0, 4 * NO_PICTURE.1 as usize), (NO_REFERENCE.0, 4 * NO_REFERENCE.1 as usize), (SETTINGS, SETTINGS_BYTES as usize),
];

fn differences(stock: &Stock, owned: &Stock) -> Vec<Vec<u32>> {
    let mut found = Vec::new();
    for (begin, count) in COMPARED {
        let [theirs, ours] = [stock, owned].map(|machine| machine.bytes(begin, count));
        if theirs == ours { continue; }
        for (index, (theirs, ours)) in theirs.chunks(4).zip(ours.chunks(4)).enumerate() {
            if theirs != ours { found.push(vec![begin + 4 * index as u32, u32::from_le_bytes(ours.try_into().unwrap()), u32::from_le_bytes(theirs.try_into().unwrap())]); }
        }
    }
    found
}

fn machine(random: &mut Random, stock: &Stock, owned: &Stock) -> Case<()> {
    // A store that is missing or goes elsewhere shows only where the word was something else before.
    let noise = noise(random);
    for (begin, count) in COMPARED { for machine in [stock, owned] { machine.write(begin, &noise[..count]); } }
    for (address, bytes) in scene(random) { for machine in [stock, owned] { machine.write(address, &bytes); } }
    let index = random.below((HANDLERS.len() + ENTRIES.len()) as u32) as usize;
    let (name, functions, arguments) = match HANDLERS.get(index) {
        Some(&(name, table)) => (name, [stock, owned].map(|machine| machine.words(table, 1)[0]), vec![]),
        None => {
            let (name, function, count) = ENTRIES[index - HANDLERS.len()];
            (name, [function; 2], (0..count).map(|_| any(random)).collect())
        }
    };
    let returns = index < HANDLERS.len();
    let theirs = seen(stock, functions[0], &arguments, returns);
    let ours = seen(owned, functions[1], &arguments, returns);
    let different = differences(stock, owned);
    let owned: Requests = match ours {
        Ok(calls) => [vec![calls], different].concat(),
        Err(fault) => vec![fault.0.bytes().map(u32::from).collect()],
    };
    Case { input: format!("{name} {arguments:x?}"), owned: Ok(owned), stock: theirs.map(|calls| vec![calls]) }
}

const CHECKS: [PlacedCheck<()>; 1] = [("machine", machine, 60_000)];

fn main() -> ExitCode { stock_compare::run_placed(&CHECKS, prepare) }
