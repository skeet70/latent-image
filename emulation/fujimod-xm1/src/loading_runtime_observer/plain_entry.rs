use super::{Contract, Digest, FileIdentity, LIMIT, identity, registers, require, state, words};
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator_cpu::Register;
use fujimod_xm1::{bridge::write, machine::{Machine, RunOutcome}, provenance::Guest, run};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{num::NonZeroUsize, path::Path};

const PLAIN_BYTES: usize = 0x360000;
const START: Guest = Guest(0x1100000);
const EXTENT_BYTES: usize = 0xac5a0;
const ALIAS: u32 = 0x4000_0000;
const RETAINED_REPORTER: Guest = Guest(0x73b924);
const READY_BYTES: u32 = 0xc0000;
const CONSUMER: Guest = Guest(0x110f9d8);
const WORKER_RETURN: Guest = Guest(0x73be60);
const EXTENT_DONE: u32 = 0x61c1c0;

#[derive(Serialize)]
struct Boundary { pc: Guest, core: usize, instructions: u64, tick: u64 }

fn stop(machine: &mut Machine) -> Result<Boundary, String> {
    let remaining = LIMIT.checked_sub(machine.instructions()).ok_or("plain entry exceeded boot bound")?;
    require(remaining != 0 && machine.run(remaining) == RunOutcome::Stopped, "plain entry did not reach a source boundary")?;
    let hit = machine.traces.hits.pop().ok_or("plain entry stop has no hit")?;
    require(machine.traces.hits.is_empty(), "plain entry stopped at multiple sites")?;
    Ok(Boundary { pc: Guest(machine.session.board.read_register(hit.core, Register::Pc)? as u32),
        core: hit.core, instructions: machine.instructions(), tick: machine.session.board.now() })
}

fn watch(machine: &Machine, kinds: WatchKinds) -> Result<Box<MemoryWatch>, String> {
    let start = u64::from(START.0);
    machine.session.board.memory_watch_begin_classified(vec![WatchRange { start, end: start + EXTENT_BYTES as u64, kinds }],
        64, run::memory_maps(&machine.document)?, ViewPolicy::Fixed)
}

fn finish(machine: &Machine, mut watch: Box<MemoryWatch>, output: &Path) -> Result<Value, String> {
    let captured = watch.records.borrow().state();
    machine.session.board.memory_watch_end(&mut watch)?;
    save(output, &captured)?;
    require(captured["enabled"] == true && captured["views"] == "fixed" && captured["violation"].is_null(), "plain extent lost fixed-view coverage")?;
    Ok(captured)
}

fn save(output: &Path, value: &Value) -> Result<(), String> {
    write(output, &serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?)
}

fn verify_extent(machine: &Machine, expected: &[u8]) -> Result<(), String> {
    let mut bytes = vec![0; expected.len()];
    let board = &machine.session.board;
    board.read_physical(u64::from(START.0), &mut bytes)?;
    require(bytes == expected, "plain extent physical bytes differ from staged raw image")?;
    for core in 0..2 {
        for address in [START.0, START.0 | ALIAS] {
            board.read_memory(core, u64::from(address), &mut bytes)?;
            require(bytes == expected, "plain extent processor view differs from staged raw image")?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Fetch { source: String, physical: u32, core: usize, pc: u32, instructions: u64 }

pub(super) fn observe(
    machine: &mut Machine, task: Guest, reporter: Guest, contract: &Contract, update: FileIdentity, source: &Path, output: &Path,
) -> Result<(), String> {
    let (plain, source) = identity(source)?;
    require(plain.len() == PLAIN_BYTES && source.sha256 == contract.candidate_plain_sha256,
        "plain extent source is not the selected DAT's staged raw image")?;
    let expected = &plain[..EXTENT_BYTES];
    let sites = [(task,"task60-entry"), (reporter,"plain-progress"), (RETAINED_REPORTER,"retained-reporter"), (CONSUMER,"extent-0-hook")];
    machine.traces.bound_full_registers(NonZeroUsize::new(64).unwrap());
    machine.traces.stop_labels = sites.iter().map(|&(_, label)| label.to_owned()).collect();
    machine.traces.arm(&machine.session, sites.into_iter().flat_map(|(addr, label)| {
        [addr.0, addr.0 | ALIAS].map(|pc| (pc, label.to_owned()))
    }).collect())?;
    let started = stop(machine)?;
    require(started.pc.0 & !ALIAS == task.0 && started.core == 0, "Task60 did not precede the watched plain boundaries")?;
    machine.traces.remove_sites(&machine.session, &[task, Guest(task.0 | ALIAS)])?;
    let early = watch(machine, WatchKinds::CPU_FETCH)?;
    let committed = (|| -> Result<Boundary, String> {
        loop {
            let boundary = stop(machine)?;
            require(boundary.pc.0 & !ALIAS != RETAINED_REPORTER.0, "linked Task60 reached retained plain progress")?;
            require(boundary.pc.0 & !ALIAS == reporter.0, "plain consumer entered before sufficient progress")?;
            let regs = registers(machine, boundary.core)?;
            if regs.r[0] < READY_BYTES { continue; }
            require(boundary.core == 0 && regs.r[0] == READY_BYTES && (contract.body_start.0..contract.body_start.0 + contract.body_bytes).contains(&(regs.lr.0 & !ALIAS)),
                "first sufficient progress is not from the linked plain producer")?;
            let snapshot = state(machine)?;
            require(snapshot.task == 60 && snapshot.busy == 1 && snapshot.latches[3] == 0, "plain command is not in flight at sufficient progress")?;
            return Ok(boundary);
        }
    })();
    let early = finish(machine, early, &output.join("plain-before-progress.json"));
    let committed = committed?;
    let early = early?;
    require(early["records"].as_array().is_some_and(Vec::is_empty), "plain extent was fetched before sufficient progress")?;
    verify_extent(machine, expected)?;
    machine.traces.remove_sites(&machine.session, &[reporter, Guest(reporter.0 | ALIAS)])?;
    let interval = watch(machine, WatchKinds::CPU_FETCH.union(WatchKinds::WRITES))?;
    let consumer = stop(machine);
    let capture = finish(machine, interval, &output.join("plain-progress-to-entry.json"));
    let consumer = consumer?;
    let capture = capture?;
    require(consumer.pc.0 & !ALIAS != RETAINED_REPORTER.0, "linked Task60 reached retained plain progress after sufficient progress")?;
    require(consumer.pc.0 & !ALIAS == CONSUMER.0 && consumer.instructions > committed.instructions
        && registers(machine, consumer.core)?.lr.0 & !ALIAS == WORKER_RETURN.0 && words(machine, EXTENT_DONE, 1)? == [0],
        "first plain candidate entry is not the retained extent-0 worker handoff")?;
    let fetches: Vec<Fetch> = serde_json::from_value(capture["records"].clone()).map_err(|error| error.to_string())?;
    require(fetches.len() <= 1 && fetches.iter().all(|fetch| fetch.source == "cpu-fetch" && fetch.physical == CONSUMER.0
        && fetch.core == consumer.core && fetch.pc == consumer.pc.0 && fetch.instructions == consumer.instructions),
        "plain extent changed or had an earlier fetch after sufficient progress")?;
    verify_extent(machine, expected)?;
    let status = state(machine)?;
    save(&output.join("plain-first-entry.json"), &json!({"passed":true,"schema":1,"update":update,"source":source,
        "extent_bytes":EXTENT_BYTES,"extent_sha256":Digest::of(expected),"ready_bytes":READY_BYTES,"watch_start":started,
        "committed":committed,"consumer":consumer,"consumer_command_done":status.latches[3],"consumer_loader_busy":status.busy,
        "boundary_fetch_rows":fetches.len(),"physical_admission":false}))
}
