use crate::bridge::{BACKUP_NODE, BootSource, Inputs, load_card, read, sha256, write};
use crate::card_changes;
use crate::checkpoint::{BootIdentity, CacheLookup, CheckpointKey, post_boot};
use crate::ff80::{Ff80, LinkSpeed, RendezvousInputs};
use crate::guest::{DialTurn, ModeDialPosition, PhysicalShutterPosition, RouteKey, set_adc};
use crate::machine::{Hold, KeyPulse, Machine, RunOutcome, TICKS_PER_MS};
use crate::nand_image::CommittedImage;
use crate::native_sd_application::{Gate, JournalPlan};
use crate::power_hold::{HOLD, HoldState};
use crate::provenance::Guest;
use crate::sd_host::{Backing, CardPull, DmaAddress, MediaImage, SdHost, WriteFault};
use crate::sd_ram_image::{ROM_HANDOFF, RamImage, Substitution};
use crate::trace::{Hit, RegisterCapture, SiteRead};
use fujimod_emulator::board::bus::Transaction;
use fujimod_emulator::board::observation::{ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator_cpu::{Hook, HookId, HookRange, Register};
use fujimod_emulator_devices::exr2::clock::Clocks;
use fujimod_emulator_devices::parts::hdmi_sink::{Answer, Television};
use fujimod_emulator_exr2_isp_statistics::Block18000;
use fujimod_emulator_imaging::scene::{StatisticsFrames, StatisticsSpan};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, ffi::{OsStr, OsString}, num::{NonZeroU64, NonZeroUsize}, path::{Path, PathBuf}, sync::atomic::{AtomicU32, Ordering}};

const LIMIT_TICKS: u64 = 2_600 * TICKS_PER_MS;
const ROM: u64 = 0x8000_0000;
const FFSYS: u64 = 0xfff0_0004;
const DRAM: u64 = 0x4000_0000;
const SD: u64 = 0xfff5_0000;
const REMAP: u64 = 0xfff9_8008;
const SECTOR_BYTES: u32 = 512;
const USAGE: &str = "observe-sd-rom RUN ROM DAT COMMITTED_NAND CARD FFBOOT_BYTES RECEIPT";

const SITES: [(u32, &str); 13] = [
    (0x158, "mode-1"), (0x1a0, "mode-4"), (0x11bc, "table-address"), (0x11c0, "table-word"),
    (0x864, "fat-mounted"), (0x8a0, "ffsys-loaded"), (0x8a4, "ffsys-applied"),
    (0x8d8, "ffboot-open"), (0x938, "nand-loader"), (0x8fc, "ffboot-chunk"),
    (0x2050, "pio-return"), (0x22a8, "rom-before-remap"), (ROM_HANDOFF & 0x7fff_ffff, "handoff"),
];

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(transparent)]
struct Lba(u32);

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum ReadPath { Pio, Sdma }

#[derive(Clone, Copy, Serialize)]
struct ReadStart { lba: Lba, dma_address: Option<DmaAddress>, path: ReadPath, tick: u64 }

#[derive(Serialize)]
struct ReadRange { first: ReadStart, sectors: u32, last_pio_return_tick: Option<u64> }

impl ReadRange {
    fn extend(&mut self, next: ReadStart, last_pio_return_tick: Option<u64>) -> bool {
        if self.first.path != next.path || self.first.lba.0.checked_add(self.sectors) != Some(next.lba.0) {
            return false;
        }
        if let Some(first) = self.first.dma_address && first.0.checked_add(self.sectors * SECTOR_BYTES).map(DmaAddress) != next.dma_address {
            return false;
        }
        self.sectors += 1;
        self.last_pio_return_tick = last_pio_return_tick;
        true
    }
}

#[derive(Default, Serialize)]
struct Transfers {
    other_commands: Vec<(u32, u32, u64)>,
    completed: Vec<ReadRange>,
    last_completed: Option<ReadStart>,
    without_successful_return: Vec<ReadStart>,
}

fn transfers(transactions: &[Transaction], hits: &[Hit], writes: &[Value]) -> Result<Transfers, String> {
    let mut returns = hits.iter().filter(|hit| hit.core == 0 && hit.site == "pio-return").peekable();
    let mut writes = writes.iter().filter(|row| row["source"] == "model-bus-write").peekable();
    let mut result = Transfers::default();
    let mut started = Vec::new();
    let (mut argument, mut mode, mut dma_address) = (None, None, None);
    for row in transactions.iter().filter(|row| row.operation == "write" && row.accepted && row.cpu == 0) {
        match (row.address.wrapping_sub(SD), row.size) {
            (0, 4) => dma_address = Some(DmaAddress(row.value as u32)),
            (8, 4) => argument = Some(row.value as u32),
            (12, 2) => mode = Some(row.value as u32),
            (14, 2) => {
                let arg = argument.take().ok_or("ROM command without captured argument")?;
                let word = (row.value as u32) << 16 | mode.take().ok_or("ROM command without captured transfer mode")?;
                match word {
                    0x113a_0010 => started.push(ReadStart { lba: Lba(arg), dma_address: None, path: ReadPath::Pio, tick: row.tick }),
                    0x113a_0011 => started.push(ReadStart { lba: Lba(arg), dma_address: Some(dma_address.take().ok_or("ROM SDMA without captured destination")?), path: ReadPath::Sdma, tick: row.tick }),
                    _ => result.other_commands.push((word, arg, row.tick)),
                }
            }
            _ => (),
        }
    }
    for (index, &start) in started.iter().enumerate() {
        let next_tick = started.get(index + 1).map(|row| row.tick).unwrap_or(u64::MAX);
        let mut last_pio_return_tick = None;
        let completed = match start.dma_address {
            Some(address) => writes.next_if(|row| {
                row["address"].as_u64() == Some(u64::from(address.0))
                    && row["physical"].as_u64() == u64::from(address.0).checked_sub(DRAM)
                    && row["size"].as_u64() == Some(u64::from(SECTOR_BYTES))
            }).is_some(),
            None => returns.next_if(|hit| (start.tick..next_tick).contains(&hit.tick))
                .filter(|hit| hit.registers.get("r0").is_some_and(|value| value == "0x0"))
                .is_some_and(|hit| { last_pio_return_tick = Some(hit.tick); true }),
        };
        if completed {
            if !result.completed.last_mut().is_some_and(|last| last.extend(start, last_pio_return_tick)) {
                result.completed.push(ReadRange { first: start, sectors: 1, last_pio_return_tick });
            }
            result.last_completed = Some(start);
            continue;
        }
        result.without_successful_return.push(start);
    }
    if returns.next().is_some() { return Err("ROM sector return without matching command".into()); }
    if writes.next().is_some() { return Err("ROM DMA write without matching sector command".into()); }
    Ok(result)
}

fn digest(machine: &Machine, address: u64, size: usize) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut chunk = [0; 0x8000];
    let mut done = 0usize;
    while done < size {
        let bytes = &mut chunk[..(size - done).min(0x8000)];
        machine.session.board.read_physical(address + done as u64, bytes)?;
        hash.update(&*bytes);
        done += bytes.len();
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn site_digest(machine: &Machine, site: &str) -> Result<Option<String>, String> {
    machine.traces.hits.iter().find(|hit| hit.site == site && hit.core == 0)
        .and_then(|hit| hit.memory.first()).map(|bytes| crate::ff80::decode_hex(bytes).map(|bytes| sha256(&bytes))).transpose()
}
#[derive(Serialize)]
struct FileRead { completed_chunks: usize, bytes: u64 }

fn file_read(hits: &[Hit]) -> Result<FileRead, String> {
    let mut result = FileRead { completed_chunks: 0, bytes: 0 };
    let register = |hit: &Hit, name: &str| hit.registers.get(name).and_then(|value| value.strip_prefix("0x"))
        .and_then(|value| u64::from_str_radix(value, 16).ok()).ok_or("ROM chunk register is absent");
    for hit in hits.iter().filter(|hit| hit.core == 0 && hit.site == "ffboot-chunk") {
        let bytes = register(hit, "r5")?;
        if register(hit, "r0")? != 0 || register(hit, "r6")? != DRAM + result.bytes || !(1..=0x8000).contains(&bytes) {
            return Err("ROM failed or repeated a FFBOOT logical chunk".into());
        }
        result.bytes += bytes;
        result.completed_chunks += 1;
    }
    Ok(result)
}

#[derive(Serialize)]
pub struct RomInputs {
    run: String,
    rom: String,
    dat: String,
    nand: String,
    card: MediaImage,
}

impl RomInputs {
    pub fn new(inputs: &Inputs, committed_nand: &[u8]) -> Result<Self, String> {
        let card = inputs.card.as_ref().ok_or("native SD ROM observation requires an inserted regular image")?;
        Ok(Self { run: sha256(&inputs.document_bytes), rom: sha256(&inputs.boot_rom), dat: sha256(&inputs.update),
            nand: sha256(committed_nand), card: card.image.clone() })
    }
}

pub struct ModeOneVector {
    pub tick: u64,
    pub ffboot_sha256: [String; 2],
    pub ffsys_sha256: String,
    pub sector_suffix_sha256: String,
}

pub fn run(args: &[OsString]) -> Result<(), String> {
    let [scenario, rom, dat, nand, card, length, receipt] = args else { return Err(USAGE.into()); };
    let length = length.to_str().and_then(|s| s.parse::<NonZeroUsize>().ok()).filter(|n| n.get() <= 32 << 20).ok_or(USAGE)?;
    let (inputs, identities) = load_inputs([scenario, rom, dat, nand, card])?;
    let (mut machine, _) = inputs.into_machine()?;
    observe_vector(&mut machine, length, &identities, Path::new(receipt)).map(|_| ())
}

pub fn run_startup_journal(args: &[OsString]) -> Result<(), String> {
    let [scenario, rom, dat, nand, card, gate, plan, output] = args else {
        return Err("observe-startup-journal RUN ROM DAT COMMITTED_NAND CARD GATE PLAN OUTPUT".into());
    };
    let (inputs, identities) = load_inputs([scenario, rom, dat, nand, card])?;
    if std::env::var_os(crate::r4f::SUBSTITUTION_FLAG).is_some() {
        return Err("startup journal requires a native reset".into());
    }
    let gate = Gate::read(Path::new(gate))?;
    gate.admit_input(&inputs)?;
    let plan = JournalPlan::read(Path::new(plan))?;
    plan.admit_geometry(identities.card.sectors)?;
    let (mut machine, _) = inputs.into_machine()?;
    let output = Path::new(output);
    std::fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    let vector = observe_vector(&mut machine, gate.length(), &identities, &output.join("rom-to-vector.json"))?;
    let mut bridge = Ff80::new(machine, RendezvousInputs::DialPushAndWriteProtect);
    gate.observe_startup_journal(&mut bridge, vector, &plan, output)
}

const NATIVE_RUN_USAGE: &str = "observe-native-run RUN ROM DAT COMMITTED_NAND CARD FFBOOT_BYTES SAMPLES OUTPUT";
/// Ticks after the vector one native run may last, 180 s of board time.
const NATIVE_RUN_LIMIT: u64 = 180_000 * TICKS_PER_MS;
const NATIVE_RUN_READ_LIMIT: u64 = 1 << 25;

/// One physical read: address and byte count.
#[derive(Deserialize)]
struct SampleRange(u64, u64);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    label: String, after_vector_ticks: u64, ranges: Vec<SampleRange>, action: Option<Action>,
    /// The run is good even if the action fails.
    #[serde(default)] may_fail: bool,
}

/// What a native run does once its sample is taken. An action that fails is reported beside its sample, and the run ends as failed.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Action {
    Key(RouteKey),
    /// Holds the key for this many milliseconds.
    Hold(RouteKey, u64),
    Play,
    /// Turns the mode dial.
    ModeDial(ModeDialPosition),
    /// Turns the sub-command dial by one step: its push released first, then its two pins in four phases.
    Dial(DialTurn),
    /// Turns the main command dial by one position, where its voltage then stays.
    MainDial(MainDialTurn),
    DialPush,
    /// Sets one input pad from here on.
    Pad { port: u8, pin: u8, high: bool },
    /// Raises or lowers the flash.
    Flash(FlashLever),
    Fn,
    /// Holds the movie button for this many milliseconds.
    Movie(u64),
    /// Moves the shutter button; a finger passes `half` on the way to `full`.
    Shutter(PhysicalShutterPosition),
    /// From here on records every message either kernel commits to a queue, whole, and every fault reaction of task 43 with
    /// its stack.
    TracePosts,
    /// `trace-posts`, and each entry of `sites` (address to label) with the memory `reads` names for its address. `thin`
    /// limits the reads of the labels it names.
    Trace { sites: Labels, #[serde(default)] reads: Reads, #[serde(default)] thin: Thin },
    /// Turns SHOOT WITHOUT LENS on through the shooting menu, from live view and back to it.
    ShootWithoutLens,
    /// Chooses an entry of a row's editor in the shooting menu, from live view and back to it.
    Choose { row: u32, property: u32, entry: u32 },
    /// Chooses an entry of the editor that `key` opens in live view.
    ChooseAt { key: RouteKey, property: u32, entry: u32 },
    /// Chooses IMAGE QUALITY through the shooting menu, from live view and back to it.
    ImageQuality(ImageQuality),
    /// Plugs in a television of `televisions.json`, by its set's name.
    TelevisionIn { set: String, #[serde(default)] answer: Answer },
    TelevisionOut,
    /// Attaches the USB cable and enumerates.
    Attach,
    /// Reads RAM through the FF80 service.
    UsbRead(u32, u32),
    PowerOff { budget_instructions: u64 },
    /// Loses the next `count` requests of an interrupt line, on either core.
    DropInterrupts { line: u32, count: u32 },
    /// Takes the card out later, with its detect pad at most 1 ms behind.
    CardOut(CardPull),
    /// Puts the same card back.
    CardIn,
    /// Calls a guest function once from the task that next reaches `at`.
    Call { at: u32, entry: u32, arguments: Vec<u32> },
    /// A control request with a data stage to the host: the eight setup bytes in hexadecimal.
    ControlRead { setup: String },
    /// Takes the USB cable out; with `cause` the controller also reports it.
    CableOut { #[serde(default)] cause: bool },
    /// From here on a started USB DMA channel neither finishes nor stops.
    StickUsbChannels,
    /// Puts the cable in on a link of this speed and enumerates whatever device answers, also after a bus reset.
    UsbIn { speed: LinkSpeed },
    /// Sends hexadecimal bytes to the bulk endpoint of the guest's first interface.
    BulkOut { bytes: String },
    /// Reads the bulk endpoint until a packet that is not full, or `most` bytes.
    BulkIn { most: usize },
    /// Resets the bus after this many bytes from the bulk endpoint.
    BusReset { #[serde(default)] after_bulk_in: usize },
    /// Fails the next writes that touch a range of the card's sectors; the card stays in.
    WriteFault(WriteFault),
    CardSlow(Option<CardSlow>),
    /// Runs `ticks` in slices and lists the stretches of slices that each ended with IRQ masked, per core.
    MaskedTime { ticks: u64, slice_ticks: NonZeroU64 },
    /// From the next live frame on the statistics block measures the brightness that the `Scene` in this file declares.
    Scene(PathBuf),
    /// Counts the instruction fetches in `FETCHED_CODE` from here to `end-fetch-count` or the run's end.
    CountFetches,
    EndFetchCount,
    /// Puts the run document's lens on, takes it off or gives it a fault.
    Lens(crate::x_mount::Change),
}

/// How long each write command to the card takes, in board ticks.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct CardSlow { write_ticks: NonZeroU64 }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum MainDialTurn { Up, Down }

const MAIN_DIAL_CHANNEL: usize = 4;
const MAIN_DIAL_POSITIONS: usize = 16;
/// The upper bounds of the dead range and of the 16 positions, filled from the configuration.
const MAIN_DIAL_BOUNDS: u64 = 0x82_8510;
/// Stock's key code by position, `17 * new + old`.
const MAIN_DIAL_CODES: u64 = 0x7c_b240;

impl MainDialTurn {
    /// The middle of the neighbouring position that this turn's key code belongs to.
    fn sample(self, bounds: &[u16; MAIN_DIAL_POSITIONS + 1], codes: &[u32], now: u16) -> Result<u16, String> {
        if bounds.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err("the main dial's bounds are not filled".into());
        }
        let position = bounds.iter().position(|&bound| now <= bound).filter(|&position| position != 0)
            .ok_or_else(|| format!("the main dial's voltage {now} is no position"))?;
        let code = match self { Self::Up => 0x1d, Self::Down => 0x1e };
        let next = [position % MAIN_DIAL_POSITIONS + 1, (position + MAIN_DIAL_POSITIONS - 2) % MAIN_DIAL_POSITIONS + 1].into_iter()
            .find(|next| codes.get(next * bounds.len() + position) == Some(&code)).ok_or("the main dial's table has no such turn")?;
        Ok(bounds[next - 1] + (bounds[next] - bounds[next - 1]).div_ceil(2))
    }
}

/// A declared brightness over time: the red, green, blue and second green sum of every cell at level 0, and steps in
/// 1/100 EV from there. The guest's exposure does not change it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene { level_zero: [u32; 4], steps: Vec<SceneStep>, #[serde(default)] areas: Vec<Area> }
/// Cells with levels of their own from their first step on: the first row and column, then rows and columns. A cell's place in
/// the block's output is 16 times its row plus its column. A later area covers an earlier one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Area { cells: [usize; 4], steps: Vec<SceneStep> }
/// From `frame` on, counted from the course's first live frame, the level is `level`; with `until_frame` it runs in a line to `to`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneStep { frame: u64, level: i32, until_frame: Option<u64>, to: Option<i32> }

impl Scene {
    const SIDE: usize = 16;
    /// The statistics block's third output, `0xfff18508`. Stock copies red, green and blue from there and fills the second
    /// green itself (`0xff29ec`, `0xff5fc4`).
    const DESTINATION: usize = 2;
    /// Above it stock's 32-bit product of green overflows.
    const HIGHEST: i32 = 280;
    const FRAMES: u64 = 20_000;

    /// The level from each frame offset on.
    fn levels(steps: &[SceneStep]) -> Result<BTreeMap<u64, i32>, String> {
        let mut levels = BTreeMap::new();
        let mut free_from = 0;
        for step in steps {
            if step.frame < free_from {
                return Err(format!("the scene's step at frame {} begins before the one before it has ended", step.frame));
            }
            levels.insert(step.frame, step.level);
            free_from = step.frame + 1;
            match (step.until_frame, step.to) {
                (None, None) => {}
                (Some(until), Some(to)) if until > step.frame && until <= Self::FRAMES => {
                    let (length, rise) = ((until - step.frame) as i64, i64::from(to - step.level));
                    levels.extend((1..=length).map(|frame| (step.frame + frame as u64, step.level + (rise * frame / length) as i32)));
                    free_from = until;
                }
                _ => return Err("a ramp of the scene needs a later until_frame and a level in to".into()),
            }
        }
        if levels.is_empty() || levels.keys().any(|&frame| frame > Self::FRAMES) || levels.values().any(|level| !(-1_000..=Self::HIGHEST).contains(level)) {
            return Err(format!("a scene has levels from -1000 to {} within {} frames", Self::HIGHEST, Self::FRAMES));
        }
        Ok(levels)
    }

    /// The three planes, red, green and blue, from each frame offset on at which a level changes.
    fn planes(&self) -> Result<BTreeMap<u64, Vec<u8>>, String> {
        let whole = Self::levels(&self.steps)?;
        let areas = self.areas.iter().map(|area| Ok((area.cells, Self::levels(&area.steps)?))).collect::<Result<Vec<_>, String>>()?;
        for ([row, column, rows, columns], levels) in &areas {
            let inside = |first: usize, count: usize| count > 0 && first < Self::SIDE && count <= Self::SIDE - first;
            if !inside(*row, *rows) || !inside(*column, *columns) || levels.first_key_value().map(|step| step.0) < whole.first_key_value().map(|step| step.0) {
                return Err(format!("an area lies within {0} by {0} cells and begins no earlier than the scene", Self::SIDE));
            }
        }
        let at = |levels: &BTreeMap<u64, i32>, frame: u64| levels.range(..=frame).next_back().map(|step| *step.1);
        let frames: BTreeSet<u64> = whole.keys().chain(areas.iter().flat_map(|area| area.1.keys())).copied().collect();
        Ok(frames.into_iter().map(|frame| {
            let factors: Vec<f64> = (0..Self::SIDE * Self::SIDE).map(|cell| {
                let level = areas.iter().rev().filter(|([row, column, rows, columns], _)|
                    (*row..row + rows).contains(&(cell / Self::SIDE)) && (*column..column + columns).contains(&(cell % Self::SIDE)))
                    .find_map(|area| at(&area.1, frame)).or_else(|| at(&whole, frame)).unwrap_or_default();
                (f64::from(level) / 100.0).exp2()
            }).collect();
            let planes = self.level_zero[..3].iter()
                .flat_map(|&sum| factors.iter().flat_map(move |factor| ((f64::from(sum) * factor).round() as u32).to_le_bytes())).collect();
            (frame, planes)
        }).collect())
    }

    fn follow(path: &Path, machine: &mut Machine) -> Result<usize, String> {
        let scene: Self = serde_json::from_slice(&read(path)?).map_err(|error| format!("{}: {error}", path.display()))?;
        if scene.level_zero[1] != scene.level_zero[3] {
            return Err("stock measures its first green twice, so both greens of level_zero are equal".into());
        }
        let steps: Vec<_> = scene.planes()?.into_iter()
            .map(|(frame, bytes)| (frame, vec![StatisticsSpan { destination: Self::DESTINATION, offset: 0, bytes }])).collect();
        let count = steps.len();
        live_statistics(machine)?.follow(steps)?;
        Ok(count)
    }
}

fn live_statistics(machine: &Machine) -> Result<&StatisticsFrames, String> {
    machine.session.resources.inputs.statistics.get("live_statistics").ok_or_else(|| "the run document has no live_statistics".into())
}

/// The physical code range whose fetches are counted: the loaders, the images and the owned code.
const FETCHED_CODE: (u64, u64) = (0x40000, 0x150_0000);

/// How often each core executed the instruction at each address of `FETCHED_CODE` since the count began, by halfword.
static EXECUTED: std::sync::LazyLock<[Vec<AtomicU32>; 2]> = std::sync::LazyLock::new(|| {
    [(); 2].map(|()| std::iter::repeat_with(AtomicU32::default).take(((FETCHED_CODE.1 - FETCHED_CODE.0) / 2) as usize).collect())
});

/// # Safety
/// `counts` points to one core's row of `EXECUTED`.
unsafe fn count_instruction(address: u64, _: u32, counts: *mut std::ffi::c_void) {
    let counts = unsafe { &*counts.cast::<Vec<AtomicU32>>() };
    if let Some(count) = ((address & !DRAM).checked_sub(FETCHED_CODE.0)).and_then(|offset| counts.get((offset / 2) as usize)) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// The instructions executed in each window between `count-fetches` and `end-fetch-count`, as `[window, core, pc, count]`.
#[derive(Default)]
struct FetchCount { window: u64, hooks: Vec<(usize, HookId)>, rows: Vec<[u64; 4]> }

impl FetchCount {
    fn begin(&mut self, machine: &Machine) -> Result<(), String> {
        for (core, counts) in EXECUTED.iter().enumerate() {
            for alias in [0, DRAM] {
                let range = HookRange::Inclusive { begin: FETCHED_CODE.0 | alias, end: (FETCHED_CODE.1 - 1) | alias };
                let hook = Hook::Instruction { callback: count_instruction, data: std::ptr::from_ref(counts).cast_mut().cast(), range };
                // SAFETY: the callback only adds to the static row that `data` names.
                let id = machine.session.board.cpu(core).and_then(|cpu| unsafe { cpu.install_hook(hook) })?;
                self.hooks.push((core, id));
            }
        }
        Ok(())
    }

    fn end(&mut self, machine: &Machine) -> Result<(), String> {
        if self.hooks.is_empty() { return Ok(()); }
        for (core, hook) in self.hooks.drain(..) { machine.session.board.cpu(core)?.remove_hook(hook)?; }
        for (core, counts) in EXECUTED.iter().enumerate() {
            self.rows.extend(counts.iter().enumerate().filter_map(|(index, count)| match count.swap(0, Ordering::Relaxed) {
                0 => None,
                count => Some([self.window, core as u64, FETCHED_CODE.0 + 2 * index as u64, u64::from(count)]),
            }));
        }
        self.window += 1;
        Ok(())
    }
}

/// A stretch of slices with IRQ masked, from the first masked slice end to the last.
struct MaskedStretch { from: u64, to: u64, pcs: std::collections::BTreeSet<u64> }

fn masked_time(bridge: &mut Ff80, ticks: u64, slice: NonZeroU64) -> Result<Value, String> {
    const IRQ_MASKED: u64 = 0x80;
    const LISTED: usize = 200;
    let end = bridge.machine.session.board.now() + ticks;
    let mut open: [Option<MaskedStretch>; 2] = [None, None];
    let mut closed: [Vec<MaskedStretch>; 2] = [Vec::new(), Vec::new()];
    let mut slices = 0u64;
    while bridge.machine.session.board.now() < end {
        bridge.advance_to_tick((bridge.machine.session.board.now() + slice.get()).min(end))?;
        slices += 1;
        let board = &bridge.machine.session.board;
        let now = board.now();
        for (core, (open, closed)) in open.iter_mut().zip(&mut closed).enumerate() {
            if board.read_register(core, Register::Arm32(fujimod_emulator_cpu::arm::Register::Cpsr))? & IRQ_MASKED == 0 {
                closed.extend(open.take());
                continue;
            }
            let stretch = open.get_or_insert_with(|| MaskedStretch { from: now, to: now, pcs: Default::default() });
            stretch.to = now;
            stretch.pcs.insert(board.read_register(core, Register::Pc)?);
        }
    }
    let cores: Vec<_> = open.into_iter().zip(closed).map(|(open, mut closed)| {
        closed.extend(open);
        let stretches = closed.len();
        closed.sort_by_key(|stretch| std::cmp::Reverse(stretch.to - stretch.from));
        closed.truncate(LISTED);
        json!({"stretches": stretches, "longest": closed.iter().map(|stretch| json!([stretch.from, stretch.to,
            stretch.pcs.iter().map(|pc| format!("{pc:#x}")).collect::<Vec<_>>()])).collect::<Vec<_>>()})
    }).collect();
    Ok(json!({"slices": slices, "cores": cores}))
}

/// The kernels' service tables, one pointer per core, and the slots that commit a message block from a task and from a
/// handler: `r0` names the queue and `r1` the block, whose header starts at its second word.
const SERVICE_TABLES: u64 = 0x4096_bd20;
/// Task 43's fault reaction, which a controller enters for an event its state has no row for.
const FAULT_REACTION: u32 = 0x00f4_6c20;
const FAULT_SITE: &str = "fault";
const COMMITS: [(u64, &str); 2] = [(0xac, "post"), (0xb0, "post-from-handler")];

type Labels = std::collections::BTreeMap<String, String>;
type Reads = std::collections::BTreeMap<String, Vec<SiteRead>>;
type Thin = std::collections::BTreeMap<String, crate::trace::Thinning>;

/// A message's header and the largest payload the kernels' queues take, `0xf0` bytes.
const MESSAGE_BYTES: usize = 8 + 0xf0;

/// The reads of each labelled site by its address. A label of a message or a fault, and one to thin that no site has, are refused.
fn labelled_sites(sites: &Labels, reads: &Reads, thin: &Thin) -> Result<Vec<(u32, String, Vec<SiteRead>)>, String> {
    if let Some(label) = thin.keys().find(|label| !sites.values().any(|site| site == *label)) {
        return Err(format!("no trace site has the label {label} to thin"));
    }
    let mut parsed = crate::trace::parse_site_reads(sites, reads)?;
    sites.iter().map(|(text, label)| {
        let address = text.strip_prefix("0x").and_then(|digits| u32::from_str_radix(digits, 16).ok()).ok_or_else(|| format!("invalid trace site address {text}"))?;
        if label == FAULT_SITE || label == CALL_SITE || COMMITS.iter().any(|(_, taken)| label == taken) { return Err(format!("the label {label} is taken")); }
        Ok((address, label.clone(), parsed.remove(&address).unwrap_or_default()))
    }).collect()
}

fn trace_posts(bridge: &mut Ff80, labelled: Vec<(u32, String, Vec<SiteRead>)>, thin: &Thin) -> Result<Value, String> {
    let machine = &mut bridge.machine;
    machine.traces.thinned = thin.iter().map(|(label, thinning)| (label.clone(), (*thinning, 0))).collect();
    let mut sites = std::collections::BTreeMap::new();
    for (address, label, reads) in labelled {
        for address in [address, address | DRAM as u32] {
            machine.traces.site_reads.insert(address, reads.clone());
            sites.insert(address, label.clone());
        }
    }
    for core in 0..2 {
        let table = u64::from(machine.word(SERVICE_TABLES + 4 * core)?);
        for (slot, label) in COMMITS {
            let entry = machine.word((table | DRAM) + slot)? & !(1 | DRAM as u32);
            for address in [entry, entry | DRAM as u32] {
                machine.traces.site_reads.insert(address, vec![SiteRead::Message { message: 1, offset: 4, most: MESSAGE_BYTES }]);
                sites.insert(address, label.to_owned());
            }
        }
    }
    for address in [FAULT_REACTION, FAULT_REACTION | DRAM as u32] {
        machine.traces.site_reads.insert(address, vec![SiteRead::Register { register: 13, offset: 0, bytes: 2048, indirect: false }]);
        sites.insert(address, FAULT_SITE.to_owned());
    }
    let entries: Vec<_> = sites.keys().map(|address| format!("{address:#x}")).collect();
    machine.traces.bound_registers(NonZeroUsize::new(200_000).unwrap(), RegisterCapture::General);
    machine.traces.arm(&machine.session, sites)?;
    Ok(json!(entries))
}

/// The flash's switch, high when raised: stock's scan reads it at `0xfff890d4` bit 2 (key code `0x1c`, lowered `0x9c`).
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum FlashLever { Raised, Lowered }
impl FlashLever {
    const PORT: u8 = 3;
    const PIN: u8 = 2;
}

/// IMAGE QUALITY's values in the order of its menu.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ImageQuality { Fine, Normal, FineRaw, NormalRaw, Raw }

/// A row of the shooting menu and the property its editor shows.
struct MenuRow { row: u32, property: u32 }

const SHOOT_WITHOUT_LENS: MenuRow = MenuRow { row: 20, property: 0xa3 };
const IMAGE_QUALITY: MenuRow = MenuRow { row: 4, property: 0xfa };

/// Presses `key` and gives the menu, setting and cursor that are open 300 ms later.
fn press(bridge: &mut Ff80, key: RouteKey, pulse: KeyPulse) -> Result<[u32; 3], String> {
    bridge.key(key, pulse)?;
    bridge.advance_ticks(300 * TICKS_PER_MS)?;
    let menu = bridge.machine.menu()?.ok_or("no menu is open")?;
    Ok([menu.menu_id, menu.setting_id, menu.cursor])
}

/// Moves an open editor to the entry `value` and accepts it. Gives the entry before the accepting key and what is open after it.
fn accept(bridge: &mut Ff80, pulse: KeyPulse, editor: [u32; 3], property: u32, value: u32) -> Result<[[u32; 3]; 2], String> {
    if editor[1] != property {
        return Err(format!("{editor:?} is open, not the editor of {property:#x}"));
    }
    let mut chosen = editor;
    while chosen[2] != value {
        let next = press(bridge, if chosen[2] < value { RouteKey::Down } else { RouteKey::Up }, pulse)?;
        if next[1] != property || next[2].abs_diff(value) >= chosen[2].abs_diff(value) {
            return Err(format!("the editor of {property:#x} goes from {chosen:?} to {next:?} on the way to entry {value}"));
        }
        chosen = next;
    }
    Ok([chosen, press(bridge, RouteKey::Ok, pulse)?])
}

/// Sets a row of the shooting menu to the editor's entry `value`, from live view and back to it.
fn choose(bridge: &mut Ff80, pulse: KeyPulse, item: MenuRow, value: u32) -> Result<Value, String> {
    // The owned interface opens the menu when the key is held for two seconds.
    let held = KeyPulse { hold: Hold::BoardTicks(2_300 * TICKS_PER_MS), ..pulse };
    let mut at = press(bridge, RouteKey::Ok, pulse).or_else(|_| press(bridge, RouteKey::Ok, held))?;
    for _ in 0..64 {
        if at[2] == item.row { break; }
        at = press(bridge, RouteKey::Down, pulse)?;
    }
    if at[2] != item.row {
        return Err(format!("the menu does not go to row {}", item.row));
    }
    let editor = press(bridge, RouteKey::Right, pulse)?;
    let [chosen, committed] = accept(bridge, pulse, editor, item.property, value)?;
    bridge.key(RouteKey::Back, pulse)?;
    Ok(json!({"row": at, "editor": editor, "chosen": chosen, "committed": committed}))
}

fn television(set: &str, answer: Answer) -> Result<Television, String> {
    let document: Value = serde_json::from_str(include_str!("../data/televisions.json")).map_err(|error| error.to_string())?;
    let blocks = document["sets"][set].as_str().ok_or_else(|| format!("televisions.json has no set {set}"))?;
    Ok(Television { edid: crate::ff80::decode_hex(blocks)?, answer })
}

/// The number pair of the settings header in the emulated clock chip: stock `0x6a6ddc` keeps the file number at chip
/// register 0x50, the folder number at 0x52, low byte first, and the negated sum of 0x50 to 0x5e at 0x5f.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LastPhoto { folder: u16, file: u16 }

impl LastPhoto {
    const HEADER: std::ops::Range<u64> = 0x50..0x60;

    fn put(self, document: &[u8]) -> Result<Vec<u8>, String> {
        if !(100..=999).contains(&self.folder) || self.file > 9999 {
            return Err("the last photo needs a folder of 100 to 999 and a file of 0 to 9999".into());
        }
        let mut document: Value = serde_json::from_slice(document).map_err(|error| format!("run document: {error}"))?;
        let registers = document["devices"]["nodes"].as_array_mut().into_iter().flatten()
            .find(|node| node["name"] == BACKUP_NODE)
            .and_then(|node| node["model"]["routes"].as_array_mut())
            .and_then(|routes| routes.iter_mut().map(|route| &mut route["endpoint"]["options"]).find(|options| !options["clock"].is_null()))
            .and_then(|options| options["registers"].as_array_mut())
            .ok_or("the run document has no clock chip registers")?;
        let [file, folder] = [self.file.to_le_bytes(), self.folder.to_le_bytes()];
        let mut header: std::collections::BTreeMap<u64, &mut Value> = registers.iter_mut()
            .filter_map(|row| row[0].as_u64().map(|register| (register, &mut row[1])))
            .filter(|(register, _)| Self::HEADER.contains(register)).collect();
        if header.len() != 16 {
            return Err("the run document's clock chip lacks part of the settings header".into());
        }
        for (register, byte) in Self::HEADER.zip([file[0], file[1], folder[0], folder[1]]) {
            **header.get_mut(&register).ok_or("clock chip register absent")? = json!(byte);
        }
        let sum: u64 = header.values().take(15).filter_map(|value| value.as_u64()).sum();
        **header.get_mut(&(Self::HEADER.end - 1)).ok_or("clock chip register absent")? = json!((sum as u8).wrapping_neg());
        serde_json::to_vec(&document).map_err(|error| error.to_string())
    }
}

/// The open menu as `[menu, setting, cursor]`, or null.
fn open_menu(bridge: &Ff80) -> Result<Value, String> {
    Ok(bridge.machine.menu()?.map_or(Value::Null, |menu| json!([menu.menu_id, menu.setting_id, menu.cursor])))
}

const CALL_SITE: &str = "call";
/// Board time a call waits for its site, and then for its return.
const CALL_LIMIT: u64 = 10_000 * TICKS_PER_MS;

/// Runs until a core reaches the call's site; returns that core.
fn next_call_site(machine: &mut Machine, until: u64) -> Result<usize, String> {
    let seen = machine.traces.hit_count();
    while machine.session.board.now() < until {
        let left = until - machine.session.board.now();
        let outcome = machine.run_until(machine.hold_bound(left), Some(until));
        machine.require_running()?;
        if outcome == RunOutcome::Stopped && let Some(hit) = machine.traces.hits_from(seen)?.iter().rev().find(|hit| hit.site == CALL_SITE) {
            return Ok(hit.core);
        }
    }
    Err("the call's site was not reached within 10 s".into())
}

/// Calls `entry` where a task next reaches `at`, with `at` as its return address, and gives r0. The task then goes on at `at`
/// with the registers it had. Another task that passes `at` meanwhile has another stack pointer and goes on.
fn call_guest(machine: &mut Machine, at: u32, entry: u32, arguments: &[u32]) -> Result<Value, String> {
    use fujimod_emulator_cpu::arm::{self, CORE};
    if at % 4 != 0 || entry % 4 != 0 {
        return Err("a call needs A32 addresses".into());
    }
    let sites = [at, at | DRAM as u32];
    machine.traces.add_sites(&machine.session, sites.map(|site| (site, CALL_SITE.to_owned())).into())?;
    let earlier = std::mem::replace(&mut machine.traces.stop_labels, [CALL_SITE.to_owned()].into());
    let cpsr = Register::Arm32(arm::Register::Cpsr);
    let result = (|| {
        let started = machine.session.board.now();
        let core = next_call_site(machine, started + CALL_LIMIT)?;
        let read = |machine: &Machine, register| machine.session.board.read_register(core, register);
        let saved = CORE.into_iter().chain([cpsr]).map(|register| Ok((register, read(machine, register)?))).collect::<Result<Vec<_>, String>>()?;
        let (stack, site) = (saved[13].1, saved[15].1);
        let (registers, rest) = arguments.split_at(arguments.len().min(4));
        let below = stack - (4 * rest.len() as u64).next_multiple_of(8);
        let bytes: Vec<u8> = rest.iter().flat_map(|word| word.to_le_bytes()).collect();
        machine.session.board.write_memory(core, below, &bytes)?;
        let values = registers.iter().map(|&value| u64::from(value)).zip(CORE).map(|(value, register)| (register, value));
        for (register, value) in values.chain([(CORE[13], below), (CORE[14], site), (CORE[15], u64::from(entry))]) {
            machine.session.board.write_register(core, register, value)?;
        }
        let called = machine.session.board.now();
        while next_call_site(machine, called + CALL_LIMIT).map_err(|error| format!("the called function did not return: {error}"))? != core
            || read(machine, CORE[13])? != below {}
        let answer = read(machine, CORE[0])?;
        for (register, value) in saved {
            machine.session.board.write_register(core, register, value)?;
        }
        Ok(json!({"core": core, "called_tick": called, "returned_tick": machine.session.board.now(), "r0": answer}))
    })();
    machine.traces.stop_labels = earlier;
    machine.traces.remove_sites(&machine.session, &sites.map(Guest))?;
    result
}

impl Action {
    fn perform(&self, bridge: &mut Ff80, fetches: &mut FetchCount) -> Result<Value, String> {
        const PULSE: KeyPulse = KeyPulse::ticks(100 * TICKS_PER_MS, 100 * TICKS_PER_MS);
        const DIAL_PHASE: u64 = 20 * TICKS_PER_MS;
        /// Stock takes a position after four equal readings, 10 ms at most.
        const MAIN_DIAL_HOLD: u64 = 20 * TICKS_PER_MS;
        Ok(match self {
            Self::Key(key) => { bridge.key(*key, PULSE)?; open_menu(bridge)? }
            Self::ModeDial(position) => json!(bridge.machine.set_mode_dial(*position)?.midpoint()),
            Self::Dial(turn) => {
                bridge.machine.release_dial_push(Hold::BoardTicks(100 * TICKS_PER_MS))?;
                let gpio = bridge.machine.document.gpio.0.clone();
                let (port, pins) = (bridge.machine.document.firmware.subcommand.port, bridge.machine.document.firmware.subcommand.pins);
                for (pin8, pin9) in turn.phases() {
                    bridge.machine.session.gpio(&gpio, port, pins[0], pin8)?;
                    bridge.machine.session.gpio(&gpio, port, pins[1], pin9)?;
                    bridge.advance_ticks(DIAL_PHASE)?;
                }
                open_menu(bridge)?
            }
            Self::MainDial(turn) => {
                let session = &mut bridge.machine.session;
                let mut bounds = [0; 2 * (MAIN_DIAL_POSITIONS + 1)];
                session.board.read_physical(MAIN_DIAL_BOUNDS, &mut bounds)?;
                let bounds = std::array::from_fn(|at| u16::from_le_bytes([bounds[2 * at], bounds[2 * at + 1]]));
                let mut codes = [0; 4 * (MAIN_DIAL_POSITIONS + 1).pow(2)];
                session.board.read_physical(MAIN_DIAL_CODES, &mut codes)?;
                let codes: Vec<_> = codes.chunks_exact(4).map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect();
                let adc = bridge.machine.document.adc.clone();
                let now = *session.adc_samples(&adc.0)?.get(MAIN_DIAL_CHANNEL).ok_or("ADC channel is absent")?;
                let sample = turn.sample(&bounds, &codes, now)?;
                set_adc(session, &adc, MAIN_DIAL_CHANNEL, sample)?;
                bridge.advance_ticks(MAIN_DIAL_HOLD)?;
                open_menu(bridge)?;
                json!({"from": now, "to": sample})
            }
            Self::Pad { port, pin, high } => {
                let gpio = bridge.machine.document.gpio.0.clone();
                bridge.machine.session.gpio(&gpio, *port, *pin, *high)?;
                json!("set")
            }
            Self::Flash(lever) => {
                let gpio = bridge.machine.document.gpio.0.clone();
                bridge.machine.session.gpio(&gpio, FlashLever::PORT, FlashLever::PIN, matches!(lever, FlashLever::Raised))?;
                json!("moved")
            }
            Self::DialPush => json!(format!("{:?}", bridge.machine.dial_push(PULSE)?)),
            Self::Movie(milliseconds) => {
                let (channel, pressed) = bridge.machine.document.firmware.movie_sample(&bridge.machine.session)?;
                let adc = bridge.machine.document.adc.clone();
                let released = *bridge.machine.session.adc_samples(&adc.0)?.get(channel).ok_or("ADC channel is absent")?;
                set_adc(&mut bridge.machine.session, &adc, channel, pressed)?;
                bridge.advance_ticks(milliseconds * TICKS_PER_MS)?;
                set_adc(&mut bridge.machine.session, &adc, channel, released)?;
                json!({"channel": channel, "sample": pressed})
            }
            Self::Fn => json!(format!("{:?}", bridge.machine.fn_key(PULSE)?)),
            Self::Hold(key, milliseconds) => {
                bridge.key(*key, KeyPulse::ticks(milliseconds * TICKS_PER_MS, 100 * TICKS_PER_MS))?;
                json!("held")
            }
            Self::Play => { bridge.machine.play(PULSE)?; json!("pressed") }
            Self::TracePosts => trace_posts(bridge, Vec::new(), &Thin::new())?,
            Self::Trace { sites, reads, thin } => trace_posts(bridge, labelled_sites(sites, reads, thin)?, thin)?,
            Self::ShootWithoutLens => choose(bridge, PULSE, SHOOT_WITHOUT_LENS, 0)?,
            Self::Choose { row, property, entry } => choose(bridge, PULSE, MenuRow { row: *row, property: *property }, *entry)?,
            Self::ChooseAt { key, property, entry } => {
                let editor = press(bridge, *key, PULSE)?;
                let [chosen, committed] = accept(bridge, PULSE, editor, *property, *entry)?;
                json!({"editor": editor, "chosen": chosen, "committed": committed})
            }
            Self::ImageQuality(quality) => choose(bridge, PULSE, IMAGE_QUALITY, *quality as u32)?,
            Self::TelevisionIn { set, answer } => { bridge.machine.attach_television(&television(set, *answer)?)?; json!("plugged in") }
            Self::TelevisionOut => { bridge.machine.detach_television()?; json!("taken out") }
            Self::Shutter(position) => { bridge.machine.set_shutter_position(*position)?; json!("moved") }
            Self::Attach => {
                let enumeration = bridge.enumerate().map_err(String::from)?;
                json!({"device": crate::ff80::encode_hex(&enumeration.device), "attempts": enumeration.attempts})
            }
            Self::MaskedTime { ticks, slice_ticks } => masked_time(bridge, *ticks, *slice_ticks)?,
            Self::Scene(path) => json!({"steps": Scene::follow(path, &mut bridge.machine)?}),
            Self::CountFetches => {
                if !fetches.hooks.is_empty() { return Err("fetches are counted already".into()); }
                fetches.begin(&bridge.machine)?;
                json!(fetches.window)
            }
            Self::EndFetchCount => {
                if fetches.hooks.is_empty() { return Err("no fetches are counted".into()); }
                fetches.end(&bridge.machine)?;
                json!(fetches.window - 1)
            }
            Self::UsbRead(address, count) => json!(crate::ff80::encode_hex(&bridge.service_read(*address, *count)?)),
            Self::Lens(change) => { crate::x_mount::apply(&mut bridge.machine.session, *change)?; json!("declared") }
            Self::DropInterrupts { line, count } => { bridge.machine.session.board.drop_interrupts(*line, *count); json!("declared lost") }
            Self::CardOut(pull) => { bridge.machine.pull_card(*pull)?; json!("declared") }
            Self::CardIn => { bridge.machine.return_card()?; json!("inserted") }
            Self::Call { at, entry, arguments } => call_guest(&mut bridge.machine, *at, *entry, arguments)?,
            Self::ControlRead { setup } => {
                let setup = crate::ff80::decode_hex(setup)?.try_into().map_err(|_| "a control request has eight setup bytes")?;
                bridge.control_read(setup)?.map_or(json!("refused"), |bytes| json!(crate::ff80::encode_hex(&bytes)))
            }
            Self::CableOut { cause } => { bridge.take_cable_out(*cause)?; json!("taken out") }
            Self::StickUsbChannels => {
                let usb = bridge.machine.document.usb.0.clone();
                bridge.machine.session.usb_stick_channels(&usb, true)?;
                json!("declared")
            }
            Self::UsbIn { speed } => {
                let enumeration = bridge.plug(*speed).map_err(String::from)?;
                json!({"device": crate::ff80::encode_hex(&enumeration.device), "configuration": crate::ff80::encode_hex(&enumeration.configuration), "attempts": enumeration.attempts})
            }
            Self::BulkOut { bytes } => {
                let bytes = crate::ff80::decode_hex(bytes)?;
                bridge.host_bulk_out(&bytes)?;
                json!({"sent": bytes.len()})
            }
            Self::BulkIn { most } => received(&bridge.host_bulk_in(*most)?),
            Self::BusReset { after_bulk_in } => {
                let before = if *after_bulk_in == 0 { Vec::new() } else { bridge.host_bulk_in(*after_bulk_in)? };
                bridge.bus_reset()?;
                received(&before)
            }
            Self::WriteFault(fault) => {
                let node = bridge.machine.session.node(&bridge.machine.document.sd.0)?;
                bridge.machine.session.board.device_input::<SdHost, _>(node, |host, _| { host.fail_writes(*fault); Ok(()) })?;
                json!("declared")
            }
            Self::CardSlow(slow) => {
                let node = bridge.machine.session.node(&bridge.machine.document.sd.0)?;
                bridge.machine.session.board.device_input::<SdHost, _>(node, |host, _| { host.slow_writes(slow.map(|slow| slow.write_ticks)); Ok(()) })?;
                json!("declared")
            }
            Self::PowerOff { budget_instructions } => {
                let off = bridge.power_off(*budget_instructions)?;
                json!({"switched_instructions": off.switched, "terminal_instructions": off.terminal})
            }
        })
    }
}

/// The run's end and the reads taken on the way, in ascending tick order.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeRunPlan {
    until_after_vector_ticks: u64,
    samples: Vec<Sample>,
    /// Physical `[start, bytes]` whose every access is reported, from the vector or the checkpoint on.
    #[serde(default)]
    watch: Vec<(u64, u64)>,
    /// The number pair the camera last used, in place of the run document's.
    last_photo: Option<LastPhoto>,
    /// The output directory of an earlier run on the same card image, whose changes the card starts with.
    card_from: Option<PathBuf>,
    checkpoint: Option<CheckpointAfter>,
    /// The board stays supplied after the guest releases the power hold.
    #[serde(default)]
    supply_stays: bool,
    /// A live statistics record that completes while the guest still holds an earlier one is lost; without it the run stops there.
    #[serde(default)]
    statistics_overruns_lost: bool,
}

/// Bytes from the bulk endpoint, the first 512 in full.
fn received(bytes: &[u8]) -> Value {
    json!({"bytes": bytes.len(), "sha256": sha256(bytes), "head": crate::ff80::encode_hex(&bytes[..bytes.len().min(512)])})
}

/// Keeps the machine as it is after the sample `after`, under `root`. A later run with the same inputs, emulator and samples
/// up to there starts from it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointAfter { root: PathBuf, after: String }

/// How far a run has come. A checkpoint carries it.
#[derive(Deserialize, Serialize)]
struct Progress { vector_tick: u64, samples: Vec<Value>, #[serde(skip)] fetches: FetchCount }

impl Progress {
    /// Runs to each sample's tick, takes it and performs its action.
    fn take(&mut self, bridge: &mut Ff80, samples: &[Sample], output: &Path) -> Result<(), String> {
        for sample in samples {
            self.advance(bridge, sample.after_vector_ticks)?;
            let mut reads = Vec::new();
            for range in &sample.ranges {
                let mut bytes = vec![0; range.1 as usize];
                bridge.machine.session.board.read_physical(range.0, &mut bytes)?;
                reads.push(json!({"address": format!("{:#010x}", range.0), "bytes": crate::ff80::encode_hex(&bytes)}));
            }
            let frame = match bridge.machine.frame() {
                Ok(Some(png)) => { write(&output.join(format!("{}.png", sample.label)), &png)?; json!(sha256(&png)) }
                Ok(None) => Value::Null,
                Err(error) => json!({"refused": error}),
            };
            let tick = bridge.machine.session.board.now();
            let action = sample.action.as_ref().map(|action| match action.perform(bridge, &mut self.fetches) {
                Ok(answer) => json!({"done": answer, "end_tick": bridge.machine.session.board.now()}),
                Err(error) => json!({"failed": error, "end_tick": bridge.machine.session.board.now()}),
            });
            self.samples.push(json!({"label": sample.label, "tick": tick, "reads": reads, "frame_sha256": frame, "action": action}));
        }
        Ok(())
    }

    fn advance(&self, bridge: &mut Ff80, after_vector_ticks: u64) -> Result<(), String> {
        let until = self.vector_tick + after_vector_ticks;
        while bridge.machine.session.board.now() < until {
            let now = bridge.machine.session.board.now();
            let step = if bridge.machine.card_pull_pending()? { until.min(now + TICKS_PER_MS) } else { until };
            bridge.advance_to_tick(step)?;
            bridge.machine.follow_pulled_card()?;
        }
        Ok(())
    }
}

const NATIVE_WATCH_LIMIT: usize = 200_000;

impl NativeRunPlan {
    fn read(path: &Path) -> Result<Self, String> {
        let plan: Self = serde_json::from_slice(&read(path)?).map_err(|error| format!("native run samples: {error}"))?;
        let total: u64 = plan.samples.iter().flat_map(|sample| sample.ranges.iter().map(|range| range.1)).sum();
        if plan.until_after_vector_ticks == 0 || plan.until_after_vector_ticks > NATIVE_RUN_LIMIT
            || plan.samples.windows(2).any(|pair| pair[0].after_vector_ticks > pair[1].after_vector_ticks)
            || plan.samples.last().is_some_and(|sample| sample.after_vector_ticks > plan.until_after_vector_ticks)
            || plan.samples.iter().flat_map(|sample| &sample.ranges).any(|range| range.1 == 0 || range.0.checked_add(range.1).is_none())
            || total > NATIVE_RUN_READ_LIMIT {
            return Err("native run samples are unordered, empty, past the run or over the read limit".into());
        }
        for sample in &plan.samples {
            if let Some(Action::Trace { sites, reads, thin }) = &sample.action { labelled_sites(sites, reads, thin)?; }
        }
        plan.prepared()?;
        Ok(plan)
    }

    /// The number of samples a checkpoint covers.
    fn prepared(&self) -> Result<usize, String> {
        let Some(checkpoint) = &self.checkpoint else { return Ok(0) };
        let last = self.samples.iter().position(|sample| sample.label == checkpoint.after)
            .ok_or_else(|| format!("the checkpoint names the sample {}, which the plan lacks", checkpoint.after))?;
        if self.samples[..=last].iter().any(|sample| matches!(sample.action, Some(Action::TracePosts | Action::Attach | Action::UsbRead(..) | Action::PowerOff { .. }
            | Action::DropInterrupts { .. } | Action::CardOut(..) | Action::CardIn | Action::ControlRead { .. } | Action::CableOut { .. } | Action::StickUsbChannels | Action::UsbIn { .. } | Action::BulkOut { .. } | Action::BulkIn { .. } | Action::BusReset { .. } | Action::WriteFault(..) | Action::CardSlow(..)
            | Action::Trace { .. } | Action::Scene(..) | Action::CountFetches | Action::EndFetchCount))) {
            return Err("a checkpoint holds neither a trace nor a fetch count nor the USB host nor a power-off nor a declared fault or scene".into());
        }
        Ok(last + 1)
    }
}

/// Boots the card from ROM to the mode-1 vector, or restores the plan's checkpoint, then runs to `until_after_vector_ticks`. At
/// each sample's tick it reads the sample's physical ranges, saves the frame as `LABEL.png` and performs its action. A run error
/// ends the run and is reported in `native-run.json`. The card's changes are written however the run ends.
pub fn run_native(args: &[OsString]) -> Result<(), String> {
    let [scenario, rom, dat, nand, card, length, samples, output] = args else { return Err(NATIVE_RUN_USAGE.into()); };
    let length = length.to_str().and_then(|s| s.parse::<NonZeroUsize>().ok()).filter(|n| n.get() <= 32 << 20).ok_or(NATIVE_RUN_USAGE)?;
    if std::env::var_os(crate::r4f::SUBSTITUTION_FLAG).is_some() {
        return Err("native run requires a native reset".into());
    }
    let plan = NativeRunPlan::read(Path::new(samples))?;
    let mut document = read(Path::new(scenario))?;
    if let Some(last_photo) = plan.last_photo {
        document = last_photo.put(&document)?;
    }
    let (mut inputs, identities) = load_document_inputs(document, [rom, dat, nand, card])?;
    let retained = inputs.card.as_mut().ok_or("native run requires a card")?;
    let base = retained.clone();
    let resumed = plan.card_from.as_deref().map(|directory| card_changes::resume(retained, directory)).transpose()?;
    let identity = plan.checkpoint.as_ref().map(|_| -> Result<BootIdentity, String> {
        let written: Value = serde_json::from_slice(&read(Path::new(samples))?).map_err(|error| error.to_string())?;
        let prepared = written["samples"].as_array().and_then(|samples| samples.get(..plan.prepared().ok()?)).ok_or("the plan has no samples")?;
        let procedure = json!({"native_run": 1, "ffboot_bytes": length.get(), "card_from": resumed, "samples": prepared});
        let procedure = serde_json::to_vec(&procedure).map_err(|error| error.to_string())?;
        Ok(BootIdentity::new(&inputs.document_bytes, &inputs.update, &inputs.boot_rom, &[], Some(&base.image.sha256), &procedure)
            .with_committed_nand(Some(&read(Path::new(nand))?))
            .with_emulator_binary(&read(&std::env::current_exe().map_err(|error| error.to_string())?)?))
    }).transpose()?;
    let (machine, _) = inputs.into_machine()?;
    let output = Path::new(output);
    std::fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    let mut bridge = Ff80::new(machine, RendezvousInputs::DialPushAndWriteProtect);
    let result = run_plan(&mut bridge, &plan, identity.as_ref(), length, &identities, resumed, output);
    let machine = &bridge.machine;
    let sd = machine.session.node(&machine.document.sd.0)?;
    let recorded = machine.session.board.inspect_device::<SdHost, _>(sd, |host| card_changes::record(&base.card, &base.image, host.card(), output));
    result.and(recorded.map(|_| ()))
}

#[derive(Serialize)]
struct CheckpointUse { key: CheckpointKey, lookup: CacheLookup, snapshot_sha256: String }

fn run_plan(
    bridge: &mut Ff80, plan: &NativeRunPlan, identity: Option<&BootIdentity>, length: NonZeroUsize, identities: &RomInputs,
    resumed: Option<String>, output: &Path,
) -> Result<(), String> {
    let boot = |bridge: &mut Ff80| -> Result<Progress, String> {
        let vector = observe_vector(&mut bridge.machine, length, identities, &output.join("rom-to-vector.json"))?;
        bridge.skip_trace_hits();
        Ok(Progress { vector_tick: vector.tick, samples: Vec::new(), fetches: FetchCount::default() })
    };
    let prepared = plan.prepared()?;
    let (mut progress, checkpoint) = match plan.checkpoint.as_ref().zip(identity) {
        None => (boot(bridge)?, None),
        Some((checkpoint, identity)) => {
            let receipt = post_boot(bridge, identity, &checkpoint.root, |bridge| {
                let mut progress = boot(bridge)?;
                progress.take(bridge, &plan.samples[..prepared], output)?;
                if let Some(sample) = progress.samples.iter().find(|sample| !sample["action"]["failed"].is_null()) {
                    return Err(format!("no checkpoint: the action of {} failed: {}", sample["label"], sample["action"]["failed"]));
                }
                serde_json::to_value(progress).map_err(|error| error.to_string())
            })?;
            let progress = serde_json::from_value(receipt.record.produced).map_err(|error| format!("checkpoint progress: {error}"))?;
            (progress, Some(CheckpointUse { key: receipt.key, lookup: receipt.lookup, snapshot_sha256: receipt.record.snapshot_sha256 }))
        }
    };
    let clocks = bridge.machine.session.node(crate::power_hold::CLOCKS)?;
    if plan.supply_stays {
        bridge.machine.session.board.device_input::<Clocks, _>(clocks, |clocks, _| { clocks.keep_supply(); Ok(()) })?;
    }
    let statistics = bridge.machine.session.node("statistics")?;
    if plan.statistics_overruns_lost {
        bridge.machine.session.board.device_input::<Block18000, _>(statistics, |block, _| { block.drop_overruns(); Ok(()) })?;
    }
    let mut watch = if plan.watch.is_empty() { None } else {
        let ranges = plan.watch.iter().map(|&(start, bytes)| WatchRange { start, end: start + bytes, kinds: WatchKinds::ALL }).collect();
        let maps = crate::run::memory_maps(&bridge.machine.document)?;
        Some(bridge.machine.session.board.memory_watch_begin_classified(ranges, NATIVE_WATCH_LIMIT, maps, ViewPolicy::Observe)?)
    };
    let failure = progress.take(bridge, &plan.samples[prepared..], output)
        .and_then(|()| progress.advance(bridge, plan.until_after_vector_ticks)).err();
    let posts: Vec<_> = bridge.machine.traces.hits.iter().filter(|hit| hit.site == FAULT_SITE || COMMITS.iter().any(|(_, label)| hit.site == *label))
        .map(|hit| json!([hit.tick, hit.core, hit.site, hit.registers.get("r0"), hit.lr, hit.task, hit.stack_memory])).collect();
    let labels: std::collections::BTreeSet<_> = plan.samples.iter().filter_map(|sample| match &sample.action {
        Some(Action::Trace { sites, .. }) => Some(sites.values()),
        _ => None,
    }).flatten().collect();
    let sites: Vec<_> = bridge.machine.traces.hits.iter().filter(|hit| labels.contains(&hit.site))
        .map(|hit| json!([hit.tick, hit.core, hit.site, hit.registers.get("r0"), hit.registers.get("r1"), hit.memory, hit.stack_memory,
            hit.registers.get("r2"), hit.registers.get("r3"), hit.sp, hit.lr])).collect();
    progress.fetches.end(&bridge.machine)?;
    if !progress.fetches.rows.is_empty() {
        write(&output.join("fetch-counts.json"), &serde_json::to_vec(&progress.fetches.rows).map_err(|error| error.to_string())?)?;
    }
    let watched = match &mut watch {
        None => Value::Null,
        Some(watch) => {
            bridge.machine.session.board.memory_watch_end(watch)?;
            let records = watch.records.borrow();
            json!({"rows": records.rows_since(0)?, "violation": records.violation()})
        }
    };
    let machine = &bridge.machine;
    let pcs: Vec<_> = (0..2).map(|core| machine.session.board.read_register(core, Register::Pc).ok()).collect();
    let usb_connected = machine.session.usb_status(&machine.document.usb.0).ok().and_then(|status| status["connected"].as_bool());
    let mut report = json!({"schema": 1, "inputs": identities, "vector_tick": progress.vector_tick, "end_tick": machine.session.board.now(),
        "instructions": machine.instructions(), "reached_end": failure.is_none(), "run_error": failure,
        "posts": posts, "sites": sites, "watched": watched, "second_filter_scenario": crate::second_filter::receipt(&machine.session)?,
        "face_search": crate::face_search::receipt(&machine.session)?, "image_turns": crate::image_turn::receipt(&machine.session)?,
        "last_photo": plan.last_photo, "card_from_sha256": resumed, "checkpoint": checkpoint,
        "guest_failure": machine.failure, "core_pcs": pcs, "usb_connected": usb_connected, "samples": progress.samples,
        "lost_interrupts": machine.session.board.lost_interrupts(),
        "supply_ends": machine.session.board.inspect_device::<Clocks, _>(clocks, |clocks| Ok(clocks.supply_ends().to_vec()))?,
        "scene_start": live_statistics(machine)?.course_start(),
        "lost_statistics": machine.session.board.inspect_device::<Block18000, _>(statistics, |block| Ok(block.dropped_records().to_vec()))?,
        "interrupts": crate::machine::interrupt_nesting(machine)?,
        "retired": machine.retired.receipt()});
    if let Some(lens) = crate::x_mount::receipt(&machine.session)? { report["x_mount_lens"] = lens; }
    write(&output.join("native-run.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    let refused = failed_actions(&plan.samples, &progress.samples);
    match failure {
        Some(error) => Err(error),
        None if refused.is_empty() => Ok(()),
        None => Err(format!("the run reached its end, but actions failed: {}", refused.join("; "))),
    }
}

/// The failed actions of the samples taken so far, without those that may fail.
fn failed_actions(plan: &[Sample], taken: &[Value]) -> Vec<String> {
    plan.iter().zip(taken).filter(|(sample, _)| !sample.may_fail)
        .filter_map(|(sample, taken)| Some(format!("{}: {}", sample.label, taken["action"]["failed"].as_str()?))).collect()
}

pub fn run_substituted_vector(args: &[OsString]) -> Result<(), String> {
    let [scenario, rom, dat, nand, card, image, receipt] = args else {
        return Err("observe-substituted-vector RUN ROM DAT COMMITTED_NAND CARD FFBOOT RECEIPT".into());
    };
    let (inputs, identities) = load_inputs([scenario, rom, dat, nand, card])?;
    let image = RamImage::read(Path::new(image))?;
    let (mut machine, _) = inputs.into_machine()?;
    let substitution = Substitution::begin(&mut machine, &image)?;
    let handoff = machine.traces.hits.last().cloned().ok_or("substituted handoff hit absent")?;
    let vector = vector_edge(&mut machine)?;
    let nand = machine.session.board.transaction_watch_end()?;
    let connected = machine.session.usb_status(&machine.document.usb.0)?["connected"].as_bool();
    let ffboot_sha256 = digest(&machine, 0, image.bytes().len())?;
    let report = json!({"inputs":identities,"handoff":handoff,"substitution":substitution.swap(),
        "vector":vector,"tick":machine.session.board.now(),"instructions":machine.instructions(),
        "core0_pc":machine.session.board.read_register(0, Register::Pc)?,"ffboot_sha256":ffboot_sha256,
        "guest_failure":machine.failure,"usb_connected":connected,"nand_transactions":nand.transactions,
        "nand_rows_omitted":nand.omitted});
    write(Path::new(receipt), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    if vector && machine.failure.is_none() && connected == Some(false)
        && ffboot_sha256 == image.sha256() && nand.transactions.is_empty() && nand.omitted == 0 {
        Ok(())
    } else {
        Err("substituted comparison did not end at the detached vector".into())
    }
}

pub fn load_inputs([scenario, rom, dat, nand, card]: [&OsStr; 5]) -> Result<(Inputs, RomInputs), String> {
    load_document_inputs(read(Path::new(scenario))?, [rom, dat, nand, card])
}

fn load_document_inputs(document_bytes: Vec<u8>, [rom, dat, nand, card]: [&OsStr; 4]) -> Result<(Inputs, RomInputs), String> {
    let retained = load_card(&document_bytes, Path::new(card), Backing::Sparse)?;
    let boot_rom = read(Path::new(rom))?;
    let update = read(Path::new(dat))?;
    let nand_bytes = read(Path::new(nand))?;
    let inputs = Inputs { document_bytes, update, boot_rom, nand: BootSource::FullCommitted(CommittedImage::parse(&nand_bytes)?), card: Some(retained) };
    let identities = RomInputs::new(&inputs, &nand_bytes)?;
    Ok((inputs, identities))
}

fn vector_edge(machine: &mut Machine) -> Result<bool, String> {
    machine.traces.add_sites(&machine.session, [(0, "vector".into())].into())?;
    machine.traces.stop_labels = ["vector".into()].into();
    Ok(machine.run(4) == RunOutcome::Stopped
        && machine.traces.hits.last().is_some_and(|hit| hit.site == "vector" && hit.core == 0))
}

pub fn observe_vector(machine: &mut Machine, length: NonZeroUsize, identities: &RomInputs, receipt: &Path) -> Result<ModeOneVector, String> {
    if machine.instructions() != 0 || length.get() > 32 << 20 {
        return Err("native SD observation requires fresh reset and at most 32 MiB of FFBOOT".into());
    }
    let padded_end = length.get().next_multiple_of(SECTOR_BYTES as usize);
    let sector_base = (padded_end - SECTOR_BYTES as usize) as u64;
    let dma = WatchRange { start: 0, end: padded_end as u64, kinds: WatchKinds::MODEL_BUS_WRITE };
    let final_sector = WatchRange { start: sector_base, end: padded_end as u64, kinds: WatchKinds::WRITES };
    let mut write_watch = machine.session.board.memory_watch_begin_classified(
        vec![dma, final_sector], 70_000, crate::run::memory_maps(&machine.document)?, ViewPolicy::Observe,
    )?;
    let sites = SITES.into_iter().flat_map(|(addr, label)| [addr, addr | 0x8000_0000].map(|pc| (pc, label.into()))).collect();
    machine.traces.bound_registers(NonZeroUsize::new(20_000).unwrap(), RegisterCapture::General);
    machine.traces.site_reads = [(0x8a0, [FFSYS, 1024]), (0x22a8, [0, 0x4000])].into_iter()
        .flat_map(|(addr, read)| [addr, addr | 0x8000_0000].map(|pc| (pc, vec![SiteRead::Absolute(read)]))).collect();
    machine.traces.arm_primary(&machine.session, sites)?;
    machine.traces.stop_labels.insert("handoff".into());
    machine.session.board.transaction_watch_begin(vec![(SD, SD + 16), (HOLD.0, HOLD.0 + 4), (REMAP, REMAP + 4)], 400_000)?;
    let outcome = machine.run_until(machine.hold_bound(LIMIT_TICKS), Some(LIMIT_TICKS));
    let handoff = machine.traces.hits.last().filter(|hit| hit.site == "handoff" && hit.core == 0);
    let reached = outcome == RunOutcome::Stopped && handoff.is_some() && machine.failure.is_none();
    let handoff = handoff.cloned();
    let mut vector = false;
    if reached {
        machine.traces.remove_sites(&machine.session, &[Guest(ROM_HANDOFF), Guest(ROM_HANDOFF & 0x7fff_ffff)])?;
        vector = vector_edge(machine)?;
    }
    let batch = machine.session.board.transaction_watch_end()?;
    machine.session.board.memory_watch_end(&mut write_watch)?;
    let write_watch = write_watch.records.borrow();
    let writes = write_watch.rows_since(0)?;
    let final_sector_writes: Vec<_> = writes.iter().filter(|row| row["physical"].as_u64().zip(row["size"].as_u64())
        .is_some_and(|(address, bytes)| address < final_sector.end && address.saturating_add(bytes) > final_sector.start)).collect();
    let access_rows = batch.transactions.iter().filter(|row| !row.accepted || row.address == HOLD.0 || row.address == REMAP);
    let transfers = transfers(&batch.transactions, &machine.traces.hits, writes);
    let file_read = file_read(&machine.traces.hits);
    let mode_one_vector = vector && machine.traces.hits.iter().any(|hit| hit.site == "mode-1" && hit.core == 0);
    let payload = if mode_one_vector {
        Some([digest(machine, DRAM, length.get())?, digest(machine, 0, length.get())?])
    } else { None };
    let tail_len = padded_end - length.get();
    let tail_sha256 = if mode_one_vector { Some(digest(machine, length.get() as u64, tail_len)?) } else { None };
    let ffsys = site_digest(machine, "ffsys-loaded")?;
    let rom_before_remap = site_digest(machine, "rom-before-remap")?;
    let checkpoints: Vec<_> = machine.traces.hits.iter().filter(|hit| !matches!(hit.site.as_str(), "pio-return" | "ffboot-chunk"))
        .map(|hit| json!({"site":hit.site, "address":hit.address, "core":hit.core, "registers":hit.registers, "tick":hit.tick,
            "instructions":hit.instructions, "cpsr":hit.cpsr})).collect();
    let sd = machine.session.node(&machine.document.sd.0)?;
    let held = HoldState::read(machine)?;
    let rom_after = digest(machine, ROM, 0x4000)?;
    let valid = mode_one_vector && machine.failure.is_none() && batch.omitted == 0
        && transfers.as_ref().is_ok_and(|reads| reads.without_successful_return.is_empty())
        && write_watch.violation().is_none() && held.held && held.power_off_due.is_none()
        && file_read.as_ref().is_ok_and(|read| read.bytes == length.get() as u64)
        && rom_before_remap.as_deref() == Some(identities.rom.as_str()) && rom_after == identities.rom;
    let report = json!({"schema":1, "inputs":identities, "vector":vector, "handoff":handoff, "instructions":machine.instructions(), "board_ticks":machine.session.board.now(),
        "failure":machine.failure, "core0_pc":machine.session.board.read_register(0, Register::Pc).ok(), "checkpoints":checkpoints,
        "ffsys_sha256":ffsys, "hold":held, "ffboot_bytes":length.get(), "ffboot_high_then_low_sha256":payload,
        "ffboot_file_read":file_read, "ffboot_sector_tail":{"bytes":tail_len, "sha256":tail_sha256,
            "watch":{"records":final_sector_writes, "violation":write_watch.violation()}},
        "rom_low_sha256_before_remap":rom_before_remap,
        "rom_sha256_after":rom_after, "bus_accesses":access_rows.collect::<Vec<_>>(), "bus_rows_omitted":batch.omitted,
        "sd_host":machine.session.board.device_save(sd)?, "transfers":transfers});
    write(receipt, &serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?)?;
    if !valid {
        return Err(machine.failure.clone().unwrap_or_else(|| "ROM observation did not reach an unambiguous mode-1 vector".into()));
    }
    let edge = ModeOneVector { tick: machine.session.board.now(), ffboot_sha256: payload.ok_or("vector payload is absent")?,
        ffsys_sha256: ffsys.ok_or("vector FFSYS is absent")?, sector_suffix_sha256: tail_sha256.ok_or("vector sector suffix is absent")? };
    machine.traces.disarm(&machine.session)?;
    machine.traces.stop_labels.clear();
    machine.traces.site_reads.clear();
    machine.traces.hits.clear();
    Ok(edge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::companion_backup;
    use crate::run::{RunDocument, ValidatedUpdate, open};

    const DOCUMENT: &[u8] = include_bytes!("../data/xm1-150.json");

    fn word(planes: &[u8], at: usize) -> u32 { u32::from_le_bytes(planes[4 * at..4 * at + 4].try_into().unwrap()) }

    #[test]
    fn a_scene_ramps_between_its_steps_and_scales_each_plane_by_the_level() {
        let scene = |steps: Value| serde_json::from_value::<Scene>(json!({"level_zero": [1000, 3000, 2000, 3000], "steps": steps})).unwrap();
        let course = scene(json!([{"frame": 0, "level": -100}, {"frame": 4, "level": -100, "until_frame": 8, "to": 100}, {"frame": 9, "level": 0}]));
        let planes = course.planes().unwrap();
        let red: Vec<_> = planes.iter().map(|(&frame, planes)| (frame, word(planes, 0))).collect();
        assert_eq!(red, [(0, 500), (4, 500), (5, 707), (6, 1000), (7, 1414), (8, 2000), (9, 1000)]);
        assert_eq!(planes[&0].len(), 3 * 1024);
        assert_eq!([0, 255, 256, 512].map(|at| word(&planes[&0], at)), [500, 500, 1500, 1000]);
        for refused in [json!([]), json!([{"frame": 0, "level": 281}]), json!([{"frame": 3, "level": 0, "until_frame": 3, "to": 1}]),
            json!([{"frame": 3, "level": 0, "to": 1}]), json!([{"frame": 0, "level": 0, "until_frame": 9, "to": 1}, {"frame": 5, "level": 0}])] {
            assert!(scene(refused.clone()).planes().is_err(), "{refused}");
        }
    }

    #[test]
    fn the_main_dial_goes_one_position_on_and_over_the_end() {
        let bounds: [u16; 17] = std::array::from_fn(|at| 20 + 60 * at as u16);
        let mut codes = vec![0; 17 * 17];
        for old in 1..=16 {
            codes[(old % 16 + 1) * 17 + old] = 0x1e;
            codes[((old + 14) % 16 + 1) * 17 + old] = 0x1d;
        }
        let turn = |turn: MainDialTurn, now| turn.sample(&bounds, &codes, now);
        assert_eq!([turn(MainDialTurn::Down, 50), turn(MainDialTurn::Down, 980), turn(MainDialTurn::Up, 110), turn(MainDialTurn::Up, 50)],
            [Ok(110), Ok(50), Ok(50), Ok(950)]);
        assert!(turn(MainDialTurn::Up, 10).is_err() && turn(MainDialTurn::Up, 981).is_err());
        assert!(MainDialTurn::Up.sample(&[0; 17], &codes, 50).is_err());
    }

    #[test]
    fn a_failed_action_fails_the_run_unless_its_sample_allows_it() {
        let plan: Vec<Sample> = serde_json::from_value(json!([
            {"label": "live", "after_vector_ticks": 1, "ranges": [], "action": null},
            {"label": "wheel", "after_vector_ticks": 2, "ranges": [], "action": {"dial": "left"}},
            {"label": "read", "after_vector_ticks": 3, "ranges": [], "action": "attach", "may_fail": true},
        ])).unwrap();
        let taken = |wheel: Value| [json!({"action": null}), json!({"action": wheel}), json!({"action": {"failed": "no host", "end_tick": 9}})];
        assert_eq!(failed_actions(&plan, &taken(json!({"done": "turned", "end_tick": 5}))), [""; 0]);
        assert_eq!(failed_actions(&plan, &taken(json!({"failed": "no pad", "end_tick": 5}))), ["wheel: no pad"]);
    }

    #[test]
    fn an_area_of_a_scene_has_its_own_levels_from_its_first_step_on() {
        let scene = |cells: Value, from: u64| serde_json::from_value::<Scene>(json!({"level_zero": [1000, 3000, 2000, 3000],
            "steps": [{"frame": 1, "level": -100}, {"frame": 5, "level": 0}],
            "areas": [{"cells": cells, "steps": [{"frame": from, "level": 100}]}]})).unwrap();
        let planes = scene(json!([6, 7, 4, 2]), 3).planes().unwrap();
        assert_eq!(planes.keys().copied().collect::<Vec<_>>(), [1, 3, 5]);
        let bright = |frame: u64, sum: u32| (0..256).filter(|&at| word(&planes[&frame], at) == sum).collect::<Vec<_>>();
        assert_eq!(bright(1, 500).len(), 256);
        let middle = [103, 104, 119, 120, 135, 136, 151, 152];
        assert_eq!((bright(3, 2000), bright(3, 500).len()), (middle.into(), 248));
        assert_eq!((bright(5, 2000), bright(5, 1000).len()), (middle.into(), 248));
        for (cells, from) in [(json!([13, 0, 4, 1]), 1), (json!([0, 0, 0, 1]), 1), (json!([0, 16, 1, 1]), 1), (json!([0, 0, 1, 1]), 0)] {
            assert!(scene(cells.clone(), from).planes().is_err(), "{cells}");
        }
    }

    #[test]
    fn the_last_photo_lands_in_the_settings_header_with_its_checksum() {
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let registers = |bytes: &[u8]| {
            let document = RunDocument::parse(bytes).unwrap();
            let update = ValidatedUpdate(vec![0xff; document.update_flash_offset + 2048]);
            let session = open(&document, &update, &vec![0; document.boot_rom.bytes]).unwrap();
            companion_backup(&Machine::new(document, session).unwrap()).unwrap().registers.into_iter().collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = registers(DOCUMENT);
        let after = registers(&LastPhoto { folder: 963, file: 3327 }.put(DOCUMENT).unwrap());
        assert_eq!((0x50..0x54).map(|register| after[&register]).collect::<Vec<_>>(), [0xff, 0x0c, 0xc3, 0x03]);
        assert_eq!((0x50..0x60).map(|register| u32::from(after[&register])).sum::<u32>() % 256, 0);
        let others = |registers: &std::collections::BTreeMap<usize, u8>| registers.iter()
            .filter(|(register, _)| !matches!(register, 0x50..=0x53 | 0x5f)).map(|(&register, &value)| (register, value)).collect::<Vec<_>>();
        assert_eq!(others(&before), others(&after));
        assert!(LastPhoto { folder: 99, file: 1 }.put(DOCUMENT).is_err());
    }

    #[test]
    fn a_call_returns_to_its_task_which_goes_on_with_its_own_registers() {
        // The task counts in r5; the function adds its first and fifth argument and spoils r1 to r3, r12 and the flags.
        let task = [0xe3a0_5000u32, 0xe3a0_0007, 0xe285_5001, 0xeaff_fffd];
        let function = [0xe59d_1000u32, 0xe090_0001, 0xe3e0_2000, 0xe1a0_3002, 0xe1a0_c002, 0xe12f_ff1e];
        let mut machine = crate::machine::tests::machine_with_code(&[&task[..], &function].concat());
        let base = machine.session.board.read_register(0, Register::Pc).unwrap() as u32;
        let stack = 0x0020_0000;
        machine.session.board.write_register(0, fujimod_emulator_cpu::arm::CORE[13], stack).unwrap();
        machine.run(3);
        let answer = call_guest(&mut machine, base + 8, base + 16, &[40, 0, 0, 0, 2]).unwrap();
        assert_eq!(answer["r0"], 42);
        let register = |machine: &Machine, index: usize| machine.session.board.read_register(0, fujimod_emulator_cpu::arm::CORE[index]).unwrap();
        assert_eq!([0, 1, 2, 3, 12, 13].map(|index| register(&machine, index)), [7, 0, 0, 0, 0, stack]);
        let counted = register(&machine, 5);
        machine.run(20);
        assert_eq!(register(&machine, 5), counted + 10);
        machine.require_running().unwrap();
    }

    #[test]
    fn a_plan_names_its_televisions_and_picture_qualities() {
        let plan = |action: Value| serde_json::from_value::<Sample>(
            json!({"label": "live", "after_vector_ticks": 1, "ranges": [], "action": action}));
        for action in [json!({"television-in": {"set": "interlaced-60"}}), json!("television-out"), json!({"image-quality": "fine-raw"}),
            json!({"drop-interrupts": {"line": 111, "count": 3}}), json!({"card-out": {"after-writes": 2}}), json!({"card-out": {"at-write-in": [2049, 8]}}), json!("card-in"),
            json!({"call": {"at": 4096, "entry": 8192, "arguments": [1]}}), json!({"control-read": {"setup": "c049000000100010"}}), json!({"cable-out": {"cause": true}}), json!("stick-usb-channels"),
            json!({"usb-in": {"speed": "high"}}), json!({"bulk-out": {"bytes": "0c00"}}), json!({"bulk-in": {"most": 512}}), json!({"bus-reset": {"after_bulk_in": 512}}), json!({"bus-reset": {}})] {
            assert!(plan(action).is_ok());
        }
        assert!(plan(json!({"image-quality": "best"})).is_err());
        assert!(television("interlaced-60", Answer::default()).is_ok());
        assert!(television("none", Answer::default()).is_err());
    }
}
