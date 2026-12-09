//! `fujimod-xm1-device-stores compare STOCK CANDIDATE OUTPUT_JSON OUTPUT_MD`: two device-store censuses
//! (`fujimod_xm1::device_stores`) side by side, as JSON and as a Markdown table.
//! `fujimod-xm1-device-stores stream STOCK_RAW CANDIDATE_RAW RANGES UNTIL_TICK OUTPUT_JSON`: the ordered stores to RANGES
//! (`BEGIN-END,...`, hexadecimal, END exclusive) in two raw logs (`XM1_DEVICE_STORE_RAW` rows), compared store by store
//! up to a board tick.
use std::process::ExitCode;

const USAGE: &str = "usage: fujimod-xm1-device-stores compare STOCK CANDIDATE OUTPUT_JSON OUTPUT_MD | \
    stream STOCK_RAW CANDIDATE_RAW RANGES UNTIL_TICK OUTPUT_JSON";
const EDIT_LIMIT: usize = 2000;

fn read(path: &str) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&std::fs::read(path).map_err(|error| format!("{path}: {error}"))?).map_err(|error| format!("{path}: {error}"))
}

fn lines(path: &str) -> Result<Vec<serde_json::Value>, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?.lines()
        .map(|line| serde_json::from_str(line).map_err(|error| format!("{path}: {error}"))).collect()
}

fn write(path: &str, value: &serde_json::Value) -> Result<(), String> {
    std::fs::write(path, serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?).map_err(|error| format!("{path}: {error}"))
}

fn run() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.as_slice() {
        [command, stock, candidate, json, markdown] if command == "compare" => {
            let comparison = fujimod_xm1::device_stores::compare(&read(stock)?, &read(candidate)?)?;
            write(json, &comparison)?;
            std::fs::write(markdown, fujimod_xm1::device_stores::table(&comparison)).map_err(|error| format!("{markdown}: {error}"))
        }
        [command, stock, candidate, ranges, until, json] if command == "stream" => {
            let until = until.parse().map_err(|error| format!("UNTIL_TICK {until}: {error}"))?;
            let within = fujimod_xm1::device_stores::parse_ranges(ranges)?;
            write(json, &fujimod_xm1::device_stores::stream(&lines(stock)?, &lines(candidate)?, &within, until, EDIT_LIMIT))
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fujimod-xm1-device-stores: {error}");
            ExitCode::FAILURE
        }
    }
}
