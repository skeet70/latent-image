use super::*;
use fujimod_emulator::board::bus::{Bus, Mode};
use fujimod_emulator::board::factory::{self, Graph, MemoryMap, Processor, Ram};
use fujimod_emulator::board::memory::BusMapping;
use fujimod_emulator::board::observation::ViewPolicy;
use fujimod_emulator_cpu::{ExecutionPolicy, Model, Register, arm, timeline::Ratio};

const CODE: u64 = 0x40000;
const WORD: u64 = 0x545c0;
const ALIAS: u64 = 0x4000_0000;

/// Runs `code` on core 0 with r1 at `WORD` and r2 at its uncached alias, and returns what the ranges in `spec` counted.
fn watch(spec: &str, code: &[u32]) -> Ranges {
    fujimod_emulator_exr2_board::register_board_builder();
    fujimod_emulator_models::register();
    let maps: Vec<_> = [0, ALIAS].into_iter()
        .map(|address| MemoryMap { core: 0, address, physical: 0, size: 0x60000, permissions: 7 }).collect();
    let graph = Graph {
        processors: vec![Processor { model: Model::CortexR5F, rprofile: Some(Default::default()), mprofile: None,
            released: true, registers: vec![(Register::Pc, CODE), (Register::Pstate, 0x13)] }],
        ram: vec![Ram { base: 0, size: 0x60000 }], peripherals: vec![], decoders: vec![],
        dma_mappings: vec![BusMapping::ram(0, 0x60000)], mappings: maps.clone(),
        instructions_per_tick: Ratio::new(24, 1).unwrap(),
    };
    let mut board = graph.build(factory::Options { engine: factory::Engine::Unicorn, translation_cache_bytes: 1 << 20 },
        Bus::new(Mode::Strict), None).unwrap();
    board.set_execution_policy(ExecutionPolicy::Exact).unwrap();
    board.write_physical(CODE, &code.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    for (register, value) in [(1, WORD), (2, WORD | ALIAS), (15, CODE)] {
        board.write_register(0, Register::Arm32(arm::Register::R(register)), value).unwrap();
    }
    let mut ranges = Ranges::parse(spec, &[]).unwrap();
    let mut active = board.memory_watch_begin_classified(ranges.classes().collect(), 64, maps, ViewPolicy::Observe).unwrap();
    board.run_window(code.len() as u64, 1, None, None).unwrap();
    let batch: AccessBatch = serde_json::from_value(active.records.borrow().state()).unwrap();
    board.memory_watch_end(&mut active).unwrap();
    assert!(batch.complete(64));
    for record in &batch.records { ranges.count(record).unwrap(); }
    ranges
}

#[test]
fn a_word_is_counted_through_its_cached_and_its_uncached_address() {
    let ranges = watch("0x545c0:0x545c4", &[
        0xe5810000, // str r0, [r1]
        0xe5820000, // str r0, [r2]
        0xe5913000, // ldr r3, [r1]
        0xe5923000, // ldr r3, [r2]
    ]);
    let row = &ranges.rows()[0];
    let site = |pc, address, write| DataSite { core: 0, pc, address, write };
    assert_eq!(row.sites, BTreeMap::from([
        (site(CODE, WORD, true), 1), (site(CODE + 4, WORD | ALIAS, true), 1),
        (site(CODE + 8, WORD, false), 1), (site(CODE + 12, WORD | ALIAS, false), 1)]));
    assert_eq!(row.reads, BTreeMap::from([(WORD as u32, 2)]));
    assert_eq!(row.writes_before_fetch, BTreeMap::from([("cpu", 2)]));
}

#[test]
fn an_exclusive_acquire_is_counted_as_a_read_and_a_write() {
    let ranges = watch("0x545c0:0x545c4", &[
        0xe1923f9f, // ldrex r3, [r2]
        0xe1823f90, // strex r3, r0, [r2]
    ]);
    let seen: Vec<_> = ranges.rows()[0].sites.keys().map(|site| (site.pc, site.write)).collect();
    assert!(seen.contains(&(CODE, false)) && seen.contains(&(CODE + 4, true)), "{seen:?}");
}

#[test]
fn a_fetch_keeps_its_first_tick_per_core() {
    let ranges = watch("0x40000:0x40004", &[
        0xe1a00000, // nop
        0xe1a00000,
    ]);
    let row = &ranges.rows()[0];
    assert_eq!(row.fetches, BTreeMap::from([(CODE as u32, 1)]));
    let [first, other] = row.first_fetch_ticks[&(CODE as u32)];
    assert!(first.is_some() && other.is_none());
}

#[test]
fn an_overflowed_batch_is_not_complete() {
    let batch = |violation: Option<String>| AccessBatch { enabled: true, violation, records: vec![] };
    assert!(batch(None).complete(1));
    assert!(!batch(Some("limit".into())).complete(1));
    assert!(!batch(None).complete(0));
}
