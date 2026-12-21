//! Writes each host scenario into DIR: `NAME.samples` (seconds and lamp level per video frame), `NAME.stores.jsonl`
//! (the lamp stores in FujiMod's raw device-store form, board ticks at 12 MHz), `NAME.frames` (the encoder's frames,
//! one per line as hex words, the last possibly cut short) and `NAME.calibration` (W0's half-bit lengths in ticks).

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, dir] = args.as_slice() else {
        eprintln!("usage: witness-scenarios DIR");
        std::process::exit(2);
    };
    let dir = Path::new(dir);
    for scenario in xm1_witness::scenarios::all() {
        let mut samples = String::new();
        for (at, lit) in &scenario.samples {
            writeln!(samples, "{at:.4} {}", *lit as u8).unwrap();
        }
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
        std::fs::write(dir.join(format!("{}.samples", scenario.name)), samples).unwrap();
        std::fs::write(dir.join(format!("{}.frames", scenario.name)), frames).unwrap();
        let calibration: Vec<String> = scenario.calibration.iter().map(u32::to_string).collect();
        std::fs::write(dir.join(format!("{}.calibration", scenario.name)), calibration.join(" ") + "\n").unwrap();
    }
}
