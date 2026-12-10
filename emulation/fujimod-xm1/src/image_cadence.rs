//! Checks a saclac census of live view at idle, taken with
//! `emulation/image-cadence-diagnostic.json`, against one output frame and one
//! statistics record per frame. Frames are image-input interrupts (`input`)
//! from the first output programming (`program`) on. Each frame interval must
//! program the output, stock's pool counters (`counters`: refills, then output
//! completions) may lag by at most one, every output-channel and statistics
//! node completes once per frame and refuses no edge, and, for stock, the
//! scanout record read at each `promote` (`shadow`) advances through its buffers.
use fujimod_xm1::image_pipeline::ImagePipeline;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "fujimod-xm1-image-cadence check stock|owned CENSUS_JSON VERDICT_JSON";
const MIN_FRAMES: u64 = 32;
/// Completions may trail frames by the transfer in flight plus a window edge.
const FRAME_SLACK: u64 = 2;
const MAX_LAG: u32 = 1;
/// Stock's live-view scanout rotates through four display records.
const DISPLAY_RECORDS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Role {
    Stock,
    Owned,
}

#[derive(Deserialize)]
struct Census {
    diagnostic: Option<Diagnostic>,
    image_pipeline: Option<ImagePipeline>,
    error: Option<String>,
    machine_failure: Option<String>,
}

#[derive(Deserialize)]
struct Diagnostic {
    reads: Vec<Read>,
    hits: Vec<Hit>,
    hit_overflow: u64,
}

#[derive(Deserialize)]
struct Read {
    label: String,
    bytes: u32,
}

#[derive(Deserialize)]
struct Hit {
    label: String,
    board_tick: u64,
    memory: Vec<String>,
}

#[derive(Debug, Serialize)]
struct Verdict {
    schema: u32,
    role: Role,
    frames: u64,
    first_program_tick: Option<u64>,
    unprogrammed_frames: u64,
    max_lag: Option<u32>,
    display: Option<Display>,
    image_pipeline: Option<ImagePipeline>,
    failures: Vec<String>,
}

#[derive(Debug, Serialize)]
struct Display {
    samples: usize,
    records: usize,
    advances: usize,
}

fn word(hex: &str, offset: usize) -> Result<u32, String> {
    let digits = hex.get(offset * 2..offset * 2 + 8).ok_or("a diagnostic read is shorter than its word")?;
    let mut bytes = [0; 4];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16).map_err(|_| "a diagnostic read is not hexadecimal")?;
    }
    Ok(u32::from_le_bytes(bytes))
}

fn read_index(diagnostic: &Diagnostic, label: &str, bytes: u32) -> Result<usize, String> {
    diagnostic.reads.iter().position(|read| read.label == label && read.bytes == bytes)
        .ok_or_else(|| format!("the diagnostic does not read {label} ({bytes} bytes)"))
}

fn check(role: Role, census: &Census) -> Result<Verdict, String> {
    let diagnostic = census.diagnostic.as_ref().ok_or("the census has no diagnostic")?;
    let counters = read_index(diagnostic, "counters", 8)?;
    let shadow = read_index(diagnostic, "shadow", 4)?;
    let mut failures = Vec::new();
    if let Some(error) = &census.error { failures.push(format!("census error: {error}")); }
    if let Some(failure) = &census.machine_failure { failures.push(format!("machine failure: {failure}")); }
    if diagnostic.hit_overflow != 0 { failures.push(format!("{} diagnostic hits overflowed", diagnostic.hit_overflow)); }
    let first_program_tick = diagnostic.hits.iter().find(|hit| hit.label == "program").map(|hit| hit.board_tick);
    let window: Vec<&Hit> = diagnostic.hits.iter().filter(|hit| first_program_tick.is_some_and(|start| hit.board_tick >= start)).collect();
    let frames = window.iter().filter(|hit| hit.label == "input").count() as u64;
    if frames < MIN_FRAMES { failures.push(format!("{frames} live-view frames, fewer than {MIN_FRAMES}")); }
    let mut unprogrammed_frames = 0;
    let mut programmed = true;
    for hit in &window {
        match hit.label.as_str() {
            "input" => {
                if !programmed { unprogrammed_frames += 1; }
                programmed = false;
            }
            "program" => programmed = true,
            _ => {}
        }
    }
    if unprogrammed_frames != 0 { failures.push(format!("{unprogrammed_frames} frames without output programming")); }
    let mut max_lag = None;
    for hit in window.iter().filter(|hit| matches!(hit.label.as_str(), "input" | "program")) {
        let read = hit.memory.get(counters).ok_or("a hit lacks its counters read")?;
        let lag = word(read, 0)?.wrapping_sub(word(read, 4)?);
        max_lag = max_lag.max(Some(lag));
    }
    if let Some(lag) = max_lag.filter(|lag| *lag > MAX_LAG) {
        failures.push(format!("output completions lag refills by {lag}, more than {MAX_LAG}"));
    }
    let display = match role {
        Role::Owned => None,
        Role::Stock => {
            let records = window.iter().filter(|hit| hit.label == "promote")
                .map(|hit| hit.memory.get(shadow).ok_or("a hit lacks its shadow read").and_then(|read| word(read, 0).map_err(|_| "a shadow read is malformed")))
                .collect::<Result<Vec<u32>, _>>()?;
            let display = Display {
                samples: records.len(),
                records: records.iter().collect::<BTreeSet<_>>().len(),
                advances: records.windows(2).filter(|pair| pair[0] != pair[1]).count(),
            };
            if display.records < DISPLAY_RECORDS {
                failures.push(format!("the scanout showed {} records, fewer than {DISPLAY_RECORDS}", display.records));
            }
            if (display.advances as u64) + FRAME_SLACK < frames {
                failures.push(format!("the scanout advanced {} times in {frames} frames", display.advances));
            }
            Some(display)
        }
    };
    match &census.image_pipeline {
        None => failures.push("the census has no image-pipeline counts".into()),
        Some(pipeline) => {
            for kind in ["output-channel", "statistics"] {
                if !pipeline.nodes.iter().any(|node| node.kind == kind) { failures.push(format!("no {kind} node was counted")); }
            }
            for node in &pipeline.nodes {
                if node.refused != 0 { failures.push(format!("{} refused {} frame edges", node.node, node.refused)); }
                if node.latched > node.completed + 1 {
                    failures.push(format!("{} completed {} of {} latched transfers", node.node, node.completed, node.latched));
                }
                if node.completed + FRAME_SLACK < frames {
                    failures.push(format!("{} completed {} transfers in {frames} frames", node.node, node.completed));
                }
            }
        }
    }
    Ok(Verdict {
        schema: 1, role, frames, first_program_tick, unprogrammed_frames, max_lag, display,
        image_pipeline: census.image_pipeline.clone(), failures,
    })
}

fn run(role: &str, census: &Path, verdict: &Path) -> Result<bool, String> {
    let role: Role = serde_json::from_value(serde_json::Value::String(role.into())).map_err(|_| USAGE.to_owned())?;
    let bytes = std::fs::read(census).map_err(|error| format!("{}: {error}", census.display()))?;
    let census: Census = serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", census.display()))?;
    let result = check(role, &census)?;
    let passed = result.failures.is_empty();
    let mut text = serde_json::to_vec_pretty(&result).map_err(|error| error.to_string())?;
    text.push(b'\n');
    std::fs::write(verdict, text).map_err(|error| format!("{}: {error}", verdict.display()))?;
    for failure in &result.failures { eprintln!("image cadence: {failure}"); }
    println!("image cadence {}: {} frames, {}", census_role(role), result.frames, if passed { "PASS" } else { "FAIL" });
    Ok(passed)
}

fn census_role(role: Role) -> &'static str {
    match role {
        Role::Stock => "stock",
        Role::Owned => "owned",
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.as_slice() {
        [command, role, census, verdict] if command == "check" => run(role, Path::new(census), Path::new(verdict)),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("image-cadence: {error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_xm1::image_pipeline::NodeEdges;

    const FRAME: u64 = 400_000;
    const BUFFERS: [u32; 4] = [0x0338_6000, 0x0342_ec00, 0x034d_7800, 0x0358_0400];

    fn hex(words: &[u32]) -> String {
        words.iter().flat_map(|word| word.to_le_bytes()).map(|byte| format!("{byte:02x}")).collect()
    }

    fn hit(label: &str, board_tick: u64, refills: u32, completions: u32, shadow: u32) -> Hit {
        Hit { label: label.into(), board_tick, memory: vec![hex(&[refills, completions]), hex(&[shadow])] }
    }

    /// FRAMES frames of stock's live view; COMPLETIONS(frame) gives the output
    /// completions counted by then and SHOWN(frame) the scanout record.
    fn census(frames: u32, completions: impl Fn(u32) -> u32, shown: impl Fn(u32) -> u32, completed: u64) -> Census {
        let mut hits = Vec::new();
        for frame in 0..frames {
            let tick = u64::from(frame) * FRAME;
            let done = completions(frame);
            hits.push(hit("input", tick + 87_954, frame, done, shown(frame)));
            hits.push(hit("program", tick + 88_400, frame + 1, done, shown(frame)));
            hits.push(hit("program", tick + 88_420, frame + 1, done, shown(frame)));
            hits.push(hit("promote", tick + 287_997, frame + 1, done, shown(frame)));
        }
        let node = |name: &str, kind: &str| NodeEdges {
            node: name.into(), kind: kind.into(), latched: completed + 1, refused: 0, completed,
        };
        Census {
            diagnostic: Some(Diagnostic {
                reads: vec![Read { label: "counters".into(), bytes: 8 }, Read { label: "shadow".into(), bytes: 4 }],
                hits,
                hit_overflow: 0,
            }),
            image_pipeline: Some(ImagePipeline {
                nodes: vec![node("statistics", "statistics"), node("image_output_0", "output-channel"), node("image_output_1", "output-channel")],
                refused_edges: 0,
                flagged: false,
            }),
            error: None,
            machine_failure: None,
        }
    }

    #[test]
    fn one_completion_per_frame_and_a_rotating_scanout_pass() {
        let healthy = census(40, |frame| frame, |frame| BUFFERS[frame as usize % 4], 40);
        let verdict = check(Role::Stock, &healthy).unwrap();
        assert_eq!(verdict.failures, Vec::<String>::new());
        assert_eq!((verdict.frames, verdict.max_lag), (39, Some(1)));
    }

    #[test]
    fn half_rate_completions_and_a_held_scanout_fail() {
        let mut stalled = census(40, |frame| frame / 2, |_| BUFFERS[0], 20);
        let pipeline = stalled.image_pipeline.as_mut().unwrap();
        pipeline.nodes[1].refused = 20;
        let verdict = check(Role::Stock, &stalled).unwrap();
        let failures = verdict.failures.join("\n");
        assert!(failures.contains("output completions lag refills by 21"), "{failures}");
        assert!(failures.contains("the scanout showed 1 records"), "{failures}");
        assert!(failures.contains("image_output_0 refused 20 frame edges"), "{failures}");
        assert!(failures.contains("statistics completed 20 transfers in 39 frames"), "{failures}");
        assert!(!check(Role::Owned, &stalled).unwrap().failures.iter().any(|failure| failure.contains("scanout")));
    }

    #[test]
    fn a_frame_without_output_programming_fails() {
        let mut gap = census(40, |frame| frame, |frame| BUFFERS[frame as usize % 4], 40);
        let hits = &mut gap.diagnostic.as_mut().unwrap().hits;
        hits.retain(|hit| !(hit.label == "program" && (20 * FRAME..21 * FRAME).contains(&hit.board_tick)));
        let failures = check(Role::Owned, &gap).unwrap().failures;
        assert_eq!(failures, ["1 frames without output programming"]);
    }
}
