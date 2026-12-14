use crate::attach_boot::Attachment;
use crate::bridge::{Inputs, menu_value, read, sha256, write};
use crate::ff80::Ff80;
use crate::machine::{Machine, RunOutcome, TICKS_PER_MS};
use crate::reset_observation::Spec;
use crate::sd_host::{SdHost, SectorAddress};
use crate::sd_ram_image::{NAND_COMMAND, NandCommand};
use crate::sd_rom_observe::ModeOneVector;
use fujimod_emulator::board::bus::Transaction;
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, num::NonZeroUsize, path::Path};

const DETACHED_TICKS: u64 = 2_600 * TICKS_PER_MS;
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
    effects: Box<RawValue>,
}

pub struct Gate { input: RawGate, effects: Spec }

impl Gate {
    pub fn read(path: &Path) -> Result<Self, String> {
        let input: RawGate = serde_json::from_slice(&read(path)?).map_err(|error| format!("native SD application gate: {error}"))?;
        let effects = Spec::parse(input.effects.get().as_bytes())?;
        if input.ffboot_bytes.get() > 32 << 20 { return Err("native FFBOOT exceeds 32 MiB".into()); }
        Ok(Self { input, effects })
    }

    pub fn length(&self) -> NonZeroUsize { self.input.ffboot_bytes }
    pub fn sites(&self) -> &BTreeMap<u32, String> { self.effects.sites() }

    pub fn admit_input(&self, inputs: &Inputs) -> Result<(), String> {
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
        AppWatch::begin(machine, vector, self.length())
    }

    pub fn attach(&self, bridge: &mut Ff80, app: &AppWatch, output: &Path, before: &mut Value) -> Result<Attachment, String> {
        let until = app.vector.tick.checked_add(DETACHED_TICKS).ok_or("detached endpoint overflow")?;
        *before = json!({"native_vector_tick":app.vector.tick, "detached_deadline_tick":until});
        if bridge.advance_to_tick(until)? != RunOutcome::Completed {
            return Err("observer stopped before the detached scanout deadline".into());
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
            return Err("native detached scanout did not match the stock shooting icons".into());
        }
        app.require_unchanged(machine)?;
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
    suffix: Option<Box<MemoryWatch>>,
    suffix_start: u64,
    suffix_bytes: usize,
    before: CardStatus,
    media_before: (Value, Value),
}

impl AppWatch {
    fn begin(machine: &Machine, vector: ModeOneVector, length: NonZeroUsize) -> Result<Self, String> {
        let before = card_status(machine)?;
        let media_before = media_state(machine)?;
        let start = length.get();
        let end = start.next_multiple_of(512);
        let suffix = if end != start {
            let ranges = vec![WatchRange { start:start as u64, end:end as u64, kinds:WatchKinds::ALL }];
            Some(machine.session.board.memory_watch_begin_classified(ranges, 4096, crate::run::memory_maps(&machine.document)?, ViewPolicy::Observe)?)
        } else { None };
        machine.session.board.transaction_watch_begin(vec![(SD + 4, SD + 16), (NAND_COMMAND, NAND_COMMAND + 4)], 100_000)?;
        Ok(Self { vector, suffix, suffix_start:start as u64, suffix_bytes:end-start, before, media_before })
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
        let batch = machine.session.board.transaction_watch_end()?;
        let suffix_watch = if let Some(mut watch) = self.suffix.take() {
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
        let mutating = nand.iter().filter(|row| matches!(NandCommand::classify(row.value), NandCommand::Program | NandCommand::Erase)).count();
        let suffix_now = machine.read(self.suffix_start, self.suffix_bytes).map(|bytes| sha256(&bytes));
        let unchanged = after == self.media_before && state.accepted_writes == self.before.accepted_writes && state.accepted_write_bytes == self.before.accepted_write_bytes;
        let report = json!({"schema":1, "route_error":route_error, "guest_failure":machine.failure, "vector_tick":self.vector.tick,
            "end_tick":machine.session.board.now(), "end_instructions":machine.instructions(), "usb_connected":connected(machine).ok(),
            "core0_pc":machine.session.board.read_register(0, fujimod_emulator_cpu::Register::Pc).ok(),
            "application_sd":sd, "application_sd_coverage_complete":coverage_complete, "sd_before":self.before, "sd_after":state,
            "sd_unchanged":after.0==self.media_before.0, "nand_unchanged":after.1==self.media_before.1, "nand_commands":nand,
            "nand_mutating_operations":mutating, "transaction_rows_omitted":batch.omitted,
            "suffix":{"start":self.suffix_start, "bytes":self.suffix_bytes,"before_sha256":self.vector.sector_suffix_sha256,
                "after_sha256":suffix_now,"watch":suffix_watch}});
        write(&output.join("native-application.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
        if route_error.is_none() && (!coverage_complete || !unchanged || mutating != 0 || suffix_now.is_err()
            || suffix_watch.as_ref().is_some_and(|watch| !watch["violation"].is_null())) {
            return Err("native application ended with incomplete evidence or a medium effect".into());
        }
        Ok(())
    }
}
