#[allow(dead_code)]
mod record;

use record::{Attempt, BYTES, Field, Finding, decode};
use std::{env, fs::File, io::Read, process::ExitCode};

fn attempt(text: &str) -> Option<Attempt> {
    if text.len() != 32 || !text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) { return None; }
    let mut words = [0; 4];
    for (i, word) in words.iter_mut().enumerate() {
        let mut bytes = [0; 4];
        for (j, byte) in bytes.iter_mut().enumerate() {
            let start = (i * 4 + j) * 2;
            *byte = u8::from_str_radix(&text[start..start + 2], 16).ok()?;
        }
        *word = u32::from_le_bytes(bytes);
    }
    Some(Attempt(words))
}

fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let token = args.next().and_then(|arg| attempt(arg.to_str()?));
    let path = args.next();
    let (Some(token), Some(path), None) = (token, path, args.next()) else {
        return Err("usage: dispatch-task-endpoint-decode ATTEMPT_HEX RECORD_FILE".into());
    };
    let mut raw = [0; BYTES + 1];
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut size = 0;
    while size < raw.len() {
        match file.read(&mut raw[size..]).map_err(|error| error.to_string())? {
            0 => break,
            n => size += n,
        }
    }
    let verdict = decode(&raw[..size], token).map_err(|why| format!("{why:?}"))?;
    print!("provenance=unbound-record ");
    match verdict {
        Finding::Absent => println!("phase=absent"),
        Finding::Refused(reason, call, sample, prediction) => {
            println!("phase=refused reason={reason:?} call={call:?} sample={sample:?} prediction={}", prediction.0);
        }
        Finding::Attempted(call, sample, prediction) => {
            println!("phase=attempted call={call:?} sample={sample:?} prediction={}", prediction.0);
        }
        Finding::Returned(call, before, prediction, result, return_tick) => {
            println!("phase=returned call={call:?} before={before:?} prediction={} return={} ticks={:?}/{return_tick}",
                prediction.0, result.0, before.raw(Field::Tick));
        }
        Finding::Completed(call, before, after, prediction, result, return_tick, outcome) => {
            println!("phase=completed outcome={outcome:?} call={call:?} before={before:?} after={after:?} prediction={} return={} ticks={:?}/{return_tick}/{:?}",
                prediction.0, result.0, before.raw(Field::Tick), after.raw(Field::Tick));
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => { eprintln!("{error}"); ExitCode::FAILURE }
    }
}
