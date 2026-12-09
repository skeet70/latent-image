//! `fujimod-xm1-device-stores compare STOCK CANDIDATE OUTPUT_JSON OUTPUT_MD`: two device-store censuses
//! (`fujimod_xm1::device_stores`) side by side, as JSON and as a Markdown table.
use std::process::ExitCode;

fn read(path: &str) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&std::fs::read(path).map_err(|error| format!("{path}: {error}"))?).map_err(|error| format!("{path}: {error}"))
}

fn run() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [command, stock, candidate, json, markdown] = arguments.as_slice() else {
        return Err("usage: fujimod-xm1-device-stores compare STOCK CANDIDATE OUTPUT_JSON OUTPUT_MD".into());
    };
    if command != "compare" { return Err(format!("unknown command {command}")) }
    let comparison = fujimod_xm1::device_stores::compare(&read(stock)?, &read(candidate)?)?;
    std::fs::write(json, serde_json::to_vec_pretty(&comparison).map_err(|error| error.to_string())?)
        .map_err(|error| format!("{json}: {error}"))?;
    std::fs::write(markdown, fujimod_xm1::device_stores::table(&comparison)).map_err(|error| format!("{markdown}: {error}"))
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
