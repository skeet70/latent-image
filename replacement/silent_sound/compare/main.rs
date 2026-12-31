//! `silent-sound-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: the image's answers beside stock's, where stock has nothing to
//! play. `answers` and `streams` are the image's alone: stock gives those answers on its sound tasks.

use std::process::ExitCode;

use stock_compare::{Case, Fault, PlacedCheck, Random, Requests, Stock};

const CHECKS: [PlacedCheck<Fault>; 5] = [
    ("requests", requests_check, 1000),
    ("nothing-to-play", nothing_check, 1000),
    ("completion", completion_check, 200),
    ("answers", answers_check, 1000),
    ("streams", streams_check, 1000),
];

/// No device of the camera: calls are stored here.
const LOG: u32 = 0xfff7_0000;
const DONE: u32 = 0x7001_3000;
const REQUEST: u32 = 0x7001_4000;
const LAST_SILENT: u32 = 2;

fn prepare(stock: &mut Stock) {
    stock.add_devices(LOG);
    stock.log_calls(DONE, LOG);
}

fn calls(machine: &Stock) -> Vec<Vec<u32>> {
    machine.take_writes().into_iter().map(|write| vec![write.address, write.value]).collect()
}

fn both(input: String, stock: &Stock, owned: &Stock, run: impl Fn(&Stock) -> Result<Requests, Fault>) -> Case<Fault> {
    Case { input, owned: run(owned), stock: run(stock) }
}

fn requests_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case<Fault> {
    let (entry, request) = random.pick(&[(0x006e_c520, 1), (0x006e_c538, 2), (0x006e_c554, 2)]);
    let before: [u32; 8] = std::array::from_fn(|_| random.below(u32::MAX));
    let mut arguments: [u32; 3] = std::array::from_fn(|_| random.below(u32::MAX));
    arguments[request] = REQUEST;
    both(format!("{entry:#x} {arguments:x?}"), stock, owned, |machine| {
        machine.write_words(REQUEST, &before);
        machine.call(entry, &arguments)?;
        Ok(vec![machine.bytes(REQUEST, 32).into_iter().map(u32::from).collect()])
    })
}

/// Clips and tracks whose length in stock's tables is at most `LAST_SILENT`.
fn nothing_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case<Fault> {
    const CLIPS: u32 = 0x007d_ceb0;
    const TRACKS: u32 = 0x0081_0f3c;
    let word = |address| u32::from_le_bytes(stock.bytes(address, 4).try_into().unwrap());
    let (volume, ticket, done) = (random.below(4), random.below(u32::MAX), random.pick(&[0, DONE]));
    let clips: Vec<u32> = (0..22).filter(|clip| word(CLIPS + 8 * clip + 4) <= LAST_SILENT).collect();
    let tracks = |field| (0..15).map(|index| (index % 3, index / 3)).filter(move |(track, list)| word(TRACKS + 16 * (3 * list + track) + field) <= LAST_SILENT).collect::<Vec<_>>();
    let (entry, arguments) = match random.below(3) {
        0 if !clips.is_empty() => (0x006e_d0d8, vec![volume, random.pick(&clips), ticket, done]),
        1 if !tracks(4).is_empty() => {
            let (track, list) = random.pick(&tracks(4));
            (0x006e_d150, vec![track, volume, list, ticket, done])
        }
        _ if !tracks(12).is_empty() => {
            let (track, list) = random.pick(&tracks(12));
            (0x006e_d208, vec![track, list])
        }
        _ => (0x006e_5094, vec![]),
    };
    both(format!("{entry:#x} {arguments:x?}"), stock, owned, |machine| {
        let answer = machine.call(entry, &arguments)?;
        Ok([vec![vec![answer]], calls(machine)].concat())
    })
}

/// Nobody looks at the result.
fn completion_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case<Fault> {
    let done = random.pick(&[0, DONE]);
    both(format!("{done:#x}"), stock, owned, |machine| {
        machine.call(0x006e_b0f4, &[7, done])?;
        Ok(vec![vec![machine.take_writes().len() as u32]])
    })
}

fn answers_check(random: &mut Random, _: &Stock, owned: &Stock) -> Case<Fault> {
    let (entry, place) = random.pick(&[(0x006e_4ab4, 0), (0x006e_4bb8, 1), (0x006e_4be4, 1), (0x006e_4c10, 1), (0x006e_4c64, 2), (0x006e_4c84, 2), (0x006e_4cc8, 2), (0x006e_6210, 2), (0x006e_7858, 2)]);
    let mut arguments = [random.below(0x100), random.below(0x100)];
    if place < 2 { arguments[place] = DONE; }
    let answer = owned.call(entry, &arguments).map(|answer| vec![vec![answer, owned.take_writes().len() as u32]]);
    Case { input: format!("{entry:#x} {arguments:x?}"), owned: answer, stock: Ok(vec![vec![0, u32::from(place < 2)]]) }
}

fn streams_check(random: &mut Random, _: &Stock, owned: &Stock) -> Case<Fault> {
    const READY: u32 = 0;
    const STOPPED: u32 = 3;
    let steps: Vec<u32> = (0..random.within(1, 12)).map(|_| random.below(3)).collect();
    let mut expected = Vec::new();
    let mut begun = false;
    owned.write_words(0x0095_66b0, &[0]);
    let run = || -> Result<Requests, Fault> {
        for step in &steps {
            match step {
                0 => owned.call(0x006e_c570, &[0, 2, 48_000, DONE, REQUEST])?,
                1 => owned.call(0x006e_c694, &[0x4200_0000, 19_200, 1])?,
                _ => owned.call(0x006e_c630, &[2])?,
            };
        }
        Ok(calls(owned))
    };
    let answer = run();
    for step in &steps {
        match step {
            0 => { expected.push(vec![LOG, READY]); begun = true; }
            2 if begun => { expected.push(vec![LOG, STOPPED]); begun = false; }
            _ => {}
        }
    }
    Case { input: format!("{steps:?}"), owned: answer, stock: Ok(expected) }
}

fn main() -> ExitCode {
    stock_compare::run_placed(&CHECKS, prepare)
}
