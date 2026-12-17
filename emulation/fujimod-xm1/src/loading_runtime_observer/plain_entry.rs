use super::{Contract, Digest, Entry, FileIdentity, LIMIT, identity, registers, require, state, words};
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
const FINAL_START: Guest = Guest(0x11e0000);
const FINAL_BYTES: usize = 0x26a5e0;
const FINAL_DONE: u32 = 0x61c1f0;
const FINAL_ID: u32 = 3;
const NOTICE: u32 = 0x73b760;
const PREFIX_RECEIVED: u32 = 0x73bd24;
const HOOK_CALL: u32 = 0x73be5c;
const RELEASE_CALL: u32 = 0x73be78;
const RELEASE_RETURN: u32 = 0x73be7c;
const CALLBACK_CALL: u32 = 0x73beac;
const NEXT_RECEIVE: u32 = 0x73bd10;
const RETAINED_RECEIVE: u32 = 0x725318;
const FINAL_CYCLE: u32 = 0x0700_0000 | PLAIN_BYTES as u32;
const PROGRESS_MESSAGE: u32 = 0x5f3c6f00;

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

fn verify_extent(machine: &Machine, start: Guest, expected: &[u8]) -> Result<(), String> {
    let mut bytes = vec![0; expected.len()];
    let board = &machine.session.board;
    board.read_physical(u64::from(start.0), &mut bytes)?;
    require(bytes == expected, "plain extent physical bytes differ from staged raw image")?;
    for core in 0..2 {
        for address in [start.0, start.0 | ALIAS] {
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
    verify_extent(machine, START, expected)?;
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
    verify_extent(machine, START, expected)?;
    let status = state(machine)?;
    save(&output.join("plain-first-entry.json"), &json!({"passed":true,"schema":1,"update":update,"source":source,
        "extent_bytes":EXTENT_BYTES,"extent_sha256":Digest::of(expected),"ready_bytes":READY_BYTES,"watch_start":started,
        "committed":committed,"consumer":consumer,"consumer_command_done":status.latches[3],"consumer_loader_busy":status.busy,
        "boundary_fetch_rows":fetches.len(),"physical_admission":false}))?;
    machine.traces.remove_sites(&machine.session, &[CONSUMER, Guest(CONSUMER.0 | ALIAS)])?;
    let offset = (FINAL_START.0 - START.0) as usize;
    final_publication(machine, contract, &update, &plain[offset..offset + FINAL_BYTES], output)
}

struct Notice { entry: Boundary, continuation: Guest, stack: Guest }
struct Cycle { received: Boundary, frame: u32 }

fn final_publication(
    machine: &mut Machine, contract: &Contract, update: &FileIdentity, expected: &[u8], output: &Path,
) -> Result<(), String> {
    let hooks = expected.chunks_exact(4).take(16).map(|bytes| u32::from_le_bytes(bytes.try_into().expect("hook word")))
        .take_while(|&pc| pc != 0).collect::<Vec<_>>();
    require(!hooks.is_empty() && hooks.len() < 16, "staged final extent has no bounded hook list")?;
    let sites = [
        (NOTICE, "notice"), (PREFIX_RECEIVED, "prefix"), (HOOK_CALL, "hook"),
        (WORKER_RETURN.0, "hook-return"), (RELEASE_CALL, "release"), (RELEASE_RETURN, "release-return"),
        (CALLBACK_CALL, "deferred-callback"), (NEXT_RECEIVE, "next-receive"),
    ];
    machine.traces.add_sites(&machine.session, sites.into_iter().flat_map(|(pc, label)| {
        [pc, pc | ALIAS].map(|address| (address, label.to_owned()))
    }).collect())?;
    let mut notice: Option<Notice> = None;
    let mut wake = None;
    let mut cycle: Option<Cycle> = None;
    let mut returned_hooks = 0;
    let mut pending_hook = false;
    let mut release = None;
    let mut released = None;
    let mut callbacks = 0;
    let mut handback = None;
    let mut cycle_published = None;
    let receipt = &contract.plain_receipt;
    let worker = contract.entries.iter().find(|export| export.kind == Entry::WorkerReceive).ok_or("owned worker receive absent")?;
    for _ in 0..256 {
        let at = stop(machine)?;
        let pc = at.pc.0 & !ALIAS;
        let regs = registers(machine, at.core)?;
        if notice.as_ref().is_some_and(|sent| at.pc == sent.continuation) {
            let sent = notice.as_ref().expect("bound notice");
            require(wake.is_none() && at.core == sent.entry.core && regs.sp == sent.stack && regs.r[0] == 0,
                "final notice did not return accepted to its original producer frame")?;
            machine.traces.remove_sites(&machine.session, &[at.pc])?;
            wake = Some(at);
        } else {
            match pc {
                NOTICE if regs.r[0] == PROGRESS_MESSAGE & 0xffff && words(machine, regs.r[2], 1)? == [PLAIN_BYTES as u32] => {
                    require(notice.is_none() && at.core == 0 && regs.r[1] == 4 && words(machine, FINAL_DONE, 1)? == [0]
                        && words(machine, receipt.final_offer.0, 1)? == [PLAIN_BYTES as u32]
                        && words(machine, receipt.final_cycle.0, 1)? == [0]
                        && (contract.body_start.0..contract.body_start.0 + contract.body_bytes).contains(&(regs.lr.0 & !ALIAS)),
                        "final notice did not originate in the linked producer with a pending extent")?;
                    machine.traces.add_sites(&machine.session, [(regs.lr.0, "final-notice-return".to_owned())].into())?;
                    notice = Some(Notice { entry: at, continuation: regs.lr, stack: regs.sp });
                }
                PREFIX_RECEIVED if regs.r[3] == PROGRESS_MESSAGE & 0xffff => {
                    let frame = regs.r[11];
                    let prefix = frame.checked_sub(0x38).ok_or("Task95 receive frame underflows")?;
                    if words(machine, prefix, 1)? == [PLAIN_BYTES as u32] {
                        require(notice.is_some() && cycle.is_none() && at.core == 0 && regs.r[0] == 0
                            && words(machine, prefix + 8, 2)? == [PROGRESS_MESSAGE, 4]
                            && words(machine, FINAL_DONE, 1)? == [0], "final notice did not reach the Task95 receive frame")?;
                        verify_extent(machine, FINAL_START, expected)?;
                        cycle = Some(Cycle { received: at, frame });
                    }
                }
                HOOK_CALL | RELEASE_CALL | RELEASE_RETURN | CALLBACK_CALL if regs.r[7] == FINAL_ID => {
                    let received = cycle.as_ref().ok_or("final extent entered before its worker prefix")?;
                    require(at.core == received.received.core && regs.r[11] == received.frame && handback.is_none(),
                        "final extent event is outside its receive cycle")?;
                    match pc {
                        HOOK_CALL => {
                            require(!pending_hook && hooks.get(returned_hooks) == Some(&regs.r[3])
                                && words(machine, FINAL_DONE, 1)? == [0], "final extent ran a wrong or already published hook")?;
                            pending_hook = true;
                        }
                        RELEASE_CALL => {
                            require(!pending_hook && returned_hooks == hooks.len() && regs.r[0] == 0x47
                                && regs.r[4] & !ALIAS == FINAL_DONE - 0x10 && words(machine, FINAL_DONE, 1)? == [1]
                                && release.is_none(), "final extent release did not follow every hook and the done store")?;
                            release = Some(at);
                        }
                        RELEASE_RETURN => {
                            require(release.is_some() && released.is_none() && regs.r[0] == 0,
                                "final extent resource did not successfully return")?;
                            released = Some(at);
                        }
                        _ => {
                            require(released.is_some() && regs.r[4] < 0x100 && regs.r[4] % 8 == 0 && regs.r[5] == 0x914838
                                && words(machine, regs.r[5] + regs.r[4], 2)? == [4, 0],
                                "final extent callback slot was not cleared after release")?;
                            callbacks += 1;
                        }
                    }
                }
                p if p == WORKER_RETURN.0 && regs.r[7] == FINAL_ID => {
                    let received = cycle.as_ref().ok_or("final hook returned without a worker prefix")?;
                    require(pending_hook && at.core == received.received.core && regs.r[11] == received.frame,
                        "final hook did not return to its original worker frame")?;
                    pending_hook = false;
                    returned_hooks += 1;
                }
                NEXT_RECEIVE if cycle.is_some() && handback.is_none() => {
                    let received = cycle.as_ref().expect("bound worker cycle");
                    require(released.is_some() && at.core == received.received.core && regs.r[11] == received.frame
                        && words(machine, receipt.final_cycle.0, 1)? == [0]
                        && words(machine, EXTENT_DONE, 1)? == [1] && words(machine, EXTENT_DONE + 24, 1)? == [1]
                        && words(machine, FINAL_DONE, 1)? == [1], "worker returned to receive with an incomplete final extent")?;
                    verify_extent(machine, FINAL_START, expected)?;
                    machine.traces.add_sites(&machine.session, [RETAINED_RECEIVE, RETAINED_RECEIVE | ALIAS]
                        .map(|address| (address, "retained-receive".to_owned())).into())?;
                    handback = Some(at);
                }
                RETAINED_RECEIVE if handback.is_some() && regs.r[0] == 95 => {
                    let caller = regs.lr.0 & !ALIAS;
                    require((worker.address.0..worker.address.0 + worker.bytes).contains(&caller)
                        && words(machine, receipt.final_cycle.0, 1)? == [FINAL_CYCLE],
                        "next Task95 receive did not publish the completed final cycle")?;
                    machine.traces.remove_sites(&machine.session, &[Guest(RETAINED_RECEIVE), Guest(RETAINED_RECEIVE | ALIAS)])?;
                    cycle_published = Some(at);
                }
                p if p == RETAINED_REPORTER.0 => return Err("linked Task60 reached retained plain progress during final publication".into()),
                _ => {}
            }
        }
        if let (Some(sent), Some(accepted), Some(received), Some(release), Some(released), Some(handback), Some(published)) =
            (&notice, &wake, &cycle, &release, &released, &handback, &cycle_published) {
            let wake_record = words(machine, receipt.notice.0, 2)?;
            require(wake_record == [PLAIN_BYTES as u32, 0], "owned notice result differs from the final return")?;
            return save(&output.join("plain-final-publication.json"), &json!({
                "passed":true, "schema":1, "update":update, "notice":sent.entry, "notice_accepted":accepted,
                "prefix_received":received.received, "release":release, "release_returned":released, "next_receive":handback,
                "cycle_published":published, "cycle_word":FINAL_CYCLE, "wake_record":wake_record,
                "extent_bytes":expected.len(), "extent_sha256":Digest::of(expected), "hooks_returned":returned_hooks,
                "deferred_callbacks":callbacks, "physical_admission":false,
            }));
        }
    }
    Err("final plain publication did not complete within the observed event bound".into())
}
