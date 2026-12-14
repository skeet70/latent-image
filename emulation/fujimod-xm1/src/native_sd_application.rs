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
use crate::sd_rom_observe::{ModeOneVector, RomInputs, observe_vector_with_sink};
use crate::startup_dispatch_transcript::ImageRole;
use fujimod_emulator::board::bus::{Transaction, TransactionBatch};
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, num::NonZeroUsize, path::Path};

mod fixed_probe;
mod startup_dispatch;
mod startup_dispatch_trace;
pub(crate) mod charger_execution;
pub(crate) mod charger_route;
mod charger_sinks;

pub const FIXED_PROBE_ADDRESS: u32 = 0x00ac_a400;
pub const FIXED_PROBE_BYTES: usize = 144;
const FIXED_PROBE_GATE_SHA256: &str = "7a65b101743c8026a9d07db10d398cc251af4913524692cd0fe4f312b2d783d8";
const STARTUP_DISPATCH_GATE_SHA256: &str = "c37f134762999c58c0612e4311c8f648dde3d007c1361b0206fd4c78ebd1ead0";
const STARTUP_DISPATCH_NO_CHARGE_GATE_SHA256: &str = "885d3f760e097a7076b70e10107a607fe035f4f5b8f24cf191193f6d51a60caf";
const NEVER_DONE_POSITIVE_GATE: &str = "3dae42131a62590dad46c8a06700b21e8551e291a8e3b3297c6c90a05ae73d78";
const NEVER_DONE_GUARDED_GATE: &str = "916d9ed501e4f39449b5e8906f366c87d4d7aef64539e33108b49eed3fee0156";
const NEVER_DONE_DOCUMENT: &str = "cc12a8623f30056a97892f6b7bee67ccbd8d64dbeacab422e093256634c514d5";
pub const STARTUP_DISPATCH_NO_CHARGE_FFBOOT_SHA256: &str = "943088f22459a6b40fb03ba6ff028461ddf06c607e31ea9ae5b09c9ba828e9aa";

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
pub enum NeverDoneRole { Unguarded, Guarded }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { InstallerComparison, FrozenC1, WriterFreeTask1, FixedProbe, StartupDispatch, StartupDispatchNoCharge, NeverDone(NeverDoneRole) }

impl Role {
    fn dispatch_image(self) -> Option<ImageRole> {
        match self {
            Self::StartupDispatch | Self::NeverDone(NeverDoneRole::Unguarded) => Some(ImageRole::StartupDispatch),
            Self::StartupDispatchNoCharge | Self::NeverDone(NeverDoneRole::Guarded) => Some(ImageRole::NoCharge),
            _ => None,
        }
    }

    fn charger_profile(self) -> Option<charger_route::Profile> {
        match self {
            Self::StartupDispatchNoCharge => Some(charger_route::Profile::OriginalDoneLow),
            Self::NeverDone(NeverDoneRole::Unguarded) => Some(charger_route::Profile::UnguardedNeverDone),
            Self::NeverDone(NeverDoneRole::Guarded) => Some(charger_route::Profile::GuardedNeverDone),
            _ => None,
        }
    }

    fn document_digest(self) -> &'static str {
        if matches!(self, Self::NeverDone(_)) { NEVER_DONE_DOCUMENT } else { CONFIGURED_RUN_SHA256 }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Scope {
    WriterFreeTask1, CurrentLayoutFixedProbe, CurrentLayoutStartupDispatch, CurrentLayoutStartupDispatchNoCharge,
    CurrentLayoutStartupDispatchNeverDonePositive, CurrentLayoutStartupDispatchNeverDoneGuarded,
}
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

    pub fn read_writer_free_task1(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::WriterFreeTask1)
    }

    pub fn read_fixed_probe(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::FixedProbe)
    }

    pub fn read_startup_dispatch(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::StartupDispatch)
    }

    pub fn read_startup_dispatch_no_charge(path: &Path) -> Result<Self, String> {
        Self::read_for(path, Role::StartupDispatchNoCharge)
    }

    pub fn read_never_done(path: &Path, role: NeverDoneRole) -> Result<Self, String> {
        Self::read_for(path, Role::NeverDone(role))
    }

    pub fn preflight_never_done(&self, document: &[u8], ffboot: &[u8], medium_sha256: &str) -> Result<(), String> {
        if !matches!(self.role, Role::NeverDone(_)) || sha256(document) != self.role.document_digest() {
            return Err("never-done diagnostic document digest differs".into());
        }
        if ffboot.len() != self.length().get() || sha256(ffboot) != self.input.ffboot_sha256.0 {
            return Err("never-done diagnostic FFBOOT digest differs".into());
        }
        self.require_medium_digest(Some(medium_sha256))
    }

    pub fn preflight_charger_archive(&self, input: impl std::io::BufRead) -> Result<impl Serialize, String> {
        if self.role != Role::StartupDispatchNoCharge { return Err("charger archive requires the no-charge observer gate".into()); }
        charger_sinks::archived_attempts(input)
    }

    fn read_for(path: &Path, role: Role) -> Result<Self, String> {
        let bytes = read(path)?;
        let input: RawGate = serde_json::from_slice(&bytes).map_err(|error| format!("native SD application gate: {error}"))?;
        let scope = match role {
            Role::InstallerComparison | Role::FrozenC1 => None,
            Role::WriterFreeTask1 => Some(Scope::WriterFreeTask1),
            Role::FixedProbe => Some(Scope::CurrentLayoutFixedProbe),
            Role::StartupDispatch => Some(Scope::CurrentLayoutStartupDispatch),
            Role::StartupDispatchNoCharge => Some(Scope::CurrentLayoutStartupDispatchNoCharge),
            Role::NeverDone(NeverDoneRole::Unguarded) => Some(Scope::CurrentLayoutStartupDispatchNeverDonePositive),
            Role::NeverDone(NeverDoneRole::Guarded) => Some(Scope::CurrentLayoutStartupDispatchNeverDoneGuarded),
        };
        if input.scope != scope {
            return Err("native SD gate scope does not match the selected route".into());
        }
        if role == Role::FixedProbe && sha256(&bytes) != FIXED_PROBE_GATE_SHA256 {
            return Err("frozen fixed-probe gate bytes differ".into());
        }
        if role == Role::StartupDispatch && sha256(&bytes) != STARTUP_DISPATCH_GATE_SHA256 {
            return Err("frozen startup-dispatch gate bytes differ".into());
        }
        if role == Role::StartupDispatchNoCharge && (sha256(&bytes) != STARTUP_DISPATCH_NO_CHARGE_GATE_SHA256
            || input.ffboot_sha256.0 != STARTUP_DISPATCH_NO_CHARGE_FFBOOT_SHA256) {
            return Err("frozen startup-dispatch no-charge gate bytes differ".into());
        }
        if let Role::NeverDone(variant) = role {
            let expected = match variant {
                NeverDoneRole::Unguarded => NEVER_DONE_POSITIVE_GATE,
                NeverDoneRole::Guarded => NEVER_DONE_GUARDED_GATE,
            };
            if sha256(&bytes) != expected { return Err("never-done diagnostic gate bytes differ".into()); }
        }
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

    fn length(&self) -> NonZeroUsize { self.input.ffboot_bytes }
    pub fn sites(&self) -> &BTreeMap<u32, String> { self.effects.sites() }
    pub fn is_fixed_probe(&self) -> bool { self.role == Role::FixedProbe }
    pub fn is_startup_dispatch(&self) -> bool { self.role.dispatch_image().is_some() }
    pub fn closed_vendor_read(&self) -> bool { self.is_fixed_probe() || self.is_startup_dispatch() }
    pub fn keeps_native_trace(&self) -> bool { self.closed_vendor_read() || self.role == Role::WriterFreeTask1 }

    pub fn admit_nand(&self, nand: &[u8]) -> Result<(), String> {
        if self.role != Role::InstallerComparison && sha256(nand) != CONFIGURED_NAND_SHA256 {
            return Err(match self.role {
                Role::FrozenC1 => "frozen C1 committed NAND differs",
                Role::FixedProbe => "frozen fixed-probe committed NAND differs",
                Role::StartupDispatch | Role::StartupDispatchNoCharge | Role::NeverDone(_) => "frozen startup-dispatch committed NAND differs",
                _ => "frozen task-1 committed NAND differs",
            }.into());
        }
        Ok(())
    }

    pub fn admit_input(&self, inputs: &Inputs) -> Result<(), String> {
        if self.role != Role::InstallerComparison && (sha256(&inputs.document_bytes) != self.role.document_digest()
            || sha256(&inputs.boot_rom) != "4ecedfbfc1910bde488d36abe4380621f8845e6afcfc6cf54a49a33ec0abf9be"
            || sha256(&inputs.update) != "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490"
            || std::env::var_os(crate::r4f::SUBSTITUTION_FLAG).is_some()) {
            return Err(match self.role {
                Role::FrozenC1 => "frozen C1 reset inputs differ or authorize instruction substitution",
                Role::FixedProbe => "frozen fixed-probe reset inputs differ or authorize instruction substitution",
                Role::StartupDispatch | Role::StartupDispatchNoCharge | Role::NeverDone(_) => "frozen startup-dispatch reset inputs differ or authorize instruction substitution",
                _ => "frozen task-1 reset inputs differ or authorize instruction substitution",
            }.into());
        }
        self.require_medium_digest(inputs.card.as_ref().map(|card| card.image.sha256.as_str()))
    }

    fn require_medium_digest(&self, digest: Option<&str>) -> Result<(), String> {
        if digest == Some(self.input.card_sha256.0.as_str()) { Ok(()) }
        else { Err("native SD application card digest differs".into()) }
    }

    pub fn begin_at_reset(&self, machine: &mut Machine, identities: &RomInputs, receipt: &Path) -> Result<AppWatch, String> {
        let mut charge = self.role.charger_profile().map(|profile| charger_route::Capture::new(machine, profile)).transpose()?;
        let vector = observe_vector_with_sink(machine, self.length(), identities, receipt, charge.as_mut())?;
        if vector.ffsys_sha256 != self.input.ffsys_sha256.0
            || vector.ffboot_sha256.iter().any(|hash| hash != &self.input.ffboot_sha256.0) {
            return Err("native mode-1 file digests differ before application entry".into());
        }
        if connected(machine)? { return Err("native vector reached with USB already connected".into()); }
        self.effects.arm_trace(machine)?;
        AppWatch::begin(machine, vector, self.length(), self.role, charge)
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
        if let Some(observation) = app.observe_task1(machine)? {
            before["task1_before_attach"] = json!(observation);
            observation.require_clean()?;
            app.require_detached_effects(machine, &mut before["task1_retained_safety"])?;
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
        if self.role == Role::FixedProbe {
            app.require_detached_effects(machine, &mut before["fixed_probe_retained_safety"])?;
            app.fixed_probe.as_mut().ok_or("missing fixed-probe state")?
                .detach(machine, app.memory.as_ref().ok_or("missing fixed-probe lease")?, before)?;
        }
        if self.is_startup_dispatch() {
            let dispatch = app.startup_dispatch.as_mut().ok_or("missing startup-dispatch state")?
                .detach(machine, app.memory.as_ref().ok_or("missing startup-dispatch lease")?, before);
            if self.role == Role::NeverDone(NeverDoneRole::Unguarded) {
                let effects = app.require_detached_effects(machine, &mut before["startup_dispatch_retained_safety"]);
                before["enumeration_attempts"] = json!(0);
                before["enumeration_lost_stages"] = json!([]);
                dispatch?;
                effects?;
                return Err("never-done positive veto: independent charger pin and slot-3 PWM assertions".into());
            }
            dispatch?;
            app.require_detached_effects(machine, &mut before["startup_dispatch_retained_safety"])?;
        }
        bridge.machine.traces.advance_retained_probes(crate::trace::RetainedProbePhase::UsbActivation)?;
        match bridge.enumerate_once() {
            Ok(enumeration) => {
                bridge.machine.traces.advance_retained_probes(crate::trace::RetainedProbePhase::Readout)?;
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
    suffix: (u64, u64),
    vector_digests: [String; WRITER_FREE_RANGES.len()],
}

#[derive(Serialize)]
struct Task1WatchObservation {
    tick: u64,
    watch: Value,
    stack: Vec<Value>,
    suffix: Vec<Value>,
    alias_match: bool,
    alias_error: Option<String>,
}

impl Task1WatchObservation {
    fn require_clean(&self) -> Result<(), String> {
        if self.watch["enabled"] != true || self.watch["views"] != "fixed"
            || !self.watch.get("violation").is_some_and(Value::is_null)
            || !self.watch["records"].as_array().is_some_and(Vec::is_empty) || !self.suffix.is_empty() {
            return Err("writer-free task-1 control recorded a write or lost fixed-view coverage".into());
        }
        if !self.alias_match {
            return Err(self.alias_error.clone().unwrap_or_else(|| "writer-free task-1 bytes differ from the vector".into()));
        }
        Ok(())
    }

    fn split_records(mut self, suffix_range: (u64, u64)) -> Result<Self, String> {
        let rows = self.watch["records"].as_array_mut().ok_or("missing writer-free control records")?;
        for row in std::mem::take(rows) {
            let start = row["physical"].as_u64().ok_or("writer-free control record lacks a physical address")?;
            let width = row["size"].as_u64().filter(|width| *width != 0)
                .ok_or("writer-free control record lacks an access width")?;
            let end = start.checked_add(width).ok_or("writer-free control record range overflow")?;
            let overlaps = |(lo, hi)| start < hi && lo < end;
            let protected = WRITER_FREE_RANGES.iter().any(|&(lo, hi)| overlaps((u64::from(lo), u64::from(hi))));
            match (protected, overlaps(TASK1_STACK), overlaps(suffix_range)) {
                (true, stack, suffix) => {
                    if stack { self.stack.push(row.clone()); }
                    if suffix { self.suffix.push(row.clone()); }
                    rows.push(row);
                }
                (false, true, true) => {
                    self.stack.push(row.clone());
                    self.suffix.push(row);
                }
                (false, true, false) => self.stack.push(row),
                (false, false, true) => self.suffix.push(row),
                (false, false, false) => rows.push(row),
            }
        }
        Ok(self)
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

    fn begin(machine: &Machine, suffix: (u64, u64)) -> Result<(Self, Box<MemoryWatch>), String> {
        let vector_digests = Self::digests(machine)?;
        let mut ranges: Vec<_> = WRITER_FREE_RANGES.into_iter().map(|(start, end)| WatchRange {
            start: u64::from(start), end: u64::from(end), kinds: WatchKinds::WRITES,
        }).collect();
        ranges.push(WatchRange { start: TASK1_STACK.0, end: TASK1_STACK.1, kinds: WatchKinds::WRITES });
        ranges.push(WatchRange { start: suffix.0, end: suffix.1, kinds: WatchKinds::ALL });
        let watch = machine.session.board.memory_watch_begin_classified(
            ranges, 16_384, crate::run::memory_maps(&machine.document)?, ViewPolicy::Fixed,
        )?;
        Ok((Self { suffix, vector_digests }, watch))
    }

    fn observe(&self, machine: &Machine, watch: &MemoryWatch) -> Result<Task1WatchObservation, String> {
        let aliases = Self::digests(machine);
        Task1WatchObservation {
            tick: machine.session.board.now(),
            watch: watch.records.borrow().state(),
            stack: Vec::new(),
            suffix: Vec::new(),
            alias_match: aliases.as_ref().is_ok_and(|digests| digests == &self.vector_digests),
            alias_error: aliases.err(),
        }.split_records(self.suffix)
    }
}

pub struct AppWatch {
    vector: ModeOneVector,
    memory: Option<Box<MemoryWatch>>,
    task1: Option<Task1Watch>,
    fixed_probe: Option<fixed_probe::Probe>,
    startup_dispatch: Option<startup_dispatch::Dispatch>,
    suffix_start: u64,
    suffix_bytes: usize,
    before: CardStatus,
    media_before: (Value, Value),
    role: Role,
    pre_attach_transactions: Option<TransactionBatch>,
    charge: Option<charger_route::Capture>,
}

impl AppWatch {
    fn begin(machine: &mut Machine, vector: ModeOneVector, length: NonZeroUsize, role: Role,
        mut charge: Option<charger_route::Capture>) -> Result<Self, String>
    {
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
        let (task1, fixed_probe, startup_dispatch, memory) = match role {
            Role::WriterFreeTask1 => {
                let (control, watch) = Task1Watch::begin(machine, (start as u64, end as u64))?;
                (Some(control), None, None, Some(watch))
            }
            Role::FixedProbe => {
                let (probe, watch) = fixed_probe::Probe::begin(machine, (start as u64, end as u64))?;
                (None, Some(probe), None, Some(watch))
            }
            Role::StartupDispatch | Role::StartupDispatchNoCharge | Role::NeverDone(_) => {
                let image = role.dispatch_image().ok_or("missing startup-dispatch image role")?;
                let (dispatch, watch) = startup_dispatch::Dispatch::begin(machine, (start as u64, end as u64), image, role.charger_profile())?;
                (None, None, Some(dispatch), Some(watch))
            }
            _ if ranges.is_empty() => (None, None, None, None),
            _ => (None, None, None, Some(machine.session.board.memory_watch_begin_classified(
                ranges, 4096, crate::run::memory_maps(&machine.document)?, ViewPolicy::Observe)?)),
        };
        let ranges = Self::transaction_ranges(role);
        if let Some(charge) = &mut charge {
            charge.begin_pre_attach(machine, ranges)?;
        } else {
            machine.session.board.transaction_watch_begin(ranges, 100_000)?;
        }
        Ok(Self { vector, memory, task1, fixed_probe, startup_dispatch, suffix_start:start as u64, suffix_bytes:end-start, before, media_before, role,
            pre_attach_transactions:None, charge })
    }
    fn observe_task1(&self, machine: &Machine) -> Result<Option<Task1WatchObservation>, String> {
        self.task1.as_ref().map(|control| {
            control.observe(machine, self.memory.as_ref().ok_or("writer-free control watch is missing")?)
        }).transpose()
    }

    pub fn fixed_probe_detached(&self) -> Option<&[u8; FIXED_PROBE_BYTES]> {
        self.fixed_probe.as_ref().and_then(fixed_probe::Probe::detached_block)
    }

    pub fn startup_dispatch_detached(&self) -> Option<&crate::startup_dispatch_transcript::Wire> {
        self.startup_dispatch.as_ref().and_then(startup_dispatch::Dispatch::detached_wire)
    }

    fn transaction_ranges(role: Role) -> Vec<(u64, u64)> {
        let mut ranges = vec![(SD + 4, SD + 16), (NAND_COMMAND, NAND_COMMAND + 4)];
        if role == Role::FrozenC1 { ranges.push(GREEN_PORT); }
        if matches!(role, Role::WriterFreeTask1 | Role::FixedProbe | Role::StartupDispatch) { ranges.push((CHARGER_LATCH, CHARGER_LATCH + 4)); }
        if role.charger_profile().is_some() { ranges.extend(charger_route::retained_bus_ranges()); }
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

    fn require_detached_effects(&mut self, machine: &Machine, output: &mut Value) -> Result<(), String> {
        let (batch, charge_admission) = match &mut self.charge {
            Some(charge) => {
                let batch = charge.end_pre_attach(machine)?;
                let assessment = charge.assess(false, &machine.traces.hits);
                charge.begin_application(machine, Self::transaction_ranges(self.role))?;
                (batch, Some(assessment))
            }
            None => (machine.session.board.transaction_watch_end()?, None),
        };
        let last_latch = batch.transactions.iter().rev().find(|row| row.accepted && row.operation == "write"
            && row.address == CHARGER_LATCH && row.size == 4 && row.value & (CHARGER_PIN << 16) != 0);
        let lens = &machine.traces.hits;
        let state = card_status(machine)?;
        let retained_bus = self.charge.as_ref().map(|_| charger_route::retained_bus(&batch.transactions, lens));
        let clean = batch.omitted == 0 && !batch.transactions.iter().any(nand_mutating)
            && !state.pending && state.started == state.completed
            && app_sd(&batch.transactions).is_ok_and(|sd| state.started.checked_sub(self.before.started) == Some(sd.command_count))
            && retained_bus.as_ref().is_none_or(Result::is_ok)
            && lens.iter().any(|hit| hit.site == "lens-detect-clear")
            && !lens.iter().any(|hit| matches!(hit.site.as_str(), "lens-link-open" | "lens-transfer-issue"));
        let safe = clean && charge_admission.as_ref().map_or_else(
            || last_latch.is_some_and(|row| row.cpu == 0 && row.pc == 0x6b4fc0 && row.value & CHARGER_PIN == 0),
            |report| report.safe);
        let positive = clean && charge_admission.as_ref().is_some_and(|report| report.positive
            && self.startup_dispatch.as_ref().is_some_and(|dispatch| dispatch.resolved_slot3(&report.pwm_enables)));
        let mut summary = json!({"charger_latch":last_latch,"media":state,"transactions_omitted":batch.omitted,"admitted":safe});
        if let Some(report) = charge_admission {
            summary["charger_observation"] = report.evidence;
            summary["retained_bus"] = json!(retained_bus);
            summary["resolved_positive_sink_veto"] = json!(positive);
        }
        self.pre_attach_transactions = Some(batch);
        if self.charge.is_none() { machine.session.board.transaction_watch_begin(Self::transaction_ranges(self.role), 100_000)?; }
        *output = summary;
        if safe || positive { Ok(()) } else {
            Err(match self.role {
                Role::FixedProbe => "fixed probe detached control lacks stock charger, lens or media evidence",
                Role::StartupDispatch => "startup dispatch detached control lacks stock charger, lens or media evidence",
                Role::StartupDispatchNoCharge | Role::NeverDone(_) => "startup dispatch detached control lacks charger, FIFO, lens or media evidence",
                _ => "writer-free detached control lacks stock charger, lens or media evidence",
            }.into())
        }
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
        let transactions = match &mut self.charge {
            Some(charge) => charge.end_application(machine),
            None => machine.session.board.transaction_watch_end(),
        };
        let charge = self.charge.as_ref().map(|charge| charge.assess(true, &machine.traces.hits));
        let probe = self.fixed_probe.as_ref().map(|probe| {
            self.memory.as_ref().ok_or_else(|| "missing fixed-probe lease".to_string())
                .and_then(|watch| probe.finish(machine, watch))
        });
        let dispatch = self.startup_dispatch.as_ref().and_then(|dispatch|
            self.memory.as_ref().map(|lease| dispatch.finish(machine, lease)));
        let classified = probe.is_some() || dispatch.is_some();
        let classified_teardown = if classified {
            self.memory.as_mut().map(|watch| machine.session.board.memory_watch_end(watch)).transpose().err()
        } else { None };
        let mut batch = transactions?;
        if let Some(mut pre_attach) = self.pre_attach_transactions.take() {
            pre_attach.transactions.append(&mut batch.transactions);
            pre_attach.omitted += batch.omitted;
            batch = pre_attach;
        }
        let c1 = (self.role == Role::FrozenC1).then(|| c1_milestones(machine, &self));
        let task1 = self.observe_task1(machine)?;
        let suffix_watch = if let Some(mut watch) = self.memory.take() {
            let state = match &task1 {
                Some(control) => json!({"enabled":control.watch["enabled"], "views":control.watch["views"],
                    "violation":control.watch["violation"], "records":control.suffix}),
                None => watch.records.borrow().state(),
            };
            if !classified { machine.session.board.memory_watch_end(&mut watch)?; }
            Some(state)
        } else { None };
        let state = card_status(machine)?;
        let after = media_state(machine)?;
        let sd = app_sd(&batch.transactions);
        let coverage_complete = batch.omitted == 0 && !state.pending && state.started == state.completed
            && sd.as_ref().is_ok_and(|sd| state.started.checked_sub(self.before.started) == Some(sd.command_count));
        let retained_bus = charge.as_ref().map(|_| charger_route::retained_bus(&batch.transactions, &machine.traces.hits));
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
        if let Some(probe) = &probe {
            report["fixed_probe"] = match probe {
                Ok(evidence) => evidence.clone(),
                Err(error) => json!({"refusal":error}),
            };
            report["fixed_probe"]["lease_teardown_error"] = json!(classified_teardown);
        }
        if let Some((proof, _)) = &dispatch {
            report["startup_dispatch"] = json!(proof);
            report["startup_dispatch"]["lease_teardown_error"] = json!(classified_teardown);
        }
        if let Some(observation) = &charge {
            report["charger_observation"] = observation.evidence.clone();
            report["retained_bus"] = json!(retained_bus);
            report["retained_probe_scope"] = json!(machine.traces.retained_probe_summary());
        }
        if classified {
            if let Some(rows) = report["suffix"]["watch"]["records"].as_array_mut() {
                rows.retain(|row| row["physical"].as_u64().zip(row["size"].as_u64())
                    .is_some_and(|(address, size)| address < self.suffix_start + self.suffix_bytes as u64
                        && address.saturating_add(size) > self.suffix_start));
            }
        }
        write(&output.join("native-application.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
        if let Some(observation) = &task1 {
            observation.require_clean()?;
        }
        if let Some(error) = classified_teardown { return Err(error); }
        if route_error.is_none() && self.role == Role::FixedProbe {
            probe.ok_or("missing fixed-probe final observation")??;
            if suffix_now.as_ref().ok() != Some(&self.vector.sector_suffix_sha256) {
                return Err("fixed probe final sector suffix differs from the native vector".into());
            }
        }
        if route_error.is_none() && self.role.dispatch_image().is_some() {
            if let Some(error) = dispatch.ok_or("missing startup-dispatch final observation")?.1 { return Err(error); }
            if suffix_now.as_ref().ok() != Some(&self.vector.sector_suffix_sha256) {
                return Err("startup-dispatch final sector suffix differs from the native vector".into());
            }
        }
        if route_error.is_none() && charge.is_some_and(|observation| !observation.safe) {
            return Err("startup-dispatch charger evidence did not close at Finish".into());
        }
        if route_error.is_none() && let Some(Err(error)) = retained_bus {
            return Err(error.into());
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

    fn observation(records: Value) -> Task1WatchObservation {
        Task1WatchObservation {
            tick: 31_200_000,
            watch: json!({"enabled":true,"views":"fixed","violation":null,"records":records}),
            stack: Vec::new(),
            suffix: Vec::new(),
            alias_match: true,
            alias_error: None,
        }.split_records((24_231_488, 24_231_936)).unwrap()
    }

    #[test]
    fn same_value_write_refuses_even_when_alias_samples_match() {
        assert!(observation(json!([])).require_clean().is_ok());
        assert!(observation(json!([{"source":"cpu-write","core":1,
            "address":0x40aca420,"physical":0xaca420,"size":4,"before":[0,0,0,0],"value":0}])).require_clean().is_err());
    }

    #[test]
    fn stack_write_does_not_hide_a_bulk_transfer_into_the_bank() {
        let start = TASK1_STACK.1 - 4;
        assert!(observation(json!([{"source":"host-write","physical":start,"size":4}])).require_clean().is_ok());
        let observation = observation(json!([{"source":"model-bus-write","physical":start,"size":0xaca401 - start}]));
        assert_eq!(observation.stack.len(), 1);
        assert!(observation.require_clean().is_err());
    }
}
