//! Stock/owned display scanout pair on the natural no-card menu route: every entry into a retired stock body,
//! its bus traffic on the display banks, the callbacks it drains and the record words it changes, with a
//! continuous fetch/write guard over the retired bodies and the owned fixed range.

mod scanout_pair_clock;
mod scanout_pair_laws;
mod scanout_pair_media;
mod scanout_pair_ranges;
mod scanout_pair_registrations;
mod scanout_pair_route;

use fujimod_emulator::board::factory::MemoryMap;
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator_cpu::{Register, arm};
use fujimod_xm1::bridge::{Inputs as SdInputs, read, sha256, write};
use fujimod_xm1::guest::{RouteKey, ShutterStage, set_adc};
use fujimod_xm1::r4f::Thumb;
use fujimod_xm1::machine::{Machine, RunOutcome, TICKS_PER_MS};
use fujimod_xm1::retired::Receipt as RetiredReceipt;
use fujimod_xm1::run::{self, RunDocument, ValidatedUpdate};
use fujimod_xm1::sd_rom_observe::{RomInputs, load_inputs, observe_vector};
use scanout_pair_clock::{Clock, INSTRUCTIONS_PER_TICK, Span, VECTOR_ACQUIRED, VECTOR_HEADS, VectorCounts, annotate, commit_clocks, windows};
use scanout_pair_laws::*;
use scanout_pair_media::Media;
use scanout_pair_ranges::{Access, AccessBatch, Ranges};
use scanout_pair_route::{Binding, Presenting, bind_frame};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "scanout-pair stock CONTRACT DAT ANALYSIS RUN ROM OUTPUT\n\
    scanout-pair owned CONTRACT DAT ANALYSIS RUN ROM STOCK_DIR OUTPUT\n\
    scanout-pair stock-sd (play|menu|live-view|play-engine-zero|menu-engine-zero) CONTRACT ANALYSIS RUN ROM DAT COMMITTED_NAND CARD FFBOOT_BYTES OUTPUT\n\
    scanout-pair owned-sd (play|menu|live-view|play-engine-zero|menu-engine-zero) CONTRACT ANALYSIS RUN ROM DAT COMMITTED_NAND CARD FFBOOT_BYTES STOCK_DIR OUTPUT\n\
    scanout-pair check STOCK_DIR OWNED_DIR REPORT_JSON\n\
    scanout-pair qualify STOCK_DIR OWNED_DIR REGISTER_ORDER_DIR SKIPPED_DRAIN_DIR REPORT_JSON\n\
    scanout-pair transactions STOCK_DIR OWNED_DIR REPORT_JSON\n\
    scanout-pair tail BASE_DIR CANDIDATE_DIR REPORT_JSON [TRACED_OUTLIERS_JSON] [--band TICKS --drift TICKS]";
const ALIAS: u32 = 0x4000_0000;
const IMAGE4: u32 = 0x61c400;
const LABEL: &str = "scanout";
const DISPLAY_BANKS: (u64, u64) = (0xfff69000, 0xfff6f000);
/// Banks whose ordered accesses a role records whole, outside call attribution: SPI1, the graphics registers,
/// the display clock words, the lamp line, the panel control port (3), the serial chip-select ports (11: LCD;
/// 12: backup and codec), the panel level word and SPI0.
const EXTRA_BANKS: [(u64, u64); 8] = [
    (0xfff84040, 0xfff84080), (0xfff78000, 0xfff7c000), (0xfff88000, 0xfff88040), (0xfff893c0, 0xfff893c4),
    (0xfff890c0, 0xfff89100), (0xfff892c0, 0xfff89340), (0xfff86008, 0xfff8600c),
    (0xfff84000, 0xfff84040),
];
/// Recorded beside `EXTRA_BANKS` when a pad script runs: ports 0 and 2, the analog results and the AV clock.
const INPUT_BANKS: [(u64, u64); 4] = [(0xfff89000, 0xfff89040), (0xfff89080, 0xfff890c0), (0xfff8a030, 0xfff8a060), (0xfff88040, 0xfff88060)];
const BUS_LIMIT: usize = 1 << 20;
/// The display timing generator's two register banks (FujiMod `emulator-exr2-display` `timing::BASES`).
const TIMING_BANKS: [(u64, u64); 2] = [(0xfff6a000, 0xfff6a040), (0xfff6d000, 0xfff6d040)];
const WATCH_LIMIT: usize = 1 << 20;
const HIT_LIMIT: usize = 1 << 16;
const KEY_HOLD: u64 = 8_000_000;
const FRAME_WAIT: u64 = 1_000_000;
/// Receipts whose checkpoints carry the wait steps they took before their frame.
const RECEIPT_SCHEMA: u32 = 3;
/// The native gate's detached scanout deadline after the mode-1 vector.
const DETACHED_TICKS: u64 = 2_600 * TICKS_PER_MS;
const GPIO_HOLD_TICKS: u64 = 100 * TICKS_PER_MS;
const LIVE_VIEW_WINDOW_TICKS: u64 = 5_000 * TICKS_PER_MS;
const HALF_PRESS_HOLD_TICKS: u64 = 1_000 * TICKS_PER_MS;
/// The display selection copy `0x6ce930(state 0x955af8, request)`: a nonzero request word 2 becomes the selection
/// word `0x955b08` (0 becomes 1), and the selected engine is 1 only when `0x955b20` is 0 and `0x955b08` is 1.
const SELECTION_COPY: u32 = 0x6ce930;
/// The request word 2 an engine-zero route writes: nonzero and not 1.
const ENGINE_ZERO_SELECTION: u32 = 2;

fn require(condition: bool, reason: &str) -> Result<(), String> { if condition { Ok(()) } else { Err(reason.into()) } }

fn in_windows(windows: &[(u64, u64)], tick: u64) -> bool { windows.is_empty() || windows.iter().any(|(low, high)| *low <= tick && tick < *high) }

/// When a route's key and PLAY presses start. `Absolute`: where the previous step ended, and an owned role replays
/// the stock role's ticks. `Offset`: `ticks` after that, as one more replayed step. `FrameAligned`: `delta` ticks after
/// the role's own next line-56 request, the display timing generator's phase-2 interrupt that `commit_one` serves; an
/// owned role takes its line-56 request nearest the stock role's and replays the stock ticks that follow offset by the
/// difference. Set for a stock role by `XM1_SCANOUT_INPUT_TIMING=absolute|offset:TICKS|frame-aligned:DELTA`; an owned
/// role takes its stock receipt's.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "mode")]
enum InputTiming { #[default] Absolute, Offset { ticks: u64 }, FrameAligned { delta: u64 } }

impl InputTiming {
    fn from_env() -> Result<Option<Self>, String> {
        let Ok(value) = std::env::var("XM1_SCANOUT_INPUT_TIMING") else { return Ok(None) };
        match value.split_once(':') {
            None if value == "absolute" => Ok(Some(Self::Absolute)),
            Some(("offset", ticks)) => ticks.parse().map(|ticks| Some(Self::Offset { ticks })).map_err(|error: std::num::ParseIntError| error.to_string()),
            Some(("frame-aligned", delta)) => delta.parse().map(|delta| Some(Self::FrameAligned { delta })).map_err(|error: std::num::ParseIntError| error.to_string()),
            _ => Err("XM1_SCANOUT_INPUT_TIMING is absolute, offset:TICKS or frame-aligned:DELTA".into()),
        }
    }
}

/// The line-56 request a frame-aligned press waited for, and the frame period it recurs at.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct FrameRef { line56: u64, period: u64 }

/// The line-56 request ticks the display timing generator is scheduled to raise: FujiMod `emulator-exr2-display`
/// `Timing`, bank 1 (lines 0x37/0x38), whose phase 2 (line 0x38) falls at its frame start plus that phase's offset.
struct Line56 { first: i64, period: i64 }

impl Line56 {
    fn read(machine: &Machine) -> Result<Self, String> {
        let states = machine.session.board.device_states("display-timing")?;
        let state = states.as_array().filter(|states| states.len() == 1).map(|states| &states[0]).ok_or("expected one display timing device")?;
        let bank = &state["banks"][1];
        require(bank["enabled"] == true || bank["inferred_running"] == true, "display timing bank 1 is not running")?;
        let period = state["frame_period_ticks"].as_i64().filter(|period| *period > 0).ok_or("display timing has no frame period")?;
        let index = state["phase_order"].as_array().and_then(|order| order.iter().position(|phase| phase == 2)).ok_or("display timing has no phase 2")?;
        let offset = state["offsets"][index].as_i64().ok_or("display timing has no phase offsets")?;
        let start = bank["frame_start"].as_i64().ok_or("display timing bank 1 has no frame start")?;
        Ok(Self { first: start + offset, period })
    }

    fn at_or_after(&self, tick: u64) -> Result<FrameRef, String> {
        let tick = i64::try_from(tick).map_err(|error| error.to_string())?;
        let line56 = self.first + (tick - self.first).div_euclid(self.period) * self.period;
        let line56 = if line56 < tick { line56 + self.period } else { line56 };
        Ok(FrameRef { line56: u64::try_from(line56).map_err(|error| error.to_string())?, period: self.period as u64 })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Role { Stock, Owned }

/// The no-card boot to the shooting menu, or a native SD cold boot through the detached scanout deadline
/// followed by PLAY, by MENU, down, BACK and PLAY, or by a minute of live view, MENU, BACK, two half presses, Q, BACK and PLAY. An engine-zero route writes `ENGINE_ZERO_SELECTION` to
/// request word 2 at every entry to `SELECTION_COPY`, so every display selection takes the engine-0 arm.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Route { #[default] NoCardMenu, SdPlay, SdMenu, SdPlayEngineZero, SdMenuEngineZero, SdLiveView }

impl Route {
    fn sd(self) -> bool { self != Route::NoCardMenu }
    fn menu_keys(self) -> bool { matches!(self, Route::SdMenu | Route::SdMenuEngineZero) }
    fn engine_zero(self) -> bool { matches!(self, Route::SdPlayEngineZero | Route::SdMenuEngineZero) }
    fn pictures(self) -> Pictures { if self.engine_zero() { Pictures::NoneExist } else { Pictures::AtEveryCheckpoint } }
}

/// What a route declares of its checkpoints' pictures. An engine-zero route shows calls and register writes only: engine 0
/// has no canvas there.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Pictures { AtEveryCheckpoint, NoneExist }

/// `Checkpoint::frame_sha256` where engine 0's window has no canvas to lie in, the one absence `Pictures::NoneExist` admits.
const NO_CANVAS: &str = "frame refused: Video window outside the canvas";

enum Boot {
    NoCard { run: Vec<u8>, rom: Vec<u8>, dat: ValidatedUpdate },
    Sd { inputs: SdInputs, identities: RomInputs, length: NonZeroUsize },
}

#[derive(Clone, Copy)]
enum Input { Key(RouteKey), Play, HalfPress }

#[derive(Deserialize)]
struct Range { low: u32, high: u32 }
#[derive(Deserialize)]
struct Named { name: String, address: u32 }
#[derive(Deserialize)]
struct Published { address: u32, old: u32, new: u32 }
#[derive(Deserialize)]
struct Contract { schema: u32, subsystem: String, carriers: Vec<Range>, entries: Vec<Named>, publications: Vec<Published>, body: Range }

struct Inputs {
    role: Role, route: Route, contract_sha256: String, run_sha256: String, rom_sha256: String, update_sha256: String, boot: Boot,
    /// The image directory holding the contract, a retired-span declaration source of every role.
    declarations: PathBuf,
    timing: InputTiming,
    /// Image 4 as the role runs it: canonical for stock, canonical with the entry branches for owned.
    image4: Vec<u8>, entries: Vec<u32>, body: (u32, u32),
    /// The retired stock bodies the contract names, a subset of `CARRIERS`; the others run stock code in both roles.
    carriers: Vec<(u32, u32)>,
    /// The owned role's route: the board tick each stock route point ended at, the stock checkpoints' wait steps
    /// and the stock receipt's digest.
    schedule: Option<Schedule>,
}

struct Schedule { ticks: Vec<u64>, frames: Vec<Option<FrameRef>>, waits: Vec<u32>, digest: String }

/// The SD forms carry a route word and three more boot inputs; both forms share the contract, analysis, run and
/// ROM positions after it.
fn load(arguments: &[String]) -> Result<Inputs, String> {
    let (role, route, arguments) = match arguments[0].as_str() {
        "stock" => (Role::Stock, Route::NoCardMenu, arguments.to_vec()),
        "owned" => (Role::Owned, Route::NoCardMenu, arguments.to_vec()),
        command => {
            let role = if command == "stock-sd" { Role::Stock } else { Role::Owned };
            let route = match arguments[1].as_str() {
                "play" => Route::SdPlay, "menu" => Route::SdMenu, "live-view" => Route::SdLiveView,
                "play-engine-zero" => Route::SdPlayEngineZero, "menu-engine-zero" => Route::SdMenuEngineZero,
                _ => return Err(USAGE.into()),
            };
            // Rearranged to the no-card positions: CONTRACT DAT ANALYSIS RUN ROM [STOCK_DIR] OUTPUT, then NAND CARD LENGTH.
            let a = &arguments[2..];
            let mut shaped = vec![command.to_owned(), a[0].clone(), a[4].clone(), a[1].clone(), a[2].clone(), a[3].clone()];
            shaped.extend(a[8..].iter().cloned());
            shaped.extend([a[5].clone(), a[6].clone(), a[7].clone()]);
            (role, route, shaped)
        }
    };
    let declarations = Path::new(&arguments[1]).parent().map(|directory|
        if directory.as_os_str().is_empty() { PathBuf::from(".") } else { directory.to_path_buf() })
        .ok_or("the contract path names no directory")?;
    let contract_bytes = read(Path::new(&arguments[1]))?;
    let contract: Contract = serde_json::from_slice(&contract_bytes).map_err(|error| error.to_string())?;
    require(contract.schema == 2 && contract.subsystem == "display_scanout", "contract is not a display scanout fixed-bank contract")?;
    let carriers: Vec<(u32, u32)> = contract.carriers.iter().map(|range| (range.low, range.high)).collect();
    require(!carriers.is_empty() && carriers.iter().all(|carrier| CARRIERS.contains(carrier)), "contract carriers are not retired bodies")?;
    require(contract.publications.iter().all(|row| carriers.iter().any(|(low, high)| *low <= row.address && row.address < *high)),
        "a published entry lies outside the contract's retired bodies")?;
    let names = ["isr_one", "isr_zero", "scheduler_register", "capture", "item_configuration", "range_packet", "range_enabled",
        "group_options", "commit", "commit_zero", "commit_one", "blank"];
    require(contract.entries.len() == Entry::ALL.len() && contract.entries.iter().zip(Entry::ALL).zip(names)
        .all(|((named, entry), name)| named.name == format!("xm1_scanout_{name}") && named.address == entry.address()), "contract entries differ")?;
    let mut image4 = read(&Path::new(&arguments[3]).join("lz/id4-0061c400.bin"))?;
    require(sha256(&image4) == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16", "canonical image 4 differs")?;
    let mut unpublished = Entry::ALL.map(Entry::address).into_iter();
    require(!contract.publications.is_empty() && contract.publications.iter().all(|row| unpublished.any(|address| address == row.address)),
        "contract publications are not an ordered subset of the entries")?;
    for row in &contract.publications {
        let offset = (row.address - IMAGE4) as usize;
        require(image4[offset..offset + 4] == row.old.to_le_bytes(), "publication preimage differs from canonical image 4")?;
        if role == Role::Owned { image4[offset..offset + 4].copy_from_slice(&row.new.to_le_bytes()); }
    }
    let run = read(Path::new(&arguments[4]))?;
    let rom = read(Path::new(&arguments[5]))?;
    require(sha256(&rom) == "4ecedfbfc1910bde488d36abe4380621f8845e6afcfc6cf54a49a33ec0abf9be", "the pair requires the canonical boot ROM")?;
    require(route != Route::NoCardMenu || sha256(&run) == "efa32ff8d2a378ba9e098ac28015faf82856765c866d5db5b97cb1c38342deef",
        "the no-card pair requires the canonical no-card run")?;
    let tail = if route == Route::NoCardMenu { 0 } else { 3 };
    let schedule = match role {
        Role::Stock => None,
        Role::Owned => {
            let bytes = read(&Path::new(&arguments[6]).join("receipt.json"))?;
            let stock: Receipt = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            require(stock.role == Role::Stock && stock.complete && !stock.points.is_empty() && stock.route == route,
                "the owned route needs a complete stock receipt of the same route")?;
            if let Some(refusal) = RetiredReceipt::refusal(stock.retired.as_ref()) {
                return Err(format!("stock receipt refused: {refusal}"));
            }
            Some(Schedule {
                ticks: stock.points.iter().map(|point| point.tick).collect(),
                frames: stock.points.iter().map(|point| point.frame).collect(),
                waits: stock.checkpoints.iter().map(|checkpoint| checkpoint.waits).collect(),
                digest: sha256(&bytes),
            })
        }
    };
    let requested = InputTiming::from_env()?;
    let timing = match &schedule {
        None => requested.unwrap_or_default(),
        Some(_) => {
            let bytes = read(&Path::new(&arguments[6]).join("receipt.json"))?;
            let stock: Receipt = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            require(requested.is_none_or(|requested| requested == stock.input_timing), "XM1_SCANOUT_INPUT_TIMING differs from the stock receipt's input timing")?;
            stock.input_timing
        }
    };
    let dat = read(Path::new(&arguments[2]))?;
    let (run_sha256, rom_sha256) = (sha256(&run), sha256(&rom));
    let (boot, update_sha256) = if route == Route::NoCardMenu {
        let update_sha256 = sha256(&dat);
        (Boot::NoCard { run, rom, dat: ValidatedUpdate(dat) }, update_sha256)
    } else {
        let at = arguments.len() - tail;
        let length = arguments[at + 2].parse::<NonZeroUsize>().ok().filter(|n| n.get() <= 32 << 20).ok_or(USAGE)?;
        let (inputs, identities) = load_inputs([OsStr::new(&arguments[4]), OsStr::new(&arguments[5]), OsStr::new(&arguments[2]),
            OsStr::new(&arguments[at]), OsStr::new(&arguments[at + 1])])?;
        let card = inputs.card.as_ref().ok_or("the SD pair requires a card")?.image.sha256.clone();
        (Boot::Sd { inputs, identities, length }, card)
    };
    Ok(Inputs {
        role, route, contract_sha256: sha256(&contract_bytes), run_sha256, rom_sha256, update_sha256, boot, declarations, timing, image4,
        entries: contract.publications.iter().map(|row| row.address).collect(), body: (contract.body.low, contract.body.high), schedule, carriers,
    })
}

fn register(machine: &Machine, core: usize, number: u8) -> Result<u32, String> {
    u32::try_from(machine.session.board.read_register(core, Register::Arm32(arm::Register::R(number)))?).map_err(|error| error.to_string())
}

fn words(machine: &Machine, address: u32, count: u32) -> Result<Vec<u32>, String> {
    let bytes = machine.read(u64::from(address), count as usize * 4)?;
    Ok(bytes.chunks_exact(4).map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect())
}

/// Words as `core` sees them, which includes its tightly coupled stack memory.
fn core_words(machine: &Machine, core: usize, address: u32, count: usize) -> Result<Vec<u32>, String> {
    let mut bytes = vec![0; count * 4];
    machine.session.board.read_memory(core, u64::from(address), &mut bytes)?;
    Ok(bytes.chunks_exact(4).map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect())
}

fn core_instructions(machine: &Machine) -> Result<[u64; 2], String> {
    machine.session.board.instruction_counts().try_into().map_err(|_| "expected two cores".into())
}

fn region_words(machine: &Machine) -> Result<Vec<(u32, u32)>, String> {
    let mut result = Vec::new();
    for (start, length) in REGIONS {
        for (index, value) in words(machine, start, length / 4)?.into_iter().enumerate() { result.push((start + 4 * index as u32, value)); }
    }
    Ok(result)
}

/// A commit's first then second six slots, or the scheduler's one-shot then persistent callback words.
fn drain_words(machine: &Machine, call: &Call) -> Result<Vec<u32>, String> {
    match (call.entry, call.engine) {
        (_, Some(engine)) => words(machine, runtime(engine.min(1)) + 0x24, 12),
        (Entry::IsrOne | Entry::IsrZero, None) => scheduler_words(machine),
        _ => Ok(Vec::new()),
    }
}

fn scheduler_words(machine: &Machine) -> Result<Vec<u32>, String> {
    let mut result = Vec::new();
    for base in [SCHEDULER + 0x54, SCHEDULER + 0x14] { for slot in 0..4 { result.push(machine.word(u64::from(base + slot * 16 + 8))?); } }
    Ok(result)
}

fn front_state(machine: &Machine, engine: u32) -> Result<FrontState, String> {
    let front = machine.read(u64::from(FRONT), 1)?[0];
    let image = machine.word(u64::from(STAGE_IMAGES + 4 * u32::from(front.min(1))))?;
    let image_address = machine.word(u64::from((image & !ALIAS) + 0x1c))?;
    Ok(FrontState { front, image_address, shadow: machine.word(u64::from(saved(engine.min(1)) + 0xb0))? })
}

fn menu(machine: &Machine) -> Result<Option<[u32; 3]>, String> {
    machine.menu().map(|value| value.map(|value| [value.menu_id, value.setting_id, value.cursor]))
}

/// The physical code range `XM1_SCANOUT_FETCH_PROFILE` records fetches in: the loaders, the images and the bank.
const FETCH_PROFILE: (u64, u64) = (0x40000, 0x150_0000);
/// The longest run between drains while a fetch profile records or readout mode counts ranges, so no watch interval reaches `WATCH_LIMIT` rows.
const FETCH_DRAIN_INSTRUCTIONS: u64 = 400_000;

/// What `XM1_SCANOUT_FETCH_PROFILE` keeps of each fetch in `FETCH_PROFILE` inside the tick windows.
enum FetchProfile {
    /// Every fetch as `[core, pc, tick]`, written to `fetch-profile.json`.
    Rows(Vec<[u64; 3]>),
    /// `XM1_SCANOUT_FETCH_PROFILE=counts`: fetches per window index, core and pc, written to `fetch-counts.json` as
    /// `[window, core, pc, count]` rows.
    Counts(BTreeMap<[u64; 3], u64>),
}

impl FetchProfile {
    fn from_env() -> Option<Self> {
        std::env::var_os("XM1_SCANOUT_FETCH_PROFILE").map(|value| if value == "counts" { Self::Counts(BTreeMap::new()) } else { Self::Rows(Vec::new()) })
    }

    fn record(&mut self, windows: &[(u64, u64)], core: u64, pc: u64, tick: u64) {
        let Some(window) = windows.iter().position(|(low, high)| *low <= tick && tick < *high) else { return };
        match self {
            Self::Rows(rows) => rows.push([core, pc, tick]),
            Self::Counts(counts) => *counts.entry([window as u64, core, pc]).or_insert(0) += 1,
        }
    }

    fn write(&self, output: &Path) -> Result<(), String> {
        match self {
            Self::Rows(rows) => write(&output.join("fetch-profile.json"), &serde_json::to_vec(rows).map_err(|error| error.to_string())?),
            Self::Counts(counts) => {
                let rows: Vec<[u64; 4]> = counts.iter().map(|([window, core, pc], count)| [*window, *core, *pc, *count]).collect();
                write(&output.join("fetch-counts.json"), &serde_json::to_vec(&rows).map_err(|error| error.to_string())?)
            }
        }
    }
}

/// The guard's fetch/write classes, and CPU reads and writes of the compared record words.
fn guard_ranges(carriers: &[(u32, u32)], body: (u32, u32), watched: &Ranges) -> Vec<WatchRange> {
    carriers.iter().map(|(low, high)| WatchRange { start: u64::from(*low), end: u64::from(*high), kinds: WatchKinds::CPU_FETCH.union(WatchKinds::WRITES) })
        .chain([WatchRange { start: u64::from(body.0), end: u64::from(body.1), kinds: WatchKinds::CPU_FETCH }])
        .chain(watched.classes())
        .chain(REGIONS.iter().map(|(start, length)| WatchRange {
            start: u64::from(*start), end: u64::from(start + length), kinds: WatchKinds::CPU_READ.union(WatchKinds::CPU_WRITE),
        }))
        .collect()
}

/// `fetches` counts instruction fetches per address in the retired bodies and the owned range.
#[derive(Default)]
struct Guard { carrier_fetches: u64, body_fetches: u64, installation_writes: u64, first_fetch: bool, fetches: BTreeMap<u32, u64>,
    ranges: Ranges }

impl Guard {
    /// Retired bodies change only through the image-4 load before their first fetch. In the owned role the only
    /// retired words fetched are the published entry branches.
    fn batch(&mut self, batch: &AccessBatch, role: Role, entries: &[u32], body: (u32, u32), carriers: &[(u32, u32)]) -> Result<(), String> {
        require(batch.complete(WATCH_LIMIT), "guard watch overflowed or refused")?;
        for row in &batch.records {
            if self.ranges.count(row)? { continue; }
            let low = u32::try_from(row.physical).map_err(|error| error.to_string())?;
            let high = low.checked_add(u32::try_from(row.size).map_err(|error| error.to_string())?).ok_or("guard row overflows")?;
            if matches!(row.source, Access::CpuFetch) && body.0 <= low && high <= body.1 {
                self.body_fetches += 1;
                *self.fetches.entry(low).or_insert(0) += 1;
                continue;
            }
            if !carriers.iter().any(|(start, end)| low < *end && *start < high) { continue; }
            match row.source {
                Access::CpuFetch => {
                    require(role == Role::Stock || (row.size == 4 && entries.contains(&low)), "owned role fetched a retired stock body word")?;
                    self.first_fetch = true;
                    self.carrier_fetches += 1;
                    *self.fetches.entry(low).or_insert(0) += 1;
                }
                Access::ModelBusWrite if !self.first_fetch => self.installation_writes += 1,
                Access::CpuWrite | Access::HostWrite | Access::ModelBusWrite => return Err("retired body modified outside the image-4 load".into()),
                Access::CpuRead | Access::HostRead | Access::ModelBusRead => {}
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Transaction { cpu: usize, pc: u64, address: u64, operation: String, value: u64 }

/// One access to an `EXTRA_BANKS` register, in bus order.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
struct ExtraRow { cpu: usize, pc: u32, address: u32, write: bool, value: u32 }
#[derive(Deserialize)]
struct TransactionBatch { transactions: Vec<Transaction>, omitted: u64 }

enum Open {
    /// `scope` is the call that collects bus rows and callbacks while this frame is the innermost frame.
    /// `painted` is the stack below a capture's entry `sp` that `PAINT` filled, with the bytes it held before.
    Frame { call: usize, scope: usize, lr: u32, sp: u32, before: Vec<(u32, u32)>, sampled: bool, painted: Option<(u32, Vec<u8>)> },
    Callback { call: usize, callback: usize, lr: u32, sp: u32 },
}
/// One execution of a watched instruction: its clocks (global and per core), its registers and status words, the task
/// whose stack holds `sp` (domain, slot, id; from the stock task definitions) and up to `stack_words` stack words from
/// `sp` up, which hold the caller chain's saved `lr`s (none when `sp`, as in IRQ mode at the vector, is not mapped).
/// `registers` is r0-r3 and `upper_registers` r4-r12.
#[derive(Serialize)]
struct StoreHit { index: usize, pc: u32, core: usize, tick: u64, extra_rows: usize, instructions: u64, core_instructions: [u64; 2], sp: u32, lr: u32,
    cpsr: u32, spsr: u32, registers: [u32; 4], upper_registers: [u32; 9], fpexc: u32, fpscr: u32, cpacr: u32, tpidrurw: u32,
    task: Option<[u32; 3]>, stack: Vec<u32> }
/// Stack words per hit unless `XM1_SCANOUT_WATCH_STACK_WORDS` sets another count.
const STORE_STACK_WORDS: u32 = 128;
fn store_hit(machine: &Machine, core: usize, pc: u32, index: usize, extra_rows: usize, stack_words: u32) -> Result<StoreHit, String> {
    let sp = register(machine, core, 13)?;
    let registers = [register(machine, core, 0)?, register(machine, core, 1)?, register(machine, core, 2)?, register(machine, core, 3)?];
    let mut upper_registers = [0; 9];
    for (number, value) in (4u8..).zip(upper_registers.iter_mut()) { *value = register(machine, core, number)?; }
    let mut task = None;
    for (domain, (ids, definitions)) in [(0x0006_22d4u32, 0x0005_beacu32), (0x000f_2294, 0x000e_be6c)].into_iter().enumerate() {
        for slot in 1..=120u32 {
            let words = words(machine, definitions + 0x28 * (slot - 1) + 0x10, 2)?;
            let (size, base) = (words[0], words[1] & !ALIAS);
            if size != 0 && size <= 0x10000 && (base..base + size).contains(&(sp & !ALIAS)) {
                task = Some([domain as u32 + 1, slot, words_at(machine, ids + 4 * (slot - 1))?]);
            }
        }
    }
    // Core 0's ATCM ends at the IRQ stack top.
    let count = if (IRQ_STACK.0..IRQ_STACK.1).contains(&sp) { ((IRQ_STACK.1 - sp) / 4).min(stack_words) } else { stack_words };
    let status = |register: arm::Register| u32::try_from(machine.session.board.read_register(core, Register::Arm32(register))?)
        .map_err(|error| error.to_string());
    let tpidrurw = u32::try_from(machine.session.board.cpu(core)?.coprocessor(arm::Coprocessor {
        cp: 15, opc1: 0, crn: 13, crm: 0, opc2: 2, secure: 0, wide: false,
    }, None)?).map_err(|_| "TPIDRURW exceeds 32 bits")?;
    Ok(StoreHit { index, pc, core, tick: machine.session.board.now(), extra_rows, instructions: machine.instructions(),
        core_instructions: core_instructions(machine)?, sp, lr: register(machine, core, 14)?,
        cpsr: status(arm::Register::Cpsr)?, spsr: status(arm::Register::Spsr)?, registers, upper_registers,
        fpexc: status(arm::Register::Fpexc)?, fpscr: status(arm::Register::Fpscr)?, cpacr: status(arm::Register::Cpacr)?, tpidrurw, task,
        stack: core_words(machine, core, sp, count as usize).unwrap_or_default() })
}
fn words_at(machine: &Machine, address: u32) -> Result<u32, String> { Ok(words(machine, address, 1)?[0]) }
/// Bytes below a capture's entry `sp` that are painted, and the paint word.
const PAINT_BYTES: u32 = 2048;
const PAINT: u32 = 0x5ca9_ca9c;
impl Open {
    fn returns_at(&self, pc: u32, stack: u32) -> bool {
        match self { Self::Frame { lr, sp, .. } | Self::Callback { lr, sp, .. } => *lr == pc && *sp == stack }
    }
}

struct Observer {
    body: (u32, u32),
    calls: Vec<Call>,
    open: [Vec<Open>; 2],
    unattributed: Vec<Bus>,
    extra: Vec<ExtraRow>,
    guard: Guard,
    armed: BTreeSet<u32>,
    /// Set by `XM1_SCANOUT_STALL_READOUT`: omitted bus rows and overflowed guard batches are counted in
    /// `bus_omitted` instead of ending the route, guard rows are not admitted, and the receipt is never complete.
    stall_readout: bool,
    bus_omitted: u64,
}

impl Observer {
    fn innermost(&self, core: usize) -> Option<(usize, usize)> {
        self.open[core].iter().rev().find_map(|open| match open { Open::Frame { call, scope, .. } => Some((*call, *scope)), Open::Callback { .. } => None })
    }

    fn bus(&mut self, batch: TransactionBatch) -> Result<(), String> {
        if self.stall_readout { self.bus_omitted += batch.omitted as u64; } else { require(batch.omitted == 0, "display bus watch overflowed")?; }
        for transaction in batch.transactions {
            let row = Bus { address: u32::try_from(transaction.address).map_err(|error| error.to_string())?, write: transaction.operation == "write",
                value: u32::try_from(transaction.value).map_err(|error| error.to_string())? };
            if !(DISPLAY_BANKS.0..DISPLAY_BANKS.1).contains(&transaction.address) {
                self.extra.push(ExtraRow { cpu: transaction.cpu, pc: transaction.pc as u32, address: row.address, write: row.write, value: row.value });
                continue;
            }
            match self.innermost(transaction.cpu.min(1)) {
                Some((_, scope)) => self.calls[scope].bus.push(row),
                None if row.write => self.unattributed.push(row),
                None => {}
            }
        }
        Ok(())
    }

    /// Each CPU access to a compared record word belongs to every call open on its core in the innermost call's
    /// context: a call spans its callees and callbacks, not an interrupt that preempts it.
    fn accesses(&mut self, batch: &AccessBatch) -> Result<(), String> {
        for row in &batch.records {
            let write = match row.source { Access::CpuRead => false, Access::CpuWrite => true, _ => continue };
            let low = u32::try_from(row.physical).map_err(|error| error.to_string())? & !ALIAS;
            let high = low.checked_add(u32::try_from(row.size).map_err(|error| error.to_string())?).ok_or("access row overflows")?;
            if !in_regions(low & !3) && !in_regions((high - 1) & !3) { continue; }
            let core = row.core.ok_or("CPU access row carries no core")?.min(1);
            let Some((innermost, _)) = self.innermost(core) else { continue };
            let context = self.calls[innermost].context();
            let calls = &mut self.calls;
            for open in self.open[core].iter().rev() {
                let Open::Frame { call, .. } = open else { continue };
                if calls[*call].context() != context { break; }
                let words = if write { &mut calls[*call].writes } else { &mut calls[*call].reads };
                let mut word = low & !3;
                while word < high {
                    if in_regions(word) { words.insert(word); }
                    word += 4;
                }
            }
        }
        Ok(())
    }

    /// A commit's register writes end at the first callback into, or return from, its scope.
    fn sample(&mut self, machine: &Machine, core: usize) -> Result<(), String> {
        let Some((_, scope)) = self.innermost(core) else { return Ok(()) };
        let Some(engine) = self.calls[scope].engine else { return Ok(()) };
        let Some(Open::Frame { sampled, .. }) = self.open[core].iter_mut().find(|open| matches!(open, Open::Frame { call, .. } if *call == scope)) else { return Ok(()) };
        if *sampled { return Ok(()); }
        *sampled = true;
        self.calls[scope].saved = words(machine, saved(engine.min(1)), 0x1a4 / 4)?;
        self.calls[scope].before_drain = self.calls[scope].bus.len();
        Ok(())
    }

    fn finish(&mut self, machine: &Machine, core: usize, open: Open) -> Result<(), String> {
        match open {
            Open::Frame { call, before, painted, .. } => {
                let after = region_words(machine)?;
                if let Some((base, original)) = painted {
                    let words = core_words(machine, core, base, (PAINT_BYTES / 4) as usize)?;
                    let low = words.iter().position(|word| *word != PAINT).map_or(base + PAINT_BYTES, |index| base + 4 * index as u32);
                    self.calls[call].stack_low = Some(low);
                    self.calls[call].stack_words = words[((low - base) / 4) as usize..].to_vec();
                    machine.session.board.write_memory(core, u64::from(base), &original)?;
                }
                let record = &mut self.calls[call];
                record.changes = before.iter().zip(&after).filter(|(old, new)| old.1 != new.1).map(|(old, new)| [old.0, old.1, new.1]).collect();
                record.result = Some(register(machine, core, 0)?);
                record.returned = true;
                record.instructions[1] = machine.instructions();
                record.ticks[1] = machine.session.board.now();
                if let (Entry::SchedulerRegister, [_, output]) = (record.entry, record.arguments.as_slice()) {
                    record.output = Some(core_words(machine, core, *output, 1)?[0]);
                }
                if let (Entry::ItemConfiguration, Some([previous, _]), [engine, group, item, _]) = (record.entry, record.item, record.arguments.as_slice()) {
                    record.item = Some([previous, machine.word(u64::from(saved(*engine) + 0x64 + group * 0x4c + item * 16))?]);
                }
            }
            Open::Callback { call, callback, .. } => {
                let after = drain_words(machine, &self.calls[call])?;
                self.calls[call].callbacks[callback].after = Some(after);
            }
        }
        Ok(())
    }

    /// Processes one stop at `raw` on `core`; returns the code words to watch next.
    fn hit(&mut self, machine: &Machine, core: usize, raw: u32) -> Result<Vec<u32>, String> {
        let pc = raw & !ALIAS;
        let (sp, lr) = (register(machine, core, 13)?, register(machine, core, 14)?);
        let returning = self.open[core].last().is_some_and(|open| open.returns_at(raw, sp));
        let entry = Entry::from_address(pc);
        let top = match self.open[core].last() { Some(Open::Frame { call, scope, .. }) => Some((*call, *scope)), _ => None };
        let mut sites = Vec::new();
        let queued = |call: &Call| call.slots.contains(&raw) || call.callbacks.iter().any(|callback| callback.after.as_ref().is_some_and(|after| after.contains(&raw)));
        let callback = !returning && top.is_some_and(|(_, scope)| self.calls[scope].entry.drains() && queued(&self.calls[scope]))
            && Caller::of(lr & !ALIAS, self.body) == Caller::Unit;
        if returning || callback { self.sample(machine, core)?; }
        if returning {
            while self.open[core].last().is_some_and(|open| open.returns_at(raw, sp)) {
                let open = self.open[core].pop().ok_or("open call vanished")?;
                self.finish(machine, core, open)?;
            }
            return Ok(sites);
        }
        if callback && let Some((_, scope)) = top {
            let live = drain_words(machine, &self.calls[scope])?;
            self.calls[scope].callbacks.push(Callback { target: raw, live, after: None });
            let callback = self.calls[scope].callbacks.len() - 1;
            self.open[core].push(Open::Callback { call: scope, callback, lr, sp });
            sites.push(lr);
        }
        if let Some(entry) = entry {
            let arguments = (0..entry.arity()).map(|number| register(machine, core, number as u8)).collect::<Result<Vec<_>, _>>()?;
            let caller = Caller::of(lr & !ALIAS, self.body);
            let engine = entry.committed_engine(&arguments);
            let index = self.calls.len();
            let top = match self.open[core].last() { Some(Open::Frame { call, scope, .. }) => Some((*call, *scope)), _ => None };
            let (head, scope) = match (engine, top) {
                (Some(_), Some((below, scope))) if self.calls[below].engine.is_some() => (false, scope),
                (Some(_), _) => (true, index),
                (None, Some((_, scope))) if caller == Caller::Unit => (false, scope),
                (None, _) => (false, index),
            };
            let item = match (entry, arguments.as_slice()) {
                (Entry::ItemConfiguration, [engine, group, item, _]) if *engine <= 1 && *group <= 1 && *item <= 3 =>
                    Some([machine.word(u64::from(saved(*engine) + 0x64 + group * 0x4c + item * 16))?, 0]),
                _ => None,
            };
            let mut call = Call {
                entry, caller, head, engine, arguments, result: None,
                selection: [machine.word(u64::from(SELECTION + 0x10))?, machine.word(u64::from(SELECTION + 0x28))?], slots: Vec::new(),
                pending: match engine { Some(engine) if head => machine.word(u64::from(runtime(engine.min(1)) + 0x0c))?, _ => 0 },
                front: match engine { Some(engine) if head => Some(front_state(machine, engine)?), _ => None },
                saved: Vec::new(), before_drain: 0, bus: Vec::new(), callbacks: Vec::new(), changes: Vec::new(), item, returned: false,
                request: None, output: None, stack: sp, entry_words: Vec::new(), reads: BTreeSet::new(), writes: BTreeSet::new(),
                instructions: [machine.instructions(), 0], ticks: [machine.session.board.now(), 0], core_instructions: core_instructions(machine)?, vector: None,
                stack_low: None, stack_words: Vec::new(),
            };
            call.slots = drain_words(machine, &call)?;
            if let (Entry::SchedulerRegister, [request, _]) = (entry, call.arguments.as_slice()) {
                let words = core_words(machine, core, *request, 4)?;
                call.request = Some([words[0], words[1], words[2], words[3]]);
            }
            let before = region_words(machine)?;
            call.entry_words = before.iter().map(|(_, value)| *value).collect();
            sites.extend(call.slots.iter().copied().filter(|word| *word != 0));
            let painted = if entry == Entry::Capture {
                let base = sp - PAINT_BYTES;
                let mut original = vec![0; PAINT_BYTES as usize];
                machine.session.board.read_memory(core, u64::from(base), &mut original)?;
                machine.session.board.write_memory(core, u64::from(base), &PAINT.to_le_bytes().repeat((PAINT_BYTES / 4) as usize))?;
                Some((base, original))
            } else { None };
            self.calls.push(call);
            self.open[core].push(Open::Frame { call: index, scope, lr, sp, before, sampled: false, painted });
            sites.push(lr);
        }
        Ok(sites)
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
struct Checkpoint {
    label: String, waits: u32, menu: Option<[u32; 3]>, frame_sha256: Option<String>, front: FrontState,
    /// `extra-banks.json` rows recorded when the checkpoint's frame was bound.
    #[serde(default)] extra_rows: Option<usize>,
    /// The clock when `extra_rows` was taken.
    #[serde(default)] clock: Option<Clock>,
}

impl Checkpoint {
    /// The fields both roles of a pair must agree on.
    fn compared(&self) -> Checkpoint { Checkpoint { extra_rows: None, clock: None, ..self.clone() } }

    /// `frame_sha256` holds text instead of a digest where the model refused to compose the frame.
    fn has_picture(&self) -> bool {
        self.frame_sha256.as_deref().is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
    }
}

/// Two roles' checkpoints: equal only where both have the pictures their route declares.
struct CheckpointComparison {
    declared: Pictures,
    equal: bool,
    /// The labels of each role's checkpoints without one.
    without_picture: [Vec<String>; 2],
}

impl CheckpointComparison {
    fn of(declared: Pictures, first: &[Checkpoint], second: &[Checkpoint], reasons: &mut Vec<String>) -> Self {
        let without_picture = [first, second].map(|role| role.iter().filter(|checkpoint| !checkpoint.has_picture())
            .map(|checkpoint| checkpoint.label.clone()).collect::<Vec<_>>());
        let undeclared = first.iter().chain(second).filter(|checkpoint| match declared {
            Pictures::AtEveryCheckpoint => !checkpoint.has_picture(),
            Pictures::NoneExist => checkpoint.frame_sha256.as_deref() != Some(NO_CANVAS),
        }).count();
        if undeclared > 0 {
            reasons.push(match declared {
                Pictures::AtEveryCheckpoint => format!("no picture exists at {undeclared} checkpoints of the two roles"),
                Pictures::NoneExist => format!("{undeclared} checkpoints of the two roles hold something else than the declared absence of a picture"),
            });
        }
        let same = first.iter().map(Checkpoint::compared).eq(second.iter().map(Checkpoint::compared));
        if !same { reasons.push("menus, rendered frames or front-buffer state differ at a route checkpoint".into()); }
        Self { declared, equal: same && undeclared == 0, without_picture }
    }
}

/// Where one route step ended; a frame-aligned press step also names the line-56 request it waited for.
#[derive(Clone, Copy, Deserialize, Serialize)]
struct RoutePoint {
    tick: u64, instructions: u64, #[serde(default, skip_serializing_if = "Option::is_none")] frame: Option<FrameRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")] core_instructions: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")] vector: Option<VectorCounts>,
}

impl RoutePoint {
    fn clock(&self) -> Option<Clock> {
        self.core_instructions.map(|core_instructions| Clock { tick: self.tick, core_instructions, vector: self.vector })
    }
}

fn point_clocks(points: &[RoutePoint]) -> Vec<Option<Clock>> { points.iter().map(RoutePoint::clock).collect() }

/// Each commit's entry clocks in both roles, paired in order; `None` where a call lacks per-core counters.
fn commit_pairs(first: &[Call], second: &[Call]) -> Vec<Option<[Clock; 2]>> {
    commit_clocks(first).into_iter().zip(commit_clocks(second)).map(|(a, b)| Some([a?, b?])).collect()
}

/// Each commit's offset as a `Span::row`, and the first commit's offset annotated from the roles' start.
fn commit_offset_report(pairs: &[Option<[Clock; 2]>]) -> serde_json::Value {
    serde_json::json!({
        "instructions_per_tick": INSTRUCTIONS_PER_TICK, "columns": ["ticks", "core0_instructions", "core1_instructions", "idle_slots"],
        "rows": pairs.iter().map(|pair| pair.map(|[a, b]| Span::between(a, b).row())).collect::<Vec<_>>(),
        "first_commit": pairs.first().copied().flatten().map(|pair| annotate([Clock::START; 2], pair, COMMIT_OFFSET_TOLERANCE)),
    })
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    schema: u32, role: Role, #[serde(default)] route: Route, complete: bool, error: Option<String>, machine_failure: Option<String>,
    contract_sha256: String, update_sha256: String, run_sha256: String, rom_sha256: String, observer_sha256: String,
    /// The stock receipt whose route ticks an owned role replayed.
    schedule_sha256: Option<String>,
    #[serde(default)] input_timing: InputTiming,
    instructions: u64, points: Vec<RoutePoint>, checkpoints: Vec<Checkpoint>,
    guard_carrier_fetches: u64, guard_body_fetches: u64, guard_installation_writes: u64, guard_carriers_match: bool,
    calls: usize, compared_calls: usize, open_calls: usize, entry_counts: BTreeMap<String, u64>,
    calls_sha256: String, unattributed_writes: usize, unattributed_sha256: String,
    #[serde(default)] bus_omitted: u64,
    /// Entries to `SELECTION_COPY` whose request word 2 an engine-zero route overwrote.
    #[serde(default)] forced_selections: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")] power_off: Option<PowerOff>,
    /// The `XM1_SCANOUT_EVENTS` of the run, as `EventState`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] events: Vec<serde_json::Value>,
    /// Per core, from `interrupt_nesting`; not compared.
    #[serde(default)] interrupts: Option<serde_json::Value>,
    #[serde(default)] retired: Option<RetiredReceipt>,
    /// Per core. Core 1's kernel and leaves assume ARM state, so a role with any Thumb there is refused.
    #[serde(default)] thumb: Vec<Thumb>,
}

/// The ticks of the power switch and of the run's end, and whether core 0 stood at stock's power-off terminal then.
#[derive(Clone, Copy, Deserialize, Serialize)]
struct PowerOff { switched: u64, ended: u64, terminal: bool }

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Pad { Port { port: u8, pin: u8, high: bool }, Analog { channel: usize, sample: u16 } }
#[derive(Clone, Deserialize)]
struct PadStep {
    pad: Pad,
    /// The next step's pad changes `hold_ms` later, and at the same instant for 0.
    hold_ms: u64,
    /// Keeps the frame and the checkpoint windows at the step's end under this name.
    #[serde(default)] picture: Option<String>,
}

/// Something `XM1_SCANOUT_EVENTS=PATH`, a JSON list of these, does to the guest once in a run.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Event {
    /// Core `core` finds the global lock taken: at its first arrival at `at` with a free lock the word becomes `tag`, and 0 again
    /// after `ms`, or never without it.
    HoldLock { core: usize, at: u32, tag: u32, ms: Option<u64> },
    /// Interrupt `line` is raised on `core` at its `arrival`-th arrival at `at`, counted from 1.
    Interrupt { core: usize, at: u32, line: u32, arrival: NonZeroUsize },
    /// Converter channel `channel` reads `sample` from `after_ms` past the mode-1 vector on.
    Sample { after_ms: u64, channel: usize, sample: u16 },
}
/// Stock's global lock, the tag of its owner or 0.
const GLOBAL_LOCK: u64 = 0xc_0804;

/// One event with its arrivals so far, the tick it happened at and the tick a held lock was given back.
#[derive(Clone, Copy, Debug, Serialize)]
struct EventState { event: Event, arrivals: usize, happened: Option<u64>, ended: Option<u64> }

/// What an arrival makes the run do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Effect { StoreLock(u32), Raise { core: usize, line: u32 }, SetSample { channel: usize, sample: u16 } }

/// The run's events; the vector's tick is the zero of `after_ms`.
struct Events { states: Vec<EventState>, vector: u64 }

impl Events {
    fn read(vector: u64) -> Result<Self, String> {
        let events: Vec<Event> = std::env::var_os("XM1_SCANOUT_EVENTS").map(|path| serde_json::from_slice(&read(Path::new(&path))?)
            .map_err(|error| format!("XM1_SCANOUT_EVENTS: {error}"))).transpose()?.unwrap_or_default();
        for event in &events {
            if let Event::HoldLock { core, at, .. } | Event::Interrupt { core, at, .. } = *event {
                require(core < 2 && at % 4 == 0, "an event needs core 0 or 1 and an A32 address")?;
            }
        }
        Ok(Self { states: events.into_iter().map(|event| EventState { event, arrivals: 0, happened: None, ended: None }).collect(), vector })
    }

    fn sites(&self) -> impl Iterator<Item = u32> + '_ {
        self.states.iter().filter_map(|state| match state.event {
            Event::HoldLock { at, .. } | Event::Interrupt { at, .. } => Some(at & !ALIAS),
            Event::Sample { .. } => None,
        })
    }

    fn arrive(&mut self, core: usize, pc: u32, now: u64, lock: u32) -> Vec<Effect> {
        let mut effects = Vec::new();
        for state in self.states.iter_mut().filter(|state| state.happened.is_none()) {
            let effect = match state.event {
                Event::HoldLock { core: wanted, at, tag, .. } if wanted == core && at & !ALIAS == pc => {
                    state.arrivals += 1;
                    (lock == 0).then_some(Effect::StoreLock(tag))
                }
                Event::Interrupt { core: wanted, at, line, arrival } if wanted == core && at & !ALIAS == pc => {
                    state.arrivals += 1;
                    (state.arrivals == arrival.get()).then_some(Effect::Raise { core, line })
                }
                _ => None,
            };
            if effect.is_some() { state.happened = Some(now); }
            effects.extend(effect);
        }
        effects
    }

    fn due(&self, state: &EventState) -> Option<u64> {
        match (state.event, state.happened, state.ended) {
            (Event::Sample { after_ms, .. }, None, _) => Some(self.vector + after_ms * TICKS_PER_MS),
            (Event::HoldLock { ms: Some(ms), .. }, Some(happened), None) => Some(happened + ms * TICKS_PER_MS),
            _ => None,
        }
    }

    fn next_tick(&self) -> Option<u64> { self.states.iter().filter_map(|state| self.due(state)).min() }

    fn elapse(&mut self, now: u64) -> Vec<Effect> {
        let due: Vec<bool> = self.states.iter().map(|state| self.due(state).is_some_and(|tick| tick <= now)).collect();
        self.states.iter_mut().zip(due).filter(|(_, due)| *due).map(|(state, _)| match state.event {
            Event::Sample { channel, sample, .. } => { state.happened = Some(now); Effect::SetSample { channel, sample } }
            _ => { state.ended = Some(now); Effect::StoreLock(0) }
        }).collect()
    }
}

struct Run<'a> {
    inputs: &'a Inputs,
    machine: Machine,
    observer: Observer,
    watch: Option<Box<MemoryWatch>>,
    maps: Vec<MemoryMap>,
    points: Vec<RoutePoint>,
    checkpoints: Vec<Checkpoint>,
    /// Each checkpoint's presented frame as PNG, written to `frames/<label>.png`.
    frames: Vec<(String, Vec<u8>)>,
    /// `XM1_SCANOUT_CHECKPOINT_WINDOWS`, and their bytes at each checkpoint, by file name.
    checkpoint_windows: Vec<(u32, usize)>,
    stages: Vec<(String, Vec<u8>)>,
    /// `XM1_SCANOUT_WATCH_STORE=PC[,PC...]` (hex): every execution of the instruction at each PC, in order, written to
    /// `store-hits.json`.
    watched: Vec<u32>,
    /// `XM1_SCANOUT_PAD_SCRIPT=PATH`: a JSON list of `PadStep`, driven after an SD route's `final` checkpoint. It turns
    /// `INPUT_BANKS` on for the whole run.
    pad_script: Vec<PadStep>,
    events: Events,
    /// `XM1_SCANOUT_LIMIT=MILLISECONDS`: the tick at which the run ends as an error, that long past the vector.
    limit: Option<u64>,
    stack_words: u32,
    /// `XM1_SCANOUT_WATCH_TICKS=LOW:HIGH[,LOW:HIGH...]` (decimal board ticks, high exclusive): watched pcs are recorded
    /// only inside these windows; empty records everywhere.
    watch_ticks: Vec<(u64, u64)>,
    /// `XM1_SCANOUT_FETCH_PROFILE` (with `XM1_SCANOUT_WATCH_TICKS`): the instruction fetches in `FETCH_PROFILE` inside the
    /// tick windows. Fetches are recorded in watch intervals that begin at a stop or a drain inside a window; while it
    /// is set, a route step drains at least every `FETCH_DRAIN_INSTRUCTIONS`.
    fetch_profile: Option<FetchProfile>,
    /// `XM1_SCANOUT_IRQ_EVENTS=LIMIT`: the board records peripheral IRQ requests and levels instead of the display bus
    /// watch, so the role's calls carry no bus rows; `irq-events.json` keeps those inside `watch_ticks`.
    irq_events: Option<usize>,
    /// Writes to the display timing banks, with the tick of the drain that delivered them; `timing-writes.json`.
    timing_writes: Vec<serde_json::Value>,
    store_hits: Vec<StoreHit>,
    forced_selections: u64,
    registrations: Option<scanout_pair_registrations::Registrations>,
    /// Registration entries no other observer arms: a stop there records the call and resumes without a drain.
    registration_only: BTreeSet<u32>,
    /// An owned role's offset from the stock route's ticks, set at each frame-aligned press.
    shift: i64,
    /// Vector counts of every drained watch interval.
    vector: VectorCounts,
}

impl Run<'_> {
    /// Attributes the bus and record-access rows and admits the guard rows since the previous stop.
    fn drain(&mut self, restart: bool) -> Result<(), String> {
        let board = &self.machine.session.board;
        if self.irq_events.is_none() {
            let batch = board.transaction_watch_end()?;
            let batch: TransactionBatch = serde_json::from_value(serde_json::to_value(&batch).map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
            let now = board.now();
            self.timing_writes.extend(batch.transactions.iter()
                .filter(|row| row.operation == "write" && TIMING_BANKS.iter().any(|(low, high)| (*low..*high).contains(&row.address)))
                .map(|row| serde_json::json!({"cpu": row.cpu, "pc": row.pc, "address": row.address, "value": row.value, "drained_at_tick": now})));
            self.observer.bus(batch)?;
        }
        let mut active = self.watch.take().ok_or("guard watch interval absent")?;
        let bytes = serde_json::to_vec(&active.records.borrow().state()).map_err(|error| error.to_string())?;
        board.memory_watch_end(&mut active)?;
        let records: AccessBatch = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if self.observer.stall_readout {
            let complete = records.complete(WATCH_LIMIT);
            require(complete || self.observer.guard.ranges.is_empty(), "the watched ranges' batch overflowed")?;
            self.observer.bus_omitted += u64::from(!complete);
            for row in &records.records { self.observer.guard.ranges.count(row)?; }
        } else {
            self.observer.guard.batch(&records, self.inputs.role, &self.inputs.entries, self.inputs.body, &self.inputs.carriers)?;
        }
        self.observer.accesses(&records)?;
        for row in records.records.iter().filter(|row| matches!(row.source, Access::CpuFetch)) {
            let (Some(core), Some(pc)) = (row.core, row.pc) else { return Err("fetch row without core or pc".into()) };
            self.vector.record(core, pc as u32 & !ALIAS);
        }
        if let Some(profile) = &mut self.fetch_profile {
            for row in records.records.iter().filter(|row| matches!(row.source, Access::CpuFetch)
                && (FETCH_PROFILE.0..FETCH_PROFILE.1).contains(&row.physical)) {
                let (Some(core), Some(pc), Some(tick)) = (row.core, row.pc, row.tick) else { return Err("fetch row without core, pc or tick".into()) };
                profile.record(&self.watch_ticks, core as u64, pc, tick);
            }
        }
        if restart { self.begin()?; }
        Ok(())
    }

    fn begin(&mut self) -> Result<(), String> {
        let board = &self.machine.session.board;
        if self.irq_events.is_none() {
            let inputs = if self.pad_script.is_empty() { &[][..] } else { &INPUT_BANKS };
            board.transaction_watch_begin([DISPLAY_BANKS].into_iter().chain(EXTRA_BANKS).chain(inputs.iter().copied()).collect(), BUS_LIMIT)?;
        }
        let mut ranges = guard_ranges(&self.inputs.carriers, self.inputs.body, &self.observer.guard.ranges);
        ranges.extend(VECTOR_HEADS.into_iter().chain(VECTOR_ACQUIRED).map(|pc|
            WatchRange { start: u64::from(pc), end: u64::from(pc) + 4, kinds: WatchKinds::CPU_FETCH }));
        if self.fetch_profile.is_some() && in_windows(&self.watch_ticks, board.now()) {
            ranges.push(WatchRange { start: FETCH_PROFILE.0, end: FETCH_PROFILE.1, kinds: WatchKinds::CPU_FETCH });
        }
        self.watch = Some(board.memory_watch_begin_classified(ranges, WATCH_LIMIT, self.maps.clone(), ViewPolicy::Observe)?);
        Ok(())
    }

    /// One route step: `budget` instructions in the stock role; in an owned role, until the board tick the stock
    /// role's step ended at plus `shift`, so both roles reach each route point at the same time from their last press.
    fn advance(&mut self, budget: u64) -> Result<(), String> { self.step(budget, None, None) }

    /// A stock step that ends at board tick `tick`.
    fn advance_to_tick(&mut self, tick: u64) -> Result<(), String> {
        let bound = self.machine.hold_bound(tick.saturating_sub(self.machine.session.board.now()) + 1);
        self.step(bound, Some(tick), None)
    }

    /// The step before a press: under `InputTiming::Offset` `ticks` more (an owned role replays it), under
    /// `InputTiming::FrameAligned` to the role's own aligned tick.
    fn align(&mut self) -> Result<(), String> {
        let delta = match self.inputs.timing {
            InputTiming::Absolute => return Ok(()),
            InputTiming::Offset { ticks } => {
                let tick = self.machine.session.board.now() + ticks;
                return self.advance_to_tick(tick);
            }
            InputTiming::FrameAligned { delta } => delta,
        };
        let line56 = Line56::read(&self.machine)?;
        let now = self.machine.session.board.now();
        let frame = match &self.inputs.schedule {
            None => line56.at_or_after(now)?,
            Some(Schedule { frames, .. }) => {
                let stock = frames.get(self.points.len()).copied().flatten().ok_or("the stock route has no frame-aligned press here")?;
                line56.at_or_after(stock.line56.saturating_sub(stock.period / 2))?
            }
        };
        let tick = frame.line56 + delta;
        require(tick >= now, "the role's frame-aligned press precedes its current tick")?;
        let bound = self.machine.hold_bound(tick - now + 1);
        self.step(bound, Some(tick), Some(frame))
    }

    fn step(&mut self, budget: u64, stock_until: Option<u64>, frame: Option<FrameRef>) -> Result<(), String> {
        let (target, until) = match (&self.inputs.schedule, frame) {
            (None, _) | (Some(_), Some(_)) => (self.machine.instructions().checked_add(budget).ok_or("route budget overflow")?, stock_until),
            // The pad script's steps, which follow the schedule and carry their own times.
            (Some(Schedule { ticks, .. }), None) if self.points.len() >= ticks.len() && stock_until.is_some() => {
                (self.machine.instructions().checked_add(budget).ok_or("route budget overflow")?, stock_until)
            }
            (Some(Schedule { ticks, frames, .. }), None) => {
                let index = self.points.len();
                require(frames.get(index).is_some_and(Option::is_none), "the stock route has a frame-aligned press here")?;
                let stock = *ticks.get(index).ok_or("the stock route has fewer points")?;
                let tick = u64::try_from(i64::try_from(stock).map_err(|error| error.to_string())? + self.shift).map_err(|error| error.to_string())?;
                let bound = self.machine.hold_bound(tick.saturating_sub(self.machine.session.board.now()) + 1);
                (self.machine.instructions().checked_add(bound).ok_or("route budget overflow")?, Some(tick))
            }
        };
        self.run_to(target, until)?;
        match until {
            None => require(self.machine.instructions() == target, "route instruction endpoint differs")?,
            Some(tick) => require(self.machine.session.board.now() >= tick, "route tick endpoint not reached within its instruction bound")?,
        }
        let tick = self.machine.session.board.now();
        if let (Some(Schedule { ticks, .. }), Some(_)) = (&self.inputs.schedule, frame) {
            let stock = *ticks.get(self.points.len()).ok_or("the stock route has fewer points")?;
            self.shift = i64::try_from(tick).map_err(|error| error.to_string())? - i64::try_from(stock).map_err(|error| error.to_string())?;
        }
        self.drain(true)?;
        self.points.push(RoutePoint { tick, instructions: self.machine.instructions(), frame, core_instructions: Some(core_instructions(&self.machine)?),
            vector: Some(self.vector) });
        Ok(())
    }

    /// Runs the hooks until `target` instructions or tick `until`.
    fn run_to(&mut self, target: u64, until: Option<u64>) -> Result<(), String> {
        let reached = |machine: &Machine| machine.instructions() >= target || until.is_some_and(|tick| machine.session.board.now() >= tick);
        while !reached(&self.machine) {
            let now = self.machine.session.board.now();
            require(self.limit.is_none_or(|limit| now < limit), "the run reached XM1_SCANOUT_LIMIT")?;
            let effects = self.events.elapse(now);
            self.effect(effects)?;
            let until = [until, self.events.next_tick(), self.limit].into_iter().flatten().min();
            let left = target - self.machine.instructions();
            let chunked = (self.fetch_profile.is_some() || self.observer.stall_readout && !self.observer.guard.ranges.is_empty()) && left > FETCH_DRAIN_INSTRUCTIONS;
            let outcome = self.machine.run_until(if chunked { FETCH_DRAIN_INSTRUCTIONS } else { left }, until);
            self.machine.require_running()?;
            self.machine.follow_pulled_card()?;
            if outcome == RunOutcome::Completed {
                if chunked { self.drain(true)?; }
                continue;
            }
            require(outcome == RunOutcome::Stopped, "unexpected scanout route run outcome")?;
            let hits: Vec<_> = self.machine.traces.hits.drain(..).collect();
            require(hits.len() == 1 && hits[0].core < 2, "scanout stop carries other than one hit")?;
            let core = hits[0].core;
            let pc = register(&self.machine, core, 15)?;
            if let (Some(registrations), Some(api)) = (&mut self.registrations, scanout_pair_registrations::Api::at(pc)) {
                registrations.record(&self.machine, core, api)?;
                if self.registration_only.contains(&pc) { continue; }
            }
            self.drain(true)?;
            let now = self.machine.session.board.now();
            if self.watched.contains(&(pc & !ALIAS)) && in_windows(&self.watch_ticks, now) {
                self.store_hits.push(store_hit(&self.machine, core, pc & !ALIAS, self.store_hits.len(), self.observer.extra.len(), self.stack_words)?);
            }
            if self.inputs.route.engine_zero() && pc & !ALIAS == SELECTION_COPY {
                let request = register(&self.machine, core, 1)?;
                self.machine.session.board.write_physical(u64::from((request & !ALIAS) + 8), &ENGINE_ZERO_SELECTION.to_le_bytes())?;
                self.forced_selections += 1;
            }
            let mut lock = [0; 4];
            self.machine.session.board.read_physical(GLOBAL_LOCK, &mut lock)?;
            let effects = self.events.arrive(core, pc & !ALIAS, now, u32::from_le_bytes(lock));
            self.effect(effects)?;
            let machine = &self.machine;
            let recorded = self.observer.calls.len();
            let mut sites = self.observer.hit(machine, core, pc)?;
            for call in &mut self.observer.calls[recorded..] { call.vector = Some(self.vector); }
            for engine in 0..2 { sites.extend(words(machine, runtime(engine) + 0x24, 12)?); }
            sites.extend(scheduler_words(machine)?);
            let armed = &mut self.observer.armed;
            let new: BTreeMap<u32, String> = sites.into_iter().filter(|site| *site != 0 && (*site & !ALIAS) < 0x0200_0000)
                .flat_map(|site| [site, site ^ ALIAS]).filter(|site| armed.insert(*site)).map(|site| (site, LABEL.into())).collect();
            if !new.is_empty() { self.machine.traces.add_sites(&self.machine.session, new)?; }
        }
        Ok(())
    }

    fn effect(&mut self, effects: Vec<Effect>) -> Result<(), String> {
        for effect in effects {
            match effect {
                Effect::StoreLock(tag) => self.machine.session.board.write_physical(GLOBAL_LOCK, &tag.to_le_bytes())?,
                Effect::Raise { core, line } => self.machine.session.board.raise_irq(core, line)?,
                Effect::SetSample { channel, sample } => set_adc(&mut self.machine.session, &self.machine.document.adc, channel, sample)?,
            }
        }
        Ok(())
    }

    /// Turns the power switch off and runs to stock's power-off terminal, or for `limit` ticks. No route point is taken.
    fn power_off(&mut self, limit: u64) -> Result<PowerOff, String> {
        let switched = self.machine.session.board.now();
        self.machine.switch_power_off()?;
        loop {
            let now = self.machine.session.board.now();
            let terminal = self.machine.at_power_off_terminal()?;
            if terminal || now >= switched + limit { return Ok(PowerOff { switched, ended: now, terminal }); }
            let until = (now + TICKS_PER_MS).min(switched + limit);
            self.run_to(self.machine.instructions() + self.machine.hold_bound(until - now + 1), Some(until))?;
            self.drain(true)?;
        }
    }

    fn key(&mut self, key: RouteKey) -> Result<(), String> {
        self.align()?;
        self.machine.press(key)?;
        self.advance(KEY_HOLD)?;
        self.machine.release_key(key)?;
        self.advance(KEY_HOLD)
    }

    fn set(&mut self, input: Input, pressed: bool) -> Result<(), String> {
        match input {
            Input::Key(key) if pressed => self.machine.press(key).map(|_| ()),
            Input::Key(key) => self.machine.release_key(key),
            Input::Play | Input::HalfPress => {
                let firmware = &self.machine.document.firmware;
                let pad = match input {
                    Input::HalfPress => firmware.shutter(&self.machine.session, ShutterStage::Half)?,
                    _ => firmware.play(&self.machine.session)?,
                };
                let gpio = self.machine.document.gpio.0.clone();
                self.machine.session.gpio(&gpio, pad.port, pad.pin, if pressed { pad.pressed_high } else { !pad.pressed_high })
            }
        }
    }

    /// Presses and releases `input`; the GPIO PLAY key holds for board ticks, the ADC keys for instructions.
    fn input(&mut self, input: Input) -> Result<(), String> {
        self.align()?;
        self.set(input, true)?;
        match input {
            Input::Play => { let tick = self.machine.session.board.now() + GPIO_HOLD_TICKS; self.advance_to_tick(tick)?; }
            Input::HalfPress => {
                let tick = self.machine.session.board.now() + HALF_PRESS_HOLD_TICKS;
                self.advance_to_tick(tick)?;
                self.checkpoint("held".into(), Binding::Frame)?;
            }
            Input::Key(_) => self.advance(KEY_HOLD)?,
        }
        self.set(input, false)?;
        self.advance(KEY_HOLD)
    }

    /// The SD cold route: the detached scanout deadline, then PLAY or the menu sequence, then the playback windows.
    fn sd_route(&mut self, vector_tick: u64) -> Result<(), String> {
        self.advance_to_tick(vector_tick + DETACHED_TICKS)?;
        self.checkpoint("detached".into(), Binding::Frame)?;
        if self.inputs.route.menu_keys() {
            for (label, key) in [("menu", RouteKey::Ok), ("down", RouteKey::Down), ("back", RouteKey::Back)] {
                self.input(Input::Key(key))?;
                self.advance(40_000_000)?;
                self.checkpoint(label.into(), Binding::Frame)?;
            }
        }
        if self.inputs.route == Route::SdLiveView {
            for window in 1..=12 {
                let tick = self.machine.session.board.now() + LIVE_VIEW_WINDOW_TICKS;
                self.advance_to_tick(tick)?;
                self.checkpoint(format!("live-{window}"), Binding::Frame)?;
            }
            for (label, key) in [("menu", RouteKey::Ok), ("back", RouteKey::Back)] {
                self.input(Input::Key(key))?;
                self.advance(40_000_000)?;
                self.checkpoint(label.into(), Binding::Frame)?;
            }
            for _ in 0..2 {
                self.input(Input::HalfPress)?;
                self.advance(40_000_000)?;
                self.checkpoint("released".into(), Binding::Frame)?;
            }
            for (label, key) in [("quick-menu", RouteKey::Q), ("quick-back", RouteKey::Back)] {
                self.input(Input::Key(key))?;
                self.advance(40_000_000)?;
                self.checkpoint(label.into(), Binding::Frame)?;
            }
        }
        self.extra_keys("XM1_SCANOUT_MENU_KEYS", "menu-key")?;
        // `XM1_SCANOUT_CABLE_AFTER_PLAY=N`: the USB cable attaches N instructions after PLAY, inside the first window,
        // and no host traffic follows.
        let cable_after = std::env::var("XM1_SCANOUT_CABLE_AFTER_PLAY").ok().map(|value| value.parse::<u64>()).transpose().map_err(|error| error.to_string())?;
        self.input(Input::Play)?;
        for window in 0..6 {
            match cable_after.filter(|&after| window == 0 && after < 80_000_000) {
                Some(after) => {
                    self.advance(after)?;
                    let cable = self.machine.document.usb_cable.0.clone();
                    self.machine.session.logic_input(&cable, true)?;
                    let connected = self.machine.session.usb_status(&self.machine.document.usb.0)?["connected"].as_bool();
                    eprintln!("cable attached: tick {} instructions {} usb_connected {connected:?}", self.machine.session.board.now(), self.machine.instructions());
                    self.advance(80_000_000 - after)?;
                }
                None => self.advance(80_000_000)?,
            }
            self.checkpoint(format!("play-{window}"), Binding::Frame)?;
        }
        self.extra_keys("XM1_SCANOUT_PLAY_KEYS", "key")?;
        self.advance(40_000_000)?;
        self.checkpoint("final".into(), Binding::FrameBetweenCalls)?;
        for PadStep { pad, hold_ms, picture } in self.pad_script.clone() {
            match pad {
                Pad::Port { port, pin, high } => {
                    let gpio = self.machine.document.gpio.0.clone();
                    self.machine.session.gpio(&gpio, port, pin, high)?;
                }
                Pad::Analog { channel, sample } => set_adc(&mut self.machine.session, &self.machine.document.adc, channel, sample)?,
            }
            if hold_ms > 0 {
                let tick = self.machine.session.board.now() + hold_ms * TICKS_PER_MS;
                self.advance_to_tick(tick)?;
            }
            if let Some(name) = picture {
                if let Ok(Some(png)) = self.machine.frame() { self.frames.push((name.clone(), png)); }
                for &(address, length) in &self.checkpoint_windows {
                    self.stages.push((format!("pads-{name}-{address:08x}.bin"), self.machine.read(u64::from(address), length)?));
                }
            }
        }
        // `XM1_SCANOUT_TAIL_INSTRUCTIONS=N`: one more step of N instructions past `final`, recorded as `tail`.
        if let Some(budget) = std::env::var("XM1_SCANOUT_TAIL_INSTRUCTIONS").ok().map(|value| value.parse::<u64>()).transpose().map_err(|error| error.to_string())? {
            self.advance(budget)?;
            self.checkpoint("tail".into(), Binding::FrameBetweenCalls)?;
        }
        Ok(())
    }

    /// `VARIABLE=KEY:N,...`: each key in turn, then N instructions. A key with N above 0 ends in a checkpoint.
    fn extra_keys(&mut self, variable: &str, label: &str) -> Result<(), String> {
        for (number, step) in std::env::var(variable).unwrap_or_default().split(',').filter(|step| !step.is_empty()).enumerate() {
            let (key, after) = step.split_once(':').ok_or_else(|| format!("{variable} step {step} is not KEY:N"))?;
            let after = after.parse::<u64>().map_err(|error| error.to_string())?;
            self.input(Input::Key(RouteKey::parse(key)?))?;
            if after > 0 {
                self.advance(after)?;
                self.checkpoint(format!("{label}-{number}-{key}"), Binding::Frame)?;
            }
        }
        Ok(())
    }

    fn checkpoint(&mut self, label: String, binding: Binding) -> Result<(), String> {
        let replay = match &self.inputs.schedule {
            None => None,
            Some(Schedule { waits, .. }) => Some(*waits.get(self.checkpoints.len()).ok_or("the stock route has fewer checkpoints")?),
        };
        let (waits, frame_sha256) = bind_frame(self, binding, replay)?;
        if let Ok(Some(png)) = self.machine.frame() { self.frames.push((label.clone(), png)); }
        self.drain(true)?;
        let extra_rows = Some(self.observer.extra.len());
        let machine = &self.machine;
        let clock = Some(Clock { tick: machine.session.board.now(), core_instructions: core_instructions(machine)?, vector: Some(self.vector) });
        let engine = selected_engine([machine.word(u64::from(SELECTION + 0x10))?, machine.word(u64::from(SELECTION + 0x28))?]);
        for &(address, length) in &self.checkpoint_windows {
            self.stages.push((format!("{:03}-{label}-{address:08x}.bin", self.checkpoints.len()), machine.read(u64::from(address), length)?));
        }
        let checkpoint = Checkpoint { label, waits, menu: menu(machine)?, frame_sha256, front: front_state(machine, engine)?, extra_rows, clock };
        self.checkpoints.push(checkpoint);
        Ok(())
    }

    /// The natural no-card route of the general-heap pair, then four rows down and back up the shooting menu.
    fn route(&mut self) -> Result<(), String> {
        self.advance(80_000_000)?;
        self.checkpoint("setup".into(), Binding::Frame)?;
        for (number, key) in std::iter::repeat_n(RouteKey::Up, 12).chain([RouteKey::Ok, RouteKey::Ok]).enumerate() {
            self.key(key)?;
            self.checkpoint(format!("setup-{number}"), Binding::Frame)?;
        }
        self.advance(40_000_000)?;
        self.key(RouteKey::Ok)?;
        self.advance(90_000_000)?;
        self.checkpoint("shooting-menu".into(), Binding::Frame)?;
        for (number, key) in std::iter::repeat_n(RouteKey::Down, 4).chain(std::iter::repeat_n(RouteKey::Up, 4)).enumerate() {
            self.key(key)?;
            self.checkpoint(format!("shooting-{number}"), Binding::Frame)?;
        }
        self.advance(40_000_000)?;
        self.checkpoint("final".into(), Binding::FrameBetweenCalls)
    }
}

impl Presenting for Run<'_> {
    /// On an engine-zero route the model's refusal to compose a frame ends the wait; the checkpoint keeps its text.
    fn presented(&mut self) -> Result<Option<String>, String> {
        match self.machine.frame() {
            Ok(frame) => Ok(frame.map(|bytes| sha256(&bytes))),
            Err(error) if self.inputs.route.engine_zero() => Ok(Some(format!("frame refused: {error}"))),
            Err(error) => Err(error),
        }
    }
    fn open_calls(&self) -> usize { self.observer.open.iter().map(Vec::len).sum() }
    fn wait(&mut self) -> Result<(), String> { self.advance(FRAME_WAIT) }
}

/// The RAM windows `variable` names, `ADDRESS:BYTES,…` with hex addresses; none when it is unset.
fn ram_windows(variable: &str) -> Result<Vec<(u32, usize)>, String> {
    let Some(spec) = std::env::var_os(variable).and_then(|value| value.into_string().ok()) else { return Ok(Vec::new()) };
    spec.split(',').map(|window| window.split_once(':')
        .and_then(|(a, b)| Some((u32::from_str_radix(a.trim_start_matches("0x"), 16).ok()?, b.parse().ok()?)))
        .ok_or_else(|| format!("{variable} is ADDRESS:BYTES,…"))).collect()
}

fn execute(inputs: Inputs, output: &Path) -> Result<(), String> {
    std::fs::create_dir(output).map_err(|error| error.to_string())?;
    let Inputs { role, route, contract_sha256, run_sha256, rom_sha256, update_sha256, boot, declarations, timing, image4, entries, body, schedule, carriers } = inputs;
    let sources = std::slice::from_ref(&declarations);
    let (machine, vector_tick) = match boot {
        Boot::NoCard { run, rom, dat } => {
            let document = RunDocument::parse(&run)?;
            let mut session = run::open(&document, &dat, &rom)?;
            session.board.set_execution_policy(document.execution_policy.into())?;
            let mut machine = Machine::declared(document, session, sources)?;
            machine.disarm()?;
            let checkpoint = machine.session.checkpoint(None)?.export()?;
            let reset = machine.session.import_snapshot(&checkpoint)?;
            machine.session.restore(&reset)?;
            machine.rearm()?;
            require(machine.instructions() == 0, "scanout pair checkpoint is not reset")?;
            (machine, 0)
        }
        Boot::Sd { inputs: sd, identities, length } => {
            let (mut machine, _) = sd.into_declared_machine(sources)?;
            let vector = observe_vector(&mut machine, length, &identities, &output.join("rom-to-vector.json"))?;
            (machine, vector.tick)
        }
    };
    let inputs = &Inputs { role, route, contract_sha256, run_sha256, rom_sha256, update_sha256,
        boot: Boot::NoCard { run: Vec::new(), rom: Vec::new(), dat: ValidatedUpdate(Vec::new()) }, declarations, timing, image4, entries, body, schedule, carriers };
    let mut machine = machine;
    let rate = &machine.document.execution.instructions_per_tick;
    require(machine.session.board.execution_policy() == fujimod_emulator_cpu::ExecutionPolicy::Exact
        && rate.numerator == INSTRUCTIONS_PER_TICK as u64 && rate.denominator == 1,
        "per-core accounting needs the exact policy at INSTRUCTIONS_PER_TICK instructions a tick")?;
    // `XM1_SCANOUT_SD_FAULTS=READ:(data-crc|silent|pulled)[,...]` fails those CMD18 reads of the route, counted from reset.
    if let Ok(spec) = std::env::var("XM1_SCANOUT_SD_FAULTS") {
        let faults = spec.split(',').map(str::parse).collect::<Result<Vec<fujimod_xm1::sd_host::ReadFault>, _>>()?;
        eprintln!("injected SD faults: {faults:?}");
        machine.inject_read_faults(faults)?;
    }
    // `XM1_SCANOUT_SD_WRITE_FAULTS=FIRST:COUNT:TIMES[:silent]` fails the next TIMES writes that touch those sectors.
    if let Ok(spec) = std::env::var("XM1_SCANOUT_SD_WRITE_FAULTS") {
        let fault = spec.parse::<fujimod_xm1::sd_host::WriteFault>()?;
        eprintln!("injected SD write fault: {fault:?}");
        let node = machine.session.node(&machine.document.sd.0)?;
        machine.session.board.device_input::<fujimod_xm1::sd_host::SdHost, _>(node, |host, _| { host.fail_writes(fault); Ok(()) })?;
    }
    let maps = run::memory_maps(&machine.document)?;
    let watched: Vec<u32> = std::env::var("XM1_SCANOUT_WATCH_STORE").ok().map(|value| value.split(',')
        .map(|pc| u32::from_str_radix(pc.trim_start_matches("0x"), 16)).collect::<Result<Vec<_>, _>>())
        .transpose().map_err(|error| error.to_string())?.unwrap_or_default();
    let events = Events::read(vector_tick)?;
    let limit = std::env::var("XM1_SCANOUT_LIMIT").ok().map(|value| value.parse::<u64>().map(|limit| vector_tick + limit * TICKS_PER_MS)
        .map_err(|error| format!("XM1_SCANOUT_LIMIT: {error}"))).transpose()?;
    let forced = if inputs.route.engine_zero() { vec![SELECTION_COPY, SELECTION_COPY | ALIAS] } else { Vec::new() };
    let forced: Vec<u32> = forced.into_iter().chain(watched.iter().copied().chain(events.sites()).flat_map(|pc| [pc, pc | ALIAS])).collect();
    let mut armed: BTreeSet<u32> = Entry::ALL.into_iter().flat_map(|entry| [entry.address(), entry.address() | ALIAS]).chain(forced).collect();
    let registrations = scanout_pair_registrations::Registrations::from_env();
    let registration_only: BTreeSet<u32> = if registrations.is_some() {
        scanout_pair_registrations::Api::ALL.into_iter().flat_map(|api| [api.entry(), api.entry() | ALIAS])
            .filter(|address| !armed.contains(address)).collect()
    } else { BTreeSet::new() };
    armed.extend(registration_only.iter().copied());
    machine.traces.bound_full_registers(std::num::NonZeroUsize::new(HIT_LIMIT).ok_or("invalid hit limit")?);
    machine.traces.arm(&machine.session, armed.iter().map(|address| (*address, LABEL.into())).collect())?;
    machine.traces.stop_labels = [LABEL.into()].into_iter().collect();
    let reserved: Vec<_> = inputs.carriers.iter().copied().chain([inputs.body]).collect();
    let ranges = std::env::var("XM1_SCANOUT_WATCH_RANGES").ok().map(|spec| Ranges::parse(&spec, &reserved)).transpose()?.unwrap_or_default();
    let guard = Guard { ranges, ..Guard::default() };
    let observer = Observer { body: inputs.body, calls: Vec::new(), open: [Vec::new(), Vec::new()], unattributed: Vec::new(), extra: Vec::new(), guard, armed,
        stall_readout: std::env::var_os("XM1_SCANOUT_STALL_READOUT").is_some(), bus_omitted: 0 };
    let watch_ticks = std::env::var("XM1_SCANOUT_WATCH_TICKS").ok().map(|value| value.split(',').map(|window| window.split_once(':')
        .and_then(|(low, high)| Some((low.parse::<u64>().ok()?, high.parse::<u64>().ok()?))).filter(|(low, high)| low < high)
        .ok_or("XM1_SCANOUT_WATCH_TICKS is LOW:HIGH[,LOW:HIGH...]")).collect::<Result<Vec<_>, _>>()).transpose()?.unwrap_or_default();
    let stack_words = std::env::var("XM1_SCANOUT_WATCH_STACK_WORDS").ok().map(|value| value.parse::<u32>().map_err(|error| error.to_string()))
        .transpose()?.unwrap_or(STORE_STACK_WORDS);
    let fetch_profile = FetchProfile::from_env();
    require(fetch_profile.is_none() || !watch_ticks.is_empty(), "XM1_SCANOUT_FETCH_PROFILE needs XM1_SCANOUT_WATCH_TICKS")?;
    let irq_events = std::env::var("XM1_SCANOUT_IRQ_EVENTS").ok().map(|value| value.parse::<usize>().map_err(|error| error.to_string())).transpose()?;
    if irq_events.is_some() { machine.session.board.observe_transactions(irq_events); }
    let pad_script = std::env::var_os("XM1_SCANOUT_PAD_SCRIPT").map(|path| serde_json::from_slice(&read(Path::new(&path))?).map_err(|error| error.to_string())).transpose()?.unwrap_or_default();
    let mut run = Run { inputs, machine, observer, pad_script, events, limit, watch: None, maps, points: Vec::new(), checkpoints: Vec::new(), frames: Vec::new(), checkpoint_windows: ram_windows("XM1_SCANOUT_CHECKPOINT_WINDOWS")?, stages: Vec::new(), forced_selections: 0, watched, stack_words, watch_ticks, fetch_profile, irq_events, timing_writes: Vec::new(), store_hits: Vec::new(), registrations, registration_only, shift: 0, vector: VectorCounts::default() };
    let media = Media::read(&run.machine)?;
    run.begin()?;
    let result = if inputs.route.sd() { run.sd_route(vector_tick) } else { run.route() };
    // `XM1_SCANOUT_POWER_OFF=MILLISECONDS` turns the power switch off after the route and runs at most that long.
    let power_off = match std::env::var("XM1_SCANOUT_POWER_OFF") {
        Ok(limit) if result.is_ok() => Some(limit.parse::<u64>().map_err(|error| format!("XM1_SCANOUT_POWER_OFF: {error}")).and_then(|limit| run.power_off(limit * TICKS_PER_MS))),
        _ => None,
    };
    let (result, power_off) = match power_off {
        Some(Err(error)) => (Err(format!("power-off: {error}")), None),
        Some(Ok(power_off)) => (result, Some(power_off)),
        None => (result, None),
    };
    let drained = run.drain(false);
    let Run { machine, observer, points, checkpoints, frames, stages, forced_selections, store_hits, watched, watch_ticks, fetch_profile, irq_events, timing_writes, registrations, events, .. } = run;
    write(&output.join("media-changes.json"), &serde_json::to_vec(&media.changed(&Media::read(&machine)?)).map_err(|error| error.to_string())?)?;
    write(&output.join("timing-writes.json"), &serde_json::to_vec(&timing_writes).map_err(|error| error.to_string())?)?;
    if let Some(registrations) = &registrations { write(&output.join("registrations.json"), &registrations.json()?)?; }
    if !watched.is_empty() { write(&output.join("store-hits.json"), &serde_json::to_vec(&store_hits).map_err(|error| error.to_string())?)?; }
    if let Some(profile) = &fetch_profile { profile.write(output)?; }
    if irq_events.is_some() {
        let events: Vec<serde_json::Value> = machine.session.board.transactions()["irq_events"].as_array().into_iter().flatten()
            .filter(|event| event["tick"].as_u64().is_some_and(|tick| in_windows(&watch_ticks, tick))).cloned().collect();
        write(&output.join("irq-events.json"), &serde_json::to_vec(&events).map_err(|error| error.to_string())?)?;
    }
    if !frames.is_empty() {
        let directory = output.join("frames");
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        for (label, png) in &frames { write(&directory.join(format!("{label}.png")), png)?; }
    }
    if !stages.is_empty() {
        let directory = output.join("stages");
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        for (name, bytes) in &stages { write(&directory.join(name), bytes)?; }
    }
    // `XM1_SCANOUT_DUMP_SECTORS=FIRST:COUNT[,FIRST:COUNT...]` writes those card sectors as the route left them, the first
    // range to `card-sectors.bin`, each other to `card-sectors-FIRST.bin`, and none when it pulled the card.
    let ranges = std::env::var_os("XM1_SCANOUT_DUMP_SECTORS").and_then(|value| value.into_string().ok()).unwrap_or_default();
    for (index, spec) in ranges.split(',').filter(|spec| !spec.is_empty()).enumerate() {
        let (first, count) = spec.split_once(':').and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))).ok_or("XM1_SCANOUT_DUMP_SECTORS is FIRST:COUNT[,...]")?;
        let count = fujimod_xm1::sd_host::SectorCount::try_from(count)?;
        let bytes = machine.session.board.inspect_device::<fujimod_xm1::sd_host::SdHost, _>(machine.session.node(&machine.document.sd.0)?,
            |host| if host.present()? { host.read_sectors(fujimod_xm1::sd_host::SectorAddress(first), count).map(|read| Some(read.bytes)) } else { Ok(None) })?;
        if let Some(bytes) = bytes { write(&output.join(if index == 0 { "card-sectors.bin".into() } else { format!("card-sectors-{first}.bin") }), &bytes)?; }
    }
    // `XM1_SCANOUT_DUMP_WINDOWS=ADDRESS:BYTES,…` (hex addresses) writes each RAM window as the route left it, to
    // `windows/000-<address>.bin`, the names of a read-ram archive.
    let windows = ram_windows("XM1_SCANOUT_DUMP_WINDOWS")?;
    if !windows.is_empty() {
        let directory = output.join("windows");
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        for (address, length) in windows {
            write(&directory.join(format!("000-{address:08x}.bin")), &machine.read(u64::from(address), length)?)?;
        }
    }
    let mut carriers_match = true;
    for (low, high) in CARRIERS {
        let offset = (low - IMAGE4) as usize;
        carriers_match &= machine.read(u64::from(low), (high - low) as usize)? == inputs.image4[offset..offset + (high - low) as usize];
    }
    let guard = &observer.guard;
    let executed = match inputs.role { Role::Stock => guard.carrier_fetches > 0 && guard.body_fetches == 0, Role::Owned => guard.carrier_fetches > 0 && guard.body_fetches > 0 };
    let open_calls = observer.open.iter().map(Vec::len).sum();
    let calls_bytes = serde_json::to_vec(&observer.calls).map_err(|error| error.to_string())?;
    let unattributed_bytes = serde_json::to_vec(&observer.unattributed).map_err(|error| error.to_string())?;
    write(&output.join("calls.json"), &calls_bytes)?;
    write(&output.join("unattributed.json"), &unattributed_bytes)?;
    write(&output.join("fetches.json"), &serde_json::to_vec(&observer.guard.fetches).map_err(|error| error.to_string())?)?;
    if !observer.guard.ranges.is_empty() {
        write(&output.join("range-accesses.json"), &serde_json::to_vec(observer.guard.ranges.rows()).map_err(|error| error.to_string())?)?;
    }
    write(&output.join("extra-banks.json"), &serde_json::to_vec(&observer.extra).map_err(|error| error.to_string())?)?;
    let mut entry_counts = BTreeMap::new();
    for call in &observer.calls { *entry_counts.entry(serde_json::to_value(call.entry).map_err(|error| error.to_string())?.as_str().unwrap_or("").to_owned()).or_insert(0) += 1; }
    let thumb = machine.guard.thumb();
    for (core, seen) in thumb.iter().enumerate() {
        eprintln!("thumb: core {core} {} instructions translated, first {}", seen.instructions, seen.first.map_or("none".into(), |at| format!("{at:#010x}")));
    }
    let error = result.err().or(drained.err())
        .or_else(|| thumb.get(1).and_then(|seen| seen.first).map(|at| format!("core 1 fetched Thumb code at {at:#010x}")))
        .or_else(|| (!carriers_match).then(|| "retired body bytes differ from the role's image 4".into()))
        .or_else(|| (!executed).then(|| "the role did not execute the code its image publishes".into()));
    let receipt = Receipt {
        schema: RECEIPT_SCHEMA, role: inputs.role, route: inputs.route, complete: error.is_none() && machine.failure.is_none() && !observer.stall_readout,
        error, machine_failure: machine.failure.clone(), contract_sha256: inputs.contract_sha256.clone(), update_sha256: inputs.update_sha256.clone(),
        run_sha256: inputs.run_sha256.clone(), rom_sha256: inputs.rom_sha256.clone(),
        observer_sha256: sha256(&read(&std::env::current_exe().map_err(|error| error.to_string())?)?),
        schedule_sha256: inputs.schedule.as_ref().map(|schedule| schedule.digest.clone()), input_timing: inputs.timing,
        instructions: machine.instructions(), points, checkpoints, guard_carrier_fetches: guard.carrier_fetches, guard_body_fetches: guard.body_fetches,
        guard_installation_writes: guard.installation_writes, guard_carriers_match: carriers_match,
        calls: observer.calls.len(), compared_calls: observer.calls.iter().filter(|call| call.compared()).count(), open_calls,
        entry_counts, calls_sha256: sha256(&calls_bytes), unattributed_writes: observer.unattributed.len(), unattributed_sha256: sha256(&unattributed_bytes),
        bus_omitted: observer.bus_omitted,
        forced_selections, power_off, events: events.states.iter().map(serde_json::to_value).collect::<Result<_, _>>().map_err(|error| error.to_string())?,
        interrupts: Some(fujimod_xm1::machine::interrupt_nesting(&machine)?),
        retired: Some(machine.retired.receipt()),
        thumb,
    };
    write(&output.join("receipt.json"), &serde_json::to_vec_pretty(&receipt).map_err(|error| error.to_string())?)?;
    require(receipt.complete, "scanout role refused; receipt retained")
}

/// An owned callback standing for a stock one in the owned role's `equivalences.json`: the render frame step's
/// scanout one-shot in place of stock `0x6d80f0`, and the display reads only the owned callback makes.
#[derive(Deserialize)]
struct Equivalence { owned: u32, stock: u32, reads: Vec<u32> }

/// Rewrites each owned call as if stock had registered and invoked the equivalent callbacks: every recorded word
/// holding an owned callback address holds the stock one, and a call that invoked one drops its owned-only reads.
fn equivalent(calls: Vec<Call>, equivalences: &[Equivalence]) -> Result<Vec<Call>, String> {
    fn replace(value: &mut serde_json::Value, equivalences: &[Equivalence]) {
        match value {
            serde_json::Value::Number(number) => if let Some(found) = number.as_u64()
                .and_then(|word| equivalences.iter().find(|equivalence| u64::from(equivalence.owned) == word)) {
                *value = serde_json::Value::from(found.stock);
            },
            serde_json::Value::Array(items) => items.iter_mut().for_each(|item| replace(item, equivalences)),
            serde_json::Value::Object(fields) => fields.values_mut().for_each(|item| replace(item, equivalences)),
            _ => {}
        }
    }
    calls.into_iter().map(|mut call| {
        for equivalence in equivalences {
            if call.callbacks.iter().any(|callback| callback.target == equivalence.owned) {
                call.bus.retain(|row| row.write || !equivalence.reads.contains(&row.address));
            }
        }
        let mut value = serde_json::to_value(&call).map_err(|error| error.to_string())?;
        replace(&mut value, equivalences);
        serde_json::from_value(value).map_err(|error| error.to_string())
    }).collect()
}

fn check(stock_dir: &Path, owned_dir: &Path) -> Result<serde_json::Value, String> {
    let receipt = |directory: &Path| -> Result<Receipt, String> { serde_json::from_slice(&read(&directory.join("receipt.json"))?).map_err(|error| error.to_string()) };
    let calls = |directory: &Path| -> Result<Vec<Call>, String> { serde_json::from_slice(&read(&directory.join("calls.json"))?).map_err(|error| error.to_string()) };
    let unattributed = |directory: &Path| -> Result<Vec<Bus>, String> { serde_json::from_slice(&read(&directory.join("unattributed.json"))?).map_err(|error| error.to_string()) };
    let (stock, owned) = (receipt(stock_dir)?, receipt(owned_dir)?);
    let equivalences: Vec<Equivalence> = match std::fs::read(owned_dir.join("equivalences.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.to_string()),
    };
    let (stock_calls, owned_calls) = (calls(stock_dir)?, equivalent(calls(owned_dir)?, &equivalences)?);
    // With equivalences the owned render unit is the caller of some entries, on a deeper stack: an argument
    // pointing into the caller's frame above the entry sp is compared as its offset from that sp.
    let relative = |calls: Vec<Call>| -> Vec<Call> {
        if equivalences.is_empty() { return calls; }
        calls.into_iter().map(|mut call| {
            let sp = call.stack;
            for argument in &mut call.arguments { if (sp..sp.saturating_add(0x800)).contains(argument) { *argument -= sp; } }
            call
        }).collect()
    };
    let (stock_calls, owned_calls) = (relative(stock_calls), relative(owned_calls));
    let mut reasons = Vec::new();
    if stock.role != Role::Stock || owned.role != Role::Owned { reasons.push("roles are not stock and owned".to_owned()); }
    if stock.schema != RECEIPT_SCHEMA || owned.schema != RECEIPT_SCHEMA { reasons.push("a receipt predates entry-word and read sampling".to_owned()); }
    for (name, role) in [("stock", &stock), ("owned", &owned)] {
        if !role.complete { reasons.push(format!("{name} role is incomplete: {:?}", role.error)); }
        if let Some(refusal) = RetiredReceipt::refusal(role.retired.as_ref()) { reasons.push(format!("{name} role: {refusal}")); }
    }
    let stock_receipt_sha256 = sha256(&read(&stock_dir.join("receipt.json"))?);
    let replayed = owned.schedule_sha256.as_deref() == Some(stock_receipt_sha256.as_str()) && owned.points.len() == stock.points.len()
        && stock.input_timing == owned.input_timing && replayed_route(&stock.points, &owned.points, stock.input_timing);
    if (stock.run_sha256.as_str(), stock.rom_sha256.as_str()) != (owned.run_sha256.as_str(), owned.rom_sha256.as_str())
        || stock.route != owned.route || !replayed {
        reasons.push("roles ran different inputs, or the owned role did not replay this stock role's route ticks".into());
    }
    let aligned_presses: Vec<serde_json::Value> = stock.points.iter().zip(&owned.points).filter_map(|(stock, owned)| Some(serde_json::json!({
        "stock_line56": stock.frame?.line56, "owned_line56": owned.frame?.line56, "stock_tick": stock.tick, "owned_tick": owned.tick,
    }))).collect();
    let (stock_laws, owned_laws) = (laws(&stock_calls), laws(&owned_calls));
    if !stock_laws.is_empty() { reasons.push(format!("stock role breaks {} scanout laws", stock_laws.len())); }
    if !owned_laws.is_empty() { reasons.push(format!("owned role breaks {} scanout laws", owned_laws.len())); }
    let at = |label: &str| stock.checkpoints.iter().find(|checkpoint| checkpoint.label == label);
    let menu_at = |label: &str| at(label).and_then(|checkpoint| checkpoint.menu);
    match stock.route {
        Route::NoCardMenu => if menu_at("setup") != Some([69, 52, 12]) || menu_at("shooting-menu") != Some([1, 5, 2]) {
            reasons.push("stock role did not reach the setup and shooting-menu endpoints".into());
        },
        _ => {
            let detached = at("detached").and_then(|checkpoint| checkpoint.frame_sha256.clone());
            let last = at("final").and_then(|checkpoint| checkpoint.frame_sha256.clone());
            if menu_at("detached").is_some() || detached.is_none() || (detached == last && !stock.route.engine_zero()) {
                reasons.push("stock role did not reach the detached shooting display and leave it for playback".into());
            }
            if stock.route.menu_keys() && menu_at("menu").is_none() {
                reasons.push("stock role did not open the menu".into());
            }
        }
    }
    let pictures = CheckpointComparison::of(stock.route.pictures(), &stock.checkpoints, &owned.checkpoints, &mut reasons);
    let unattributed_equal = unattributed(stock_dir)? == unattributed(owned_dir)?;
    if !unattributed_equal { reasons.push("retained display-bank writes differ".into()); }
    let comparison = Comparison::from_env()?;
    let (difference, frames) = match comparison {
        Comparison::CallOrder => (first_difference(&stock_calls, &owned_calls), None),
        Comparison::FrameMatched => {
            let mut matched = frame_match(&stock_calls, &owned_calls).ok_or("the roles' commits have no common frame grid")?;
            (matched.difference.take(), Some(matched))
        }
    };
    if difference.is_some() { reasons.push("compared calls differ".into()); }
    if let Some(matched) = &frames {
        for lead in &matched.leads {
            if !RACING.iter().any(|(registers, fields)| lead.registers.iter().all(|register| registers.contains(register))
                && lead.fields.iter().all(|field| fields.contains(&field.as_str()))) {
                reasons.push(format!("the lead at frame {} differs in registers or fields never seen to race", lead.frame));
            }
        }
        let commits = stock_calls.iter().filter(|call| call.head && call.returned).count();
        if matched.leads.len() * 1000 > commits { reasons.push(format!("{} leads in {commits} commits exceed one per thousand", matched.leads.len())); }
    }
    let heads = |calls: &[Call]| calls.iter().filter(|call| call.head && call.returned).count();
    let pending = |calls: &[Call]| calls.iter().filter(|call| call.head && call.returned && call.pending == 1).count();
    let drained = |calls: &[Call]| calls.iter().filter(|call| call.head).map(|call| call.callbacks.len()).sum::<usize>();
    let summary = |role: &Receipt, calls: &[Call], findings: &[Finding]| serde_json::json!({
        "complete": role.complete, "update_sha256": role.update_sha256, "contract_sha256": role.contract_sha256, "calls_sha256": role.calls_sha256,
        "compared_calls": role.compared_calls, "interrupt_calls": in_context(calls, Context::Interrupt).len(), "task_calls": in_context(calls, Context::Task).len(),
        "commits": heads(calls), "pending_commits": pending(calls), "drained_callbacks": drained(calls),
        "instructions": role.instructions, "route_end_tick": role.points.last().map(|point| point.tick),
        "carrier_fetches": role.guard_carrier_fetches, "body_fetches": role.guard_body_fetches, "entry_counts": role.entry_counts,
        "instruction_spans": instruction_spans(calls), "laws": findings,
    });
    Ok(serde_json::json!({
        "schema": 2, "verdict": if reasons.is_empty() { "equal" } else { "refused" }, "reasons": reasons,
        "input_timing": stock.input_timing, "aligned_presses": aligned_presses, "comparison": comparison, "frames": frames,
        "stock": summary(&stock, &stock_calls, &stock_laws), "owned": summary(&owned, &owned_calls, &owned_laws),
        "checkpoints": stock.checkpoints.len(), "checkpoints_equal": pictures.equal, "declared_pictures": pictures.declared, "checkpoints_without_picture": pictures.without_picture, "unattributed_writes_equal": unattributed_equal,
        "stack_excess_bytes": stack_excess(&stock_calls, &owned_calls), "stack_excess_pair": stack_excess_pair(&stock_calls, &owned_calls),
        "difference": difference,
        "cross_context_order_difference": cross_context_order(&stock_calls, &owned_calls),
        "route_windows": windows(&point_clocks(&stock.points), &point_clocks(&owned.points)),
        "commit_offsets_by_core": (heads(&stock_calls) == heads(&owned_calls)).then(|| commit_offset_report(&commit_pairs(&stock_calls, &owned_calls))),
    }))
}

/// A commit whose offset from the base role differs from the route's offset by more than `COMMIT_OFFSET_TOLERANCE`,
/// and the traced cause `scanout-pair tail` was given for it.
#[derive(Deserialize)]
struct TracedOutlier { commit: usize, cause: String }

const COMMIT_OFFSET_TOLERANCE: i64 = 2;

/// What `scanout-pair tail` accepts in place of `COMMIT_OFFSET_TOLERANCE`: every commit after the first within `band` ticks of
/// the commonest offset, and the median offset of their last tenth within `drift` ticks of the first tenth's.
#[derive(Clone, Copy, Debug, Serialize)]
struct ShiftBounds { band: i64, drift: i64 }

impl ShiftBounds {
    fn take(arguments: &mut Vec<String>) -> Result<Option<Self>, String> {
        let mut value = |name: &str| -> Result<Option<i64>, String> {
            let Some(at) = arguments.iter().position(|argument| argument == name) else { return Ok(None) };
            let value = arguments.get(at + 1).and_then(|value| value.parse().ok()).filter(|value| *value >= 0).ok_or(format!("{name} needs a number"))?;
            arguments.drain(at..at + 2);
            Ok(Some(value))
        };
        match (value("--band")?, value("--drift")?) {
            (None, None) => Ok(None),
            (Some(band), Some(drift)) => Ok(Some(Self { band, drift })),
            _ => Err("--band and --drift go together".into()),
        }
    }
}

/// The extremes of the offsets after the first, and the medians of their first and last tenth.
#[derive(Debug, Serialize)]
struct Shift { offsets: [i64; 2], medians: [i64; 2] }

fn shift(offsets: &[i64], bounds: &ShiftBounds) -> Option<(Shift, Option<String>)> {
    let settled = offsets.get(1..).filter(|settled| !settled.is_empty())?;
    let median = |part: &[i64]| { let mut part = part.to_vec(); part.sort_unstable(); part[part.len() / 2] };
    let tenth = settled.len().div_ceil(10);
    let medians = [median(&settled[..tenth]), median(&settled[settled.len() - tenth..])];
    let refusal = ((medians[1] - medians[0]).abs() > bounds.drift)
        .then(|| format!("the offset drifts from {} to {} ticks, {} allowed", medians[0], medians[1], bounds.drift));
    Some((Shift { offsets: [*settled.iter().min()?, *settled.iter().max()?], medians }, refusal))
}

/// The commonest offset of the commits after the first, and how often each occurs.
fn commonest_offset(offsets: &[i64]) -> (i64, BTreeMap<i64, usize>) {
    let mut counts = BTreeMap::new();
    for offset in offsets.iter().skip(1) { *counts.entry(*offset).or_insert(0usize) += 1; }
    let offset = counts.iter().max_by_key(|(offset, count)| (**count, std::cmp::Reverse(**offset))).map(|(offset, _)| *offset).unwrap_or(0);
    (offset, counts)
}

/// Two owned roles with the same display contract that replayed one stock receipt, whose images differ outside the
/// display, in mode `commit-offset`: equal when calls in order, checkpoints, retained display-bank writes and route
/// point ticks are equal, and every commit after the first enters within `COMMIT_OFFSET_TOLERANCE` ticks of the
/// route's commonest candidate-minus-base offset or is listed in `traced` with a cause; a traced commit that is not an
/// outlier refuses.
///
/// `bounds` replaces the tolerance for a route whose start takes another time, and `shift` then judges the offsets too.
///
/// Review accepts a class of traced outliers, with no cap on their number, when:
/// - each instance is classified from its own data: the frame line's request, the vector that served it, the
///   interrupted pc and the owner of the holding section by LR;
/// - each outlier's offset agrees with the class's arithmetic;
/// - the section owner is the same code in both roles;
/// - calls, checkpoints, stores at the route's cut and SPI1 per endpoint are equal.
fn tail_check(base_dir: &Path, candidate_dir: &Path, traced: &[TracedOutlier], bounds: Option<ShiftBounds>) -> Result<serde_json::Value, String> {
    let receipt = |directory: &Path| -> Result<Receipt, String> { serde_json::from_slice(&read(&directory.join("receipt.json"))?).map_err(|error| error.to_string()) };
    let calls = |directory: &Path| -> Result<Vec<Call>, String> { serde_json::from_slice(&read(&directory.join("calls.json"))?).map_err(|error| error.to_string()) };
    let unattributed = |directory: &Path| -> Result<Vec<Bus>, String> { serde_json::from_slice(&read(&directory.join("unattributed.json"))?).map_err(|error| error.to_string()) };
    let (base, candidate) = (receipt(base_dir)?, receipt(candidate_dir)?);
    let (base_calls, candidate_calls) = (calls(base_dir)?, calls(candidate_dir)?);
    let mut reasons = Vec::new();
    if base.role != Role::Owned || candidate.role != Role::Owned { reasons.push("roles are not both owned".to_owned()); }
    for (name, role) in [("base", &base), ("candidate", &candidate)] {
        if !role.complete { reasons.push(format!("{name} role is incomplete: {:?}", role.error)); }
        if let Some(refusal) = RetiredReceipt::refusal(role.retired.as_ref()) { reasons.push(format!("{name} role: {refusal}")); }
    }
    if base.schedule_sha256.is_none() || base.schedule_sha256 != candidate.schedule_sha256 || base.input_timing != candidate.input_timing
        || base.route != candidate.route || (base.run_sha256.as_str(), base.rom_sha256.as_str()) != (candidate.run_sha256.as_str(), candidate.rom_sha256.as_str()) {
        reasons.push("roles did not replay one stock receipt on one route".into());
    }
    if base.contract_sha256 != candidate.contract_sha256 { reasons.push("roles publish different display contracts".into()); }
    let (base_laws, candidate_laws) = (laws(&base_calls), laws(&candidate_calls));
    if !base_laws.is_empty() || !candidate_laws.is_empty() { reasons.push("a role breaks scanout laws".into()); }
    let pictures = CheckpointComparison::of(base.route.pictures(), &base.checkpoints, &candidate.checkpoints, &mut reasons);
    let unattributed_equal = unattributed(base_dir)? == unattributed(candidate_dir)?;
    if !unattributed_equal { reasons.push("retained display-bank writes differ".into()); }
    let difference = first_difference(&base_calls, &candidate_calls);
    if difference.is_some() { reasons.push("compared calls differ".into()); }
    let point_ticks: Vec<[u64; 2]> = base.points.iter().zip(&candidate.points).filter(|(a, b)| a.tick != b.tick).map(|(a, b)| [a.tick, b.tick]).collect();
    if base.points.len() != candidate.points.len() || !point_ticks.is_empty() { reasons.push("route points end at different ticks".into()); }
    let heads = |calls: &[Call]| calls.iter().filter(|call| call.head && call.returned).map(|call| call.ticks[0]).collect::<Vec<_>>();
    let (base_heads, candidate_heads) = (heads(&base_calls), heads(&candidate_calls));
    if base_heads.len() != candidate_heads.len() || base_heads.is_empty() { reasons.push("the roles make different numbers of commits".into()); }
    let offsets: Vec<i64> = base_heads.iter().zip(&candidate_heads).map(|(a, b)| *b as i64 - *a as i64).collect();
    let (offset, counts) = commonest_offset(&offsets);
    let tolerance = bounds.map_or(COMMIT_OFFSET_TOLERANCE, |bounds| bounds.band);
    let shift = bounds.and_then(|bounds| shift(&offsets, &bounds));
    if let Some((_, Some(refusal))) = &shift { reasons.push(refusal.clone()); }
    let by_core = commit_pairs(&base_calls, &candidate_calls);
    let in_mode = |commit: usize| (offsets[commit] - offset).abs() <= tolerance;
    // An outlier's change is measured from the latest earlier commit at the route's offset, else from the roles' start.
    let clock = |commit: usize| -> Option<serde_json::Value> {
        let reference = (0..commit).rev().find(|earlier| in_mode(*earlier));
        let from = match reference { Some(earlier) => by_core[earlier]?, None => [Clock::START; 2] };
        Some(serde_json::json!({"reference_commit": reference, "attribution": annotate(from, by_core[commit]?, COMMIT_OFFSET_TOLERANCE)}))
    };
    let outliers: Vec<serde_json::Value> = offsets.iter().enumerate().skip(1).filter(|(commit, _)| !in_mode(*commit))
        .map(|(commit, value)| serde_json::json!({"commit": commit, "base": base_heads[commit], "candidate": candidate_heads[commit], "offset": value,
            "cause": traced.iter().find(|entry| entry.commit == commit && !entry.cause.is_empty()).map(|entry| entry.cause.clone()),
            "clock": clock(commit)})).collect();
    let route_offset = (1..by_core.len()).find(|commit| in_mode(*commit)).and_then(|commit| Some(serde_json::json!({
        "commit": commit, "attribution": annotate(by_core[0]?, by_core[commit]?, COMMIT_OFFSET_TOLERANCE)})));
    let untraced = outliers.iter().filter(|outlier| outlier["cause"].is_null()).count();
    if untraced > 0 { reasons.push(format!("{untraced} commit offsets are outliers without a traced cause")); }
    let stale: Vec<usize> = traced.iter().map(|entry| entry.commit).filter(|commit| !outliers.iter().any(|outlier| outlier["commit"] == *commit)).collect();
    if !stale.is_empty() { reasons.push(format!("traced commits {stale:?} are not outliers")); }
    Ok(serde_json::json!({
        "schema": 2, "mode": "commit-offset", "verdict": if reasons.is_empty() { "equal" } else { "refused" }, "reasons": reasons,
        "commit_offset": offset, "commit_offset_tolerance": tolerance, "shift_bounds": bounds, "shift": shift.map(|(shift, _)| shift), "first_commit_offset": offsets.first(),
        "commit_offsets": counts.iter().map(|(offset, count)| serde_json::json!([offset, count])).collect::<Vec<_>>(), "outliers": outliers,
        "route": base.route, "input_timing": base.input_timing, "schedule_sha256": base.schedule_sha256,
        "base_update_sha256": base.update_sha256, "candidate_update_sha256": candidate.update_sha256, "contract_sha256": base.contract_sha256,
        "compared_calls": [base.compared_calls, candidate.compared_calls], "commits": [base_heads.len(), candidate_heads.len()],
        "checkpoints_equal": pictures.equal, "declared_pictures": pictures.declared, "checkpoints_without_picture": pictures.without_picture, "unattributed_writes_equal": unattributed_equal, "difference": difference,
        "point_tick_differences": point_ticks, "instructions": [base.instructions, candidate.instructions],
        "route_windows": windows(&point_clocks(&base.points), &point_clocks(&candidate.points)),
        "commit_offsets_by_core": commit_offset_report(&by_core), "route_offset_from_first_commit": route_offset,
    }))
}

/// How `check` pairs the roles' interrupt calls: `CallOrder` by position (`first_difference`), `FrameMatched` by
/// frame with one-frame leads of either role (`frame_match`). Set by `XM1_SCANOUT_COMPARE=call-order|frame-matched`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Comparison { #[default] CallOrder, FrameMatched }

impl Comparison {
    fn from_env() -> Result<Self, String> {
        match std::env::var("XM1_SCANOUT_COMPARE").as_deref() {
            Err(_) | Ok("call-order") => Ok(Self::CallOrder),
            Ok("frame-matched") => Ok(Self::FrameMatched),
            Ok(_) => Err("XM1_SCANOUT_COMPARE is call-order or frame-matched".into()),
        }
    }
}

/// The display registers and projection fields a lead may differ in: sets seen to race. The layer set the menu route
/// turns off and on, one commit apart between the roles of T1's menu pair at `0c66c9712`.
const RACING: [(&[u32], &[&str]); 1] = [(&[0xfff6e108, 0xfff6e16c, 0xfff6e174, 0xfff6e178, 0xfff6e188, 0xfff6e18c, 0xfff6e190], &[])];

/// An owned role's points replay the stock role's: each at or after the stock tick plus the offset the latest
/// frame-aligned press set, and each frame-aligned press in both roles at least `delta` after its line-56 request,
/// the two requests less than half a frame apart.
fn replayed_route(stock: &[RoutePoint], owned: &[RoutePoint], timing: InputTiming) -> bool {
    let delta = match timing { InputTiming::Absolute | InputTiming::Offset { .. } => None, InputTiming::FrameAligned { delta } => Some(delta) };
    let mut shift = 0i128;
    stock.iter().zip(owned).all(|(stock, owned)| match (stock.frame, owned.frame, delta) {
        (None, None, _) => i128::from(owned.tick) >= i128::from(stock.tick) + shift,
        (Some(a), Some(b), Some(delta)) => {
            shift = i128::from(owned.tick) - i128::from(stock.tick);
            a.period == b.period && a.line56.abs_diff(b.line56) < a.period / 2 && stock.tick >= a.line56 + delta && owned.tick >= b.line56 + delta
        }
        _ => false,
    })
}

/// SPI0's FIFO register, and stock's store to it in send, which carries bits of a stack word stock never set.
const SPI0_FIFO: u32 = 0xfff8400c;
const STOCK_ACKNOWLEDGE: u32 = 0x64c5e4;
const UNSET_BITS: u32 = 0x4420;

fn spi0_store_accepted(stock: &ExtraRow, owned: &ExtraRow) -> bool {
    stock.value == owned.value || stock.address == SPI0_FIFO && stock.pc == STOCK_ACKNOWLEDGE && owned.value == stock.value & !UNSET_BITS
}

/// Per `EXTRA_BANKS` register and core: the ordered stores of each role up to the route's cut checkpoint
/// (`play-5` on the PLAY route, `final` otherwise), their counts and the first position where they differ.
/// Reads are counted but not compared. The command fails unless the SPI1 stores are equal and SPI0's are accepted.
fn transactions(stock_dir: &Path, owned_dir: &Path) -> Result<serde_json::Value, String> {
    let rows = |directory: &Path| -> Result<(&'static str, Vec<ExtraRow>, Option<Clock>), String> {
        let receipt: Receipt = serde_json::from_slice(&read(&directory.join("receipt.json"))?).map_err(|error| error.to_string())?;
        if let Some(refusal) = RetiredReceipt::refusal(receipt.retired.as_ref()) {
            return Err(format!("{}: {refusal}", directory.display()));
        }
        let label = if receipt.route == Route::SdPlay { "play-5" } else { "final" };
        let checkpoint = receipt.checkpoints.iter().find(|checkpoint| checkpoint.label == label);
        let cut = checkpoint.and_then(|checkpoint| checkpoint.extra_rows).ok_or("receipt has no cut checkpoint row count")?;
        let mut all: Vec<ExtraRow> = serde_json::from_slice(&read(&directory.join("extra-banks.json"))?).map_err(|error| error.to_string())?;
        require(cut <= all.len(), "cut checkpoint row count exceeds the recorded rows")?;
        all.truncate(cut);
        Ok((label, all, checkpoint.and_then(|checkpoint| checkpoint.clock)))
    };
    let ((cut_label, stock, stock_clock), (owned_label, owned, owned_clock)) = (rows(stock_dir)?, rows(owned_dir)?);
    let cut_offset = stock_clock.zip(owned_clock).map(|(stock, owned)| annotate([Clock::START; 2], [stock, owned], COMMIT_OFFSET_TOLERANCE));
    require(cut_label == owned_label, "stock and owned roles ran different routes")?;
    let keys: BTreeSet<(u32, usize)> = stock.iter().chain(&owned).map(|row| (row.address, row.cpu)).collect();
    let mut registers = Vec::new();
    let (mut equal, mut spi1_equal) = (true, true);
    let (spi1_low, spi1_high) = EXTRA_BANKS[0];
    let (spi0_low, spi0_high) = EXTRA_BANKS[7];
    let spi0 = |all: &[ExtraRow]| all.iter().filter(|row| row.write && (spi0_low..spi0_high).contains(&u64::from(row.address))).cloned().collect::<Vec<_>>();
    let (spi0_stock, spi0_owned) = (spi0(&stock), spi0(&owned));
    let spi0_accepted = spi0_stock.len() == spi0_owned.len() && spi0_stock.iter().zip(&spi0_owned)
        .all(|(a, b)| a.address == b.address && a.cpu == b.cpu && spi0_store_accepted(a, b));
    let fifo_values = |rows: &[ExtraRow]| rows.iter().filter(|row| row.address == SPI0_FIFO).fold(BTreeMap::<String, usize>::new(), |mut counts, row| {
        *counts.entry(format!("{:#x} at {:#x}", row.value, row.pc)).or_default() += 1;
        counts
    });
    for (address, cpu) in keys {
        let stores = |all: &[ExtraRow]| all.iter().filter(|row| row.write && row.address == address && row.cpu == cpu).map(|row| row.value).collect::<Vec<_>>();
        let reads = |all: &[ExtraRow]| all.iter().filter(|row| !row.write && row.address == address && row.cpu == cpu).count();
        let (a, b) = (stores(&stock), stores(&owned));
        let first = a.iter().zip(&b).position(|(x, y)| x != y).or((a.len() != b.len()).then(|| a.len().min(b.len())));
        equal &= first.is_none();
        if (spi1_low..spi1_high).contains(&u64::from(address)) { spi1_equal &= first.is_none(); }
        registers.push(serde_json::json!({
            "address": format!("{address:#x}"), "core": cpu, "stock_stores": a.len(), "owned_stores": b.len(),
            "stock_reads": reads(&stock), "owned_reads": reads(&owned), "first_store_difference": first,
            "difference": first.map(|index| serde_json::json!({"stock": a.get(index), "owned": b.get(index)})),
        }));
    }
    Ok(serde_json::json!({ "schema": 1, "banks": EXTRA_BANKS.iter().map(|(low, high)| [format!("{low:#x}"), format!("{high:#x}")]).collect::<Vec<_>>(),
        "cut": cut_label, "stores_equal": equal, "spi1_stores_equal": spi1_equal, "spi0_stores_accepted": spi0_accepted,
        "spi0_fifo_stores": { "stock": fifo_values(&spi0_stock), "owned": fifo_values(&spi0_owned) }, "registers": registers,
        "instructions_per_tick": INSTRUCTIONS_PER_TICK, "cut_clocks": [stock_clock, owned_clock], "cut_offset": cut_offset }))
}

fn qualify(arguments: &[String]) -> Result<(), String> {
    let stock = Path::new(&arguments[1]);
    let positive = check(stock, Path::new(&arguments[2]))?;
    let control = |directory: &str, law: &str| -> Result<serde_json::Value, String> {
        let report = check(stock, Path::new(directory))?;
        let returned = report["owned"]["complete"] == true;
        let named = report["owned"]["laws"].as_array().is_some_and(|laws| laws.iter().any(|finding| finding["law"] == law));
        Ok(serde_json::json!({ "expected_law": law, "returned": returned, "detected": report["verdict"] == "refused" && named, "report": report }))
    };
    let controls = serde_json::json!({ "register-order": control(&arguments[3], "register-sequence")?, "skipped-drain": control(&arguments[4], "drain")? });
    let qualified = positive["verdict"] == "equal"
        && ["register-order", "skipped-drain"].iter().all(|name| controls[name]["returned"] == true && controls[name]["detected"] == true);
    let report = serde_json::json!({ "schema": 2, "qualified": qualified, "positive": positive, "controls": controls });
    write(Path::new(&arguments[5]), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    require(qualified, "scanout cutover is not qualified")
}

fn drive() -> Result<(), String> {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let bounds = if arguments.first().is_some_and(|mode| mode == "tail") { ShiftBounds::take(&mut arguments)? } else { None };
    match arguments.first().map(String::as_str) {
        Some("stock") if arguments.len() == 7 => {
            fujimod_emulator_exr2_board::register_board_builder();
            fujimod_emulator_models::register();
            let inputs = load(&arguments)?;
            execute(inputs, Path::new(&arguments[6]))
        }
        Some("owned") if arguments.len() == 8 => {
            fujimod_emulator_exr2_board::register_board_builder();
            fujimod_emulator_models::register();
            let inputs = load(&arguments)?;
            execute(inputs, Path::new(&arguments[7]))
        }
        Some("stock-sd") if arguments.len() == 11 => {
            fujimod_emulator_exr2_board::register_board_builder();
            fujimod_emulator_models::register();
            let inputs = load(&arguments)?;
            execute(inputs, Path::new(&arguments[10]))
        }
        Some("owned-sd") if arguments.len() == 12 => {
            fujimod_emulator_exr2_board::register_board_builder();
            fujimod_emulator_models::register();
            let inputs = load(&arguments)?;
            execute(inputs, Path::new(&arguments[11]))
        }
        Some("check") if arguments.len() == 4 => {
            let report = check(Path::new(&arguments[1]), Path::new(&arguments[2]))?;
            write(Path::new(&arguments[3]), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
            require(report["verdict"] == "equal", "stock and owned scanout roles differ")
        }
        Some("qualify") if arguments.len() == 6 => qualify(&arguments),
        Some("tail") if arguments.len() == 4 || arguments.len() == 5 => {
            let traced: Vec<TracedOutlier> = match arguments.get(4) {
                Some(path) => serde_json::from_slice(&read(Path::new(path))?).map_err(|error| error.to_string())?,
                None => Vec::new(),
            };
            let report = tail_check(Path::new(&arguments[1]), Path::new(&arguments[2]), &traced, bounds)?;
            write(Path::new(&arguments[3]), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
            require(report["verdict"] == "equal", "the two owned roles differ")
        }
        Some("transactions") if arguments.len() == 4 => {
            let report = transactions(Path::new(&arguments[1]), Path::new(&arguments[2]))?;
            write(Path::new(&arguments[3]), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
            require(report["spi1_stores_equal"] == true, "stock and owned SPI1 stores differ before the cut")?;
            require(report["spi0_stores_accepted"] == true, "stock and owned SPI0 stores differ before the cut in more than the acknowledgement's unset bits")
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match drive() { Ok(()) => ExitCode::SUCCESS, Err(error) => { eprintln!("{error}"); ExitCode::FAILURE } }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint(frame: Option<&str>) -> Checkpoint {
        let front = FrontState { front: 0, image_address: 0, shadow: 0 };
        Checkpoint { label: "detached".into(), waits: 0, menu: None, frame_sha256: frame.map(str::to_owned), front, extra_rows: None, clock: None }
    }

    fn compare(declared: Pictures, first: Option<&str>, second: Option<&str>) -> (bool, [usize; 2], usize) {
        let mut reasons = Vec::new();
        let compared = CheckpointComparison::of(declared, &[checkpoint(first)], &[checkpoint(second)], &mut reasons);
        (compared.equal, compared.without_picture.map(|labels| labels.len()), reasons.len())
    }

    fn events(list: serde_json::Value) -> Events {
        let states = serde_json::from_value::<Vec<Event>>(list).unwrap().into_iter()
            .map(|event| EventState { event, arrivals: 0, happened: None, ended: None }).collect();
        Events { states, vector: 1_000 }
    }

    #[test]
    fn a_held_lock_waits_for_a_free_lock_and_is_given_back_after_its_time() {
        let mut held = events(serde_json::json!([{"hold-lock": {"core": 1, "at": 0x100, "tag": 0x12, "ms": 2}}, {"hold-lock": {"core": 0, "at": 0x200, "tag": 0x11}}]));
        assert_eq!(held.arrive(0, 0x100, 5_000, 0), []);
        assert_eq!(held.arrive(1, 0x100, 6_000, 0x21), []);
        assert_eq!(held.next_tick(), None);
        assert_eq!(held.arrive(1, 0x100, 7_000, 0), [Effect::StoreLock(0x12)]);
        assert_eq!(held.arrive(1, 0x100, 7_500, 0), []);
        let back = 7_000 + 2 * TICKS_PER_MS;
        assert_eq!(held.next_tick(), Some(back));
        assert_eq!((held.elapse(back - 1), held.elapse(back)), (vec![], vec![Effect::StoreLock(0)]));
        assert_eq!(held.arrive(0, 0x200, back, 0), [Effect::StoreLock(0x11)]);
        assert_eq!(held.next_tick(), None);
    }

    #[test]
    fn an_interrupt_comes_once_at_its_arrival_and_a_sample_at_its_time() {
        let mut declared = events(serde_json::json!([{"interrupt": {"core": 0, "at": 0x4000_0100u32, "line": 0x28, "arrival": 2}},
            {"sample": {"after_ms": 3, "channel": 5, "sample": 550}}]));
        let arrivals: Vec<_> = [0, 1, 0, 0].map(|core| declared.arrive(core, 0x100, 2_000, 0)).into();
        assert_eq!(arrivals, [vec![], vec![], vec![Effect::Raise { core: 0, line: 0x28 }], vec![]]);
        let tick = 1_000 + 3 * TICKS_PER_MS;
        assert_eq!(declared.next_tick(), Some(tick));
        assert_eq!(declared.elapse(tick), [Effect::SetSample { channel: 5, sample: 550 }]);
        assert_eq!(declared.next_tick(), None);
        assert!(serde_json::from_value::<Vec<Event>>(serde_json::json!([{"interrupt": {"core": 0, "at": 0, "line": 1, "arrival": 0}}])).is_err());
    }

    #[test]
    fn two_missing_pictures_are_not_equal() {
        let (picture, other) = ("ab".repeat(32), "cd".repeat(32));
        let refused = Some("frame refused: Video window outside the canvas");
        assert_eq!(compare(Pictures::AtEveryCheckpoint, Some(&picture), Some(&picture)), (true, [0, 0], 0));
        assert_eq!(compare(Pictures::AtEveryCheckpoint, Some(&picture), Some(&other)), (false, [0, 0], 1));
        assert_eq!(compare(Pictures::AtEveryCheckpoint, refused, refused), (false, [1, 1], 1));
        assert_eq!(compare(Pictures::AtEveryCheckpoint, None, None), (false, [1, 1], 1));
        assert_eq!(compare(Pictures::AtEveryCheckpoint, Some(&picture), refused), (false, [0, 1], 2));
    }

    #[test]
    fn a_declared_absence_admits_no_picture_and_no_other_refusal() {
        let picture = "ab".repeat(32);
        let (absent, other) = (Some("frame refused: Video window outside the canvas"), Some("frame refused: Video plane is off"));
        assert_eq!(compare(Pictures::NoneExist, absent, absent), (true, [1, 1], 0));
        assert_eq!(compare(Pictures::NoneExist, other, other), (false, [1, 1], 1));
        assert_eq!(compare(Pictures::NoneExist, None, None), (false, [1, 1], 1));
        assert_eq!(compare(Pictures::NoneExist, Some(&picture), Some(&picture)), (false, [0, 0], 1));
        assert_eq!(compare(Pictures::NoneExist, absent, Some(&picture)), (false, [1, 0], 2));
        assert_eq!(serde_json::to_value(Route::SdMenuEngineZero.pictures()).unwrap(), "none-exist");
        assert_eq!(serde_json::to_value(Route::SdPlay.pictures()).unwrap(), "at-every-checkpoint");
    }
}

#[cfg(test)]
mod shift_tests {
    use super::*;

    const BOUNDS: ShiftBounds = ShiftBounds { band: 170, drift: 5 };

    /// The offsets of KD5a against KD4c: one far commit early on, and every ninth one 92 ticks before the others.
    fn measured(commits: usize) -> Vec<i64> {
        (0..commits).map(|commit| match commit { 10 => 2145, _ if commit % 9 == 1 => 2219, _ => 2311 }).collect()
    }

    /// Whether the offsets drift, and the commits outside the band.
    fn judge(offsets: &[i64]) -> (bool, usize) {
        let (offset, _) = commonest_offset(offsets);
        let (_, refusal) = shift(offsets, &BOUNDS).unwrap();
        (refusal.is_some(), offsets.iter().skip(1).filter(|value| (**value - offset).abs() > BOUNDS.band).count())
    }

    #[test]
    fn a_constant_shift_with_a_repeating_pattern_passes() {
        assert_eq!(judge(&measured(5000)), (false, 0));
    }

    #[test]
    fn a_slow_drift_inside_the_band_is_refused() {
        let drifting: Vec<i64> = measured(5000).iter().enumerate().map(|(commit, value)| value + 8 * commit as i64 / 5000).collect();
        assert_eq!(judge(&drifting), (true, 0));
    }

    #[test]
    fn one_commit_outside_the_band_is_an_outlier() {
        let mut offsets = measured(5000);
        offsets[2500] += 200;
        assert_eq!(judge(&offsets), (false, 1));
    }
}
