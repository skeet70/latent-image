use crate::bridge::sha256;
use crate::ff80::encode_hex;
use crate::machine::Machine;
use crate::modal_memory::FixedMemory;
use crate::modal_task::ValidatedTaskMemory;
use crate::provenance::Guest;
use crate::trace::{FixedStackFrame, FixedStackReads, Hit, StackRead};
use fujimod_emulator::board::factory::MemoryMap;
use fujimod_emulator::board::observation::{MemoryWatch, Records, ViewPolicy, WatchKinds, WatchRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super::{FIXED_PROBE_ADDRESS, FIXED_PROBE_BYTES};

type Block = [u8; FIXED_PROBE_BYTES];
const IMMUTABLE_BYTES: usize = 136;
const RECORD_SHA256: &str = "096cf7463b22ae88925996c45284178aefcca23b73f479618b0911c239fa6ac1";
const COUNT: u64 = FIXED_PROBE_ADDRESS as u64 + IMMUTABLE_BYTES as u64;
const HIGH_VIEW: u64 = 0x4000_0000;
const PUBLICATIONS: [(u32, u32); 5] = [
    (0x69cdf8, 0xea10b588), (0x69ce18, 0xe30b2800), (0x69ce1c, 0xe3402022),
    (0x72b12c, 0xe30a3400), (0x72b130, 0xe34030ac),
];

fn read_record(memory: &FixedMemory<'_>) -> Result<Block, crate::modal_task::MemoryError> {
    let mut block = [0; FIXED_PROBE_BYTES];
    memory.read(Guest(FIXED_PROBE_ADDRESS), &mut block)?;
    Ok(block)
}

fn snapshot(machine: &Machine, maps: &[MemoryMap]) -> Result<Block, String> {
    let memory = FixedMemory { session: &machine.session, maps };
    let block = read_record(&memory).map_err(|e| format!("fixed probe record view: {e:?}"))?;
    if sha256(&block[..IMMUTABLE_BYTES]) != RECORD_SHA256 { return Err("fixed probe immutable record differs".into()); }
    for (address, expected) in PUBLICATIONS {
        let mut bytes = [0; 4];
        memory.read(Guest(address), &mut bytes).map_err(|e| format!("fixed probe publication {address:#x}: {e:?}"))?;
        if bytes != expected.to_le_bytes() { return Err(format!("fixed probe publication differs at {address:#x}")); }
    }
    Ok(block)
}

#[derive(Serialize)]
struct PausedRecord { count: u32, failure: u32, sha256: String }

impl PausedRecord {
    fn read(block: &Block) -> Self {
        Self { count: word(block, IMMUTABLE_BYTES), failure: word(block, IMMUTABLE_BYTES + 4), sha256: sha256(block) }
    }
    fn refusal(&self) -> Option<&'static str> {
        (self.count == 0 || self.failure != 0).then_some("fixed probe needs an advanced counter and a clear failure word")
    }
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Source { CpuWrite, #[serde(other)] Other }

#[derive(Deserialize)]
struct Access { source: Source, core: Option<usize>, address: u64, physical: u64, size: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor(usize);

#[derive(Default, Serialize)]
struct Attempts<'a> {
    per_core: [usize; 2],
    first_forbidden: Option<&'a Value>,
}

fn classify_attempts(rows: &[Value]) -> Attempts<'_> {
    let mut result = Attempts::default();
    for row in rows {
        let allowed = Access::deserialize(row).ok().filter(|access| {
            access.source == Source::CpuWrite && access.physical == COUNT && access.size == 4
                && (access.address == COUNT || access.address == COUNT | HIGH_VIEW)
        });
        if let Some(tally) = allowed.and_then(|access| result.per_core.get_mut(access.core?)) {
            *tally += 1;
        } else {
            result.first_forbidden.get_or_insert(row);
        }
    }
    result
}

impl Attempts<'_> {
    fn refusal(&self) -> Option<String> {
        if let Some(row) = self.first_forbidden { return Some(format!("fixed probe refused protected access: {row}")); }
        self.per_core.iter().position(|count| *count == 0).map(|core| format!("fixed probe saw no pre-attach counter attempt on core {core}"))
    }
}

fn require_quiet(records: &Records, cursor: Cursor) -> Result<(), String> {
    if let Some(violation) = records.violation() { return Err(format!("fixed probe lost watch coverage: {violation}")); }
    if !records.rows_since(cursor.0)?.is_empty() { return Err("fixed probe recorded protected access after the paused cursor".into()); }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary { Entry, RustReturn, StockResume }

impl Boundary {
    fn at(label: &str) -> Option<Self> {
        Some(match label {
            "fixed-probe-entry" => Self::Entry,
            "fixed-probe-rust-return" => Self::RustReturn,
            "fixed-probe-stock-resume" => Self::StockResume,
            _ => return None,
        })
    }

    fn pc(self) -> u32 {
        match self { Self::Entry => 0xaca420, Self::RustReturn => 0xaca42c, Self::StockResume => 0x69cdfc }
    }

    fn frame_bytes(self) -> usize {
        match self { Self::Entry => 0, Self::RustReturn => 40, Self::StockResume => 16 }
    }
}

#[derive(Clone, Copy)]
enum Phase { Install = 0, Root = 1, Callback = 2, Idle = 3, Peer = 4 }

#[derive(Clone, Copy)]
struct Call { phase: Phase, link: u32 }

const fn call(phase: Phase, link: u32) -> Call { Call { phase, link } }

struct Loader { sp: u32, calls: &'static [Call] }

const LOADERS: [Loader; 2] = [
    Loader { sp: 0x40063450, calls: &[call(Phase::Install, 0x40a00), call(Phase::Root, 0x40a38),
        call(Phase::Idle, 0x40a40), call(Phase::Callback, 0x40a6c)] },
    Loader { sp: 0x400f3410, calls: &[call(Phase::Peer, 0xd0af0), call(Phase::Callback, 0xd0a6c)] },
];

fn stack_reads(maps: Vec<MemoryMap>) -> FixedStackReads {
    let sites = [Boundary::RustReturn, Boundary::StockResume].into_iter().flat_map(|site| {
        let bytes = site.frame_bytes();
        let frames = LOADERS.each_ref().map(|loader| FixedStackFrame { sp: Guest(loader.sp - bytes as u32), bytes });
        [site.pc(), site.pc() | HIGH_VIEW as u32].map(|pc| (pc, frames))
    }).collect();
    FixedStackReads { maps, sites, words: Default::default() }
}

fn hex_word(text: &str) -> Option<u32> { u32::from_str_radix(text.strip_prefix("0x")?, 16).ok() }

fn reg(hit: &Hit, name: &str) -> Option<u32> { hex_word(hit.registers.get(name)?) }

#[derive(Default, Serialize)]
struct Path<'a> {
    completed: Vec<[&'a Hit; 3]>,
    entry: Option<&'a Hit>,
    returned: Option<&'a Hit>,
}

impl<'a> Path<'a> {
    fn observe(&mut self, hit: &'a Hit, site: Boundary, loader: &Loader) -> Result<(), String> {
        let pc = hex_word(&hit.address).ok_or("fixed probe hit has a malformed PC")?;
        let alias = pc ^ site.pc();
        if ![0, HIGH_VIEW as u32].contains(&alias) || hit.cpsr & 0x0100_0220 != 0 {
            return Err("fixed probe hit is not in a pinned A32 view".into());
        }
        let Call { phase, link } = *loader.calls.get(self.completed.len()).ok_or("fixed probe repeated a completed loader sequence")?;
        let bytes = site.frame_bytes();
        let sp = loader.sp - bytes as u32;
        if hex_word(&hit.sp) != Some(sp) { return Err("fixed probe SP differs from its loader frame".into()); }
        let lr = if site == Boundary::RustReturn { pc } else { link };
        if hex_word(&hit.lr) != Some(lr) { return Err("fixed probe LR differs from the expected continuation".into()); }
        if site != Boundary::RustReturn && reg(hit, "r0") != Some(phase as u32) {
            return Err("fixed probe phase differs from its loader call".into());
        }
        if bytes != 0 {
            let frame = hit.stack_memory.iter().find_map(StackRead::fixed_result)
                .ok_or("fixed probe hit lacks its saved frame")?.as_ref().map_err(String::as_str)?;
            if frame.sp != Guest(sp) || frame.bytes.len() != bytes {
                return Err("fixed probe saved frame has a wrong location or width".into());
            }
            if word(&frame.bytes, bytes - 4) != link
                || word(&frame.bytes, bytes - 8) != loader.sp + 12
                || (site == Boundary::RustReturn && (word(&frame.bytes, 0) != phase as u32 || word(&frame.bytes, 20) != link)) {
                return Err("fixed probe saved phase, LR or r11 differs from its loader frame".into());
            }
            if self.entry.and_then(|entry| hex_word(&entry.address)) != Some(Boundary::Entry.pc() | alias) {
                return Err("fixed probe invocation changed instruction view or lacks an entry".into());
            }
        }
        if reg(hit, "r11") != Some(loader.sp + 12) {
            return Err("fixed probe live r11 differs from its loader frame".into());
        }
        let prior = self.returned.or(self.entry).or_else(|| self.completed.last().map(|last| last[2]));
        if prior.is_some_and(|prior| prior.instructions >= hit.instructions || prior.tick > hit.tick) {
            return Err("fixed probe trace regressed on its core".into());
        }
        match (self.entry, self.returned, site) {
            (None, None, Boundary::Entry) => self.entry = Some(hit),
            (Some(_), None, Boundary::RustReturn) => self.returned = Some(hit),
            (Some(entry), Some(ret), Boundary::StockResume) => {
                self.completed.push([entry, ret, hit]);
                self.entry = None;
                self.returned = None;
            }
            _ => return Err("fixed probe entry, Rust return and stock continuation are not ordered on its core".into()),
        }
        Ok(())
    }
}

#[derive(Default, Serialize)]
struct TraceAudit<'a> {
    paths: [Path<'a>; 2],
    hit_counts: [usize; 2],
    refusal: Option<String>,
    offending_hit: Option<&'a Hit>,
}

impl<'a> TraceAudit<'a> {
    fn observe(hits: Result<&'a [Hit], String>) -> Self {
        let mut result = Self::default();
        let hits = match hits {
            Ok(hits) => hits,
            Err(error) => { result.refusal = Some(error); return result; }
        };
        for hit in hits {
            let Some(site) = Boundary::at(&hit.site) else { continue; };
            if let Some(count) = result.hit_counts.get_mut(hit.core) { *count += 1; }
            if result.refusal.is_some() { continue; }
            let outcome = (|| {
                let loader = LOADERS.get(hit.core).ok_or("fixed probe hit has an unsupported core")?;
                if hit.core == 1 && !result.paths[0].completed.first().is_some_and(|edges| {
                    edges[2].instructions < hit.instructions && edges[2].tick <= hit.tick
                }) {
                    return Err("fixed probe peer entered before primary phase-0 stock resume".into());
                }
                result.paths[hit.core].observe(hit, site, loader)
            })();
            if let Err(error) = outcome {
                result.refusal = Some(error);
                result.offending_hit = Some(hit);
            }
        }
        if result.refusal.is_none() && result.paths.iter().zip(&LOADERS).any(|(path, loader)| path.completed.len() != loader.calls.len()) {
            result.refusal = Some("fixed probe detached without all six complete loader invocations".into());
        }
        result
    }
}

fn inspect_detach(
    snapshot: &Result<Block, String>, hits: Result<&[Hit], String>, records: &Records, before: &mut Value,
) -> Result<Cursor, String> {
    let paused = snapshot.as_ref().map(PausedRecord::read);
    let trace = TraceAudit::observe(hits);
    let cursor = Cursor(records.row_count());
    let violation = records.violation();
    let rows = records.rows_since(0);
    let attempts = rows.as_ref().ok().map(|rows| classify_attempts(rows));
    let error = paused.as_ref().err().map(|error| (*error).clone())
        .or_else(|| paused.as_ref().ok().and_then(PausedRecord::refusal).map(str::to_owned))
        .or_else(|| trace.refusal.clone())
        .or_else(|| violation.as_deref().map(|error| format!("fixed probe lost watch coverage: {error}")))
        .or_else(|| rows.as_ref().err().cloned())
        .or_else(|| attempts.as_ref().and_then(Attempts::refusal));
    before["fixed_probe_before_attach"] = json!({
        "cursor":cursor.0, "paused_record":paused, "trace":trace,
        "lease":{"violation":violation,"rows_error":rows.as_ref().err(),"attempts":attempts}, "refusal":error,
    });
    error.map_or(Ok(cursor), Err)
}

struct Detached { block: Block, cursor: Cursor }

pub(super) struct Probe {
    maps: Vec<MemoryMap>,
    trace_start: usize,
    detached: Option<Detached>,
}

impl Probe {
    pub(super) fn begin(machine: &mut Machine, suffix: (u64, u64)) -> Result<(Self, Box<MemoryWatch>), String> {
        let maps = crate::run::memory_maps(&machine.document)?;
        if snapshot(machine, &maps)?[IMMUTABLE_BYTES..] != [0; 8] { return Err("fixed probe mutable words are not zero at the vector".into()); }
        let writes = |start: u32, bytes: usize| WatchRange { start: u64::from(start), end: u64::from(start) + bytes as u64, kinds: WatchKinds::WRITES };
        let mut ranges = vec![writes(FIXED_PROBE_ADDRESS, FIXED_PROBE_BYTES), WatchRange { start: suffix.0, end: suffix.1, kinds: WatchKinds::ALL }];
        ranges.extend(PUBLICATIONS.map(|(address, _)| writes(address, 4)));
        let watch = machine.session.board.memory_watch_begin_classified(ranges, 4096, maps.clone(), ViewPolicy::Fixed)?;
        machine.traces.fixed_stack_reads = Some(stack_reads(maps.clone()));
        Ok((Self { maps, trace_start: machine.traces.hit_count(), detached: None }, watch))
    }

    pub(super) fn detach(&mut self, machine: &Machine, watch: &MemoryWatch, before: &mut Value) -> Result<(), String> {
        let block = snapshot(machine, &self.maps);
        let cursor = inspect_detach(&block, machine.traces.hits_from(self.trace_start), &watch.records.borrow(), before)?;
        self.detached = Some(Detached { block: block?, cursor });
        Ok(())
    }

    pub(super) fn detached_block(&self) -> Option<&Block> { self.detached.as_ref().map(|detached| &detached.block) }

    pub(super) fn finish(&self, machine: &Machine, watch: &MemoryWatch) -> Result<Value, String> {
        let Detached { block, cursor } = self.detached.as_ref().ok_or("fixed probe never reached its paused detached boundary")?;
        let final_block = snapshot(machine, &self.maps)?;
        require_quiet(&watch.records.borrow(), *cursor)?;
        if final_block != *block { return Err("fixed probe final and detached blocks differ".into()); }
        Ok(json!({"detached_hex":encode_hex(block),"final_hex":encode_hex(&final_block),
            "detached_sha256":sha256(block),"final_sha256":sha256(&final_block),"access_rows_after_cursor":0}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::trace::FixedStackSample;

    #[test]
    fn counter_and_failure_word_are_independent_detached_checks() {
        let mut block = [0; 144];
        assert!(PausedRecord::read(&block).refusal().is_some());
        block[136] = 1;
        let record = PausedRecord::read(&block);
        assert_eq!((record.count, record.failure), (1, 0));
        assert!(record.refusal().is_none());
        block[140] = 1;
        assert!(PausedRecord::read(&block).refusal().is_some());
    }

    #[test]
    fn write_classification_requires_both_cores_and_refuses_crossing_wrong_view_or_source() {
        let write = |source, core, address: u64, physical: u64, size|
            json!({"source":source,"core":core,"address":address,"physical":physical,"size":size});
        let a = write("cpu-write", Some(0), 0x40aca488, 0xaca488, 4);
        let b = write("cpu-write", Some(1), 0xaca488, 0xaca488, 4);
        assert!(classify_attempts(std::slice::from_ref(&a)).refusal().is_some());
        assert!(classify_attempts(std::slice::from_ref(&b)).refusal().is_some());
        assert!(classify_attempts(&[a.clone(), b.clone()]).refusal().is_none());
        for wrong in [write("host-write", None, 0xaca488, 0xaca488, 4),
            write("model-bus-write", None, 0xaca488, 0xaca488, 4),
            write("cpu-write", Some(0), 0xaca48c, 0xaca48c, 4),
            write("cpu-write", Some(1), 0xaca486, 0xaca486, 4),
            write("cpu-write", Some(2), 0xaca488, 0xaca488, 4),
            write("cpu-write", Some(0), 0x80aca488, 0xaca488, 4)] {
            let rows = [a.clone(), wrong.clone(), b.clone()];
            let attempts = classify_attempts(&rows);
            assert_eq!(attempts.first_forbidden, Some(&wrong));
            assert_eq!(attempts.per_core, [1, 1]);
            assert!(attempts.refusal().is_some());
        }
    }

    fn trace_hit(core: usize, phase: u32, link: u32, edge: usize, instructions: u64) -> Hit {
        let (site, pc, bytes) = [
            ("fixed-probe-entry", 0xaca420, 0),
            ("fixed-probe-rust-return", 0xaca42c, 40),
            ("fixed-probe-stock-resume", 0x69cdfc, 16),
        ][edge];
        let s = [0x40063450u32, 0x400f3410][core];
        let sp = s - bytes as u32;
        let pc = pc | [0, 0x40000000][core];
        let fixed_stack = (bytes != 0).then(|| {
            let mut saved = vec![0; bytes];
            saved[bytes-8..bytes-4].copy_from_slice(&(s + 12).to_le_bytes());
            saved[bytes-4..].copy_from_slice(&link.to_le_bytes());
            if edge == 1 {
                saved[..4].copy_from_slice(&phase.to_le_bytes());
                saved[20..24].copy_from_slice(&link.to_le_bytes());
            }
            StackRead::fixed(Ok(FixedStackSample { sp: Guest(sp), bytes: saved.into_boxed_slice() }))
        });
        Hit { site: site.into(), address: format!("{pc:#x}"), core, instructions, tick: 5,
            task: None, render_object_provenance_sequence: None, sp: format!("{sp:#x}"),
            lr: format!("{:#x}", if edge == 1 { pc } else { link }), cpsr: 0xd3, code_word: None,
            registers: [("r0", format!("{:#x}", if edge == 1 { 0xaca488 } else { phase })),
                ("r11", format!("{:#x}", s + 12))].into(),
            memory: vec![], stack_memory: fixed_stack.into_iter().collect(), observation: None }
    }

    fn overlapped_trace() -> Vec<Hit> {
        let a0 = (0,0,0x40a00);
        let a1 = (0,1,0x40a38);
        let a3 = (0,3,0x40a40);
        let a2 = (0,2,0x40a6c);
        let b4 = (1,4,0xd0af0);
        let b2 = (1,2,0xd0a6c);
        [(a0,0),(a0,1),(a0,2),(a1,0),(b4,0),(b4,1),(a1,1),(b4,2),(a1,2),
            (b2,0),(a3,0),(b2,1),(a3,1),(a3,2),(b2,2),(a2,0),(a2,1),(a2,2)]
            .into_iter().enumerate().map(|(n, ((core, phase, lr), edge))| trace_hit(core, phase, lr, edge, n as u64 + 1)).collect()
    }

    #[test]
    fn dual_core_invocations_can_overlap_within_one_board_tick() {
        let hits = overlapped_trace();
        let audit = TraceAudit::observe(Ok(&hits));
        assert!(audit.refusal.is_none(), "{:?}", audit.refusal);
        assert_eq!(audit.paths.each_ref().map(|path| path.completed.len()), [4, 2]);
    }

    #[test]
    fn trace_refuses_wrong_core_phase_link_stack_view_frame_and_continuation() {
        fn bad(index: usize, change: impl FnOnce(&mut Hit)) {
            let mut hits = overlapped_trace();
            change(&mut hits[index]);
            let audit = TraceAudit::observe(Ok(&hits));
            assert!(audit.refusal.is_some());
            assert_eq!(audit.offending_hit.unwrap().instructions, hits[index].instructions);
        }
        bad(5, |hit| hit.core = 0);
        bad(4, |hit| { hit.registers.insert("r0", "0x2".into()); });
        bad(4, |hit| hit.lr = "0x40a38".into());
        bad(5, |hit| hit.lr = "0xd0af0".into());
        bad(4, |hit| hit.sp = "0xf3410".into());
        bad(5, |hit| {
            hit.address = "0xaca42c".into();
            hit.lr = hit.address.clone();
        });
        fn frame_edit(hit: &mut Hit, change: impl FnOnce(&mut FixedStackSample)) {
            let mut frame = hit.stack_memory[0].fixed_result().unwrap().as_ref().unwrap().clone();
            change(&mut frame);
            hit.stack_memory[0] = StackRead::fixed(Ok(frame));
        }
        bad(5, |hit| hit.stack_memory.clear());
        bad(5, |hit| frame_edit(hit, |frame| frame.sp = Guest(0x400f33ec)));
        bad(5, |hit| frame_edit(hit, |frame| frame.bytes = [0; 39].into()));
        bad(5, |hit| frame_edit(hit, |frame| frame.bytes[32] ^= 4));
        bad(5, |hit| frame_edit(hit, |frame| frame.bytes[20] ^= 4));
        bad(7, |hit| hit.address = "0x4069ce00".into());
        bad(7, |hit| hit.lr = "0x40aca42c".into());
    }

    #[test]
    fn trace_refuses_early_peer_repeated_or_missing_return_and_unfinished_route() {
        let baseline = overlapped_trace();
        let mut early = baseline.clone();
        early.swap(2, 4);
        assert_eq!(TraceAudit::observe(Ok(&early)).offending_hit.unwrap().core, 1);
        let mut repeated = baseline.clone();
        let mut second = repeated[5].clone();
        second.instructions += 1;
        repeated.insert(6, second);
        assert!(TraceAudit::observe(Ok(&repeated)).offending_hit.is_some());
        let mut missing = baseline.clone();
        missing.remove(5);
        assert_eq!(TraceAudit::observe(Ok(&missing)).offending_hit.unwrap().site, "fixed-probe-stock-resume");
        assert!(TraceAudit::observe(Ok(&baseline[..17])).refusal.is_some());
        assert!(TraceAudit::observe(Err("trace segment unavailable".into())).refusal.is_some());
    }

    #[test]
    fn pinned_model_records_mapped_high_frames_attempts_and_the_refusing_edge() {
        use crate::run::RunDocument;
        use crate::trace::RegisterCapture;
        use fujimod_emulator::board::{bus::{Bus, Mode}, factory::{self, Graph, Processor, Ram}, memory::BusMapping};
        use fujimod_emulator_cpu::{ExecutionPolicy, Model, Register, arm, timeline::Ratio};
        let regions = [(0x63000, 0x1000), (0xf3000, 0x1000), (0xaca000, 0x1000), (0x69c000, 0x2000)];
        let graph = Graph {
            processors: [(0xaca420,0x40063450,0x40a00,0),(0x40aca420,0x400f3410,0xd0af0,4)]
                .map(|(pc,sp,lr,phase)| Processor {
                    model: Model::CortexR5F, rprofile: Some(Default::default()), mprofile: None, released: true,
                    registers: vec![(Register::Pc, pc), (Register::Pstate, 0xd3),
                        (Register::Arm32(arm::Register::R(0)), phase),
                        (Register::Arm32(arm::Register::R(2)), COUNT),
                        (Register::Arm32(arm::Register::R(11)), sp+12),
                        (Register::Arm32(arm::Register::R(13)), sp),
                        (Register::Arm32(arm::Register::R(14)), lr)],
                }).into(),
            ram: regions.into_iter().map(|(base,size)| Ram { base,size }).collect(),
            dma_mappings: regions.into_iter().map(|(base,size)| BusMapping::ram(base, size)).collect(),
            mappings: (0..2).flat_map(|core| regions.into_iter().flat_map(move |(physical,size)| {
                [physical, physical | HIGH_VIEW].map(|address| MemoryMap { core,address,physical,size,permissions:7 })
            })).collect(),
            decoders: vec![], peripherals: vec![], instructions_per_tick: Ratio::new(24,1).unwrap(),
        };
        fujimod_emulator_exr2_board::register_board_builder();
        let mut board = graph.build(factory::Options { engine:factory::Engine::Unicorn, translation_cache_bytes:1 << 20 },
            Bus::new(Mode::Strict), None).unwrap();
        board.set_execution_policy(ExecutionPolicy::Exact).unwrap();
        let text = [0xe92d4830u32,0xe92d500f,0xeb000001,0xe8bd500f,0xeaef4a71,0xe5821000,0xe3a00063,0xe12fff1e];
        board.write_physical(0xaca420, &text.map(u32::to_le_bytes).concat()).unwrap();
        board.write_physical(0x69cdf8, &[0xeafffffeu32,0xeafffffd].map(u32::to_le_bytes).concat()).unwrap();
        let maps = board.mappings().to_vec();
        let mut watch = board.memory_watch_begin_classified(
            vec![WatchRange { start: COUNT, end: COUNT + 4, kinds: WatchKinds::WRITES }], 8, maps.clone(), ViewPolicy::Fixed
        ).unwrap();
        let session = fujimod_emulator::session::Session {
            definition: Value::Null, board, controls: None, contact_driver: None, resources: Default::default(),
            nodes: Default::default(), contacts: Default::default(), recording_frames: Default::default(),
        };
        let mut document = RunDocument::parse(include_bytes!("../../data/xm1-150.json")).unwrap();
        document.execution.quantum = 1;
        let mut machine = Machine::new(document, session).unwrap();
        machine.traces.bound_registers(64usize.try_into().unwrap(), RegisterCapture::General);
        let sites = [(0xaca420, "fixed-probe-entry"),(0xaca42c,"fixed-probe-rust-return"),(0x69cdfc,"fixed-probe-stock-resume")]
            .into_iter().flat_map(|(pc, name)| [pc, pc|0x40000000].map(|pc| (pc,name.to_string()))).collect();
        machine.traces.arm(&machine.session, sites).unwrap();
        machine.traces.fixed_stack_reads = Some(stack_reads(maps));
        machine.run(64);
        machine.require_running().unwrap();
        let mut hits = machine.traces.hits.clone();
        for (core, (sp, lr, pc)) in [(0x40063428,0x40a00,"0xaca42c"),(0x400f33e8,0xd0af0,"0x40aca42c")].into_iter().enumerate() {
            let hit = hits.iter().find(|hit| hit.core == core && hit.site == "fixed-probe-rust-return").unwrap();
            assert_eq!(hit.address, pc);
            let frame = hit.stack_memory[0].fixed_result().unwrap().as_ref().unwrap();
            assert_eq!(frame.sp, Guest(sp));
            assert_eq!(word(&frame.bytes, 36), lr);
            let encoded = serde_json::to_value(hit).unwrap();
            assert_eq!(encoded["address"], pc);
            assert_eq!(encoded["stack_memory"][0]["kind"], "fixed-sp");
            assert_eq!(encoded["stack_memory"][0]["result"]["Ok"]["sp"], sp);
            assert_eq!(reg(hit, "r0"), Some(99));
            assert_eq!(hit.lr, pc);
        }
        hits[0].sp = "0x0".into();
        let mut block = [0; 144];
        block[136] = 6;
        let mut receipt = json!({});
        let refusal = inspect_detach(&Ok(block), Ok(&hits), &watch.records.borrow(), &mut receipt).unwrap_err();
        let evidence = &receipt["fixed_probe_before_attach"];
        assert_eq!(evidence["refusal"], refusal);
        assert_eq!(evidence["paused_record"]["Ok"]["count"], 6);
        assert_eq!(evidence["trace"]["offending_hit"]["sp"], "0x0");
        assert_eq!(evidence["lease"]["attempts"]["per_core"], json!([1,1]));
        assert_eq!(evidence["cursor"], 2);
        machine.session.board.memory_watch_end(&mut watch).unwrap();
    }

    #[test]
    fn a_private_overlay_diverging_from_the_high_dram_view_refuses_snapshot() {
        use crate::machine::tests::machine_with_code;
        use crate::modal_task::MemoryError;
        use fujimod_emulator_cpu::arm::Coprocessor;
        let machine = machine_with_code(&[0xeaff_fffe]);
        let board = &machine.session.board;
        let memory = FixedMemory { session: &machine.session, maps: board.mappings() };
        board.write_physical(u64::from(FIXED_PROBE_ADDRESS), &[0x5a; FIXED_PROBE_BYTES]).unwrap();
        assert_eq!(read_record(&memory).unwrap(), [0x5a; FIXED_PROBE_BYTES]);
        let cpu = board.cpu(1).unwrap();
        let atcm = Coprocessor { cp: 15, opc1: 0, crn: 9, crm: 1, opc2: 1, secure: 0, wide: false };
        let region = cpu.coprocessor(atcm, None).unwrap();
        let size = 512 << ((region >> 2) & 31);
        assert!(size >= 4096);
        let alias = u64::from(FIXED_PROBE_ADDRESS) | HIGH_VIEW;
        cpu.coprocessor(atcm, Some((alias & !(size - 1)) | 1)).unwrap();
        assert!(matches!(read_record(&memory), Err(MemoryError::ActiveTcm)));
    }

    #[test]
    fn same_tick_post_cursor_write_and_watch_loss_are_refused() {
        use crate::machine::tests::machine_with_code;
        let machine = machine_with_code(&[0xeaff_fffe]);
        let board = &machine.session.board;
        let mut watch = board.memory_watch_begin_classified(
            vec![WatchRange { start: 0xaca400, end: 0xaca490, kinds: WatchKinds::WRITES }], 1,
            crate::run::memory_maps(&machine.document).unwrap(), ViewPolicy::Fixed).unwrap();
        let cursor = Cursor(watch.records.borrow().row_count());
        let tick = board.now();
        assert!(require_quiet(&watch.records.borrow(), cursor).is_ok());
        board.write_physical(COUNT, &[0; 4]).unwrap();
        assert_eq!(board.now(), tick);
        assert!(require_quiet(&watch.records.borrow(), cursor).is_err());
        board.write_physical(COUNT, &[0; 4]).unwrap();
        let last = Cursor(watch.records.borrow().row_count());
        assert!(require_quiet(&watch.records.borrow(), last).is_err());
        board.memory_watch_end(&mut watch).unwrap();
    }

    #[test]
    fn a_lease_teardown_error_is_observable() {
        use crate::machine::tests::machine_with_code;
        let machine = machine_with_code(&[0xeaff_fffe]);
        let board = &machine.session.board;
        let mut watch = board.memory_watch_begin_classified(
            vec![WatchRange { start: 0xaca400, end: 0xaca490, kinds: WatchKinds::WRITES }], 1,
            crate::run::memory_maps(&machine.document).unwrap(), ViewPolicy::Fixed).unwrap();
        let records = watch.records.clone();
        let held = records.borrow();
        assert!(board.memory_watch_end(&mut watch).is_err());
        drop(held);
        board.memory_watch_end(&mut watch).unwrap();
    }
}
