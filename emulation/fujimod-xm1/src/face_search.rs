//! A declared face search that finds nothing: its START raises the completion interrupt after a declared time.
//! The register bank keeps its words as before, so every result register reads what the guest last wrote, or 0.

use fujimod_emulator::session::Session;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::graph::DeviceGraph;
use fujimod_emulator_devices::{Cx, Device};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const NODE: &str = "face_detector";
const START: u64 = 0xfff1_4004;
/// Stock's handler at `0x1069838` writes 1 here.
const ACKNOWLEDGE: u64 = 0xfff1_48f4;
/// Stock installs the handler as interrupt 63, which its table at `0x7c9124` maps to this line.
const LINE: u32 = 47;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Record {
    /// The core and the completion tick of the search in progress.
    running: Option<(usize, u64)>,
    starts: Vec<(usize, u64, u64)>,
    completed: Vec<u64>,
    acknowledged: Vec<u64>,
    /// Reads after a completion and before the next START: instruction, register, value.
    result_reads: BTreeSet<(u64, u64, u64)>,
}

struct EmptySearch { model: Box<dyn Device>, ticks: u64, record: Record }

impl EmptySearch {
    fn complete(&mut self, cx: &mut Cx<'_>) {
        let Some((core, due)) = self.record.running else { return };
        if cx.now() < due { return; }
        self.record.running = None;
        self.record.completed.push(cx.now());
        if let Err(error) = cx.raise_irq(core, LINE) { cx.fail(error); }
    }

    fn decode(&self, state: &Checkpoint) -> Result<Record, String> {
        let record: Record = state.decode(self.name())?;
        let [model] = state.children() else { return Err("invalid face search checkpoint".into()) };
        if record.running.is_some_and(|(core, _)| core > 1) { return Err("invalid face search checkpoint".into()); }
        self.model.validate_checkpoint(model)?;
        Ok(record)
    }
}

impl Device for EmptySearch {
    fn name(&self) -> &'static str { "declared-empty-face-search" }

    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 {
        let value = self.model.read(cx, address, width);
        if self.record.running.is_none() && !self.record.completed.is_empty() {
            self.record.result_reads.insert((cx.pc, address, value));
        }
        value
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        match (address, width, value) {
            (START, 4, 1) if self.record.running.is_some() => {
                return cx.unsupported(format!("face search START from PC {:#x} while a search runs", cx.pc));
            }
            (START, 4, 1) => {
                self.record.running = Some((cx.cpu, cx.now() + self.ticks));
                self.record.starts.push((cx.cpu, cx.pc, cx.now()));
            }
            (ACKNOWLEDGE, 4, 1) => self.record.acknowledged.push(cx.now()),
            _ => {}
        }
        self.model.write(cx, address, width, value);
    }

    fn pollable(&self, address: u64, width: u8) -> bool { self.model.pollable(address, width) }

    fn next_deadline(&self, now: u64) -> Option<u64> {
        self.model.next_deadline(now).into_iter().chain(self.record.running.map(|(_, due)| due)).min()
    }

    fn event(&mut self, cx: &mut Cx<'_>, token: u64) {
        self.model.event(cx, token);
        self.complete(cx);
    }

    fn advance(&mut self, cx: &mut Cx<'_>) {
        self.model.advance(cx);
        self.complete(cx);
    }

    fn save(&self) -> Value { json!({"model": self.model.save(), "search": self.record}) }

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

    fn fingerprint(&self) -> Result<Value, String> { Ok(json!({"model": self.model.fingerprint()?, "search": self.record})) }
}

/// Puts the declared search in front of the bank's model.
pub(crate) fn install(graph: &mut DeviceGraph, nodes: &BTreeMap<String, usize>, ticks: Option<u64>) -> Result<(), String> {
    let Some(ticks) = ticks else { return Ok(()) };
    if ticks == 0 { return Err("the declared face search takes at least one tick".into()); }
    let node = nodes.get(NODE).and_then(|&id| graph.nodes.get_mut(id)).ok_or_else(|| format!("the face search needs the node {NODE}"))?;
    let model = std::mem::replace(&mut node.device, Box::new(Vacant));
    node.device = Box::new(EmptySearch { model, ticks, record: Record::default() });
    Ok(())
}

/// Holds a node's place while its device moves into the wrapper.
pub(crate) struct Vacant;

impl Device for Vacant {
    fn name(&self) -> &'static str { "vacant" }
    fn read(&mut self, cx: &mut Cx<'_>, _: u64, _: u8) -> u64 { cx.unmodeled(); 0 }
    fn write(&mut self, cx: &mut Cx<'_>, _: u64, _: u8, _: u64) { cx.unmodeled(); }
    fn checkpoint(&self) -> Result<Checkpoint, String> { Err("a vacant node has no state".into()) }
    fn validate_checkpoint(&self, _: &Checkpoint) -> Result<(), String> { Err("a vacant node has no state".into()) }
    fn restore_checkpoint(&mut self, _: &Checkpoint) -> Result<(), String> { Err("a vacant node has no state".into()) }
}

pub(crate) fn receipt(session: &Session) -> Result<Option<Value>, String> {
    let Some(&id) = session.nodes.get(NODE) else { return Ok(None) };
    if !session.board.inspect_device::<EmptySearch, _>(id, |_| Ok(())).is_ok() { return Ok(None); }
    session.board.inspect_device::<EmptySearch, _>(id, |search| {
        let hex = |value: &u64| format!("{value:#010x}");
        Ok(json!({
            "starts": search.record.starts.iter().map(|(core, pc, tick)| json!({"core": core, "pc": hex(pc), "tick": tick})).collect::<Vec<_>>(),
            "completed": search.record.completed, "acknowledged": search.record.acknowledged,
            "result_reads": search.record.result_reads.iter().map(|(pc, address, value)| [hex(pc), hex(address), hex(value)]).collect::<Vec<_>>(),
        }))
    }).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_emulator_devices::test_host::TestHost;

    #[derive(Default)]
    struct Words(BTreeMap<u64, u64>);

    impl Device for Words {
        fn name(&self) -> &'static str { "words" }
        fn read(&mut self, _: &mut Cx<'_>, address: u64, _: u8) -> u64 { self.0.get(&address).copied().unwrap_or(0) }
        fn write(&mut self, _: &mut Cx<'_>, address: u64, _: u8, value: u64) { self.0.insert(address, value); }
        fn checkpoint(&self) -> Result<Checkpoint, String> { Checkpoint::encode("words", &self.0) }
        fn validate_checkpoint(&self, state: &Checkpoint) -> Result<(), String> { state.decode::<BTreeMap<u64, u64>>("words").map(|_| ()) }
        fn restore_checkpoint(&mut self, state: &Checkpoint) -> Result<(), String> { self.0 = state.decode("words")?; Ok(()) }
    }

    fn device(ticks: u64) -> Box<dyn Device> {
        let mut graph = DeviceGraph::new();
        let id = graph.register(0xfff1_4000, 0x1000, Box::<Words>::default()).unwrap();
        install(&mut graph, &BTreeMap::from([(NODE.to_owned(), id)]), Some(ticks)).unwrap();
        graph.nodes.remove(id).device
    }

    fn start(device: &mut dyn Device, host: &mut TestHost, core: usize) -> Option<String> {
        let mut cx = Cx::new(host, core, 0x0106_b000, 0);
        device.write(&mut cx, 0xfff1_4004, 4, 1);
        cx.take_refusal()
    }

    fn at(device: &mut dyn Device, host: &mut TestHost, tick: u64) {
        host.now = tick;
        device.event(&mut Cx::new(host, usize::MAX, 0, 0), 0);
    }

    #[test]
    fn each_start_ends_once_after_its_time_with_no_faces() {
        let (mut host, mut search) = (TestHost::default(), device(500));
        for (begin, core) in [(100, 0), (2_000, 1)] {
            host.now = begin;
            assert_eq!(start(&mut *search, &mut host, core), None);
            assert_eq!(search.next_deadline(begin), Some(begin + 500));
            assert!(start(&mut *search, &mut host, core).is_some());
            at(&mut *search, &mut host, begin + 499);
            let before = host.irqs.len();
            at(&mut *search, &mut host, begin + 500);
            at(&mut *search, &mut host, begin + 900);
            assert_eq!((before + 1, host.irqs.last()), (host.irqs.len(), Some(&(core, 47))));
            assert_eq!(search.read(&mut Cx::new(&mut host, core, 0, 0), 0xfff1_4600, 4), 0);
        }
    }

    #[test]
    fn a_search_saved_while_it_runs_ends_after_the_restore() {
        let (mut host, mut search) = (TestHost::default(), device(500));
        start(&mut *search, &mut host, 0);
        let saved = search.checkpoint().unwrap();
        let mut resumed = device(500);
        resumed.validate_checkpoint(&saved).unwrap();
        resumed.restore_checkpoint(&saved).unwrap();
        at(&mut *resumed, &mut host, 500);
        assert_eq!(host.irqs, [(0, 47)]);
    }
}
