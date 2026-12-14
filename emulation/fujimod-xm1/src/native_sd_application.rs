use crate::attach_boot::Attachment;
use crate::bridge::{Inputs, menu_value, read, sha256, write};
use crate::ff80::Ff80;
use crate::machine::{Machine, RunOutcome, TICKS_PER_MS};
use crate::modal_memory::FixedMemory;
use crate::modal_task::ValidatedTaskMemory;
use crate::provenance::Guest;
use crate::reset_observation::Spec;
use crate::sd_host::{SdHost, SectorAddress};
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
const CONFIGURED_RUN_SHA256: &str = "08ca51489a7e634baca898f66f3ff8762e3c67ce8b2ba74b0d3756741924e7d7";
const CONFIGURED_NAND_SHA256: &str = "8f41be151e631f9ea93f0a408b4eca6ba1f5285873dbe175d48b30eed473929e";
const WRITER_FREE_FFBOOT: &str = "938f769c3d5b12c7f9b35e27e6077a1557d069f61136e8fc9873827e79f59da1";
const WRITER_FREE_CARD: &str = "994000b8d9896719c68ebc875c03d59749322578b88daf3c5a8cf48496c37ade";
const CHARGER_LATCH: u64 = 0xfff8_91c0;
const CHARGER_PIN: u64 = 1 << 4;
const TASK1_STACK: (u64, u64) = (0xa4c200, 0xa4ce00);
const TASK1_LENS_SITES: [(u32, &str); 3] = [
    (0x6bf380, "lens-link-open"), (0x6b8ebc, "lens-transfer-issue"), (0x6c28c0, "lens-detect-clear"),
];
const WRITER_FREE_RANGES: [(u32, u32); 4] = [
    (0xaca400, 0xaca480), (0xbfb124, 0xbfb1b8), (0xbfbd20, 0xbfbd40), (0xc22f60, 0xc2327c),
];
const C1_SITES: [(u32, &str); 7] = [
    (0x2668, "first-port-output"), (0xbb6d48, "ready-cold"), (0xbb6e58, "xmtr-publication-store"),
    (0xac1848, "task43-entry"), (0xf01bc8, "task43-slot"), (0xf2f6ac, "root-cycle"),
    (0x6a48c4, "stock-output-release"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { InstallerComparison, FrozenC1, WriterFreeTask1 }

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Scope { WriterFreeTask1 }
const SD: u64 = 0xfff5_0000;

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
    scope: Option<Scope>,
    effects: Box<RawValue>,
}

pub struct Gate { input: RawGate, effects: Spec, role: Role }

impl Gate {
    pub fn read(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::InstallerComparison)
    }

    pub fn read_frozen_c1(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::FrozenC1)
    }

    fn read_for(path: &Path, role: Role) -> Result<Self, String> {
        let input: RawGate = serde_json::from_slice(&read(path)?).map_err(|error| format!("native SD application gate: {error}"))?;
        let role = match input.scope {
            None => role,
            Some(Scope::WriterFreeTask1) if role == Role::InstallerComparison => Role::WriterFreeTask1,
            Some(_) => return Err("native task-1 scope cannot be combined with C1".into()),
        };
        let effects = Spec::parse(input.effects.get().as_bytes())?;
        if input.ffboot_bytes.get() > 32 << 20 { return Err("native FFBOOT exceeds 32 MiB".into()); }
        if role == Role::FrozenC1 {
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
        if role == Role::WriterFreeTask1 && (input.ffboot_bytes.get() != 24_231_488
            || input.ffboot_sha256.0 != WRITER_FREE_FFBOOT
            || input.ffsys_sha256.0 != "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e"
            || input.card_sha256.0 != WRITER_FREE_CARD
            || input.detached_png_sha256.0 != "21c58ac954bb7a536812e7a4a68fcaeb6973f77c809dfda82598c2582c7bed0e"
            || TASK1_LENS_SITES.iter().any(|(pc, label)| effects.sites().get(pc).map(String::as_str) != Some(*label))) {
            return Err("frozen writer-free task-1 image or reference differs".into());
        }
        Ok(Self { input, effects, role })
    }

    pub fn length(&self) -> NonZeroUsize { self.input.ffboot_bytes }
    pub fn sites(&self) -> &BTreeMap<u32, String> { self.effects.sites() }
    pub fn keeps_native_trace(&self) -> bool { self.role == Role::WriterFreeTask1 }

    pub fn admit_nand(&self, nand: &[u8]) -> Result<(), String> {
        if self.role != Role::InstallerComparison && sha256(nand) != CONFIGURED_NAND_SHA256 {
            return Err(match self.role {
                Role::FrozenC1 => "frozen C1 committed NAND differs",
                _ => "frozen task-1 committed NAND differs",
            }.into());
        }
        Ok(())
    }

    pub fn admit_input(&self, inputs: &Inputs) -> Result<(), String> {
        if self.role != Role::InstallerComparison && (sha256(&inputs.document_bytes) != CONFIGURED_RUN_SHA256
            || sha256(&inputs.boot_rom) != "4ecedfbfc1910bde488d36abe4380621f8845e6afcfc6cf54a49a33ec0abf9be"
            || sha256(&inputs.update) != "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490"
            || std::env::var_os(crate::r4f::SUBSTITUTION_FLAG).is_some()) {
            return Err(match self.role {
                Role::FrozenC1 => "frozen C1 reset inputs differ or authorize instruction substitution",
                _ => "frozen task-1 reset inputs differ or authorize instruction substitution",
            }.into());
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
        AppWatch::begin(machine, vector, self.length(), self.role)
    }

    pub fn attach(&self, bridge: &mut Ff80, app: &mut AppWatch, output: &Path, before: &mut Value) -> Result<Attachment, String> {
        let elapsed = match self.role { Role::FrozenC1 => C1_DETACHED_TICKS, _ => DETACHED_TICKS };
        let until = app.vector.tick.checked_add(elapsed).ok_or("detached endpoint overflow")?;
        *before = json!({"native_vector_tick":app.vector.tick, "detached_deadline_tick":until});
        match self.role {
            Role::FrozenC1 => advance_to_c1_gate(bridge, until, before)?,
            _ => advance(bridge, until)?,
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
                Role::FrozenC1 => "native detached scanout did not match the frozen C1 shooting icons",
                _ => "native detached scanout did not match the stock shooting icons",
            }.into());
        }
        app.require_unchanged(machine)?;
        if let Some(task1) = &app.task1 {
            let observation = task1.observe(machine);
            before["task1_before_attach"] = json!(observation);
            observation.require_clean()?;
            before["task1_retained_safety"] = app.require_task1_effects(machine)?;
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

struct Task1Watch {
    watch: Box<MemoryWatch>,
    stack: Box<MemoryWatch>,
    vector_digests: [String; WRITER_FREE_RANGES.len()],
}

#[derive(Serialize)]
struct Task1WatchObservation {
    tick: u64,
    watch: Value,
    stack: Value,
    alias_match: bool,
    alias_error: Option<String>,
}

impl Task1WatchObservation {
    fn require_clean(&self) -> Result<(), String> {
        let fixed_view = |watch: &Value| {
            watch["enabled"] == true && watch["views"] == "fixed"
                && watch.get("violation").is_some_and(Value::is_null)
        };
        if !fixed_view(&self.watch) || !fixed_view(&self.stack)
            || !self.watch["records"].as_array().is_some_and(Vec::is_empty) {
            return Err("writer-free task-1 control recorded a write or lost fixed-view coverage".into());
        }
        if !self.alias_match {
            return Err(self.alias_error.clone().unwrap_or_else(|| "writer-free task-1 bytes differ from the vector".into()));
        }
        Ok(())
    }
}

impl Task1Watch {
    fn digests(machine: &Machine) -> Result<[String; WRITER_FREE_RANGES.len()], String> {
        let memory = FixedMemory { session: &machine.session, maps: machine.session.board.mappings() };
        let mut bytes = [0; 0x31c];
        let mut digests = WRITER_FREE_RANGES.map(|_| String::new());
        for ((start, end), digest) in WRITER_FREE_RANGES.into_iter().zip(&mut digests) {
            let span = &mut bytes[..(end-start) as usize];
            memory.read(Guest(start), span).map_err(|error| format!("control range {start:#x}..{end:#x}: {error:?}"))?;
            *digest = sha256(span);
        }
        Ok(digests)
    }

    fn begin(machine: &Machine) -> Result<Self, String> {
        let vector_digests = Self::digests(machine)?;
        let ranges = WRITER_FREE_RANGES.into_iter().map(|(start, end)| WatchRange {
            start: u64::from(start), end: u64::from(end), kinds: WatchKinds::WRITES,
        }).collect();
        let maps = crate::run::memory_maps(&machine.document)?;
        let watch = machine.session.board.memory_watch_begin_classified(
            ranges, 32, maps.clone(), ViewPolicy::Fixed,
        )?;
        let stack = machine.session.board.memory_watch_begin_classified(vec![WatchRange {
            start: TASK1_STACK.0, end: TASK1_STACK.1, kinds: WatchKinds::WRITES,
        }], 16_384, maps, ViewPolicy::Fixed)?;
        Ok(Self { watch, stack, vector_digests })
    }

    fn observe(&self, machine: &Machine) -> Task1WatchObservation {
        let aliases = Self::digests(machine);
        Task1WatchObservation {
            tick: machine.session.board.now(),
            watch: self.watch.records.borrow().state(),
            stack: self.stack.records.borrow().state(),
            alias_match: aliases.as_ref().is_ok_and(|digests| digests == &self.vector_digests),
            alias_error: aliases.err(),
        }
    }
}

pub struct AppWatch {
    vector: ModeOneVector,
    memory: Option<Box<MemoryWatch>>,
    task1: Option<Task1Watch>,
    suffix_start: u64,
    suffix_bytes: usize,
    before: CardStatus,
    media_before: (Value, Value),
    role: Role,
    pre_attach_transactions: Option<TransactionBatch>,
}

impl AppWatch {
    fn begin(machine: &Machine, vector: ModeOneVector, length: NonZeroUsize, role: Role) -> Result<Self, String> {
        let before = card_status(machine)?;
        let media_before = media_state(machine)?;
        let start = length.get();
        let end = start.next_multiple_of(512);
        let mut ranges = Vec::new();
        if end != start {
            ranges.push(WatchRange { start:start as u64, end:end as u64, kinds:WatchKinds::ALL });
        }
        if role == Role::FrozenC1 {
            ranges.push(WatchRange { start:XMTR_ADDRESS, end:XMTR_ADDRESS+4, kinds:WatchKinds::CPU_WRITE });
        }
        let memory = if ranges.is_empty() { None } else {
            Some(machine.session.board.memory_watch_begin_classified(ranges, 4096, crate::run::memory_maps(&machine.document)?, ViewPolicy::Observe)?)
        };
        let task1 = (role == Role::WriterFreeTask1).then(|| Task1Watch::begin(machine)).transpose()?;
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(role), 100_000)?;
        Ok(Self { vector, memory, task1, suffix_start:start as u64, suffix_bytes:end-start, before, media_before, role,
            pre_attach_transactions:None })
    }

    fn transaction_ranges(role: Role) -> Vec<(u64, u64)> {
        let mut ranges = vec![(SD + 4, SD + 16), (NAND_COMMAND, NAND_COMMAND + 4)];
        if role == Role::FrozenC1 { ranges.push(GREEN_PORT); }
        if role == Role::WriterFreeTask1 { ranges.push((CHARGER_LATCH, CHARGER_LATCH + 4)); }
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

    fn require_task1_effects(&mut self, machine: &Machine) -> Result<Value, String> {
        let batch = machine.session.board.transaction_watch_end()?;
        let last_latch = batch.transactions.iter().rev().find(|row| row.accepted && row.operation == "write"
            && row.address == CHARGER_LATCH && row.size == 4 && row.value & (CHARGER_PIN << 16) != 0);
        let lens = &machine.traces.hits;
        let state = card_status(machine)?;
        let safe = batch.omitted == 0 && !batch.transactions.iter().any(nand_mutating)
            && !state.pending && state.started == state.completed
            && app_sd(&batch.transactions).is_ok_and(|sd| state.started.checked_sub(self.before.started) == Some(sd.command_count))
            && last_latch.is_some_and(|row| row.cpu == 0 && row.pc == 0x6b4fc0 && row.value & CHARGER_PIN == 0)
            && lens.iter().any(|hit| hit.site == "lens-detect-clear")
            && !lens.iter().any(|hit| matches!(hit.site.as_str(), "lens-link-open" | "lens-transfer-issue"));
        let summary = json!({"charger_latch":last_latch,"media":state,"transactions_omitted":batch.omitted,"admitted":safe});
        self.pre_attach_transactions = Some(batch);
        machine.session.board.transaction_watch_begin(Self::transaction_ranges(self.role), 100_000)?;
        if safe { Ok(summary) } else { Err("writer-free detached control lacks stock charger, lens or media evidence".into()) }
    }

    fn require_unchanged(&self, machine: &Machine) -> Result<(), String> {
        let current = card_status(machine)?;
        if current.accepted_writes != self.before.accepted_writes || current.accepted_write_bytes != self.before.accepted_write_bytes
            || media_state(machine)? != self.media_before {
            return Err("native application changed SD or NAND before attachment".into());
        }
        Ok(())
    }

    pub fn finish(mut self, machine: &Machine, output: &Path, route_error: Option<&str>) -> Result<(), String> {
        let mut batch = machine.session.board.transaction_watch_end()?;
        if let Some(mut pre_attach) = self.pre_attach_transactions.take() {
            pre_attach.transactions.append(&mut batch.transactions);
            pre_attach.omitted += batch.omitted;
            batch = pre_attach;
        }
        let c1 = (self.role == Role::FrozenC1).then(|| c1_milestones(machine, &self));
        let task1 = if let Some(mut task1) = self.task1.take() {
            let observation = task1.observe(machine);
            machine.session.board.memory_watch_end(&mut task1.watch)?;
            machine.session.board.memory_watch_end(&mut task1.stack)?;
            Some(observation)
        } else { None };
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
        let mut report = json!({"schema":1, "route_error":route_error, "guest_failure":machine.failure, "vector_tick":self.vector.tick,
            "end_tick":machine.session.board.now(), "end_instructions":machine.instructions(), "usb_connected":connected(machine).ok(),
            "core0_pc":machine.session.board.read_register(0, fujimod_emulator_cpu::Register::Pc).ok(),
            "application_sd":sd, "application_sd_coverage_complete":coverage_complete, "sd_before":self.before, "sd_after":state,
            "sd_unchanged":after.0==self.media_before.0, "nand_unchanged":after.1==self.media_before.1, "nand_commands":nand,
            "nand_mutating_operations":mutating, "transaction_rows_omitted":batch.omitted,
            "suffix":{"start":self.suffix_start, "bytes":self.suffix_bytes,"before_sha256":self.vector.sector_suffix_sha256,
                "after_sha256":suffix_now,"watch":suffix_watch}});
        if let Some(c1) = c1 {
            let latch: Vec<_> = batch.transactions.iter().filter(|row| row.operation == "write"
                && (GREEN_PORT.0..GREEN_PORT.1).contains(&row.address)).collect();
            report["c1"] = json!({"milestones":c1,"port_writes":latch});
            if let Some(rows) = report["suffix"]["watch"]["records"].as_array_mut() {
                rows.retain(|row| row["physical"] != XMTR_ADDRESS);
            }
        }
        if let Some(observation) = &task1 {
            report["task1_final_observation"] = json!(observation);
        }
        write(&output.join("native-application.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
        if let Some(observation) = &task1 {
            observation.require_clean()?;
        }
        if route_error.is_none() && (!coverage_complete || !unchanged || mutating != 0 || suffix_now.is_err()
            || suffix_watch.as_ref().is_some_and(|watch| !watch["violation"].is_null())) {
            return Err("native application ended with incomplete evidence or a medium effect".into());
        }
        Ok(())
    }
}

fn nand_mutating(row: &Transaction) -> bool {
    row.address == NAND_COMMAND && row.operation == "write"
        && matches!(NandCommand::classify(row.value), NandCommand::Program | NandCommand::Erase)
}

#[cfg(test)]
mod task1_control_tests {
    use super::*;

    #[test]
    fn same_value_write_refuses_even_when_alias_samples_match() {
        let mut observation = Task1WatchObservation {
            tick: 31_200_000,
            watch: json!({"enabled":true,"views":"fixed","violation":null,"records":[]}),
            stack: json!({"enabled":true,"views":"fixed","violation":null,"records":[]}),
            alias_match: true,
            alias_error: None,
        };
        assert!(observation.require_clean().is_ok());
        observation.watch["records"] = json!([{"source":"cpu-write","core":1,
            "address":0x40aca420,"physical":0xaca420,"size":4,"before":[0,0,0,0],"value":0}]);
        assert!(observation.require_clean().is_err());
    }
}
