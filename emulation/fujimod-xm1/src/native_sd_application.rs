use crate::attach_boot::Attachment;
use crate::bridge::{Inputs, menu_value, read, sha256, write};
use crate::ff80::Ff80;
use crate::machine::{Machine, RunOutcome, TICKS_PER_MS};
use crate::reset_observation::Spec;
use crate::sd_host::{SdHost, SectorAddress, SectorCount};
use crate::sd_ram_image::{NAND_COMMAND, NandCommand};
use crate::sd_rom_observe::ModeOneVector;
use fujimod_emulator::board::bus::{Transaction, TransactionBatch};
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, num::NonZeroUsize, path::Path};

const DETACHED_TICKS: u64 = 2_600 * TICKS_PER_MS;
const C1_DETACHED_TICKS: u64 = DETACHED_TICKS - 2_499;
const XMTR_ADDRESS: u64 = 0x00be_a960;
const XMTR: u64 = 0x5254_4d58;
const GREEN_PORT: (u64, u64) = (0xfff8_93c0, 0xfff8_9400);
const GUARD_SHA256: &str = "508e0dbd1ca742e89ad282978486d56d4c0b92cbfdd142b5c311cd326d749b35";
const C1_RUN_SHA256: &str = "08ca51489a7e634baca898f66f3ff8762e3c67ce8b2ba74b0d3756741924e7d7";
const C1_NAND_SHA256: &str = "8f41be151e631f9ea93f0a408b4eca6ba1f5285873dbe175d48b30eed473929e";
const C1_SITES: [(u32, &str); 7] = [
    (0x2668, "first-port-output"), (0xbb6d48, "ready-cold"), (0xbb6e58, "xmtr-publication-store"),
    (0xac1848, "task43-entry"), (0xf01bc8, "task43-slot"), (0xf2f6ac, "root-cycle"),
    (0x6a48c4, "stock-output-release"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { InstallerComparison, FrozenC1 }

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ApplicationObservationEnd {
    Ready,
    #[default]
    Finish,
}
const SD: u64 = 0xfff5_0000;
const PARTITION_BOOT: SectorAddress = SectorAddress(2048);
const JOURNAL_SECTORS: u32 = 8;

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Digest(String);

impl TryFrom<String> for Digest {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            Ok(Self(value))
        } else { Err("expected a lowercase SHA-256 digest") }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGate {
    ffboot_bytes: NonZeroUsize,
    ffboot_sha256: Digest,
    ffsys_sha256: Digest,
    card_sha256: Digest,
    detached_png_sha256: Digest,
    #[serde(default)]
    observe_application_writes: bool,
    #[serde(default)]
    application_observation_end: ApplicationObservationEnd,
    effects: Box<RawValue>,
}

pub struct Gate { input: RawGate, effects: Spec, role: Role }

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum JournalExpectation { OneWrite, TwoWrites, Unchanged }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JournalPlan {
    first_lba: SectorAddress,
    card_sectors: u64,
    partition_boot_sha256: Digest,
    slot_a_sha256: Digest,
    slot_b_sha256: Digest,
    expected: JournalExpectation,
}

impl JournalPlan {
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let plan: Self = serde_json::from_slice(&read(path)?).map_err(|error| format!("native SD startup journal plan: {error}"))?;
        let first = plan.first_lba.0;
        if first <= PARTITION_BOOT.0 || first % JOURNAL_SECTORS != 0
            || u64::from(first) + 2 * u64::from(JOURNAL_SECTORS) > plan.card_sectors
            || plan.card_sectors > u64::from(u32::MAX) {
            return Err("native startup journal extents leave the prepared card".into());
        }
        Ok(plan)
    }

    pub(crate) fn admit_geometry(&self, sectors: u64) -> Result<(), String> {
        if sectors == self.card_sectors { Ok(()) } else { Err("native startup journal card geometry differs from the plan".into()) }
    }

    fn next(&self) -> SectorAddress { SectorAddress(self.first_lba.0 + JOURNAL_SECTORS) }
}

impl Gate {
    pub fn read(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::InstallerComparison)
    }

    pub fn read_frozen_c1(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::FrozenC1)
    }

    fn read_for(path: &Path, role: Role) -> Result<Self, String> {
        let input: RawGate = serde_json::from_slice(&read(path)?).map_err(|error| format!("native SD application gate: {error}"))?;
        let effects = Spec::parse(input.effects.get().as_bytes())?;
        if input.ffboot_bytes.get() > 32 << 20 { return Err("native FFBOOT exceeds 32 MiB".into()); }
        if input.observe_application_writes {
            let mut ranges: Vec<_> = effects.write_watch_ranges().collect();
            ranges.sort_unstable_by_key(|range| range.start);
            if role != Role::InstallerComparison
                || ranges.len() > 4
                || ranges.iter().any(|range| range.end > input.ffboot_bytes.get() as u64 || range.end - range.start > 64)
                || ranges.windows(2).any(|pair| pair[0].end > pair[1].start) {
                return Err("native SD application writes need disjoint bounded loaded-memory ranges".into());
            }
        }
        if role == Role::FrozenC1 {
            if input.application_observation_end != ApplicationObservationEnd::Finish {
                return Err("frozen C1 requires application observation through finish".into());
            }
            let protected = std::env::var_os("XM1_PROTECTED_FETCH_WORDS").ok_or("frozen C1 needs its protected fetch words")?;
            if sha256(&read(Path::new(&protected))?) != GUARD_SHA256
                || input.ffboot_bytes.get() != 24_231_488
                || input.ffboot_sha256.0 != "4c327e308b25656c9cd6dc803abb545d8a2547e16f001bea78a82555e237bd0b"
                || input.ffsys_sha256.0 != "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e"
                || input.card_sha256.0 != "c44c99715a9fec78c623abc777f88564d1b91d5a53bb97f1bd995bab7990d56d"
                || input.detached_png_sha256.0 != "21c58ac954bb7a536812e7a4a68fcaeb6973f77c809dfda82598c2582c7bed0e"
                || C1_SITES.iter().any(|(pc, label)| effects.sites().get(pc).map(String::as_str) != Some(*label)) {
                return Err("frozen C1 gate inputs or trace sites differ".into());
            }
        }
        Ok(Self { input, effects, role })
    }

    pub fn length(&self) -> NonZeroUsize { self.input.ffboot_bytes }
    pub fn sites(&self) -> &BTreeMap<u32, String> { self.effects.sites() }

    pub fn admit_nand(&self, nand: &[u8]) -> Result<(), String> {
        if self.role == Role::FrozenC1 && sha256(nand) != C1_NAND_SHA256 {
            return Err("frozen C1 committed NAND differs".into());
        }
        Ok(())
    }

    pub fn admit_input(&self, inputs: &Inputs) -> Result<(), String> {
        if self.role == Role::FrozenC1 && (sha256(&inputs.document_bytes) != C1_RUN_SHA256
            || sha256(&inputs.boot_rom) != "4ecedfbfc1910bde488d36abe4380621f8845e6afcfc6cf54a49a33ec0abf9be"
            || sha256(&inputs.update) != "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490"
            || std::env::var_os(crate::r4f::SUBSTITUTION_FLAG).is_some()) {
            return Err("frozen C1 reset inputs differ or authorize instruction substitution".into());
        }
        if inputs.card.as_ref().is_some_and(|card| card.image.sha256 == self.input.card_sha256.0) {
            Ok(())
        } else { Err("native SD application card digest differs".into()) }
    }

    pub fn begin(&self, machine: &mut Machine, vector: ModeOneVector) -> Result<AppWatch, String> {
        if vector.ffsys_sha256 != self.input.ffsys_sha256.0
            || vector.ffboot_sha256.iter().any(|hash| hash != &self.input.ffboot_sha256.0) {
            return Err("native mode-1 file digests differ before application entry".into());
        }
        if connected(machine)? { return Err("native vector reached with USB already connected".into()); }
        self.effects.arm_trace(machine)?;
        let writes = self.effects.write_watch_ranges().filter(|_| self.input.observe_application_writes).collect();
        AppWatch::begin(machine, vector, self.length(), self.role, writes, self.input.application_observation_end)
    }

    fn observe_detached(&self, bridge: &mut Ff80, app: &AppWatch, output: &Path, before: &mut Value) -> Result<(), String> {
        let elapsed = match self.role { Role::InstallerComparison => DETACHED_TICKS, Role::FrozenC1 => C1_DETACHED_TICKS };
        let until = app.vector.tick.checked_add(elapsed).ok_or("detached endpoint overflow")?;
        *before = json!({"native_vector_tick":app.vector.tick, "detached_deadline_tick":until});
        match self.role {
            Role::InstallerComparison => advance(bridge, until)?,
            Role::FrozenC1 => advance_to_c1_gate(bridge, until, before)?,
        }
        let machine = &bridge.machine;
        let usb_connected = connected(machine)?;
        let menu = machine.menu()?;
        let tick = machine.session.board.now();
        let instructions = machine.instructions();
        before["instructions"] = json!(instructions);
        before["detached_scanout"] = json!({"tick":tick, "ticks_since_vector":tick-app.vector.tick, "instructions":instructions,
            "usb_connected":usb_connected, "menu":menu_value(menu), "expected_png_sha256":self.input.detached_png_sha256.0});
        let png = machine.frame()?.ok_or("no display plane at the native detached scanout gate")?;
        let actual = sha256(&png);
        write(&output.join("detached-scanout.png"), &png)?;
        before["detached_scanout"]["png_sha256"] = json!(actual);
        if usb_connected || menu.is_some() || actual != self.input.detached_png_sha256.0 {
            return Err(match self.role {
                Role::InstallerComparison => "native detached scanout did not match the stock shooting icons",
                Role::FrozenC1 => "native detached scanout did not match the frozen C1 shooting icons",
            }.into());
        }
        Ok(())
    }

    pub fn attach(&self, bridge: &mut Ff80, app: &mut AppWatch, output: &Path, before: &mut Value) -> Result<Attachment, String> {
        self.observe_detached(bridge, app, output, before)?;
        let machine = &bridge.machine;
        app.require_unchanged(machine)?;
        if self.role == Role::FrozenC1 {
            let facts = c1_milestones(machine, app);
            let ordered = facts["ordered_xmtr_task43_root"].as_bool() == Some(true);
            before["c1_milestones"] = facts;
            app.check_c1_transactions(machine)?;
            if !ordered || before["first_output_completion"].is_null() || before["first_scanout_plane"].is_null() {
                return Err("frozen C1 startup or first output is not established at the detached gate".into());
            }
        }
        match bridge.enumerate_once() {
            Ok(enumeration) => {
                before["enumeration_attempts"] = json!(enumeration.attempts);
                before["enumeration_lost_stages"] = json!(enumeration.lost_stages);
                Ok(Attachment { pre_attach: before.take(), device: enumeration.device, configuration: enumeration.configuration })
            }
            Err(error) => {
                before["enumeration_attempts"] = json!(error.attempts);
                before["enumeration_lost_stages"] = json!(error.lost_stages);
                Err(error.into())
            }
        }
    }

    pub(crate) fn observe_startup_journal(&self, bridge: &mut Ff80, vector: ModeOneVector, plan: &JournalPlan, output: &Path) -> Result<(), String> {
        let app = self.begin(&mut bridge.machine, vector)?;
        let first = journal_extent(&bridge.machine, plan.first_lba, JOURNAL_SECTORS)?;
        let second = journal_extent(&bridge.machine, plan.next(), JOURNAL_SECTORS)?;
        let boot = journal_extent(&bridge.machine, PARTITION_BOOT, 1)?;
        if sha256(&first) != plan.slot_a_sha256.0 || sha256(&second) != plan.slot_b_sha256.0
            || sha256(&boot) != plan.partition_boot_sha256.0
            || app.before.accepted_writes != 0 || app.before.accepted_write_bytes != 0 || app.before.pending {
            return Err("native startup journal is not at its pristine vector state".into());
        }
        let mut detached = Value::Null;
        self.observe_detached(bridge, &app, output, &mut detached)?;
        let after_a = journal_extent(&bridge.machine, plan.first_lba, JOURNAL_SECTORS)?;
        let after_b = journal_extent(&bridge.machine, plan.next(), JOURNAL_SECTORS)?;
        let correct_slots = match plan.expected {
            JournalExpectation::OneWrite => after_a == first && after_b != second,
            JournalExpectation::TwoWrites => after_a != first && after_b != second,
            JournalExpectation::Unchanged => after_a == first && after_b == second,
        };
        write(&output.join("detached.json"), &serde_json::to_vec_pretty(&detached).map_err(|error| error.to_string())?)?;
        write(&output.join("slot-a.bin"), &after_a)?;
        write(&output.join("slot-b.bin"), &after_b)?;
        write(&output.join("startup-trace.json"), &serde_json::to_vec(&bridge.machine.traces.hits).map_err(|error| error.to_string())?)?;
        app.finish_inner(&bridge.machine, output, None, Some((plan, correct_slots)))
    }
}

fn journal_extent(machine: &Machine, first: SectorAddress, sectors: u32) -> Result<Vec<u8>, String> {
    let count = SectorCount::try_from(sectors)?;
    machine.session.board.inspect_device::<SdHost, _>(machine.session.node(&machine.document.sd.0)?,
        |host| host.read_sectors(first, count).map(|read| read.bytes))
}

fn advance(bridge: &mut Ff80, until: u64) -> Result<(), String> {
    if bridge.advance_to_tick(until)? == RunOutcome::Completed { Ok(()) }
    else { Err("observer stopped before the detached scanout deadline".into()) }
}

fn advance_to_c1_gate(bridge: &mut Ff80, until: u64, receipt: &mut Value) -> Result<(), String> {
    let mut lower = bridge.machine.session.board.now();
    while lower < until {
        let next = (lower + 120_000).min(until);
        advance(bridge, next)?;
        let pipeline = crate::image_pipeline::observe(&bridge.machine)?;
        receipt["image_pipeline"] = json!(pipeline);
        if pipeline.flagged {
            return Err("native C1 image pipeline refused a modeled frame edge".into());
        }
        if receipt["first_output_completion"].is_null() && pipeline.nodes.iter().any(|node| node.kind == "output-channel" && node.completed != 0) {
            receipt["first_output_completion"] = json!({"after_tick":lower,"by_tick":next,"pipeline":pipeline});
        }
        if receipt["first_scanout_plane"].is_null() && bridge.machine.presents_display_plane()? {
            receipt["first_scanout_plane"] = json!({"after_tick":lower,"by_tick":next});
        }
        if !receipt["first_output_completion"].is_null() && !receipt["first_scanout_plane"].is_null() {
            break;
        }
        lower = next;
    }
    advance(bridge, until)?;
    let state = crate::image_pipeline::observe(&bridge.machine)?;
    receipt["image_pipeline"] = json!(state);
    if state.flagged { return Err("native C1 image pipeline refused a modeled frame edge".into()); }
    Ok(())
}

fn c1_milestones(machine: &Machine, app: &AppWatch) -> Value {
    let hits = &machine.traces.hits;
    let first = |label: &str| hits.iter().find(|hit| hit.site == label && hit.core == 0);
    let green = hits.iter().find(|hit| hit.site == "first-port-output" && hit.core == 0
        && hit.registers.get("r1").is_some_and(|word| word == "0xffff000b")
        && hit.registers.get("r3").is_some_and(|word| word == "0xfff893d8"));
    let release = hits.iter().find(|hit| hit.site == "stock-output-release" && hit.core == 0
        && hit.registers.get("r1").is_some_and(|word| word == "0xfff893c0")
        && hit.registers.get("r3").is_some_and(|word| word == "0x40004"));
    let (cold, publish, slot, entry, root) = (first("ready-cold"), first("xmtr-publication-store"),
        first("task43-slot"), first("task43-entry"), first("root-cycle"));
    let xmtr = app.memory.as_ref().and_then(|watch| {
        let records = watch.records.borrow();
        if records.violation().is_some() { return None; }
        let rows = records.rows_since(0).ok()?;
        rows.iter().find(|row| row["physical"] == XMTR_ADDRESS && row["source"] == "cpu-write").cloned()
    });
    let ordered = match (cold, publish, slot, entry, root, xmtr.as_ref()) {
        (Some(cold), Some(publish), Some(slot), Some(entry), Some(root), Some(write)) =>
            cold.instructions < publish.instructions && publish.instructions < slot.instructions
                && slot.instructions < entry.instructions && entry.instructions < root.instructions
                && write["value"] == XMTR && write["before"] == json!([0,0,0,0]) && write["core"] == 0
                && write["tick"] == json!(publish.tick) && write["pc"] == 0xbb6e58
                && entry.memory.first().is_some_and(|word| word == "584d5452"),
        _ => false,
    };
    json!({"vector_tick":app.vector.tick, "ready_cold":cold,"publication":publish,"xmtr_write":xmtr,
        "task43_slot":slot,"task43_entry":entry,"root_cycle":root,"green_latch_assert_site":green,
        "green_latch_release_site":release,"ordered_xmtr_task43_root":ordered})
}

fn connected(machine: &Machine) -> Result<bool, String> {
    machine.session.usb_status(&machine.document.usb.0)?["connected"].as_bool().ok_or_else(|| "missing modeled cable state".into())
}

#[derive(Deserialize, Serialize)]
struct CardStatus { started: u64, completed: u64, accepted_writes: u64, accepted_write_bytes: u64, pending: bool }

fn card_status(machine: &Machine) -> Result<CardStatus, String> {
    serde_json::from_value(machine.card_state()?).map_err(|error| error.to_string())
}

fn media_state(machine: &Machine) -> Result<(Value, Value), String> {
    let card = machine.session.board.inspect_device::<SdHost, _>(machine.session.node(&machine.document.sd.0)?, |host| Ok(host.card().fingerprint()))?;
    let nand = machine.session.nand_medium(&machine.document.nand.0)?.fingerprint();
    Ok((card, nand))
}

#[derive(Serialize)]
struct MediaSpan { first_lba: SectorAddress, sectors: u32, command: u8, tick: u64, core: usize, pc: u64 }

#[derive(Default, Serialize)]
struct AppSd { command_count: u64, requests: Vec<MediaSpan> }

fn app_sd(rows: &[Transaction]) -> Result<AppSd, String> {
    let (mut arg_lo, mut arg_hi, mut count, mut mode) = (None, None, None, None);
    let mut result = AppSd::default();
    for row in rows.iter().filter(|row| row.operation == "write" && row.accepted) {
        let command = match (row.address.wrapping_sub(SD), row.size) {
            (6, 2) => { count = Some(row.value as u16); continue; }
            (8, 2) => { arg_lo = Some(row.value as u16); continue; }
            (10, 2) => { arg_hi = Some(row.value as u16); continue; }
            (8, 4) => { arg_lo = Some(row.value as u16); arg_hi = Some((row.value >> 16) as u16); continue; }
            (12, 2) => { mode = Some(row.value as u16); continue; }
            (12, 4) => { mode = Some(row.value as u16); (row.value >> 16) as u16 }
            (14, 2) => row.value as u16,
            _ => continue,
        };
        result.command_count += 1;
        let index = ((command >> 8) & 0x3f) as u8;
        if matches!(index, 17 | 18 | 25) {
            let lo = arg_lo.ok_or("application SD command lacks captured argument low lane")?;
            let hi = arg_hi.ok_or("application SD command lacks captured argument high lane")?;
            let blocks = count.ok_or("application SD command lacks captured block count")?;
            if mode.is_none() { return Err("application SD command lacks captured transfer mode".into()); }
            result.requests.push(MediaSpan { first_lba: SectorAddress(u32::from(hi) << 16 | u32::from(lo)),
                sectors: if blocks == 0 { 65536 } else { u32::from(blocks) }, command: index,
                tick: row.tick, core: row.cpu, pc: row.pc });
        }
    }
    Ok(result)
}

pub struct AppWatch {
    vector: ModeOneVector,
    memory: Option<Box<MemoryWatch>>,
    writes: Vec<WatchRange>,
    at_vector: Vec<Value>,
    suffix_start: u64,
    suffix_bytes: usize,
    before: CardStatus,
    media_before: (Value, Value),
    role: Role,
    pre_attach_transactions: Option<TransactionBatch>,
    observation_end: ApplicationObservationEnd,
}

fn snapshot_ranges(machine: &Machine, ranges: &[WatchRange]) -> Result<Vec<Value>, String> {
    ranges.iter().map(|range| {
        let bytes = machine.read(range.start, (range.end - range.start) as usize)?;
        Ok(json!({"address":range.start,"bytes":bytes}))
    }).collect()
}

impl AppWatch {
    fn begin(machine: &Machine, vector: ModeOneVector, length: NonZeroUsize, role: Role, writes: Vec<WatchRange>,
        observation_end: ApplicationObservationEnd) -> Result<Self, String> {
        let before = card_status(machine)?;
        let media_before = media_state(machine)?;
        let start = length.get();
        let end = start.next_multiple_of(512);
        let at_vector = snapshot_ranges(machine, &writes)?;
        let mut ranges = writes.clone();
        if end != start {
            ranges.push(WatchRange { start:start as u64, end:end as u64, kinds:WatchKinds::ALL });
        }
        if role == Role::FrozenC1 {
            ranges.push(WatchRange { start:XMTR_ADDRESS, end:XMTR_ADDRESS+4, kinds:WatchKinds::CPU_WRITE });
        }
        let memory = if ranges.is_empty() { None } else {
            Some(machine.session.board.memory_watch_begin_classified(ranges, 4096, crate::run::memory_maps(&machine.document)?, ViewPolicy::Observe)?)
        };
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(role), 100_000)?;
        Ok(Self { vector, memory, writes, at_vector, suffix_start:start as u64, suffix_bytes:end-start, before, media_before, role,
            pre_attach_transactions:None, observation_end })
    }

    fn transaction_ranges(role: Role) -> Vec<(u64, u64)> {
        let mut ranges = vec![(SD + 4, SD + 16), (NAND_COMMAND, NAND_COMMAND + 4)];
        if role == Role::FrozenC1 { ranges.push(GREEN_PORT); }
        ranges
    }

    fn check_c1_transactions(&mut self, machine: &Machine) -> Result<(), String> {
        let batch = machine.session.board.transaction_watch_end()?;
        let safe = batch.omitted == 0 && !batch.transactions.iter().any(nand_mutating)
            && batch.transactions.iter().any(|row| row.operation == "write" && row.accepted && row.cpu == 0
                && row.address == GREEN_PORT.0 && row.pc == 0x2668 && row.value == 0xffff_000b);
        self.pre_attach_transactions = Some(batch);
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(self.role), 100_000)?;
        if safe { Ok(()) } else { Err("frozen C1 detached transactions lack the expected latch write or clean medium evidence".into()) }
    }

    fn require_unchanged(&self, machine: &Machine) -> Result<(), String> {
        let current = card_status(machine)?;
        if current.accepted_writes != self.before.accepted_writes || current.accepted_write_bytes != self.before.accepted_write_bytes
            || media_state(machine)? != self.media_before {
            return Err("native application changed SD or NAND before attachment".into());
        }
        Ok(())
    }

    pub fn ends_at_ready(&self) -> bool { self.observation_end == ApplicationObservationEnd::Ready }

    pub fn finish(self, machine: &Machine, output: &Path, route_error: Option<&str>) -> Result<(), String> {
        self.finish_inner(machine, output, route_error, None)
    }

    fn finish_inner(mut self, machine: &Machine, output: &Path, route_error: Option<&str>,
        journal: Option<(&JournalPlan, bool)>) -> Result<(), String> {
        let mut batch = machine.session.board.transaction_watch_end()?;
        if let Some(mut pre_attach) = self.pre_attach_transactions.take() {
            pre_attach.transactions.append(&mut batch.transactions);
            pre_attach.omitted += batch.omitted;
            batch = pre_attach;
        }
        let c1 = (self.role == Role::FrozenC1).then(|| c1_milestones(machine, &self));
        let suffix_watch = if let Some(mut watch) = self.memory.take() {
            let state = watch.records.borrow().state();
            machine.session.board.memory_watch_end(&mut watch)?;
            Some(state)
        } else { None };
        let state = card_status(machine)?;
        let after = media_state(machine)?;
        let sd = app_sd(&batch.transactions);
        let coverage_complete = batch.omitted == 0 && !state.pending && state.started == state.completed
            && sd.as_ref().is_ok_and(|sd| state.started.checked_sub(self.before.started) == Some(sd.command_count));
        let nand: Vec<_> = batch.transactions.iter().filter(|row| row.operation == "write" && row.address == NAND_COMMAND).collect();
        let mutating = nand.iter().filter(|row| nand_mutating(row)).count();
        let suffix_now = machine.read(self.suffix_start, self.suffix_bytes).map(|bytes| sha256(&bytes));
        let unchanged = after == self.media_before && state.accepted_writes == self.before.accepted_writes && state.accepted_write_bytes == self.before.accepted_write_bytes;
        let journal_verdict = journal.map(|(plan, slots_match)| slots_match && after.1 == self.media_before.1
            && journal_commands(&batch.transactions, plan)
            && match plan.expected {
                JournalExpectation::OneWrite => state.accepted_writes == u64::from(JOURNAL_SECTORS)
                    && state.accepted_write_bytes == u64::from(JOURNAL_SECTORS) * 512,
                JournalExpectation::TwoWrites => state.accepted_writes == 2 * u64::from(JOURNAL_SECTORS)
                    && state.accepted_write_bytes == 2 * u64::from(JOURNAL_SECTORS) * 512,
                JournalExpectation::Unchanged => unchanged,
            });
        let mut report = json!({"schema":1, "route_error":route_error, "guest_failure":machine.failure, "vector_tick":self.vector.tick,
            "application_observation_end":self.observation_end,
            "end_tick":machine.session.board.now(), "end_instructions":machine.instructions(), "usb_connected":connected(machine).ok(),
            "core0_pc":machine.session.board.read_register(0, fujimod_emulator_cpu::Register::Pc).ok(),
            "application_sd":sd, "application_sd_coverage_complete":coverage_complete, "sd_before":self.before, "sd_after":state,
            "sd_unchanged":after.0==self.media_before.0, "nand_unchanged":after.1==self.media_before.1, "nand_commands":nand,
            "nand_mutating_operations":mutating, "transaction_rows_omitted":batch.omitted,
            "suffix":{"start":self.suffix_start, "bytes":self.suffix_bytes,"before_sha256":self.vector.sector_suffix_sha256,
                "after_sha256":suffix_now,"watch":suffix_watch}});
        if let Some(((plan, _), verdict)) = journal.zip(journal_verdict) {
            report["startup_journal"] = json!({"passed":verdict,"first_lba":plan.next(),"sectors":JOURNAL_SECTORS});
        }
        if !self.writes.is_empty() {
            let mut rows = Vec::new();
            if let Some(records) = report["suffix"]["watch"]["records"].as_array_mut() {
                records.retain_mut(|row| {
                    let in_write_range = row["physical"].as_u64().zip(row["size"].as_u64()).is_some_and(|(start, size)| {
                        let end = start.saturating_add(size);
                        self.writes.iter().any(|range| start < range.end && range.start < end)
                    });
                    if in_write_range { rows.push(row.take()); }
                    !in_write_range
                });
            }
            report["application_writes"] = json!({"at_vector":self.at_vector,
                "at_finish":snapshot_ranges(machine, &self.writes)?,"records":rows});
        }
        if let Some(c1) = c1 {
            let latch: Vec<_> = batch.transactions.iter().filter(|row| row.operation == "write"
                && (GREEN_PORT.0..GREEN_PORT.1).contains(&row.address)).collect();
            report["c1"] = json!({"milestones":c1,"port_writes":latch});
            if let Some(rows) = report["suffix"]["watch"]["records"].as_array_mut() {
                rows.retain(|row| row["physical"] != XMTR_ADDRESS);
            }
        }
        write(&output.join("native-application.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
        if route_error.is_none() && (!coverage_complete || !journal_verdict.unwrap_or(unchanged) || mutating != 0 || suffix_now.is_err()
            || suffix_watch.as_ref().is_some_and(|watch| !watch["violation"].is_null())) {
            return Err("native application ended with incomplete evidence or a medium effect".into());
        }
        Ok(())
    }
}

fn journal_commands(rows: &[Transaction], plan: &JournalPlan) -> bool {
    let (mut argument_lo, mut argument_hi, mut blocks, mut transfer) = (None, None, None, None);
    let mut addresses = Vec::new();
    for row in rows.iter().filter(|row| row.operation == "write") {
        let command = match (row.address.wrapping_sub(SD), row.size) {
            (6, 2) if row.accepted => { blocks = Some(row.value as u16); continue; }
            (8, 2) if row.accepted => { argument_lo = Some(row.value as u16); continue; }
            (10, 2) if row.accepted => { argument_hi = Some(row.value as u16); continue; }
            (8, 4) if row.accepted => {
                argument_lo = Some(row.value as u16);
                argument_hi = Some((row.value >> 16) as u16);
                continue;
            }
            (12, 2) if row.accepted => { transfer = Some(row.value as u16); continue; }
            (12, 4) => {
                transfer = row.accepted.then_some(row.value as u16);
                (row.value >> 16) as u16
            }
            (14, 2) => row.value as u16,
            _ => continue,
        };
        match (command >> 8) & 0x3f {
            25 if row.accepted && row.cpu == 0 && command == 0x193a && transfer == Some(0x0026)
                && blocks == Some(JOURNAL_SECTORS as u16) => {
                if let Some(address) = argument_lo.zip(argument_hi).map(|(low, high)| u32::from(low) | u32::from(high) << 16) {
                    addresses.push(address);
                }
            }
            24 | 25 | 38 => return false,
            _ => {}
        }
        (argument_lo, argument_hi, blocks, transfer) = (None, None, None, None);
    }
    match plan.expected {
        JournalExpectation::OneWrite => addresses == [plan.next().0],
        JournalExpectation::TwoWrites => addresses.len() == 2
            && addresses.contains(&plan.next().0) && addresses.contains(&plan.first_lba.0),
        JournalExpectation::Unchanged => addresses.is_empty(),
    }
}

fn nand_mutating(row: &Transaction) -> bool {
    row.address == NAND_COMMAND && row.operation == "write"
        && matches!(NandCommand::classify(row.value), NandCommand::Program | NandCommand::Erase)
}
