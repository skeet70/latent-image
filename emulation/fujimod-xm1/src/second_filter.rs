//! Selector-zero store admission and opt-in save scenarios (#139). Neither models spatial filtering.

use fujimod_emulator::session::Session;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::graph::{DeviceGraph, Mapping};
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_imaging::exr2_isp::dma::{Raster, physical};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const ADDRESS: u64 = 0xfff3_0010;
const SELECTOR: u64 = 0xfff3_0000;
const SELECTOR_MASK: u64 = 3 << 8;
const PC: u64 = 0x0068_9490;
const WIDTH: u8 = 4;
const STOCK_ZERO: &str = "second-filter-stock-zero";
const V1: &str = "second-filter-save-software-v1";
const V2: &str = "second-filter-save-software-v2";
const SCOPE: &str = "Differential qualification of DCF writing, EXIF writers and the save file machine only. Image content and capture timing are scenario-defined. This does not establish second-filter behaviour, valid image output or device acceptance.";

/// The plan node of the still processor, which v2 wraps.
const STILL_NODE: &str = "still_processor";
const STILL: u64 = 0xfff4_0000;
const START: u64 = STILL + 4;
const OUTPUT_WINDOW: u64 = STILL + 0x38;
/// The output pitch in halfwords, bits 0 to 15.
const OUTPUT_PITCH: u64 = STILL + 0x48;
const OUTPUT_ADDRESS: u64 = STILL + 0x58;
const STATUS: u64 = STILL + 0x84;
const MODE: u64 = STILL + 8;
/// Source and RAW result in packed 12-bit samples. Stock's RAF holds the RAW result as it lies in memory: 5120 samples of 12 bits a row.
const PACKED: u32 = 0x0001_0100;
const SOURCE_PITCH: u64 = STILL + 0x44;
const SOURCE_ADDRESS: u64 = STILL + 0x50;
/// Width less one and height less one.
const SOURCE_WINDOW: u64 = STILL + 0x64;
const RAW_WINDOW: u64 = STILL + 0x40;
const RAW_PITCH: u64 = STILL + 0x4c;
const RAW_ADDRESS: u64 = STILL + 0x60;
/// The registers a START's record keeps, in this order.
const PROGRAMMED: [u64; 11] = [
    MODE, STILL + 0x2c, OUTPUT_WINDOW, SOURCE_PITCH, OUTPUT_PITCH, SOURCE_ADDRESS, OUTPUT_ADDRESS, SOURCE_WINDOW, RAW_WINDOW, RAW_PITCH, RAW_ADDRESS,
];
/// The colour result with the filter record present: `0x67472c(1, 0, 0, 1)`.
const START_WORD: u64 = 0x0100_0001;
/// The RAW result beside it: `0x67472c(3, 0, 0, 1)`.
const RAW_RESULT: u64 = 2;
const START_PC: u64 = 0x0067_47dc;
const ROWS: usize = 3264;
const PITCH: usize = 9984;

/// The width stock programs for the colour result: 4896 pixels alone, a whole row beside the RAW result.
fn picture_width(start: u64) -> usize { if start & RAW_RESULT == 0 { 4896 } else { PITCH / 2 } }

fn packed_bytes(samples: usize) -> usize { samples * 3 / 2 }

const PICTURE_TICKS: u64 = 1_000;
const PICTURE_IRQ: (usize, u32) = (0, 61);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Scenario {
    SecondFilterSaveSoftwareV1,
    SecondFilterSaveSoftwareV2,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Write {
    cpu: usize,
    pc: u64,
    address: u64,
    width: u8,
    value: u64,
}

/// Where owned code makes stock's filter store and START, beside stock's own addresses.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnedSites { pub(crate) stores: Vec<u64>, pub(crate) starts: Vec<u64> }

impl Write {
    fn admitted(&self) -> bool { self.admitted_with(&[]) }

    fn admitted_with(&self, stores: &[u64]) -> bool {
        matches!(self.cpu, 0 | 1) && (self.pc == PC || stores.contains(&self.pc))
            && (self.address, self.width, self.value) == (ADDRESS, WIDTH, 0)
    }
}

#[derive(Default)]
struct Filter(Vec<Write>);

impl Device for Filter {
    fn name(&self) -> &'static str { V1 }

    fn read(&mut self, cx: &mut Cx<'_>, _: u64, _: u8) -> u64 {
        cx.unmodeled();
        0
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        let write = Write { cpu: cx.cpu, pc: cx.pc, address, width, value };
        if write.admitted() {
            self.0.push(write);
        } else {
            cx.unmodeled();
        }
    }

    fn save(&self) -> Value { json!(self.0) }

    fn checkpoint(&self) -> Result<Checkpoint, String> {
        Checkpoint::encode(V1, &self.0)
    }

    fn validate_checkpoint(&self, state: &Checkpoint) -> Result<(), String> {
        checkpoint_writes(state).map(|_| ())
    }

    fn restore_checkpoint(&mut self, state: &Checkpoint) -> Result<(), String> {
        self.0 = checkpoint_writes(state)?;
        Ok(())
    }

    fn fingerprint(&self) -> Result<Value, String> { Ok(self.save()) }
}

fn checkpoint_writes(state: &Checkpoint) -> Result<Vec<Write>, String> {
    let writes: Vec<Write> = state.decode(V1)?;
    if state.blobs().is_empty() && state.children().is_empty() && writes.iter().all(Write::admitted) {
        Ok(writes)
    } else {
        Err("invalid second-filter scenario checkpoint".into())
    }
}

/// One admitted START. Its picture's digest is taken from the bytes read back after the last row is written.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Start {
    cpu: usize,
    pc: u64,
    value: u64,
    programmed: [u32; PROGRAMMED.len()],
    tick: u64,
    picture_sha256: Option<String>,
    /// The samples stored as the RAW result, row by row.
    raw_sha256: Option<String>,
}

impl Start {
    fn register(&self, register: u64) -> u32 {
        self.programmed[PROGRAMMED.iter().position(|programmed| *programmed == register).unwrap()]
    }

    fn raster(&self) -> Raster {
        Raster { address: self.register(OUTPUT_ADDRESS).into(), width: picture_width(self.value), height: ROWS, pitch: PITCH }
    }

    /// Source and destination of the RAW result.
    fn raw(&self) -> Result<Option<[Raster; 2]>, String> {
        if self.value & RAW_RESULT == 0 {
            return Ok(None);
        }
        if self.register(MODE) & PACKED != PACKED {
            return Err(format!("the RAW result in mode {:#x} is not of packed samples", self.register(MODE)));
        }
        let halves = |register| { let word = self.register(register); ((word >> 16) as usize, (word & 0xffff) as usize) };
        let raster = |address, (width, height), pitch| Raster {
            address: self.register(address).into(), width, height, pitch: packed_bytes((self.register(pitch) & 0xffff) as usize),
        };
        let (last_column, last_row) = halves(SOURCE_WINDOW);
        let source = raster(SOURCE_ADDRESS, (last_column + 1, last_row + 1), SOURCE_PITCH);
        let output = raster(RAW_ADDRESS, halves(RAW_WINDOW), RAW_PITCH);
        for raster in [source, output] { raster.validate(packed_bytes(raster.width))?; }
        if (source.width, source.height) != (output.width, output.height) || source.width % 2 != 0 {
            return Err(format!("the RAW result of {}x{} samples has a source of {}x{}", output.width, output.height, source.width, source.height));
        }
        if self.raster().overlaps(source)? || self.raster().overlaps(output)? {
            return Err("the picture overlaps the source or the RAW result".into());
        }
        if source.overlaps(output)? && (source.pitch != output.pitch
            || physical(output.address, output.pitch * output.height)? > physical(source.address, source.pitch * source.height)?) {
            return Err("the RAW result overlaps its source other than backward with an equal pitch".into());
        }
        Ok(Some([source, output]))
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Record {
    #[serde(default)]
    stock_zero_by_cpu: [u64; 2],
    writes: Vec<Write>,
    /// A filter store since the last START.
    filter_set: bool,
    /// The admitted word still in the START register.
    start_word: Option<u64>,
    /// The declared picture's completion, unacknowledged in the status register.
    done: bool,
    due: Option<u64>,
    starts: Vec<Start>,
}

enum StillPolicy {
    StockZero,
    DeclaredPicture(OwnedSites),
}

struct FilterStill {
    model: Box<dyn Device>,
    record: Record,
    policy: StillPolicy,
}

/// Row `y` of the declared picture of START `index`: ramps in `Y0, Y1, Cb, Cr` order, with the luminance moved per START.
fn picture_row(index: usize, y: usize, row: &mut [u8]) {
    for (group, bytes) in row.chunks_exact_mut(4).enumerate() {
        let x = 2 * group;
        let luminance = |x: usize| (32 + (x / 32 + y / 32 + 16 * index) % 192) as u8;
        bytes.copy_from_slice(&[luminance(x), luminance(x + 1), (64 + x * 256 / PITCH) as u8, (64 + y * 128 / ROWS) as u8]);
    }
}

impl FilterStill {
    fn refuse(cx: &mut Cx<'_>, address: u64, value: Option<u64>, reason: &str) {
        let access = value.map_or_else(|| "read".to_owned(), |value| format!("store of {value:#x}"));
        cx.unsupported(format!("{V2} refuses the {access} at {address:#x} from CPU{} PC {:#x}: {reason}", cx.cpu, cx.pc));
    }

    fn start(&mut self, cx: &mut Cx<'_>, value: u64) {
        if !self.record.filter_set {
            return Self::refuse(cx, START, Some(value), "no filter store since the last START");
        }
        let mut programmed = [0; PROGRAMMED.len()];
        for (word, register) in programmed.iter_mut().zip(PROGRAMMED) {
            *word = self.model.read(cx, register, 4) as u32;
        }
        let start = Start { cpu: cx.cpu, pc: cx.pc, value, programmed, tick: cx.now(), picture_sha256: None, raw_sha256: None };
        let window = self.model.read(cx, OUTPUT_WINDOW, 4);
        let pitch = self.model.read(cx, OUTPUT_PITCH, 4) & 0xffff;
        let width = picture_width(value);
        if window != (width << 16 | ROWS) as u64 || pitch != PITCH as u64 / 2 {
            return Self::refuse(cx, START, Some(value),
                &format!("output window {window:#x} and pitch {pitch:#x} are not {width}x3264 with rows of 9984 bytes"));
        }
        if let Err(error) = start.raster().validate(2 * width).and_then(|()| start.raw()) {
            return Self::refuse(cx, START, Some(value), &error);
        }
        self.record.due = Some(cx.now() + PICTURE_TICKS);
        self.record.filter_set = false;
        self.record.start_word = Some(value);
        self.record.starts.push(start);
    }

    fn complete(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        if self.record.due.is_none_or(|due| cx.now() < due) {
            return Ok(());
        }
        let index = self.record.starts.len() - 1;
        let start = self.record.starts.last_mut().ok_or("a declared picture is due without its START")?;
        if let Some([source, output]) = start.raw()? {
            let mut samples = vec![0; source.pitch * source.height];
            cx.ram_read(source.address, &mut samples)?;
            let mut digest = Sha256::new();
            for (y, row) in samples.chunks_exact(source.pitch).enumerate() {
                let row = &row[..packed_bytes(output.width)];
                cx.ram_write(output.address + (y * output.pitch) as u64, row)?;
                digest.update(row);
            }
            start.raw_sha256 = Some(format!("{:x}", digest.finalize()));
        }
        let raster = start.raster();
        let mut row = vec![0; 2 * raster.width];
        let mut digest = Sha256::new();
        for y in 0..ROWS {
            let address = raster.address + (y * PITCH) as u64;
            picture_row(index, y, &mut row);
            cx.ram_write(address, &row)?;
            cx.ram_read(address, &mut row)?;
            digest.update(&row);
        }
        start.picture_sha256 = Some(format!("{:x}", digest.finalize()));
        self.record.due = None;
        self.record.done = true;
        cx.raise_irq(PICTURE_IRQ.0, PICTURE_IRQ.1)
    }

    fn valid(&self, record: &Record) -> bool {
        match &self.policy {
            StillPolicy::StockZero => record.writes.is_empty()
                && !record.filter_set && record.start_word.is_none() && !record.done
                && record.due.is_none() && record.starts.is_empty(),
            StillPolicy::DeclaredPicture(owned) => record.stock_zero_by_cpu == [0, 0]
                && record.writes.iter().all(|write| write.admitted_with(&owned.stores))
                && (record.due.is_none() || !record.starts.is_empty()),
        }
    }

    fn decode(&self, state: &Checkpoint) -> Result<Record, String> {
        let record: Record = state.decode(self.name())?;
        if state.children().len() != 1 || !state.blobs().is_empty() || !self.valid(&record) {
            return Err("invalid second-filter scenario checkpoint".into());
        }
        self.model.validate_checkpoint(&state.children()[0])?;
        Ok(record)
    }
}

impl Device for FilterStill {
    fn name(&self) -> &'static str {
        match &self.policy {
            StillPolicy::StockZero => STOCK_ZERO,
            StillPolicy::DeclaredPicture(_) => V2,
        }
    }

    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 {
        if (ADDRESS..ADDRESS + u64::from(WIDTH)).contains(&address) {
            match &self.policy {
                StillPolicy::StockZero => cx.unmodeled(),
                StillPolicy::DeclaredPicture(_) => Self::refuse(cx, address, None, "the filter word has no known readback"),
            }
            return 0;
        }
        let value = self.model.read(cx, address, width);
        match (&self.policy, address) {
            (StillPolicy::DeclaredPicture(_), START) => self.record.start_word.unwrap_or(value),
            (StillPolicy::DeclaredPicture(_), STATUS) => value | u64::from(self.record.done),
            _ => value,
        }
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        if (ADDRESS..ADDRESS + u64::from(WIDTH)).contains(&address) {
            let write = Write { cpu: cx.cpu, pc: cx.pc, address, width, value };
            match &self.policy {
                StillPolicy::StockZero => {
                    if !write.admitted() || self.model.read(cx, SELECTOR, WIDTH) & SELECTOR_MASK != 0 {
                        return cx.unmodeled();
                    }
                    if cx.refusal().is_some() { return; }
                    let count = &mut self.record.stock_zero_by_cpu[write.cpu];
                    match count.checked_add(1) {
                        Some(next) => *count = next,
                        None => cx.fail("stock second-filter store count overflow"),
                    }
                }
                StillPolicy::DeclaredPicture(owned) => {
                    if !write.admitted_with(&owned.stores) {
                        return Self::refuse(cx, address, Some(value), "not stock's zero filter store and not a declared one");
                    }
                    self.record.writes.push(write);
                    self.record.filter_set = true;
                }
            }
            return;
        }
        if let StillPolicy::DeclaredPicture(owned) = &self.policy {
            if (address, width) == (STATUS, 4) && value & 1 != 0 {
                self.record.done = false;
            } else if self.record.due.is_some() {
                return Self::refuse(cx, address, Some(value), "the declared picture is not complete");
            }
            if (address, width) == (START, 4) {
                if value & !RAW_RESULT == START_WORD {
                    if cx.cpu != 0 || cx.pc != START_PC && !owned.starts.contains(&cx.pc) {
                        return Self::refuse(cx, START, Some(value), "not stock's START store and not a declared one");
                    }
                    return self.start(cx, value);
                }
                self.record.start_word = None;
            }
        }
        self.model.write(cx, address, width, value);
    }

    fn pollable(&self, address: u64, width: u8) -> bool { self.model.pollable(address, width) }

    fn next_deadline(&self, now: u64) -> Option<u64> {
        self.model.next_deadline(now).into_iter().chain(self.record.due).min()
    }

    fn event(&mut self, cx: &mut Cx<'_>, token: u64) {
        self.model.event(cx, token);
        if let Err(error) = self.complete(cx) {
            cx.fail(error);
        }
    }

    fn advance(&mut self, cx: &mut Cx<'_>) {
        self.model.advance(cx);
        if let Err(error) = self.complete(cx) {
            cx.fail(error);
        }
    }

    fn save(&self) -> Value { json!({"model": self.model.save(), "scenario": self.record}) }

    fn checkpoint(&self) -> Result<Checkpoint, String> {
        Ok(Checkpoint::encode(self.name(), &self.record)?.with_children(vec![self.model.checkpoint()?]))
    }

    fn validate_checkpoint(&self, state: &Checkpoint) -> Result<(), String> { self.decode(state).map(|_| ()) }

    fn restore_checkpoint(&mut self, state: &Checkpoint) -> Result<(), String> {
        let record = self.decode(state)?;
        self.model.restore_checkpoint(&state.children()[0])?;
        self.record = record;
        Ok(())
    }

    fn fingerprint(&self) -> Result<Value, String> {
        Ok(json!({"model": self.model.fingerprint()?, "scenario": self.record}))
    }
}

/// Returns the receipt node name and index for an unopened graph.
pub(crate) fn install(
    graph: &mut DeviceGraph, nodes: &BTreeMap<String, usize>, scenario: Option<Scenario>, owned: OwnedSites,
) -> Result<Option<(&'static str, usize)>, String> {
    if owned != OwnedSites::default() && scenario != Some(Scenario::SecondFilterSaveSoftwareV2) {
        return Err(format!("only {V2} takes further second-filter addresses"));
    }
    let (name, policy) = match scenario {
        None => (STOCK_ZERO, StillPolicy::StockZero),
        Some(Scenario::SecondFilterSaveSoftwareV1) => {
            let id = graph.register(ADDRESS, WIDTH.into(), Box::<Filter>::default())?;
            return Ok(Some((V1, id)));
        }
        Some(Scenario::SecondFilterSaveSoftwareV2) => (V2, StillPolicy::DeclaredPicture(owned)),
    };
    let &id = match nodes.get(STILL_NODE) {
        Some(id) => id,
        None if scenario.is_none() => return Ok(None),
        None => return Err(format!("{V2} requires the node {STILL_NODE}")),
    };
    let node = graph.nodes.get_mut(id).ok_or_else(|| format!("{name}: {STILL_NODE} is outside the graph"))?;
    if scenario.is_none() && !(node.device.name() == "exr2-isp-still-processor"
        && node.mappings.iter().any(|window| (window.base, window.size) == (SELECTOR, WIDTH.into())))
    {
        return Ok(None);
    }
    node.mappings.push(Mapping { base: ADDRESS, size: WIDTH.into() });
    let model = std::mem::replace(&mut node.device, Box::<Filter>::default());
    node.device = Box::new(FilterStill { model, record: Record::default(), policy });
    Ok(Some((name, id)))
}

fn report(scenario: Scenario, writes: &[Write], starts: &[Start], owned: &OwnedSites) -> Value {
    let mut report = json!({"scenario": scenario, "scope": SCOPE, "admitted_writes": writes});
    if scenario == Scenario::SecondFilterSaveSoftwareV2 {
        report["starts"] = json!(starts);
        if *owned != OwnedSites::default() { report["owned"] = json!(owned); }
    }
    report
}

pub fn receipt(session: &Session) -> Result<Option<(&'static str, Value)>, String> {
    const SCENARIO_FIELD: &str = "second_filter_scenario";
    if let Some(&id) = session.nodes.get(V1) {
        return session.board.inspect_device::<Filter, _>(id, |filter|
            Ok(Some((SCENARIO_FIELD, report(Scenario::SecondFilterSaveSoftwareV1, &filter.0, &[], &OwnedSites::default())))));
    }
    if let Some(&id) = session.nodes.get(V2) {
        return session.board.inspect_device::<FilterStill, _>(id, |still| {
            let StillPolicy::DeclaredPicture(owned) = &still.policy else {
                return Err("second-filter scenario node lacks the declared picture policy".into());
            };
            Ok(Some((SCENARIO_FIELD, report(Scenario::SecondFilterSaveSoftwareV2, &still.record.writes, &still.record.starts, owned))))
        });
    }
    match session.nodes.get(STOCK_ZERO) {
        Some(&id) => session.board.inspect_device::<FilterStill, _>(id, |still| {
            let by_cpu = still.record.stock_zero_by_cpu;
            let count = by_cpu[0].checked_add(by_cpu[1]).ok_or("stock second-filter store count overflow")?;
            Ok((count != 0).then(|| ("second_filter_stock_zero", json!({
                "count": count, "by_cpu": by_cpu,
                "pc": PC, "address": ADDRESS, "width": WIDTH, "value": 0, "selector": 0,
            }))))
        }),
        None => Ok(None),
    }
}

#[derive(Deserialize)]
struct SessionReceipt<'a> {
    #[serde(borrow)]
    second_filter_scenario: ScenarioReceipt<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScenarioReceipt<'a> {
    scenario: Scenario,
    scope: &'a str,
    admitted_writes: Vec<Write>,
    #[serde(default)]
    starts: Vec<Start>,
    #[serde(default)]
    owned: OwnedSites,
}

pub fn compare_receipts(stock: &[u8], owned: &[u8]) -> Result<(), String> {
    let parse = |bytes: &[u8]| -> Result<(Scenario, Vec<Write>, Vec<Start>), String> {
        let receipt: SessionReceipt = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let receipt = receipt.second_filter_scenario;
        if receipt.scope != SCOPE || !receipt.admitted_writes.iter().all(|write| write.admitted_with(&receipt.owned.stores)) {
            return Err("invalid second-filter scenario receipt".into());
        }
        // The two roles reach a START at different ticks.
        let starts = receipt.starts.into_iter().map(|start| Start { tick: 0, ..start }).collect();
        Ok((receipt.scenario, receipt.admitted_writes, starts))
    };
    let stock = parse(stock).map_err(|e| format!("stock: {e}"))?;
    let owned = parse(owned).map_err(|e| format!("owned: {e}"))?;
    if stock != owned {
        return Err("capture-path difference: second-filter scenario, admitted write sequence or still START differs".into());
    }
    if stock.1.is_empty() {
        return Err("neither role exercised the second-filter scenario".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_emulator::board::bus::{Bus, Mode};
    use fujimod_emulator_devices::test_host::TestHost;

    #[test]
    fn strict_bus_records_each_exact_store_and_refuses_every_variant() {
        let mut graph = DeviceGraph::new();
        let (_, id) = install(&mut graph, &BTreeMap::new(), Some(Scenario::SecondFilterSaveSoftwareV1), OwnedSites::default()).unwrap().unwrap();
        let mut bus = Bus::from_graph(Mode::Strict, graph).unwrap();
        let mut host = TestHost::default();
        for (pc, address, size, value) in [
            (0x0068_9490, 0xfff3_0014, 4, Some(0)),
            (0x0068_9490, 0xfff3_0011, 4, Some(0)),
            (0x0068_9490, 0xfff3_0010, 1, Some(0)),
            (0x0068_9490, 0xfff3_0010, 2, Some(0)),
            (0x0068_9490, 0xfff3_0010, 8, Some(0)),
            (0x0068_9490, 0xfff3_0010, 4, Some(1)),
            (0x0068_9494, 0xfff3_0010, 4, Some(0)),
            (0x0068_9490, 0xfff3_0010, 4, None),
        ] {
            assert!(bus.access(&mut host, 0, pc, address, size, value).is_err());
        }
        for _ in 0..2 {
            assert_eq!(bus.access(&mut host, 0, 0x0068_9490, 0xfff3_0010, 4, Some(0)), Ok(0));
        }
        let rows = bus.device_dyn(id).unwrap().save();
        let exact = json!({"cpu": 0, "pc": 0x0068_9490u64, "address": 0xfff3_0010u64, "width": 4, "value": 0});
        assert_eq!(rows, json!([exact, exact]));
        assert!(host.effects.is_empty());
    }

    #[test]
    fn default_configuration_admits_only_the_stock_zero_store_and_leaves_start_refused() {
        use crate::machine::{RunOutcome, tests::machine_with_code};
        use fujimod_emulator_cpu::{Register, arm};

        let mut machine = machine_with_code(&[]);
        let board = &machine.session.board;
        let pc = 0x0068_9490;
        // A32 STR r2, [r3].
        board.write_physical(pc, &0xe583_2000u32.to_le_bytes()).unwrap();
        for (register, value) in [
            (Register::Pc, pc),
            (Register::Arm32(arm::Register::R(2)), 0),
            (Register::Arm32(arm::Register::R(3)), 0xfff3_0010),
        ] {
            board.write_register(0, register, value).unwrap();
        }
        assert_eq!(machine.run(1), RunOutcome::Completed);

        let mut session = machine.session;
        let id = session.node("still_processor").unwrap();
        session.board.device_input::<FilterStill, _>(id, |still, cx| {
            for (site, address, width, value) in [
                (0x0068_9494, 0xfff3_0010, 4, 0),
                (pc, 0xfff3_0011, 4, 0),
                (pc, 0xfff3_0010, 1, 0),
                (pc, 0xfff3_0010, 2, 0),
                (pc, 0xfff3_0010, 8, 0),
                (pc, 0xfff3_0010, 4, 1),
            ] {
                (cx.cpu, cx.pc) = (0, site);
                still.write(cx, address, width, value);
                assert!(cx.take_refusal().is_some());
            }
            still.read(cx, 0xfff3_0010, 4);
            assert!(cx.take_refusal().is_some());

            for selector in 1..=3 {
                let control = selector << 8;
                still.write(cx, 0xfff3_0000, 4, control);
                assert!(cx.refusal().is_none());
                still.write(cx, 0xfff3_0010, 4, 0);
                assert!(cx.take_refusal().is_some());
                assert_eq!(still.read(cx, 0xfff3_0000, 4), control);
            }

            still.write(cx, 0xfff3_0000, 4, 0x400);
            (cx.cpu, cx.pc) = (1, pc);
            still.write(cx, 0xfff3_0010, 4, 0);
            assert!(cx.refusal().is_none());
            assert_eq!(still.read(cx, 0xfff3_0000, 4), 0x400);
            cx.cpu = 0;
            still.write(cx, 0xfff3_0000, 4, 0);
            for (address, value) in [(0xfff4_0038, 0x1320_0cc0), (0xfff4_0048, 0x1380), (0xfff4_0058, 0x0010_0000)] {
                still.write(cx, address, 4, value);
                assert!(cx.refusal().is_none());
            }
            cx.pc = 0x0067_47dc;
            still.write(cx, 0xfff4_0004, 4, 0x0100_0001);
            assert!(cx.take_refusal().is_some());
            Ok(())
        }).unwrap();
        let (field, record) = receipt(&session).unwrap().unwrap();
        assert_eq!(field, "second_filter_stock_zero");
        assert_eq!(record, json!({
            "count": 2, "by_cpu": [1, 1],
            "pc": pc, "address": 0xfff3_0010u64, "width": 4, "value": 0, "selector": 0,
        }));
    }

    #[test]
    fn comparison_rejects_different_counts_and_order() {
        let receipt = |cores: &[usize]| {
            let writes: Vec<_> = cores.iter().map(|&cpu| Write { cpu, pc: PC, address: ADDRESS, width: WIDTH, value: 0 }).collect();
            serde_json::to_vec(&json!({"second_filter_scenario": report(Scenario::SecondFilterSaveSoftwareV1, &writes, &[], &OwnedSites::default())})).unwrap()
        };
        let stock = receipt(&[0, 1]);
        assert_eq!(compare_receipts(&stock, &receipt(&[0, 1])), Ok(()));
        assert!(compare_receipts(&stock, &receipt(&[0])).is_err());
        assert!(compare_receipts(&stock, &receipt(&[1, 0])).is_err());
        assert!(compare_receipts(&stock, b"{}").is_err());
        assert!(compare_receipts(&receipt(&[]), &receipt(&[])).is_err());
    }

    /// The still processor's registers, with status bits cleared by writing them.
    #[derive(Default)]
    struct Words(BTreeMap<u64, u64>);

    impl Device for Words {
        fn name(&self) -> &'static str { "words" }
        fn read(&mut self, _: &mut Cx<'_>, address: u64, _: u8) -> u64 { self.0.get(&address).copied().unwrap_or(0) }
        fn write(&mut self, _: &mut Cx<'_>, address: u64, _: u8, value: u64) {
            let value = if address == 0xfff4_0084 { self.0.get(&address).unwrap_or(&0) & !value } else { value };
            self.0.insert(address, value);
        }
        fn checkpoint(&self) -> Result<Checkpoint, String> { Checkpoint::encode("words", &self.0) }
        fn validate_checkpoint(&self, state: &Checkpoint) -> Result<(), String> { state.decode::<BTreeMap<u64, u64>>("words").map(|_| ()) }
        fn restore_checkpoint(&mut self, state: &Checkpoint) -> Result<(), String> { self.0 = state.decode("words")?; Ok(()) }
    }

    const OUTPUT: u64 = 0x0010_0000;
    const STOCK_FILTER: (usize, u64, u64, u64) = (0, 0x0068_9490, 0xfff3_0010, 0);
    const STOCK_START: (usize, u64, u64, u64) = (0, 0x0067_47dc, 0xfff4_0004, 0x0100_0001);

    struct Rig { host: TestHost, still: Box<dyn Device> }

    impl Rig {
        /// The still processor programmed for a 4896x3264 picture in rows of 9984 bytes at `OUTPUT`, in RAM filled with 0xa5.
        fn new() -> Self { Self::with(OwnedSites::default()) }

        fn with(owned: OwnedSites) -> Self {
            let mut graph = DeviceGraph::new();
            let id = graph.register(0xfff4_0000, 0x100, Box::<Words>::default()).unwrap();
            let nodes = BTreeMap::from([("still_processor".to_owned(), id)]);
            install(&mut graph, &nodes, Some(Scenario::SecondFilterSaveSoftwareV2), owned).unwrap().unwrap();
            let host = TestHost { ram: vec![0xa5; 0x0010_0000 + 9984 * 3264 + 0x1000], ..TestHost::default() };
            let mut rig = Self { host, still: graph.nodes.remove(id).device };
            for (address, value) in [(0xfff4_0038, 0x1320_0cc0), (0xfff4_0048, 0x1380), (0xfff4_0058, OUTPUT)] {
                rig.store((0, 0x0067_5000, address, value)).unwrap();
            }
            rig
        }

        fn store(&mut self, (cpu, pc, address, value): (usize, u64, u64, u64)) -> Result<(), String> {
            let mut cx = Cx::new(&mut self.host, cpu, pc, 0);
            self.still.write(&mut cx, address, 4, value);
            cx.take_refusal().map_or(Ok(()), Err)
        }

        fn load(&mut self, address: u64) -> Result<u64, String> {
            let mut cx = Cx::new(&mut self.host, 0, 0x0067_0000, 0);
            let value = self.still.read(&mut cx, address, 4);
            cx.take_refusal().map_or(Ok(value), Err)
        }

        fn at(&mut self, tick: u64) {
            self.host.now = tick;
            let mut cx = Cx::new(&mut self.host, usize::MAX, 0, 0);
            self.still.event(&mut cx, 0);
            assert_eq!(cx.take_refusal(), None);
        }

        fn row(&self, y: usize) -> &[u8] { &self.host.ram[OUTPUT as usize + y * 9984..][..9984] }
    }

    #[test]
    fn a_start_delivers_the_whole_picture_then_its_status_and_interrupt() {
        let mut rig = Rig::new();
        rig.host.now = 50;
        rig.store(STOCK_FILTER).unwrap();
        rig.store(STOCK_START).unwrap();
        assert_eq!(rig.still.next_deadline(50), Some(1050));
        rig.at(1049);
        assert_eq!((rig.load(0xfff4_0084), rig.host.irqs.len()), (Ok(0), 0));
        assert!(rig.host.ram.iter().all(|byte| *byte == 0xa5));
        rig.at(1050);
        assert_eq!((rig.load(0xfff4_0084), &rig.host.irqs[..]), (Ok(1), &[(0, 61)][..]));
        assert!((0..3264).all(|y| rig.row(y)[..9792].chunks(4).all(|group| group != [0xa5; 4])));
        assert!((0..3264).all(|y| rig.row(y)[9792..].iter().all(|byte| *byte == 0xa5)));
        let end = OUTPUT as usize + 3264 * 9984;
        assert!(rig.host.ram[..OUTPUT as usize].iter().chain(&rig.host.ram[end..]).all(|byte| *byte == 0xa5));
        rig.store((0, 0x0067_5000, 0xfff4_0084, 1)).unwrap();
        assert_eq!(rig.load(0xfff4_0084), Ok(0));
    }

    #[test]
    fn a_raw_start_also_stores_the_source_samples_over_a_window_that_slides_back() {
        const RAW_START: (usize, u64, u64, u64) = (0, 0x0067_47dc, 0xfff4_0004, 0x0100_0003);
        let (source, output) = (OUTPUT as usize + 9984 * 3264 + 4096, OUTPUT as usize + 9984 * 3264);
        let mut rig = Rig::new();
        rig.host.ram.resize(source + 8 * 48, 0xa5);
        let sample = |x: usize, y: usize| (100 * y + x) as u8;
        for y in 0..8 { for x in 0..24 { rig.host.ram[source + 48 * y + x] = sample(x, y); } }
        for (address, value) in [(0x08, 0x1_0115), (0x50, source), (0x64, 15 << 16 | 7), (0x44, 32), (0x60, output), (0x40, 16 << 16 | 8), (0x4c, 32)] {
            rig.store((0, 0, 0xfff4_0000 + address, value as u64)).unwrap();
        }
        rig.store(STOCK_FILTER).unwrap();
        assert!(rig.store(RAW_START).unwrap_err().contains("4992x3264"));
        rig.store((0, 0, 0xfff4_0038, 0x1380_0cc0)).unwrap();
        rig.store(RAW_START).unwrap();
        assert_eq!(rig.load(0xfff4_0004), Ok(0x0100_0003));
        rig.at(1_000);
        assert_eq!(rig.host.irqs, [(0, 61)]);
        for y in 0..8 {
            assert!((0..24).all(|x| rig.host.ram[output + 48 * y + x] == sample(x, y)), "row {y}");
            assert!(rig.host.ram[output + 48 * y + 24..output + 48 * (y + 1)].iter().all(|byte| *byte == 0xa5));
        }
        rig.store((0, 0, 0xfff4_0084, 1)).unwrap();
        for (address, value) in [(0x40, 16 << 16 | 7), (0x08, 0x115), (0x60, OUTPUT), (0x4c, 8)] {
            let before = rig.load(0xfff4_0000 + address).unwrap();
            rig.store((0, 0, 0xfff4_0000 + address, value)).unwrap();
            rig.store(STOCK_FILTER).unwrap();
            assert!(rig.store(RAW_START).unwrap_err().contains("second-filter-save-software-v2"), "{address:#x}");
            rig.store((0, 0, 0xfff4_0000 + address, before)).unwrap();
        }
    }

    #[test]
    fn declared_addresses_start_and_store_beside_stocks_own_and_keep_every_other_check() {
        const OWNED_FILTER: (usize, u64, u64, u64) = (0, 0x0135_7000, 0xfff3_0010, 0);
        const OWNED_START: (usize, u64, u64, u64) = (0, 0x0135_78b8, 0xfff4_0004, 0x0100_0001);
        assert!(Rig::new().store(OWNED_FILTER).is_err());
        let mut rig = Rig::with(OwnedSites { stores: vec![0x0135_7000], starts: vec![0x0135_78b8] });
        assert!(rig.store(OWNED_START).unwrap_err().contains("no filter store"));
        for (filter, start, end) in [(OWNED_FILTER, OWNED_START, 2_000), (STOCK_FILTER, STOCK_START, 4_000)] {
            rig.store(filter).unwrap();
            assert!(rig.store((1, start.1, start.2, start.3)).is_err());
            assert!(rig.store((0, start.1 + 4, start.2, start.3)).is_err());
            rig.store(start).unwrap();
            rig.at(end);
            rig.store((0, 0x0067_5000, 0xfff4_0084, 1)).unwrap();
        }
        let saved = rig.still.checkpoint().unwrap();
        rig.still.validate_checkpoint(&saved).unwrap();
        assert!(Rig::new().still.validate_checkpoint(&saved).is_err());
        assert_eq!(rig.host.irqs.len(), 2);
    }

    #[test]
    fn a_second_shot_gets_another_picture() {
        let mut rig = Rig::new();
        let mut pictures = Vec::new();
        for shot in 0..2 {
            rig.store(STOCK_FILTER).unwrap();
            rig.store(STOCK_START).unwrap();
            rig.at((shot + 1) * 5_000);
            rig.store((0, 0x0067_5000, 0xfff4_0084, 1)).unwrap();
            pictures.push(rig.row(1000).to_vec());
        }
        assert_ne!(pictures[0], pictures[1]);
        assert_eq!(rig.host.irqs, [(0, 61), (0, 61)]);
    }

    #[test]
    fn every_other_start_and_filter_store_is_refused_by_name() {
        let refusals: [(fn(&mut Rig), (usize, u64, u64, u64)); 9] = [
            (|_| (), STOCK_START),
            (|_| (), (0, 0x0068_9490, 0xfff3_0010, 1)),
            (|_| (), (0, 0x0068_9494, 0xfff3_0010, 0)),
            (|rig| rig.store(STOCK_FILTER).unwrap(), (1, 0x0067_47dc, 0xfff4_0004, 0x0100_0001)),
            (|rig| rig.store(STOCK_FILTER).unwrap(), (0, 0x0067_4838, 0xfff4_0004, 0x0100_0001)),
            (|rig| { rig.store(STOCK_FILTER).unwrap(); rig.store((0, 0, 0xfff4_0038, 0x0d80_0900)).unwrap(); }, STOCK_START),
            (|rig| { rig.store(STOCK_FILTER).unwrap(); rig.store((0, 0, 0xfff4_0048, 0x1400)).unwrap(); }, STOCK_START),
            (|rig| { rig.store(STOCK_FILTER).unwrap(); rig.store((0, 0, 0xfff4_0058, 0x3fff_0000)).unwrap(); }, STOCK_START),
            (|rig| { rig.store(STOCK_FILTER).unwrap(); rig.store(STOCK_START).unwrap(); }, (0, 0x0067_5000, 0xfff4_0058, 0)),
        ];
        for (index, (prepare, store)) in refusals.into_iter().enumerate() {
            let mut rig = Rig::new();
            prepare(&mut rig);
            let error = rig.store(store).expect_err(&format!("case {index}"));
            assert!(error.contains("second-filter-save-software-v2"), "{error}");
        }
        let mut rig = Rig::new();
        assert!(rig.load(0xfff3_0010).unwrap_err().contains("second-filter-save-software-v2"));
    }

    #[test]
    fn a_checkpoint_taken_before_the_picture_delivers_it() {
        let mut rig = Rig::new();
        rig.store(STOCK_FILTER).unwrap();
        rig.store(STOCK_START).unwrap();
        let saved = rig.still.checkpoint().unwrap();
        let mut resumed = Rig::new();
        resumed.still.validate_checkpoint(&saved).unwrap();
        resumed.still.restore_checkpoint(&saved).unwrap();
        for rig in [&mut rig, &mut resumed] { rig.at(1_000); }
        assert_eq!(resumed.host.irqs, [(0, 61)]);
        assert_eq!(rig.host.ram, resumed.host.ram);
    }

    #[test]
    fn a_v2_run_document_opens_and_admits_the_filter_store() {
        use crate::run::{RunDocument, ValidatedUpdate, open};
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let mut document: Value = serde_json::from_slice(include_bytes!("../data/xm1-150.json")).unwrap();
        document["second_filter_scenario"] = json!("second-filter-save-software-v2");
        let document = RunDocument::parse(&serde_json::to_vec(&document).unwrap()).unwrap();
        let update = ValidatedUpdate(vec![0xff; document.update_flash_offset + 2048]);
        let mut session = open(&document, &update, &vec![0; document.boot_rom.bytes]).unwrap();
        let id = session.node("still_processor").unwrap();
        session.board.device_input::<FilterStill, _>(id, |still, cx| {
            (cx.cpu, cx.pc) = (0, 0x0068_9490);
            still.write(cx, 0xfff3_0010, 4, 0);
            cx.refusal().map_or(Ok(()), |error| Err(error.to_owned()))
        }).unwrap();
        let (field, receipt) = receipt(&session).unwrap().unwrap();
        assert_eq!(field, "second_filter_scenario");
        assert_eq!(receipt["scenario"], "second-filter-save-software-v2");
        assert_eq!(receipt["admitted_writes"].as_array().unwrap().len(), 1);
    }
}
