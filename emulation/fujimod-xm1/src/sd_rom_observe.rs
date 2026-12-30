use crate::bridge::{BootSource, Inputs, load_card, read, sha256, write};
use crate::ff80::{Ff80, RendezvousInputs};
use crate::guest::{DialTurn, ModeDialPosition, PhysicalShutterPosition, RouteKey};
use crate::machine::{KeyPulse, Machine, RunOutcome, TICKS_PER_MS};
use crate::nand_image::CommittedImage;
use crate::native_sd_application::{Gate, JournalPlan};
use crate::power_hold::{HOLD, HoldState};
use crate::provenance::Guest;
use crate::sd_host::{Backing, DmaAddress, MediaImage};
use crate::sd_ram_image::{ROM_HANDOFF, RamImage, Substitution};
use crate::trace::{Hit, RegisterCapture, SiteRead};
use fujimod_emulator::board::bus::Transaction;
use fujimod_emulator::board::observation::{ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator_cpu::Register;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{ffi::{OsStr, OsString}, num::{NonZeroU64, NonZeroUsize}, path::Path};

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
/// Ticks after the vector one native run may last, 60 s of board time.
const NATIVE_RUN_LIMIT: u64 = 60_000 * TICKS_PER_MS;
const NATIVE_RUN_READ_LIMIT: u64 = 1 << 20;

/// One physical read: address and byte count.
#[derive(Deserialize)]
struct SampleRange(u64, u64);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample { label: String, after_vector_ticks: u64, ranges: Vec<SampleRange>, action: Option<Action> }

/// What a native run does once its sample is taken. An action that fails is reported beside its sample.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Action {
    Key(RouteKey),
    Play,
    /// Turns the mode dial.
    ModeDial(ModeDialPosition),
    /// Turns the sub-command dial by one step.
    Dial(DialTurn),
    DialPush,
    Fn,
    /// Moves the shutter button; a finger passes `half` on the way to `full`.
    Shutter(PhysicalShutterPosition),
    /// From here on records every message either kernel commits to a queue, whole, and every fault reaction of task 43 with
    /// its stack.
    TracePosts,
    /// `trace-posts`, and each entry of `sites` (address to label) with the memory `reads` names for its address. `thin`
    /// limits the reads of the labels it names.
    Trace { sites: Labels, reads: Reads, #[serde(default)] thin: Thin },
    /// Turns SHOOT WITHOUT LENS on through the shooting menu, from live view and back to it.
    ShootWithoutLens,
    /// Attaches the USB cable and enumerates.
    Attach,
    /// Reads RAM through the FF80 service.
    UsbRead(u32, u32),
    PowerOff { budget_instructions: u64 },
    /// Runs `ticks` in slices and lists the stretches of slices that each ended with IRQ masked, per core.
    MaskedTime { ticks: u64, slice_ticks: NonZeroU64 },
}

type Labels = std::collections::BTreeMap<String, String>;
type Reads = std::collections::BTreeMap<String, Vec<SiteRead>>;
type Thin = std::collections::BTreeMap<String, crate::trace::Thinning>;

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

/// A message's header and the largest payload the kernels' queues take, `0xf0` bytes.
const MESSAGE_BYTES: usize = 8 + 0xf0;

/// The reads of each labelled site by its address. A site without reads, or with the label of a message or a fault, is
/// refused.
fn labelled_sites(sites: &Labels, reads: &Reads) -> Result<Vec<(u32, String, Vec<SiteRead>)>, String> {
    let mut parsed = crate::trace::parse_site_reads(sites, reads)?;
    sites.iter().map(|(text, label)| {
        let address = text.strip_prefix("0x").and_then(|digits| u32::from_str_radix(digits, 16).ok()).ok_or_else(|| format!("invalid trace site address {text}"))?;
        if label == FAULT_SITE || COMMITS.iter().any(|(_, taken)| label == taken) { return Err(format!("the label {label} is taken")); }
        Ok((address, label.clone(), parsed.remove(&address).ok_or_else(|| format!("trace site {text} has no reads"))?))
    }).collect()
}

fn checked_thinning(sites: &Labels, thin: &Thin) -> Result<(), String> {
    match thin.keys().find(|label| !sites.values().any(|site| site == *label)) {
        Some(label) => Err(format!("no trace site has the label {label} to thin")),
        None => Ok(()),
    }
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

fn shoot_without_lens(bridge: &mut Ff80, pulse: KeyPulse) -> Result<Value, String> {
    const ROW: u32 = 20;
    const SETTING: u32 = 0xa3;
    const ON: u32 = 0;
    let mut press = |key| -> Result<[u32; 3], String> {
        bridge.key(key, pulse)?;
        bridge.advance_ticks(300 * TICKS_PER_MS)?;
        let menu = bridge.machine.menu()?.ok_or("no menu is open")?;
        Ok([menu.menu_id, menu.setting_id, menu.cursor])
    };
    let mut at = press(RouteKey::Ok)?;
    for _ in 0..64 {
        if at[2] == ROW { break; }
        at = press(RouteKey::Down)?;
    }
    let editor = press(RouteKey::Right)?;
    let on = press(RouteKey::Up)?;
    if editor[1] != SETTING || on[1..] != [SETTING, ON] { return Err(format!("the menu shows {at:?}, {editor:?}, {on:?}, not SHOOT WITHOUT LENS")); }
    let committed = press(RouteKey::Ok)?;
    bridge.key(RouteKey::Back, pulse)?;
    Ok(json!({"row": at, "editor": editor, "on": on, "committed": committed}))
}

/// The open menu as `[menu, setting, cursor]`, or null.
fn open_menu(bridge: &Ff80) -> Result<Value, String> {
    Ok(bridge.machine.menu()?.map_or(Value::Null, |menu| json!([menu.menu_id, menu.setting_id, menu.cursor])))
}

impl Action {
    fn perform(&self, bridge: &mut Ff80) -> Result<Value, String> {
        const PULSE: KeyPulse = KeyPulse::ticks(100 * TICKS_PER_MS, 100 * TICKS_PER_MS);
        /// As the RAM-push bridge turns the dial.
        const DIAL_PULSE: KeyPulse = KeyPulse::ticks(180 * TICKS_PER_MS, 50 * TICKS_PER_MS);
        Ok(match self {
            Self::Key(key) => { bridge.key(*key, PULSE)?; open_menu(bridge)? }
            Self::ModeDial(position) => json!(bridge.machine.set_mode_dial(*position)?.midpoint()),
            Self::Dial(turn) => { bridge.machine.turn_dial(*turn, DIAL_PULSE)?; open_menu(bridge)? }
            Self::DialPush => json!(format!("{:?}", bridge.machine.dial_push(PULSE)?)),
            Self::Fn => json!(format!("{:?}", bridge.machine.fn_key(PULSE)?)),
            Self::Play => { bridge.machine.play(PULSE)?; json!("pressed") }
            Self::TracePosts => trace_posts(bridge, Vec::new(), &Thin::new())?,
            Self::Trace { sites, reads, thin } => trace_posts(bridge, labelled_sites(sites, reads)?, thin)?,
            Self::ShootWithoutLens => shoot_without_lens(bridge, PULSE)?,
            Self::Shutter(position) => { bridge.machine.set_shutter_position(*position)?; json!("moved") }
            Self::Attach => {
                let enumeration = bridge.enumerate().map_err(String::from)?;
                json!({"device": crate::ff80::encode_hex(&enumeration.device), "attempts": enumeration.attempts})
            }
            Self::MaskedTime { ticks, slice_ticks } => masked_time(bridge, *ticks, *slice_ticks)?,
            Self::UsbRead(address, count) => json!(crate::ff80::encode_hex(&bridge.service_read(*address, *count)?)),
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
    /// Physical `[start, bytes]` whose every access is reported, from the vector on.
    #[serde(default)]
    watch: Vec<(u64, u64)>,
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
            if let Some(Action::Trace { sites, reads, thin }) = &sample.action {
                labelled_sites(sites, reads)?;
                checked_thinning(sites, thin)?;
            }
        }
        Ok(plan)
    }
}

/// Boots the card from ROM to the mode-1 vector, releases Fn and the sub-command dial, then runs to `until_after_vector_ticks`. At each sample's tick it reads the
/// sample's physical ranges, saves the frame as `LABEL.png` and performs its action. A run error ends the run and is reported in `native-run.json`.
pub fn run_native(args: &[OsString]) -> Result<(), String> {
    let [scenario, rom, dat, nand, card, length, samples, output] = args else { return Err(NATIVE_RUN_USAGE.into()); };
    let length = length.to_str().and_then(|s| s.parse::<NonZeroUsize>().ok()).filter(|n| n.get() <= 32 << 20).ok_or(NATIVE_RUN_USAGE)?;
    if std::env::var_os(crate::r4f::SUBSTITUTION_FLAG).is_some() {
        return Err("native run requires a native reset".into());
    }
    let plan = NativeRunPlan::read(Path::new(samples))?;
    let (inputs, identities) = load_inputs([scenario, rom, dat, nand, card])?;
    let (mut machine, _) = inputs.into_machine()?;
    let output = Path::new(output);
    std::fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    let vector = observe_vector(&mut machine, length, &identities, &output.join("rom-to-vector.json"))?;
    machine.release_boot_keys()?;
    let mut watch = if plan.watch.is_empty() { None } else {
        let ranges = plan.watch.iter().map(|&(start, bytes)| WatchRange { start, end: start + bytes, kinds: WatchKinds::ALL }).collect();
        Some(machine.session.board.memory_watch_begin_classified(ranges, NATIVE_WATCH_LIMIT, crate::run::memory_maps(&machine.document)?, ViewPolicy::Observe)?)
    };
    let mut bridge = Ff80::new(machine, RendezvousInputs::DialPushAndWriteProtect);
    let advance = |bridge: &mut Ff80, until: u64| -> Result<(), String> {
        while bridge.machine.session.board.now() < until {
            bridge.advance_to_tick(until)?;
        }
        Ok(())
    };
    let mut taken = Vec::new();
    let mut failure = None;
    for sample in &plan.samples {
        if let Err(error) = advance(&mut bridge, vector.tick + sample.after_vector_ticks) {
            failure = Some(error);
            break;
        }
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
        let action = sample.action.as_ref().map(|action| match action.perform(&mut bridge) {
            Ok(answer) => json!({"done": answer, "end_tick": bridge.machine.session.board.now()}),
            Err(error) => json!({"failed": error, "end_tick": bridge.machine.session.board.now()}),
        });
        taken.push(json!({"label": sample.label, "tick": tick, "reads": reads, "frame_sha256": frame, "action": action}));
    }
    if failure.is_none() {
        failure = advance(&mut bridge, vector.tick + plan.until_after_vector_ticks).err();
    }
    let posts: Vec<_> = bridge.machine.traces.hits.iter().filter(|hit| hit.site == FAULT_SITE || COMMITS.iter().any(|(_, label)| hit.site == *label))
        .map(|hit| json!([hit.tick, hit.core, hit.site, hit.registers.get("r0"), hit.lr, hit.task, hit.stack_memory])).collect();
    let labels: std::collections::BTreeSet<_> = plan.samples.iter().filter_map(|sample| match &sample.action {
        Some(Action::Trace { sites, .. }) => Some(sites.values()),
        _ => None,
    }).flatten().collect();
    let sites: Vec<_> = bridge.machine.traces.hits.iter().filter(|hit| labels.contains(&hit.site))
        .map(|hit| json!([hit.tick, hit.core, hit.site, hit.registers.get("r0"), hit.registers.get("r1"), hit.memory, hit.stack_memory])).collect();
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
    let report = json!({"schema": 1, "inputs": identities, "vector_tick": vector.tick, "end_tick": machine.session.board.now(),
        "instructions": machine.instructions(), "reached_end": failure.is_none(), "run_error": failure,
        "posts": posts, "sites": sites, "watched": watched,
        "guest_failure": machine.failure, "core_pcs": pcs, "usb_connected": usb_connected, "samples": taken,
        "retired": machine.retired.receipt()});
    write(&output.join("native-run.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    match failure {
        None => Ok(()),
        Some(error) => Err(error),
    }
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
    let document_bytes = read(Path::new(scenario))?;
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
