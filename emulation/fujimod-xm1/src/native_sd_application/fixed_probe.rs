use crate::bridge::sha256;
use crate::ff80::encode_hex;
use crate::machine::Machine;
use crate::modal_memory::FixedMemory;
use crate::modal_task::ValidatedTaskMemory;
use crate::provenance::Guest;
use crate::trace::Hit;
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

fn count_at_detached(block: &Block) -> Result<u32, String> {
    let (count, failure) = block[IMMUTABLE_BYTES..].split_at(4);
    let count = u32::from_le_bytes(count.try_into().unwrap());
    if failure != [0; 4] || count == 0 { return Err("fixed probe needs an advanced counter and a clear failure word".into()); }
    Ok(count)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Source { CpuWrite, #[serde(other)] Other }

#[derive(Deserialize)]
struct Access { source: Source, core: Option<usize>, address: u64, physical: u64, size: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor(usize);

fn classify_attempts(rows: &[Value]) -> Result<(), String> {
    if rows.is_empty() { return Err("fixed probe saw no pre-attach counter attempt".into()); }
    for row in rows {
        let Access { source, core, address, physical, size } = Access::deserialize(row)
            .map_err(|e| format!("invalid fixed probe watch row: {e}"))?;
        if source != Source::CpuWrite || core != Some(0) || physical != COUNT || size != 4
            || (address != COUNT && address != (COUNT | HIGH_VIEW)) {
            return Err(format!("fixed probe refused protected access: {row}"));
        }
    }
    Ok(())
}

fn require_quiet(records: &Records, cursor: Cursor) -> Result<(), String> {
    if let Some(violation) = records.violation() { return Err(format!("fixed probe lost watch coverage: {violation}")); }
    if !records.rows_since(cursor.0)?.is_empty() { return Err("fixed probe recorded protected access after the paused cursor".into()); }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Boundary { Entry, RustReturn, StockResume }

impl Boundary {
    fn at(label: &str) -> Option<(Self, u64)> {
        Some(match label {
            "fixed-probe-entry" => (Self::Entry, 0xaca420),
            "fixed-probe-rust-return" => (Self::RustReturn, 0xaca42c),
            "fixed-probe-stock-resume" => (Self::StockResume, 0x69cdfc),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Serialize)]
struct Edge { boundary: Boundary, core: usize, address: u64, instructions: u64, tick: u64 }

fn probe_edges(hits: &[Hit]) -> impl Iterator<Item = Result<Edge, String>> + '_ {
    hits.iter().filter_map(|hit| {
        let (boundary, address) = Boundary::at(&hit.site)?;
        let actual = hit.address.strip_prefix("0x").and_then(|digits| u64::from_str_radix(digits, 16).ok());
        Some(match actual {
            Some(actual) if (actual == address || actual == (address | HIGH_VIEW)) && hit.core == 0 =>
                Ok(Edge { boundary, core: hit.core, address: actual, instructions: hit.instructions, tick: hit.tick }),
            _ => Err("fixed probe trace site does not bind its actual core and address".into()),
        })
    })
}

fn ordered_witness(edges: impl IntoIterator<Item = Result<Edge, String>>) -> Result<[Edge; 3], String> {
    let mut witness = None;
    let mut prior = None;
    let mut entry = None;
    let mut returned = None;
    for edge in edges {
        let edge = edge?;
        if prior.is_some_and(|instructions| instructions >= edge.instructions) { return Err("fixed probe trace is not in core execution order".into()); }
        prior = Some(edge.instructions);
        match (entry, returned, edge.boundary) {
            (None, None, Boundary::Entry) => entry = Some(edge),
            (Some(_), None, Boundary::RustReturn) => returned = Some(edge),
            (Some(start), Some(ret), Boundary::StockResume) => {
                witness.get_or_insert([start, ret, edge]);
                entry = None;
                returned = None;
            }
            _ => return Err("fixed probe entry, Rust return and stock continuation are not ordered".into()),
        }
    }
    if entry.is_some() { return Err("fixed probe detached with an incomplete invocation".into()); }
    witness.ok_or_else(|| "fixed probe has no complete invocation before attachment".into())
}

struct Detached { block: Block, cursor: Cursor }

pub(super) struct Probe {
    maps: Vec<MemoryMap>,
    trace_start: usize,
    detached: Option<Detached>,
}

impl Probe {
    pub(super) fn begin(machine: &Machine, suffix: (u64, u64)) -> Result<(Self, Box<MemoryWatch>), String> {
        let maps = crate::run::memory_maps(&machine.document)?;
        if snapshot(machine, &maps)?[IMMUTABLE_BYTES..] != [0; 8] { return Err("fixed probe mutable words are not zero at the vector".into()); }
        let writes = |start: u32, bytes: usize| WatchRange { start: u64::from(start), end: u64::from(start) + bytes as u64, kinds: WatchKinds::WRITES };
        let mut ranges = vec![writes(FIXED_PROBE_ADDRESS, FIXED_PROBE_BYTES), WatchRange { start: suffix.0, end: suffix.1, kinds: WatchKinds::ALL }];
        ranges.extend(PUBLICATIONS.map(|(address, _)| writes(address, 4)));
        let watch = machine.session.board.memory_watch_begin_classified(ranges, 4096, maps.clone(), ViewPolicy::Fixed)?;
        Ok((Self { maps, trace_start: machine.traces.hit_count(), detached: None }, watch))
    }

    pub(super) fn detach(&mut self, machine: &Machine, watch: &MemoryWatch) -> Result<Value, String> {
        let block = snapshot(machine, &self.maps)?;
        let count = count_at_detached(&block)?;
        let order = ordered_witness(probe_edges(machine.traces.hits_from(self.trace_start)?))?;
        let records = watch.records.borrow();
        let cursor = Cursor(records.row_count());
        require_quiet(&records, cursor)?;
        classify_attempts(records.rows_since(0)?)?;
        let evidence = json!({"cursor":cursor.0, "counter_attempts":cursor.0, "count":count, "failure":0,
            "ordered_instruction_entries":order, "sha256":sha256(&block)});
        self.detached = Some(Detached { block, cursor });
        Ok(evidence)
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

    #[test]
    fn counter_and_failure_word_are_independent_detached_checks() {
        let mut block = [0; 144];
        assert!(count_at_detached(&block).is_err());
        block[136] = 1;
        assert_eq!(count_at_detached(&block), Ok(1));
        block[140] = 1;
        assert!(count_at_detached(&block).is_err());
    }

    #[test]
    fn write_classification_refuses_failure_crossing_wrong_view_or_source() {
        let write = |source, core, address: u64, physical: u64, size|
            json!({"source":source,"core":core,"address":address,"physical":physical,"size":size});
        let good = write("cpu-write", Some(0), 0x40aca488, 0xaca488, 4);
        assert!(classify_attempts(&[good.clone()]).is_ok());
        for wrong in [write("host-write", None, 0xaca488, 0xaca488, 4),
            write("model-bus-write", None, 0xaca488, 0xaca488, 4),
            write("cpu-write", Some(0), 0xaca48c, 0xaca48c, 4),
            write("cpu-write", Some(0), 0xaca48e, 0xaca48e, 4),
            write("cpu-write", Some(1), 0xaca488, 0xaca488, 4),
            write("cpu-write", Some(0), 0x80aca488, 0xaca488, 4)] {
            assert!(classify_attempts(&[good.clone(), wrong]).is_err());
        }
    }

    #[test]
    fn entry_and_stock_resume_do_not_replace_the_rust_return_edge() {
        let entry = |boundary, instructions| Ok(Edge { boundary, core: 0, address: 0, instructions, tick: 5 });
        assert!(ordered_witness([entry(Boundary::Entry, 1), entry(Boundary::RustReturn, 2), entry(Boundary::StockResume, 3)]).is_ok());
        assert!(ordered_witness([entry(Boundary::Entry, 1), entry(Boundary::StockResume, 3)]).is_err());
        assert!(ordered_witness([entry(Boundary::Entry, 1), entry(Boundary::RustReturn, 1), entry(Boundary::StockResume, 3)]).is_err());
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
