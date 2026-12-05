//! `timer-sampler2-decode`: the read plan for `TIMER_SAMPLER2_RECORD` and its decoder.
//!
//!   plan EXPERIMENT_JSON NEW_PLAN_JSON   write the read-ram plan from a relink's experiment.json
//!   read EXPERIMENT_JSON READ_RAM_DIR    decode passes 000 and 001 of a two-pass read-ram under ram/
//!   record FIRST_BIN SECOND_BIN          decode two raw reads of the record, in read order
//!
//! Exit status: 0 pass, 1 stop, 2 unusable input or usage.

mod decoder;

use decoder::{Verdict, Window};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

fn plan_windows(experiment: &str) -> Result<Vec<Window>, String> {
    let text = String::from_utf8(read(experiment)?).map_err(|e| format!("{experiment}: {e}"))?;
    Ok(decoder::plan(decoder::record_symbol(&text)?))
}

fn write_new(path: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| format!("{path}: {e}"))
}

fn assemble(windows: &[Window], directory: &str, pass: u32) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(decoder::record::RECORD_BYTES);
    for window in windows {
        let path = Path::new(directory).join("ram").join(format!("{pass:03}-{:08x}.bin", window.address));
        let part = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if part.len() != window.length as usize {
            return Err(format!("{} is {} bytes, not {}", path.display(), part.len(), window.length));
        }
        bytes.extend_from_slice(&part);
    }
    Ok(bytes)
}

fn decode(first: &[u8], second: &[u8]) -> ExitCode {
    match decoder::parse(first).and_then(|first| Ok((first, decoder::parse(second)?))) {
        Err(unusable) => {
            eprintln!("timer-sampler2-decode: {unusable}");
            ExitCode::from(2)
        }
        Ok((first, second)) => {
            print!("{}", decoder::report(&first, &second));
            match decoder::verdict(&first, &second) {
                Verdict::Pass => ExitCode::SUCCESS,
                Verdict::Stop(reason) => {
                    eprintln!("timer-sampler2-decode: STOP {reason}");
                    ExitCode::from(1)
                }
            }
        }
    }
}

fn run(arguments: &[String]) -> Result<ExitCode, String> {
    match arguments {
        [command, experiment, output] if command == "plan" => {
            let windows = plan_windows(experiment)?;
            write_new(output, decoder::plan_json(&windows).as_bytes())?;
            println!("timer-sampler2 plan: {} windows, {} bytes", windows.len(), decoder::record::RECORD_BYTES);
            Ok(ExitCode::SUCCESS)
        }
        [command, experiment, directory] if command == "read" => {
            let windows = plan_windows(experiment)?;
            Ok(decode(&assemble(&windows, directory, 0)?, &assemble(&windows, directory, 1)?))
        }
        [command, first, second] if command == "record" => Ok(decode(&read(first)?, &read(second)?)),
        _ => Err("usage: timer-sampler2-decode plan EXPERIMENT_JSON NEW_PLAN_JSON | read EXPERIMENT_JSON READ_RAM_DIR | record FIRST_BIN SECOND_BIN".into()),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    run(&arguments).unwrap_or_else(|message| {
        eprintln!("timer-sampler2-decode: {message}");
        ExitCode::from(2)
    })
}
