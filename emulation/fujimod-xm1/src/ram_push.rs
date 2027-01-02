//! The RAM-push bridge of `emulation/EmulatorUsb.hs` on FujiMod's EXR II
//! runtime: the same JSON-lines events and commands as the retained
//! `continue_rec_scanout.py --ram-push-server` (with `--sd-card-image`) and
//! `cardless-ram-push-bridge` (without), with attach and install checkpoints
//! saved as FujiMod session snapshots.
use fujimod_xm1::adjustment::AdjustmentNand;
use fujimod_xm1::attach_boot::{Attachment, FirstStart, attach};
use fujimod_xm1::checkpoint::{BootIdentity, CheckpointKey, initialized_reset};
use fujimod_xm1::record_medium::RecordMedium;
use fujimod_xm1::bridge::{self, Inputs, SNAPSHOT, emit, load_card, menu_value, read, restore, sha256, write};
use fujimod_xm1::bridge::BootSource;
use fujimod_xm1::nand_image::CommittedImage;
use fujimod_xm1::ff80::{Ff80, RENDEZVOUS_LOCKED, RendezvousInputs, Transfer, encode_hex};
use fujimod_xm1::guest::{DialTurn, ModeDialPosition, PhysicalShutterPosition, Press, RouteKey};
use fujimod_xm1::machine::{Hold, KeyPulse, Machine, ReleaseSegment, RunOutcome, SCANNED_HOLD, Spent, TICKS_PER_MS, key_pulse};
use fujimod_xm1::modal_trace::BeginRequest as ModalBeginRequest;
use fujimod_xm1::presentation::{OwnedPublication, OwnedSites, OWNED_FRONT_STORE, OWNED_HAND_OFF_RETURN};
use fujimod_xm1::render::{DEFAULT_SETTLE, MAX_SETTLE};
use fujimod_xm1::run::{self, NodeName};
use fujimod_xm1::reset_observation::{ResetObserver, Spec as ResetObservationSpec};
use fujimod_xm1::sd_ram_image::{RamImage, Substitution};
use fujimod_xm1::native_sd_application::Gate as NativeSdGate;
use fujimod_xm1::sd_rom_observe::RomInputs;
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator::board::bus::TransactionBatch;
use fujimod_emulator::board::preservation::{
    PhysicalRange, Preservation, PreservationState, ProtectedRanges,
};
use fujimod_xm1::sd_host::{Backing, MediaImage, SdHost, SectorAddress, SectorCount, card_geometry};
use fujimod_xm1::nand_read::{RowAddress, RowCount};
use fujimod_xm1::trace::{CAPTURE_OBSERVATION_BOUNDS, CaptureCursor, CaptureScope, CaptureSnapshot, Hit, InstructionCount, PauseId, SiteRead, parse_site_reads, TaskCapture};
use serde::{Deserialize, Serialize};
use fujimod_emulator_devices::Device;
use fujimod_emulator_devices::exr2::clock::Clocks;
use fujimod_emulator_devices::parts::hdmi_sink::{Answer, Television};
use fujimod_emulator_exr2_codecs::lz::{ClockGate, Decompressor};
use fujimod_emulator_exr2_isp_input::ImageInput;
use fujimod_emulator_exr2_isp_output::OutputChannel;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};

const USAGE: &str = "Usage: fujimod-xm1-ram-push --run RUN.json --boot-rom ROM --installed-dat DAT \
(--adjustment-nand NAND [--record-nand NAND] | --committed-nand NAND --fresh-boot [--programmed-settings]) --output DIR --ram-push-checkpoints DIR [--sd-card-image CARD] \
[--first-start-keys KEYS.json] [--attach-hold-key KEY] [--ui-conversion-profile strict|declared-ui-cpu-fallback] [--capture-ram] [--presentation-sites JSON] [--lz-clock-gate] [--lz-withhold-destination 0xADDR] [--fresh-boot [--sd-ram-image FFBOOT | --native-sd-gate GATE.json | --native-c1-gate GATE.json] [--reset-observation SPEC.json] [--stack-observation JSON] [--af-prestate-proof | --prepare-af-reset-cache]]\n";

/// The UI conversion contract a session boots with.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum UiConversionProfile {
    /// The run document's declared conversion at 0xfff47000, which the mode guide of a dial move needs.
    #[default]
    DeclaredCpuFallback,
    /// No device at 0xfff47000, so the guest's first access there stops the machine.
    Strict,
}

impl UiConversionProfile {
    fn parse(text: &str) -> Result<Self, String> {
        match text {
            "declared-ui-cpu-fallback" => Ok(Self::DeclaredCpuFallback),
            "strict" => Ok(Self::Strict),
            _ => Err("--ui-conversion-profile takes strict or declared-ui-cpu-fallback".into()),
        }
    }

    /// The run document the session boots: under `Strict`, without its one declared-conversion node and that node's
    /// provenance windows.
    fn document(self, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        if self == Self::DeclaredCpuFallback {
            return Ok(bytes);
        }
        let mut document: Value = serde_json::from_slice(&bytes).map_err(|error| format!("run document: {error}"))?;
        let nodes = document["devices"]["nodes"].as_array_mut().ok_or("run document has no devices.nodes")?;
        let declared = |node: &Value| node["model"]["adapter"]["implementation"] == fujimod_xm1::ui_conversion::IMPLEMENTATION;
        let names: Vec<Value> = nodes.iter().filter(|node| declared(node)).map(|node| node["name"].clone()).collect();
        let [name] = names.as_slice() else {
            return Err("a strict UI conversion profile needs a run document with one declared conversion node".into());
        };
        nodes.retain(|node| !declared(node));
        let windows = document["provenance"]["windows"].as_array_mut().ok_or("run document has no provenance.windows")?;
        windows.retain(|window| window["node"] != *name);
        serde_json::to_vec(&document).map_err(|error| error.to_string())
    }
}

/// Engine diagnostics applied before the session's first instruction (`build-support/fujimod-lz-diagnostics.patch`).
#[derive(Clone, Copy, Default, Serialize)]
struct LzDiagnostics {
    clock_gate: bool,
    withheld_destination: Option<u64>,
}

/// Clock 0x29, the engine's: enable word 0xfff88030, mask 4 (table 0x007c86d4 + 0x29 * 8 = {1, 4}).
const LZ_CLOCK_OFFSET: u64 = 0x30;
const LZ_CLOCK_MASK: u32 = 4;

fn apply_lz_diagnostics(machine: &mut Machine, diagnostics: LzDiagnostics) -> Result<(), String> {
    if !diagnostics.clock_gate && diagnostics.withheld_destination.is_none() {
        return Ok(());
    }
    let lz = machine.session.node("lz")?;
    let gate = if diagnostics.clock_gate {
        let clocks = machine.session.node("clocks")?;
        let words = machine.session.board.inspect_device::<Clocks, _>(clocks, |clocks| Ok(clocks.words()))?;
        Some(ClockGate { words, offset: LZ_CLOCK_OFFSET, mask: LZ_CLOCK_MASK })
    } else {
        None
    };
    machine.session.board.edit_device::<Decompressor, _>(lz, |engine| {
        engine.set_clock_gate(gate)?;
        engine.set_withheld_destination(diagnostics.withheld_destination);
        Ok(())
    })
}

/// Guest physical RAM `[0, CAPTURED_RAM_BYTES)`, which `--capture-ram` writes beside each capture's PNG.
const CAPTURED_RAM_BYTES: usize = 0x0400_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RamCapture { Disabled, Enabled }
const COMPARE_SECOND_FILTER_USAGE: &str = "Usage: fujimod-xm1-ram-push --compare-second-filter STOCK_RECEIPT OWNED_RECEIPT";

const ATTACH_RECORD: &str = "ram-push-attach.json";
const INSTALL_RECORD: &str = "ram-push-install.json";
const RESET_OBSERVATION_RECORD: &str = "reset-observation.json";
const CHECKPOINT_SCHEMA: u32 = 1;
/// The mode dial's settle after a position change: 1,810 ms, the board time its 40M-instruction form took at the 22,040
/// instructions per millisecond the UI's long-press timer ran at in this bridge (reports/key-press-injection.md
/// section 4), to 10 ms.
const MODE_DIAL_SETTLE: u64 = 1_810 * TICKS_PER_MS;
/// The shutter sequence's held phases and each of its two release phases, in board ticks: 360 ms and 180 ms, the board
/// time of their 8M- and 4M-instruction forms at that rate, to 10 ms.
const SHUTTER_HOLD: u64 = 360 * TICKS_PER_MS;
const SHUTTER_RELEASE: u64 = 180 * TICKS_PER_MS;
/// Default GPIO and dial pulses: the board time of the 8M-instruction GPIO hold and release cap and of
/// `tools/probe_setup_menus.py` DIAL_PULSE (4M-instruction hold, 1M release cap) at the 22,040 instructions per
/// millisecond the UI's long-press timer ran at in this bridge (reports/key-press-injection.md section 4), to 10 ms.
const GPIO_PULSE: KeyPulse = KeyPulse::ticks(360 * TICKS_PER_MS, 360 * TICKS_PER_MS);
const DIAL_PULSE: KeyPulse = KeyPulse::ticks(180 * TICKS_PER_MS, 50 * TICKS_PER_MS);
const MAX_PHASE: u64 = 15_000_000;
const MAX_READ: usize = 4096;

const JPEG_OBSERVATION_RANGE: [u64; 2] = [0xfff6_3000, 0xfff6_312c];
const JPEG_OBSERVATION_LIMIT: usize = 65536;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JpegObservationArguments {}

struct JpegObservation;

#[derive(Serialize)]
struct JpegObservationBatch {
    active: bool,
    #[serde(flatten)]
    batch: TransactionBatch,
}

/// Sites the retained bridge arms for every session.
const FIXED_SITES: [(u32, &str); 9] = [
    (0x01469b20, "request-bootstrap"),
    (0x01469b38, "request-bootstrap-return"),
    (0x00d806e8, "query-callback-result"),
    (0x00d8073c, "query-response-ready"),
    (0x006b0aa8, "cpu1-sync-wrapper"),
    (0x006b0c3c, "cpu1-range-wrapper"),
    (0x0061c490, "cpu1-cache-control"),
    (0x006c6b5c, "cpu1-worker"),
    (0x006b0704, "cpu1-worker-completion"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfResetMode { Disabled, Prepare, RequireRestored }

impl AfResetMode {
    fn active(self) -> bool { self != Self::Disabled }
}

enum NativeGatePath {
    InstallerComparison(PathBuf),
    FrozenC1(PathBuf),
}

impl NativeGatePath {
    fn path(&self) -> &Path {
        match self { Self::InstallerComparison(path) | Self::FrozenC1(path) => path }
    }

    fn read_gate(&self) -> Result<NativeSdGate, String> {
        match self {
            Self::InstallerComparison(path) => NativeSdGate::read(path),
            Self::FrozenC1(path) => NativeSdGate::read_frozen_c1(path),
        }
    }
}

struct Arguments {
    run: PathBuf,
    boot_rom: PathBuf,
    installed_dat: PathBuf,
    adjustment_nand: Option<PathBuf>,
    committed_nand: Option<PathBuf>,
    record_nand: Option<PathBuf>,
    output: PathBuf,
    checkpoints: PathBuf,
    sd_card_image: Option<PathBuf>,
    reset_observation: Option<PathBuf>,
    /// An `ffboot.bin` swapped in at the ROM handoff (`sd_ram_image`); `--installed-dat` then supplies only the NAND.
    sd_ram_image: Option<PathBuf>,
    native_sd_gate: Option<NativeGatePath>,
    attach_hold: Option<RouteKey>,
    fresh_boot: bool,
    ui_conversion: UiConversionProfile,
    /// The committed NAND holds programmed settings, so no first-start screen comes up and attach answers none.
    programmed_settings: bool,
    /// Keys answering the first-start screen in place of the default answer: a JSON array of key names.
    first_start_keys: Option<Vec<RouteKey>>,
    af_reset: AfResetMode,
    ram_capture: RamCapture,
    presentation_sites: Option<OwnedSites>,
    stack_observation: Option<fujimod_xm1::stack_observation::Request>,
    lz: LzDiagnostics,
}

fn presentation_sites(text: &str) -> Result<OwnedSites, String> {
    serde_json::from_str(text).map_err(|error| format!("--presentation-sites: {error}"))
}

fn arguments() -> Result<Arguments, String> {
    let mut values: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut fresh_boot = false;
    let mut ui_conversion = None;
    let mut programmed_settings = false;
    let mut first_start_keys = None;
    let mut attach_hold = None;
    let mut af_reset = AfResetMode::Disabled;
    let mut ram_capture = RamCapture::Disabled;
    let mut sites = None;
    let mut stack_observation = None;
    let mut lz = LzDiagnostics::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(flag) = args.next() {
        let flag = flag.to_str().ok_or(USAGE)?.to_owned();
        if matches!(flag.as_str(), "--af-prestate-proof" | "--prepare-af-reset-cache") {
            if af_reset.active() { return Err(USAGE.into()); }
            af_reset = if flag == "--af-prestate-proof" { AfResetMode::RequireRestored } else { AfResetMode::Prepare };
            continue;
        }
        if flag == "--programmed-settings" {
            if programmed_settings { return Err(USAGE.into()); }
            programmed_settings = true;
            continue;
        }
        if flag == "--first-start-keys" {
            let path = args.next().map(PathBuf::from).ok_or(USAGE)?;
            let keys: Vec<RouteKey> = serde_json::from_slice(&read(&path)?)
                .map_err(|error| format!("--first-start-keys {}: {error}", path.display()))?;
            if keys.is_empty() || first_start_keys.replace(keys).is_some() { return Err(USAGE.into()); }
            continue;
        }
        if flag == "--fresh-boot" {
            fresh_boot = true;
            continue;
        }
        if flag == "--ui-conversion-profile" {
            let text = args.next().ok_or(USAGE)?;
            let profile = UiConversionProfile::parse(text.to_str().ok_or(USAGE)?)?;
            if ui_conversion.replace(profile).is_some() {
                return Err("--ui-conversion-profile may appear only once".into());
            }
            continue;
        }
        if flag == "--capture-ram" {
            if ram_capture == RamCapture::Enabled { return Err(USAGE.into()); }
            ram_capture = RamCapture::Enabled;
            continue;
        }
        if flag == "--lz-clock-gate" {
            if lz.clock_gate { return Err(USAGE.into()); }
            lz.clock_gate = true;
            continue;
        }
        if flag == "--lz-withhold-destination" {
            let text = args.next().ok_or(USAGE)?;
            let digits = text.to_str().and_then(|text| text.strip_prefix("0x")).ok_or(USAGE)?;
            let address = u32::from_str_radix(digits, 16).map_err(|_| "--lz-withhold-destination takes a 0x-hex 32-bit address")?;
            if lz.withheld_destination.replace(address.into()).is_some() { return Err(USAGE.into()); }
            continue;
        }
        if flag == "--presentation-sites" {
            let text = args.next().ok_or(USAGE)?;
            if sites.replace(presentation_sites(text.to_str().ok_or(USAGE)?)?).is_some() {
                return Err("--presentation-sites may appear only once".into());
            }
            continue;
        }
        if flag == "--stack-observation" {
            let text = args.next().ok_or(USAGE)?;
            let request = fujimod_xm1::stack_observation::Request::parse(text.to_str().ok_or(USAGE)?)?;
            if stack_observation.replace(request).is_some() {
                return Err("--stack-observation may appear only once".into());
            }
            continue;
        }
        if flag == "--attach-hold-key" {
            let name = args.next().ok_or(USAGE)?;
            if attach_hold.replace(RouteKey::parse(name.to_str().ok_or(USAGE)?)?).is_some() {
                return Err(USAGE.into());
            }
            continue;
        }
        if ![
            "--run",
            "--boot-rom",
            "--installed-dat",
            "--adjustment-nand",
            "--record-nand",
            "--committed-nand",
            "--output",
            "--ram-push-checkpoints",
            "--sd-card-image",
            "--reset-observation",
            "--sd-ram-image",
            "--native-sd-gate",
            "--native-c1-gate",
        ]
        .contains(&flag.as_str())
        {
            return Err(USAGE.into());
        }
        let value = args.next().map(PathBuf::from).ok_or(USAGE)?;
        if values.insert(flag, value).is_some() {
            return Err(USAGE.into());
        }
    }
    let sd_card_image = values.remove("--sd-card-image");
    let record_nand = values.remove("--record-nand");
    let adjustment_nand = values.remove("--adjustment-nand");
    let committed_nand = values.remove("--committed-nand");
    validate_sources(adjustment_nand.is_some(), record_nand.is_some(), committed_nand.is_some(), fresh_boot)?;
    if programmed_settings && committed_nand.is_none() {
        return Err("--programmed-settings requires --committed-nand".into());
    }
    if programmed_settings && first_start_keys.is_some() {
        return Err("--first-start-keys answers a first-start screen that programmed settings do not show".into());
    }
    let reset_observation = values.remove("--reset-observation");
    let sd_ram_image = values.remove("--sd-ram-image");
    let native_sd_gate = match (values.remove("--native-sd-gate"), values.remove("--native-c1-gate")) {
        (None, None) => None,
        (Some(path), None) => Some(NativeGatePath::InstallerComparison(path)),
        (None, Some(path)) => Some(NativeGatePath::FrozenC1(path)),
        (Some(_), Some(_)) => return Err("native SD and C1 gates are mutually exclusive".into()),
    };
    if native_sd_gate.is_some() && !(fresh_boot && programmed_settings && sd_card_image.is_some()
        && sd_ram_image.is_none() && reset_observation.is_none() && attach_hold.is_none() && !af_reset.active()
        && stack_observation.is_none() && !lz.clock_gate && lz.withheld_destination.is_none()) {
        return Err("--native-sd-gate needs fresh programmed NAND and an SD image without substitutions or held keys".into());
    }
    if (reset_observation.is_some() || af_reset.active() || stack_observation.is_some() || sd_ram_image.is_some()) && !fresh_boot {
        return Err(USAGE.into());
    }
    if af_reset.active() && (reset_observation.is_some() || attach_hold.is_some() || sd_ram_image.is_some()) {
        return Err("AF reset proof does not admit a reset observer, held input or SD RAM image".into());
    }
    let mut take = |name: &str| values.remove(name).ok_or_else(|| USAGE.to_owned());
    Ok(Arguments {
        run: take("--run")?,
        boot_rom: take("--boot-rom")?,
        installed_dat: take("--installed-dat")?,
        adjustment_nand,
        committed_nand,
        record_nand,
        output: take("--output")?,
        checkpoints: take("--ram-push-checkpoints")?,
        sd_card_image,
        reset_observation,
        sd_ram_image,
        native_sd_gate,
        attach_hold,
        fresh_boot,
        ui_conversion: ui_conversion.unwrap_or_default(),
        programmed_settings,
        first_start_keys,
        af_reset,
        ram_capture,
        presentation_sites: sites,
        stack_observation,
        lz,
    })
}


fn validate_sources(adjustment: bool, records: bool, committed: bool, fresh: bool) -> Result<(), String> {
    if (committed && (adjustment || records || !fresh)) || (!committed && !adjustment) {
        return Err("use adjustment NAND with optional record fixture, or committed NAND with --fresh-boot".into());
    }
    Ok(())
}
/// The attach checkpoint's key and the identity document it hashes.
struct BootKey {
    key: CheckpointKey,
    inputs: Value,
}


/// How the bridge reached its first command, as `EmulatorUsb.BootStart` reads it.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum StartKind {
    Cold,
    FreshBoot,
    Restored,
    Installed,
}

fn boot_key(arguments: &Arguments, inputs: &Inputs, adjustment: &[u8], records: Option<&[u8]>, committed: Option<&[u8]>,
    sd_image: Option<&RamImage>) -> Result<BootKey, String> {
    let mut procedure = json!({
        "source": include_str!("attach_boot.rs"),
        "attach_hold_key": arguments.attach_hold,
        "rendezvous": if inputs.card.is_some() { "dial-push-write-protect" } else { "dial-push" },
        "save": "release-rendezvous-disarm-checkpoint-rearm-v1",
        "first_start_answers": !arguments.programmed_settings,
    });
    if let Some(keys) = &arguments.first_start_keys {
        procedure["first_start_keys"] = json!(keys);
    }
    if let Some(image) = sd_image {
        procedure["sd_ram_image"] = json!(image.sha256());
    }
    if let Some(gate) = &arguments.native_sd_gate {
        procedure["native_sd_gate"] = json!(sha256(&read(gate.path())?));
    }
    let procedure = serde_json::to_vec(&procedure).map_err(|error| error.to_string())?;
    let identity = BootIdentity::new(
        &inputs.document_bytes, &inputs.update, &inputs.boot_rom, adjustment,
        inputs.card.as_ref().map(|card| card.image.sha256.as_str()), &procedure,
    ).with_record_nand(records).with_committed_nand(committed)
        .with_emulator_binary(&read(&std::env::current_exe().map_err(|error| error.to_string())?)?);
    Ok(BootKey { key: identity.key(), inputs: identity.document() })
}

/// The host record of an install checkpoint, kept whole for the e2e.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallRecord {
    schema: u32,
    key: CheckpointKey,
    pre_attach: Value,
    device: String,
    configuration: String,
    base: String,
    manifest_sha256: String,
    runtime_sha256: String,
    host: Value,
    #[serde(default)]
    observation: Option<ObservedInstall>,
}

#[derive(Deserialize, Serialize)]
struct ObservedInstall {
    request: ModalBeginRequest,
    state: fujimod_xm1::trace::InstalledObservation,
}

#[derive(Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum InstallObservation {
    #[default]
    Unobserved,
    Split,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachRecord {
    schema: u32,
    key: CheckpointKey,
    #[allow(dead_code)]
    inputs: Value,
    pre_attach: Value,
    device: String,
    configuration: String,
}

fn install_name(key: &CheckpointKey, manifest: &str, runtime: &str) -> String {
    static PROCEDURE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| sha256(include_bytes!("ram_push.rs")));
    format!("{key}-installed-{}", sha256(format!("{manifest}:{runtime}:{}", &*PROCEDURE).as_bytes()))
}

fn install_checkpoints(root: &Path, key: &CheckpointKey) -> Result<Vec<(PathBuf, InstallRecord)>, String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Ok(Vec::new());
    };
    let prefix = format!("{key}-installed-");
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let named = path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(&prefix));
        if named && path.join(INSTALL_RECORD).is_file() && path.join(SNAPSHOT).is_file() {
            let record: InstallRecord =
                serde_json::from_slice(&read(&path.join(INSTALL_RECORD))?).map_err(|e| format!("{}: {e}", path.display()))?;
            if record.schema != CHECKPOINT_SCHEMA || record.key != *key {
                return Err(format!("{} differs from key {key}", path.display()));
            }
            if path.file_name().and_then(|name| name.to_str()) != Some(install_name(key, &record.manifest_sha256, &record.runtime_sha256).as_str()) {
                continue;
            }
            found.push((std::fs::canonicalize(&path).map_err(|e| e.to_string())?, record));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// Releases a held rendezvous first.
fn save_checkpoint(host: &mut Ff80, root: &Path, name: &str, record_file: &str, record: &Value) -> Result<PathBuf, String> {
    host.release_rendezvous()?;
    bridge::save_checkpoint(&mut host.machine, root, name, record_file, record, None)
}


fn hex_field(text: &str) -> Result<Vec<u8>, String> {
    fujimod_xm1::ff80::decode_hex(text)
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum WatchViews {
    #[default]
    Observe,
    Fixed,
}

#[derive(Clone, Copy)]
enum DisplayCompletion { AvailablePlane, AcknowledgedFrame }

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "kebab-case")]
enum Request {
    List,
    NandExport { label: NandArtifactLabel },
    /// The backup companion's registers and clock counter, as `backup-LABEL.json` in the output directory.
    BackupExport { label: NandArtifactLabel },
    Transfer(Transfer),
    Cable { connected: bool },
    /// Plugs in a declared television. `blocks` is its capability blocks in hexadecimal.
    TelevisionIn { blocks: String, #[serde(default)] answer: Answer },
    TelevisionOut,
    /// Enumerates the attached device once its controller activates within the bridge's 10 s of board time.
    Enumerate,
    TraceSites { sites: BTreeMap<String, String>, #[serde(default)] reads: BTreeMap<String, Vec<SiteRead>>,
        #[serde(default)] task: TaskCapture, #[serde(default)] pauses: BTreeMap<String, u8> },
    TraceHits { from: usize, #[serde(default)] limit: Option<std::num::NonZeroUsize> },
    TraceResume { pause_id: PauseId },
    RenderStackDiagnosticBegin(fujimod_xm1::render_stack::BeginRequest),
    RenderStackDiagnosticReport,
    RenderStackDiagnosticEnd,
    /// The stack observation's report; `restart` begins a new low-water after it.
    StackObservation { #[serde(default)] restart: bool },
    ModalObservationBegin(ModalBeginRequest),
    ModalObservationResume,
    ModalObservationReport,
    ModalObservationEnd,
    JpegObservationBegin(JpegObservationArguments),
    JpegObservationDrain(JpegObservationArguments),
    JpegObservationEnd(JpegObservationArguments),
    AfOwnershipArm,
    AfOwnershipEnd,
    MachineFingerprint,
    CaptureObservationBegin { #[serde(default)] scope: CaptureScope },
    CaptureObservationHits { from: CaptureCursor },
    CaptureObservationAck { next: CaptureCursor },
    CaptureObservationResume,
    CaptureObservationState,
    Key { key: String, hold_instructions: Option<u64>, release_instructions: Option<u64>, settle_instructions: Option<u64> },
    ShutterSequence,
    ImageInputFingerprint { node: NodeName },
    /// Sets the output banks' shared fixed transfer clock: a route-relative scenario input.
    OutputClock { node: NodeName, ticks: u64 },
    CaptureObservationWindow,
    ReleaseContext { segment: Option<ReleaseSegment> },
    ModeDial { position: ModeDialPosition },
    ReadMemory { address: u64, count: usize },
    /// One core's view, so a core-private TCM reads as that core sees it.
    ReadCoreMemory { core: usize, address: u64, count: usize },
    /// Fills `[address, address + count)` in one core's view with `value`, ending below that core's stack
    /// pointer when it lies inside, so no live frame is overwritten.
    PaintCoreMemory { core: usize, address: u64, count: usize, value: u8 },
    MediaRead { first: SectorAddress, count: SectorCount },
    MediaExportChanges,
    NandRead { first: RowAddress, count: RowCount },
    WatchBegin {
        ranges: Vec<[u64; 2]>, limit: usize,
        #[serde(default)] views: WatchViews,
        #[serde(default)] write_ranges: Vec<[u64; 2]>,
        #[serde(default)] fetch_ranges: Vec<[u64; 2]>,
        #[serde(default)] read_ranges: Vec<[u64; 2]>,
    },
    WatchState,
    WatchEnd,
    PreservationBegin { ranges: Vec<[u64; 2]> },
    PreservationState,
    MediaState,
    Capture { label: String },
    SaveInstallCheckpoint { base: String, manifest_sha256: String, runtime_sha256: String, host: Value,
        #[serde(default)] observation: InstallObservation },
    SnapshotSave { name: SnapshotName },
    SnapshotRestore { name: SnapshotName },
    SnapshotKey { name: SnapshotName, key: PressName },
    /// A `snapshot-key` press from the current guest.
    DisplayKey { key: PressName },
    /// Runs the guest for `instructions` with no input.
    Idle { instructions: GuestInstructions },
    /// Runs the guest for `ticks` board ticks with no input.
    IdleTicks { ticks: BoardTicks },
    LocalUiDrain { ticks: BoardTicks },
    UiState,
    SnapshotDrop { name: SnapshotName },
    /// Switches POWER OFF and runs to the stock terminal; afterwards only reads, `watch-end`,
    /// `nand-export` and `finish` are admitted.
    PowerOff { budget_instructions: u64 },
    /// Switches POWER OFF before the guest's next instruction. From then on a transfer that fails answers `failed`.
    SwitchOff,
    /// The board tick and what stopped the machine, also after its supply ended.
    BoardClock,
    Finish,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
enum RequestKind {
    List,
    NandExport,
    BackupExport,
    Transfer,
    Cable,
    TelevisionIn,
    TelevisionOut,
    Enumerate,
    TraceSites,
    TraceHits,
    TraceResume,
    RenderStackDiagnosticBegin,
    RenderStackDiagnosticReport,
    RenderStackDiagnosticEnd,
    StackObservation,
    ModalObservationBegin,
    ModalObservationResume,
    ModalObservationReport,
    ModalObservationEnd,
    JpegObservationBegin,
    JpegObservationDrain,
    JpegObservationEnd,
    AfOwnershipArm,
    AfOwnershipEnd,
    MachineFingerprint,
    CaptureObservationBegin,
    CaptureObservationHits,
    CaptureObservationAck,
    CaptureObservationResume,
    CaptureObservationState,
    Key,
    ShutterSequence,
    ImageInputFingerprint,
    OutputClock,
    CaptureObservationWindow,
    ReleaseContext,
    ModeDial,
    ReadMemory,
    ReadCoreMemory,
    PaintCoreMemory,
    MediaRead,
    MediaExportChanges,
    NandRead,
    WatchBegin,
    WatchState,
    WatchEnd,
    PreservationBegin,
    PreservationState,
    MediaState,
    Capture,
    SaveInstallCheckpoint,
    SnapshotSave,
    SnapshotRestore,
    SnapshotKey,
    DisplayKey,
    Idle,
    IdleTicks,
    LocalUiDrain,
    UiState,
    SnapshotDrop,
    PowerOff,
    SwitchOff,
    BoardClock,
    Finish,
}

impl Request {
    fn kind(&self) -> RequestKind {
        match self {
            Request::List => RequestKind::List,
            Request::NandExport { .. } => RequestKind::NandExport,
            Request::BackupExport { .. } => RequestKind::BackupExport,
            Request::Transfer(_) => RequestKind::Transfer,
            Request::Cable { .. } => RequestKind::Cable,
            Request::TelevisionIn { .. } => RequestKind::TelevisionIn,
            Request::TelevisionOut => RequestKind::TelevisionOut,
            Request::Enumerate { .. } => RequestKind::Enumerate,
            Request::TraceSites { .. } => RequestKind::TraceSites,
            Request::TraceHits { .. } => RequestKind::TraceHits,
            Request::TraceResume { .. } => RequestKind::TraceResume,
            Request::RenderStackDiagnosticBegin(_) => RequestKind::RenderStackDiagnosticBegin,
            Request::RenderStackDiagnosticReport => RequestKind::RenderStackDiagnosticReport,
            Request::RenderStackDiagnosticEnd => RequestKind::RenderStackDiagnosticEnd,
            Request::StackObservation { .. } => RequestKind::StackObservation,
            Request::ModalObservationBegin(_) => RequestKind::ModalObservationBegin,
            Request::ModalObservationResume => RequestKind::ModalObservationResume,
            Request::ModalObservationReport => RequestKind::ModalObservationReport,
            Request::ModalObservationEnd => RequestKind::ModalObservationEnd,
            Request::JpegObservationBegin(_) => RequestKind::JpegObservationBegin,
            Request::JpegObservationDrain(_) => RequestKind::JpegObservationDrain,
            Request::JpegObservationEnd(_) => RequestKind::JpegObservationEnd,
            Request::AfOwnershipArm => RequestKind::AfOwnershipArm,
            Request::AfOwnershipEnd => RequestKind::AfOwnershipEnd,
            Request::MachineFingerprint => RequestKind::MachineFingerprint,
            Request::CaptureObservationBegin { .. } => RequestKind::CaptureObservationBegin,
            Request::CaptureObservationHits { .. } => RequestKind::CaptureObservationHits,
            Request::CaptureObservationAck { .. } => RequestKind::CaptureObservationAck,
            Request::CaptureObservationResume => RequestKind::CaptureObservationResume,
            Request::CaptureObservationState => RequestKind::CaptureObservationState,
            Request::Key { .. } => RequestKind::Key,
            Request::ShutterSequence => RequestKind::ShutterSequence,
            Request::ImageInputFingerprint { .. } => RequestKind::ImageInputFingerprint,
            Request::OutputClock { .. } => RequestKind::OutputClock,
            Request::CaptureObservationWindow => RequestKind::CaptureObservationWindow,
            Request::ReleaseContext { .. } => RequestKind::ReleaseContext,
            Request::ModeDial { .. } => RequestKind::ModeDial,
            Request::ReadMemory { .. } => RequestKind::ReadMemory,
            Request::ReadCoreMemory { .. } => RequestKind::ReadCoreMemory,
            Request::PaintCoreMemory { .. } => RequestKind::PaintCoreMemory,
            Request::MediaRead { .. } => RequestKind::MediaRead,
            Request::MediaExportChanges => RequestKind::MediaExportChanges,
            Request::NandRead { .. } => RequestKind::NandRead,
            Request::WatchBegin { .. } => RequestKind::WatchBegin,
            Request::WatchState => RequestKind::WatchState,
            Request::WatchEnd => RequestKind::WatchEnd,
            Request::PreservationBegin { .. } => RequestKind::PreservationBegin,
            Request::PreservationState => RequestKind::PreservationState,
            Request::MediaState => RequestKind::MediaState,
            Request::Capture { .. } => RequestKind::Capture,
            Request::SaveInstallCheckpoint { .. } => RequestKind::SaveInstallCheckpoint,
            Request::SnapshotSave { .. } => RequestKind::SnapshotSave,
            Request::SnapshotRestore { .. } => RequestKind::SnapshotRestore,
            Request::SnapshotKey { .. } => RequestKind::SnapshotKey,
            Request::DisplayKey { .. } => RequestKind::DisplayKey,
            Request::Idle { .. } => RequestKind::Idle,
            Request::IdleTicks { .. } => RequestKind::IdleTicks,
            Request::LocalUiDrain { .. } => RequestKind::LocalUiDrain,
            Request::UiState => RequestKind::UiState,
            Request::SnapshotDrop { .. } => RequestKind::SnapshotDrop,
            Request::PowerOff { .. } => RequestKind::PowerOff,
            Request::SwitchOff => RequestKind::SwitchOff,
            Request::BoardClock => RequestKind::BoardClock,
            Request::Finish => RequestKind::Finish,
        }
    }
}

/// Upper bound on one `power-off` run.
const MAX_POWER_OFF: u64 = 4_000_000_000;

/// Host seconds per request kind, and seconds spent waiting for the host's next request.
#[derive(Default, Serialize)]
struct RequestProfile {
    kinds: BTreeMap<RequestKind, KindProfile>,
    host_wait_seconds: f64,
}

#[derive(Default, Serialize)]
struct KindProfile {
    requests: u64,
    seconds: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    #[allow(dead_code)]
    command: StartCommand,
    installed: Option<PathBuf>,
    expected_snapshot_sha256: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum StartCommand {
    Start,
}

struct Server {
    bridge: Ff80,
    attachment: Attachment,
    checkpoint: Value,
    key: BootKey,
    root: PathBuf,
    output: PathBuf,
    sd_card_image: Option<PathBuf>,
    screenshots: Vec<Value>,
    watch: Option<Box<MemoryWatch>>,
    jpeg_observation: Option<JpegObservation>,
    jpeg_observation_tail: Option<JpegObservationBatch>,
    preservation: Option<Box<Preservation>>,
    key_log: Vec<Value>,
    requests: RequestProfile,
    rendezvous: RendezvousInputs,
    pending_capture: Option<PendingCapture>,
    pending_key: Option<PendingKey>,
    capture_evidence_error: Option<String>,
    /// In-memory guest snapshots by client name.
    snapshots: BTreeMap<SnapshotName, (Vec<u8>, fujimod_xm1::trace::calls::Calls)>,
    nand_template: CommittedImage,
    nand_source: NandSourceKind,
    modal_request: Option<Vec<u8>>,
    installed_observation: Option<ObservedInstall>,
    ram_capture: RamCapture,
    presentation_sites: Option<OwnedSites>,
    /// The guest reached the stock POWER OFF terminal.
    powered_off: bool,
    /// The board tick of `switch-off`.
    switched_off: Option<u64>,
    released_hits: Option<ReleasedHits>,
    /// The NAND command watch of an SD RAM image boot, drained after every request; its receipt is
    /// `sd-ram-image.json` beside the session receipt.
    sd_boot: Option<Substitution>,
}

const RELEASED_HITS: &str = "trace-hits-released.jsonl";

/// Trace hits a client acknowledged, one JSON line each in hit order, until the receipt embeds them.
struct ReleasedHits {
    path: PathBuf,
    file: BufWriter<std::fs::File>,
}

impl ReleasedHits {
    fn create(output: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(output).map_err(|error| error.to_string())?;
        let path = output.join(RELEASED_HITS);
        let file = std::fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Self { path, file: BufWriter::new(file) })
    }

    fn append(&mut self, hit: &Hit) -> Result<(), String> {
        serde_json::to_writer(&mut self.file, hit).map_err(|error| error.to_string())?;
        self.file.write_all(b"\n").map_err(|error| error.to_string())
    }

    fn finish(mut self) -> Result<PathBuf, String> {
        self.file.flush().map_err(|error| error.to_string())?;
        Ok(self.path)
    }
}

/// The receipt's `contexts`: the released hits read back from disk, then the retained ones.
struct Contexts<'a> {
    released: Option<&'a Path>,
    retained: &'a [Hit],
}

impl Serialize for Contexts<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{Error, SerializeSeq};
        let mut sequence = serializer.serialize_seq(None)?;
        if let Some(path) = self.released {
            let file = std::fs::File::open(path).map_err(|error| S::Error::custom(format!("{}: {error}", path.display())))?;
            for line in BufReader::new(file).lines() {
                let line = line.map_err(S::Error::custom)?;
                sequence.serialize_element(&serde_json::from_str::<Value>(&line).map_err(S::Error::custom)?)?;
            }
        }
        for hit in self.retained {
            sequence.serialize_element(&serde_json::to_value(hit).map_err(S::Error::custom)?)?;
        }
        sequence.end()
    }
}

/// A receipt whose `contexts` entry is written from `Contexts`.
struct SessionReceipt<'a> {
    fields: &'a serde_json::Map<String, Value>,
    contexts: Contexts<'a>,
}

impl Serialize for SessionReceipt<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.fields.len()))?;
        for (key, value) in self.fields {
            if key == "contexts" { map.serialize_entry(key, &self.contexts)?; } else { map.serialize_entry(key, value)?; }
        }
        map.end()
    }
}

/// About 120 MB per held snapshot of the X-M1 run document.
const SNAPSHOT_LIMIT: usize = 24;

/// A display wait's poll and its cap, in board ticks: 90 ms and 2,720 ms, the board time of their 2M- and
/// 60M-instruction forms at the 22,040 instructions per millisecond above, to 10 ms.
const DISPLAY_STEP: u64 = 90 * TICKS_PER_MS;
const DISPLAY_WAIT: u64 = 2_720 * TICKS_PER_MS;
/// The store entry the render pair arms as `render-osd-buffer`; its callers hand off the stage-0 buffers.
const PUBLICATION_SITE: u32 = 0x006d_76ec;

fn hex_word(text: &str) -> Option<u32> { u32::from_str_radix(text.trim_start_matches("0x"), 16).ok() }

/// A stage-0 hand-off from a stock caller or, with the render-frame package's sites, from its owned hand-off.
fn eligible_publication(hit: &Hit, owned: Option<OwnedPublication>) -> bool {
    hit.site == "render-osd-buffer"
        && hex_word(&hit.lr).is_some_and(|caller| matches!(caller, 0x006d_7b3c | 0x006d_7c24 | 0x006d_7d10)
            || owned.is_some_and(|owned| caller == owned.hand_off_return))
}

/// The front-byte store at `0x006d7d44` or, with the render-frame package's sites, its owned front store.
fn front_increment(hit: &Hit, owned: Option<OwnedPublication>) -> bool {
    hit.site == "render-osd-increment"
        || owned.is_some_and(|owned| hex_word(&hit.address) == Some(owned.front_store))
}

fn publication_pair(hits: &[Hit], start: usize, after: u64, owned: Option<OwnedPublication>) -> Option<(&Hit, &Hit)> {
    let hits = hits.get(start..)?;
    let buffer = hits.iter().find(|hit| eligible_publication(hit, owned) && hit.instructions > after)?;
    let increment = hits.iter().find(|hit| front_increment(hit, owned) && hit.instructions >= buffer.instructions)?;
    Some((buffer, increment))
}

/// A client-chosen snapshot name: 1..=64 lowercase ASCII letters, digits or '-'.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
struct SnapshotName(String);

impl TryFrom<String> for SnapshotName {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        if (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            Ok(Self(name))
        } else {
            Err("snapshot name must be 1..64 lowercase ASCII letters, digits or '-'".into())
        }
    }
}

impl From<SnapshotName> for String {
    fn from(name: SnapshotName) -> Self {
        name.0
    }
}

/// A physical press as named on the wire, parsed once.

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum NandSourceKind { InitialSeeded, FullCommitted }

#[derive(Deserialize)]
#[serde(transparent)]
struct NandArtifactLabel(SnapshotName);

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum NandExportRefusal { Busy, Mutation, Unsupported }

#[derive(Serialize)]
struct NandBoundary { instructions: u64, clock: Value }

#[derive(Serialize)]
struct NandArtifact { path: PathBuf, sha256: String, bytes: usize }

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum NandExport {
    Exported {
        artifact: NandArtifact, medium: NodeName, source_kind: NandSourceKind,
        base: Value, inputs: Value, boundary: NandBoundary, after: NandBoundary,
        fingerprint: Value, format: &'static str, geometry: Value,
    },
    Refused { reason: NandExportRefusal },
}

#[derive(Clone, Deserialize)]
#[serde(try_from = "String")]
struct PressName {
    name: String,
    press: Press,
}

impl TryFrom<String> for PressName {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        let press = Press::parse(&name)?;
        Ok(Self { name, press })
    }
}

fn parse_address(text: &str) -> Result<u32, String> {
    text.strip_prefix("0x")
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or_else(|| format!("invalid trace site address {text}"))
}

fn default_pulse(key: Press) -> KeyPulse {
    match key {
        Press::Key(key) => key_pulse(key),
        Press::Dial(DialTurn::Left | DialTurn::Right) => DIAL_PULSE,
        Press::Shutter(_) | Press::Play => GPIO_PULSE,
        Press::Fn => KeyPulse { hold: SCANNED_HOLD, release: GPIO_PULSE.release },
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(transparent)]
struct GuestInstructions(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
struct BoardTicks(u64);

const CAPTURE_OBSERVATION_WINDOW: BoardTicks = BoardTicks(MODE_DIAL_SETTLE);

#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct DeviceTicks(u64);

#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct PendingPhaseFlags(u32);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(transparent)]
struct ImageInputRegister(u32);

struct ImageInputRegisters([ImageInputRegister; 256]);

impl Serialize for ImageInputRegisters {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(serializer)
    }
}

#[derive(Serialize)]
#[serde(tag = "status", content = "value", rename_all = "kebab-case")]
enum InspectedField<T> {
    Present(T),
    Absent,
    Unsupported,
}

fn inspected_field<T: serde::de::DeserializeOwned>(state: &Value, name: &str) -> InspectedField<T> {
    match state.get(name) {
        None => InspectedField::Absent,
        Some(value) => match T::deserialize(value) {
            Ok(value) => InspectedField::Present(value),
            Err(_) => InspectedField::Unsupported,
        },
    }
}

fn inspected_registers(state: &Value) -> InspectedField<ImageInputRegisters> {
    let Some(value) = state.get("r") else {
        return InspectedField::Absent;
    };
    let Some(words) = value.as_array().filter(|words| words.len() == 256) else {
        return InspectedField::Unsupported;
    };
    let mut registers = [ImageInputRegister(0); 256];
    for (register, word) in registers.iter_mut().zip(words) {
        let Ok(value) = ImageInputRegister::deserialize(word) else {
            return InspectedField::Unsupported;
        };
        *register = value;
    }
    InspectedField::Present(ImageInputRegisters(registers))
}

#[derive(Serialize)]
struct ImageInputTimingState {
    phase_due: InspectedField<[Option<DeviceTicks>; 2]>,
    phase_pending: InspectedField<[PendingPhaseFlags; 2]>,
    phase_period: InspectedField<DeviceTicks>,
    sensor_due: InspectedField<Option<DeviceTicks>>,
    r: InspectedField<ImageInputRegisters>,
    capture_ack: InspectedField<bool>,
    capture_irq_sent: InspectedField<bool>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum ImageInputTiming {
    Available { state: ImageInputTimingState },
    Absent,
    Unsupported { reason: String },
}

fn image_input_timing(machine: &Machine) -> ImageInputTiming {
    let Ok(node) = machine.session.node("image_input") else {
        return ImageInputTiming::Absent;
    };
    let fingerprint = match machine.session.board.inspect_device::<ImageInput, _>(
        node,
        |device| device.fingerprint(),
    ) {
        Ok(fingerprint) => fingerprint,
        Err(reason) => return ImageInputTiming::Unsupported { reason },
    };
    let Some(state) = fingerprint.get("state") else {
        return ImageInputTiming::Absent;
    };
    if !state.is_object() {
        return ImageInputTiming::Unsupported { reason: "image-input fingerprint state is not an object".into() };
    }
    ImageInputTiming::Available {
        state: ImageInputTimingState {
            phase_due: inspected_field(state, "phase_due"),
            phase_pending: inspected_field(state, "phase_pending"),
            phase_period: inspected_field(state, "phase_period"),
            sensor_due: inspected_field(state, "sensor_due"),
            r: inspected_registers(state),
            capture_ack: inspected_field(state, "capture_ack"),
            capture_irq_sent: inspected_field(state, "capture_irq_sent"),
        },
    }
}

#[derive(Serialize)]
struct CaptureObservationState {
    snapshot: Option<CaptureSnapshot>,
    timing: ImageInputTiming,
}

fn capture_observation_state(machine: &Machine) -> Result<CaptureObservationState, String> {
    Ok(CaptureObservationState {
        snapshot: machine.traces.capture_snapshot(&machine.session)?,
        timing: image_input_timing(machine),
    })
}

#[derive(Serialize)]
struct ShutterPhaseObservation {
    position: PhysicalShutterPosition,
    started: GuestInstructions,
    finished: GuestInstructions,
    started_tick: BoardTicks,
    finished_tick: BoardTicks,
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<CaptureObservationState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<CaptureObservationState>,
}

impl ShutterPhaseObservation {
    fn new(position: PhysicalShutterPosition, started: Spent, finished: Spent,
        before: Option<CaptureObservationState>, after: Option<CaptureObservationState>) -> Self {
        Self {
            position, started: GuestInstructions(started.instructions), finished: GuestInstructions(finished.instructions),
            started_tick: BoardTicks(started.ticks), finished_tick: BoardTicks(finished.ticks), before, after,
        }
    }
}

fn shutter_phase(
    bridge: &mut Ff80,
    position: PhysicalShutterPosition,
    duration: BoardTicks,
) -> Result<ShutterPhaseObservation, String> {
    let started = bridge.machine.progress();
    let observing = bridge.machine.traces.capture_observation_active();
    let before = observing.then(|| capture_observation_state(&bridge.machine)).transpose()?;
    bridge.machine.set_shutter_position(position)?;
    bridge.advance_ticks(duration.0)?;
    let finished = bridge.machine.progress();
    let after = observing.then(|| capture_observation_state(&bridge.machine)).transpose()?;
    Ok(ShutterPhaseObservation::new(position, started, finished, before, after))
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum CaptureOperation {
    ShutterSequence,
    Window,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum CaptureProgressState {
    Completed,
    DrainRequired,
    TracePaused,
}

#[derive(Clone, Copy)]
enum ShutterPhaseIndex {
    HalfLead,
    Full,
    HalfRelease,
    Released,
}

impl Serialize for ShutterPhaseIndex {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(match self {
            Self::HalfLead => 0, Self::Full => 1, Self::HalfRelease => 2, Self::Released => 3,
        })
    }
}

impl ShutterPhaseIndex {
    fn position(self) -> PhysicalShutterPosition {
        match self {
            Self::HalfLead | Self::HalfRelease => PhysicalShutterPosition::Half,
            Self::Full => PhysicalShutterPosition::Full,
            Self::Released => PhysicalShutterPosition::Released,
        }
    }

    fn duration(self) -> BoardTicks {
        BoardTicks(match self {
            Self::HalfLead | Self::Full => SHUTTER_HOLD,
            Self::HalfRelease | Self::Released => SHUTTER_RELEASE,
        })
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::HalfLead => Some(Self::Full),
            Self::Full => Some(Self::HalfRelease),
            Self::HalfRelease => Some(Self::Released),
            Self::Released => None,
        }
    }
}

struct PendingShutterPhase {
    index: ShutterPhaseIndex,
    started: Spent,
    before: CaptureObservationState,
}

struct PendingCapture {
    operation: CaptureOperation,
    /// The board tick the operation, or its current phase, ends at.
    endpoint: BoardTicks,
    phases: Vec<ShutterPhaseObservation>,
    current: Option<PendingShutterPhase>,
}

struct PendingKey {
    continuation: fujimod_xm1::render::PendingSettle,
    name: String,
    started: Instant,
    before: u64,
}

#[derive(Serialize)]
struct CaptureProgress<'a> {
    state: CaptureProgressState,
    operation: CaptureOperation,
    instructions: GuestInstructions,
    tick: BoardTicks,
    intended_endpoint_tick: BoardTicks,
    #[serde(skip_serializing_if = "Option::is_none")]
    pause_id: Option<PauseId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_phase: Option<ShutterPhaseIndex>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<PhysicalShutterPosition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phases: Option<&'a [ShutterPhaseObservation]>,
}

impl Server {
    fn begin_jpeg_observation(&mut self) -> Result<(), String> {
        if self.sd_boot.is_some() {
            return Err("the SD RAM image boot's NAND command watch holds the transaction watch".into());
        }
        if self.jpeg_observation.is_some() {
            return Err("a JPEG observation is already armed".into());
        }
        self.bridge.machine.session.board.transaction_watch_begin(
            vec![(JPEG_OBSERVATION_RANGE[0], JPEG_OBSERVATION_RANGE[1])],
            JPEG_OBSERVATION_LIMIT,
        )?;
        self.jpeg_observation = Some(JpegObservation);
        Ok(())
    }

    fn end_jpeg_observation(&mut self) -> Result<JpegObservationBatch, String> {
        if self.jpeg_observation.is_none() {
            return Err("JPEG observation requires an armed observer".into());
        }
        let batch = self.bridge.machine.session.board.transaction_watch_end()?;
        self.jpeg_observation = None;
        Ok(JpegObservationBatch { active: false, batch })
    }

    /// The backup companion's registers and the counter its clock reads now, written as `backup-LABEL.json` in the
    /// shape a run document's register endpoint takes.
    fn export_backup(&self, label: NandArtifactLabel) -> Result<Value, String> {
        if self.pending_capture.is_some() || self.bridge.rendezvous_active() {
            return Err("backup export requires a guest with no capture or rendezvous in flight".into());
        }
        let machine = &self.bridge.machine;
        let now = machine.session.board.now();
        let backup = crate::bridge::companion_backup(machine)?;
        let export = json!({"node": crate::bridge::BACKUP_NODE, "registers": backup.registers,
            "clock": {"registers": backup.clock.registers, "seconds": backup.clock.seconds_at(now)},
            "board_ticks": now, "instructions": machine.instructions(), "inputs": self.key.inputs});
        let bytes = serde_json::to_vec(&export).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.output).map_err(|e| e.to_string())?;
        let path = self.output.join(format!("backup-{}.json", label.0.0));
        write(&path, &bytes)?;
        Ok(json!({"path": path, "sha256": sha256(&bytes), "backup": export}))
    }

    fn export_nand(&self, label: NandArtifactLabel) -> Result<Value, String> {
        let refused = |reason| serde_json::to_value(NandExport::Refused { reason }).map_err(|e| e.to_string());
        if self.pending_capture.is_some() || self.bridge.rendezvous_active() {
            return refused(NandExportRefusal::Mutation);
        }
        let machine = &self.bridge.machine;
        let medium = &machine.document.nand;
        let state = machine.session.nand_state(&medium.0)?;
        match state.get("busy").and_then(Value::as_bool) {
            Some(true) => return refused(NandExportRefusal::Busy),
            None => return refused(NandExportRefusal::Unsupported),
            Some(false) => (),
        }
        let boundary = NandBoundary { instructions: machine.instructions(), clock: machine.session.board.state()["timeline"].clone() };
        let nand = machine.session.nand_medium(&medium.0)?;
        let fingerprint = nand.fingerprint();
        let bytes = self.nand_template.export(&nand)?;
        let after = NandBoundary { instructions: machine.instructions(), clock: machine.session.board.state()["timeline"].clone() };
        if after.instructions != boundary.instructions || after.clock != boundary.clock
            || machine.session.nand_state(&medium.0)? != state
            || machine.session.nand_medium(&medium.0)?.fingerprint() != fingerprint {
            return refused(NandExportRefusal::Mutation);
        }
        std::fs::create_dir_all(&self.output).map_err(|e| e.to_string())?;
        let path = self.output.join(format!("nand-{}.nand.gz", label.0.0));
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temporary = self.output.join(format!(".nand-{}-{}-{serial}.partial", label.0.0, std::process::id()));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|e| format!("{}: {e}", temporary.display()))?;
        let published = file.write_all(&bytes).and_then(|()| file.sync_all()).and_then(|()| std::fs::hard_link(&temporary, &path));
        drop(file);
        let cleanup = std::fs::remove_file(&temporary);
        published.map_err(|e| format!("{}: {e}", path.display()))?;
        cleanup.map_err(|e| format!("{}: {e}", temporary.display()))?;
        serde_json::to_value(NandExport::Exported {
            artifact: NandArtifact { path, sha256: sha256(&bytes), bytes: bytes.len() },
            medium: medium.clone(), source_kind: self.nand_source,
            base: self.nand_template.base_identity(), inputs: self.key.inputs.clone(), boundary, after, fingerprint,
            format: "type1-nand-committed-image",
            geometry: json!({"blocks":1024,"pages_per_block":64,"page_bytes":2048,"spare_bytes":512}),
        }).map_err(|e| e.to_string())
    }

    fn start_capture_operation(&mut self, operation: CaptureOperation) -> Result<Value, String> {
        self.bridge.machine.require_running()?;
        if !self.bridge.machine.traces.capture_observation_active() && !self.bridge.machine.traces.pauses_active() {
            return Err("capture progress requires an active observation or trace pause".into());
        }
        if self.pending_capture.is_some() || self.bridge.machine.traces.capture_page_outstanding() {
            return Err("capture operation requires no pending continuation or published page".into());
        }
        let pending = match operation {
            CaptureOperation::Window => PendingCapture {
                operation,
                endpoint: BoardTicks(self.bridge.machine.session.board.now().checked_add(CAPTURE_OBSERVATION_WINDOW.0)
                    .ok_or("capture tick endpoint exceeds 64 bits")?),
                phases: Vec::new(), current: None,
            },
            CaptureOperation::ShutterSequence => self.start_capture_phase(ShutterPhaseIndex::HalfLead, Vec::with_capacity(4))?,
        };
        self.continue_capture(pending)
    }

    fn start_capture_phase(&mut self, index: ShutterPhaseIndex, phases: Vec<ShutterPhaseObservation>) -> Result<PendingCapture, String> {
        let started = self.bridge.machine.progress();
        let endpoint = BoardTicks(started.ticks.checked_add(index.duration().0)
            .ok_or("capture tick endpoint exceeds 64 bits")?);
        let before = capture_observation_state(&self.bridge.machine)?;
        self.bridge.machine.set_shutter_position(index.position())?;
        Ok(PendingCapture {
            operation: CaptureOperation::ShutterSequence, endpoint, phases,
            current: Some(PendingShutterPhase { index, started, before }),
        })
    }

    fn continue_capture(&mut self, mut pending: PendingCapture) -> Result<Value, String> {
        loop {
            let outcome = match self.bridge.advance_to_tick(pending.endpoint.0) {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.pending_capture = Some(pending);
                    return Err(error);
                }
            };
            let drained = outcome == RunOutcome::DrainRequired;
            let paused = self.bridge.machine.traces.paused;
            if !drained && !paused {
                if let Some(current) = pending.current.take() {
                    let finished = self.bridge.machine.progress();
                    let after = capture_observation_state(&self.bridge.machine)?;
                    pending.phases.push(ShutterPhaseObservation::new(current.index.position(), current.started, finished,
                        Some(current.before), Some(after)));
                    if let Some(next) = current.index.next() {
                        pending = self.start_capture_phase(next, pending.phases)?;
                        continue;
                    }
                }
            }
            let progress = CaptureProgress {
                state: if paused { CaptureProgressState::TracePaused } else if drained { CaptureProgressState::DrainRequired } else { CaptureProgressState::Completed },
                operation: pending.operation,
                instructions: GuestInstructions(self.bridge.machine.instructions()),
                tick: BoardTicks(self.bridge.machine.session.board.now()),
                intended_endpoint_tick: pending.endpoint,
                pause_id: self.bridge.machine.traces.pause_id(),
                current_phase: pending.current.as_ref().map(|phase| phase.index),
                position: pending.current.as_ref().map(|phase| phase.index.position()),
                phases: matches!(pending.operation, CaptureOperation::ShutterSequence).then_some(pending.phases.as_slice()),
            };
            let response = serde_json::to_value(progress).map_err(|error| format!("capture progress: {error}"))?;
            if drained || paused {
                self.pending_capture = Some(pending);
            }
            return Ok(response);
        }
    }

    fn continue_key(&mut self, mut pending: PendingKey) -> Result<Value, String> {
        let result = match self.bridge.pending_settled_key(&mut pending.continuation) {
            Ok(result) => result,
            Err(error) => {
                self.pending_key = Some(pending);
                return Err(error);
            }
        };
        match result {
            Some(settle) => {
                self.key_log.push(json!({"key": pending.name, "seconds": pending.started.elapsed().as_secs_f64(),
                    "instructions": self.bridge.machine.instructions() - pending.before, "settle": settle}));
                Ok(json!({"menu": menu_value(self.bridge.machine.menu()?), "settle": settle}))
            }
            None => {
                self.pending_key = Some(pending);
                Ok(json!({"state": "trace-paused", "operation": "key",
                    "instructions": self.bridge.machine.instructions(), "pause_id": self.bridge.machine.traces.pause_id()}))
            }
        }
    }

    fn collect_capture_tail(&mut self) {
        let result = (|| {
            let machine = &mut self.bridge.machine;
            if machine.traces.capture_observation_active() && !machine.traces.capture_page_outstanding() {
                let instructions = InstructionCount::from_board(&machine.session)?;
                machine.traces.collect(&machine.session, instructions)?;
            }
            Ok::<(), String>(())
        })();
        if let Err(error) = result {
            self.capture_evidence_error.get_or_insert(error);
        }
    }


    fn arm_sites(&mut self, requested: &BTreeMap<u32, String>, task: Option<TaskCapture>) -> Result<usize, String> {
        let mut sites: BTreeMap<u32, String> =
            FIXED_SITES.iter().map(|(address, label)| (*address, (*label).to_owned())).collect();
        sites.extend(requested.iter().map(|(address, label)| (*address, label.clone())));
        let count = sites.len();
        let machine = &mut self.bridge.machine;
        sites.extend(machine.traces.sites.iter().filter(|(_, label)| label.as_str() == "call-return")
            .map(|(address, label)| (*address, label.clone())));
        match task {
            Some(task) => machine.traces.arm_with_task_capture(&machine.session, sites, task)?,
            None => machine.traces.arm(&machine.session, sites)?,
        }
        machine.traces.stop_labels = [RENDEZVOUS_LOCKED.to_owned()].into();
        Ok(count)
    }

    /// Returns the replaced terminal stop. The guard's recorded refusal survives until reset.
    fn restore_snapshot(&mut self, name: &SnapshotName) -> Result<Option<String>, String> {
        let (bytes, calls) = self.snapshots.get(name).ok_or_else(|| format!("snapshot {} is not held", name.0))?;
        let machine = &mut self.bridge.machine;
        let snapshot = machine.session.import_snapshot(bytes)?;
        machine.disarm()?;
        machine.session.restore(&snapshot)?;
        if let Some(collector) = &mut machine.render_provenance { collector.refuse_coverage(); }
        machine.traces.calls = calls.clone();
        for address in machine.traces.calls.return_sites() {
            machine.traces.sites.entry(address).or_insert_with(|| "call-return".into());
        }
        let cleared = machine.failure.take();
        if cleared.is_some() {
            machine.guard = Default::default();
        }
        machine.rearm()?;
        Ok(cleared)
    }

    /// One display poll: `DISPLAY_STEP` of board time, failing on a guarded presentation failure.
    fn display_step(&mut self) -> Result<(), String> {
        if self.bridge.advance_ticks(DISPLAY_STEP)? != RunOutcome::Completed {
            return Err("a capture drain or trace pause stopped the display wait".into());
        }
        self.bridge.machine.require_running()?;
        self.bridge.machine.require_presentations()
    }

    /// Waits up to `DISPLAY_WAIT` board ticks; returns the instructions it ran.
    fn await_display_plane(&mut self, completion: DisplayCompletion) -> Result<(u64, Option<fujimod_xm1::presentation::Acknowledgement>), String> {
        let start = self.bridge.machine.progress();
        let mut target = None;
        loop {
            let ran = self.bridge.machine.instructions() - start.instructions;
            let available = self.bridge.machine.presents_display_plane()?;
            match completion {
                DisplayCompletion::AvailablePlane if available => return Ok((ran, None)),
                DisplayCompletion::AcknowledgedFrame => {
                    if target.is_none() && available { target = self.bridge.machine.select_presentation_target()?; }
                    if let Some(token) = target {
                        if let Some(acknowledgement) = self.bridge.machine.presentation_acknowledgement(token)? {
                            if available { return Ok((ran, Some(acknowledgement))); }
                        }
                    }
                }
                DisplayCompletion::AvailablePlane => {}
            }
            let waited = self.bridge.machine.session.board.now() - start.ticks;
            if waited >= DISPLAY_WAIT {
                return Err(format!("no acknowledged display plane after {waited} board ticks"));
            }
            self.display_step()?;
        }
    }

    /// Whether a display key awaits a stage-0 publication. With the render-frame package's sites the trajectory
    /// must arm both `render-osd-buffer` and the owned front store, or neither.
    fn publication_armed(&self) -> Result<bool, String> {
        let sites = &self.bridge.machine.traces.sites;
        let buffer = sites.get(&PUBLICATION_SITE).is_some_and(|label| label == "render-osd-buffer");
        let Some(owned) = self.presentation_sites.map(OwnedSites::publication) else { return Ok(buffer) };
        match (buffer, sites.contains_key(&owned.front_store)) {
            (armed, front) if armed == front => Ok(armed),
            _ => Err("an owned render-frame trajectory must arm both render-osd-buffer and the owned front store".into()),
        }
    }

    /// Refuses an owned publication site whose instruction differs from the word the package declared.
    fn check_owned_publication_words(&mut self, owned: OwnedPublication) -> Result<(), String> {
        for (pc, expected) in [(owned.hand_off_return, OWNED_HAND_OFF_RETURN), (owned.front_store, OWNED_FRONT_STORE)] {
            let mut word = [0; 4];
            self.bridge.machine.session.board.read_physical(u64::from(pc), &mut word)?;
            if u32::from_le_bytes(word) != expected {
                return Err(format!("owned publication site {pc:#010x} differs from its render-frame instruction"));
            }
        }
        Ok(())
    }

    /// Waits up to `budget` board ticks for a committed publication after instruction `after`.
    fn await_publication(&mut self, start: usize, after: u64, budget: u64)
        -> Result<(Hit, Hit, fujimod_xm1::presentation::Acknowledgement), String> {
        let owned = self.presentation_sites.map(OwnedSites::publication);
        let began = self.bridge.machine.session.board.now();
        let expired = |server: &Self| {
            let waited = server.bridge.machine.session.board.now() - began;
            (waited >= budget).then(|| format!("no committed render-osd-buffer publication after presented frame within {waited} board ticks"))
        };
        loop {
            let found = publication_pair(&self.bridge.machine.traces.hits, start, after, owned)
                .map(|(buffer, increment)| (buffer.clone(), increment.clone(), increment.instructions));
            if let Some(owned) = owned.filter(|_| found.is_some()) { self.check_owned_publication_words(owned)?; }
            if let Some((buffer, increment, commit)) = found {
                while self.bridge.machine.instructions() <= commit {
                    if let Some(error) = expired(self) { return Err(error); }
                    self.display_step()?;
                }
                let (_, acknowledgement) = self.await_display_plane(DisplayCompletion::AcknowledgedFrame)?;
                let acknowledgement = acknowledgement.ok_or("publication invocation lacks a presented acknowledgement")?;
                return Ok((buffer, increment, acknowledgement));
            }
            if let Some(error) = expired(self) { return Err(error); }
            self.display_step()?;
        }
    }

    /// Presses `key` and waits for its display; a failed press is returned as the response's `failure`, while a tracked
    /// presentation that fails at any point, the key's release and settle included, fails the request.
    fn display_press(&mut self, key: &PressName, snapshot: Option<&SnapshotName>, completion: DisplayCompletion) -> Result<Value, String> {
        self.bridge.machine.guard_presentations();
        let result = self.guarded_display_press(key, snapshot, completion);
        self.bridge.machine.end_presentation_guard();
        result
    }

    fn guarded_display_press(&mut self, key: &PressName, snapshot: Option<&SnapshotName>, completion: DisplayCompletion) -> Result<Value, String> {
        let started = Instant::now();
        let before = self.bridge.machine.instructions();
        let publication_start = self.bridge.machine.traces.hits.len();
        let publication_armed = matches!(completion, DisplayCompletion::AcknowledgedFrame) && self.publication_armed()?;
        let pressed = self.bridge.settled_key(key.press, default_pulse(key.press), DEFAULT_SETTLE)
            .and_then(|settle| self.bridge.machine.require_running().map(|()| settle))
            .and_then(|settle| self.await_display_plane(completion).map(|(waited, acknowledgement)| (settle, waited, acknowledgement)));
        let fail = |server: &mut Self, settle: Value, display_wait: Value, presentation: Value, error: String| -> Result<Value, String> {
            let instructions = server.bridge.machine.instructions() - before;
            server.key_log.push(json!({"key": key.name, "snapshot": snapshot, "seconds": started.elapsed().as_secs_f64(),
                "instructions": instructions, "settle": settle, "display_wait_instructions": display_wait,
                "presentation": presentation, "publication": Value::Null, "failure": error}));
            Err(error)
        };
        let (settle, display_wait, presentation, menu, failure, publication) = match pressed {
            Ok((settle, waited, acknowledgement)) => {
                let publication = if publication_armed {
                    match self.await_publication(publication_start, self.bridge.machine.instructions(), DISPLAY_WAIT) {
                        Ok((buffer, increment, acknowledgement)) => json!({
                            "buffer": {"site": buffer.site, "instructions": buffer.instructions, "core": buffer.core, "lr": buffer.lr},
                            "increment": {"site": increment.site, "instructions": increment.instructions, "core": increment.core, "lr": increment.lr},
                            "acknowledgement": acknowledgement}),
                        Err(error) => return fail(self, json!(settle), json!(waited), json!(acknowledgement), error),
                    }
                } else { Value::Null };
                if let Err(error) = self.bridge.machine.require_presentations() {
                    return fail(self, json!(settle), json!(waited), json!(acknowledgement), error);
                }
                (json!(settle), json!(waited), json!(acknowledgement), menu_value(self.bridge.machine.menu()?), Value::Null, publication)
            }
            Err(failure) => {
                if let Err(error) = self.bridge.machine.require_presentations() {
                    let acknowledged = json!(self.bridge.machine.acknowledged_presentation());
                    return fail(self, Value::Null, Value::Null, acknowledged, error);
                }
                (Value::Null, Value::Null, Value::Null, Value::Null, json!(failure), Value::Null)
            }
        };
        let instructions = self.bridge.machine.instructions() - before;
        self.key_log.push(json!({"key": key.name, "snapshot": snapshot, "seconds": started.elapsed().as_secs_f64(),
            "instructions": instructions, "settle": settle, "display_wait_instructions": display_wait, "presentation": presentation,
            "publication": publication, "failure": failure}));
        Ok(json!({"snapshot": snapshot, "key": key.name, "menu": menu, "settle": settle, "instructions": instructions,
            "display_wait_instructions": display_wait, "presentation": presentation, "publication": publication, "failure": failure}))
    }

    fn admit_request(&self, request: &Request) -> Result<(), String> {
        if self.installed_observation.is_some() && !matches!(request,
            Request::List | Request::ReadMemory { .. } | Request::TraceSites { .. }
            | Request::TraceHits { .. } | Request::ModalObservationResume | Request::Finish) {
            return Err("installed observation must resume before guest execution or mutation".into());
        }
        let tail_request = matches!(&request, Request::CaptureObservationHits { .. } | Request::CaptureObservationAck { .. }
            | Request::CaptureObservationState | Request::WatchState | Request::MediaExportChanges | Request::Finish
            | Request::ModalObservationReport | Request::ModalObservationEnd | Request::AfOwnershipEnd | Request::MachineFingerprint
            | Request::RenderStackDiagnosticReport | Request::RenderStackDiagnosticEnd | Request::StackObservation { .. }
            | Request::BoardClock);
        let tail_request = tail_request || matches!(request, Request::JpegObservationEnd(_));
        let recovers = matches!(&request, Request::TraceHits { .. } | Request::SnapshotRestore { .. }
            | Request::SnapshotKey { .. } | Request::SnapshotDrop { .. })
            || matches!(&request, Request::Transfer(_)) && self.supply_ended()?;
        if self.bridge.machine.failure.is_some() && !tail_request && !recovers {
            return Err(self.bridge.machine.failure.as_ref().ok_or("terminal failure disappeared")?.clone());
        }
        let read_only = tail_request || matches!(&request, Request::List | Request::TraceHits { .. }
            | Request::ImageInputFingerprint { .. } | Request::ReadMemory { .. } | Request::ReadCoreMemory { .. } | Request::MediaRead { .. } | Request::NandRead { .. }
            | Request::WatchState | Request::PreservationState | Request::MediaState | Request::NandExport { .. }
            | Request::BackupExport { .. } | Request::UiState);
        let read_only = read_only || matches!(request, Request::JpegObservationBegin(_) | Request::JpegObservationDrain(_));
        if (self.pending_key.is_some() || self.bridge.machine.traces.paused) && !read_only
            && !matches!(request, Request::TraceResume { .. }) {
            return Err("trace continuation must resume before mutation".into());
        }
        if self.powered_off && !read_only && !matches!(request, Request::WatchEnd) {
            return Err("the guest is at the stock POWER OFF terminal; only reads, watch-end, nand-export, backup-export and finish remain".into());
        }
        if self.bridge.machine.traces.pauses_active() && !read_only
            && !matches!(request, Request::TraceSites { .. } | Request::TraceResume { .. } | Request::Key { .. }
                | Request::CaptureObservationWindow) {
            return Err("active trace pauses admit only key/window continuation operations".into());
        }
        if !read_only {
            if let Some(failure) = self.bridge.machine.traces.modal_observation_report().failure {
                return Err(failure.to_owned());
            }
        }
        if (self.pending_capture.is_some() || self.bridge.machine.traces.capture_page_outstanding())
            && !read_only && !matches!(&request, Request::CaptureObservationResume | Request::TraceResume { .. }) {
            return Err("capture continuation must be drained and resumed before mutation".into());
        }
        if self.bridge.machine.traces.capture_observation_active() && !read_only
            && !matches!(&request, Request::ShutterSequence | Request::CaptureObservationWindow
                | Request::CaptureObservationResume | Request::Capture { .. }) {
            return Err("active capture refuses this mutating request".into());
        }
        if self.bridge.machine.traces.modal_observation_active()
            && matches!(&request, Request::SaveInstallCheckpoint { observation: InstallObservation::Unobserved, .. }) {
            return Err("active modal observation refuses checkpoint replacement".into());
        }
        if self.jpeg_observation.is_some()
            && matches!(request, Request::SaveInstallCheckpoint { .. } | Request::SnapshotSave { .. }
                | Request::SnapshotRestore { .. } | Request::SnapshotKey { .. } | Request::Finish) {
            return Err("active JPEG observation must end before checkpoint replacement or finish".into());
        }
        if matches!(&request, Request::SaveInstallCheckpoint { .. } | Request::SnapshotSave { .. } | Request::SnapshotRestore { .. } | Request::SnapshotKey { .. })
            && self.bridge.machine.render_stack_diagnostic.as_ref().is_some_and(|collector| !collector.finished()) {
            return Err("unfinished render stack diagnostic refuses checkpoint replacement".into());
        }
        if matches!(&request, Request::SnapshotSave { .. } | Request::SnapshotRestore { .. } | Request::SnapshotKey { .. })
            && self.bridge.machine.stack_observation.is_some() {
            return Err("a stack observation refuses snapshot save and restore".into());
        }
        if matches!(&request, Request::SnapshotSave { .. } | Request::SnapshotRestore { .. } | Request::SnapshotKey { .. }) {
            let traces = &self.bridge.machine.traces;
            if self.watch.is_some() || self.preservation.is_some() || traces.modal_observation_active()
                || traces.capture_observation_active() || self.bridge.rendezvous_active() {
                return Err("snapshot save and restore require no armed watch, preservation, capture, modal or rendezvous observation".into());
            }
        }
        Ok(())
    }

    /// Whether the machine stopped because the guest let go of the power hold after `switch-off`.
    fn supply_ended(&self) -> Result<bool, String> {
        if self.switched_off.is_none() || self.bridge.machine.failure.is_none() { return Ok(false); }
        let due = fujimod_xm1::power_hold::HoldState::read(&self.bridge.machine)?.power_off_due;
        Ok(due.is_some_and(|due| due.0 <= self.bridge.machine.session.board.now()))
    }

    fn handle(&mut self, request: Request) -> Result<Option<Value>, String> {
        self.admit_request(&request)?;
        Ok(Some(match request {
            Request::JpegObservationBegin(_) => {
                self.begin_jpeg_observation()?;
                json!({"armed": true, "range": JPEG_OBSERVATION_RANGE, "limit": JPEG_OBSERVATION_LIMIT})
            }
            Request::JpegObservationDrain(_) => {
                let mut batch = self.end_jpeg_observation()?;
                if let Err(error) = self.begin_jpeg_observation() {
                    self.jpeg_observation_tail = Some(batch);
                    return Err(error);
                }
                batch.active = true;
                serde_json::to_value(batch).map_err(|error| error.to_string())?
            }
            Request::JpegObservationEnd(_) => serde_json::to_value(self.end_jpeg_observation()?)
                .map_err(|error| error.to_string())?,
            Request::NandExport { label } => self.export_nand(label)?,
            Request::BackupExport { label } => self.export_backup(label)?,
            Request::PowerOff { budget_instructions } => {
                if !(1..=MAX_POWER_OFF).contains(&budget_instructions) {
                    return Err(format!("power-off budget must be 1..{MAX_POWER_OFF} instructions"));
                }
                let off = self.bridge.power_off(budget_instructions)?;
                self.powered_off = true;
                serde_json::to_value(off).map_err(|error| error.to_string())?
            }
            Request::List => {
                let c = &self.attachment.configuration;
                let byte = |index: usize| c.get(index).copied().ok_or("configuration descriptor is short");
                json!({"candidate": {"path": "emulator:xm1", "vid": 0x04cb, "pid": 0xff80,
                    "configuration": byte(5)?, "interface": 0, "alternate": 0, "class": byte(14)?,
                    "subclass": byte(15)?, "protocol": byte(16)?, "input": 0x81, "output": 2,
                    "input_packet": 64, "output_packet": 64}})
            }
            Request::SwitchOff => {
                self.bridge.machine.switch_power_off()?;
                let tick = self.bridge.machine.session.board.now();
                self.switched_off = Some(tick);
                json!({"tick": tick})
            }
            Request::BoardClock => json!({"tick": self.bridge.machine.session.board.now(), "stopped": self.bridge.machine.failure,
                "supply_ended": self.supply_ended()?}),
            Request::Transfer(transfer) => match self.bridge.transfer(&transfer) {
                Ok((count, payload)) => json!({"count": count, "bytes": encode_hex(&payload)}),
                Err(error) if self.switched_off.is_some() && (self.bridge.machine.failure.is_none() || self.supply_ended()?) =>
                    json!({"failed": error}),
                Err(error) => return Err(error),
            },
            Request::Cable { connected } => {
                let cable = self.bridge.machine.document.usb_cable.0.clone();
                self.bridge.machine.session.logic_input(&cable, connected)?;
                let usb = &self.bridge.machine.document.usb.0;
                let actual = self.bridge.machine.session.usb_status(usb)?["connected"]
                    .as_bool().ok_or("USB status lacks a boolean connected field")?;
                json!({"usb_connected": actual, "instructions": self.bridge.machine.instructions()})
            }
            Request::TelevisionIn { blocks, answer } => {
                let television = Television { edid: hex_field(&blocks)?, answer };
                self.bridge.machine.attach_television(&television)?;
                let entry = json!({"television": {"connected": true, "blocks_sha256": sha256(&television.edid), "answer": answer,
                    "instructions": self.bridge.machine.instructions()}});
                self.key_log.push(entry.clone());
                entry
            }
            Request::TelevisionOut => {
                self.bridge.machine.detach_television()?;
                let entry = json!({"television": {"connected": false, "instructions": self.bridge.machine.instructions()}});
                self.key_log.push(entry.clone());
                entry
            }
            Request::Enumerate => {
                let enumeration = self.bridge.enumerate_attached()?;
                let reply = json!({"device": encode_hex(&enumeration.device), "configuration": encode_hex(&enumeration.configuration),
                    "attempts": enumeration.attempts, "lost_stages": enumeration.lost_stages, "instructions": self.bridge.machine.instructions()});
                if self.attachment.configuration.is_empty() {
                    self.attachment.device = enumeration.device;
                    self.attachment.configuration = enumeration.configuration;
                }
                reply
            }
            Request::TraceSites { sites, reads, task, pauses } => {
                let mut normalized = BTreeMap::new();
                for (address, label) in &sites {
                    if normalized.insert(parse_address(address)?, label.clone()).is_some() {
                        return Err("trace sites contain duplicate numeric addresses".into());
                    }
                }
                let site_reads = parse_site_reads(&sites, &reads)?;
                if pauses.len() > 8 || pauses.iter().any(|(label, count)|
                    !(1..=64).contains(count) || normalized.values().filter(|registered| *registered == label).count() != 1
                        || FIXED_SITES.iter().any(|(_, fixed)| *fixed == label.as_str()) || label == "call-return") {
                    return Err("trace pauses require at most 8 unique proposed labels and 1..64 occurrences".into());
                }
                let count = self.arm_sites(&normalized, Some(task))?;
                self.bridge.machine.traces.site_reads = site_reads;
                self.bridge.machine.traces.arm_pauses(pauses)?;
                json!({"sites": count})
            }
            Request::TraceResume { pause_id } => {
                self.bridge.machine.require_running()?;
                if self.bridge.machine.traces.pause_id() != Some(pause_id) || (self.pending_key.is_none() && self.pending_capture.is_none()) {
                    return Err("no trace-paused operation awaits resume".into());
                }
                self.bridge.machine.traces.paused = false;
                if let Some(pending) = self.pending_key.take() { self.continue_key(pending)? }
                else {
                    let pending = self.pending_capture.take().ok_or("trace continuation disappeared")?;
                    self.continue_capture(pending)?
                }
            }
            Request::TraceHits { from, limit } => {
                if self.bridge.machine.failure.is_some() {
                    if let Some(collector) = &mut self.bridge.machine.render_provenance { collector.refuse_coverage(); }
                }
                if from > self.bridge.machine.traces.hit_count() {
                    return Err("trace-hits requires a hit index within the recorded hits".into());
                }
                self.release_trace_hits(from)?;
                let traces = &self.bridge.machine.traces;
                let hits = traces.hits_from(from)?;
                let hits = &hits[..limit.map_or(hits.len(), |limit| hits.len().min(limit.get()))];
                let provenance = self.bridge.machine.render_provenance.as_mut()
                    .map(|collector| collector.drain(&self.bridge.machine.session)).transpose()?;
                json!({"count": traces.hit_count(), "hits": hits, "render_object_provenance": provenance})
            }
            Request::RenderStackDiagnosticBegin(request) => {
                self.bridge.machine.begin_render_stack_diagnostic(request)?;
                json!({"version":2,"diagnostic_only":true,"active":true})
            }
            Request::RenderStackDiagnosticReport => {
                let collector = self.bridge.machine.render_stack_diagnostic.as_ref().ok_or("render stack diagnostic is not active")?;
                if let Some(error) = &self.bridge.machine.failure { collector.refuse(error); }
                collector.report()?
            }
            Request::RenderStackDiagnosticEnd => {
                let machine = &mut self.bridge.machine;
                let collector = machine.render_stack_diagnostic.as_mut().ok_or("render stack diagnostic is not active")?;
                if let Some(error) = &machine.failure { collector.refuse(error); }
                collector.finish(&machine.session)?
            }
            Request::StackObservation { restart } => self.bridge.machine.stack_observation_report(restart)?,
            Request::ModalObservationBegin(request) => {
                self.modal_request = Some(serde_json::to_vec(&request).map_err(|error| error.to_string())?);
                let machine = &mut self.bridge.machine;
                let config = request.into_config(machine.session.board.mappings().to_vec())?;
                if config.owns_memory_watch() && (self.watch.is_some() || self.preservation.is_some()) {
                    return Err("installed modal observation requires exclusive memory-watch ownership".into());
                }
                machine.traces.begin_modal_observation(&machine.session, config)?;
                serde_json::to_value(machine.traces.modal_observation_report())
                    .map_err(|failure| format!("modal-observation-begin: {failure}"))?
            }
            Request::ModalObservationResume => {
                let observed = self.installed_observation.take().ok_or("no installed observation awaits resume")?;
                self.modal_request = Some(serde_json::to_vec(&observed.request).map_err(|error| error.to_string())?);
                let machine = &mut self.bridge.machine;
                let config = observed.request.into_config(machine.session.board.mappings().to_vec())?;
                machine.traces.resume_installed_observation(&machine.session, config, observed.state)?;
                json!({"resumed": true})
            }
            Request::ModalObservationReport => {
                let machine = &mut self.bridge.machine;
                if machine.traces.modal_observation_active() {
                    let instructions = InstructionCount::from_board(&machine.session)?;
                    let _ = machine.traces.collect(&machine.session, instructions);
                }
                serde_json::to_value(machine.traces.modal_observation_report())
                    .map_err(|failure| format!("modal-observation-report: {failure}"))?
            }
            Request::ModalObservationEnd => {
                let machine = &mut self.bridge.machine;
                let instructions = InstructionCount::from_board(&machine.session)?;
                machine.traces.collect(&machine.session, instructions)?;
                machine.traces.end_modal_observation(&machine.session)?;
                serde_json::to_value(machine.traces.modal_observation_report())
                    .map_err(|failure| format!("modal-observation-end: {failure}"))?
            }
            Request::AfOwnershipArm => {
                let machine = &mut self.bridge.machine;
                machine.traces.af_ownership_boundary(&machine.session, false)?
            }
            Request::AfOwnershipEnd => {
                let machine = &mut self.bridge.machine;
                machine.traces.af_ownership_boundary(&machine.session, true)?
            }
            Request::MachineFingerprint => fujimod_xm1::machine_fingerprint::fingerprint(&self.bridge.machine.session)?,
            Request::CaptureObservationBegin { scope } => {
                self.bridge.begin_capture_observation(scope)?;
                if let Some(released) = self.released_hits.take() {
                    std::fs::remove_file(&released.path).map_err(|error| format!("{}: {error}", released.path.display()))?;
                }
                json!({"protocol": 2, "active": true, "scope": scope, "bounds": CAPTURE_OBSERVATION_BOUNDS})
            }
            Request::CaptureObservationHits { from } => {
                self.collect_capture_tail();
                serde_json::to_value(self.bridge.machine.traces.capture_observation_page(from).map_err(|error| error.to_string())?)
                    .map_err(|error| format!("capture-observation-hits: {error}"))?
            }
            Request::CaptureObservationAck { next } => {
                serde_json::to_value(self.bridge.machine.traces.acknowledge_capture_observation(next)
                    .map_err(|error| error.to_string())?).map_err(|error| error.to_string())?
            }
            Request::CaptureObservationResume => {
                self.bridge.machine.require_running()?;
                if !self.bridge.machine.traces.capture_drained() {
                    return Err("capture resume requires a drained boundary-complete snapshot".into());
                }
                let pending = self.pending_capture.take().ok_or("no capture continuation is pending")?;
                self.continue_capture(pending)?
            }
            Request::CaptureObservationState => {
                self.collect_capture_tail();
                serde_json::to_value(capture_observation_state(&self.bridge.machine)?)
                    .map_err(|error| format!("capture-observation-state: {error}"))?
            }
            Request::ReleaseContext { segment } => {
                self.bridge.machine.set_release_context(segment);
                json!({})
            }
            Request::Key { key, hold_instructions, release_instructions, settle_instructions } => {
                let route = Press::parse(&key)?;
                let pulse = match (hold_instructions, release_instructions) {
                    (None, None) => default_pulse(route),
                    (Some(hold), Some(release)) if (1..=MAX_PHASE).contains(&hold) && (1..=MAX_PHASE).contains(&release) => {
                        KeyPulse::instructions(hold, release)
                    }
                    _ => return Err(format!("hold and release must both be 1..{MAX_PHASE}")),
                };
                let budget = match settle_instructions {
                    None => DEFAULT_SETTLE,
                    Some(budget) if (1..=MAX_SETTLE).contains(&budget) => Hold::Instructions(budget),
                    Some(_) => return Err(format!("settle_instructions must be 1..{MAX_SETTLE}")),
                };
                if self.bridge.machine.traces.pauses_active() {
                    let continuation = fujimod_xm1::render::PendingSettle::begin(&self.bridge.machine, route, pulse, budget)?;
                    return Ok(Some(self.continue_key(PendingKey { continuation, name: key,
                        started: Instant::now(), before: self.bridge.machine.instructions() })?));
                }
                let started = Instant::now();
                let before = self.bridge.machine.instructions();
                let settle = match self.bridge.settled_key(route, pulse, budget) {
                    Ok(settle) => settle,
                    Err(failure) => {
                        self.key_log.push(json!({"key": key, "seconds": started.elapsed().as_secs_f64(),
                            "instructions": self.bridge.machine.instructions() - before, "failure": failure}));
                        return Err(failure);
                    }
                };
                self.bridge.machine.require_running()?;
                self.key_log.push(json!({"key": key, "seconds": started.elapsed().as_secs_f64(),
                    "instructions": self.bridge.machine.instructions() - before, "settle": settle}));
                json!({"menu": menu_value(self.bridge.machine.menu()?), "settle": settle})
            }
            Request::ShutterSequence => {
                if self.bridge.machine.traces.capture_observation_active() {
                    return Ok(Some(self.start_capture_operation(CaptureOperation::ShutterSequence)?));
                }
                let phases = [
                    shutter_phase(&mut self.bridge, PhysicalShutterPosition::Half, BoardTicks(SHUTTER_HOLD))?,
                    shutter_phase(&mut self.bridge, PhysicalShutterPosition::Full, BoardTicks(SHUTTER_HOLD))?,
                    shutter_phase(&mut self.bridge, PhysicalShutterPosition::Half, BoardTicks(SHUTTER_RELEASE))?,
                    shutter_phase(&mut self.bridge, PhysicalShutterPosition::Released, BoardTicks(SHUTTER_RELEASE))?,
                ];
                if !self.bridge.machine.traces.capture_observation_active() {
                    self.key_log.push(json!({"physical_shutter_sequence": phases}));
                }
                json!({"phases": phases})
            }
            Request::ImageInputFingerprint { node } => {
                let machine = &self.bridge.machine;
                let fingerprint = machine.session.board.inspect_device::<ImageInput, _>(
                    machine.session.node(&node.0)?,
                    |device| device.fingerprint(),
                )?;
                json!({"instructions": machine.instructions(), "fingerprint": fingerprint})
            }
            Request::OutputClock { node, ticks } => {
                let machine = &self.bridge.machine;
                machine.session.board.inspect_device::<OutputChannel, _>(
                    machine.session.node(&node.0)?,
                    |device| device.set_fixed_clock(ticks),
                )?;
                let entry = json!({"output_clock": {"node": node.0, "ticks": ticks,
                    "instructions": machine.instructions()}});
                self.key_log.push(entry.clone());
                entry
            }
            Request::CaptureObservationWindow => {
                if self.bridge.machine.traces.capture_observation_active() || self.bridge.machine.traces.pauses_active() {
                    return Ok(Some(self.start_capture_operation(CaptureOperation::Window)?));
                }
                self.bridge.advance_ticks(CAPTURE_OBSERVATION_WINDOW.0)?;
                json!({"instructions": GuestInstructions(self.bridge.machine.instructions()),
                    "tick": BoardTicks(self.bridge.machine.session.board.now())})
            }
            Request::ModeDial { position } => {
                let window = self.bridge.machine.set_mode_dial(position)?;
                self.bridge.advance_ticks(MODE_DIAL_SETTLE)?;
                json!({"position": position, "sample": window.midpoint(), "low": window.low, "high": window.high,
                    "menu": menu_value(self.bridge.machine.menu()?)})
            }
            Request::ReadMemory { address, count } => {
                if !(1..=MAX_READ).contains(&count) || address.checked_add(count as u64).is_none_or(|end| end > 1 << 32) {
                    return Err("read-memory requires an address and 1..4096 bytes".into());
                }
                json!({"bytes": encode_hex(&self.bridge.machine.read(address, count)?)})
            }
            Request::ReadCoreMemory { core, address, count } => {
                if !(1..=MAX_READ).contains(&count) || address.checked_add(count as u64).is_none_or(|end| end > 1 << 32) {
                    return Err("read-core-memory requires an address and 1..4096 bytes".into());
                }
                let mut bytes = vec![0; count];
                self.bridge.machine.session.board.read_memory(core, address, &mut bytes)?;
                json!({"core": core, "bytes": encode_hex(&bytes)})
            }
            Request::PaintCoreMemory { core, address, count, value } => {
                let end = address.checked_add(count as u64).filter(|end| *end <= 1 << 32)
                    .ok_or("paint-core-memory range leaves the address space")?;
                let sp = self.bridge.machine.session.board.read_register(core, fujimod_emulator_cpu::Register::Arm32(fujimod_emulator_cpu::arm::Register::R(13)))?;
                let painted_end = if (address..end).contains(&sp) { sp & !3 } else { end };
                if painted_end > address {
                    self.bridge.machine.session.board.write_memory(core, address, &vec![value; (painted_end - address) as usize])?;
                }
                json!({"core": core, "address": address, "painted_end": painted_end, "sp": sp,
                    "cpsr": self.bridge.machine.session.board.read_register(core, fujimod_emulator_cpu::Register::Arm32(fujimod_emulator_cpu::arm::Register::Cpsr))?})
            }
            Request::MediaRead { first, count } => {
                let read = self.bridge.machine.read_media(first, count)?;
                json!({"first": read.first.0, "count": read.count.get(), "bytes": encode_hex(&read.bytes)})
            }
            Request::MediaExportChanges => {
                let path = self.sd_card_image.as_deref().ok_or("card changes require a retained input image")?;
                let machine = &self.bridge.machine;
                let (sectors, dirty_bound) = card_geometry(&machine.document.sd_host()?)?;
                let node = machine.session.node(&machine.document.sd.0)?;
                let changes = machine.session.board.inspect_device::<SdHost, _>(node, |host| {
                    if !host.present()? {
                        return Err("card changes require the retained input card to be present".into());
                    }
                    let base = fujimod_xm1::sd_host::load_image(path, sectors, dirty_bound, Backing::Sparse)?;
                    if host.image() != Some(&base.image) {
                        return Err("card changes differ from the retained input image".into());
                    }
                    let output = self.output.join("card-changes");
                    std::fs::create_dir(&output).map_err(|error| format!("{}: {error}", output.display()))?;
                    fujimod_xm1::card_changes::record(&base.card, &base.image, host.card(), &output)
                })?;
                json!({"changes": changes, "instructions": machine.instructions()})
            }
            Request::NandRead { first, count } => {
                let read = self.bridge.machine.read_nand(first, count)?;
                json!({"first": read.first.0, "count": read.count.get(), "data": encode_hex(&read.data), "spare": encode_hex(&read.spare)})
            }
            Request::WatchBegin { ranges, limit, views, write_ranges, fetch_ranges, read_ranges } => {
                if self.bridge.machine.traces.modal_observation_active() {
                    return Err("active modal observation refuses memory-watch replacement".into());
                }
                if self.watch.is_some() {
                    return Err("a memory watch is already armed".into());
                }
                if self.preservation.is_some() {
                    return Err("a preservation observation conflicts with memory watch".into());
                }
                if ranges.is_empty() || ranges.len() > 256
                    || !(1..=1 << 20).contains(&limit)
                    || ranges.iter().any(|range| range[0] >= range[1] || range[1] > u32::MAX as u64)
                {
                    return Err("watch-begin requires bounded 32-bit ranges and a positive record limit".into());
                }
                match views {
                    WatchViews::Observe if !write_ranges.is_empty() || !fetch_ranges.is_empty() || !read_ranges.is_empty() =>
                        return Err("classified write/fetch ranges require fixed views".into()),
                    WatchViews::Fixed => {
                        let mut classes: Vec<_> = write_ranges.iter().chain(&fetch_ranges).chain(&read_ranges).copied().collect();
                        if classes.is_empty() || classes.len() > 256
                            || classes.iter().any(|range| range[0] >= range[1] || range[1] > u32::MAX as u64) {
                            return Err("fixed watch requires nonempty bounded write/fetch classes".into());
                        }
                        classes.sort_unstable();
                        let mut union: Vec<[u64; 2]> = Vec::with_capacity(classes.len());
                        for range in classes {
                            match union.last_mut() {
                                Some(previous) if range[0] <= previous[1] => previous[1] = previous[1].max(range[1]),
                                _ => union.push(range),
                            }
                        }
                        if union != ranges {
                            return Err("fixed watch ranges differ from the write/fetch class union".into());
                        }
                    }
                    WatchViews::Observe => {}
                }
                let maps = run::memory_maps(&self.bridge.machine.document)?;
                let watch = match views {
                    WatchViews::Observe => self.bridge.machine.session.board.memory_watch_begin(
                        ranges.iter().map(|range| (range[0], range[1])).collect(), limit, maps)?,
                    WatchViews::Fixed => self.bridge.machine.session.board.memory_watch_begin_classified(
                        write_ranges.into_iter().map(|range| WatchRange { start: range[0], end: range[1], kinds: WatchKinds::WRITES })
                            .chain(fetch_ranges.into_iter().map(|range| WatchRange { start: range[0], end: range[1], kinds: WatchKinds::CPU_FETCH }))
                            .chain(read_ranges.into_iter().map(|range| WatchRange { start: range[0], end: range[1], kinds: WatchKinds::CPU_READ })).collect(),
                        limit, maps, ViewPolicy::Fixed)?,
                };
                let acknowledgement = match views {
                    WatchViews::Observe => json!({"armed": true, "ranges": ranges}),
                    WatchViews::Fixed => {
                        let state = watch.records.borrow().state();
                        json!({"armed": true, "ranges": ranges, "views": "fixed", "classes": state["classes"]})
                    }
                };
                self.watch = Some(watch);
                acknowledgement
            }
            Request::WatchState => match &self.watch {
                Some(watch) => watch.records.borrow().state(),
                None => return Err("watch-state requires an armed memory watch".into()),
            },
            Request::WatchEnd => {
                let mut watch = self.watch.take().ok_or("watch-end requires an armed memory watch")?;
                let state = watch.records.borrow().state();
                self.bridge.machine.session.board.memory_watch_end(&mut watch)?;
                state
            }
            Request::PreservationBegin { ranges } => {
                if self.bridge.machine.traces.modal_observation_active() {
                    return Err("active modal observation refuses preservation replacement".into());
                }
                if self.preservation.is_some() {
                    return Err("a preservation observation is already armed".into());
                }
                if self.watch.is_some() {
                    return Err("a memory watch conflicts with preservation observation".into());
                }
                if ranges.is_empty()
                    || ranges.len() > 8
                    || ranges
                        .iter()
                        .any(|range| range[0] >= range[1] || range[1] > u32::MAX as u64)
                {
                    return Err("preservation-begin requires 1..8 bounded 32-bit ranges".into());
                }
                let ranges = ranges
                    .iter()
                    .map(|range| PhysicalRange::new(range[0], range[1]))
                    .collect::<Result<Vec<_>, _>>()?;
                let ranges = ProtectedRanges::new(ranges)
                    .map_err(|error| format!("preservation-begin: {error}"))?;
                let acknowledgement = json!({"armed": true, "ranges": &ranges});
                let preservation = self
                    .bridge
                    .machine
                    .session
                    .board
                    .preservation_begin(ranges)?;
                self.preservation = Some(preservation);
                acknowledgement
            }
            Request::PreservationState => match &self.preservation {
                Some(preservation) => serde_json::to_value(preservation.state())
                    .map_err(|error| format!("preservation-state: {error}"))?,
                None => serde_json::to_value(PreservationState::disabled())
                    .map_err(|error| format!("preservation-state: {error}"))?,
            },
            Request::MediaState => self.bridge.machine.card_state()?,
            Request::Capture { label } => {
                if label.is_empty() || !label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
                    return Err("screenshot label must be lowercase ASCII".into());
                }
                let capture = self.bridge.machine.capture_frame()?;
                let directory = self.output.join("screenshots");
                std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                let path = directory.join(format!("{label}.png"));
                let capture = capture.write(&path)?;
                let mut shot = json!({"label": label, "path": capture.png.path, "frame_number": null,
                    "sha256": capture.png.sha256, "scanout_evidence": capture.scanout_evidence,
                    "menu": menu_value(self.bridge.machine.menu()?)});
                if self.ram_capture == RamCapture::Enabled {
                    let bytes = self.bridge.machine.read(0, CAPTURED_RAM_BYTES)?;
                    let path = directory.join(format!("{label}.ram.bin"));
                    write(&path, &bytes)?;
                    shot["ram"] = json!({"path": path, "sha256": sha256(&bytes), "bytes": bytes.len()});
                }
                self.screenshots.push(shot.clone());
                shot
            }
            Request::SaveInstallCheckpoint { base, manifest_sha256, runtime_sha256, host, observation } => {
                let name = install_name(&self.key.key, &manifest_sha256, &runtime_sha256);
                let target = self.root.join(&name);
                if target.is_dir() {
                    if observation == InstallObservation::Split { return Err("observed install checkpoint already exists".into()); }
                    json!({"directory": target, "saved": false, "existing": true})
                } else {
                    let started = Instant::now();
                    self.bridge.release_rendezvous()?;
                    let observed = if observation == InstallObservation::Split {
                        let request: ModalBeginRequest = serde_json::from_slice(self.modal_request.as_ref()
                            .ok_or("observed checkpoint lacks its armed request")?).map_err(|error| error.to_string())?;
                        let state = self.bridge.machine.traces.pause_installed_observation(&self.bridge.machine.session)?;
                        Some(ObservedInstall { request, state })
                    } else { None };
                    let record = json!({"schema": CHECKPOINT_SCHEMA, "key": self.key.key,
                        "pre_attach": self.attachment.pre_attach, "device": encode_hex(&self.attachment.device),
                        "configuration": encode_hex(&self.attachment.configuration), "base": base,
                        "manifest_sha256": manifest_sha256, "runtime_sha256": runtime_sha256, "host": host,
                        "observation": &observed});
                    let target = save_checkpoint(&mut self.bridge, &self.root, &name, INSTALL_RECORD, &record)?;
                    let snapshot_sha256 = fujimod_xm1::machine_fingerprint::snapshot_digest(&target.join(SNAPSHOT))?;
                    let record_sha256 = sha256(&read(&target.join(INSTALL_RECORD))?);
                    if let Some(observed) = observed {
                        let config = observed.request.into_config(self.bridge.machine.session.board.mappings().to_vec())?;
                        self.bridge.machine.traces.resume_installed_observation(&self.bridge.machine.session, config, observed.state)?;
                    }
                    json!({"directory": std::fs::canonicalize(&target).map_err(|e| e.to_string())?, "saved": true,
                        "snapshot_sha256": snapshot_sha256, "record_sha256": record_sha256,
                        "observed_install": observation == InstallObservation::Split,
                        "existing": false, "seconds": started.elapsed().as_secs_f64()})
                }
            }
            Request::SnapshotSave { name } => {
                if self.snapshots.contains_key(&name) {
                    return Err(format!("snapshot {} is already held", name.0));
                }
                if self.snapshots.len() >= SNAPSHOT_LIMIT {
                    return Err(format!("at most {SNAPSHOT_LIMIT} snapshots are held"));
                }
                let machine = &mut self.bridge.machine;
                machine.disarm()?;
                let exported = machine.session.checkpoint(None).and_then(|snapshot| snapshot.export());
                machine.rearm()?;
                let bytes = exported?;
                let response = json!({"name": name, "bytes": bytes.len(), "instructions": machine.instructions(),
                    "menu": menu_value(machine.menu()?)});
                self.snapshots.insert(name, (bytes, machine.traces.calls.clone()));
                response
            }
            Request::SnapshotRestore { name } => {
                let cleared_failure = self.restore_snapshot(&name)?;
                let machine = &self.bridge.machine;
                json!({"snapshot": name, "instructions": machine.instructions(), "menu": menu_value(machine.menu()?),
                    "cleared_failure": cleared_failure})
            }
            Request::SnapshotKey { name, key } => {
                let cleared_failure = self.restore_snapshot(&name)?;
                let mut response = self.display_press(&key, Some(&name), DisplayCompletion::AvailablePlane)?;
                response["cleared_failure"] = json!(cleared_failure);
                response
            }
            Request::DisplayKey { key } => self.display_press(&key, None, DisplayCompletion::AcknowledgedFrame)?,
            Request::Idle { instructions: GuestInstructions(instructions) } => {
                if !(1..=MAX_SETTLE).contains(&instructions) {
                    return Err(format!("idle instructions must be 1..{MAX_SETTLE}"));
                }
                let before = self.bridge.machine.instructions();
                self.bridge.advance(instructions)?;
                self.bridge.machine.require_running()?;
                let after = self.bridge.machine.instructions();
                json!({"instructions": GuestInstructions(after), "ran": GuestInstructions(after - before)})
            }
            Request::IdleTicks { ticks: BoardTicks(ticks) } => {
                if ticks == 0 || ticks > MAX_SETTLE || self.bridge.machine.hold_bound(ticks) > MAX_SETTLE {
                    return Err(format!("idle ticks must be at least 1 and take at most {MAX_SETTLE} instructions"));
                }
                let (before, from) = (self.bridge.machine.instructions(), self.bridge.machine.session.board.now());
                self.bridge.advance_ticks(ticks)?;
                self.bridge.machine.require_running()?;
                let (after, to) = (self.bridge.machine.instructions(), self.bridge.machine.session.board.now());
                json!({"instructions": GuestInstructions(after), "ran": GuestInstructions(after - before), "ticks": BoardTicks(to - from)})
            }
            Request::LocalUiDrain { ticks: BoardTicks(ticks) } => {
                if ticks == 0 || ticks > MAX_SETTLE || self.bridge.machine.hold_bound(ticks) > MAX_SETTLE {
                    return Err(format!("local-ui-drain ticks must be at least 1 and take at most {MAX_SETTLE} instructions"));
                }
                serde_json::to_value(self.bridge.local_ui_drain(ticks)?)
                    .map_err(|error| format!("local-ui-drain endpoint: {error}"))?
            }
            Request::UiState => serde_json::to_value(self.bridge.ui_state()?)
                .map_err(|error| format!("ui-state snapshot: {error}"))?,
            Request::SnapshotDrop { name } => {
                self.snapshots.remove(&name).ok_or_else(|| format!("snapshot {} is not held", name.0))?;
                json!({"name": name, "held": self.snapshots.len()})
            }
            Request::Finish => {
                if self.pending_key.is_some() || self.bridge.machine.traces.paused {
                    return Err("finish refuses an incomplete operation continuation".into());
                }
                if self.bridge.machine.traces.modal_observation_active() {
                    let machine = &mut self.bridge.machine;
                    let instructions = InstructionCount::from_board(&machine.session)?;
                    machine.traces.collect(&machine.session, instructions)?;
                    machine.traces.end_modal_observation(&machine.session)?;
                }
                self.collect_capture_tail();
                return Ok(None);
            }
        }))
    }

    fn receipt(&self, error: Option<&str>) -> Result<Value, String> {
        let card = match self.rendezvous {
            RendezvousInputs::DialPushAndWriteProtect => "card-backed",
            RendezvousInputs::DialPush => "cardless",
        };
        let preservation = match &self.preservation {
            Some(preservation) => serde_json::to_value(preservation.state())
                .map_err(|error| format!("preservation receipt: {error}"))?,
            None => Value::Null,
        };
        let image_pipeline = match fujimod_xm1::image_pipeline::report(&self.bridge.machine) {
            Ok(pipeline) => serde_json::to_value(pipeline).map_err(|error| format!("image pipeline receipt: {error}"))?,
            Err(error) => json!({"error": error}),
        };
        let mut receipt = json!({
            "schema": 1,
            "scope": format!("emulated X-M1 ordinary-boot {card} RAM push on FujiMod's EXR II runtime"),
            "inputs": self.key.inputs,
            "pre_attach": self.attachment.pre_attach,
            "device_descriptor": encode_hex(&self.attachment.device),
            "configuration_descriptor": encode_hex(&self.attachment.configuration),
            "checkpoint": self.checkpoint,
            "bridge_error": error.or_else(|| (self.pending_key.is_some() || self.bridge.machine.traces.paused).then_some("producer ended with an incomplete trace continuation")),
            "capture_evidence_error": self.capture_evidence_error,
            "trace_paused": self.bridge.machine.traces.paused,
            "key_log": self.key_log,
            "transfer_log": self.bridge.transfer_log,
            "transfer_profile": self.bridge.profile,
            "request_profile": self.requests,
            "rendezvous_activity": self.bridge.rendezvous,
            // Written from `Contexts` by `write_receipt`.
            "contexts": Value::Null,
            "modal_observation": self.bridge.machine.traces.modal_observation_report(),
            "screenshots": self.screenshots,
            "memory_watch": self.watch.as_ref().map(|watch| watch.records.borrow().state()).unwrap_or(Value::Null),
            "preservation": preservation,
            "jpeg_observation_tail": self.jpeg_observation_tail,
            "sd_host": self.bridge.machine.card_state().unwrap_or_else(|error| json!({"error": error})),
            "image_pipeline": image_pipeline,
            "boundary": {"instructions": self.bridge.machine.instructions(), "failure": self.bridge.machine.failure},
            "retired": self.bridge.machine.retired.receipt(),
        });
        if let Some((field, observation)) = fujimod_xm1::second_filter::receipt(&self.bridge.machine.session)? {
            receipt[field] = observation;
        }
        Ok(receipt)
    }

    fn serve(&mut self) -> Result<(), String> {
        self.serve_io(std::io::stdin().lock(), std::io::stdout().lock())
    }

    fn serve_io(&mut self, input: impl BufRead, mut output: impl Write) -> Result<(), String> {
        enum Reply {
            Value(Option<Value>),
            Written(Result<(), String>),
        }
        #[derive(Serialize)]
        struct WatchReply<T> {
            ok: bool,
            #[serde(flatten)]
            evidence: T,
        }
        fn emit_reply(output: &mut impl Write, value: &impl Serialize) -> Result<(), String> {
            serde_json::to_writer(&mut *output, value).map_err(|error| error.to_string())?;
            output.write_all(b"\n").and_then(|()| output.flush()).map_err(|error| error.to_string())
        }
        self.bridge.machine.begin_render_provenance(self.presentation_sites)?;
        emit_reply(&mut output, &json!({"ok": true, "event": "ready", "device": encode_hex(&self.attachment.device),
            "configuration": encode_hex(&self.attachment.configuration),
            "pre_attach": self.attachment.pre_attach, "checkpoint": self.checkpoint}))?;
        let mut error = None;
        let mut waiting = Instant::now();
        for line in input.lines() {
            let line = match line {
                Ok(line) => line,
                Err(io_error) => {
                    if error.is_some() {
                        self.capture_evidence_error.get_or_insert(io_error.to_string());
                    } else {
                        error = Some(io_error.to_string());
                    }
                    break;
                }
            };
            self.requests.host_wait_seconds += waiting.elapsed().as_secs_f64();
            let result = serde_json::from_str::<Request>(&line)
                .map_err(|e| format!("invalid RAM-push bridge request: {e}"))
                .and_then(|request| {
                    let started = Instant::now();
                    let kind = request.kind();
                    let result = if matches!(request, Request::WatchState) && self.watch.is_none() {
                        self.admit_request(&request).and_then(|()| {
                            match self.bridge.machine.traces.modal_watch_state() {
                                Some(evidence) => Ok(Reply::Written(emit_reply(&mut output,
                                    &WatchReply { ok: true, evidence }))),
                                None => Err("watch-state requires an armed memory watch".into()),
                            }
                        })
                    } else {
                        let handled = self.handle(request).map(Reply::Value);
                        if let Some(open) = &mut self.sd_boot {
                            open.stop(&self.bridge.machine);
                        }
                        handled
                    };
                    let profile = self.requests.kinds.entry(kind).or_default();
                    profile.requests += 1;
                    profile.seconds += started.elapsed().as_secs_f64();
                    result
                });
            let (response, finished) = match result {
                Ok(Reply::Written(written)) => (Reply::Written(written), false),
                Ok(Reply::Value(Some(mut value))) => {
                    value.as_object_mut().ok_or("response must be an object")?.insert("ok".into(), json!(true));
                    (Reply::Value(Some(value)), false)
                }
                Ok(Reply::Value(None)) => {
                    let response = match &error {
                        Some(message) => json!({"ok": false, "error": "BridgeError", "message": message, "finished": true}),
                        None => json!({"ok": true, "finished": true}),
                    };
                    (Reply::Value(Some(response)), true)
                }
                Err(message) => {
                    let response = json!({"ok": false, "error": "BridgeError", "message": message});
                    if error.is_some() {
                        self.capture_evidence_error.get_or_insert(message);
                    } else if self.bridge.machine.failure.is_some()
                        || !(self.bridge.machine.traces.capture_observation_active()
                            || self.bridge.machine.traces.modal_observation_active() || self.bridge.machine.traces.pauses_active()
                            || self.jpeg_observation.is_some()) {
                        error = Some(message);
                    }
                    let observing = self.bridge.machine.traces.capture_observation_active()
                        || self.bridge.machine.traces.modal_observation_active() || self.bridge.machine.traces.pauses_active()
                        || self.jpeg_observation.is_some();
                    (Reply::Value(Some(response)), !observing)
                }
            };
            let written = match response {
                Reply::Written(written) => written,
                Reply::Value(Some(response)) => emit_reply(&mut output, &response),
                Reply::Value(None) => unreachable!(),
            };
            if let Err(io_error) = written {
                if error.is_some() {
                    self.capture_evidence_error.get_or_insert(io_error);
                } else {
                    error = Some(io_error);
                }
                break;
            }
            if finished { break; }
            waiting = Instant::now();
        }
        if self.jpeg_observation.is_some() {
            error.get_or_insert_with(|| "producer ended with an active JPEG observation".into());
            self.jpeg_observation_tail = Some(self.end_jpeg_observation()?);
        }
        if let Some(open) = self.sd_boot.take() {
            let receipt = self.output.join("sd-ram-image.json");
            if let Err(failure) = open.finish(&self.bridge.machine, &receipt) {
                error.get_or_insert(format!("SD RAM image receipt: {failure}"));
            }
        }
        self.write_receipt(error.as_deref())
    }

    /// Moves the hits below `below` from memory to the released-hit file.
    fn release_trace_hits(&mut self, below: usize) -> Result<(), String> {
        let mut released = self.bridge.release_trace_hits(below)?.peekable();
        if released.peek().is_none() {
            return Ok(());
        }
        let file = match self.released_hits.take() {
            Some(file) => file,
            None => ReleasedHits::create(&self.output)?,
        };
        let file = self.released_hits.insert(file);
        released.try_for_each(|hit| file.append(&hit))
    }

    fn write_receipt(&mut self, error: Option<&str>) -> Result<(), String> {
        std::fs::create_dir_all(&self.output).map_err(|e| e.to_string())?;
        let receipt = self.receipt(error)?;
        let fields = receipt.as_object().ok_or("receipt must be an object")?;
        let released = self.released_hits.take().map(ReleasedHits::finish).transpose()?;
        let path = self.output.join("emulator-session.json");
        let file = std::fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut file = BufWriter::new(file);
        let contexts = Contexts { released: released.as_deref(), retained: &self.bridge.machine.traces.hits };
        serde_json::to_writer_pretty(&mut file, &SessionReceipt { fields, contexts })
            .map_err(|error| format!("{}: {error}", path.display()))?;
        file.write_all(b"\n").and_then(|()| file.flush()).map_err(|error| format!("{}: {error}", path.display()))?;
        match released {
            Some(released) => std::fs::remove_file(&released).map_err(|error| format!("{}: {error}", released.display())),
            None => Ok(()),
        }
    }
}

fn af_reset_identity(inputs: &Inputs, adjustment: &[u8], records: Option<&[u8]>, committed: Option<&[u8]>) -> BootIdentity {
    BootIdentity::new(
        &inputs.document_bytes, &inputs.update, &inputs.boot_rom, adjustment,
        inputs.card.as_ref().map(|card| card.image.sha256.as_str()),
        b"initialized-adjusted-card-state-v2:af-hit-restored",
    ).with_record_nand(records).with_committed_nand(committed)
}

fn af_reset_proof(machine: &Machine, identity: &BootIdentity, root: &Path,
    cache: fujimod_xm1::checkpoint::ResetCache, live_before_reset: Value) -> Result<Value, String> {
    if machine.session.board.instruction_counts().iter().any(|count| *count != 0) || machine.session.board.now() != 0 {
        return Err("AF reset proof requires zero instructions and board time".into());
    }
    let proof = fujimod_xm1::machine_fingerprint::fingerprint(&machine.session)?;
    let directory = root.join(format!("reset-{}", identity.key()));
    let snapshot_sha256 = fujimod_xm1::machine_fingerprint::snapshot_digest(&directory.join(SNAPSHOT))?;
    Ok(json!({"schema":1,"status":"complete","identity":identity.document(),
        "key":identity.key(),"snapshot_sha256":snapshot_sha256,"fingerprint":proof,
        "reset_cache":cache,"live_before_reset":live_before_reset}))
}

fn write_af_reset_proof(output: &Path, record: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 { return Err("AF reset proof metadata capacity exhausted".into()); }
    write(output, &bytes)
}

fn drive() -> Result<(), String> {
    let command_args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let Some(response) = fujimod_xm1::observation_contract::execute(&command_args, std::io::stdin().lock()) {
        return emit(&serde_json::to_value(response?).map_err(|error| error.to_string())?);
    }
    fujimod_emulator_exr2_board::register_board_builder();
    fujimod_emulator_models::register();
    if command_args.first().is_some_and(|command| command == "observe-sd-rom") {
        return fujimod_xm1::sd_rom_observe::run(&command_args[1..]);
    }
    if command_args.first().is_some_and(|command| command == "observe-startup-journal") {
        return fujimod_xm1::sd_rom_observe::run_startup_journal(&command_args[1..]);
    }
    if command_args.first().is_some_and(|command| command == "observe-native-run") {
        return fujimod_xm1::sd_rom_observe::run_native(&command_args[1..]);
    }
    if command_args.first().is_some_and(|command| command == "apply-card-changes") {
        let [image, directory] = &command_args[1..] else { return Err(fujimod_xm1::card_changes::APPLY_USAGE.into()); };
        return fujimod_xm1::card_changes::apply(Path::new(image), Path::new(directory));
    }
    if command_args.first().is_some_and(|command| command == "observe-substituted-vector") {
        return fujimod_xm1::sd_rom_observe::run_substituted_vector(&command_args[1..]);
    }
    fujimod_xm1::r4f::admit_substitution_flag();
    let started = Instant::now();
    let arguments = arguments()?;
    let adjustment_bytes = arguments.adjustment_nand.as_deref().map(read).transpose()?.unwrap_or_default();
    let committed_bytes = arguments.committed_nand.as_deref().map(read).transpose()?;
    let record_bytes = arguments.record_nand.as_deref().map(read).transpose()?;
    let document_bytes = arguments.ui_conversion.document(read(&arguments.run)?)?;
    let card = arguments
        .sd_card_image
        .as_deref()
        .map(|path| load_card(&document_bytes, path, Backing::Sparse))
        .transpose()?;
    let rendezvous = if card.is_some() { RendezvousInputs::DialPushAndWriteProtect } else { RendezvousInputs::DialPush };
    let inputs = Inputs {
        document_bytes,
        update: read(&arguments.installed_dat)?,
        boot_rom: read(&arguments.boot_rom)?,
        nand: match &committed_bytes {
            Some(bytes) => BootSource::FullCommitted(CommittedImage::parse(bytes)?),
            None => BootSource::InitialSeeded {
                adjustment: AdjustmentNand::parse(&adjustment_bytes)?,
                records: record_bytes.as_deref().map(RecordMedium::parse).transpose()?,
            },
        },
        card,
    };
    std::fs::create_dir_all(&arguments.output).map_err(|e| format!("{}: {e}", arguments.output.display()))?;
    let observation = arguments.reset_observation.as_deref().map(|path| ResetObservationSpec::parse(&read(path)?)).transpose()?;
    let sd_image = arguments.sd_ram_image.as_deref().map(RamImage::read).transpose()?;
    let native_sd = arguments.native_sd_gate.as_ref().map(|input| {
        let gate = input.read_gate()?;
        gate.admit_input(&inputs)?;
        let nand = committed_bytes.as_deref().ok_or("native SD gate requires committed NAND")?;
        gate.admit_nand(nand)?;
        Ok::<_, String>((gate, RomInputs::new(&inputs, nand)?))
    }).transpose()?;
    let key = boot_key(&arguments, &inputs, &adjustment_bytes, record_bytes.as_deref(), committed_bytes.as_deref(), sd_image.as_ref())?;
    let nand_source = if committed_bytes.is_some() { NandSourceKind::FullCommitted } else { NandSourceKind::InitialSeeded };
    let key_seconds = started.elapsed().as_secs_f64();
    let root = arguments.checkpoints.clone();
    if arguments.af_reset == AfResetMode::Prepare {
        let identity = af_reset_identity(&inputs, &adjustment_bytes, record_bytes.as_deref(), committed_bytes.as_deref());
        let (machine, _) = inputs.into_machine()?;
        if machine.session.board.instruction_counts().iter().any(|count| *count != 0) || machine.session.board.now() != 0 {
            return Err("AF reset cache preparation requires an unexecuted initialized machine".into());
        }
        let live_before_reset = fujimod_xm1::machine_fingerprint::fingerprint(&machine.session)?;
        let budget = Some(bridge::CheckpointBudget::new(512*1024*1024-16384)?);
        let reset = initialized_reset(machine, &identity, &root.join("initialized-reset"), budget,
            fujimod_xm1::checkpoint::ResetCachePolicy::ReuseOrCreate)?;
        let record = af_reset_proof(&reset.machine, &identity, &root.join("initialized-reset"), reset.cache, live_before_reset)?;
        write_af_reset_proof(&arguments.output.join("af-reset-cache-prepared.json"), &record)?;
        return emit(&json!({"ok":true,"event":"af-reset-cache-prepared","proof":record}));
    }
    let installed = if arguments.fresh_boot { Vec::new() } else { install_checkpoints(&root, &key.key)? };
    let listed: Vec<Value> = installed
        .iter()
        .map(|(directory, record)| {
            json!({"directory": directory, "base": record.base, "manifest_sha256": record.manifest_sha256,
                "runtime_sha256": record.runtime_sha256, "host": record.host,
                "observed_install": record.observation.is_some(),
                "snapshot_sha256": fujimod_xm1::machine_fingerprint::snapshot_digest(&directory.join(SNAPSHOT)).ok(),
                "record_sha256": read(&directory.join(INSTALL_RECORD)).map(|bytes| sha256(&bytes)).ok()})
        })
        .collect();
    let mut options = json!({"ok": true, "event": "start-options", "boot_key": key.key, "installed": listed});
    if let BootSource::InitialSeeded { records: Some(records), .. } = &inputs.nand {
        options["record_nand"] = records.summary();
    }
    emit(&options)?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
    let start: Start = serde_json::from_str(&line).map_err(|e| format!("RAM-push start: {e}"))?;
    let attach_directory = root.join(key.key.as_str());
    let restore_started = Instant::now();
    let mut initialized_template = None;
    let mut installed_observation = None;
    let mut substitution = None;
    let mut native_app = None;
    let (bridge, attachment, checkpoint) = match start.installed {
        Some(_) if observation.is_some() || arguments.af_reset.active() => return Err("reset proofs start from no install checkpoint".into()),
        Some(directory) => {
            let (directory, record) = installed
                .into_iter()
                .find(|(listed, _)| *listed == directory)
                .ok_or("RAM-push start names no listed install checkpoint")?;
            let digest = fujimod_xm1::machine_fingerprint::snapshot_digest(&directory.join(SNAPSHOT))?;
            if record.observation.is_some() && start.expected_snapshot_sha256.as_deref() != Some(digest.as_str()) {
                return Err("observed install snapshot differs from the named digest".into());
            }
            let mut machine = restore(&inputs, &directory)?;
            apply_lz_diagnostics(&mut machine, arguments.lz)?;
            installed_observation = record.observation;
            let attachment = Attachment {
                pre_attach: record.pre_attach,
                device: hex_field(&record.device)?,
                configuration: hex_field(&record.configuration)?,
            };
            let checkpoint = json!({"key": key.key, "inputs": key.inputs, "directory": attach_directory,
                "snapshot_sha256": fujimod_xm1::machine_fingerprint::snapshot_digest(&directory.join(SNAPSHOT))?,
                "key_seconds": key_seconds, "start": StartKind::Installed, "installed": directory,
                "restore_seconds": restore_started.elapsed().as_secs_f64()});
            (Ff80::new(machine, rendezvous), attachment, checkpoint)
        }
        None if attach_directory.join(SNAPSHOT).is_file() && !arguments.fresh_boot => {
            let record: AttachRecord = serde_json::from_slice(&read(&attach_directory.join(ATTACH_RECORD))?)
                .map_err(|e| format!("{}: {e}", attach_directory.display()))?;
            if record.schema != CHECKPOINT_SCHEMA || record.key != key.key {
                return Err(format!("{} differs from key {}", attach_directory.display(), key.key));
            }
            let mut machine = restore(&inputs, &attach_directory)?;
            apply_lz_diagnostics(&mut machine, arguments.lz)?;
            let attachment = Attachment {
                pre_attach: record.pre_attach,
                device: hex_field(&record.device)?,
                configuration: hex_field(&record.configuration)?,
            };
            let checkpoint = json!({"key": key.key, "inputs": key.inputs, "directory": attach_directory,
                "snapshot_sha256": fujimod_xm1::machine_fingerprint::snapshot_digest(&attach_directory.join(SNAPSHOT))?,
                "key_seconds": key_seconds, "start": StartKind::Restored,
                "restore_seconds": restore_started.elapsed().as_secs_f64()});
            (Ff80::new(machine, rendezvous), attachment, checkpoint)
        }
        None => {
            let boot_started = Instant::now();
            let identity = if arguments.af_reset == AfResetMode::RequireRestored {
                Some(af_reset_identity(&inputs, &adjustment_bytes, record_bytes.as_deref(), committed_bytes.as_deref()))
            } else if observation.is_some() {
                Some(BootIdentity::new(
                    &inputs.document_bytes, &inputs.update, &inputs.boot_rom, &adjustment_bytes,
                    inputs.card.as_ref().map(|card| card.image.sha256.as_str()),
                    b"initialized-adjusted-card-state-v1:before-reset-observation",
                ).with_record_nand(record_bytes.as_deref()).with_committed_nand(committed_bytes.as_deref()))
            } else { None };
            let (mut machine, template) = inputs.into_machine()?;
            // `XM1_BRIDGE_SD_FAULTS=READ:(data-crc|silent|pulled)[,...]` fails those CMD18 reads of a fresh boot, counted from reset.
            if let Ok(spec) = std::env::var("XM1_BRIDGE_SD_FAULTS") {
                machine.inject_read_faults(spec.split(',').map(str::parse).collect::<Result<_, String>>()?)?;
            }
            initialized_template = Some(template);
            if let Some(identity) = identity {
                let af_proof = arguments.af_reset == AfResetMode::RequireRestored;
                let budget = if af_proof { Some(bridge::CheckpointBudget::new(512*1024*1024-16384)?) } else { None };
                let live_before_reset = af_proof
                    .then(|| fujimod_xm1::machine_fingerprint::fingerprint(&machine.session)).transpose()?;
                let policy = if af_proof { fujimod_xm1::checkpoint::ResetCachePolicy::RequireHitRestored }
                    else { fujimod_xm1::checkpoint::ResetCachePolicy::ReuseOrCreate };
                let reset = initialized_reset(machine, &identity, &root.join("initialized-reset"), budget, policy)?;
                machine = reset.machine;
                if let Some(live_before_reset) = live_before_reset {
                    let record = af_reset_proof(&machine, &identity, &root.join("initialized-reset"), reset.cache, live_before_reset)?;
                    write_af_reset_proof(&arguments.output.join("af-reset-prestate.json"), &record)?;
                }
            }
            if let Some(request) = arguments.stack_observation {
                machine.begin_stack_observation(request)?;
            }
            apply_lz_diagnostics(&mut machine, arguments.lz)?;
            substitution = sd_image.as_ref().map(|image| Substitution::begin(&mut machine, image)).transpose()?;
            let mut observer = observation.as_ref().map(|spec| match substitution {
                Some(_) => ResetObserver::begin_at_handoff(&mut machine, spec),
                None => ResetObserver::begin(&mut machine, spec),
            }).transpose()?;
            let mut pre_attach = Value::Null;
            let first_start = match &arguments.first_start_keys {
                _ if arguments.programmed_settings => FirstStart::Programmed,
                Some(keys) => FirstStart::Declared(keys),
                None => FirstStart::Default,
            };
            let attached = if let Some((gate, identities)) = &native_sd {
                let vector = gate.observe_vector(&mut machine, identities, &arguments.output.join("rom-to-vector.json"))?;
                let mut watch = gate.begin(&mut machine, vector)?;
                let mut bridge = Ff80::new(machine, rendezvous);
                match gate.attach(&mut bridge, &mut watch, &arguments.output, &mut pre_attach) {
                    Ok(attachment) => { native_app = Some(watch); Ok((bridge, attachment)) }
                    Err(error) => {
                        watch.finish(&bridge.machine, &arguments.output, Some(&error))?;
                        Err(error)
                    }
                }
            } else {
                attach(machine, rendezvous, arguments.attach_hold, first_start, observer.as_mut(), &mut pre_attach)
            };
            let (mut bridge, attachment) = match attached {
                Ok(result) => result,
                Err(error) => {
                    if !pre_attach.is_null() {
                        let receipt = json!({"pre_attach": pre_attach, "bridge_error": error});
                        write(&arguments.output.join("emulator-session.json"), &serde_json::to_vec(&receipt).map_err(|error| error.to_string())?)?;
                    }
                    return Err(error);
                }
            };
            let boot_seconds = boot_started.elapsed().as_secs_f64();
            let start = if arguments.fresh_boot { StartKind::FreshBoot } else { StartKind::Cold };
            let checkpoint = match observer {
                Some(observer) => {
                    let path = arguments.output.join(RESET_OBSERVATION_RECORD);
                    let bytes = serde_json::to_vec(&observer.finish()?).map_err(|error| format!("reset observation record: {error}"))?;
                    write(&path, &bytes)?;
                    json!({"key": key.key, "inputs": key.inputs, "directory": attach_directory,
                        "key_seconds": key_seconds, "start": start, "boot_seconds": boot_seconds, "saved": false,
                        "reset_observation": {"path": path, "sha256": sha256(&bytes)}})
                }
                None if arguments.af_reset == AfResetMode::RequireRestored => json!({"key":key.key,"inputs":key.inputs,
                    "key_seconds":key_seconds,"start":start,"boot_seconds":boot_seconds,"saved":false,
                    "reset_prestate":"af-reset-prestate.json"}),
                None if native_app.is_some() => json!({"key":key.key,"inputs":key.inputs,
                    "key_seconds":key_seconds,"start":start,"boot_seconds":boot_seconds,"saved":false}),
                None => {
                    let save_started = Instant::now();
                    let record = json!({"schema": CHECKPOINT_SCHEMA, "key": key.key, "inputs": key.inputs,
                        "pre_attach": attachment.pre_attach, "device": encode_hex(&attachment.device),
                        "configuration": encode_hex(&attachment.configuration)});
                    save_checkpoint(&mut bridge, &root, key.key.as_str(), ATTACH_RECORD, &record)?;
                    json!({"key": key.key, "inputs": key.inputs, "directory": attach_directory,
                        "snapshot_sha256": fujimod_xm1::machine_fingerprint::snapshot_digest(&attach_directory.join(SNAPSHOT))?,
                        "key_seconds": key_seconds, "start": start,
                        "boot_seconds": boot_seconds, "saved": true, "save_seconds": save_started.elapsed().as_secs_f64()})
                }
            };
            (bridge, attachment, checkpoint)
        }
    };
    let nand_template = match initialized_template {
        Some(template) => template,
        None => CommittedImage::from_medium(&bridge.machine.session.nand_medium(&bridge.machine.document.nand.0)?)?,
    };
    let mut checkpoint = checkpoint;
    if let Some(substitution) = bridge.machine.guard.substitution() {
        checkpoint["r4f_substitution"] = substitution;
    }
    checkpoint["lz_diagnostics"] = json!(arguments.lz);
    if let Some(open) = &substitution {
        checkpoint["sd_ram_image"] = serde_json::to_value(open.swap()).map_err(|error| error.to_string())?;
    }
    let mut server = Server {
        bridge,
        attachment,
        checkpoint,
        key,
        root,
        output: arguments.output,
        sd_card_image: arguments.sd_card_image,
        screenshots: Vec::new(),
        watch: None,
        jpeg_observation: None,
        jpeg_observation_tail: None,
        preservation: None,
        key_log: Vec::new(),
        requests: RequestProfile::default(),
        rendezvous,
        pending_capture: None,
        pending_key: None,
        capture_evidence_error: None,
        snapshots: BTreeMap::new(),
        nand_template,
        nand_source,
        modal_request: None,
        installed_observation,
        ram_capture: arguments.ram_capture,
        presentation_sites: arguments.presentation_sites,
        powered_off: false,
        switched_off: None,
        released_hits: None,
        sd_boot: substitution,
    };
    let sites = native_sd.as_ref().map(|(gate, _)| gate.sites()).or_else(|| observation.as_ref().map(ResetObservationSpec::sites));
    server.arm_sites(sites.unwrap_or(&BTreeMap::new()), None)?;
    if let Some(watch) = native_app.take_if(|watch| watch.ends_at_ready()) {
        let path = server.output.join("native-application.json");
        watch.finish(&server.bridge.machine, &server.output, None)?;
        server.attachment.pre_attach["application_observation"] = json!({
            "end": "ready", "tick": server.bridge.machine.session.board.now(),
            "instructions": server.bridge.machine.instructions(), "sha256": sha256(&read(&path)?),
        });
    }
    let result = server.serve();
    if let Some(watch) = native_app {
        watch.finish(&server.bridge.machine, &server.output, result.as_ref().err().map(String::as_str))?;
    }
    result
}

fn run_command() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--compare-second-filter")) {
        return drive();
    }
    let stock = args.next().ok_or(COMPARE_SECOND_FILTER_USAGE)?;
    let owned = args.next().ok_or(COMPARE_SECOND_FILTER_USAGE)?;
    if args.next().is_some() {
        return Err(COMPARE_SECOND_FILTER_USAGE.into());
    }
    fujimod_xm1::second_filter::compare_receipts(&read(Path::new(&stock))?, &read(Path::new(&owned))?)
}

fn main() -> ExitCode {
    match run_command() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fujimod-xm1-ram-push: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../tests/common/modal_lifetime_fixture.rs"]
mod modal_lifetime_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_xm1::reset_observation::AttachPhase;
    use fujimod_xm1::run::{RunDocument, ValidatedUpdate};
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn presentation_sites_argument_admits_the_viewer_encoding_and_refuses_malformed_text() {
        const OWNED: &str = r#""after_wait":{"pc":"0x04010a40","word":"0xe1a04000"},"finish":{"pc":"0x04010b04","word":"0xe1a00004"},"front_store":{"pc":"0x04010c40","word":"0xe5c32160"},"hand_off_return":{"pc":"0x04010c10","word":"0xe8bd8010"}"#;
        let viewer = format!(r#"{{{OWNED},"published_enter":"0xea4cd0c6"}}"#);
        assert!(presentation_sites(&viewer).is_ok());
        for text in [
            String::new(),
            "{}".into(),
            format!("{{{OWNED}}}"),
            format!(r#"{{{OWNED},"published_enter":"0xe92d49f0"}}"#),
            format!(r#"{{{OWNED},"published_enter":3930902726}}"#),
            r#"{"after_wait":{"pc":"0x04010a40","word":"0xe1a04000"},"finish":{"pc":"0x04010b04","word":"0xe1a00004"},"published_enter":"0xea4cd0c6"}"#.into(),
        ] {
            assert!(presentation_sites(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn jpeg_observation_commands_reject_all_arguments() {
        for command in ["jpeg-observation-begin", "jpeg-observation-drain", "jpeg-observation-end"] {
            assert!(serde_json::from_value::<Request>(json!({"command": command})).is_ok());
            for argument in [
                json!({"range": [0, 4]}), json!({"limit": 1}), json!({"active": true}),
            ] {
                let mut value = argument;
                value["command"] = json!(command);
                assert!(serde_json::from_value::<Request>(value).is_err());
            }
        }
    }

    #[test]
    fn stack_observation_reports_only_an_observation_armed_at_boot_and_refuses_snapshots() {
        let mut server = server(&[0xeaff_fffe]);
        assert!(server.handle(request(json!({"command": "stack-observation"}))).is_err());
        let observation = fujimod_xm1::stack_observation::Request::parse(
            r#"{"stack":[10485760,10489856],"band":[10485760,10487808],"paint":43}"#).unwrap();
        server.bridge.machine.begin_stack_observation(observation).unwrap();
        let report = server.handle(request(json!({"command": "stack-observation", "restart": true}))).unwrap().unwrap();
        assert_eq!(report["request"]["stack"], json!([10485760, 10489856]));
        assert!(server.handle(request(json!({"command": "snapshot-save", "name": "before"}))).is_err());
    }

    #[test]
    fn jpeg_observation_wire_lifecycle_preserves_guest_boundary() {
        let mut server = server(&[0xeaff_fffe]);
        let before = (server.bridge.machine.instructions(), server.bridge.machine.session.board.now());
        let mut output = Vec::new();
        server.serve_io(concat!(
            "{\"command\":\"jpeg-observation-begin\"}\n",
            "{\"command\":\"jpeg-observation-drain\"}\n",
            "{\"command\":\"jpeg-observation-drain\"}\n",
            "{\"command\":\"jpeg-observation-end\"}\n",
            "{\"command\":\"finish\"}\n",
        ).as_bytes(), &mut output).unwrap();
        let responses: Vec<Value> = output.split(|byte| *byte == b'\n').filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap()).collect();
        assert_eq!(responses.len(), 6);
        assert!(responses.iter().all(|response| response["ok"] == true));
        assert_eq!(responses[1]["armed"], true);
        assert_eq!(responses[1]["range"], json!([0xfff63000u64, 0xfff6312cu64]));
        assert_eq!(responses[1]["limit"], 65536);
        for (response, active) in responses[2..5].iter().zip([true, true, false]) {
            assert_eq!(response["active"], active);
            assert_eq!(response["transactions"], json!([]));
            assert_eq!(response["omitted"], 0);
        }
        assert_eq!(responses[5]["finished"], true);
        assert_eq!((server.bridge.machine.instructions(), server.bridge.machine.session.board.now()), before);
        std::fs::remove_dir_all(&server.output).unwrap();
    }

    #[test]
    fn jpeg_observation_refuses_invalid_sequences_and_snapshot_replacement() {
        let mut server = server(&[0xeaff_fffe]);
        for command in ["jpeg-observation-drain", "jpeg-observation-end"] {
            assert!(server.handle(request(json!({"command": command}))).is_err());
        }
        server.handle(request(json!({"command": "snapshot-save", "name": "before"}))).unwrap();
        server.handle(request(json!({"command": "jpeg-observation-begin"}))).unwrap();
        for command in [
            json!({"command": "jpeg-observation-begin"}),
            json!({"command": "snapshot-save", "name": "during"}),
            json!({"command": "snapshot-restore", "name": "before"}),
            json!({"command": "snapshot-key", "name": "before", "key": "play"}),
            json!({"command": "finish"}),
        ] {
            assert!(server.handle(request(command)).is_err());
        }
        let ended = server.handle(request(json!({"command": "jpeg-observation-end"}))).unwrap().unwrap();
        assert_eq!(ended["active"], false);
        server.handle(request(json!({"command": "snapshot-restore", "name": "before"}))).unwrap();
        server.handle(request(json!({"command": "jpeg-observation-begin"}))).unwrap();
        server.handle(request(json!({"command": "jpeg-observation-end"}))).unwrap();
        assert!(server.handle(request(json!({"command": "jpeg-observation-end"}))).is_err());
    }

    #[test]
    fn jpeg_observation_does_not_replace_an_existing_bus_observer() {
        let mut server = server(&[0xeaff_fffe]);
        server.bridge.machine.session.board.transaction_watch_begin(vec![(0, 4)], 1).unwrap();
        assert!(server.handle(request(json!({"command": "jpeg-observation-begin"}))).is_err());
        assert!(server.handle(request(json!({"command": "jpeg-observation-end"}))).is_err());
        assert!(server.bridge.machine.session.board.transaction_watch_active().unwrap());
        server.bridge.machine.session.board.transaction_watch_end().unwrap();
        server.handle(request(json!({"command": "jpeg-observation-begin"}))).unwrap();
        server.handle(request(json!({"command": "jpeg-observation-end"}))).unwrap();
    }

    fn jpeg_register_program(loop_accesses: bool) -> [u32; 9] {
        [
            0xe59f_0018, 0xe3a0_102a, 0xe580_1008, 0xe590_2008,
            0xe3a0_360a, 0xe583_2000,
            if loop_accesses { 0xeaff_fffa } else { 0xeaff_fffe },
            0xe1a0_0000, 0xfff6_3000,
        ]
    }

    #[test]
    fn jpeg_observation_reports_actual_accepted_reads_and_writes_without_guest_effects() {
        let mut baseline = server(&jpeg_register_program(false));
        let mut observed = server(&jpeg_register_program(false));
        observed.handle(request(json!({"command": "jpeg-observation-begin"}))).unwrap();
        assert_eq!(baseline.bridge.machine.run(20), RunOutcome::Completed);
        assert_eq!(observed.bridge.machine.run(20), RunOutcome::Completed);
        let before = (observed.bridge.machine.instructions(), observed.bridge.machine.session.board.now());
        let batch = observed.handle(request(json!({"command": "jpeg-observation-drain"}))).unwrap().unwrap();
        assert_eq!((observed.bridge.machine.instructions(), observed.bridge.machine.session.board.now()), before);
        assert_eq!(before, (baseline.bridge.machine.instructions(), baseline.bridge.machine.session.board.now()));
        let expected = baseline.handle(request(json!({"command": "read-memory", "address": 0x00a00000, "count": 4}))).unwrap();
        let actual = observed.handle(request(json!({"command": "read-memory", "address": 0x00a00000, "count": 4}))).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(actual.unwrap()["bytes"], "2a000000");
        assert_eq!(batch["active"], true);
        assert_eq!(batch["omitted"], 0);
        let rows = batch["transactions"].as_array().unwrap();
        for (operation, pc) in [("write", 8u64), ("read", 12)] {
            assert!(rows.iter().any(|row| row["operation"] == operation && row["pc"] == pc
                && row["cpu"] == 0 && row["address"] == 0xfff63008u64 && row["size"] == 4
                && row["value"] == 42 && row["accepted"] == true
                && row["tick"].as_u64().is_some_and(|tick| tick <= before.1)));
        }
        assert!(rows.iter().all(|row| row["address"] == 0xfff63008u64));
        let tail = observed.handle(request(json!({"command": "jpeg-observation-end"}))).unwrap().unwrap();
        assert_eq!(tail["transactions"], json!([]));
        assert_eq!(tail["omitted"], 0);
    }

    #[test]
    fn jpeg_observation_reports_overflow_without_hiding_omitted_transactions() {
        let mut server = server(&jpeg_register_program(true));
        server.handle(request(json!({"command": "jpeg-observation-begin"}))).unwrap();
        assert_eq!(server.bridge.machine.run(200_000), RunOutcome::Completed);
        let batch = server.handle(request(json!({"command": "jpeg-observation-end"}))).unwrap().unwrap();
        assert_eq!(batch["transactions"].as_array().unwrap().len(), 65536);
        assert!(batch["omitted"].as_u64().is_some_and(|omitted| omitted > 0));
    }

    #[test]
    fn jpeg_observation_terminal_failure_allows_end_but_not_begin_or_drain() {
        let mut server = server(&jpeg_register_program(false));
        server.handle(request(json!({"command": "jpeg-observation-begin"}))).unwrap();
        assert_eq!(server.bridge.machine.run(20), RunOutcome::Completed);
        server.bridge.machine.failure = Some("synthetic terminal fault".into());
        let before = (server.bridge.machine.instructions(), server.bridge.machine.session.board.now());
        for command in ["jpeg-observation-begin", "jpeg-observation-drain"] {
            assert!(server.handle(request(json!({"command": command}))).is_err());
        }
        let batch = server.handle(request(json!({"command": "jpeg-observation-end"}))).unwrap().unwrap();
        assert_eq!(batch["active"], false);
        assert!(!batch["transactions"].as_array().unwrap().is_empty());
        assert_eq!((server.bridge.machine.instructions(), server.bridge.machine.session.board.now()), before);
        assert!(server.handle(request(json!({"command": "idle", "instructions": 1}))).is_err());
        assert_eq!(server.bridge.machine.failure.as_deref(), Some("synthetic terminal fault"));
    }

    #[test]
    fn jpeg_observation_eof_stops_observer_and_preserves_tail_in_receipt() {
        let mut server = server(&[0xeaff_fffe]);
        let mut output = Vec::new();
        server.serve_io(b"{\"command\":\"jpeg-observation-begin\"}\n".as_slice(), &mut output).unwrap();
        let receipt: Value = serde_json::from_slice(
            &std::fs::read(server.output.join("emulator-session.json")).unwrap()).unwrap();
        assert!(receipt["bridge_error"].is_string());
        assert_eq!(receipt["jpeg_observation_tail"]["active"], false);
        assert_eq!(receipt["jpeg_observation_tail"]["transactions"], json!([]));
        assert_eq!(receipt["jpeg_observation_tail"]["omitted"], 0);
        assert!(!server.bridge.machine.session.board.transaction_watch_active().unwrap());
        std::fs::remove_dir_all(&server.output).unwrap();
    }

    #[test]
    fn nand_read_request_validates_row_count() {
        let request: Request = serde_json::from_str(r#"{"command":"nand-read","first":60160,"count":64}"#).unwrap();
        assert!(matches!(request, Request::NandRead { first: RowAddress(60160), count } if count.get() == 64));
        for count in [0, 65] {
            assert!(serde_json::from_str::<Request>(&format!(r#"{{"command":"nand-read","first":0,"count":{count}}}"#)).is_err());
        }
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    #[serde(rename_all = "kebab-case")]
    enum ProgressState {
        Completed,
        DrainRequired,
    }

    #[derive(Deserialize)]
    struct Phase {
        position: PhysicalShutterPosition,
        started: u64,
        finished: u64,
        started_tick: u64,
        finished_tick: u64,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    struct ObservedHit {
        sequence: CaptureCursor,
        instructions: u64,
    }

    #[derive(Deserialize)]
    struct Snapshot {
        instructions: u64,
    }

    #[derive(Deserialize)]
    struct Response {
        ok: bool,
        message: Option<String>,
        protocol: Option<u32>,
        state: Option<ProgressState>,
        armed: Option<bool>,
        enabled: Option<bool>,
        views: Option<WatchViews>,
        current_phase: Option<u8>,
        instructions: Option<u64>,
        usb_connected: Option<bool>,
        tick: Option<u64>,
        intended_endpoint_tick: Option<u64>,
        next: Option<CaptureCursor>,
        from: Option<CaptureCursor>,
        acknowledged: Option<CaptureCursor>,
        pending: Option<usize>,
        #[serde(default)]
        hits: Vec<ObservedHit>,
        snapshot: Option<Snapshot>,
        boundary_complete: Option<bool>,
        finished: Option<bool>,
        phases: Option<Vec<Phase>>,
        path: Option<PathBuf>,
        scanout_evidence: Option<ScanoutEvidenceReceipt>,
    }

    #[derive(Deserialize)]
    struct Boundary {
        instructions: u64,
        failure: Option<String>,
    }

    #[derive(Deserialize)]
    struct Screenshot {
        path: PathBuf,
        scanout_evidence: ScanoutEvidenceReceipt,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    struct ArtifactReceipt {
        path: PathBuf,
        sha256: String,
        bytes: usize,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    struct ScanoutEvidenceReceipt {
        metadata: ArtifactReceipt,
        source_bytes: ArtifactReceipt,
    }

    #[derive(Deserialize)]
    struct CaptureMetadataReceipt {
        schema: u32,
        node: String,
        instance: usize,
        instructions: u64,
        pixels: CapturedPixelsReceipt,
        png: ArtifactReceipt,
        source_bytes: ArtifactReceipt,
        source_planes: Vec<SourcePlaneReceipt>,
        native_scanout_state: NativeScanoutReceipt,
        native_frame_state: NativeFrameReceipt,
    }

    #[derive(Deserialize)]
    struct CapturedPixelsReceipt {
        width: usize,
        height: usize,
        rgb_bytes: usize,
        rgb_sha256: String,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "kebab-case")]
    enum PlaneKindReceipt {
        Main,
        Graphics { layer: usize, channel: usize },
    }

    #[derive(Deserialize)]
    struct SourcePlaneReceipt {
        #[serde(flatten)]
        kind: PlaneKindReceipt,
        native_source_address: u64,
        offset: usize,
        bytes: usize,
    }

    #[derive(Deserialize)]
    struct NativeScanoutReceipt {
        instances: Vec<NativeInstanceReceipt>,
    }

    #[derive(Deserialize)]
    struct NativeInstanceReceipt {
        instance: usize,
        registers: BTreeMap<String, String>,
        written_offsets: Vec<String>,
    }

    #[derive(Deserialize)]
    struct NativeFrameReceipt {
        instance: usize,
        width: usize,
        height: usize,
        graphics: Vec<NativeGraphicsReceipt>,
        rectangles: Vec<NativeRectangleReceipt>,
    }

    #[derive(Deserialize)]
    struct NativeGraphicsReceipt {
        source: String,
        width: usize,
        height: usize,
        origin: [usize; 2],
        stride_bytes: usize,
        captured_bytes: usize,
        alpha_field: usize,
    }

    #[derive(Deserialize)]
    struct NativeRectangleReceipt {
        index: usize,
        luma: usize,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    #[serde(transparent)]
    struct ModelTicks(u64);

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    #[serde(transparent)]
    struct InstructionPhase(u64);

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    struct StoppedTimeline {
        now: ModelTicks,
        phase: InstructionPhase,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    struct ModelClock {
        timeline: StoppedTimeline,
    }

    #[derive(Deserialize)]
    struct Receipt {
        bridge_error: Option<String>,
        capture_evidence_error: Option<String>,
        boundary: Boundary,
        screenshots: Vec<Screenshot>,
    }

    fn server(program: &[u32]) -> Server {
        server_with(program, RendezvousInputs::DialPush)
    }

    fn server_with(program: &[u32], rendezvous: RendezvousInputs) -> Server {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let document = RunDocument::parse(include_bytes!("../data/xm1-150.json")).unwrap();
        let mut rom = vec![0; 16384];
        for (index, word) in program.iter().enumerate() {
            rom[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        let update = ValidatedUpdate(vec![0xff; document.update_flash_offset + 2048]);
        let mut session = run::open(&document, &update, &rom).unwrap();
        session.board.set_execution_policy(document.execution_policy.into()).unwrap();
        let machine = Machine::new(document, session).unwrap();
        let table = &machine.document.firmware.key_table;
        for (code, binding, interrupt) in [
            (7u32, &machine.document.firmware.shutter.half, 31u16),
            (8, &machine.document.firmware.shutter.full, 33),
        ] {
            let mut descriptor = [0; 28];
            descriptor[..4].copy_from_slice(&code.to_le_bytes());
            descriptor[9] = 4;
            descriptor[12..16].copy_from_slice(&u32::from(binding.pad.pin).to_le_bytes());
            descriptor[16..18].copy_from_slice(&1u16.to_le_bytes());
            descriptor[18..20].copy_from_slice(&interrupt.to_le_bytes());
            machine.session.board.write_physical(table.base.0 + binding.row.get() * table.row_bytes, &descriptor).unwrap();
        }
        // Under Bazel, TEST_TMPDIR is fresh for each run. Elsewhere the process id alone can repeat
        // in a persistent TMPDIR, and nand-export refuses an existing artifact, so the clock keeps
        // each server's directory new.
        let base = std::env::var_os("TEST_TMPDIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let output = base.join(format!("capture-stream-{}-{started}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
        Server {
            bridge: Ff80::new(machine, rendezvous),
            attachment: Attachment { pre_attach: Value::Null, device: Vec::new(), configuration: Vec::new() },
            checkpoint: Value::Null,
            key: BootKey { key: BootIdentity::new(b"", b"", b"", b"", None, b"synthetic-capture").key(), inputs: Value::Null },
            root: output.clone(), output, sd_card_image: None,
            screenshots: Vec::new(), watch: None, preservation: None,
            jpeg_observation: None, jpeg_observation_tail: None,
            key_log: Vec::new(), requests: RequestProfile::default(),
            rendezvous, pending_capture: None,
            pending_key: None,
            capture_evidence_error: None, snapshots: BTreeMap::new(),
            nand_template: CommittedImage::parse(&CommittedImage::compose(&[0; 2048], &BTreeMap::new()).unwrap()).unwrap(),
            nand_source: NandSourceKind::InitialSeeded,
            modal_request: None,
            installed_observation: None,
            ram_capture: RamCapture::Disabled,
            presentation_sites: None,
            powered_off: false,
            switched_off: None,
            released_hits: None,
            sd_boot: None,
        }
    }

    #[test]
    fn nand_export_reboots_exact_partial_rows_spare_holes_and_calibration() {
        use fujimod_emulator_devices::parts::nand::Overlay;
        let mut first = server(&[0xeaff_fffe]);
        let medium_name = first.bridge.machine.document.nand.clone();
        let mut nand = first.bridge.machine.session.nand_medium(&medium_name.0).unwrap().with_inputs(
            vec![Overlay { offset: 66 * 2048, bytes: vec![0x93; 2048].into() },
                Overlay { offset: 0x381 * 64 * 2048, bytes: vec![0x7b; 2048].into() }],
            BTreeMap::from([(66, vec![0x37; 512]), (67, vec![0x51; 32])]),
        ).unwrap();
        nand.program(65, &vec![0x29; 2048], &vec![0xa7; 512]).unwrap();
        nand.erase(128).unwrap();
        first.nand_template = CommittedImage::from_medium(&nand).unwrap();
        first.bridge.machine.session.retain_nand(&medium_name.0, nand.clone()).unwrap();
        assert_eq!(first.bridge.machine.run(7), RunOutcome::Completed);
        let before = first.bridge.machine.session.board.fingerprint().unwrap();
        let response = first.handle(request(json!({"command":"nand-export","label":"reboot-0001"}))).unwrap().unwrap();
        assert_eq!(response["status"], "exported");
        assert_eq!(response["boundary"], response["after"]);
        assert_eq!(before, first.bridge.machine.session.board.fingerprint().unwrap());
        let artifact = read(Path::new(response["artifact"]["path"].as_str().unwrap())).unwrap();
        assert_eq!(response["artifact"]["sha256"], sha256(&artifact));
        assert_eq!(response["artifact"]["bytes"], artifact.len());
        let document = RunDocument::parse(include_bytes!("../data/xm1-150.json")).unwrap();
        let inputs = Inputs {
            document_bytes: include_bytes!("../data/xm1-150.json").to_vec(),
            update: vec![0xff; document.update_flash_offset + 2048],
            boot_rom: vec![0; 16384],
            nand: BootSource::FullCommitted(CommittedImage::parse(&artifact).unwrap()), card: None,
        };
        let (reboot, template) = inputs.into_machine().unwrap();
        assert_eq!(reboot.instructions(), 0);
        let retained = reboot.session.nand_medium(&reboot.document.nand.0).unwrap();
        assert_eq!(retained.fingerprint(), nand.fingerprint());
        for row in [0, 64, 65, 66, 67, 127, 128, 191, 192, 0x381 * 64] {
            let mut expected = vec![0; 2048];
            let mut actual = vec![0; 2048];
            nand.read(row * 2048, &mut expected).unwrap();
            retained.read(row * 2048, &mut actual).unwrap();
            assert_eq!(actual, expected, "row {row}");
        }
        let mut second = server(&[0xeaff_fffe]);
        second.bridge.machine = reboot;
        second.nand_source = NandSourceKind::FullCommitted;
        second.nand_template = template;
        let response2 = second.handle(request(json!({"command":"nand-export","label":"reboot-0002"}))).unwrap().unwrap();
        let artifact2 = read(Path::new(response2["artifact"]["path"].as_str().unwrap())).unwrap();
        assert_ne!(response["artifact"]["path"], response2["artifact"]["path"]);
        assert_eq!(artifact, artifact2);
        assert_eq!(response2["source_kind"], "full-committed");
        let mut wrong = Inputs {
            document_bytes: include_bytes!("../data/xm1-150.json").to_vec(),
            update: vec![0xff; document.update_flash_offset + 2048],
            boot_rom: vec![0; 16384],
            nand: BootSource::FullCommitted(CommittedImage::parse(&artifact).unwrap()), card: None,
        };
        wrong.update[document.update_flash_offset] = 0;
        assert!(wrong.machine().is_err());
        let mut image: Value = serde_json::from_reader(flate2::read::GzDecoder::new(artifact.as_slice())).unwrap();
        image["geometry"]["spare_bytes"] = json!(64);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        serde_json::to_writer(&mut encoder, &image).unwrap();
        assert!(CommittedImage::parse(&encoder.finish().unwrap()).is_err());
    }

    #[test]
    fn nand_full_physical_image_imports_all_committed_erased_rows() {
        use fujimod_xm1::nand_image::{PAGE_BYTES, SPARE_BYTES};
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let pages = (0..65536).map(|row| (row, (vec![0xff; PAGE_BYTES], vec![0xff; SPARE_BYTES]))).collect();
        let bytes = CommittedImage::compose(&[0; 2048], &pages).unwrap();
        drop(pages);
        let document = RunDocument::parse(include_bytes!("../data/xm1-150.json")).unwrap();
        let inputs = Inputs {
            document_bytes: include_bytes!("../data/xm1-150.json").to_vec(),
            update: vec![0xff; document.update_flash_offset + 2048],
            boot_rom: vec![0; 16384],
            nand: BootSource::FullCommitted(CommittedImage::parse(&bytes).unwrap()), card: None,
        };
        let (machine, template) = inputs.into_machine().unwrap();
        assert_eq!(machine.instructions(), 0);
        let nand = machine.session.nand_medium(&machine.document.nand.0).unwrap();
        let fingerprint = nand.fingerprint();
        assert_eq!(fingerprint["pages"].as_array().unwrap().len(), 65536);
        assert_eq!(fingerprint["written_spare"].as_array().unwrap().len(), 65536);
        let mut data = [0; PAGE_BYTES];
        let mut spare = [0; SPARE_BYTES];
        for row in 0..65536 {
            nand.read(u64::from(row) * PAGE_BYTES as u64, &mut data).unwrap();
            nand.read_spare(row, &mut spare).unwrap();
            assert_eq!(data, [0xff; PAGE_BYTES]);
            assert_eq!(spare, [0xff; SPARE_BYTES]);
        }
        let exported = template.export(&nand).unwrap();
        assert_eq!(exported, bytes);
    }

    #[test]
    fn nand_export_failed_publication_cleans_temporary_and_allows_label_retry() {
        let mut server = server(&[0xeaff_fffe]);
        let destination = server.output.join("nand-retry.nand.gz");
        std::fs::create_dir_all(&destination).unwrap();
        assert!(server.handle(request(json!({"command":"nand-export","label":"retry"}))).is_err());
        let entries: Vec<_> = std::fs::read_dir(&server.output).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("nand-retry.nand.gz")]);
        std::fs::remove_dir(&destination).unwrap();
        let exported = server.handle(request(json!({"command":"nand-export","label":"retry"}))).unwrap().unwrap();
        assert_eq!(exported["status"], "exported");
        let original = read(&destination).unwrap();
        assert!(server.handle(request(json!({"command":"nand-export","label":"retry"}))).is_err());
        assert_eq!(read(&destination).unwrap(), original);
        assert_eq!(std::fs::read_dir(&server.output).unwrap().count(), 1);
    }

    /// Core 0 runs two NOPs into the stock power-off self-branch.
    fn reaching_power_off_terminal() -> Server {
        let server = server(&[0xeaff_fffe]);
        let code: Vec<u8> = [0xe1a0_0000u32, 0xe1a0_0000, 0xeaff_fffe].iter().flat_map(|word| word.to_le_bytes()).collect();
        server.bridge.machine.session.board.write_physical(0x00ec5810, &code).unwrap();
        server.bridge.machine.session.board.write_register(0, fujimod_emulator_cpu::Register::Pc, 0x00ec5810).unwrap();
        server
    }

    #[test]
    fn power_off_at_the_stock_terminal_admits_reads_and_nand_export_only() {
        let mut server = reaching_power_off_terminal();
        let off = server.handle(request(json!({"command":"power-off","budget_instructions":1_000_000}))).unwrap().unwrap();
        assert!(off["terminal"].as_u64().unwrap() > off["switched"].as_u64().unwrap());
        assert!(server.handle(request(json!({"command":"idle","instructions":10}))).is_err());
        assert!(server.handle(request(json!({"command":"power-off","budget_instructions":1_000_000}))).is_err());
        assert!(server.handle(request(json!({"command":"read-memory","address":0x00ec5818,"count":4}))).unwrap().is_some());
        let exported = server.handle(request(json!({"command":"nand-export","label":"power-off"}))).unwrap().unwrap();
        assert_eq!(exported["status"], "exported");
    }

    #[test]
    fn power_off_that_misses_the_terminal_is_refused_and_not_terminal() {
        let mut server = server(&[0xeaff_fffe]);
        assert!(server.handle(request(json!({"command":"power-off","budget_instructions":2_000_000}))).is_err());
        assert!(server.handle(request(json!({"command":"idle","instructions":10}))).unwrap().is_some());
    }

    #[test]
    fn after_the_switch_the_end_of_the_supply_is_a_failed_transfer() {
        // Sets the power hold, releases it and waits.
        let mut server = server(&[
            0xe59f_0010, 0xe3a0_1001, 0xe580_1000, 0xe3a0_1000, 0xe580_1000, 0xeaff_fffe, 0xfff8_8084,
        ]);
        let switched = server.handle(request(json!({"command":"switch-off"}))).unwrap().unwrap();
        assert!(server.handle(request(json!({"command":"idle-ticks","ticks":200_000}))).is_err());
        let read = request(json!({"command":"transfer","transfer":"bulk-in","endpoint":0x81,"count":8}));
        assert!(server.handle(read).unwrap().unwrap()["failed"].is_string());
        let clock = server.handle(request(json!({"command":"board-clock"}))).unwrap().unwrap();
        assert_eq!(clock["supply_ended"], true);
        assert!(clock["tick"].as_u64().unwrap() > switched["tick"].as_u64().unwrap());
        assert!(server.handle(request(json!({"command":"finish"}))).unwrap().is_none());
    }

    #[test]
    fn a_supply_that_ends_without_the_switch_stays_an_error() {
        let mut server = server(&[0xeaff_fffe]);
        server.bridge.machine.failure = Some("supply off".into());
        assert!(server.handle(request(json!({"command":"transfer","transfer":"bulk-in","endpoint":0x81,"count":8}))).is_err());
    }

    #[test]
    fn nand_export_stays_refused_after_another_machine_failure() {
        let mut server = server(&[0xeaff_fffe]);
        server.bridge.machine.failure = Some("synthetic strict stop".into());
        assert!(server.handle(request(json!({"command":"nand-export","label":"failed"}))).is_err());
    }

    #[test]
    fn nand_export_refuses_busy_and_incomplete_mutation_without_execution() {
        let mut busy = server(&[
            0xe59f0018, 0xe3a01001, 0xe5801000, 0xe59f1010,
            0xe580101c, 0xe59f100c, 0xe5801008, 0xeafffffe,
            0xfff52000, 0xff007000, 0x800007,
        ]);
        assert_eq!(busy.bridge.machine.run(7), RunOutcome::Completed);
        let before = busy.bridge.machine.session.board.fingerprint().unwrap();
        let response = busy.handle(request(json!({"command":"nand-export","label":"busy"}))).unwrap().unwrap();
        assert_eq!(response, json!({"status":"refused","reason":"busy"}));
        assert_eq!(before, busy.bridge.machine.session.board.fingerprint().unwrap());
        let mut changing = rendezvous_server(0x04, RendezvousInputs::DialPush);
        changing.bridge.advance(100).unwrap();
        let before = changing.bridge.machine.session.board.fingerprint().unwrap();
        let response = changing.handle(request(json!({"command":"nand-export","label":"changing"}))).unwrap().unwrap();
        assert_eq!(response, json!({"status":"refused","reason":"mutation"}));
        assert_eq!(before, changing.bridge.machine.session.board.fingerprint().unwrap());
    }

    #[test]
    fn nand_boot_sources_and_export_labels_are_closed() {
        for (adjustment, records, committed, fresh) in [
            (true,false,true,true), (false,true,true,true), (false,false,true,false), (false,false,false,true),
        ] {
            assert!(validate_sources(adjustment, records, committed, fresh).is_err());
        }
        assert!(validate_sources(true, true, false, false).is_ok());
        assert!(validate_sources(false, false, true, true).is_ok());
        for label in ["", "../escape", "UPPER", &"x".repeat(65)] {
            assert!(serde_json::from_value::<Request>(json!({"command":"nand-export","label":label})).is_err());
        }
        let identity = |bytes: &[u8]| BootIdentity::new(b"run",b"dat",b"rom",b"",None,b"reset").with_committed_nand(Some(bytes));
        assert_ne!(identity(b"first").key(), identity(b"second").key());
        assert_eq!(identity(b"first").document()["committed_nand"], sha256(b"first"));
        assert!(identity(b"first").document()["adjustment_nand"].is_null());
    }

    #[test]
    fn cable_round_trip_changes_modeled_connection_without_advancing_guest() {
        let mut server = server(&[0xeaff_fffe]);
        let before = (server.bridge.machine.instructions(), server.bridge.machine.session.board.now());
        let (responses, receipt) = exchange(&mut server,
            "{\"command\":\"cable\",\"connected\":true}\n{\"command\":\"cable\",\"connected\":false}\n{\"command\":\"cable\",\"connected\":true}\n{\"command\":\"finish\"}\n");
        assert!(responses.iter().all(|response| response.ok));
        assert_eq!(responses.iter().filter_map(|response| response.usb_connected).collect::<Vec<_>>(), [true, false, true]);
        let usb = &server.bridge.machine.document.usb.0;
        assert_eq!(server.bridge.machine.session.usb_status(usb).unwrap()["connected"].as_bool(), Some(true));
        assert_eq!((server.bridge.machine.instructions(), server.bridge.machine.session.board.now()), before);
        assert!(receipt.bridge_error.is_none());
    }

    /// The test's televisions, by name; `televisions.json` states their provenance.
    fn televisions() -> BTreeMap<String, String> {
        let document: Value = serde_json::from_str(include_str!("../data/televisions.json")).unwrap();
        serde_json::from_value(document["sets"].clone()).unwrap()
    }

    #[test]
    fn the_guest_reads_every_block_of_each_plugged_television() {
        const OUTPUT: u64 = 0x0020_0000;
        for (name, blocks) in televisions() {
            let bytes = hex_field(&blocks).unwrap();
            // For each block: segment, offset, wait for the end bits of 0xfff76250, then one byte from each word.
            let mut server = server(&[
                0xe59f_0060, 0xe59f_5060, 0xe59f_6060, 0xe59f_8060, 0xe3a0_7000, 0xe3a0_10c6, 0xe580_1248, 0xe1a0_10a7,
                0xe580_1310, 0xe207_1001, 0xe1a0_1381, 0xe580_1314, 0xe590_1250, 0xe311_0006, 0x0aff_fffc, 0xe580_1250,
                0xe3a0_2000, 0xe795_1102, 0xe4c6_1001, 0xe282_2001, 0xe352_0080, 0x1aff_fffa, 0xe287_7001, 0xe157_0008,
                0x1aff_ffeb, 0xeaff_fffe, 0xfff7_6000, 0xfff7_7200, OUTPUT as u32, bytes.len() as u32 / 128,
            ]);
            server.handle(request(json!({"command": "television-in", "blocks": blocks}))).unwrap();
            server.bridge.advance(100_000).unwrap();
            assert_eq!(server.bridge.machine.read(OUTPUT, bytes.len()).unwrap(), bytes, "{name}");
        }
    }

    #[test]
    fn the_detection_pin_and_the_receiver_change_together() {
        // r2 and r3 hold 0xfff89014 and 0xfff7637c as last read.
        let mut server = server(&[
            0xe59f_000c, 0xe59f_100c, 0xe590_2000, 0xe591_3000, 0xeaff_fffc, 0xfff8_9014, 0xfff7_637c,
        ]);
        let mut seen = |command: Value| {
            server.handle(request(command)).unwrap();
            server.bridge.advance(1_000).unwrap();
            let register = |index| server.bridge.machine.session.board
                .read_register(0, fujimod_emulator_cpu::Register::Arm32(fujimod_emulator_cpu::arm::Register::R(index))).unwrap();
            (register(2) >> 1 & 1, register(3) >> 6 & 1)
        };
        let blocks = &televisions()["interlaced-60"];
        assert_eq!(seen(json!({"command": "television-out"})), (1, 0));
        assert_eq!(seen(json!({"command": "television-in", "blocks": blocks, "answer": "silent"})), (0, 1));
        assert_eq!(seen(json!({"command": "television-out"})), (1, 0));
        assert_eq!(seen(json!({"command": "television-in", "blocks": blocks, "answer": {"failing": 2}})), (0, 1));
        assert_eq!(server.key_log.len(), 4);
    }

    #[test]
    fn a_second_television_or_a_broken_block_is_refused() {
        let mut server = server(&[0xeaff_fffe]);
        let blocks = &televisions()["one-block"];
        assert!(server.handle(request(json!({"command": "television-in", "blocks": &blocks[2..]}))).is_err());
        server.handle(request(json!({"command": "television-in", "blocks": blocks}))).unwrap();
        assert!(server.handle(request(json!({"command": "television-in", "blocks": blocks}))).is_err());
    }

    #[test]
    fn active_capture_refuses_cable_mutation() {
        let mut server = server(&[0xeaff_fffe]);
        let usb = server.bridge.machine.document.usb.0.clone();
        let before = server.bridge.machine.session.usb_status(&usb).unwrap();
        let (responses, receipt) = exchange(&mut server,
            "{\"command\":\"capture-observation-begin\"}\n{\"command\":\"cable\",\"connected\":true}\n{\"command\":\"finish\"}\n");
        assert_eq!(responses.iter().map(|response| response.ok).collect::<Vec<_>>(), [true, true, false, true]);
        assert_eq!(server.bridge.machine.session.usb_status(&usb).unwrap(), before);
        assert!(receipt.bridge_error.is_none());
    }

    #[test]
    fn ui_state_observes_pending_mode_without_advancing_or_writing_ram() {
        let mut server = server(&[0xeaff_fffe]);
        let mode = [4u32, 5, 3, 3, 5, 1, 0, 0, 1, 1];
        for (index, word) in mode.into_iter().enumerate() {
            server.bridge.machine.session.board.write_physical(0x9500ec + 4 * index as u64, &word.to_le_bytes()).unwrap();
        }
        let before = (server.bridge.machine.instructions(), server.bridge.machine.session.board.now());
        let mut before_ram = [0; 40];
        server.bridge.machine.session.board.read_physical(0x9500ec, &mut before_ram).unwrap();
        let response = server.handle(request(json!({"command": "ui-state"}))).unwrap().unwrap();
        let view: fujimod_xm1::application_observation::RawView = serde_json::from_value(response["source_mode"].clone()).unwrap();
        assert!(view.agrees());
        assert_eq!(view.words().collect::<Vec<_>>(), mode);
        assert_eq!(response["instructions"].as_u64(), Some(before.0));
        assert_eq!(response["tick"].as_u64(), Some(before.1));
        assert_eq!((server.bridge.machine.instructions(), server.bridge.machine.session.board.now()), before);
        let mut after_ram = [0; 40];
        server.bridge.machine.session.board.read_physical(0x9500ec, &mut after_ram).unwrap();
        assert_eq!(after_ram, before_ram);
    }

    fn exchange(server: &mut Server, input: &str) -> (Vec<Response>, Receipt) {
        exchange_bytes(server, input.as_bytes())
    }

    fn exchange_bytes(server: &mut Server, input: &[u8]) -> (Vec<Response>, Receipt) {
        let mut output = Vec::new();
        server.serve_io(input, &mut output).unwrap();
        let responses = output.split(|byte| *byte == b'\n').filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap()).collect();
        let receipt = serde_json::from_slice(&std::fs::read(server.output.join("emulator-session.json")).unwrap()).unwrap();
        std::fs::remove_dir_all(&server.output).unwrap();
        (responses, receipt)
    }

    fn request(value: Value) -> Request {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn snapshot_key_rewinds_to_the_saved_guest_and_clears_a_terminal_stop() {
        let mut server = server(&[0xe2800001, 0xeafffffd]);
        assert_eq!(server.bridge.machine.run(1000), RunOutcome::Completed);
        let saved = server.handle(request(json!({"command": "snapshot-save", "name": "n0"}))).unwrap().unwrap();
        let at_save = saved["instructions"].as_u64().unwrap();
        assert_eq!(server.bridge.machine.run(1000), RunOutcome::Completed);
        server.bridge.machine.failure = Some("synthetic terminal fault".into());
        assert!(server.handle(request(json!({"command": "snapshot-save", "name": "n1"}))).is_err());
        let pressed = server.handle(request(json!({"command": "snapshot-key", "name": "n0", "key": "up"}))).unwrap().unwrap();
        assert_eq!(pressed["cleared_failure"], "synthetic terminal fault");
        assert_eq!(server.bridge.machine.instructions(), at_save + pressed["instructions"].as_u64().unwrap());
        let again = server.handle(request(json!({"command": "snapshot-key", "name": "n0", "key": "up"}))).unwrap().unwrap();
        assert_eq!(again["instructions"], pressed["instructions"]);
        let restored = server.handle(request(json!({"command": "snapshot-restore", "name": "n0"}))).unwrap().unwrap();
        assert_eq!(restored["instructions"].as_u64(), Some(at_save));
        assert_eq!(server.bridge.machine.instructions(), at_save);
        server.handle(request(json!({"command": "snapshot-drop", "name": "n0"}))).unwrap();
        assert!(server.handle(request(json!({"command": "snapshot-key", "name": "n0", "key": "up"}))).is_err());
    }

    #[test]
    fn a_stopped_guest_answers_trace_hits_but_no_other_request_until_restored() {
        let mut server = server(&[0xeafffffe]);
        server.handle(request(json!({"command": "snapshot-save", "name": "n0"}))).unwrap();
        server.bridge.machine.failure = Some("synthetic terminal fault".into());
        assert!(server.handle(request(json!({"command": "trace-hits", "from": 0}))).is_ok());
        assert!(server.handle(request(json!({"command": "read-memory", "address": 0, "count": 4}))).is_err());
        let restored = server.handle(request(json!({"command": "snapshot-restore", "name": "n0"}))).unwrap().unwrap();
        assert_eq!(restored["cleared_failure"], "synthetic terminal fault");
        assert!(server.handle(request(json!({"command": "read-memory", "address": 0, "count": 4}))).is_ok());
    }

    #[test]
    fn snapshots_refuse_an_armed_watch() {
        let mut server = server(&[0xeafffffe]);
        server.handle(request(json!({"command": "watch-begin", "ranges": [[0x01467588u64, 0x01467840u64]], "limit": 16}))).unwrap();
        assert!(server.handle(request(json!({"command": "snapshot-save", "name": "n0"}))).is_err());
    }

    #[test]
    fn snapshot_requests_refuse_malformed_names_and_keys() {
        assert!(serde_json::from_value::<Request>(json!({"command": "snapshot-save", "name": "N0"})).is_err());
        assert!(serde_json::from_value::<Request>(json!({"command": "snapshot-save", "name": ""})).is_err());
        assert!(serde_json::from_value::<Request>(json!({"command": "snapshot-key", "name": "n0", "key": "shutter"})).is_err());
    }

    #[test]
    fn installed_watch_stream_preserves_all_evidence_after_terminal_failure_without_execution() {
        let mut server = server(&[0xeafffffe]);
        let begin = modal_lifetime_fixture::request(false);
        let write_image = |start: u64, bytes: &Value| {
            let bytes: Vec<u8> = serde_json::from_value(bytes.clone()).unwrap();
            server.bridge.machine.session.board.write_physical(start, &bytes).unwrap();
        };
        write_image(u64::from(modal_lifetime_fixture::STOCK), &begin["stock"]);
        for image in begin["context_sources"].as_array().unwrap().iter()
            .chain(begin["lifetime"]["readonly"].as_array().unwrap()) {
            write_image(image["start"].as_u64().unwrap(), &image["bytes"]);
        }
        let begin = serde_json::from_value(begin).unwrap();
        server.handle(Request::ModalObservationBegin(begin)).unwrap();
        let resident = u64::from(modal_lifetime_fixture::RUNTIME) + 0x800;
        for index in 0..3u64 {
            server.bridge.machine.session.board.write_physical(
                resident + index * 4, &(index as u32 + 1).to_le_bytes()).unwrap();
        }
        let expected_rows: Vec<Value> = (0..3u64).map(|index| {
            let address = resident + index * 4;
            json!({"source": "host-write", "physical": address, "address": address, "size": 4,
                "core": null, "pc": null, "instructions": null, "tick": null})
        }).collect();
        let mut digest_input = Vec::new();
        for row in &expected_rows {
            digest_input.extend_from_slice(&serde_json::to_vec(row).unwrap());
            digest_input.push(b'\n');
        }
        let expected_digest = crate::bridge::sha256(&digest_input);
        server.bridge.machine.failure = Some("synthetic terminal fault".into());
        let instructions = server.bridge.machine.instructions();
        let mut output = Vec::new();
        server.serve_io(b"{\"command\":\"watch-state\"}\n{\"command\":\"watch-state\"}\n".as_slice(),
            &mut output).unwrap();
        let responses: Vec<Value> = output.split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty()).map(|line| serde_json::from_slice(line).unwrap()).collect();
        assert_eq!(responses.len(), 3);
        for response in &responses[1..] {
            assert_eq!(response["ok"], true);
            assert_eq!(response["enabled"], true);
            assert_eq!(response["views"], "fixed");
            assert_eq!(response["record_count"], 3);
            assert_eq!(response["records_sha256"], expected_digest.as_str());
            assert_eq!(response["records"], json!(expected_rows));
        }
        assert_eq!(responses[1], responses[2]);
        assert_eq!(server.bridge.machine.instructions(), instructions);
        let receipt: Value = serde_json::from_slice(
            &std::fs::read(server.output.join("emulator-session.json")).unwrap()).unwrap();
        assert_eq!(receipt["request_profile"]["kinds"]["watch-state"]["requests"], 2);
        assert_eq!(receipt["capture_evidence_error"], Value::Null);
        assert_eq!(receipt["boundary"]["failure"], "synthetic terminal fault");
        assert_eq!(receipt["boundary"]["instructions"], instructions);
        std::fs::remove_dir_all(&server.output).unwrap();
    }

    #[test]
    fn display_key_fails_a_later_presentation_and_retains_the_acknowledged_key() {
        use fujimod_emulator_cpu::{Register, arm};
        // Original synthetic ADC scanner and presentation caller, A32 little-endian.
        let program = [
            0xe59fa11c, 0xe3a00008, 0xe58a0004, 0xe3a00c02, 0xe58a0008, 0xe3a00902, 0xe3800005, 0xe58a0000,
            0xe59fc100, 0xe3a05603, 0xe3a00000, 0xe5850000, 0xe2856004, 0xe5860000, 0xe59a0054, 0xe3a01b01,
            0xe2411001, 0xe1500001, 0x03a02000, 0x13a02001, 0xe5cc2000, 0xe5953000, 0xe3530000, 0x0a000002,
            0xe3530003, 0x0a000013, 0xeafffff2, 0xe3520001, 0x1afffff0, 0xe3a03003, 0xe5853000, 0xe59fb0a8,
            0xe59fd0a8, 0xe28fe004, 0xe59f30a4, 0xe12fff13, 0xe3a00000, 0xe28fe004, 0xe59f3098, 0xe12fff13,
            0xe28fe008, 0xe59f3090, 0xe3a04000, 0xe12fff13, 0xe59f9088, 0xeaffffdf, 0xe2599001, 0x1affffdd,
            0xe3a03004, 0xe5853000, 0xe59f4074, 0xe1a0e004, 0xe59f4070, 0xe12fff14, 0xe28fe004, 0xe59f4068,
            0xe12fff14, 0xe59fb064, 0xe59fd064, 0xe28fe004, 0xe59f303c, 0xe12fff13, 0xe3a00001, 0xe28fe004,
            0xe59f3030, 0xe12fff13, 0xe28fe008, 0xe59f3028, 0xe3a04001, 0xe12fff13, 0xe3a03005, 0xe5853000,
            0xeaffffc4, 0xfff8a000, 0x00828365, 0x00a01000, 0x00a01004, 0x006d7920, 0x006d7da4, 0x006d7df4,
            0x00a7d8c0, 0x006d7b3c, 0x006d76ec, 0x006d7d44, 0x00a02000, 0x00a02004,
        ];
        let mut server = server(&program);
        let put = |address: u64, bytes: &[u8]| {
            server.bridge.machine.session.board.write_physical(address, bytes).unwrap();
        };
        put(0x0089_f7c8, &1u32.to_le_bytes());
        put(0x0096_ca50, &0x0020_0000u32.to_le_bytes());
        for (row, code, low_tag, high_tag, low, high) in [
            (18u64, 1u32, 14230u16, 14228u16, 100u16, 200u16),
            (19, 50, 14234, 14232, 300, 400),
            (20, 9, 14238, 14236, 500, 600),
        ] {
            let record = 0x0082_8120 + row * 28;
            put(record, &code.to_le_bytes());
            put(record + 9, &[1]);
            put(record + 12, &9u32.to_le_bytes());
            put(record + 16, &low_tag.to_le_bytes());
            put(record + 18, &high_tag.to_le_bytes());
            put(0x0020_0000 + u64::from(low_tag), &low.to_le_bytes());
            put(0x0020_0000 + u64::from(high_tag), &high.to_le_bytes());
        }
        put(0x014e_32ba, &0x4001u16.to_le_bytes());
        put(0x014e_32bc, &[1]);
        put(0x014e_3338, &[1]);
        put(0x015e_46d0, &0x4001u16.to_le_bytes());
        put(0x015e_46d2, &[1]);
        put(0x015e_470d, &[1]);
        for (record, table, descriptors, entries) in [
            (0x0005_4610u64, 0x4006_0000u32, 0x0006_1000u64, [0x00c2_2f60u32, 0x006d_2700]),
            (0x0005_4694, 0x4006_2000, 0x0006_3000, [0x006d_7540, 0x0110_9130]),
        ] {
            put(record, &table.to_le_bytes());
            put(record + 4, &2u32.to_le_bytes());
            for (index, entry) in entries.into_iter().enumerate() {
                let row = u64::from(table & 0x3fff_ffff) + index as u64 * 0x38;
                let descriptor = descriptors + index as u64 * 0x28;
                put(row + 8, &(descriptor as u32).to_le_bytes());
                put(row + 12, &0x12u32.to_le_bytes());
                put(descriptor + 8, &entry.to_le_bytes());
                put(descriptor + 36, &1u32.to_le_bytes());
            }
        }
        put(0x00a1_0000, &0xe581_0000u32.to_le_bytes());
        put(0x00a1_0004, &0xeaff_fffeu32.to_le_bytes());
        for (address, words) in [
            (0x006d_7920u64, [0xe92d_49f0u32, 0xe12f_ff1e]),
            (0x006d_7da4, [0xe284_4f46, 0xe12f_ff1e]),
            (0x006d_7df4, [0xe1a0_0004, 0xe12f_ff1e]),
            (0x006d_76ec, [0xe1a0_0000, 0xe12f_ff1e]),
            (0x006d_7d44, [0xe1a0_0000, 0xe12f_ff1e]),
            (0x006d_7b3c, [0xe51f_f004, 0x0000_00d8]),
        ] {
            for (index, word) in words.into_iter().enumerate() {
                put(address + index as u64 * 4, &word.to_le_bytes());
            }
        }
        put(0x2000, &[255, 30, 60, 210].repeat(4));
        put(0x3000, &[128, 40, 50, 60, 128, 70, 80, 90, 0, 0, 0, 0, 128, 10, 20, 30, 128, 50, 60, 70]);
        for (offset, value) in [
            (0x00u64, 11u32 << 24), (0x10, 0x0001_0001), (0x84, 1), (0x90, 0x11), (0x94, 0), (0x98, 0),
            (0xa4, 0x0001_0001), (0xa8, 0x0001_0001), (0xb4, 0x2000), (0xb8, 0x3000), (0xc4, 0),
            (0xc8, 1), (0xe4, 0x8080), (0x108, 3), (0x11c, 0), (0x120, 0), (0x124, 0), (0x128, 0),
            (0x16c, 1), (0x174, 4), (0x178, 10), (0x17c, 20), (0x188, 0), (0x18c, 128), (0x190, 0),
        ] {
            let machine = &mut server.bridge.machine;
            machine.session.board.write_register(0, Register::Pc, 0x00a1_0000).unwrap();
            machine.session.board.write_register(0, arm::CORE[0], u64::from(value)).unwrap();
            machine.session.board.write_register(0, arm::CORE[1], 0xfff6_b000 + offset).unwrap();
            machine.run(1);
            machine.require_running().unwrap();
        }
        server.bridge.machine.session.board.write_register(0, Register::Pc, 0).unwrap();
        server.handle(request(json!({"command":"trace-sites","sites":{
            "0x006d76ec":"render-osd-buffer","0x006d7d44":"render-osd-increment"}}))).unwrap();
        let mut output = Vec::new();
        server.serve_io(b"{\"command\":\"display-key\",\"key\":\"back\"}\n".as_slice(), &mut output).unwrap();
        let responses: Vec<Value> = output.split(|byte| *byte == b'\n').filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap()).collect();
        let result = responses.last().unwrap();
        let receipt: Value = serde_json::from_slice(
            &std::fs::read(server.output.join("emulator-session.json")).unwrap()).unwrap();
        assert_eq!(result["ok"], false, "{result}");
        let error = result["message"].as_str().unwrap();
        assert!(error.contains("presentation handler did not succeed"), "{error}");
        assert_eq!(receipt["bridge_error"], error);
        assert_eq!(receipt["key_log"].as_array().unwrap().len(), 1);
        assert_eq!(receipt["key_log"][0]["publication"], Value::Null);
        assert_eq!(receipt["key_log"][0]["failure"], error);
        assert_eq!(receipt["key_log"][0]["presentation"]["status"], "acknowledged");
        server.bridge.machine.require_running().expect("the guest stopped before the later presentation");
        let hits = &server.bridge.machine.traces.hits;
        let buffer = hits.iter().find(|hit| hit.site == "render-osd-buffer").expect("publication buffer site was not executed");
        let increment = hits.iter().find(|hit| hit.site == "render-osd-increment").expect("publication increment site was not executed");
        assert!(increment.instructions >= buffer.instructions);
        std::fs::remove_dir_all(&server.output).unwrap();
    }

    #[test]
    fn display_key_refuses_an_owned_trajectory_missing_either_publication_site() {
        let sites = presentation_sites(concat!(
            r#"{"published_enter":"0xea4cd0c6","after_wait":{"pc":"0x04010a40","word":"0xe1a04000"},"#,
            r#""finish":{"pc":"0x04010b04","word":"0xe1a00004"},"hand_off_return":{"pc":"0x04010c10","word":"0xe8bd8010"},"#,
            r#""front_store":{"pc":"0x04010c40","word":"0xe5c32160"}}"#)).unwrap();
        for armed in [json!({"0x006d76ec": "render-osd-buffer"}), json!({"0x04010c40": "frame-owned-osd-increment"})] {
            let mut server = server(&[0xeafffffe]);
            server.presentation_sites = Some(sites);
            server.handle(request(json!({"command": "trace-sites", "sites": armed}))).unwrap();
            let mut output = Vec::new();
            server.serve_io(b"{\"command\":\"display-key\",\"key\":\"back\"}\n".as_slice(), &mut output).unwrap();
            let result: Value = output.split(|byte| *byte == b'\n').filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice(line).unwrap()).last().unwrap();
            assert_eq!(result["ok"], false, "{result}");
            assert!(result["message"].as_str().unwrap().contains("must arm both render-osd-buffer and the owned front store"), "{result}");
            std::fs::remove_dir_all(&server.output).unwrap();
        }
    }

    #[test]
    fn fixed_watch_protocol_accepts_a_write_only_class() {
        let mut server = server(&[0xeafffffe]);
        let begin = json!({
            "command": "watch-begin", "ranges": [[0x01467588u64, 0x01467840u64]],
            "limit": 16, "views": "fixed",
            "write_ranges": [[0x01467588u64, 0x01467840u64]], "fetch_ranges": []
        });
        let (responses, receipt) = exchange(&mut server,
            &format!("{begin}\n{{\"command\":\"watch-state\"}}\n{{\"command\":\"finish\"}}\n"));
        assert!(receipt.bridge_error.is_none());
        assert!(responses.iter().all(|response| response.ok));
        assert!(responses.iter().any(|response|
            response.armed == Some(true) && response.views == Some(WatchViews::Fixed)));
        assert!(responses.iter().any(|response|
            response.enabled == Some(true) && response.views == Some(WatchViews::Fixed)));
    }

    #[test]
    fn fixed_watch_protocol_refuses_absent_write_and_fetch_classes() {
        let mut server = server(&[0xeafffffe]);
        let begin = json!({
            "command": "watch-begin", "ranges": [[0x01467588u64, 0x01467840u64]],
            "limit": 16, "views": "fixed", "write_ranges": [], "fetch_ranges": []
        });
        let (responses, receipt) = exchange(&mut server, &format!("{begin}\n"));
        assert!(receipt.bridge_error.is_some());
        assert!(responses.last().is_some_and(|response| !response.ok));
        assert!(!responses.iter().any(|response| response.armed == Some(true)));
    }

    #[test]
    fn fixed_watch_protocol_records_guest_fetch_at_its_exact_pc() {
        let mut server = server(&[0xe3a00001, 0xeafffffe]);
        let physical = server.bridge.machine.document.boot_rom.address.0;
        assert_eq!(physical, 0x8000_0000);
        let mut reset_instruction = [0; 4];
        server.bridge.machine.session.board.read_memory(0, 0, &mut reset_instruction).unwrap();
        assert_eq!(reset_instruction, 0xe3a00001u32.to_le_bytes());
        let begin = serde_json::from_value(json!({
            "command": "watch-begin", "ranges": [[physical, physical + 4]], "limit": 16,
            "views": "fixed", "fetch_ranges": [[physical, physical + 4]]
        })).unwrap();
        let acknowledgement = server.handle(begin).unwrap().unwrap();
        assert_eq!(acknowledgement["views"], "fixed");
        assert_eq!(server.bridge.machine.run(1), RunOutcome::Completed);
        let state = server.handle(Request::WatchState).unwrap().unwrap();
        assert_eq!(state["enabled"], true);
        assert_eq!(state["views"], "fixed");
        assert!(state["violation"].is_null());
        assert!(state["records"].as_array().unwrap().iter().any(|record|
            record["source"] == "cpu-fetch" && record["address"] == 0 && record["pc"] == 0 && record["physical"] == physical));
        server.bridge.machine.failure = Some("synthetic terminal fault".into());
        let final_state = server.handle(Request::WatchState).unwrap().unwrap();
        assert_eq!(final_state, state);
    }

    fn input_pause_fixture() -> Server {
        use fujimod_xm1::run::Address;
        let mut server = server(&[0xe2800001, 0xeafffffd]);
        let machine = &mut server.bridge.machine;
        machine.document.firmware.keys.clear();
        machine.document.firmware.render.task_entries = vec![Address(0x1000)];
        machine.document.firmware.render.task_tables = vec![(0, Address(0x2000))];
        let put = |address, value: u32| machine.session.board.write_physical(address, &value.to_le_bytes()).unwrap();
        put(0x2000, 0x3000); put(0x2004, 1);
        put(0x3008, 0x4000); put(0x300c, 0x12);
        put(0x4008, 0x1000); put(0x4024, 1);
        let facts = &machine.document.firmware.render;
        put(facts.initialized.0, 1);
        put(facts.copied_command.0, 0x14001);
        put(facts.sender_command.0, 0x4001);
        put(facts.sender_token.0, 1);
        put(facts.consumer_token.0, 1);
        let table = &machine.document.firmware.key_table;
        let base = table.base.0 + 12 * table.row_bytes;
        put(base, 11); put(base + 8, 0x200); put(base + 12, 0x20009);
        machine.session.board.write_physical(base + table.released_offset, &[1]).unwrap();
        server
    }

    #[test]
    fn trace_pauses_preserve_input_phase_and_uninterrupted_endpoint() {
        let mut baseline = input_pause_fixture();
        let mut observed = input_pause_fixture();
        baseline.handle(request(json!({"command": "trace-sites", "sites": {"0x00000000": "loop"}}))).unwrap();
        let press = json!({"command": "key", "key": "play", "hold_instructions": 20,
            "release_instructions": 30, "settle_instructions": 100});
        let expected = baseline.handle(request(press.clone())).unwrap().unwrap();
        observed.handle(request(json!({"command": "trace-sites", "sites": {"0x00000000": "loop"},
            "pauses": {"loop": 3}}))).unwrap();
        let mut reply = observed.handle(request(press)).unwrap().unwrap();
        let mut pauses = 0;
        let mut previous_pause = None;
        while reply["state"] == "trace-paused" {
            pauses += 1;
            let before = (observed.bridge.machine.instructions(), observed.bridge.machine.session.board.now());
            assert!(before.0 < 20);
            for _ in 0..2 {
                observed.handle(request(json!({"command": "read-memory", "address": 0x2000, "count": 4}))).unwrap();
            }
            assert_eq!((observed.bridge.machine.instructions(), observed.bridge.machine.session.board.now()), before);
            assert!(observed.handle(request(json!({"command": "key", "key": "play"}))).is_err());
            if let Some(stale) = previous_pause.take() {
                assert!(observed.handle(request(json!({"command": "trace-resume", "pause_id": stale}))).is_err());
                assert_eq!((observed.bridge.machine.instructions(), observed.bridge.machine.session.board.now()), before);
            }
            let pause_id = reply["pause_id"].clone();
            reply = observed.handle(request(json!({"command": "trace-resume", "pause_id": pause_id}))).unwrap().unwrap();
            previous_pause = Some(pause_id);
        }
        assert_eq!(pauses, 3);
        assert_eq!(reply, expected);
        assert_eq!(observed.bridge.machine.instructions(), baseline.bridge.machine.instructions());
        let expected = baseline.handle(request(json!({"command": "machine-fingerprint"}))).unwrap();
        let actual = observed.handle(request(json!({"command": "machine-fingerprint"}))).unwrap();
        assert_eq!(actual, expected);
        assert!(observed.handle(request(json!({"command": "trace-resume", "pause_id": previous_pause.unwrap()}))).is_err());
    }

    #[test]
    fn trace_pause_refuses_incomplete_finish_and_terminal_resume() {
        let mut server = input_pause_fixture();
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000000": "loop"},
            "pauses": {"loop": 1}}))).unwrap();
        let before = server.bridge.machine.instructions();
        assert!(server.handle(request(json!({"command": "key", "key": "dial-left"}))).is_err());
        assert_eq!(server.bridge.machine.instructions(), before);
        let reply = server.handle(request(json!({"command": "key", "key": "play",
            "hold_instructions": 20, "release_instructions": 30, "settle_instructions": 100}))).unwrap().unwrap();
        assert_eq!(reply["state"], "trace-paused");
        assert!(server.handle(request(json!({"command": "finish"}))).is_err());
        assert!(server.receipt(None).unwrap()["bridge_error"].is_string());
        server.bridge.machine.failure = Some("terminal producer failure".into());
        assert!(server.handle(request(json!({"command": "trace-resume", "pause_id": reply["pause_id"]}))).is_err());
        assert_eq!(server.bridge.machine.instructions(), before);
    }

    #[test]
    fn invalid_pause_plan_preserves_registered_sites_reads_and_occurrences() {
        let mut baseline = input_pause_fixture();
        let mut observed = input_pause_fixture();
        let plan = json!({"command": "trace-sites", "sites": {"0x00000000": "original"},
            "reads": {"0x00000000": [[0x2000,4]]}, "pauses": {"original": 1}});
        baseline.handle(request(plan.clone())).unwrap();
        observed.handle(request(plan)).unwrap();
        for pauses in [json!({"missing": 1}), json!({"replacement": 0}), json!({"replacement": 65})] {
            assert!(observed.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "replacement"},
                "reads": {"0x00000004": [[0x2004,4]]}, "pauses": pauses}))).is_err());
        }
        for sites in [json!({"0x00000000":"pause-target","0x0":"replacement"}),
            json!({"0x0":"pause-target","0x00000000":"replacement"})] {
            assert!(observed.handle(request(json!({"command":"trace-sites","sites":sites,"pauses":{"pause-target":1}}))).is_err());
        }
        let press = json!({"command": "key", "key": "play", "hold_instructions": 20,
            "release_instructions": 30, "settle_instructions": 100});
        let expected = baseline.handle(request(press.clone())).unwrap();
        let actual = observed.handle(request(press)).unwrap();
        assert_eq!(actual, expected);
        let hits = json!({"command": "trace-hits", "from": 0});
        assert_eq!(observed.handle(request(hits.clone())).unwrap(), baseline.handle(request(hits)).unwrap());
    }

    #[test]
    fn trace_pauses_around_secondary_release_irq_preserve_both_core_quanta() {
        let fixture = || {
            let mut code = vec![0xe1a00000; 0x94 / 4];
            code[..9].copy_from_slice(&[0xe304c0cc,0xe34fcffb,0xe3a03401,0xe58c3000,
                0xe3002000,0xe3442010,0xe2800001,0xe5820000,0xeafffffc]);
            code[0x80/4..].copy_from_slice(&[0xe3002004,0xe3442010,0xe2811001,0xe5821000,0xeafffffc]);
            let server = server(&code);
            server.bridge.machine.session.board.write_physical(0x3fff0000,
                &[0xe51ff004u32.to_le_bytes(),0x80u32.to_le_bytes()].concat()).unwrap();
            server
        };
        let mut baseline = fixture();
        let mut observed = fixture();
        let sites = json!({"0x0000000c":"release-before","0x00000010":"release-after","0x00000080":"secondary-entry"});
        baseline.handle(request(json!({"command":"trace-sites","sites":sites}))).unwrap();
        observed.handle(request(json!({"command":"trace-sites","sites":sites,
            "pauses":{"release-before":1,"release-after":1,"secondary-entry":1}}))).unwrap();
        baseline.handle(request(json!({"command":"capture-observation-window"}))).unwrap();
        let mut reply = observed.handle(request(json!({"command":"capture-observation-window"}))).unwrap().unwrap();
        let mut pauses = 0;
        while reply["state"] == "trace-paused" {
            pauses += 1;
            let before = observed.handle(request(json!({"command":"machine-fingerprint"}))).unwrap();
            observed.handle(request(json!({"command":"read-memory","address":0x100000,"count":8}))).unwrap();
            observed.handle(request(json!({"command":"read-memory","address":0x200000,"count":4096}))).unwrap();
            let after = observed.handle(request(json!({"command":"machine-fingerprint"}))).unwrap();
            assert_eq!(before, after);
            reply = observed.handle(request(json!({"command":"trace-resume","pause_id":reply["pause_id"]}))).unwrap().unwrap();
        }
        assert_eq!(pauses, 3);
        let actual = observed.handle(request(json!({"command":"machine-fingerprint"}))).unwrap().unwrap();
        let expected = baseline.handle(request(json!({"command":"machine-fingerprint"}))).unwrap().unwrap();
        assert_eq!(observed.bridge.machine.session.board.now(), CAPTURE_OBSERVATION_WINDOW.0);
        assert_eq!(baseline.bridge.machine.session.board.now(), CAPTURE_OBSERVATION_WINDOW.0);
        assert!(actual["counts"].as_array().unwrap().iter().all(|v|v.as_u64().unwrap()>0));
        assert_eq!(actual, expected);
        let memory = observed.handle(request(json!({"command":"read-memory","address":0x100000,"count":8}))).unwrap().unwrap();
        let bytes = hex_field(memory["bytes"].as_str().unwrap()).unwrap();
        assert_ne!(&bytes[..4], &[0;4]);
        assert_ne!(&bytes[4..], &[0;4]);
    }

    #[test]
    fn ui_state_is_read_only_during_active_capture_continuation_and_published_page() {
        let mut server = server(&[0xe3a00000, 0xe2800001, 0xe3500041, 0x9afffffc, 0xeafffffe]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"}}))).unwrap();
        server.handle(request(json!({"command": "capture-observation-begin"}))).unwrap();
        let snapshot = |server: &mut Server| {
            let before = (server.bridge.machine.instructions(), server.bridge.machine.session.board.now());
            let response = server.handle(request(json!({"command": "ui-state"}))).unwrap().unwrap();
            assert_eq!(response["instructions"].as_u64(), Some(before.0));
            assert_eq!(response["tick"].as_u64(), Some(before.1));
            assert_eq!((server.bridge.machine.instructions(), server.bridge.machine.session.board.now()), before);
            let view: fujimod_xm1::application_observation::RawView = serde_json::from_value(response["source_mode"].clone()).unwrap();
            assert!(view.agrees());
            assert!(server.handle(request(json!({"command": "idle", "instructions": 1}))).is_err());
            response
        };
        snapshot(&mut server);
        let paused = server.handle(request(json!({"command": "shutter-sequence"}))).unwrap().unwrap();
        assert_eq!(paused["state"], "drain-required");
        let pending_snapshot = snapshot(&mut server);
        let page = server.handle(request(json!({"command": "capture-observation-hits", "from": 0}))).unwrap().unwrap();
        assert_eq!(page["next"], 64);
        assert_eq!(snapshot(&mut server), pending_snapshot);
    }

    const DRAIN_FIRST_PAUSE: &str = concat!(
        "{\"command\":\"trace-sites\",\"sites\":{\"0x00000004\":\"loop\"}}\n",
        "{\"command\":\"capture-observation-begin\"}\n",
        "{\"command\":\"shutter-sequence\"}\n",
        "{\"command\":\"capture-observation-resume\"}\n",
        "{\"command\":\"capture-observation-hits\",\"from\":0}\n",
        "{\"command\":\"capture-observation-ack\",\"next\":64}\n",
        "{\"command\":\"capture-observation-hits\",\"from\":64}\n",
        "{\"command\":\"capture-observation-ack\",\"next\":65}\n",
        "{\"command\":\"capture-observation-resume\"}\n",
        "{\"command\":\"capture-observation-hits\",\"from\":65}\n",
        "{\"command\":\"capture-observation-resume\"}\n",
    );

    #[test]
    fn shutter_resume_retains_contacts_phase_observations_and_the_fixed_board_time_endpoint() {
        let mut server = server(&[0xe3a00000, 0xe2800001, 0xe3500041, 0x9afffffc, 0xeafffffe]);
        let (responses, receipt) = exchange(&mut server, &format!("{DRAIN_FIRST_PAUSE}{{\"command\":\"finish\"}}\n"));
        assert_eq!(responses.iter().find_map(|response| response.protocol), Some(2));
        let pause = responses.iter().find(|response| response.state == Some(ProgressState::DrainRequired)).unwrap();
        assert_eq!(pause.current_phase, Some(0));
        assert_eq!(pause.intended_endpoint_tick, Some(SHUTTER_HOLD));
        assert!(pause.tick.unwrap() < SHUTTER_HOLD);
        assert_eq!(responses.iter().filter(|response| !response.ok).count(), 2);
        let completed = responses.iter().find(|response| response.state == Some(ProgressState::Completed)).unwrap();
        let (hold, release) = (SHUTTER_HOLD, SHUTTER_RELEASE);
        assert_eq!(completed.tick, Some(2 * hold + 2 * release));
        assert_eq!(completed.intended_endpoint_tick, completed.tick);
        let phases = completed.phases.as_ref().unwrap();
        assert_eq!(phases.iter().map(|phase| (phase.started_tick, phase.finished_tick)).collect::<Vec<_>>(),
            [(0, hold), (hold, 2 * hold), (2 * hold, 2 * hold + release), (2 * hold + release, 2 * hold + 2 * release)]);
        assert_eq!(phases[0].started, 0);
        assert!(phases.windows(2).all(|pair| pair[0].finished == pair[1].started && pair[0].started < pair[0].finished));
        assert_eq!(Some(phases[3].finished), completed.instructions);
        assert_eq!(phases.iter().map(|phase| phase.position).collect::<Vec<_>>(),
            [PhysicalShutterPosition::Half, PhysicalShutterPosition::Full, PhysicalShutterPosition::Half, PhysicalShutterPosition::Released]);
        assert!(responses.last().unwrap().ok);
        assert_eq!(responses.last().unwrap().finished, Some(true));
        assert!(receipt.bridge_error.is_none());
        assert!(receipt.boundary.failure.is_none());
    }

    #[test]
    fn window_resume_completes_at_the_fixed_board_time_endpoint() {
        let mut server = server(&[0xe3a00000, 0xe2800001, 0xe3500041, 0x9afffffc, 0xeafffffe]);
        let script = DRAIN_FIRST_PAUSE.replace("\"shutter-sequence\"", "\"capture-observation-window\"");
        let (responses, receipt) = exchange(&mut server, &format!("{script}{{\"command\":\"finish\"}}\n"));
        let pause = responses.iter().find(|response| response.state == Some(ProgressState::DrainRequired)).unwrap();
        assert_eq!(pause.intended_endpoint_tick, Some(MODE_DIAL_SETTLE));
        assert!(pause.current_phase.is_none());
        let completed = responses.iter().find(|response| response.state == Some(ProgressState::Completed)).unwrap();
        assert_eq!(completed.tick, Some(MODE_DIAL_SETTLE));
        assert_eq!(completed.intended_endpoint_tick, completed.tick);
        assert!(completed.phases.is_none());
        assert_eq!(Some(receipt.boundary.instructions), completed.instructions);
        assert!(receipt.bridge_error.is_none());
    }

    #[test]
    fn terminal_eof_and_invalid_evidence_input_preserve_the_original_strict_error() {
        for malformed_input in [false, true] {
            let mut server = server(&[0xe3a00000, 0xe2800001, 0xe3500041, 0x9afffffc, 0xe3a01006, 0xe3a02003, 0xe710f211]);
            let mut input = DRAIN_FIRST_PAUSE.as_bytes().to_vec();
            if malformed_input { input.extend_from_slice(b"\xff\n"); }
            let (responses, receipt) = exchange_bytes(&mut server, &input);
            assert!(receipt.bridge_error.is_some());
            assert!(responses.iter().any(|response| !response.ok && response.message == receipt.bridge_error));
            assert_eq!(receipt.capture_evidence_error.is_some(), malformed_input);
            assert!(responses.iter().all(|response| response.finished.is_none()));
        }
    }

    #[test]
    fn strict_failure_allows_tail_journaling_and_finish_without_overwriting_the_original_error() {
        let mut server = server(&[0xe3a00000, 0xe2800001, 0xe3500041, 0x9afffffc, 0xe3a01006, 0xe3a02003, 0xe710f211]);
        let input = format!("{DRAIN_FIRST_PAUSE}{}\n{}\n{}\n{}\n",
            r#"{"command":"capture-observation-hits","from":65}"#,
            r#"{"command":"capture-observation-ack","next":67}"#,
            r#"{"command":"capture-observation-ack","next":66}"#,
            r#"{"command":"capture-observation-hits","from":66}"#);
        let (responses, receipt) = exchange(&mut server, &format!("{input}{}\n{}\n",
            r#"{"command":"capture","label":"after-failure"}"#,
            r#"{"command":"finish"}"#));
        let terminal = responses.iter().find(|response| !response.ok && response.message.as_ref() == receipt.bridge_error.as_ref()).unwrap();
        assert!(receipt.boundary.failure.is_some());
        let tail = responses.iter().rev().find(|response| response.next.is_some()).unwrap();
        assert_eq!(tail.next, Some(CaptureCursor::new(66)));
        assert_eq!(tail.boundary_complete, Some(true));
        let finish = responses.last().unwrap();
        assert!(!finish.ok);
        assert_eq!(finish.finished, Some(true));
        assert_eq!(finish.message, terminal.message);
        let refused = &responses[responses.len() - 2];
        assert!(!refused.ok);
        assert_eq!(refused.message, receipt.boundary.failure);
        assert!(refused.path.is_none());
        assert!(receipt.screenshots.is_empty());
        assert!(receipt.capture_evidence_error.is_some());
        assert_eq!(receipt.boundary.instructions, server.bridge.machine.instructions());
        assert!(server.bridge.machine.instructions() < 8_000_000);
    }

    const LOWER_PLANE: [u8; 20] = [128, 40, 50, 60, 128, 70, 80, 90, 0, 0, 0, 0, 128, 10, 20, 30, 128, 50, 60, 70];

    /// Scanout instance 0 shows a 2 x 2 frame of graphics planes at RAM 0x3000 (`LOWER_PLANE`) and 0x2000.
    fn two_by_two_scanout_server() -> Server {
        let mut server = server(&[0xe5810000, 0xeafffffe]);
        let machine = &mut server.bridge.machine;
        for (offset, value) in [
            (0x00, 11 << 24),
            (0x10, 0x00010001),
            (0x84, 1),
            (0x90, 0x11),
            (0x94, 0),
            (0x98, 0),
            (0xa4, 0x00010001),
            (0xa8, 0x00010001),
            (0xb4, 0x2000),
            (0xb8, 0x3000),
            (0xc4, 0),
            (0xc8, 1),
            (0xe4, 0x8080),
            (0x108, 3),
            (0x11c, 0),
            (0x120, 0),
            (0x124, 0),
            (0x128, 0),
            (0x16c, 1),
            (0x174, 4),
            (0x178, 10),
            (0x17c, 20),
            (0x188, 0),
            (0x18c, 128),
            (0x190, 0),
        ] {
            machine.session.board.write_register(0, fujimod_emulator_cpu::Register::Pc, 0).unwrap();
            machine.session.board.write_register(0, fujimod_emulator_cpu::arm::CORE[0], value).unwrap();
            machine.session.board.write_register(0, fujimod_emulator_cpu::arm::CORE[1], 0xfff6b000 + offset).unwrap();
            machine.run(1);
            machine.require_running().unwrap();
        }
        machine.session.board.write_physical(0x4000_2000, &[255, 30, 60, 210].repeat(4)).unwrap();
        machine.session.board.write_physical(0x4000_3000, &LOWER_PLANE).unwrap();
        server
    }

    #[test]
    fn active_capture_writes_the_observed_png_without_guest_or_modeled_time_advancement() {
        let mut server = two_by_two_scanout_server();
        let machine = &mut server.bridge.machine;
        let lower_plane = LOWER_PLANE;
        let counts = machine.session.board.instruction_counts();
        let before: ModelClock = serde_json::from_value(machine.session.board.observation().unwrap()).unwrap();
        let mut output = Vec::new();
        let input = concat!(
            "{\"command\":\"capture-observation-begin\"}\n",
            "{\"command\":\"capture-observation-state\"}\n",
            "{\"command\":\"capture\",\"label\":\"final\"}\n",
            "{\"command\":\"capture-observation-state\"}\n",
            "{\"command\":\"finish\"}\n",
        );
        server.serve_io(input.as_bytes(), &mut output).unwrap();
        let responses: Vec<Response> = output.split(|byte| *byte == b'\n').filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap()).collect();
        assert!(responses.iter().all(|response| response.ok));
        let captured = responses.iter().find(|response| response.path.is_some()).unwrap();
        let path = captured.path.as_ref().unwrap();
        let png = std::fs::read(path).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(png.get(16..24), Some([0, 0, 0, 2, 0, 0, 0, 2].as_slice()));
        let pixels = fujimod_recording::Frame::from_png(&png).unwrap();
        assert_eq!(pixels.pixels(), &[20, 20, 20, 210, 60, 30, 210, 60, 30, 210, 60, 30]);
        let evidence = captured.scanout_evidence.as_ref().unwrap();
        let metadata_bytes = std::fs::read(&evidence.metadata.path).unwrap();
        assert_eq!(evidence.metadata.sha256, sha256(&metadata_bytes));
        assert_eq!(evidence.metadata.bytes, metadata_bytes.len());
        let metadata: CaptureMetadataReceipt = serde_json::from_slice(&metadata_bytes).unwrap();
        assert_eq!(metadata.schema, 1);
        assert_eq!(metadata.node, "scanout");
        assert_eq!(metadata.instance, 0);
        assert_eq!(metadata.instructions, server.bridge.machine.instructions());
        assert_eq!((metadata.pixels.width, metadata.pixels.height), (2, 2));
        assert_eq!(metadata.pixels.rgb_bytes, pixels.pixels().len());
        assert_eq!(metadata.pixels.rgb_sha256, sha256(pixels.pixels()));
        assert_eq!(&metadata.png.path, path);
        assert_eq!(metadata.png.sha256, sha256(&png));
        assert_eq!(metadata.png.bytes, png.len());
        assert_eq!(metadata.source_bytes, evidence.source_bytes);
        let raw = std::fs::read(&metadata.source_bytes.path).unwrap();
        assert_eq!(&raw[..20], &lower_plane);
        assert_eq!(&raw[20..], &[255, 30, 60, 210].repeat(4));
        assert_eq!(metadata.source_bytes.sha256, sha256(&raw));
        assert_eq!(metadata.source_bytes.bytes, raw.len());
        assert_eq!(metadata.source_planes.len(), 2);
        let lower = &metadata.source_planes[0];
        assert_eq!(lower.kind, PlaneKindReceipt::Graphics { layer: 1, channel: 1 });
        assert_eq!((lower.native_source_address, lower.offset, lower.bytes), (0x3000, 0, 20));
        let upper = &metadata.source_planes[1];
        assert_eq!(upper.kind, PlaneKindReceipt::Graphics { layer: 1, channel: 0 });
        assert_eq!((upper.native_source_address, upper.offset, upper.bytes), (0x2000, 20, 16));
        let native = &metadata.native_frame_state;
        assert_eq!((native.instance, native.width, native.height), (0, 2, 2));
        assert_eq!(native.graphics.len(), 2);
        let lower = &native.graphics[0];
        assert_eq!(lower.source, "0x3000");
        assert_eq!((lower.width, lower.height, lower.origin), (2, 2, [0, 0]));
        assert_eq!((lower.stride_bytes, lower.captured_bytes, lower.alpha_field), (12, 20, 128));
        let graphics = &native.graphics[1];
        assert_eq!(graphics.source, "0x2000");
        assert_eq!((graphics.width, graphics.height, graphics.origin), (2, 2, [0, 0]));
        assert_eq!((graphics.stride_bytes, graphics.captured_bytes, graphics.alpha_field), (8, 16, 128));
        assert_eq!(native.rectangles.iter().map(|rectangle| (rectangle.index, rectangle.luma)).collect::<Vec<_>>(), [(0, 10), (1, 20)]);
        let instance = metadata.native_scanout_state.instances.iter().find(|instance| instance.instance == metadata.instance).unwrap();
        assert_eq!(instance.registers.get("0xfff6b108").map(String::as_str), Some("0x3"));
        assert!(instance.written_offsets.iter().any(|offset| offset == "0x108"));
        let states: Vec<_> = responses.iter().filter_map(|response| response.snapshot.as_ref()).collect();
        assert_eq!(states.len(), 2);
        assert_eq!(states[0].instructions, states[1].instructions);
        assert_eq!(server.bridge.machine.session.board.instruction_counts(), counts);
        let after: ModelClock = serde_json::from_value(server.bridge.machine.session.board.observation().unwrap()).unwrap();
        assert_eq!(after, before);
        let receipt: Receipt = serde_json::from_slice(&std::fs::read(server.output.join("emulator-session.json")).unwrap()).unwrap();
        assert_eq!(receipt.screenshots.len(), 1);
        assert_eq!(&receipt.screenshots[0].path, path);
        assert_eq!(&receipt.screenshots[0].scanout_evidence, evidence);
        assert!(receipt.bridge_error.is_none());
        std::fs::remove_dir_all(&server.output).unwrap();
    }

    #[test]
    fn capture_without_source_evidence_refuses_a_screenshot_receipt() {
        let mut server = server(&[0xeafffffe]);
        let counts = server.bridge.machine.session.board.instruction_counts();
        let (responses, receipt) = exchange(&mut server, concat!(
            "{\"command\":\"capture\",\"label\":\"missing\"}\n",
            "{\"command\":\"finish\"}\n",
        ));
        let refusal = responses.iter().find(|response| !response.ok).unwrap();
        assert!(refusal.path.is_none());
        assert!(refusal.scanout_evidence.is_none());
        assert!(receipt.screenshots.is_empty());
        assert!(receipt.bridge_error.is_some());
        assert_eq!(server.bridge.machine.session.board.instruction_counts(), counts);
    }

    #[test]
    fn ram_capture_writes_the_guest_ram_image_and_its_digest_only_when_enabled() {
        for ram_capture in [RamCapture::Disabled, RamCapture::Enabled] {
            let mut server = two_by_two_scanout_server();
            server.ram_capture = ram_capture;
            server.bridge.machine.session.board.write_physical(0x0123_4560, b"ram capture marker").unwrap();
            let shot = server.handle(request(json!({"command": "capture", "label": "menu"}))).unwrap().unwrap();
            let image = server.output.join("screenshots").join("menu.ram.bin");
            match ram_capture {
                RamCapture::Disabled => {
                    assert!(shot.get("ram").is_none());
                    assert!(!image.exists());
                }
                RamCapture::Enabled => {
                    let bytes = std::fs::read(&image).unwrap();
                    assert_eq!(bytes.len(), 0x0400_0000);
                    assert_eq!(&bytes[0x0123_4560..0x0123_4572], b"ram capture marker");
                    assert_eq!(shot["ram"]["sha256"], sha256(&bytes));
                    assert_eq!(shot["ram"]["bytes"], bytes.len());
                    assert_eq!(shot["ram"]["path"], json!(image));
                }
            }
            assert!(server.output.join("screenshots").join("menu.png").exists());
            std::fs::remove_dir_all(&server.output).unwrap();
        }
    }

    #[test]
    fn repeated_terminal_collection_failure_keeps_retained_pages_acknowledgements_and_state_available() {
        let mut server = server(&[0xe3a00000, 0xe2800001, 0xe3500041, 0x9afffffc, 0xeafffffe]);
        let prefix = DRAIN_FIRST_PAUSE.replacen(
            "\"0x00000004\":\"loop\"",
            &format!("\"0x00000004\":\"loop\",\"0x00000010\":\"{RENDEZVOUS_LOCKED}\""),
            1,
        );
        let input = format!("{prefix}{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            r#"{"command":"capture-observation-state"}"#,
            r#"{"command":"capture-observation-hits","from":65}"#,
            r#"{"command":"capture-observation-hits","from":65}"#,
            r#"{"command":"capture-observation-ack","next":66}"#,
            r#"{"command":"capture-observation-state"}"#,
            r#"{"command":"capture-observation-hits","from":66}"#,
            r#"{"command":"capture-observation-hits","from":66}"#,
            r#"{"command":"capture-observation-ack","next":67}"#,
            r#"{"command":"finish"}"#);
        let (responses, receipt) = exchange(&mut server, &input);
        let retained: Vec<_> = responses.iter()
            .filter(|response| response.from == Some(CaptureCursor::new(65)) && !response.hits.is_empty()).collect();
        assert_eq!(retained.len(), 2);
        for response in &retained {
            assert!(response.ok);
            assert_eq!(response.next, Some(CaptureCursor::new(66)));
            assert_eq!(response.pending, Some(1));
            assert_eq!(response.boundary_complete, Some(false));
            assert_eq!(response.hits[0].sequence, CaptureCursor::new(65));
            assert!(response.hits[0].instructions <= receipt.boundary.instructions);
        }
        assert_eq!(retained[0].hits, retained[1].hits);
        let journaled: Vec<_> = [0, 64, 65].into_iter().flat_map(|from| {
            responses.iter().find(|response| response.from == Some(CaptureCursor::new(from)) && !response.hits.is_empty())
                .unwrap().hits.iter().map(|hit| hit.sequence)
        }).collect();
        assert_eq!(journaled, (0..66).map(CaptureCursor::new).collect::<Vec<_>>());
        let acknowledged = responses.iter().find(|response| response.from.is_none()
            && response.acknowledged == Some(CaptureCursor::new(66))).unwrap();
        assert!(acknowledged.ok);
        assert_eq!(acknowledged.pending, Some(0));
        let incomplete: Vec<_> = responses.iter().filter(|response| response.from == Some(CaptureCursor::new(66))).collect();
        assert_eq!(incomplete.len(), 2);
        for response in incomplete {
            assert!(response.ok);
            assert!(response.hits.is_empty());
            assert_eq!(response.pending, Some(0));
            assert_eq!(response.boundary_complete, Some(false));
        }
        let states: Vec<_> = responses.iter().filter(|response| response.snapshot.is_some()).collect();
        assert_eq!(states.len(), 2);
        for response in states {
            assert!(response.ok);
            assert_eq!(response.snapshot.as_ref().unwrap().instructions, receipt.boundary.instructions);
        }
        let terminal = &responses[prefix.lines().count()];
        assert!(!terminal.ok);
        assert_eq!(terminal.message, receipt.bridge_error);
        assert!(receipt.boundary.failure.is_some());
        assert_eq!(receipt.capture_evidence_error, receipt.boundary.failure);
        assert_ne!(receipt.bridge_error, receipt.capture_evidence_error);
        let finish = responses.last().unwrap();
        assert!(!finish.ok);
        assert_eq!(finish.finished, Some(true));
        assert_eq!(finish.message, receipt.bridge_error);
        assert!(receipt.boundary.instructions < 8_000_000);
    }

    #[test]
    fn watch_end_returns_the_final_state_and_releases_snapshots() {
        let mut server = server(&[0xeafffffe]);
        let begin = json!({
            "command": "watch-begin", "ranges": [[0x01467588u64, 0x01467840u64]],
            "limit": 16, "views": "fixed",
            "write_ranges": [[0x01467588u64, 0x01467840u64]], "fetch_ranges": []
        });
        server.handle(request(begin)).unwrap();
        assert!(server.handle(request(json!({"command": "snapshot-save", "name": "n0"}))).is_err());
        let state = server.handle(Request::WatchEnd).unwrap().unwrap();
        assert_eq!(state["enabled"], true);
        assert_eq!(state["views"], "fixed");
        assert!(server.handle(Request::WatchEnd).is_err());
        assert!(server.handle(Request::WatchState).is_err());
        assert!(server.handle(request(json!({"command": "snapshot-save", "name": "n0"}))).is_ok());
    }

    /// A program that passes the four rendezvous trace sites once, at the given controller-74 state,
    /// with the inputs bound as `bind_inputs` binds them.
    fn rendezvous_server(top_state: u16, rendezvous: RendezvousInputs) -> Server {
        let mut server = server_with(&[0xe1a0_0000, 0xe1a0_0000, 0xe1a0_0000, 0xe1a0_0000, 0xeaff_fffe], rendezvous);
        server.handle(request(json!({"command": "trace-sites", "sites": {
            "0x00000000": "rendezvous-locked", "0x00000004": "cpu0-window-exit",
            "0x00000008": "cpu1-window-exit", "0x0000000c": "query-callback-result"}}))).unwrap();
        server.bridge.machine.session.board.write_physical(0x0146_761c, &top_state.to_le_bytes()).unwrap();
        bind_inputs(&server);
        server
    }

    /// Registers the input scanner over disjoint calibrated key intervals and binds the dial-push row, so a press of
    /// any key the bridge drives is admitted.
    fn bind_inputs(server: &Server) {
        const CALIBRATION: u64 = 0x00a0_0000;
        let machine = &server.bridge.machine;
        let (firmware, board) = (&machine.document.firmware, &machine.session.board);
        let row = |row: u64| firmware.key_table.base.0 + row * firmware.key_table.row_bytes;
        board.write_physical(firmware.scanner_registered.0, &1u32.to_le_bytes()).unwrap();
        board.write_physical(firmware.calibration_pointer.0, &(CALIBRATION as u32).to_le_bytes()).unwrap();
        for (index, binding) in firmware.keys.iter().enumerate() {
            let low = 100 * index as u16 + 10;
            board.write_physical(CALIBRATION + u64::from(binding.low_tag), &low.to_le_bytes()).unwrap();
            board.write_physical(CALIBRATION + u64::from(binding.high_tag), &(low + 50).to_le_bytes()).unwrap();
            let mut record = [0u8; 28];
            record[0..4].copy_from_slice(&binding.code.to_le_bytes());
            record[9] = 1;
            record[12..16].copy_from_slice(&(binding.channel as u32).to_le_bytes());
            record[16..18].copy_from_slice(&binding.low_tag.to_le_bytes());
            record[18..20].copy_from_slice(&binding.high_tag.to_le_bytes());
            board.write_physical(row(binding.row), &record).unwrap();
        }
        let dial = &firmware.dial_push;
        let mut record = [0u8; 28];
        record[0..4].copy_from_slice(&dial.code.to_le_bytes());
        record[9] = 2;
        record[12..16].copy_from_slice(&(u32::from(dial.port) << 16 | u32::from(dial.pin)).to_le_bytes());
        record[0x12..0x14].copy_from_slice(&u16::from(dial.pressed_high).to_le_bytes());
        board.write_physical(row(dial.row), &record).unwrap();
    }

    /// Every GPIO pad level and ADC sample the bridge drives.
    fn inputs(server: &Server) -> ([u32; 16], Vec<u16>) {
        let machine = &server.bridge.machine;
        let node = machine.session.node(&machine.document.gpio.0).unwrap();
        let pads = machine.session.board
            .inspect_device::<fujimod_emulator_devices::exr2::gpio::Gpio, _>(node, |gpio| Ok(gpio.pads().input_levels())).unwrap();
        (pads, machine.session.adc_samples(&machine.document.adc.0).unwrap())
    }

    #[test]
    fn a_rendezvous_outside_the_live_view_root_is_refused_before_any_input() {
        for state in [0x00u16, 0x18, 0x11, 0x01] {
            let mut server = rendezvous_server(state, RendezvousInputs::DialPushAndWriteProtect);
            let before = inputs(&server);
            let error = server.bridge.advance(100).unwrap_err();
            assert!(error.contains("rendezvous refused") && error.contains("no menu open"), "{state:#x}: {error}");
            assert!(!server.bridge.rendezvous_active(), "{state:#x}");
            assert_eq!(inputs(&server), before, "{state:#x}");
            assert_eq!(server.receipt(None).unwrap()["rendezvous_activity"], json!([]), "{state:#x}");
        }
    }

    #[test]
    fn a_rendezvous_at_the_live_view_root_pushes_the_dial_and_records_the_root() {
        let mut server = rendezvous_server(0x04, RendezvousInputs::DialPush);
        let before = inputs(&server);
        server.bridge.advance(100).unwrap();
        assert!(server.bridge.rendezvous_active());
        // The dial push returns with its release applied to the pads the guest reads, before the rendezvous hold ends.
        assert_eq!(inputs(&server), before);
        server.bridge.release_rendezvous().unwrap();
        assert!(!server.bridge.rendezvous_active());
        assert_eq!(inputs(&server), before);
        let activity = &server.receipt(None).unwrap()["rendezvous_activity"];
        assert_eq!(activity.as_array().map(Vec::len), Some(1), "{activity}");
        assert_eq!(activity[0]["inputs"], json!(["dial-push"]), "{activity}");
        assert_eq!(activity[0]["controller_74_state"], 4, "{activity}");
        assert!(activity[0]["dial_push_latched"].is_boolean(), "{activity}");
        assert!(activity[0]["released_instructions"].is_u64(), "{activity}");
        let release = &activity[0]["dial_push_release"];
        assert_eq!(release["pressed_at_request"], true, "{activity}");
        assert_eq!(release["applied_instructions"], release["requested_instructions"], "{activity}");
        assert!(server.bridge.machine.session.board.now() - activity[0]["latched_tick"].as_u64().unwrap() >= 180 * TICKS_PER_MS);
    }

    /// An emulator session carries no stimulus the body would not receive: with trace sites armed, ff80 transfers
    /// deliver no input of their own. The guest ORs every change of GPIO port 0's input-status word (shutter S1 and
    /// S2 on pins 2 and 3, the sub-command dial push on pin 10) into r4, so r4 holds exactly the pins it saw move.
    #[test]
    fn a_traced_session_moves_only_its_requested_inputs() {
        let mut server = server(&[
            0xe59f_0014, // ldr r0, =0xfff89014
            0xe590_1000, // ldr r1, [r0]
            0xe3a0_4000, // mov r4, #0
            0xe590_2000, // ldr r2, [r0]
            0xe022_3001, // eor r3, r2, r1
            0xe184_4003, // orr r4, r4, r3
            0xeaff_fffb, // b the second load
            0xfff8_9014,
        ]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000100": "unreached"}}))).unwrap();
        bind_inputs(&server);
        server.bridge.advance(1_000).unwrap();
        for _ in 0..96 {
            let refused = server.handle(request(json!({"command": "transfer", "transfer": "bulk-out", "endpoint": 3, "bytes": ""})));
            assert!(refused.unwrap_err().contains("bulk OUT endpoint 2"));
        }
        let moved = |server: &Server| server.bridge.machine.session.board
            .read_register(0, fujimod_emulator_cpu::Register::Arm32(fujimod_emulator_cpu::arm::Register::R(4))).unwrap();
        server.bridge.advance(1_000).unwrap();
        assert_eq!(moved(&server), 0);
        server.handle(request(json!({"command": "shutter-sequence"}))).unwrap();
        assert_eq!(moved(&server), 1 << 2 | 1 << 3);
        assert_eq!(server.key_log.len(), 1);
    }

    #[test]
    fn a_live_setting_changed_during_the_rendezvous_hold_fails_the_release() {
        let mut server = rendezvous_server(0x04, RendezvousInputs::DialPush);
        server.bridge.advance(100).unwrap();
        let mut byte = [0];
        server.bridge.machine.session.board.read_physical(0x0096_cd7c, &mut byte).unwrap();
        server.bridge.machine.session.board.write_physical(0x0096_cd7c, &[byte[0] ^ 1]).unwrap();
        let error = server.bridge.release_rendezvous().unwrap_err();
        assert!(error.contains("0x0096cd7c"), "{error}");
    }

    #[test]
    fn trace_site_reads_record_memory_at_entry() {
        let mut server = server(&[0xe2800001, 0xeafffffd]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
            "reads": {"0x00000004": [[0, 4], [4, 4]]}}))).unwrap();
        assert_eq!(server.bridge.machine.run(100), RunOutcome::Completed);
        let hits = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        let hits = hits["hits"].as_array().unwrap();
        assert!(!hits.is_empty() && hits.iter().all(|hit| hit["memory"] == json!(["010080e2", "fdffffea"])));
        assert!(server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
            "reads": {"0x00000008": [[0, 4]]}}))).is_err());
        assert!(server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
            "reads": {"0x00000004": [[0, 0]]}}))).is_err());
    }

    #[test]
    fn trace_site_register_reads_follow_the_register_and_its_pointer() {
        let mut server = server(&[0xe3a01008, 0xeafffffe, 0x00000000]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
            "reads": {"0x00000004": [{"register": 1, "offset": -8, "bytes": 4},
                {"register": 1, "offset": 0, "bytes": 4, "indirect": true}]}}))).unwrap();
        assert_eq!(server.bridge.machine.run(20), RunOutcome::Completed);
        let hits = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        let hits = hits["hits"].as_array().unwrap();
        assert!(!hits.is_empty() && hits.iter().all(|hit| hit["stack_memory"] == json!([
            {"kind": "register", "register": 1, "offset": -8, "address": "0x0", "bytes": "0810a0e3"},
            {"kind": "register", "register": 1, "offset": 0, "address": "0x0", "bytes": "0810a0e3"}])));
        assert!(server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
            "reads": {"0x00000004": [{"register": 14, "offset": 0, "bytes": 4}]}}))).is_err());
    }

    #[test]
    fn a_thinned_site_reads_its_first_hits_and_then_every_nth() {
        let mut server = server(&[0xe2800001, 0xeafffffd, 0x0000000c, 0x55aa55aa]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
            "reads": {"0x00000004": [{"pointer": 8, "bytes": 4}]}}))).unwrap();
        server.bridge.machine.traces.thinned = [("loop".to_owned(),
            (serde_json::from_value(json!({"first": 2, "every": 3})).unwrap(), 0))].into();
        assert_eq!(server.bridge.machine.run(100), RunOutcome::Completed);
        let hits = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        let hits = hits["hits"].as_array().unwrap();
        assert!(hits.len() > 8);
        for (index, hit) in hits.iter().enumerate() {
            let read = index < 2 || (index - 2) % 3 == 0;
            assert_eq!(hit.get("memory").is_some(), read, "hit {index}");
            if read { assert_eq!(hit["memory"], json!(["aa55aa55"])); }
        }
    }

    #[test]
    fn a_traced_message_is_as_long_as_its_header_says() {
        let read = |size: u32, most: u32| {
            let mut server = server(&[0xe3a0100c, 0xeafffffe, 0, 0, 0x2c2b3c0c, size, 0x11111111, 0x22222222]);
            server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"},
                "reads": {"0x00000004": [{"message": 1, "offset": 4, "most": most}]}}))).unwrap();
            assert_eq!(server.bridge.machine.run(20), RunOutcome::Completed);
            let hits = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
            hits["hits"][0]["stack_memory"][0]["bytes"].as_str().unwrap().to_owned()
        };
        assert_eq!(read(4, 248), "0c3c2b2c0400000011111111");
        assert_eq!(read(8, 248), "0c3c2b2c080000001111111122222222");
        assert_eq!(read(0, 248), "0c3c2b2c00000000");
        assert_eq!(read(u32::MAX, 12), "0c3c2b2cffffffff11111111");
    }

    #[test]
    fn reset_trace_reads_capture_before_and_after_a_guest_store() {
        let mut server = server(&[0xe59f0008, 0xe3a0102a, 0xe5801000, 0xeafffffe, 0x00900000]);
        server.bridge.machine.session.board.write_physical(0x00900000, &[0; 4]).unwrap();
        let spec = ResetObservationSpec::parse(br#"{
            "schema": 1, "sites": {"0x8": "before-store", "0xc": "after-store"},
            "reads": {"0x8": [[9437184, 4], [4, 4]], "0xc": [[9437184, 4], [4, 4]]},
            "hit_limit": 64, "write_ranges": [[9437184, 9437188]], "watch_limit": 32
        }"#).unwrap();
        let mut observer = ResetObserver::begin(&mut server.bridge.machine, &spec).unwrap();
        assert_eq!(server.bridge.machine.run(20), RunOutcome::Completed);
        let reply = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        assert_eq!(reply["hits"][0]["site"], "before-store");
        assert_eq!(reply["hits"][0]["memory"], json!(["00000000", "2a10a0e3"]));
        assert_eq!(reply["hits"][1]["site"], "after-store");
        assert_eq!(reply["hits"][1]["memory"], json!(["2a000000", "2a10a0e3"]));
        for phase in [
            fujimod_xm1::reset_observation::AttachPhase::FirstStart,
            fujimod_xm1::reset_observation::AttachPhase::LiveView,
            fujimod_xm1::reset_observation::AttachPhase::Attached,
        ] {
            observer.boundary(&server.bridge.machine, phase).unwrap();
        }
        observer.finish().unwrap();
    }

    #[test]
    fn reset_register_selection_captures_the_executed_r8_value() {
        for registers in [None, Some("general")] {
            let mut server = server(&[0xe3a0802a, 0xeafffffe]);
            let mut document = json!({"schema": 1, "sites": {"0x4": "loop"},
                "hit_limit": 64, "write_ranges": [[9437184, 9437188]], "watch_limit": 32});
            if let Some(registers) = registers {
                document["registers"] = json!(registers);
            }
            let spec = ResetObservationSpec::parse(&serde_json::to_vec(&document).unwrap()).unwrap();
            let mut observer = ResetObserver::begin(&mut server.bridge.machine, &spec).unwrap();
            assert_eq!(server.bridge.machine.run(20), RunOutcome::Completed);
            let reply = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
            let observed = &reply["hits"][0]["registers"];
            if registers.is_some() {
                let r8 = observed["r8"].as_str().unwrap().strip_prefix("0x").unwrap();
                assert_eq!(u32::from_str_radix(r8, 16).unwrap(), 42);
            } else {
                assert!(observed.get("r8").is_none());
            }
            for phase in [AttachPhase::FirstStart, AttachPhase::LiveView, AttachPhase::Attached] {
                observer.boundary(&server.bridge.machine, phase).unwrap();
            }
            observer.finish().unwrap();
        }
    }

    #[test]
    fn reset_capture_records_arguments_and_dynamic_caller_return() {
        let mut server = server(&[0xe3a01018, 0xeb000001, 0xeafffffe, 0, 0xe3a0002a, 0xe12fff1e, 0x12345678]);
        let spec = ResetObservationSpec::parse(br#"{"schema":1,"sites":{"0x10":"entry"},"hit_limit":16,
            "write_ranges":[[24,28]],"read_ranges":[[24,28]],"fetch_ranges":[[16,24]],"watch_limit":64,
            "captures":{"0x10":{"entry":[{"base":{"register":1},"count":4}],
            "returns":[{"base":{"register":1},"count":4}]}}}"#).unwrap();
        let mut observer = ResetObserver::begin(&mut server.bridge.machine, &spec).unwrap();
        assert_eq!(server.bridge.machine.run(100), RunOutcome::Completed, "{:?}", server.bridge.machine.failure);
        observer.boundary(&server.bridge.machine, AttachPhase::Attached).unwrap();
        let record = serde_json::to_value(observer.finish().unwrap()).unwrap();
        assert_eq!(record["reset"]["instructions"], 0);
        let hits = serde_json::to_value(server.bridge.machine.traces.hits.iter().filter(|hit| hit.core == 0).collect::<Vec<_>>()).unwrap();
        assert_eq!(hits[0]["observation"]["reads"][0]["bytes"], "78563412");
        assert_eq!(hits[1]["observation"]["event"], "return");
        assert_eq!(hits[1]["observation"]["site"], 16);
        assert_eq!(hits[1]["registers"]["r0"], "0x2a");
        assert_eq!(hits[1]["observation"]["reads"][0]["bytes"], "78563412");
    }

    #[test]
    fn trace_sites_beyond_one_engine_point_set_record_hits() {
        let mut server = server(&[0xe2800001, 0xeafffffd]);
        let sites: BTreeMap<String, String> = std::iter::once(("0x00000004".to_owned(), "loop".to_owned()))
            .chain((0..4999u32).map(|index| (format!("{:#010x}", 0x0200_0000 + 4 * index), "absent".to_owned())))
            .collect();
        server.handle(request(json!({"command": "trace-sites", "sites": sites}))).unwrap();
        assert_eq!(server.bridge.machine.run(100), RunOutcome::Completed);
        let hits = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        let hits = hits["hits"].as_array().unwrap();
        assert!(!hits.is_empty() && hits.iter().all(|hit| hit["site"] == "loop"));
    }

    #[test]
    fn trace_hits_pages_concatenate_to_the_whole_record() {
        let mut server = server(&[0xe2800001, 0xeafffffd]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"}}))).unwrap();
        assert_eq!(server.bridge.machine.run(100), RunOutcome::Completed);
        let whole = server.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        let count = whole["count"].as_u64().unwrap() as usize;
        assert!(count > 3);
        let mut paged = Vec::new();
        while paged.len() < count {
            let page = server.handle(request(json!({"command": "trace-hits", "from": paged.len(), "limit": 3}))).unwrap().unwrap();
            assert_eq!(page["count"].as_u64(), Some(count as u64));
            let hits = page["hits"].as_array().unwrap();
            assert!(!hits.is_empty() && hits.len() <= 3);
            paged.extend(hits.iter().cloned());
        }
        assert_eq!(&paged, whole["hits"].as_array().unwrap());
        assert!(serde_json::from_value::<Request>(json!({"command": "trace-hits", "from": 0, "limit": 0})).is_err());
    }

    fn loop_server() -> Server {
        let mut server = server(&[0xe2800001, 0xeafffffd]);
        server.handle(request(json!({"command": "trace-sites", "sites": {"0x00000004": "loop"}}))).unwrap();
        server
    }

    /// Pages from `cursor` until it reaches the recorded count, `limit` hits a request; returns the count.
    fn page_hits(server: &mut Server, cursor: &mut usize, limit: usize, mut each: impl FnMut(&Value)) -> usize {
        loop {
            let page = server.handle(request(json!({"command": "trace-hits", "from": *cursor, "limit": limit}))).unwrap().unwrap();
            let hits = page["hits"].as_array().unwrap();
            hits.iter().for_each(&mut each);
            *cursor += hits.len();
            let count = page["count"].as_u64().unwrap() as usize;
            if *cursor == count {
                return count;
            }
        }
    }

    #[test]
    fn acknowledged_trace_hits_keep_absolute_pages_and_the_whole_receipt() {
        let mut paged = loop_server();
        let mut whole = loop_server();
        let mut cursor = 0;
        let mut hits = Vec::new();
        for _ in 0..5 {
            assert_eq!(paged.bridge.advance(100), Ok(RunOutcome::Completed));
            assert_eq!(whole.bridge.advance(100), Ok(RunOutcome::Completed));
            page_hits(&mut paged, &mut cursor, 7, |hit| hits.push(hit.clone()));
        }
        let reference = whole.handle(request(json!({"command": "trace-hits", "from": 0}))).unwrap().unwrap();
        assert!(cursor > 7);
        assert_eq!(&hits, reference["hits"].as_array().unwrap());
        let at_end = paged.handle(request(json!({"command": "trace-hits", "from": cursor, "limit": 1}))).unwrap().unwrap();
        assert_eq!((at_end["count"].as_u64(), at_end["hits"].as_array().map(Vec::len)), (reference["count"].as_u64(), Some(0)));
        assert!(paged.handle(request(json!({"command": "trace-hits", "from": cursor - 1}))).is_err());
        let receipts = [&mut paged, &mut whole].map(|server| {
            server.write_receipt(None).unwrap();
            let files: Vec<_> = std::fs::read_dir(&server.output).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            let receipt: Value = serde_json::from_slice(&read(&server.output.join("emulator-session.json")).unwrap()).unwrap();
            std::fs::remove_dir_all(&server.output).unwrap();
            (files, receipt["contexts"].clone())
        });
        assert_eq!(receipts[0], receipts[1]);
        assert_eq!(receipts[0].1, reference["hits"]);
    }

    /// Hits the high-hit loop records while a client pages it.
    const HIGH_HIT_LOOP: usize = 1_000_000;
    /// Hits the loop records while the client only asks for the count.
    const UNACKNOWLEDGED_HITS: usize = 400_000;
    /// Peak resident growth admitted while a client pages the high-hit loop.
    const PAGED_GROWTH_LIMIT_KIB: u64 = 64 * 1024;

    fn status_kib(field: &str) -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find_map(|line| line.strip_prefix(field)).unwrap();
        line.trim().trim_end_matches("kB").trim().parse().unwrap()
    }

    /// The process's peak resident growth over `work`.
    fn peak_growth_kib(work: impl FnOnce()) -> u64 {
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        let baseline = status_kib("VmRSS:");
        work();
        status_kib("VmHWM:") - baseline
    }

    #[test]
    fn a_paged_high_hit_loop_keeps_bridge_memory_bounded() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tests::paged_high_hit_loop", "--exact", "--ignored", "--test-threads", "1"])
            .status().unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "measures its process's peak memory; a_paged_high_hit_loop_keeps_bridge_memory_bounded runs it alone"]
    fn paged_high_hit_loop() {
        let mut server = loop_server();
        let mut cursor = 0;
        let mut previous = 0;
        let mut check = |hit: &Value| {
            let instructions = hit["instructions"].as_u64().unwrap();
            assert!(hit["site"] == "loop" && instructions >= previous);
            previous = instructions;
        };
        assert_eq!(server.bridge.advance(20_000), Ok(RunOutcome::Completed));
        page_hits(&mut server, &mut cursor, 4096, &mut check);
        let paged = peak_growth_kib(|| while cursor < HIGH_HIT_LOOP {
            assert_eq!(server.bridge.advance(20_000), Ok(RunOutcome::Completed));
            page_hits(&mut server, &mut cursor, 4096, &mut check);
        });
        let unacknowledged = peak_growth_kib(|| loop {
            assert_eq!(server.bridge.advance(20_000), Ok(RunOutcome::Completed));
            let reply = server.handle(request(json!({"command": "trace-hits", "from": cursor, "limit": 1}))).unwrap().unwrap();
            if reply["count"].as_u64().unwrap() as usize >= cursor + UNACKNOWLEDGED_HITS { break; }
        });
        std::fs::remove_dir_all(&server.output).unwrap();
        assert!(paged < PAGED_GROWTH_LIMIT_KIB, "peak resident growth {paged} KiB over {cursor} paged hits");
        assert!(unacknowledged > 4 * PAGED_GROWTH_LIMIT_KIB, "peak resident growth {unacknowledged} KiB over {UNACKNOWLEDGED_HITS} unacknowledged hits");
    }

    #[test]
    fn reset_observation_ends_one_write_segment_and_hit_range_per_attach_phase() {
        let mut server = server(&[0xe3a01609, 0xe2800001, 0xe5810000, 0xeafffffc]);
        let spec = ResetObservationSpec::parse(concat!(r#"{"schema":1,"sites":{"0x00000008":"store"},"hit_limit":100000,"#,
            r#""write_ranges":[[9437184,9437188]],"watch_limit":4096}"#).as_bytes()).unwrap();
        let mut observer = ResetObserver::begin(&mut server.bridge.machine, &spec).unwrap();
        for phase in [AttachPhase::FirstStart, AttachPhase::LiveView, AttachPhase::Attached] {
            assert_eq!(server.bridge.machine.run(60), RunOutcome::Completed);
            observer.boundary(&server.bridge.machine, phase).unwrap();
        }
        let record = serde_json::to_value(observer.finish().unwrap()).unwrap();
        assert_eq!(record["reset"]["instructions"], 0);
        let segments = record["segments"].as_array().unwrap();
        assert_eq!(segments.iter().map(|segment| segment["phase"].as_str().unwrap()).collect::<Vec<_>>(),
            ["first-start", "live-view", "attached"]);
        let mut previous = 0;
        for segment in segments {
            let hits = segment["hits_end"].as_u64().unwrap();
            assert!(hits > previous);
            previous = hits;
            let rows = segment["watch"]["records"].as_array().unwrap();
            assert!(!rows.is_empty() && rows.iter().all(|row| row["source"] == "cpu-write" && row["physical"] == 0x0090_0000));
        }
        assert_eq!(server.bridge.machine.traces.hits.len() as u64, previous);
    }

    #[test]
    fn a_strict_ui_conversion_boots_without_the_declared_conversion() {
        let conversion = json!({"name": "ui_conversion", "model": {"kind": "adapter",
            "adapter": {"implementation": fujimod_xm1::ui_conversion::IMPLEMENTATION}}});
        let other = json!({"name": "serial_spi1", "model": {"kind": "spi-controller"}});
        let window = |node: &str| json!({"node": node, "base": 0, "size": 4});
        let document = serde_json::to_vec(&json!({"devices": {"nodes": [conversion, other]},
            "provenance": {"windows": [window("ui_conversion"), window("serial_spi1")]}})).unwrap();
        let declared = UiConversionProfile::parse("declared-ui-cpu-fallback").unwrap();
        let strict = UiConversionProfile::parse("strict").unwrap();
        assert_eq!(declared.document(document.clone()).unwrap(), document);
        let stripped: Value = serde_json::from_slice(&strict.document(document).unwrap()).unwrap();
        assert_eq!(stripped["devices"]["nodes"], json!([other]));
        assert_eq!(stripped["provenance"]["windows"], json!([window("serial_spi1")]));
        let without = serde_json::to_vec(&json!({"devices": {"nodes": [other]}, "provenance": {"windows": []}})).unwrap();
        assert!(strict.document(without).is_err());
        assert!(UiConversionProfile::parse("fallback").is_err());
    }

    #[test]
    fn a_record_nand_keys_the_attach_checkpoint_only_when_given() {
        use fujimod_xm1::nand_image::{CommittedImage, PAGES_PER_BLOCK, PAGE_BYTES, SPARE_BYTES};
        let pages = fujimod_xm1::adjustment::BLOCKS
            .flat_map(|block| block * PAGES_PER_BLOCK..(block + 1) * PAGES_PER_BLOCK)
            .map(|row| (row, (vec![0u8; PAGE_BYTES], vec![0xffu8; SPARE_BYTES])))
            .collect();
        let adjustment = CommittedImage::compose(&[0u8; 16], &pages).unwrap();
        let inputs = Inputs {
            document_bytes: b"run".to_vec(),
            update: b"dat".to_vec(),
            boot_rom: b"rom".to_vec(),
            nand: BootSource::InitialSeeded { adjustment: AdjustmentNand::parse(&adjustment).unwrap(), records: None },
            card: None,
        };
        let arguments = |record_nand: Option<&str>| Arguments {
            run: "run.json".into(),
            boot_rom: "rom".into(),
            installed_dat: "dat".into(),
            adjustment_nand: Some("adjustment.nand".into()),
            committed_nand: None,
            record_nand: record_nand.map(PathBuf::from),
            output: "out".into(),
            checkpoints: "checkpoints".into(),
            sd_card_image: None,
            reset_observation: None,
            sd_ram_image: None,
            native_sd_gate: None,
            attach_hold: None,
            fresh_boot: false,
            ui_conversion: UiConversionProfile::DeclaredCpuFallback,
            programmed_settings: false,
            first_start_keys: None,
            af_reset: AfResetMode::Disabled,
            ram_capture: RamCapture::Disabled,
            presentation_sites: None,
            stack_observation: None,
            lz: LzDiagnostics::default(),
        };
        let without = boot_key(&arguments(None), &inputs, &adjustment, None, None, None).unwrap();
        let first = boot_key(&arguments(Some("a.nand")), &inputs, &adjustment, Some(b"first"), None, None).unwrap();
        let moved = boot_key(&arguments(Some("b.nand")), &inputs, &adjustment, Some(b"first"), None, None).unwrap();
        let second = boot_key(&arguments(Some("a.nand")), &inputs, &adjustment, Some(b"second"), None, None).unwrap();
        let image = RamImage::new(vec![0; 4]).unwrap();
        let sd = boot_key(&arguments(None), &inputs, &adjustment, None, None, Some(&image)).unwrap();
        assert_ne!(sd.key, without.key, "an SD-booted attach checkpoint must not be restored for a NAND boot");
        assert!(without.inputs["record_nand"].is_null());
        assert_eq!(first.inputs["record_nand"], sha256(b"first"));
        assert_eq!(first.key, moved.key);
        assert_ne!(first.key, second.key);
        assert_ne!(first.key, without.key);
    }
}

