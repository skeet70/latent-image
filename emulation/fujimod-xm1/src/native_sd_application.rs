use crate::attach_boot::Attachment;
use crate::bridge::{CompanionSnapshot, Inputs, menu_value, read, sha256, write};
use crate::ff80::Ff80;
use crate::machine::{Machine, RunOutcome, TICKS_PER_MS};
use crate::reset_observation::Spec;
use crate::sd_host::{SdHost, SectorAddress, SectorCount};
use crate::sd_ram_image::{NAND_COMMAND, NandCommand};
use crate::sd_rom_observe::{ModeOneVector, RomInputs, observe_vector_with_backup};
use fujimod_emulator::board::bus::{Transaction, TransactionBatch};
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator_exr2_serial::spi::BASE1 as SPI1;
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
const RTB4_FFBOOT_SHA256: &str = "62eee8f3fbddde76bc387cbca1100ee781be6d54ded9f7d6aeefa95f3704fbc6";
const RTB4_GUARDED_FFBOOT_SHA256: &str = "538be635f245919c5f4db6e315124f69a07d8765027fcc544d06bee89ab6f4e0";
const RTB4_BANK_START: u64 = 0x00ac_a400;
const RTB4_RECEIPT_START: u64 = 0x00ad_0000;
const RTB4_BANK_END: u64 = 0x00ad_1880;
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

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum BackupObservation {
    #[default]
    Off,
    ResetToFinish,
}

impl BackupObservation {
    pub(crate) fn ranges(self) -> &'static [(u64, u64)] {
        const SPI1_START: u64 = SPI1 as u64;
        match self {
            Self::Off => &[],
            Self::ResetToFinish => &[(SPI1_START, SPI1_START + 0x20), (0xfff8_92c0, 0xfff8_9340)],
        }
    }

    pub(crate) fn includes(self, row: &Transaction) -> bool {
        self.ranges().iter().any(|&(start, end)| row.address < end && start < row.address + u64::from(row.size))
    }

    fn application_limit(self) -> usize {
        match self {
            Self::Off => 100_000,
            Self::ResetToFinish => 200_000,
        }
    }
}

const SD: u64 = 0xfff5_0000;
const PARTITION_BOOT: SectorAddress = SectorAddress(2048);
const JOURNAL_SECTORS: u32 = 8;

#[derive(Clone, Deserialize)]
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
    #[serde(default)]
    backup_observation: BackupObservation,
    #[serde(default)]
    cable: CableAtReady,
    #[serde(default)]
    startup_journal: Option<JournalPlan>,
    effects: Box<RawValue>,
}

/// Whether the detached gate ends with the cable raised and the device enumerated, or leaves both to the
/// `cable` and `enumerate` requests.
#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum CableAtReady { #[default] In, Out }

pub struct Gate { input: RawGate, effects: Spec, role: Role, write_views: ViewPolicy }

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum JournalExpectation { OneWrite, TwoWrites, Unchanged }

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JournalPlan {
    first_lba: SectorAddress,
    card_sectors: u64,
    partition_boot_sha256: Digest,
    slot_a_sha256: Digest,
    slot_b_sha256: Digest,
    #[serde(default)]
    expected: Option<JournalExpectation>,
    #[serde(default)]
    writes: Vec<SectorAddress>,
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
        if plan.writes.len() > 64 {
            return Err("native startup journal plan has more than 64 writes".into());
        }
        if plan.writes.iter().any(|lba| *lba != plan.first_lba && *lba != plan.next()) {
            return Err("native startup journal write leaves the two slots".into());
        }
        match (plan.expected.is_some(), plan.writes.is_empty()) {
            (true, true) | (false, false) => Ok(plan),
            _ => Err("native startup journal plan needs exactly one of expected or writes".into()),
        }
    }

    pub(crate) fn admit_geometry(&self, sectors: u64) -> Result<(), String> {
        if sectors == self.card_sectors { Ok(()) } else { Err("native startup journal card geometry differs from the plan".into()) }
    }

    fn next(&self) -> SectorAddress { SectorAddress(self.first_lba.0 + JOURNAL_SECTORS) }

    fn ordered(&self) -> Option<&[SectorAddress]> {
        if self.writes.is_empty() { None } else { Some(&self.writes) }
    }

    fn planned_writes(&self) -> Vec<SectorAddress> {
        match (self.ordered(), self.expected) {
            (Some(writes), _) => writes.to_vec(),
            (None, Some(JournalExpectation::OneWrite)) => vec![self.next()],
            (None, Some(JournalExpectation::TwoWrites)) => vec![self.next(), self.first_lba],
            (None, Some(JournalExpectation::Unchanged)) | (None, None) => Vec::new(),
        }
    }

    /// Whether each slot's content differs from the plan's pristine digest.
    fn slot_state_matches(&self, writes: &[SectorAddress], first: &[u8], second: &[u8]) -> bool {
        (sha256(first) != self.slot_a_sha256.0) == writes.contains(&self.first_lba)
            && (sha256(second) != self.slot_b_sha256.0) == writes.contains(&self.next())
    }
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
        if let Some(plan) = &input.startup_journal {
            if role != Role::InstallerComparison || plan.ordered().is_none() {
                return Err("native SD application gate startup journal needs ordered writes on the installer comparison path".into());
            }
        }
        if input.backup_observation == BackupObservation::ResetToFinish
            && (role != Role::InstallerComparison || input.application_observation_end != ApplicationObservationEnd::Finish) {
            return Err("backup observation requires the native comparison through finish".into());
        }
        let mut write_views = ViewPolicy::Observe;
        if input.observe_application_writes {
            let mut ranges: Vec<_> = effects.write_watch_ranges().collect();
            ranges.sort_unstable_by_key(|range| range.start);
            if role != Role::InstallerComparison
                || ranges.len() > 4
                || ranges.iter().any(|range| {
                    let pinned = matches!(
                        (input.ffboot_sha256.0.as_str(), range.start, range.end),
                        (RTB4_FFBOOT_SHA256, RTB4_BANK_START | RTB4_RECEIPT_START, RTB4_BANK_END)
                            | (RTB4_GUARDED_FFBOOT_SHA256, RTB4_BANK_START, RTB4_BANK_END)
                    );
                    range.end > input.ffboot_bytes.get() as u64 || (range.end - range.start > 64 && !pinned)
                })
                || ranges.windows(2).any(|pair| pair[0].end > pair[1].start) {
                return Err("native SD application writes need disjoint bounded loaded-memory ranges".into());
            }
            if ranges.iter().any(|range| (range.start, range.end) == (RTB4_BANK_START, RTB4_BANK_END)) {
                if input.application_observation_end != ApplicationObservationEnd::Finish {
                    return Err("RTB4 reservation observation must continue through finish".into());
                }
                write_views = ViewPolicy::Fixed;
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
        Ok(Self { input, effects, role, write_views })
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

    pub fn observe_vector(&self, machine: &mut Machine, identities: &RomInputs, receipt: &Path) -> Result<ModeOneVector, String> {
        observe_vector_with_backup(machine, self.length(), identities, receipt, self.input.backup_observation)
    }

    pub fn begin(&self, machine: &mut Machine, vector: ModeOneVector) -> Result<AppWatch, String> {
        if vector.ffsys_sha256 != self.input.ffsys_sha256.0
            || vector.ffboot_sha256.iter().any(|hash| hash != &self.input.ffboot_sha256.0) {
            return Err("native mode-1 file digests differ before application entry".into());
        }
        if connected(machine)? { return Err("native vector reached with USB already connected".into()); }
        if vector.companion.is_some() != (self.input.backup_observation == BackupObservation::ResetToFinish) {
            return Err("native vector backup observation differs from its gate".into());
        }
        self.effects.arm_trace(machine)?;
        let writes = self.effects.write_watch_ranges().filter(|_| self.input.observe_application_writes).collect();
        AppWatch::begin(machine, vector, self, writes)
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
        if let Some(plan) = &app.journal {
            before["startup_journal"] = json!({"sectors":JOURNAL_SECTORS,
                "planned":plan.planned_writes().iter().map(|lba| lba.0).collect::<Vec<_>>(),
                "observed":app.journal_prefix.iter().map(|lba| lba.0).collect::<Vec<_>>()});
        }
        if self.role == Role::FrozenC1 {
            let facts = c1_milestones(machine, app);
            let ordered = facts["ordered_xmtr_task43_root"].as_bool() == Some(true);
            before["c1_milestones"] = facts;
            app.check_c1_transactions(machine)?;
            if !ordered || before["first_output_completion"].is_null() || before["first_scanout_plane"].is_null() {
                return Err("frozen C1 startup or first output is not established at the detached gate".into());
            }
        }
        if self.input.cable == CableAtReady::Out {
            return Ok(Attachment { pre_attach: before.take(), device: Vec::new(), configuration: Vec::new() });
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
        let correct_slots = plan.slot_state_matches(&plan.planned_writes(), &after_a, &after_b);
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
struct CardStatus { started: u64, completed: u64, failed: u64, accepted_writes: u64, accepted_write_bytes: u64, pending: bool }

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
    backup_observation: BackupObservation,
    pre_attach_transactions: Option<TransactionBatch>,
    observation_end: ApplicationObservationEnd,
    journal: Option<JournalPlan>,
    journal_prefix: Vec<SectorAddress>,
}

fn snapshot_ranges(machine: &Machine, ranges: &[WatchRange]) -> Result<Vec<Value>, String> {
    ranges.iter().map(|range| {
        let bytes = machine.read(range.start, (range.end - range.start) as usize)?;
        Ok(json!({"address":range.start,"bytes":bytes}))
    }).collect()
}

impl AppWatch {
    fn begin(machine: &Machine, vector: ModeOneVector, gate: &Gate, writes: Vec<WatchRange>) -> Result<Self, String> {
        let before = card_status(machine)?;
        let media_before = media_state(machine)?;
        if let Some(plan) = &gate.input.startup_journal {
            if before.accepted_writes != 0 || before.accepted_write_bytes != 0 || before.pending {
                return Err("native startup journal is not at its pristine vector state".into());
            }
            let boot = journal_extent(machine, PARTITION_BOOT, 1)?;
            let first = journal_extent(machine, plan.first_lba, JOURNAL_SECTORS)?;
            let second = journal_extent(machine, plan.next(), JOURNAL_SECTORS)?;
            if sha256(&boot) != plan.partition_boot_sha256.0 || sha256(&first) != plan.slot_a_sha256.0
                || sha256(&second) != plan.slot_b_sha256.0 {
                return Err("native startup journal card differs from its plan".into());
            }
        }
        let start = gate.length().get();
        let end = start.next_multiple_of(512);
        let at_vector = snapshot_ranges(machine, &writes)?;
        let mut ranges = writes.clone();
        if end != start {
            ranges.push(WatchRange { start:start as u64, end:end as u64, kinds:WatchKinds::ALL });
        }
        if gate.role == Role::FrozenC1 {
            ranges.push(WatchRange { start:XMTR_ADDRESS, end:XMTR_ADDRESS+4, kinds:WatchKinds::CPU_WRITE });
        }
        let memory = if ranges.is_empty() { None } else {
            Some(machine.session.board.memory_watch_begin_classified(ranges, 4096, crate::run::memory_maps(&machine.document)?, gate.write_views)?)
        };
        let backup_observation = gate.input.backup_observation;
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(gate.role, backup_observation), backup_observation.application_limit())?;
        Ok(Self { vector, memory, writes, at_vector, suffix_start:start as u64, suffix_bytes:end-start, before, media_before,
            role:gate.role, backup_observation, pre_attach_transactions:None, observation_end:gate.input.application_observation_end,
            journal:gate.input.startup_journal.clone(), journal_prefix:Vec::new() })
    }

    fn transaction_ranges(role: Role, backup: BackupObservation) -> Vec<(u64, u64)> {
        let mut ranges = vec![(SD + 4, SD + 16), (NAND_COMMAND, NAND_COMMAND + 4)];
        if role == Role::FrozenC1 { ranges.push(GREEN_PORT); }
        ranges.extend_from_slice(backup.ranges());
        ranges
    }

    fn check_c1_transactions(&mut self, machine: &Machine) -> Result<(), String> {
        let batch = machine.session.board.transaction_watch_end()?;
        let safe = batch.omitted == 0 && !batch.transactions.iter().any(nand_mutating)
            && batch.transactions.iter().any(|row| row.operation == "write" && row.accepted && row.cpu == 0
                && row.address == GREEN_PORT.0 && row.pc == 0x2668 && row.value == 0xffff_000b);
        self.pre_attach_transactions = Some(batch);
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(self.role, self.backup_observation), self.backup_observation.application_limit())?;
        if safe { Ok(()) } else { Err("frozen C1 detached transactions lack the expected latch write or clean medium evidence".into()) }
    }

    fn require_unchanged(&mut self, machine: &Machine) -> Result<(), String> {
        let current = card_status(machine)?;
        let Some(plan) = self.journal.clone() else {
            if current.accepted_writes != self.before.accepted_writes || current.accepted_write_bytes != self.before.accepted_write_bytes
                || media_state(machine)? != self.media_before {
                return Err("native application changed SD or NAND before attachment".into());
            }
            return Ok(());
        };
        let batch = machine.session.board.transaction_watch_end()?;
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(self.role, self.backup_observation), self.backup_observation.application_limit())?;
        let prefix = journal_sequence(sd_register_writes(&batch.transactions), &plan, false)
            .map_err(|reason| format!("native startup journal before attachment: {reason}"));
        self.journal_prefix = match &prefix { Ok(addresses) => addresses.clone(), Err(_) => Vec::new() };
        self.pre_attach_transactions = Some(batch);
        prefix?;
        if current.pending {
            return Err("native startup journal write is still pending at attachment".into());
        }
        let sectors = self.journal_prefix.len() as u64 * u64::from(JOURNAL_SECTORS);
        if current.accepted_writes.checked_sub(self.before.accepted_writes) != Some(sectors)
            || current.accepted_write_bytes.checked_sub(self.before.accepted_write_bytes) != Some(sectors * 512) {
            return Err("native startup journal sector counts differ from the planned prefix".into());
        }
        let media = media_state(machine)?;
        if media.1 != self.media_before.1 {
            return Err("native startup journal changed NAND before attachment".into());
        }
        let first = journal_extent(machine, plan.first_lba, JOURNAL_SECTORS)?;
        let second = journal_extent(machine, plan.next(), JOURNAL_SECTORS)?;
        if !plan.slot_state_matches(&self.journal_prefix, &first, &second) {
            return Err("native startup journal slot contents differ from the planned prefix".into());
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
        let coverage_complete = batch.omitted == 0 && !state.pending && state.started == state.completed + state.failed
            && sd.as_ref().is_ok_and(|sd| state.started.checked_sub(self.before.started) == Some(sd.command_count));
        let nand: Vec<_> = batch.transactions.iter().filter(|row| row.operation == "write" && row.address == NAND_COMMAND).collect();
        let mutating = nand.iter().filter(|row| nand_mutating(row)).count();
        let suffix_now = machine.read(self.suffix_start, self.suffix_bytes).map(|bytes| sha256(&bytes));
        let unchanged = after == self.media_before && state.accepted_writes == self.before.accepted_writes && state.accepted_write_bytes == self.before.accepted_write_bytes;
        let plan_owned = self.journal.clone();
        let plan = journal.map(|(plan, _)| plan).or(plan_owned.as_ref());
        if let Some(plan) = plan {
            write(&output.join("slot-a.bin"), &journal_extent(machine, plan.first_lba, JOURNAL_SECTORS)?)?;
            write(&output.join("slot-b.bin"), &journal_extent(machine, plan.next(), JOURNAL_SECTORS)?)?;
        }
        let journal_outcome = plan.map(|plan| {
            let complete_required = journal.is_some();
            let sequence = journal_sequence(sd_register_writes(&batch.transactions), plan, complete_required);
            let (observed, refusal) = match &sequence {
                Ok(addresses) => (addresses.clone(), None),
                Err(reason) => (Vec::new(), Some(reason.clone())),
            };
            let slots_match = if complete_required {
                journal.is_some_and(|(_, slots_match)| slots_match)
            } else {
                match (journal_extent(machine, plan.first_lba, JOURNAL_SECTORS), journal_extent(machine, plan.next(), JOURNAL_SECTORS)) {
                    (Ok(first), Ok(second)) => plan.slot_state_matches(&observed, &first, &second),
                    _ => false,
                }
            };
            let sectors = observed.len() as u64 * u64::from(JOURNAL_SECTORS);
            let counts_match = state.accepted_writes.checked_sub(self.before.accepted_writes) == Some(sectors)
                && state.accepted_write_bytes.checked_sub(self.before.accepted_write_bytes) == Some(sectors * 512);
            let passed = refusal.is_none() && slots_match && counts_match && after.1 == self.media_before.1;
            let complete = complete_required || observed.len() == plan.planned_writes().len();
            (plan.clone(), passed, observed, refusal, complete)
        });
        let journal_verdict = journal_outcome.as_ref().map(|(_, passed, ..)| *passed);
        let mut report = json!({"schema":1, "route_error":route_error, "guest_failure":machine.failure, "vector_tick":self.vector.tick,
            "application_observation_end":self.observation_end,
            "end_tick":machine.session.board.now(), "end_instructions":machine.instructions(), "usb_connected":connected(machine).ok(),
            "core0_pc":machine.session.board.read_register(0, fujimod_emulator_cpu::Register::Pc).ok(),
            "application_sd":sd, "application_sd_coverage_complete":coverage_complete, "sd_before":self.before, "sd_after":state,
            "sd_unchanged":journal_verdict.unwrap_or(after.0==self.media_before.0), "nand_unchanged":after.1==self.media_before.1, "nand_commands":nand,
            "nand_mutating_operations":mutating, "transaction_rows_omitted":batch.omitted,
            "suffix":{"start":self.suffix_start, "bytes":self.suffix_bytes,"before_sha256":self.vector.sector_suffix_sha256,
                "after_sha256":suffix_now,"watch":suffix_watch}});
        if let Some((plan, passed, observed, refusal, complete)) = &journal_outcome {
            report["startup_journal"] = json!({"passed":passed,"first_lba":plan.next(),"sectors":JOURNAL_SECTORS,
                "planned":plan.planned_writes().iter().map(|lba| lba.0).collect::<Vec<_>>(),
                "observed":observed.iter().map(|lba| lba.0).collect::<Vec<_>>(),
                "complete":complete,"reason":refusal});
        }
        if let Some(companion) = self.vector.companion {
            let transactions: Vec<_> = batch.transactions.iter().filter(|row| self.backup_observation.includes(row)).collect();
            report["backup_observation"] = json!({"reset":companion.reset, "rom_transactions":companion.transactions,
                "application_transactions":transactions, "finish":CompanionSnapshot::capture(machine)?});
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

#[derive(Clone, Copy)]
struct SdRegisterWrite { address: u64, size: u8, value: u64, accepted: bool, cpu: usize }

fn sd_register_writes(rows: &[Transaction]) -> impl Iterator<Item = SdRegisterWrite> + '_ {
    rows.iter().filter(|row| row.operation == "write").map(|row| SdRegisterWrite {
        address: row.address, size: row.size, value: row.value, accepted: row.accepted, cpu: row.cpu })
}

fn journal_sequence(writes: impl Iterator<Item = SdRegisterWrite>, plan: &JournalPlan, complete: bool)
    -> Result<Vec<SectorAddress>, String> {
    let planned = plan.planned_writes();
    let ordered = plan.ordered().is_some();
    let (mut argument_lo, mut argument_hi, mut blocks, mut transfer) = (None, None, None, None);
    let mut addresses = Vec::new();
    // The record under way and its sectors so far.
    let mut open: Option<(SectorAddress, u16)> = None;
    for row in writes {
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
            25 => {
                let index = addresses.len() + 1;
                // 0x0027 moves the sectors by DMA.
                if !(row.accepted && row.cpu == 0 && command == 0x193a && matches!(transfer, Some(0x0026 | 0x0027))
                    && blocks.is_some_and(|count| (1..=JOURNAL_SECTORS as u16).contains(&count))) {
                    return Err(format!("journal plan: write {index} is not a CMD25 of up to eight sectors from core 0"));
                }
                let count = blocks.unwrap_or(0);
                let address = argument_lo.zip(argument_hi)
                    .map(|(low, high)| SectorAddress(u32::from(low) | u32::from(high) << 16))
                    .ok_or_else(|| format!("journal plan: write {index} lacks its sector argument"))?;
                let (address, done) = match open.take() {
                    Some((start, done)) if address.0 == start.0 + u32::from(done) => (start, done + count),
                    Some((start, done)) => return Err(format!("journal plan: write {index} at LBA {} ends after {done} sectors", start.0)),
                    None => (address, count),
                };
                if u32::from(done) > JOURNAL_SECTORS {
                    return Err(format!("journal plan: write {index} at LBA {} is longer than a record", address.0));
                }
                if address != plan.first_lba && address != plan.next() {
                    return Err(format!("journal plan: write {index} at LBA {} is outside the two slots", address.0));
                }
                if ordered {
                    match planned.get(addresses.len()) {
                        Some(expected) if *expected == address => {}
                        Some(expected) => return Err(format!("journal plan: write {index} at LBA {} is out of order, expected LBA {}",
                            address.0, expected.0)),
                        None => return Err(format!("journal plan: write {index} at LBA {} is beyond the {} planned writes",
                            address.0, planned.len())),
                    }
                }
                if u32::from(done) == JOURNAL_SECTORS { addresses.push(address); } else { open = Some((address, done)); }
            }
            24 | 38 => return Err(format!("journal plan: command {:#x} is not a sector write", command)),
            _ => {}
        }
        (argument_lo, argument_hi, blocks, transfer) = (None, None, None, None);
    }
    if let Some((start, done)) = open.filter(|_| complete) {
        return Err(format!("journal plan: the last write at LBA {} ends after {done} sectors", start.0));
    }
    if ordered {
        if complete && addresses.len() != planned.len() {
            return Err(format!("journal plan: {} of {} planned writes completed", addresses.len(), planned.len()));
        }
    } else {
        match plan.expected {
            Some(JournalExpectation::OneWrite) if addresses != [plan.next()] =>
                return Err(format!("journal plan: one-write expects only LBA {}", plan.next().0)),
            Some(JournalExpectation::TwoWrites) if addresses.len() != 2
                || !addresses.contains(&plan.next()) || !addresses.contains(&plan.first_lba) =>
                return Err("journal plan: two-writes expects one write to each slot".into()),
            Some(JournalExpectation::Unchanged) if !addresses.is_empty() =>
                return Err("journal plan: unchanged expects no journal write".into()),
            None => return Err("journal plan: no expected writes".into()),
            _ => {}
        }
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: u32 = 78_912;
    const NEXT: u32 = 78_920;

    fn digest() -> Digest { Digest("0".repeat(64)) }

    fn ordered_plan(writes: &[u32]) -> JournalPlan {
        JournalPlan { first_lba: SectorAddress(FIRST), card_sectors: 8_388_608,
            partition_boot_sha256: digest(), slot_a_sha256: digest(), slot_b_sha256: digest(),
            expected: None, writes: writes.iter().map(|lba| SectorAddress(*lba)).collect() }
    }

    fn expected_plan(expected: JournalExpectation) -> JournalPlan {
        JournalPlan { first_lba: SectorAddress(FIRST), card_sectors: 8_388_608,
            partition_boot_sha256: digest(), slot_a_sha256: digest(), slot_b_sha256: digest(),
            expected: Some(expected), writes: Vec::new() }
    }

    fn write(lba: u32) -> Vec<SdRegisterWrite> {
        vec![
            SdRegisterWrite { address: SD + 6, size: 2, value: u64::from(JOURNAL_SECTORS), accepted: true, cpu: 0 },
            SdRegisterWrite { address: SD + 8, size: 2, value: u64::from(lba & 0xffff), accepted: true, cpu: 0 },
            SdRegisterWrite { address: SD + 10, size: 2, value: u64::from(lba >> 16), accepted: true, cpu: 0 },
            SdRegisterWrite { address: SD + 12, size: 2, value: 0x26, accepted: true, cpu: 0 },
            SdRegisterWrite { address: SD + 14, size: 2, value: 0x193a, accepted: true, cpu: 0 },
        ]
    }

    fn sequence(lbas: &[u32]) -> Vec<SdRegisterWrite> { lbas.iter().flat_map(|lba| write(*lba)).collect() }

    #[test]
    fn an_exact_plan_is_admitted() {
        let plan = ordered_plan(&[NEXT, FIRST, NEXT, FIRST, NEXT, FIRST]);
        let observed = journal_sequence(sequence(&[NEXT, FIRST, NEXT, FIRST, NEXT, FIRST]).into_iter(), &plan, true)
            .expect("an exact ordered plan");
        assert_eq!(observed, plan.planned_writes());
    }

    #[test]
    fn a_write_by_dma_counts_and_one_of_another_mode_does_not() {
        let plan = ordered_plan(&[NEXT, FIRST]);
        let with_mode = |mode: u64| {
            let mut writes = sequence(&[NEXT, FIRST]);
            for row in writes.iter_mut().filter(|row| row.address == SD + 12) { row.value = mode; }
            journal_sequence(writes.into_iter(), &plan, true)
        };
        assert_eq!(with_mode(0x27).unwrap(), plan.planned_writes());
        assert!(with_mode(0x36).is_err());
    }

    #[test]
    fn a_record_may_come_sector_by_sector_but_has_to_be_whole() {
        let plan = ordered_plan(&[NEXT, FIRST]);
        let sectors = |start: u32, count: u32| (start..start + count).flat_map(|lba| {
            let mut rows = write(lba);
            rows[0].value = 1;
            rows
        }).collect::<Vec<_>>();
        let run = |rows: Vec<SdRegisterWrite>, complete| journal_sequence(rows.into_iter(), &plan, complete);
        assert_eq!(run([sectors(NEXT, 8), sectors(FIRST, 8)].concat(), true).unwrap(), plan.planned_writes());
        assert_eq!(run([sectors(NEXT, 8), sectors(FIRST, 3)].concat(), false).unwrap(), [SectorAddress(NEXT)]);
        assert!(run([sectors(NEXT, 8), sectors(FIRST, 7)].concat(), true).is_err());
        assert!(run([sectors(NEXT, 7), sectors(FIRST, 8)].concat(), true).is_err());
        assert!(run([sectors(NEXT, 4), sectors(NEXT + 5, 3)].concat(), true).is_err());
    }

    #[test]
    fn an_extra_write_is_refused() {
        let plan = ordered_plan(&[NEXT, FIRST]);
        let refusal = journal_sequence(sequence(&[NEXT, FIRST, NEXT]).into_iter(), &plan, true).unwrap_err();
        assert!(refusal.contains("beyond the 2 planned writes"), "{refusal}");
    }

    #[test]
    fn a_write_at_another_lba_is_refused() {
        let plan = ordered_plan(&[NEXT]);
        let refusal = journal_sequence(sequence(&[12_345]).into_iter(), &plan, true).unwrap_err();
        assert!(refusal.contains("outside the two slots"), "{refusal}");
    }

    #[test]
    fn a_missing_write_is_refused() {
        let plan = ordered_plan(&[NEXT, FIRST]);
        let refusal = journal_sequence(sequence(&[NEXT]).into_iter(), &plan, true).unwrap_err();
        assert!(refusal.contains("1 of 2 planned writes completed"), "{refusal}");
    }

    #[test]
    fn an_out_of_order_write_is_refused() {
        let plan = ordered_plan(&[NEXT, FIRST]);
        let refusal = journal_sequence(sequence(&[FIRST, NEXT]).into_iter(), &plan, true).unwrap_err();
        assert!(refusal.contains("out of order"), "{refusal}");
    }

    #[test]
    fn a_planned_prefix_is_admitted_before_attachment() {
        let plan = ordered_plan(&[NEXT, FIRST, NEXT, FIRST, NEXT, FIRST]);
        let prefix = journal_sequence(sequence(&[NEXT, FIRST]).into_iter(), &plan, false).expect("a planned prefix");
        assert_eq!(prefix, vec![SectorAddress(NEXT), SectorAddress(FIRST)]);
        assert!(journal_sequence(sequence(&[FIRST]).into_iter(), &plan, false).is_err());
    }

    #[test]
    fn expected_modes_keep_their_totals() {
        let one = expected_plan(JournalExpectation::OneWrite);
        assert!(journal_sequence(sequence(&[NEXT]).into_iter(), &one, true).is_ok());
        assert!(journal_sequence(sequence(&[]).into_iter(), &one, true).is_err());
        let two = expected_plan(JournalExpectation::TwoWrites);
        assert!(journal_sequence(sequence(&[FIRST, NEXT]).into_iter(), &two, true).is_ok());
        assert!(journal_sequence(sequence(&[NEXT]).into_iter(), &two, true).is_err());
        let none = expected_plan(JournalExpectation::Unchanged);
        assert!(journal_sequence(sequence(&[]).into_iter(), &none, true).is_ok());
        assert!(journal_sequence(sequence(&[NEXT]).into_iter(), &none, true).is_err());
    }
}

fn nand_mutating(row: &Transaction) -> bool {
    row.address == NAND_COMMAND && row.operation == "write"
        && matches!(NandCommand::classify(row.value), NandCommand::Program | NandCommand::Erase)
}
