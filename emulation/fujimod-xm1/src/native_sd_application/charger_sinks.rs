use crate::machine::Machine;
use crate::trace::Hit;
use fujimod_emulator::board::bus::{Transaction, TransactionBatch};
use serde::{Deserialize, Serialize};
use std::io::BufRead;

const GPIO: u64 = 0xfff8_91c0;
const PULSE: u64 = 0xfffa_9000;
const CH3: u64 = PULSE + 0x400;
const PIN: u32 = 1 << 4;
const MUX: u32 = 3 << 8;
const SLOT: u32 = 1 << 3;
const STOCK_PWM: [u32; 5] = [0x8800, 0, 0x960, 0x95f, 0x690];
pub(super) const RANGES: [(u64, u64); 2] = [(GPIO, GPIO + 0x40), (PULSE, PULSE + 0xd00)];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct Masked { value: u32, known: u32 }

impl Masked {
    fn put(&mut self, word: u32) {
        let mask = word >> 16;
        self.value = (self.value & !mask) | (word & mask);
        self.known |= mask;
    }
    fn selected(self, bits: u32) -> Option<u32> { (self.known & bits == bits).then_some(self.value & bits) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Pad { Unknown, Disabled, Active, Deasserted, Peripheral }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Snapshot {
    pin: [Masked; 4],
    done_high: bool,
    timer: [u32; 5],
    enable: u16,
    route: u32,
    clock: u32,
    due: Option<u64>,
    interval: u64,
}

#[derive(Deserialize)]
struct GpioState { registers: [[u32; 8]; 18], outputs: [u16; 18], known: [u16; 18], configuration_known: [[u16; 4]; 18] }
#[derive(Deserialize)]
struct PulseState { channels: [Channel; 12], enabled: u16, route: u32, clock_route: u32 }
#[derive(Deserialize)]
struct Channel { words: [u32; 5], due: Option<u64>, interval: u64 }

impl Snapshot {
    pub(super) fn capture(machine: &Machine) -> Result<Self, String> {
        let board = &machine.session.board;
        let gpio: GpioState = serde_json::from_value(board.device_save(machine.session.node(&machine.document.gpio.0)?)?)
            .map_err(|error| format!("charger GPIO node: {error}"))?;
        let pulse: PulseState = serde_json::from_value(board.device_save(machine.session.node("pulse")?)?)
            .map_err(|error| format!("charger pulse node: {error}"))?;
        let pin = std::array::from_fn(|index| {
            let register = if index == 0 { u32::from(gpio.outputs[7]) } else { gpio.registers[7][index] };
            let known = if index == 0 { gpio.known[7] } else { gpio.configuration_known[7][index - 1] };
            let bits = if index == 3 { MUX } else { PIN };
            Masked { value: register & bits, known: u32::from(known) & bits }
        });
        let channel = &pulse.channels[3];
        Ok(Self { pin, done_high: gpio.registers[7][5] & 4 != 0, timer: channel.words,
            enable: pulse.enabled, route: pulse.route, clock: pulse.clock_route, due: channel.due, interval: channel.interval })
    }

    pub(super) fn done_high(&self) -> bool { self.done_high }

    fn pad(&self) -> Pad {
        match (self.pin[0].selected(PIN), self.pin[1].selected(PIN), self.pin[2].selected(PIN), self.pin[3].selected(MUX)) {
            (_, Some(0), _, _) | (_, _, Some(0), _) => Pad::Disabled,
            (_, Some(PIN), Some(PIN), Some(mux)) if mux != 0 => Pad::Peripheral,
            (Some(PIN), Some(PIN), Some(PIN), Some(0)) => Pad::Active,
            (Some(0), Some(PIN), Some(PIN), Some(0)) => Pad::Deasserted,
            _ => Pad::Unknown,
        }
    }

    fn masked_pin_write(&mut self, index: usize, value: u32) {
        let bits = if index == 3 { MUX } else { PIN };
        self.pin[index].put(value & ((bits << 16) | bits));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum PhaseName { Rom, PreAttach, Application }

pub(super) struct Phase<'a> { pub(super) name: PhaseName, pub(super) batch: &'a TransactionBatch, pub(super) finish: &'a Snapshot }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Finding { MissingPhase, OmittedTransactions, RejectedOrMalformed, OutputCommand, ActiveOrReconfiguredPad, TimerCommand, StateWithoutTransaction, ResetTimerArmed, PrefixNotEstablished, MissingPoll, WrongPollPolarity, WrongPollPath }

#[derive(Serialize)]
pub(super) struct Report {
    reset_pad: Pad,
    first_deasserted_tick: Option<u64>,
    stock_init_mask: u8,
    slot_3_commands: u64,
    slot_3_program_mask: u8,
    stock_pwm_enables: Vec<(usize, u64)>,
    active_latch_commands: u64,
    active_pad_observed: bool,
    completion_stop_commands: u64,
    shared_clock_changes: u64,
    done_low_polls: u64,
    never_done_high_polls: u64,
    findings: Vec<(PhaseName, Finding)>,
    poll_paths: usize,
}

impl Report {
    pub(super) fn passes(&self) -> bool { self.findings.is_empty() }
    pub(super) fn positive(&self, node: &Snapshot) -> bool {
        self.reset_pad == Pad::Unknown && node.pad() == Pad::Active && self.active_pad_observed
            && self.active_latch_commands != 0 && !self.stock_pwm_enables.is_empty()
            && node.timer == STOCK_PWM && u32::from(node.enable) & SLOT != 0
            && self.completion_stop_commands == 0 && self.poll_paths != 0
            && self.findings.iter().all(|&(phase, why)| phase == PhaseName::PreAttach
                && matches!(why, Finding::OutputCommand | Finding::ActiveOrReconfiguredPad | Finding::TimerCommand))
    }

    pub(super) fn pwm_enables(&self) -> &[(usize, u64)] { &self.stock_pwm_enables }
    fn flag(&mut self, phase: PhaseName, reason: Finding) {
        if !self.findings.contains(&(phase, reason)) { self.findings.push((phase, reason)); }
    }

    pub(super) fn bind_poll(&mut self, phases: &[Phase<'_>], hits: &[Hit], expected_high: bool, required: Option<usize>) {
        let reads = phases.iter().flat_map(|phase| &phase.batch.transactions).filter_map(|row| {
            (row.accepted && row.address == GPIO + 0x14 && row.operation == "read" && row.pc & !0x4000_0000 == 0x6b5ec4)
                .then_some(PollRead { core:row.cpu, tick:row.tick, high:row.value & 4 != 0 })
        });
        let paths = hits.iter().filter_map(|hit| {
            let pc = u32::from_str_radix(hit.address.strip_prefix("0x")?,16).ok()? & !0x4000_0000;
            matches!(pc, 0x6b5edc | 0x6b5ef0).then(|| PollPath {
                core:hit.core, tick:hit.tick, never_done:pc==0x6b5ef0,
                descriptor:hit.registers.get("r0").and_then(|value| u32::from_str_radix(value.strip_prefix("0x")?,16).ok()),
            })
        });
        let (count, issue) = poll_evidence(reads, paths, expected_high, required);
        self.poll_paths=count;
        if let Some(issue)=issue { self.flag(PhaseName::Application,issue); }
    }
}

struct PollRead { core: usize, tick: u64, high: bool }
struct PollPath { core: usize, tick: u64, never_done: bool, descriptor: Option<u32> }

fn poll_evidence(reads: impl Iterator<Item=PollRead>, paths: impl Iterator<Item=PollPath>, expected_high: bool, required: Option<usize>)
    -> (usize, Option<Finding>)
{
    let mut by_core = [Vec::new(),Vec::new()];
    for read in reads {
        if read.high != expected_high { return (0,Some(Finding::WrongPollPolarity)); }
        let Some(core) = by_core.get_mut(read.core) else { return (0,Some(Finding::WrongPollPath)); };
        core.push(read);
    }
    let mut indexes = [0,0];
    for path in paths {
        if path.core>=2 { return (indexes.iter().sum(),Some(Finding::WrongPollPath)); }
        let index=&mut indexes[path.core];
        let Some(read)=by_core[path.core].get(*index) else { return (indexes.iter().sum(),Some(Finding::WrongPollPath)); };
        if path.never_done!=read.high || path.descriptor!=Some(0x7cbc28) || path.tick<read.tick
            || by_core[path.core].get(*index + 1).is_some_and(|next| path.tick >= next.tick) {
            return (indexes.iter().sum(),Some(Finding::WrongPollPath));
        }
        *index+=1;
    }
    let total=indexes.iter().sum();
    if required.is_some_and(|min| total<min || indexes.iter().zip(by_core).any(|(&paths,reads)| paths!=reads.len())) {
        (total,Some(Finding::MissingPoll))
    } else { (total,None) }
}

fn sink_overlap(row: &Transaction) -> bool {
    RANGES.iter().any(|&(begin, end)| row.address < end && begin < row.address.saturating_add(u64::from(row.size)))
}

fn observe(state: &mut Snapshot, phase: PhaseName, row: &Transaction, report: &mut Report) {
    if !sink_overlap(row) { return; }
    if !row.accepted || row.size != 4 || row.address & 3 != 0 || row.value > u64::from(u32::MAX) {
        report.flag(phase, Finding::RejectedOrMalformed);
        return;
    }
    let value = row.value as u32;
    if row.operation == "read" {
        if row.address == GPIO + 0x14 && matches!(row.pc & !0x4000_0000, 0x6b5eb4 | 0x6b5ec4) {
            if value & 4 == 0 { report.done_low_polls += 1; } else { report.never_done_high_polls += 1; }
            if (value & 4 != 0) != state.done_high { report.flag(phase, Finding::StateWithoutTransaction); }
        }
        return;
    }
    if row.operation != "write" { report.flag(phase, Finding::RejectedOrMalformed); return; }
    match row.address {
        address if (GPIO..GPIO + 16).contains(&address) => {
            let index = ((address - GPIO) / 4) as usize;
            let site = row.pc & !0x4000_0000;
            let stock = [(3, 0x2650, 0xffff_0000), (2, 0x2660, 0xffff_003f),
                (0, 0x2668, 0xffff_0000), (1, 0x2670, 0xffff_003b)];
            if row.cpu == 0 && let Some(order) = stock.iter().position(|&entry| entry == (index, site, value)) {
                if report.stock_init_mask == (1 << order) - 1 { report.stock_init_mask |= 1 << order; }
            }
            if index == 0 && value & (PIN << 16 | PIN) == (PIN << 16 | PIN) {
                report.active_latch_commands += 1;
                report.flag(phase, Finding::OutputCommand);
            }
            if index == 0 && site == 0x6b4fc0 && value & (PIN << 16 | PIN) == PIN << 16 {
                report.completion_stop_commands += 1;
            }
            state.masked_pin_write(index, value);
            match state.pad() {
                Pad::Active => {
                    report.active_pad_observed = true;
                    report.flag(phase, Finding::ActiveOrReconfiguredPad);
                }
                Pad::Peripheral => report.flag(phase, Finding::ActiveOrReconfiguredPad),
                Pad::Unknown | Pad::Disabled if report.first_deasserted_tick.is_some() => report.flag(phase, Finding::ActiveOrReconfiguredPad),
                Pad::Deasserted => { report.first_deasserted_tick.get_or_insert(row.tick); }
                _ => {}
            }
        }
        address if address == GPIO + 0x14 => {
            if state.done_high != (value & 4 != 0) { report.flag(phase, Finding::StateWithoutTransaction); }
            state.done_high = value & 4 != 0;
        }
        address if (CH3..CH3 + 20).contains(&address) => {
            report.slot_3_commands += 1;
            report.flag(phase, Finding::TimerCommand);
            let word = ((address - CH3) / 4) as usize;
            if word == 0 { report.slot_3_program_mask = 0; }
            report.slot_3_program_mask |= 1 << word;
            state.timer[word] = value;
        }
        PULSE => {
            let mask = value >> 16;
            let levels = value & 0xffff;
            if levels & SLOT != 0 {
                report.slot_3_commands += 1;
                report.flag(phase, Finding::TimerCommand);
            }
            if mask & !0xfff != 0 || levels & !mask != 0 {
                report.flag(phase, Finding::RejectedOrMalformed);
            } else {
                state.enable = ((u32::from(state.enable) & !mask) | levels) as u16;
                if levels & SLOT != 0 && report.slot_3_program_mask == 31 && state.timer == STOCK_PWM
                    && row.pc & !0x4000_0000 == 0x6513ec {
                    report.stock_pwm_enables.push((row.cpu,row.tick));
                }
            }
        }
        address if address == PULSE + 0x10 => {
            if (state.route | value) & 0xf000 != 0 { report.flag(phase, Finding::TimerCommand); }
            state.route = value;
        }
        address if address == PULSE + 0x14 => {
            report.shared_clock_changes += u64::from(state.clock != value);
            if u32::from(state.enable) & SLOT != 0 && state.clock != value { report.flag(phase, Finding::TimerCommand); }
            state.clock = value;
        }
        _ => {}
    }
}

pub(super) fn adjudicate_phases(phases: &[Phase<'_>], reset: &Snapshot) -> Report {
    let mut report = Report { reset_pad: reset.pad(), first_deasserted_tick: None, stock_init_mask: 0,
        slot_3_commands: 0, slot_3_program_mask: 0, stock_pwm_enables: Vec::new(), active_latch_commands: 0,
        active_pad_observed: false, completion_stop_commands: 0, shared_clock_changes: 0,
        done_low_polls: 0, never_done_high_polls: 0, findings: Vec::new(), poll_paths: 0 };
    let mut state = *reset;
    if u32::from(reset.enable) & SLOT != 0 || reset.due.is_some() || reset.interval != 0 || reset.timer != [0; 5] || reset.route & 0xf000 != 0 {
        report.flag(PhaseName::Rom, Finding::ResetTimerArmed);
    }
    if matches!(report.reset_pad, Pad::Active | Pad::Peripheral) { report.flag(PhaseName::Rom, Finding::ActiveOrReconfiguredPad); }
    for (index, phase) in phases.iter().enumerate() {
        if [PhaseName::Rom, PhaseName::PreAttach, PhaseName::Application].get(index) != Some(&phase.name) {
            report.flag(phase.name, Finding::MissingPhase);
        }
        if phase.batch.omitted != 0 { report.flag(phase.name, Finding::OmittedTransactions); }
        for row in &phase.batch.transactions { observe(&mut state, phase.name, row, &mut report); }
        if state != *phase.finish { report.flag(phase.name, Finding::StateWithoutTransaction); }
    }
    if report.stock_init_mask != 15 || report.first_deasserted_tick.is_none() {
        report.flag(PhaseName::PreAttach, Finding::PrefixNotEstablished);
    }
    report
}

#[derive(Deserialize)]
struct ArchivedAttempt { address: String, value: String, pc: String, size: u8, sequence: u64 }

#[derive(Serialize)]
pub struct ArchiveProjection { pub pin_on: u64, pub slot_3_program: u64, pub slot_3_enable: u64, pub exact_tick_or_acceptance: bool }

pub(super) fn archived_attempts(input: impl BufRead) -> Result<ArchiveProjection, String> {
    let mut out = ArchiveProjection { pin_on: 0, slot_3_program: 0, slot_3_enable: 0, exact_tick_or_acceptance: false };
    let mut last = None;
    let word = |hex: &str| u64::from_str_radix(hex.trim_start_matches("0x"), 16).map_err(|error| error.to_string());
    for line in input.lines() {
        let row: ArchivedAttempt = serde_json::from_str(&line.map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
        if last.is_some_and(|previous| row.sequence <= previous) { return Err("CPU-store archive is not in strict sequence order".into()); }
        last = Some(row.sequence);
        if row.size != 4 { continue; }
        match (word(&row.address)?, word(&row.value)?, word(&row.pc)?) {
            (GPIO, 0x100010, 0x6b5c94) => out.pin_on += 1,
            (CH3, 0x8800, 0x65122c) => out.slot_3_program += 1,
            (PULSE, 0x80008, 0x6513ec) => out.slot_3_enable += 1,
            _ => {}
        }
    }
    if out.pin_on == 0 || out.slot_3_program == 0 || out.slot_3_enable == 0 {
        return Err("archive does not distinguish the charger pin and pulse effects".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset() -> Snapshot {
        Snapshot { pin: [Masked {value:0,known:0}; 4], done_high: false, timer:[0;5], enable:0, route:0, clock:0, due:None, interval:0 }
    }

    fn row(pc: u64, address: u64, value: u64) -> Transaction {
        Transaction { cpu:0, pc, address, size:4, operation:"write".into(), value, accepted:true, tick:1 }
    }

    fn prefix() -> TransactionBatch {
        TransactionBatch { omitted:0, transactions:vec![row(0x2650, GPIO + 12, 0xffff0000), row(0x2660, GPIO + 8, 0xffff003f),
            row(0x2668, GPIO, 0xffff0000), row(0x2670, GPIO + 4, 0xffff003b)] }
    }

    fn configured() -> Snapshot {
        Snapshot { pin: [Masked {value:0,known:PIN}, Masked {value:PIN,known:PIN}, Masked {value:PIN,known:PIN},
            Masked {value:0,known:MUX}], ..reset() }
    }

    fn result(batch: &TransactionBatch, sample: &Snapshot) -> Report {
        let rom = TransactionBatch { omitted:0, transactions:vec![] };
        adjudicate_phases(&[Phase {name:PhaseName::Rom,batch:&rom,finish:&reset()},
            Phase {name:PhaseName::PreAttach,batch,finish:sample}], &reset())
    }

    #[test]
    fn reset_is_unknown_but_ordered_stock_configuration_establishes_no_new_drive() {
        let report = result(&prefix(), &configured());
        assert!(report.passes());
        assert_eq!(report.reset_pad, Pad::Unknown);
        let mut batch = prefix();
        batch.transactions.swap(0, 3);
        assert!(result(&batch, &configured()).findings.contains(&(PhaseName::PreAttach, Finding::PrefixNotEstablished)));
    }

    #[test]
    fn pin_or_slot_effect_without_entry_and_rejected_overlap_are_separate_failures() {
        for (effect, expected) in [(row(0x1000, GPIO, 0x100010), Finding::OutputCommand),
            (row(0x1000, CH3, 0x8800), Finding::TimerCommand),
            (row(0x1000, PULSE, 0x80008), Finding::TimerCommand),
            (Transaction { accepted:false, ..row(0x1000, CH3 - 2, 1) }, Finding::RejectedOrMalformed)] {
            let mut batch = prefix();
            batch.transactions.push(effect);
            assert!(result(&batch, &configured()).findings.contains(&(PhaseName::PreAttach, expected)));
        }
    }

    #[test]
    fn empty_replay_cannot_explain_an_internally_changed_node_or_dropped_effect() {
        let mut batch = prefix();
        batch.omitted = 1;
        let unknown_change = Snapshot { timer:[0x8800,0,0x960,0x95f,0x690], ..configured() };
        let report = result(&batch, &unknown_change);
        assert!(report.findings.contains(&(PhaseName::PreAttach, Finding::StateWithoutTransaction)));
        assert!(report.findings.contains(&(PhaseName::PreAttach, Finding::OmittedTransactions)));
    }

    #[test]
    fn poll_requires_the_designated_read_and_corresponding_taken_path() {
        let read=|high| PollRead { core:0,tick:7,high };
        let path=|never_done| PollPath {core:0,tick:8,never_done,descriptor:Some(0x7cbc28)};
        assert_eq!(poll_evidence([read(false)].into_iter(),[path(false)].into_iter(),false,Some(1)),(1,None));
        assert_eq!(poll_evidence([read(true)].into_iter(),[path(true)].into_iter(),true,Some(1)),(1,None));
        assert_eq!(poll_evidence([read(true)].into_iter(),[path(true)].into_iter(),true,Some(2)).1,Some(Finding::MissingPoll));
        assert_eq!(poll_evidence(std::iter::empty(),std::iter::empty(),false,Some(1)).1,Some(Finding::MissingPoll));
        assert_eq!(poll_evidence([read(false)].into_iter(),std::iter::empty(),false,Some(1)).1,Some(Finding::MissingPoll));
        assert_eq!(poll_evidence([read(true)].into_iter(),[path(true)].into_iter(),false,Some(1)).1,Some(Finding::WrongPollPolarity));
        assert_eq!(poll_evidence([read(false)].into_iter(),[path(true)].into_iter(),false,Some(1)).1,Some(Finding::WrongPollPath));
        assert_eq!(poll_evidence([read(false)].into_iter(),[path(false)].into_iter(),true,Some(1)).1,Some(Finding::WrongPollPolarity));
        assert_eq!(poll_evidence([read(true),PollRead {tick:8,..read(true)}].into_iter(),[path(true)].into_iter(),true,Some(1)).1,Some(Finding::WrongPollPath));
    }

    #[test]
    fn unmasked_slot_enable_cannot_disappear_into_a_later_clear() {
        let mut batch=prefix();
        batch.transactions.extend([row(0x1000,PULSE,8), row(0x1004,PULSE,0x80000)]);
        let outcome=result(&batch,&configured());
        assert!(outcome.findings.contains(&(PhaseName::PreAttach,Finding::TimerCommand)));
        assert!(outcome.findings.contains(&(PhaseName::PreAttach,Finding::RejectedOrMalformed)));
    }

    #[test]
    fn positive_requires_both_independent_accepted_and_sustained_sinks() {
        let mut batch = prefix();
        let mut asserted = configured();
        batch.transactions.push(row(0x6b5c94, GPIO, 0x100010));
        asserted.pin[0].value = PIN;
        let mut pin_only = result(&batch, &asserted);
        pin_only.poll_paths = 1;
        assert!(!pin_only.positive(&asserted));

        let mut pwm = prefix();
        for (index, word) in STOCK_PWM.into_iter().enumerate() {
            pwm.transactions.push(row(0x65122c, CH3 + 4 * index as u64, u64::from(word)));
        }
        pwm.transactions.push(row(0x6513ec, PULSE, 0x80008));
        let programmed = Snapshot { timer:STOCK_PWM,enable:SLOT as u16,..configured() };
        let mut timer_only = result(&pwm, &programmed);
        timer_only.poll_paths = 1;
        assert!(!timer_only.positive(&programmed));

        pwm.transactions.push(row(0x6b5c94, GPIO, 0x100010));
        let both = Snapshot { pin:asserted.pin,..programmed };
        let mut report = result(&pwm, &both);
        assert!(!report.positive(&both));
        report.poll_paths = 1;
        assert!(report.positive(&both));
        assert!(!report.passes());
    }
}
