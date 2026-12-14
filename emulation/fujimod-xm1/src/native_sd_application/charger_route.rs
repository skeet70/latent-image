use super::charger_sinks::{self as sinks, Phase, PhaseName, Snapshot};
use crate::machine::Machine;
use crate::trace::Hit;
use fujimod_emulator::board::bus::{Transaction, TransactionBatch};
use serde::Serialize;
use serde_json::{Value, json};

const LENS_SPI: (u64, u64) = (0xfff8_4080, 0xfff8_40a0);
const FIFO_BASE: u64 = 0xfff8_400c;
const FIFO_WRITER: u64 = 0x64c5e4;

pub(super) fn retained_bus_ranges() -> impl Iterator<Item = (u64, u64)> {
    std::iter::once(LENS_SPI).chain((0..8).map(|channel| {
        let address = FIFO_BASE + 0x40 * channel;
        (address, address + 4)
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct Stamp {
    tick: u64,
    retired: [u64; 2],
}

impl Stamp {
    fn sample(machine: &Machine) -> Result<Self, String> {
        let retired = machine.session.board.instruction_counts().try_into()
            .map_err(|_| "charger watch requires both X-M1 cores")?;
        Ok(Self { tick: machine.session.board.now(), retired })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge { Reset, Vector, Detached }

struct ClosedPhase {
    name: PhaseName,
    start: Stamp,
    end: Stamp,
    batch: TransactionBatch,
    finish: Snapshot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Profile { OriginalDoneLow, GuardedNeverDone, UnguardedNeverDone }

pub(super) struct Assessment {
    pub(super) evidence: Value,
    pub(super) safe: bool,
    pub(super) positive: bool,
    pub(super) pwm_enables: Vec<(usize,u64)>,
}

pub(crate) struct Capture {
    profile: Profile,
    reset: Snapshot,
    reset_medium: (Value, Value),
    phase: Edge,
    next: Stamp,
    open: bool,
    closed: Vec<ClosedPhase>,
}

impl Capture {
    pub(super) fn new(machine: &Machine, profile: Profile) -> Result<Self, String> {
        let next = Stamp::sample(machine)?;
        if next.tick != 0 || next.retired != [0, 0] {
            return Err("charger watch requires the unexecuted reset state".into());
        }
        let reset = Snapshot::capture(machine)?;
        if reset.done_high() != (profile != Profile::OriginalDoneLow) {
            return Err("initial modeled charger input does not match the pinned profile".into());
        }
        Ok(Self { profile, reset, reset_medium: super::media_state(machine)?,
            phase: Edge::Reset, next, open: false, closed: Vec::with_capacity(3) })
    }

    pub(crate) fn begin_rom(&mut self, machine: &Machine, mut ranges: Vec<(u64, u64)>) -> Result<(), String> {
        ranges.push((super::NAND_COMMAND, super::NAND_COMMAND + 4));
        ranges.push(LENS_SPI);
        self.begin(machine, Edge::Reset, ranges, 400_000)
    }

    pub(super) fn begin_pre_attach(&mut self, machine: &Machine, ranges: Vec<(u64, u64)>) -> Result<(), String> {
        self.begin(machine, Edge::Vector, ranges, 100_000)
    }

    pub(super) fn begin_application(&mut self, machine: &Machine, ranges: Vec<(u64, u64)>) -> Result<(), String> {
        self.begin(machine, Edge::Detached, ranges, 100_000)
    }

    fn begin(&mut self, machine: &Machine, phase: Edge, mut ranges: Vec<(u64, u64)>, limit: usize) -> Result<(), String> {
        if self.open || self.phase != phase {
            return Err("charger watch did not transfer its unique phase owner".into());
        }
        require_same_pause(self.next, Stamp::sample(machine)?)?;
        ranges.extend(sinks::RANGES);
        machine.session.board.transaction_watch_begin(ranges, limit)?;
        self.open = true;
        Ok(())
    }

    pub(crate) fn end_rom(&mut self, machine: &Machine) -> Result<TransactionBatch, String> {
        let batch = self.end(machine, Edge::Reset, PhaseName::Rom)?;
        self.phase = Edge::Vector;
        if batch.transactions.iter().any(super::nand_mutating) || super::media_state(machine)? != self.reset_medium {
            return Err("charger observation detected a reset-to-vector medium effect".into());
        }
        if batch.transactions.iter().any(lens_write) {
            return Err("charger observation detected lens SPI before vector".into());
        }
        Ok(batch)
    }

    pub(super) fn end_pre_attach(&mut self, machine: &Machine) -> Result<TransactionBatch, String> {
        let batch = self.end(machine, Edge::Vector, PhaseName::PreAttach)?;
        self.phase = Edge::Detached;
        Ok(batch)
    }

    pub(super) fn end_application(&mut self, machine: &Machine) -> Result<TransactionBatch, String> {
        let name = match self.phase {
            Edge::Vector => PhaseName::PreAttach,
            Edge::Detached => PhaseName::Application,
            Edge::Reset => return Err("charger observation never reached the vector".into()),
        };
        self.end(machine, self.phase, name)
    }

    fn end(&mut self, machine: &Machine, phase: Edge, name: PhaseName) -> Result<TransactionBatch, String> {
        if !self.open || self.phase != phase { return Err("charger phase is not open".into()); }
        let batch = machine.session.board.transaction_watch_end()?;
        self.open = false;
        let end = Stamp::sample(machine)?;
        let start = self.next;
        if end.tick < start.tick || end.retired.iter().zip(start.retired).any(|(end, start)| *end < start)
            || batch.transactions.iter().any(|row| !(start.tick..=end.tick).contains(&row.tick)) {
            return Err("charger transactions are outside the owned phase".into());
        }
        let finish = Snapshot::capture(machine)?;
        require_same_pause(end, Stamp::sample(machine)?)?;
        self.closed.push(ClosedPhase { name, start, end, batch: TransactionBatch {
            omitted: batch.omitted,
            transactions: batch.transactions.iter().filter(|row| watches(row)).cloned().collect(),
        }, finish });
        self.next = end;
        Ok(batch)
    }

    pub(super) fn assess(&self, finish: bool, hits: &[Hit]) -> Assessment {
        let phases: Vec<_> = self.closed.iter().map(|phase| Phase {
            name: phase.name, batch: &phase.batch, finish: &phase.finish,
        }).collect();
        let mut report = sinks::adjudicate_phases(&phases, &self.reset);
        let required = match (self.profile, finish) {
            (Profile::OriginalDoneLow, false) => None,
            (Profile::GuardedNeverDone, true) => Some(2),
            _ => Some(1),
        };
        report.bind_poll(&phases, hits, self.profile != Profile::OriginalDoneLow, required);
        let complete = !self.open && phases.len() == if finish { 3 } else { 2 };
        let safe = complete && self.profile != Profile::UnguardedNeverDone && report.passes();
        let positive = complete && self.profile == Profile::UnguardedNeverDone && phases.last().is_some_and(|phase| report.positive(phase.finish));
        let evidence = json!({"profile":self.profile, "reset":self.reset, "sink":report, "phases":self.closed.iter().map(|phase| json!({
            "phase":phase.name, "start":phase.start, "end":phase.end, "accepted_and_rejected":phase.batch,
            "node":phase.finish,
        })).collect::<Vec<_>>(), "admitted":safe, "positive_sink_veto":positive, "physical_electrical_state":"not-established"});
        Assessment { evidence, safe, positive, pwm_enables: report.pwm_enables().to_vec() }
    }
}

fn require_same_pause(end: Stamp, start: Stamp) -> Result<(), String> {
    if end == start { Ok(()) } else { Err("charger bus watch handoff left an unobserved interval".into()) }
}

fn watches(row: &Transaction) -> bool {
    sinks::RANGES.iter().any(|&(begin, end)| row.address < end && begin < row.address.saturating_add(u64::from(row.size)))
}

fn overlap(row: &Transaction, (begin, end): (u64, u64)) -> bool {
    row.address < end && begin < row.address.saturating_add(u64::from(row.size))
}

fn lens_write(row: &Transaction) -> bool { row.operation == "write" && overlap(row, LENS_SPI) }

fn reg(hit: &Hit, name: &str) -> Option<u64> {
    u64::from_str_radix(hit.registers.get(name)?.strip_prefix("0x")?, 16).ok()
}

pub(super) fn retained_bus(rows: &[Transaction], hits: &[Hit]) -> Result<usize, &'static str> {
    if rows.iter().any(lens_write)
        || hits.iter().any(|hit| matches!(hit.site.as_str(), "lens-detect-set" | "lens-link-open" | "lens-transfer-issue")) {
        return Err("lens activity on the lensless startup route");
    }
    let mut writes = rows.iter().filter(|row| row.operation == "write" && row.pc & !0x4000_0000 == FIFO_WRITER);
    let mut prior = [None, None];
    let mut count = 0;
    for hit in hits.iter().filter(|hit| matches!(hit.site.as_str(), "fifo-existing-word" | "fifo-request-word")) {
        let previous = prior.get_mut(hit.core).ok_or("FIFO trace has an extra core")?;
        if hit.site == "fifo-existing-word" {
            if previous.replace(hit).is_some() { return Err("FIFO trace omitted a paired store"); }
            continue;
        }
        let from: &Hit = previous.take().ok_or("FIFO store lacks its previous register read")?;
        let store = writes.next().ok_or("FIFO trace lacks its bus transaction")?;
        let address = reg(hit, "r2").ok_or("FIFO trace lacks the requested address")?;
        let value = reg(hit, "r3").ok_or("FIFO trace lacks the requested word")?;
        let local = hit.stack_memory.first().and_then(|sample| sample.register_word(11, -16)).map(u64::from);
        if from.sp != hit.sp || from.lr != hit.lr || !reg(from, "r3").is_some_and(|old| old < 65536)
            || reg(hit, "r1") != Some(value) || local != Some(value) || value >= 65536
            || !store.accepted || store.size != 4 || store.cpu != hit.core || store.address != address || store.value != value {
            return Err("FIFO stack, register and bus evidence disagree");
        }
        count += 1;
    }
    if count == 0 || prior.iter().any(Option::is_some) || writes.next().is_some() {
        return Err("FIFO trace and bus transaction coverage are incomplete");
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_cores_and_device_time_must_stay_paused_across_handoff() {
        let before = Stamp { retired: [12, 1], tick: 6 };
        assert!(require_same_pause(before, before).is_ok());
        assert!(require_same_pause(before, Stamp { retired: [12, 2], ..before }).is_err());
        assert!(require_same_pause(before, Stamp { tick: 7, ..before }).is_err());
    }

    #[test]
    fn overlapping_register_access_enters_the_ledger() {
        let address = sinks::RANGES[0].0 - 2;
        let row = Transaction { address, size: 4, accepted: false, operation: "write".into(),
            cpu: 0, pc: 0, value: 0, tick: 0 };
        assert!(watches(&row));
        assert!(!watches(&Transaction { size: 2, ..row }));
    }
}
