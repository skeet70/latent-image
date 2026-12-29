//! witness-scenarios DIR HALF...: writes each route streaming at HALF ticks a half-bit into DIR/HALF, and `c1-cut`
//! and `c1-refusal` into DIR. Per route: `NAME.stores.jsonl` (the lamp stores in FujiMod's raw device-store form, board ticks at
//! 12 MHz), `NAME.frames` (the encoder's frames, one per line as hex words, the last possibly cut short) and
//! `NAME.calibration` (W0's half-bit lengths in ticks).

use std::fmt::Write as _;
use std::path::Path;

use xm1_witness::scenarios::{self, Scenario};

fn write(dir: &Path, scenario: &Scenario) {
    let mut stores = String::new();
    for (at, value) in &scenario.stores {
        let tick = (at * 12.0e6) as u64;
        writeln!(stores, "{{\"address\":\"0xfff893c0\",\"value\":\"{value:#x}\",\"size\":4,\"window\":[0,0,{tick},{tick}]}}").unwrap();
    }
    std::fs::write(dir.join(format!("{}.stores.jsonl", scenario.name)), stores).unwrap();
    let mut frames = String::new();
    for words in &scenario.frames {
        let line: Vec<String> = words.iter().map(|word| format!("{word:08x}")).collect();
        writeln!(frames, "{}", line.join(" ")).unwrap();
    }
    std::fs::write(dir.join(format!("{}.frames", scenario.name)), frames).unwrap();
    let calibration: Vec<String> = scenario.calibration.iter().map(u32::to_string).collect();
    std::fs::write(dir.join(format!("{}.calibration", scenario.name)), calibration.join(" ") + "\n").unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(dir), halves) = (args.get(1), &args[2.min(args.len())..]) else {
        eprintln!("usage: witness-scenarios DIR HALF...");
        std::process::exit(2);
    };
    let dir = Path::new(dir);
    for half in halves {
        let Ok(ticks) = half.parse::<u32>() else {
            eprintln!("bad half-bit length {half}");
            std::process::exit(2);
        };
        let at = dir.join(half);
        std::fs::create_dir_all(&at).unwrap();
        for scenario in scenarios::at(ticks) {
            write(&at, &scenario);
        }
    }
    write(dir, &scenarios::c1_cut());
    write(dir, &scenarios::c1_refusal());
}
