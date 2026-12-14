use crate::provenance::Guest;
use crate::startup_dispatch_transcript::{Kind, Phase, Row, TaskId, Transcript, WINDOWS};
use crate::trace::{FixedStackFrame, FixedStackReads, Hit, StackRead};
use fujimod_emulator::board::factory::MemoryMap;
use serde::Serialize;
use std::collections::BTreeMap;

pub(super) const ENTRY: u32 = 0xaca420;
const RUST_ENTRY: u32 = 0xaca59c;
const RUST_RETURN: u32 = 0xaca434;
const ADAPTER_POP: u32 = 0xaca438;
const TIMER_LOAD: u32 = 0xaca534;
const TIMER_RESULT: u32 = 0xaca538;
const ADAPTER_BL: u32 = 0xaca430;
const RECORDER_ENTRY: u32 = 0xaca43c;
const RECORDER_REFUSE: u32 = 0xaca598;
const COMMITTED: u32 = 0xaca584;
const RELEASE_SITES: [u32; 4] = [0xaca574, 0xaca578, 0xaca57c, 0xaca580];
const LAST_RECORDER_LINK: u32 = 0xaca8f4;
const HIGH: u32 = 0x4000_0000;
pub(super) const RETAINED: [u32; 4] = [0x657184, 0x7221a0, 0x725a04, 0x725dd8];
const CALLBACK: u32 = 0x69cc6c;
const CALLBACK_STORE: [u32; 2] = [0x40c7c, 0xd0c7c];
const CALLBACK_SITE: [u32; 2] = [0x40c80, 0xd0c80];
const CALLBACK_CELL: [u32; 2] = [0x4f114, 0xdf0d4];
const CALLER_SP: [u32; 2] = [0x40063450, 0x400f3410];
const CALLERS: [&[(u32, u32)]; 2] = [
    &[(0, 0x40a00), (1, 0x40a38), (3, 0x40a40), (2, 0x40a6c)],
    &[(4, 0xd0af0), (2, 0xd0a6c)],
];

#[derive(Clone, Copy)]
struct Call {
    instruction: u32,
    target: u32,
    descriptor: Option<[u32; 6]>,
}

const fn submit(instruction: u32, id: TaskId, name: u32, priority: u32, entry: u32) -> Call {
    Call { instruction, target: 0x725dd8, descriptor: Some([id as u32, name, priority, 1024, entry, 0]) }
}

const CALLS: [Call; 7] = [
    Call { instruction: 0xaca5fc, target: 0x657184, descriptor: None },
    Call { instruction: 0xaca650, target: 0x7221a0, descriptor: None },
    Call { instruction: 0xaca680, target: 0x725a04, descriptor: None },
    submit(0xaca71c, TaskId::Root, 0x781960, 1, 0x69d160),
    submit(0xaca79c, TaskId::PrimaryIdle, 0x781968, 15, 0x69cbf0),
    submit(0xaca848, TaskId::SecondaryIdle, 0x781970, 15, 0x69cbf0),
    submit(0xaca8a8, TaskId::Standby, 0x781978, 13, 0x69cd58),
];

fn call_index(row: &Row) -> Option<usize> {
    match row.tag.kind {
        Kind::ModeBegin => Some(0),
        Kind::ClearBegin => Some(1),
        Kind::InstallerBegin => Some(2),
        Kind::SubmitBegin => CALLS.iter().position(|call| call.descriptor.is_some_and(|descriptor| descriptor[0] == row.a)),
        _ => None,
    }
}

fn sites_with_frame() -> impl Iterator<Item = (u32, usize)> {
    [(ADAPTER_BL, 48), (RUST_ENTRY, 48), (RUST_RETURN, 48), (ADAPTER_POP, 16)].into_iter().chain(
        CALLS.into_iter().flat_map(|call| [call.instruction, call.instruction + 4].map(|pc| (pc, 64)))
    ).chain(RETAINED.map(|pc| (pc, 64)))
}
pub(super) fn stack_reads(maps: Vec<MemoryMap>) -> FixedStackReads {
    let sites = sites_with_frame().flat_map(|(pc, bytes)| {
        let frames = CALLER_SP.map(|sp| FixedStackFrame { sp: Guest(sp - bytes as u32), bytes });
        [pc, pc | HIGH].map(|pc| (pc, frames))
    }).collect();
    let words = CALLBACK_SITE.into_iter().zip(CALLBACK_CELL).flat_map(|(pc, cell)| {
        [pc, pc | HIGH].map(|address| (address, Guest(cell | HIGH)))
    }).collect();
    FixedStackReads { maps, sites, words }
}

pub(super) fn sites() -> BTreeMap<u32, String> {
    let pcs = sites_with_frame().map(|(pc, _)| pc)
        .filter(|pc| !RETAINED.contains(pc))
        .chain([ENTRY, RECORDER_ENTRY, RECORDER_REFUSE, TIMER_LOAD, TIMER_RESULT, COMMITTED])
        .chain(RELEASE_SITES)
        .chain(CALLBACK_STORE).chain(CALLBACK_SITE)
        .chain(CALLERS.into_iter().flatten().map(|&(_, resume)| resume));
    pcs.flat_map(|pc| [pc, pc | HIGH]).map(|pc| (pc, format!("sd-dispatch-{pc:08x}"))).collect()
}

pub(super) fn branches() -> BTreeMap<u32, u32> {
    CALLS.into_iter().flat_map(|call| [0, HIGH].map(|view| (call.instruction | view, call.target | view))).collect()
}

pub(super) fn target_labels() -> BTreeMap<u32, String> {
    RETAINED.into_iter().flat_map(|pc| [pc, pc | HIGH]).map(|pc| (pc, format!("sd-dispatch-{pc:08x}"))).collect()
}

fn require(ok: bool, message: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(message.into()) }
}

fn hex_word(text: &str) -> Result<u32, String> {
    u32::from_str_radix(text.strip_prefix("0x").ok_or("SD trace word lacks 0x")?, 16)
        .map_err(|_| "malformed SD trace word".into())
}

fn reg(hit: &Hit, name: &str) -> Result<u32, String> {
    hex_word(hit.registers.get(name).ok_or("missing SD trace register")?)
}

fn frame(hit: &Hit, sp: u32, size: usize) -> Result<&[u8], String> {
    let sample = hit.stack_memory.iter().find_map(StackRead::fixed_result)
        .ok_or("missing mapped SD startup frame")?.as_ref().map_err(String::as_str)?;
    require(sample.sp == Guest(sp) && sample.bytes.len() == size, "wrong mapped SD startup frame extent")?;
    Ok(&sample.bytes)
}

fn words<const N: usize>(bytes: &[u8], start: usize) -> [u32; N] {
    std::array::from_fn(|i| u32::from_le_bytes(bytes[start + i * 4..start + i * 4 + 4].try_into().unwrap()))
}

const LIVE: [&str; 8] = ["r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11"];

fn saved_outer(hit: &Hit, entry: &Hit, sp: u32, size: usize, loader_lr: u32) -> Result<(), String> {
    let saved = words::<4>(frame(hit, sp - size as u32, size)?, size - 16);
    require(saved == [reg(entry, "r4")?, reg(entry, "r5")?, reg(entry, "r11")?, loader_lr],
        "SD adapter saved caller frame differs")
}

fn caller_live(from: &Hit, to: &Hit) -> Result<(), String> {
    for name in LIVE {
        require(reg(from, name)? == reg(to, name)?, "SD caller-live register differs")?;
    }
    require((from.cpsr ^ to.cpsr) & 0x0fff_ffff == 0, "SD non-NZCV caller control differs")
}

#[derive(Serialize)]
struct CallEdge<'a> {
    branch: &'a Hit,
    entry: &'a Hit,
    returned: &'a Hit,
    descriptor: Option<[u32; 7]>,
}

#[derive(Serialize)]
struct Publication<'a> { entry: &'a Hit, load: &'a Hit, sample: &'a Hit, release: [&'a Hit; 4], commit: &'a Hit }

#[derive(Default, Serialize)]
pub(super) struct Audit<'a> {
    loader_entries: [Vec<&'a Hit>; 2],
    loader_returns: [Vec<&'a Hit>; 2],
    retained: [Vec<CallEdge<'a>>; 2],
    publications: [Vec<Publication<'a>>; 2],
    callbacks: [Option<[&'a Hit; 2]>; 2],
    pub(super) refusal: Option<String>,
}

struct Cursor<'a> { hits: Vec<&'a Hit>, index: usize, last: Option<&'a Hit> }

impl<'a> Cursor<'a> {
    fn take(&mut self, pc: u32, sp: u32) -> Result<&'a Hit, String> {
        let hit = *self.hits.get(self.index).ok_or_else(|| format!("missing SD trace edge {pc:#x}"))?;
        require(hex_word(&hit.address)? == pc && hex_word(&hit.sp)? == sp && hit.cpsr & 0x0100_0220 == 0,
            &format!("wrong SD PC, execution view, SP or state at {pc:#x}: {}", hit.address))?;
        require(self.last.is_none_or(|old| hit.instructions > old.instructions && hit.tick >= old.tick),
            "SD trace regressed on its core")?;
        self.index += 1;
        self.last = Some(hit);
        Ok(hit)
    }

    fn event(&mut self, sp: u32, base: u32, row: &Row) -> Result<Publication<'a>, String> {
        let pointer = base + row.sequence * 32;
        let entry = self.take(RECORDER_ENTRY, sp)?;
        let load = self.take(TIMER_LOAD, sp)?;
        let sample = self.take(TIMER_RESULT, sp)?;
        require(entry.lr == load.lr && load.lr == sample.lr
            && reg(load, "r12")? == 0xfff9_1000 && reg(sample, "r12")? == row.count,
            "SD timer device operand or independently observed value differs")?;
        for hit in [load, sample] {
            require(reg(hit, "r0")? == pointer && reg(hit, "r1")? == row.tag.raw()
                && reg(hit, "r2")? == row.a && reg(hit, "r3")? == row.b,
                "SD observed row pointer or payload differs from the settled record")?;
        }
        let [first, row_store, second, cursor_store] = RELEASE_SITES;
        let release = [self.take(first, sp)?, self.take(row_store, sp)?, self.take(second, sp)?, self.take(cursor_store, sp)?];
        for point in release {
            require(point.lr == load.lr && reg(point, "r0")? == pointer && reg(point, "r1")? == row.sequence
                && reg(point, "r12")? == base, "SD release or publication store operands differ")?;
        }
        let commit = self.take(COMMITTED, sp)?;
        require(commit.lr == load.lr && reg(commit, "r0")? == pointer && reg(commit, "r1")? == row.sequence
            && reg(commit, "r12")? == base, "SD independently observed commit operands differ")?;
        Ok(Publication { entry, load, sample, release, commit })
    }

    fn retained(&mut self, sp: u32, call: Call, row: &Row, next: &Row) -> Result<CallEdge<'a>, String> {
        let branch = self.take(call.instruction, sp)?;
        let entry = self.take(call.target, sp)?;
        require(hex_word(&entry.lr)? == call.instruction + 4,
            "SD retained entry is not the selected BL edge")?;
        for name in ["r0", "r1", "r2"] {
            require(reg(branch, name)? == reg(entry, name)?, "SD retained BL changed an argument register")?;
        }
        let returned = self.take(call.instruction + 4, sp)?;
        caller_live(entry, returned)?;
        let descriptor = if let Some(expected) = call.descriptor {
            require(reg(entry, "r0")? == sp + 20 && row.b == sp + 20, "SD submit descriptor moved from S-44")?;
            let before = words::<7>(frame(branch, sp, 64)?, 20);
            let at_entry = words::<7>(frame(entry, sp, 64)?, 20);
            require(before == at_entry && at_entry[..6] == expected && reg(returned, "r0")? == next.b,
                "SD submit arguments or independent raw result differ")?;
            Some(at_entry)
        } else {
            if call.target == 0x7221a0 {
                require([reg(entry, "r0")?, reg(entry, "r1")?, reg(entry, "r2")?] == [row.a, 0, row.b],
                    "SD retained clear arguments differ")?;
            } else {
                require(reg(returned, "r0")? == next.a, "SD retained raw scalar differs")?;
            }
            None
        };
        Ok(CallEdge { branch, entry, returned, descriptor })
    }
}

impl<'a> Audit<'a> {
    pub(super) fn observe(hits: Result<&'a [Hit], String>, transcript: &Transcript) -> Self {
        let mut audit = Self::default();
        if let Err(error) = hits.and_then(|hits| audit.bind(hits, transcript)) {
            audit.refusal = Some(error);
        }
        audit
    }

    fn bind(&mut self, hits: &'a [Hit], transcript: &Transcript) -> Result<(), String> {
        let Transcript::Present { a, b, .. } = transcript else { return Err("missing SD transcript".into()) };
        require(transcript.is_full_mode1(), "SD trace needs a full loss-free mode-1 transcript")?;
        require(!hits.iter().any(|hit| hit.site.starts_with("sd-dispatch-") && hit.core > 1), "extra SD trace core")?;
        let bases = [WINDOWS[1].0, WINDOWS[4].0];
        for (core, lane) in [a, b].into_iter().enumerate() {
            let own = hits.iter().filter(|hit| hit.core == core && hit.site.starts_with("sd-dispatch-")).collect();
            let mut cursor = Cursor { hits: own, index: 0, last: None };
            let mut rows = lane.rows.iter().peekable();
            let sp = CALLER_SP[core];
            for &(phase, resume) in CALLERS[core] {
                let entry = cursor.take(ENTRY, sp)?;
                self.loader_entries[core].push(entry);
                require(hex_word(&entry.lr)? == resume && reg(entry, "r0")? == phase && reg(entry, "r11")? == sp + 12,
                    "SD dispatch caller phase, LR or frame differs")?;
                let branch = cursor.take(ADAPTER_BL, sp - 48)?;
                let rust = cursor.take(RUST_ENTRY, sp - 48)?;
                require(reg(rust, "r0")? == phase && reg(rust, "r1")? == sp - 44 && hex_word(&rust.lr)? == RUST_RETURN,
                    "SD Rust entry does not receive the admitted phase and descriptor")?;
                saved_outer(rust, entry, sp, 48, resume)?;
                saved_outer(branch, entry, sp, 48, resume)?;
                require(reg(rust, "r11")? == sp - 4 && reg(branch, "r0")? == phase && reg(branch, "r1")? == sp - 44,
                    "SD adapter BL input or Rust frame pointer differs")?;
                let mut b103_tail = None;
                loop {
                    let row = rows.next().ok_or("SD phase has no phase-return event")?;
                    require(row.tag.phase as u32 == phase, "SD trace crosses phases without returning")?;
                    self.publications[core].push(cursor.event(sp - 64, bases[core], row)?);
                    if let Some(index) = call_index(row) {
                        let next = rows.peek().ok_or("SD retained call lacks a paired committed return")?;
                        let edge = cursor.retained(sp - 64, CALLS[index], row, next)?;
                        saved_outer(edge.entry, entry, sp, 64, resume)?;
                        saved_outer(edge.returned, entry, sp, 64, resume)?;
                        if row.tag.phase as u32 == 4 && row.a == 103 {
                            b103_tail = Some(words::<1>(frame(edge.returned, sp - 64, 64)?, 44)[0]);
                        } else if row.tag.phase as u32 == 4 && row.a == 93 {
                            require(edge.descriptor.map(|words| words[6]) == b103_tail,
                                "SD B phase-4 reused descriptor lost the retained alias word")?;
                        }
                        self.retained[core].push(edge);
                    }
                    if row.tag.kind == Kind::IntentToReturn { break; }
                }
                let rust_return = cursor.take(RUST_RETURN, sp - 48)?;
                let pop = cursor.take(ADAPTER_POP, sp - 16)?;
                saved_outer(rust_return, entry, sp, 48, resume)?;
                caller_live(rust, rust_return)?;
                require([rust_return, pop].into_iter().all(|hit| hex_word(&hit.lr) == Ok(LAST_RECORDER_LINK)),
                    "SD adapter live LR does not match the last recorder return")?;
                saved_outer(pop, entry, sp, 16, resume)?;
                let returned = cursor.take(resume, sp)?;
                require(hex_word(&returned.lr)? == LAST_RECORDER_LINK
                    && self.publications[core].last().is_some_and(|publication| hex_word(&publication.commit.lr) == Ok(LAST_RECORDER_LINK)),
                    "SD caller resume does not carry the last recorder link")?;
                caller_live(entry, returned)?;
                let expected = if phase == Phase::Callback as u32 { CALLBACK } else { 0 };
                require(reg(rust_return, "r0")? == expected && reg(returned, "r0")? == expected,
                    "SD returned phase value differs at the actual loader continuation")?;
                self.loader_returns[core].push(returned);
                if phase == 2 {
                    let store = cursor.take(CALLBACK_STORE[core], sp - 4)?;
                    require(reg(store, "r0")? == CALLBACK && reg(store, "r3")? == CALLBACK_CELL[core] | HIGH,
                        "SD phase-2 callback store operands differ")?;
                    let callback = cursor.take(CALLBACK_SITE[core], sp - 4)?;
                    require(reg(callback, "r0")? == CALLBACK && callback.memory.first().is_some_and(|value| value == "6ccc6900"),
                        "SD phase-2 callback publication differs")?;
                    self.callbacks[core] = Some([store, callback]);
                }
            }
            require(rows.next().is_none() && cursor.index == cursor.hits.len(), "extra SD dispatcher invocation, event or retained edge")?;
        }
        let [a0, b4] = [self.loader_returns[0][0], self.loader_entries[1][0]];
        require(a0.instructions < b4.instructions && a0.tick <= b4.tick,
            "SD peer reached the dispatcher before primary phase-0 resumed")
    }
}
