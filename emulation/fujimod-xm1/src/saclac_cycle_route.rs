use super::saclac_interface::Event;
use super::{Address, Binding, Origin, parse_hex, require};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::{NonZeroU8, NonZeroU16};

const ENABLE_PASSES: [u8; 4] = [1, 2, 3, 1];

#[derive(Deserialize)]
struct Document {
    schema: u32,
    wake_callback: String,
    start_delivery: NonZeroU16,
    hold_cycles: NonZeroU8,
    window_cycles: NonZeroU8,
    timeout_ticks: u64,
    images: Vec<ImageDocument>,
}

#[derive(Deserialize)]
struct ImageDocument {
    sha256: String,
    enable: String,
    pass: String,
    owned_probes: Option<OwnedProbes>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedProbes { acquisition: String, planner: String }

#[derive(Clone, Copy)]
pub(super) enum DeliveryProbe { StockReceive, OwnedCollector(Address) }

impl DeliveryProbe {
    pub(super) fn address(self) -> Address {
        match self { Self::StockReceive => Address(0x0072_5418), Self::OwnedCollector(entry) => entry }
    }
}

#[derive(Clone, Copy)]
pub(super) enum PlannerProbe { Stock, OwnedEntry(Address) }

impl PlannerProbe {
    pub(super) fn entry(self) -> Option<Address> {
        match self { Self::Stock => None, Self::OwnedEntry(entry) => Some(entry) }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct PassSample { at: Origin, stored: u8, submitted: u8 }

#[derive(Default, Serialize)]
struct EnableSequence {
    enable: Option<Origin>,
    first_acquisition_completion: Option<Origin>,
    inactive_callbacks: u16,
    wakes_since_delivery: u16,
    passes: Vec<PassSample>,
    selection: Option<Origin>,
    first_fourth: Option<u16>,
    first_timing_range: Option<u16>,
}

impl EnableSequence {
    fn check(&self) -> Result<(), String> {
        require(self.first_acquisition_completion.is_some(), "Root cycle route: missing acquisition delivery since enable")?;
        require(self.passes.iter().map(|sample| (sample.stored, sample.submitted)).eq(ENABLE_PASSES.map(|pass| (pass, pass))),
            "Root cycle route: auxiliary passes since enable are not 1, 2, 3, 1")?;
        require(self.first_acquisition_completion.unwrap().instructions < self.passes[0].at.instructions,
            "Root cycle route: auxiliary submit preceded first acquisition delivery")?;
        require(self.selection.is_some_and(|selection|
            self.passes[2].at.instructions < selection.instructions && selection.instructions < self.passes[3].at.instructions),
            "Root cycle route: first selection is not between storing pass 3 and wrapping to pass 1")?;
        require(self.first_fourth.is_some() && self.first_fourth == self.first_timing_range,
            "Root cycle route: first Fourth and first timing-range request are in different active cycles")
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct ActiveCycle {
    pub(super) at: Origin,
    delivery: u16,
    bank: Address,
    pass: u8,
    phase: u8,
}

#[derive(Serialize)]
struct ReenteredDelivery { post: AcquisitionPost, original: Origin, reentry: Origin }

#[derive(Default, Serialize)]
pub(super) struct Witness {
    pub(super) start: Option<ActiveCycle>,
    pub(super) release: Option<Origin>,
    pub(super) end: Option<Origin>,
    active_cycles: Vec<ActiveCycle>,
    deduplicated_probes: Vec<ReenteredDelivery>,
    offset_from_anchor: Option<i32>,
    refusal: Option<String>,
    sequence: EnableSequence,
    plateau: Plateau,
}

const FRAME_INPUTS: [(u32, u32); 2] = [(0x016f_4968, 0x016f_6740), (0x1ffb_0000, 0x2000_0000)];
const BANK_DOMAINS: [(u32, u32); 3] = [(0x016f_30cc, 0x016f_447c), FRAME_INPUTS[0], FRAME_INPUTS[1]];
pub(super) const CURRENT_TASK: u32 = 0x4005_4760;
pub(super) const CONTEXT_DEPTH: u32 = 0x4005_45a4;
pub(super) const fn task_cell_physical(address: u32) -> u32 { address & !0x4000_0000 }
pub(super) const ROOT_TASK_NODE: u32 = 0x4005_ff0c + 56 * 42;

#[derive(Clone, Copy, Debug, Serialize)]
struct ReadDifference { address: u32, first: u8, later: u8 }

#[derive(Default, Serialize)]
struct Plateau {
    input_bytes: BTreeMap<u32, u8>,
    first_change: Option<ReadDifference>,
    first_unmapped_read: Option<u32>,
    #[serde(skip)]
    task_node: u32,
    #[serde(skip)]
    context_depth: u32,
    #[serde(skip)]
    cursor: usize,
}

impl Plateau {
    fn read(&mut self, address: u32, bytes: &[u8]) {
        for (offset, &later) in bytes.iter().enumerate() {
            let address = address + offset as u32;
            if FRAME_INPUTS.iter().any(|&(low, high)| (low..high).contains(&address)) {
                let first = *self.input_bytes.entry(address).or_insert(later);
                if first != later { self.first_change.get_or_insert(ReadDifference { address, first, later }); }
            } else if BANK_DOMAINS.iter().any(|&(low, high)| (low..high).contains(&address)) {
                self.first_unmapped_read.get_or_insert(address);
            }
        }
    }

    fn check(&self) -> Result<(), String> {
        if let Some(address) = self.first_unmapped_read {
            return Err(format!("Root cycle route: read outside the mapped frame inputs at {address:#010x}"));
        }
        if let Some(ReadDifference { address, first, later }) = self.first_change {
            return Err(format!("Root cycle route: mapped frame input at {address:#010x} changed from {first:#04x} to {later:#04x}"));
        }
        require(!self.input_bytes.is_empty(), "Root cycle route: no mapped frame reads were observed")
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Edge { Continue, Start, End }

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(super) struct AcquisitionPost(pub(super) u64);

pub(super) struct CycleRoute {
    pub(super) wake_callback: Address,
    pub(super) enable_entry: Address,
    pub(super) delivery_probe: DeliveryProbe,
    pub(super) planner_probe: PlannerProbe,
    pub(super) pass_address: Address,
    pub(super) timeout_ticks: u64,
    pub(super) witness: Witness,
    start_delivery: u16,
    hold_cycles: u8,
    window_cycles: u8,
    deliveries: u16,
    last_delivery: Option<(AcquisitionPost, Origin)>,
}

impl CycleRoute {
    pub(super) fn parse(bytes: &[u8], binding: &Binding) -> Result<Self, String> {
        let doc: Document = serde_json::from_slice(bytes).map_err(|error| format!("Root cycle route: {error}"))?;
        require(doc.schema == 2, "Root cycle route: unsupported schema")?;
        require(doc.hold_cycles < doc.window_cycles && doc.timeout_ticks > 0, "Root cycle route: invalid bounds")?;
        require(doc.window_cycles.get() >= 12, "Root cycle route: fewer than 12 active cycles")?;
        let mut matches = doc.images.iter().filter(|image| image.sha256 == binding.sha256);
        let image = matches.next().ok_or("Root cycle route: no pass binding for this DAT")?;
        require(matches.next().is_none(), "Root cycle route: repeated DAT binding")?;
        let wake_callback = Address(parse_hex(&doc.wake_callback)?);
        let enable_entry = Address(parse_hex(&image.enable)?);
        let (delivery_probe, planner_probe) = match (enable_entry.0, &image.owned_probes) {
            (0x00f3_7e90, None) => (DeliveryProbe::StockReceive, PlannerProbe::Stock),
            (0x00aa_94a4, None) => (DeliveryProbe::OwnedCollector(Address(0x00ad_a170)), PlannerProbe::OwnedEntry(Address(0x00ac_11a0))),
            (0x00aa_94b0, None) => (DeliveryProbe::OwnedCollector(Address(0x00ad_a17c)), PlannerProbe::OwnedEntry(Address(0x00ac_11ac))),
            (_, Some(probes)) => {
                let acquisition = parse_hex(&probes.acquisition)?;
                let planner = parse_hex(&probes.planner)?;
                require([enable_entry.0, acquisition, planner].into_iter().all(|address| address != 0 && address % 4 == 0),
                    "Root cycle route: invalid owned probe address")?;
                (DeliveryProbe::OwnedCollector(Address(acquisition)), PlannerProbe::OwnedEntry(Address(planner)))
            }
            _ => return Err("Root cycle route: no bound acquisition and planner probes for this enable entry".into()),
        };
        require(wake_callback.0 % 4 == 0, "Root cycle route: unaligned wake callback")?;
        Ok(Self {
            wake_callback, enable_entry, delivery_probe, planner_probe, pass_address: Address(parse_hex(&image.pass)?),
            timeout_ticks: doc.timeout_ticks, start_delivery: doc.start_delivery.get(), hold_cycles: doc.hold_cycles.get(),
            window_cycles: doc.window_cycles.get(), witness: Witness::default(), deliveries: 0, last_delivery: None,
        })
    }

    pub(super) fn enable(&mut self, at: Origin) -> Result<(), String> {
        require(self.witness.start.is_none(), "Root cycle route: Root re-enabled inside the active window")?;
        self.deliveries = 0;
        self.witness.sequence = EnableSequence { enable: Some(at), ..EnableSequence::default() };
        Ok(())
    }

    pub(super) fn wake(&mut self, at: Origin) {
        let sequence = &mut self.witness.sequence;
        if sequence.enable.is_some() && sequence.first_acquisition_completion.is_none() {
            sequence.wakes_since_delivery += 1;
        }
        if self.witness.start.is_some_and(|start| start.at.instructions < at.instructions)
            && self.deliveries - self.start_delivery + 1 == u16::from(self.hold_cycles) {
            self.witness.release.get_or_insert(at);
        }
    }

    pub(super) fn anchor(&mut self) {
        self.witness.offset_from_anchor = Some(i32::from(self.start_delivery) - i32::from(self.deliveries) - 1);
    }

    pub(super) fn require_started(&self) -> Result<(), String> {
        require(self.witness.start.is_some(), "Root cycle route: declared acquisition delivery not reached")
    }

    pub(super) fn finish(&mut self) {
        let offset = self.witness.offset_from_anchor;
        self.witness.refusal = require(offset.is_some_and(|offset| offset.abs() < 3),
            "Root cycle route: anchor offset unavailable or outside two active cycles")
            .and_then(|()| self.witness.plateau.check()).err();
    }

    pub(super) fn interface(&mut self, at: Origin, event: &Event, read_pass: impl FnOnce() -> Result<u8, String>) -> Result<(), String> {
        let sequence = &mut self.witness.sequence;
        if sequence.enable.is_none() { return Ok(()); }
        match event {
            Event::PeerRequest { queue: 45, operation: 0x3d02, payload } if sequence.passes.len() < ENABLE_PASSES.len() => {
                let submitted = *payload.get(4).ok_or("Root cycle route: auxiliary request has no pass")?;
                sequence.passes.push(PassSample { at, stored: read_pass()?, submitted });
            }
            Event::PeerRequest { queue: 45, operation: 0x3d01, .. } => { sequence.selection.get_or_insert(at); }
            Event::PeerRequest { queue: 3, operation: 0x13be, .. } => { sequence.first_timing_range.get_or_insert(self.deliveries); }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn delivery(&mut self, post: AcquisitionPost, at: Origin, bank: Option<Address>, read_pass: impl FnOnce() -> Result<u8, String>,
        read_phase: impl FnOnce() -> Result<u8, String>) -> Result<Edge, String> {
        let sequence = &mut self.witness.sequence;
        if sequence.enable.is_none() { return Ok(Edge::Continue); }
        if let Some((pending, original)) = self.last_delivery {
            if pending == post {
                self.witness.deduplicated_probes.push(ReenteredDelivery { post, original, reentry: at });
                return Ok(Edge::Continue);
            }
        }
        self.last_delivery = Some((post, at));
        self.deliveries = self.deliveries.checked_add(1).ok_or("Root cycle route: delivery count overflow")?;
        let phase = read_phase()?;
        require(phase <= 3, "Root cycle route: planner phase is out of range")?;
        if phase == 3 { sequence.first_fourth.get_or_insert(self.deliveries); }
        if self.deliveries == 1 {
            sequence.first_acquisition_completion = Some(at);
            sequence.inactive_callbacks = sequence.wakes_since_delivery.saturating_sub(1);
        }
        if self.deliveries < self.start_delivery { return Ok(Edge::Continue); }
        if self.deliveries - self.start_delivery == u16::from(self.window_cycles) {
            self.witness.end = Some(at);
            return Ok(Edge::End);
        }
        let bank = bank.ok_or("Root cycle route: no published bank at delivery")?;
        let pass = read_pass()?;
        require(pass <= 3, "Root cycle route: auxiliary pass is out of range")?;
        let active = ActiveCycle { at, delivery: self.deliveries, bank, pass, phase };
        self.witness.active_cycles.push(active);
        if self.deliveries == self.start_delivery {
            sequence.check()?;
            self.witness.start = Some(active);
            return Ok(Edge::Start);
        }
        Ok(Edge::Continue)
    }

    pub(super) fn bank_domains() -> impl Iterator<Item = (u32, u32)> { BANK_DOMAINS.into_iter() }

    pub(super) fn task_context(&mut self, task_node: u32, context_depth: u32) {
        self.witness.plateau.task_node = task_node;
        self.witness.plateau.context_depth = context_depth;
    }

    pub(super) fn check_task_context(&self, task_node: u32, context_depth: u32) -> Result<(), String> {
        let plateau = &self.witness.plateau;
        require((plateau.task_node, plateau.context_depth) == (task_node, context_depth),
            "Root cycle route: bank read journal lost its task context")
    }

    pub(super) fn read_rows(&mut self, rows: &[serde_json::Value], from: u64, end: u64) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Read { core: usize, address: u32, physical: u32, size: usize, value: Option<u64>, instructions: u64 }
        let plateau = &mut self.witness.plateau;
        for row in rows.get(plateau.cursor..).ok_or("Root cycle route: bank read cursor exceeds its rows")? {
            let source = row.get("source").and_then(serde_json::Value::as_str);
            if source == Some("cpu-write") {
                let cell = [row.get("address"), row.get("physical")].into_iter().flatten().filter_map(serde_json::Value::as_u64)
                    .map(|cell| task_cell_physical(cell as u32))
                    .find(|&cell| cell == task_cell_physical(CURRENT_TASK) || cell == task_cell_physical(CONTEXT_DEPTH));
                if let Some(cell) = cell {
                    let tracked = Read::deserialize(row).map_err(|error| format!("Root cycle task cell: {error}"))?;
                    let value = tracked.value.and_then(|value| u32::try_from(value).ok()).ok_or("Root cycle route: task cell has no word value")?;
                    require(tracked.size == 4, "Root cycle route: non-word task cell store")?;
                    if cell == task_cell_physical(CURRENT_TASK) { plateau.task_node = value; }
                    else { plateau.context_depth = value; }
                }
                continue;
            }
            if source != Some("cpu-read") { continue; }
            let row = Read::deserialize(row).map_err(|error| format!("Root cycle bank read: {error}"))?;
            if row.instructions < from || row.instructions >= end || row.core != 0
                || plateau.task_node != ROOT_TASK_NODE || plateau.context_depth != 0 { continue; }
            let address = if BANK_DOMAINS.iter().any(|&(low, high)| (low..high).contains(&row.address)) { row.address } else { row.physical };
            let value = row.value.ok_or("Root cycle route: mapped bank read has no value")?;
            require(row.size <= 8, "Root cycle route: bank read exceeds recorded value")?;
            plateau.read(address, &value.to_le_bytes()[..row.size]);
        }
        plateau.cursor = rows.len();
        Ok(())
    }

    pub(super) fn skip_reads(&mut self, rows: usize) { self.witness.plateau.cursor = rows; }
    pub(super) fn restart_watch(&mut self) { self.skip_reads(0); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(window: u8) -> Result<CycleRoute, String> {
        CycleRoute::parse(format!(r#"{{"schema":2,"wake_callback":"0x1000","start_delivery":5,"hold_cycles":1,"window_cycles":{window},"timeout_ticks":100,
            "images":[{{"sha256":"s","enable":"0x00f37e90","pass":"0x016bfe54"}}]}}"#).as_bytes(),
            &Binding { path: Default::default(), sha256: "s".into() })
    }

    fn at(instructions: u64) -> Origin { Origin { board_tick: instructions, instructions } }

    fn request(queue: u8, operation: u16, payload: Vec<u8>) -> Event { Event::PeerRequest { queue, operation, payload } }

    #[test]
    fn the_declared_delivery_starts_regardless_of_bank_and_state() {
        for (bank, state) in [(Address(0x1000), (2, 0)), (Address(0x2000), (1, 3))] {
            let mut route = route(12).unwrap();
            route.enable(at(1)).unwrap();
            for (i, pass) in ENABLE_PASSES.into_iter().enumerate() {
                let tick = 10 + i as u64 * 10;
                assert_eq!(route.delivery(AcquisitionPost(tick), at(tick + 1), Some(bank), || Ok(state.0), || Ok(i as u8)), Ok(Edge::Continue));
                route.interface(at(tick + 2), &request(45, 0x3d02, vec![0, 0, 0, 0, pass]), || Ok(pass)).unwrap();
                if i == 2 { route.interface(at(tick + 3), &request(45, 0x3d01, vec![]), || unreachable!()).unwrap(); }
                if i == 3 { route.interface(at(tick + 3), &request(3, 0x13be, vec![]), || unreachable!()).unwrap(); }
            }
            assert!(route.require_started().is_err());
            route.anchor();
            assert_eq!(route.delivery(AcquisitionPost(49), at(50), Some(bank), || Ok(state.0), || Ok(state.1)), Ok(Edge::Start));
            assert_eq!(route.witness.start.unwrap().at, at(50));
            assert_eq!(route.delivery(AcquisitionPost(49), at(51), None, || unreachable!(), || unreachable!()), Ok(Edge::Continue));
            assert_eq!(route.delivery(AcquisitionPost(51), at(52), Some(bank), || Ok(state.0), || Ok(state.1)), Ok(Edge::Continue));
            let [first, second] = route.witness.active_cycles.as_slice() else { panic!("two distinct messages must open exactly two cycles") };
            assert_eq!((first.delivery, second.delivery), (5, 6));
            let [duplicate] = route.witness.deduplicated_probes.as_slice() else { panic!("one probe must be deduplicated") };
            assert!(duplicate.post == AcquisitionPost(49));
            assert_eq!((duplicate.original, duplicate.reentry), (at(50), at(51)));
            for tick in 53..63 {
                assert_eq!(route.delivery(AcquisitionPost(tick - 1), at(tick), Some(bank), || Ok(state.0), || Ok(state.1)), Ok(Edge::Continue));
            }
            assert_eq!(route.delivery(AcquisitionPost(62), at(63), None, || unreachable!(), || Ok(state.1)), Ok(Edge::End));
            assert_eq!(route.witness.end, Some(at(63)));
        }
    }

    #[test]
    fn a_changing_mapped_read_refuses_the_plateau() {
        let mut plateau = Plateau::default();
        plateau.read(0x016f_673c, &[77, 1, 132, 3]);
        plateau.read(0x016f_673c, &[77, 1, 132, 3]);
        assert!(plateau.check().is_ok());
        plateau.read(0x016f_673c, &[77, 1, 133, 3]);
        assert!(plateau.check().unwrap_err().contains("0x016f673e"));
    }

    #[test]
    fn a_window_shorter_than_the_joint_period_is_refused() {
        assert!(route(11).is_err());
        assert!(route(12).is_ok());
    }
}
