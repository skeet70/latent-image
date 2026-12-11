//! Statistical instruction profile, a diagnostic. With `XM1_PC_PROFILE=DIR` the machine runs each window in steps of
//! `XM1_PC_PROFILE_STEP` instructions (default 2,000) and charges every core's instructions in a step to the core's PC,
//! processor mode and running task (the device-store log's current-task word) at the step's end. Every `SEGMENT`
//! machine instructions it appends one JSON line to `DIR/pc-profile-PID-N.jsonl`: the machine instructions, board ticks
//! and per-core instruction counts at the segment's bounds, and the charged rows `[core, pc, mode, task, instructions]`
//! (task 0: the word names no task node). Exact execution keeps partial slices across steps, so the profiled run
//! executes as an unprofiled one. With `XM1_PC_PROFILE_RAM_AT=N` and `XM1_PC_PROFILE_RAM_PLAN=PLAN` (a trace-tool
//! read plan) it also writes each plan window, read through core 0's view at the first step ending at or past machine
//! instruction N, as `DIR/ram-at-N/000-ADDRESS.bin`, the file layout of a read-ram receipt's `ram` directory, and the machine
//! instructions, ticks and core counts there as `DIR/ram-at-N.json`.

use crate::device_stores::{TASK_CELLS, task_id};
use fujimod_emulator::session::Session;
use fujimod_emulator_cpu::{Register, arm};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const SEGMENT: u64 = 10_000_000;
const DEFAULT_STEP: u64 = 2_000;

static PROFILES: AtomicU32 = AtomicU32::new(0);

pub struct Collector {
    path: PathBuf,
    snapshot: Option<Snapshot>,
    step: u64,
    rows: HashMap<(usize, u32, u32, u32), u64>,
    start: Bounds,
    latest: Bounds,
}

struct Snapshot {
    at: u64,
    directory: PathBuf,
    windows: Vec<(u32, usize)>,
}

#[derive(serde::Deserialize)]
struct Plan {
    windows: Vec<PlanWindow>,
}

#[derive(serde::Deserialize)]
struct PlanWindow {
    address: String,
    length: usize,
}

#[derive(Clone)]
struct Bounds {
    instructions: u64,
    ticks: u64,
    cores: Vec<u64>,
}

impl Bounds {
    fn of(session: &Session) -> Self {
        let cores = session.board.instruction_counts();
        Self { instructions: cores.iter().sum(), ticks: session.board.now(), cores }
    }
}

impl Collector {
    pub(crate) fn from_environment(session: &Session) -> Result<Option<Self>, String> {
        let Some(directory) = std::env::var_os("XM1_PC_PROFILE") else { return Ok(None) };
        let step = match std::env::var("XM1_PC_PROFILE_STEP") {
            Ok(text) => text.parse::<u64>().ok().filter(|step| *step > 0).ok_or("XM1_PC_PROFILE_STEP must be a positive count")?,
            Err(_) => DEFAULT_STEP,
        };
        if session.board.instruction_counts().len() > TASK_CELLS.len() {
            return Err("the PC profile names task cells for two cores".into());
        }
        std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", Path::new(&directory).display()))?;
        let index = PROFILES.fetch_add(1, Ordering::Relaxed);
        let path = Path::new(&directory).join(format!("pc-profile-{}-{index}.jsonl", std::process::id()));
        std::fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let snapshot = match (std::env::var("XM1_PC_PROFILE_RAM_AT"), std::env::var_os("XM1_PC_PROFILE_RAM_PLAN")) {
            (Ok(at), Some(plan)) => {
                let at = at.parse::<u64>().map_err(|_| "XM1_PC_PROFILE_RAM_AT must be an instruction count")?;
                let text = std::fs::read(&plan).map_err(|error| format!("{}: {error}", Path::new(&plan).display()))?;
                let plan: Plan = serde_json::from_slice(&text).map_err(|error| format!("read plan: {error}"))?;
                let windows = plan.windows.iter().map(|window| {
                    let digits = window.address.strip_prefix("0x").ok_or("read plan address lacks 0x")?;
                    let address = u32::from_str_radix(digits, 16).map_err(|_| "read plan address is not hex")?;
                    Ok((address, window.length))
                }).collect::<Result<_, String>>()?;
                Some(Snapshot { at, directory: Path::new(&directory).join(format!("ram-at-{at}")), windows })
            }
            (Err(_), None) => None,
            _ => return Err("XM1_PC_PROFILE_RAM_AT and XM1_PC_PROFILE_RAM_PLAN go together".into()),
        };
        let start = Bounds::of(session);
        Ok(Some(Self { path, snapshot, step, rows: HashMap::new(), latest: start.clone(), start }))
    }

    /// Runs the board to machine instruction `end` (or board tick `until`) in profile steps; returns early where the
    /// board does, at a stop it reports to the machine's loop.
    pub(crate) fn run_window(&mut self, session: &mut Session, end: u64, quantum: usize, until: Option<u64>) -> Result<(), String> {
        loop {
            let before = Bounds::of(session);
            if before.instructions >= end || until.is_some_and(|tick| before.ticks >= tick) {
                return Ok(());
            }
            let target = end.min(before.instructions.saturating_add(self.step));
            session.board.run_window(target, quantum, None, until)?;
            let after = self.sample(session)?;
            if self.snapshot.as_ref().is_some_and(|snapshot| after.instructions >= snapshot.at) {
                let snapshot = self.snapshot.take().ok_or("RAM snapshot disappeared")?;
                std::fs::create_dir_all(&snapshot.directory).map_err(|error| format!("{}: {error}", snapshot.directory.display()))?;
                for (address, length) in snapshot.windows {
                    let mut bytes = vec![0; length];
                    session.board.read_memory(0, u64::from(address), &mut bytes)?;
                    let path = snapshot.directory.join(format!("000-{address:08x}.bin"));
                    std::fs::write(&path, &bytes).map_err(|error| format!("{}: {error}", path.display()))?;
                }
                let bounds = serde_json::json!({"instructions": after.instructions, "ticks": after.ticks, "cores": after.cores});
                let path = snapshot.directory.with_extension("json");
                std::fs::write(&path, bounds.to_string()).map_err(|error| format!("{}: {error}", path.display()))?;
            }
            if after.instructions >= SEGMENT * (self.start.instructions / SEGMENT + 1) {
                self.flush()?;
            }
            if after.instructions < target && !until.is_some_and(|tick| after.ticks >= tick) {
                return Ok(());
            }
        }
    }

    fn sample(&mut self, session: &Session) -> Result<Bounds, String> {
        let after = Bounds::of(session);
        for (core, (&count, &last)) in after.cores.iter().zip(&self.latest.cores).enumerate() {
            let ran = count - last;
            if ran == 0 {
                continue;
            }
            let pc = session.board.read_register(core, Register::Pc)? as u32;
            let mode = session.board.read_register(core, Register::Arm32(arm::Register::Cpsr))? as u32 & 0x1f;
            let mut word = [0; 4];
            session.board.read_memory(core, u64::from(TASK_CELLS[core].0), &mut word)?;
            let task = task_id(core, u32::from_le_bytes(word)).unwrap_or(0);
            *self.rows.entry((core, pc, mode, task)).or_default() += ran;
        }
        self.latest = after.clone();
        Ok(after)
    }

    fn flush(&mut self) -> Result<(), String> {
        let (start, end) = (&self.start, &self.latest);
        let mut rows: Vec<_> = self.rows.drain().map(|((core, pc, mode, task), count)| (core, pc, mode, task, count)).collect();
        rows.sort_unstable();
        let mut line = serde_json::to_vec(&serde_json::json!({
            "instructions": [start.instructions, end.instructions], "ticks": [start.ticks, end.ticks],
            "cores": start.cores.iter().zip(&end.cores).map(|(from, to)| [*from, *to]).collect::<Vec<_>>(),
            "rows": rows,
        })).map_err(|error| error.to_string())?;
        line.push(b'\n');
        std::fs::OpenOptions::new().append(true).open(&self.path).and_then(|mut file| file.write_all(&line))
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        self.start = self.latest.clone();
        Ok(())
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        if !self.rows.is_empty() {
            if let Err(error) = self.flush() {
                eprintln!("pc profile: {error}");
            }
        }
    }
}
