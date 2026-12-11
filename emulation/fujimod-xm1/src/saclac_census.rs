//! Stock-only census of task 43 (saclac): instruction points at the task entry,
//! the queue-43 producer, the dispatcher and the 37 row functions, and a
//! classified fetch watch over each machine's action range. One scenario per run.
//!
//! The site file declares every address and range; no stock address appears here.

use fujimod_emulator::board::factory::MemoryMap;
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use fujimod_xm1::bridge::{read, sha256, write};
use fujimod_xm1::checkpoint::{BootIdentity, PostBootReceipt, SHARED_STORE, post_boot};
use fujimod_xm1::trace::{Hit, SiteRead, TaskCapture};
use fujimod_xm1::guest::{GpioKey, ModeDialPosition, RouteKey, ShutterStage};
use fujimod_xm1::machine::{Hold, KeyPulse, MENU_PULSE, Machine, RunOutcome, SCANNED_HOLD_TICKS, TICKS_PER_MS, key_pulse};
use fujimod_xm1::nand_image::CommittedImage;
use fujimod_xm1::run::{self, RunDocument, ValidatedUpdate};
use fujimod_xm1::sd_ram_image::{RamImage, Substitution};
use fujimod_xm1::stimulus::{Deadline, Origin, StimulusClock, StimulusReceipt, Stimuli, TickSchedule};
use serde::{Deserialize, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
mod saclac_cycle_route;
use saclac_cycle_route::{AcquisitionPost, CycleRoute, DeliveryProbe, Edge, PlannerProbe, CONTEXT_DEPTH, CURRENT_TASK, task_cell_physical};
mod saclac_interface;
mod saclac_retained_stack;
mod time_interface;

/// Pending-context hits one phase may log (context-traffic.jsonl); a one-boot session's route phase
/// passes 500,000 in stock by its fourth stop, and the bound leaves room for C1Final's full session
/// (about 85 s of board time).
const CONTEXT_HIT_LIMIT: usize = 12_000_000;

const USAGE: &str = "saclac-census --run RUN --update STOCK_DAT --boot-rom ROM --sites SITES --scenario prepare-boot|cold-boot|menu-route|half-press|shoot-without-lens|capture|playback|mode-dial|session [--steps STEPS] [--session ACTIONS] [--checkpoints ROOT] [--start reset|post-boot] [--stimulus-ticks SCHEDULE | --route-anchor ANCHORED_SCHEDULE [--cycle-route CYCLE_ROUTE]] [--context-interface CONTRACT] [--preparation-ticks BOOT_SCHEDULE] [--diagnostic DIAGNOSTIC] [--committed-nand NAND] [--sd-ram-image SD_IMAGE_DIR --installed-dat DAT] [--idle INSTRUCTIONS] [--sd-card-image CARD] --output NEW_DIR | saclac-census schedule CENSUS_JSON SCHEDULE_JSON";
const SITE_LABEL: &str = "saclac-site";
const SITE_LIMIT: usize = 4096;
const CONTEXT_LIMIT: usize = 1024;
const CALLER_LIMIT: usize = 512;
const ADDRESS_LIMIT: usize = 32_768;
/// Room for C1Final's full one-boot session (about 85 s of board time) in the owned roles.
const INSTRUCTION_LIMIT: u64 = 8_000_000_000;
const WATCH_LIMIT: usize = 1 << 20;
const WATCH_ROTATE_ROWS: usize = WATCH_LIMIT / 2;
/// One observed step between rotation checks; below a quarter of the rotation headroom so a step that
/// starts just under the rotation threshold cannot fill the watch even when every instruction is a watched fetch.
const CONTEXT_STEP_INSTRUCTIONS: u64 = ((WATCH_LIMIT - WATCH_ROTATE_ROWS) / 4) as u64;
const SEGMENT_INSTRUCTIONS: u64 = 50_000_000;
const DISPATCH_LIMIT: usize = 200_000;
const WATCH_DECL_LIMIT: usize = 16;
const DIAGNOSTIC_SITE_LIMIT: usize = 32;
const DIAGNOSTIC_RANGE_LIMIT: usize = 8;
const DIAGNOSTIC_HIT_LIMIT: usize = 4096;
const DIAGNOSTIC_WRITE_LIMIT: usize = 1024;
const DIAGNOSTIC_DUMP_DECL_LIMIT: usize = 4;
const DIAGNOSTIC_DUMP_RANGE_LIMIT: usize = 16;
/// `saclac:cycle-step-run` reads at most this many bytes from one dump file.
const DIAGNOSTIC_DUMP_BYTES: u64 = 16 << 20;
const DIAGNOSTIC_DUMP_COUNT: usize = 64;
/// The general registers every census stop reads.
const STOP_REGISTERS: [&str; 13] = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12"];


const INITIAL_MENU: u64 = 80_000_000;
const SETUP_SETTLE: u64 = 40_000_000;
const SHOOTING_SETTLE: u64 = 90_000_000;
const SETUP_HOLD: u64 = 8_000_000;
const SETUP_RELEASE: u64 = 8_000_000;
const RELEASE_POLL: u64 = 250_000;
const MENU_POLL: u64 = 250_000;
const STEP_STATE_CAP: u64 = 90_000_000;
const STEP_SETTLE: u64 = 20_000_000;
const HALF_PRESS_HOLD: u64 = 8_000_000;
const HALF_PRESS_RELEASE: u64 = 8_000_000;
const HALF_PRESS_SETTLE: u64 = 8_000_000;
const FULL_PRESS_HOLD: u64 = 8_000_000;
const FULL_PRESS_RELEASE: u64 = 8_000_000;
const PLAY_SETTLE: u64 = 90_000_000;
const MODE_DIAL_SETTLE: u64 = 90_000_000;
/// Shooting-menu cursor of SHOOT WITHOUT LENS; the boot opens the menu at cursor 2.
const LENS_ROW: u32 = 20;
/// Setting id of SHOOT WITHOUT LENS.
const LENS_SETTING: u32 = 0xa3;
/// Cursor of SHOOT WITHOUT LENS ON.
const LENS_ON_CURSOR: u32 = 0;
/// Board ticks of one session idle second: xm1-halt-read-e2e's `idle:N` settles 1000 ms N times at its
/// 12,000 board ticks per millisecond.
const SESSION_SECOND_TICKS: u64 = 1_000 * 12_000;
/// The bridge key's GPIO pulse (ram_push.rs `GPIO_PULSE`, 360 ms hold and release), which
/// xm1-halt-read-e2e's `play` and `half-press` use under the default key timing.
const SESSION_GPIO_PULSE: KeyPulse = KeyPulse::ticks(360 * TICKS_PER_MS, 360 * TICKS_PER_MS);

fn require(condition: bool, message: &str) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message.into()) }
}

fn hex<S: Serializer>(value: &u32, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&format!("{:#x}", *value))
}

fn parse_hex(text: &str) -> Result<u32, String> {
    let digits = text.strip_prefix("0x").ok_or_else(|| format!("{text}: hexadecimal prefix missing"))?;
    u32::from_str_radix(digits, 16).map_err(|_| format!("{text}: invalid hexadecimal word"))
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Address(#[serde(serialize_with = "hex")] u32);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Role { Actor, Producer, Dispatcher, Row }

#[derive(Clone, Debug, Deserialize)]
struct SitePoint {
    address: String,
    label: String,
    role: Role,
    machine: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ActionRange {
    machine: u8,
    start: String,
    end: String,
}

#[derive(Clone, Debug, Deserialize)]
struct DispatchSites {
    trace: String,
    cell_tables: String,
    action_tables: String,
    state_counts: String,
    rows: String,
    states: String,
    machines: u8,
}

#[derive(Clone, Debug, Deserialize)]
struct WatchDecl {
    label: String,
    start: String,
    end: String,
}

#[derive(Debug, Deserialize)]
struct TaskStackDecl {
    cursor: String,
    allocation: String,
    #[serde(default)]
    runtime: Option<String>,
}

struct TaskStackRead {
    cursor: u32,
    allocation: u32,
    runtime: Option<u32>,
}

#[derive(Serialize)]
struct TaskStackSnapshot {
    cursor_address: Address,
    cursor_physical: Address,
    cursor_word: u32,
    allocation_address: Address,
    allocation_physical: Address,
    base: u32,
    bytes: u32,
    active: u32,
    runtime: Option<RuntimeStackSnapshot>,
}

#[derive(Serialize)]
struct RuntimeStackSnapshot {
    address: Address,
    physical: Address,
    base: u32,
    bytes: u32,
}

fn stack_ram_translation(maps: &[MemoryMap], core: usize, address: u32, bytes: usize) -> Result<u32, String> {
    let mut selected = maps.iter().filter(|map| map.core == core && map.address <= u64::from(address)
        && u64::from(address) + bytes as u64 <= map.address + map.size as u64 && map.permissions & 3 == 3);
    let map = selected.next().ok_or("task-stack word lacks writable static backing")?;
    require(selected.next().is_none(), "task-stack word has ambiguous static backing")?;
    u32::try_from(map.physical + u64::from(address) - map.address).map_err(|error| error.to_string())
}

fn stack_ram<const N: usize>(machine: &Machine, maps: &[MemoryMap], address: u32) -> Result<(u32, [u8; N]), String> {
    let physical = stack_ram_translation(maps, 0, address, N)?;
    for core in 0..2 {
        let cpu = machine.session.board.cpu(core)?;
        for bank in 0..2 {
            let value = u32::try_from(cpu.coprocessor(fujimod_emulator_cpu::arm::Coprocessor {
                cp: 15, opc1: 0, crn: 9, crm: 1, opc2: bank, secure: 0, wide: false,
            }, None)?).map_err(|error| error.to_string())?;
            let code = (value >> 2) & 31;
            if value & 1 != 0 && code != 0 {
                require((3..=14).contains(&code), "task-stack read has reserved TCM size")?;
                let low = u64::from(value & 0xfffff000);
                let high = low + (512u64 << code);
                for alias in [address, physical] {
                    require(!(low < u64::from(alias) + N as u64 && u64::from(alias) < high),
                        "task-stack word overlaps active TCM")?;
                }
            }
        }
        for alias in [address, physical] {
            require(stack_ram_translation(maps, core, alias, N)? == physical, "task-stack aliases have different static backing")?;
        }
    }
    let mut actual = [0; N];
    machine.session.board.read_physical(u64::from(physical), &mut actual)?;
    for core in 0..2 {
        for alias in [address, physical] {
            let mut observed = [0; N];
            machine.session.board.read_memory(core, u64::from(alias), &mut observed)?;
            require(observed == actual, "task-stack guest/core/physical views differ")?;
        }
    }
    Ok((physical, actual))
}

impl TaskStackRead {
    fn snapshot(&self, machine: &Machine, maps: &[MemoryMap]) -> Result<TaskStackSnapshot, String> {
        let (cursor_physical, cursor) = stack_ram::<4>(machine, maps, self.cursor)?;
        let (allocation_physical, allocation) = stack_ram::<12>(machine, maps, self.allocation)?;
        let runtime = self.runtime.map(|address| {
            let (physical, words) = stack_ram::<8>(machine, maps, address)?;
            Ok::<_, String>(RuntimeStackSnapshot { address: Address(address), physical: Address(physical),
                base: read_u32(&words, 0), bytes: read_u32(&words, 4) })
        }).transpose()?;
        Ok(TaskStackSnapshot {
            cursor_address: Address(self.cursor),
            cursor_physical: Address(cursor_physical),
            cursor_word: read_u32(&cursor, 0),
            allocation_address: Address(self.allocation),
            allocation_physical: Address(allocation_physical),
            base: read_u32(&allocation, 0),
            bytes: read_u32(&allocation, 4),
            active: read_u32(&allocation, 8),
            runtime,
        })
    }
}

#[derive(Debug, Deserialize)]
struct Sites {
    schema: u32,
    task_id: u8,
    state_base: String,
    points: Vec<SitePoint>,
    action_ranges: Vec<ActionRange>,
    #[serde(default)]
    dispatch: Option<DispatchSites>,
    #[serde(default)]
    watch: Vec<WatchDecl>,
    #[serde(default)]
    interface: Option<saclac_interface::Declaration>,
    #[serde(default)]
    task_stack: Option<TaskStackDecl>,
}

struct Site {
    address: u32,
    label: String,
    role: Role,
    machine: Option<u8>,
}

struct Range {
    machine: u8,
    start: u32,
    end: u32,
}

struct Dispatch {
    trace: u32,
    cell_tables: u32,
    action_tables: u32,
    state_counts: u32,
    rows: u32,
    states: u32,
    machines: u8,
}

struct Watch {
    label: String,
    start: u32,
    end: u32,
}

struct Plan {
    task_id: u8,
    state_base: u32,
    points: Vec<Site>,
    ranges: Vec<Range>,
    dispatch: Option<Dispatch>,
    watch: Vec<Watch>,
    interface: Option<saclac_interface::Plan>,
    task_stack: Option<TaskStackRead>,
}

fn load_sites(bytes: &[u8]) -> Result<Plan, String> {
    let sites: Sites = serde_json::from_slice(bytes).map_err(|error| format!("sites: {error}"))?;
    require(sites.schema == 2, "sites: unsupported schema")?;
    require(sites.task_id > 0, "sites: task id is zero")?;
    let state_base = parse_hex(&sites.state_base)?;
    require(state_base % 2 == 0, "sites: the state base is not halfword aligned")?;
    require(sites.points.len() <= SITE_LIMIT, "sites: more points than the engine admits")?;
    let mut points = Vec::with_capacity(sites.points.len());
    let mut addresses = std::collections::BTreeSet::new();
    let mut labels = std::collections::BTreeSet::new();
    let mut rows = std::collections::BTreeSet::new();
    for point in &sites.points {
        let address = parse_hex(&point.address)?;
        require(address % 4 == 0, "sites: a point address is not word aligned")?;
        require(addresses.insert(address), "sites: two points share an address")?;
        require(!point.label.is_empty() && labels.insert(point.label.clone()), "sites: two points share a label")?;
        match point.role {
            Role::Row => {
                let machine = point.machine.ok_or("sites: a row point names no machine")?;
                require(machine < 37, "sites: a row machine is outside 0..36")?;
                require(rows.insert(machine), "sites: two row points share a machine")?;
            }
            _ => require(point.machine.is_none(), "sites: only a row point names a machine")?,
        }
        points.push(Site { address, label: point.label.clone(), role: point.role, machine: point.machine });
    }
    for role in [Role::Actor, Role::Producer, Role::Dispatcher] {
        require(points.iter().filter(|point| point.role == role).count() == 1, "sites: a role point is missing or repeated")?;
    }
    require(rows.len() == 37, "sites: the 37 row points are not all declared")?;
    let mut ranges = Vec::with_capacity(sites.action_ranges.len());
    let mut machines = std::collections::BTreeSet::new();
    for range in &sites.action_ranges {
        let (start, end) = (parse_hex(&range.start)?, parse_hex(&range.end)?);
        require(start % 4 == 0 && end % 4 == 0 && start < end, "sites: an action range is not a nonempty word range")?;
        require(range.machine < 37 && machines.insert(range.machine), "sites: action ranges repeat or exceed a machine")?;
        ranges.push(Range { machine: range.machine, start, end });
    }
    require(ranges.len() == 37, "sites: the 37 action ranges are not all declared")?;
    ranges.sort_by_key(|range| range.start);
    for pair in ranges.windows(2) {
        require(pair[0].end <= pair[1].start, "sites: two action ranges overlap")?;
    }
    let dispatch = match &sites.dispatch {
        None => None,
        Some(declared) => {
            let dispatch = Dispatch {
                trace: parse_hex(&declared.trace)?,
                cell_tables: parse_hex(&declared.cell_tables)?,
                action_tables: parse_hex(&declared.action_tables)?,
                state_counts: parse_hex(&declared.state_counts)?,
                rows: parse_hex(&declared.rows)?,
                states: parse_hex(&declared.states)?,
                machines: declared.machines,
            };
            require(dispatch.machines > 0 && dispatch.machines <= 37, "sites: dispatch machine count leaves 1..37")?;
            require(dispatch.trace % 4 == 0 && dispatch.cell_tables % 4 == 0 && dispatch.action_tables % 4 == 0
                && dispatch.state_counts % 2 == 0 && dispatch.rows % 2 == 0 && dispatch.states % 2 == 0,
                "sites: a dispatch address is misaligned")?;
            Some(dispatch)
        }
    };
    require(sites.watch.len() <= WATCH_DECL_LIMIT, "sites: more watch ranges than the engine admits")?;
    let mut watch = Vec::with_capacity(sites.watch.len());
    let mut watch_labels = std::collections::BTreeSet::new();
    for declared in &sites.watch {
        let (start, end) = (parse_hex(&declared.start)?, parse_hex(&declared.end)?);
        require(start % 4 == 0 && end % 4 == 0 && start < end, "sites: a watch range is not a nonempty word range")?;
        require(!declared.label.is_empty() && watch_labels.insert(declared.label.clone()), "sites: two watch ranges share a label")?;
        require(!ranges.iter().any(|range| start < range.end && range.start < end), "sites: a watch range overlaps an action range")?;
        require(!watch.iter().any(|range: &Watch| start < range.end && range.start < end), "sites: two watch ranges overlap")?;
        watch.push(Watch { label: declared.label.clone(), start, end });
    }
    watch.sort_by_key(|range| range.start);
    let interface = sites.interface.map(saclac_interface::Declaration::validate).transpose()?;
    let task_stack = sites.task_stack.map(|declared| {
        let cursor = parse_hex(&declared.cursor)?;
        let allocation = parse_hex(&declared.allocation)?;
        let runtime = declared.runtime.as_deref().map(parse_hex).transpose()?;
        require(cursor % 4 == 0 && allocation % 4 == 0 && allocation <= u32::MAX - 11
            && runtime.is_none_or(|address| address % 4 == 0 && address <= u32::MAX - 7),
            "sites: a task-stack read is misaligned or wraps")?;
        Ok::<_, String>(TaskStackRead { cursor, allocation, runtime })
    }).transpose()?;
    Ok(Plan { task_id: sites.task_id, state_base, points, ranges, dispatch, watch, interface, task_stack })
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Key { Up, Down, Left, Right, Ok, Menu, Back, Disp, Q, Fn }
impl Key {
    fn route(self) -> Option<RouteKey> {
        Some(match self {
            Self::Up => RouteKey::Up,
            Self::Down => RouteKey::Down,
            Self::Left => RouteKey::Left,
            Self::Right => RouteKey::Right,
            Self::Ok | Self::Menu => RouteKey::Ok,
            Self::Back | Self::Disp => RouteKey::Back,
            Self::Q => RouteKey::Q,
            Self::Fn => return None,
        })
    }

    fn pulse(self) -> KeyPulse {
        match self.route() {
            Some(route) => key_pulse(route),
            None => MENU_PULSE,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Scenario { PrepareBoot, ColdBoot, MenuRoute, HalfPress, ShootWithoutLens, Capture, Playback, ModeDial, Session }

#[derive(Debug, Deserialize)]
struct Trajectory { before_unload: Vec<TrajectoryPhase> }
#[derive(Debug, Deserialize)]
struct TrajectoryPhase { phase: String, steps: Vec<StepShape> }

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum StepShape {
    Four((Key, u32, u32, u32)),
    Five((Key, u32, u32, u32, StepCompletion)),
}

#[derive(Debug, Deserialize)]
struct StepCompletion {
    #[serde(rename = "completion")]
    _completion: String,
}

#[derive(Clone, Copy, Debug)]
struct Step { key: Key, expected: MenuTriple }
impl From<StepShape> for Step {
    fn from(shape: StepShape) -> Self {
        let (key, menu, setting, cursor) = match shape {
            StepShape::Four((key, menu, setting, cursor)) => (key, menu, setting, cursor),
            StepShape::Five((key, menu, setting, cursor, _)) => (key, menu, setting, cursor),
        };
        Step { key, expected: MenuTriple { menu, setting, cursor } }
    }
}

/// One action of a one-boot session, in xm1-halt-read-e2e's words: a key or GPIO input pressed once,
/// `idle:N` seconds of board ticks, or `stop:LABEL`, which records a milestone named LABEL.
#[derive(Clone, Debug, Eq, PartialEq)]
enum SessionAction { Press(Input), Idle(u64), Stop(String) }

/// A session document, `{"actions": [WORD, ...]}`, with at least one stop and no label repeated.
fn parse_session(bytes: &[u8]) -> Result<Vec<SessionAction>, String> {
    #[derive(Deserialize)]
    struct Document { actions: Vec<String> }
    let Document { actions } = serde_json::from_slice(bytes).map_err(|error| format!("session: {error}"))?;
    let mut labels = BTreeSet::new();
    let actions = actions.into_iter().map(|word| {
        if let Some(seconds) = word.strip_prefix("idle:") {
            let seconds = seconds.parse::<u64>().ok().filter(|seconds| *seconds > 0)
                .ok_or_else(|| format!("session: {word} is not a positive whole number of seconds"))?;
            return Ok(SessionAction::Idle(seconds));
        }
        if let Some(label) = word.strip_prefix("stop:") {
            require(!label.is_empty() && labels.insert(label.to_owned()), "session: a stop label is empty or repeated")?;
            return Ok(SessionAction::Stop(label.to_owned()));
        }
        serde_json::from_value::<Input>(serde_json::Value::String(word.clone()))
            .map(SessionAction::Press).map_err(|_| format!("session: {word} is not a key, GPIO input, idle or stop"))
    }).collect::<Result<Vec<_>, String>>()?;
    require(!labels.is_empty(), "session: no stop")?;
    Ok(actions)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
struct MenuTriple { menu: u32, setting: u32, cursor: u32 }

#[derive(Clone, Copy, Debug, Serialize)]
struct Pulse { key: Key, pressed: u64, released: u64, settled: u64, debounced: bool }

/// One shutter, play or dial input, with the row's debounced release.
#[derive(Clone, Copy, Debug, Serialize)]
struct PressRow { kind: PressKind, pressed: u64, released: u64, settled: u64, debounced: bool }

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum PressKind { HalfPress, FullPress, Play }

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
enum Input { Key(Key), Gpio(PressKind) }

/// What the census does to the guest at a schedule point.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "action")]
enum Stimulus {
    Press { input: Input },
    Release { input: Input },
    ModeDial { position: ModeDialPosition },
    /// A session stop: the census records a milestone named `stop` here.
    Mark { stop: String },
    /// The observation ends.
    End,
}

/// The mode-dial position set and the calibrated window it was held at.
#[derive(Clone, Copy, Debug, Serialize)]
struct DialRow { position: ModeDialPosition, low: u16, high: u16 }

#[derive(Serialize)]
struct Milestone {
    phase: String,
    pulse: Option<Pulse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected: Option<MenuTriple>,
    /// The first instruction at which the expected menu was observed while settling.
    first: Option<u64>,
    reached: Option<u64>,
    observed: Option<MenuTriple>,
    finished: u64,
}

/// One poll of a settling menu, with both cores' instruction counts.
#[derive(Clone, Copy, Debug, Serialize)]
struct MenuSample {
    instructions: u64,
    menu: Option<MenuTriple>,
    counts: Option<[u64; 2]>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct EntryContext {
    core: usize,
    mode: u32,
    lr: u32,
    sp: u32,
    r0: u32,
    r1: u32,
    r2: u32,
    r3: u32,
    /// The acting machine's state halfword at a dispatcher entry.
    state: Option<u16>,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
struct Counted<K> { key: K, count: u64 }

fn counted<K: Clone>(map: &BTreeMap<K, u64>) -> Vec<Counted<K>> {
    let mut entries: Vec<_> = map.iter().map(|(key, &count)| Counted { key: key.clone(), count }).collect();
    entries.sort_by(|left, right| right.count.cmp(&left.count));
    entries
}

#[derive(Default)]
struct PointStats {
    entries: u64,
    first: Option<u64>,
    last: Option<u64>,
    contexts: BTreeMap<EntryContext, u64>,
    context_overflow: u64,
    callers: BTreeMap<u32, u64>,
    caller_overflow: u64,
}
impl PointStats {
    fn enter(&mut self, context: EntryContext, instructions: u64) {
        self.entries += 1;
        self.first.get_or_insert(instructions);
        self.last = Some(instructions);
        if let Some(count) = self.contexts.get_mut(&context) {
            *count += 1;
        } else if self.contexts.len() < CONTEXT_LIMIT {
            self.contexts.insert(context, 1);
        } else {
            self.context_overflow += 1;
        }
        if let Some(count) = self.callers.get_mut(&context.lr) {
            *count += 1;
        } else if self.callers.len() < CALLER_LIMIT {
            self.callers.insert(context.lr, 1);
        } else {
            self.caller_overflow += 1;
        }
    }
}

#[derive(Default)]
struct RangeStats {
    fetches: u64,
    addresses: BTreeMap<u32, u64>,
    address_overflow: u64,
}
impl RangeStats {
    fn fetch(&mut self, address: u32) {
        self.fetches += 1;
        if let Some(count) = self.addresses.get_mut(&address) {
            *count += 1;
        } else if self.addresses.len() < ADDRESS_LIMIT {
            self.addresses.insert(address, 1);
        } else {
            self.address_overflow += 1;
        }
    }
}

struct Stop {
    core: usize,
    address: u32,
    instructions: u64,
    registers: BTreeMap<&'static str, String>,
    memory: Vec<String>,
    sp: String,
    lr: String,
    cpsr: u32,
}
#[derive(Clone, Debug, Deserialize)]
struct DiagnosticSiteDecl { label: String, address: String }

#[derive(Clone, Debug, Deserialize)]
struct DiagnosticReadDecl { label: String, address: String, bytes: u32 }

#[derive(Clone, Debug, Deserialize)]
struct DiagnosticRangeDecl { label: String, start: String, end: String }

#[derive(Clone, Debug, Deserialize)]
struct DiagnosticSpanDecl { start: String, end: String }

/// A binary memory dump taken at each hit of one declared site, optionally only when one register,
/// or the word at that register plus `at`, holds one value; the ranges are concatenated in declared order.
#[derive(Clone, Debug, Deserialize)]
struct DiagnosticDumpDecl {
    label: String,
    site: String,
    #[serde(default)]
    when: Option<DiagnosticConditionDecl>,
    ranges: Vec<DiagnosticSpanDecl>,
}

#[derive(Clone, Debug, Deserialize)]
struct DiagnosticConditionDecl { register: String, #[serde(default)] at: Option<u32>, value: String }

#[derive(Debug, Deserialize)]
struct DiagnosticDocument {
    schema: u32,
    sites: Vec<DiagnosticSiteDecl>,
    reads: Vec<DiagnosticReadDecl>,
    writes: Vec<DiagnosticRangeDecl>,
    #[serde(default)]
    dumps: Vec<DiagnosticDumpDecl>,
    lowest_after: Option<String>,
    #[serde(default)]
    retained_calls: Vec<saclac_retained_stack::Declaration>,
}

#[derive(Clone, Debug, Serialize)]
struct DiagnosticSite { label: String, address: Address }

#[derive(Clone, Debug, Serialize)]
struct DiagnosticRead { label: String, address: Address, bytes: u32 }

#[derive(Clone, Debug, Serialize)]
struct DiagnosticRange { label: String, start: Address, end: Address }

#[derive(Clone, Debug, Serialize)]
struct DiagnosticSpan { start: Address, end: Address }

#[derive(Clone, Debug, Serialize)]
struct DiagnosticCondition { register: String, at: Option<u32>, value: Address }

#[derive(Clone, Debug, Serialize)]
struct DiagnosticDump { label: String, site: Address, when: Option<DiagnosticCondition>, ranges: Vec<DiagnosticSpan> }

#[derive(Debug)]
struct DiagnosticPlan {
    sites: Vec<DiagnosticSite>,
    reads: Vec<DiagnosticRead>,
    writes: Vec<DiagnosticRange>,
    dumps: Vec<DiagnosticDump>,
    lowest_after: Option<Address>,
    retained_calls: Option<saclac_retained_stack::Calls>,
}

fn load_diagnostic(bytes: &[u8]) -> Result<DiagnosticPlan, String> {
    let document: DiagnosticDocument = serde_json::from_slice(bytes).map_err(|error| format!("diagnostic: {error}"))?;
    require(document.schema == 1, "diagnostic: unsupported schema")?;
    require((!document.sites.is_empty() || !document.retained_calls.is_empty()) && document.sites.len() <= DIAGNOSTIC_SITE_LIMIT,
        "diagnostic: site count is outside bounds")?;
    require(!document.writes.is_empty() && document.writes.len() <= DIAGNOSTIC_RANGE_LIMIT, "diagnostic: write range count is outside bounds")?;
    let mut labels = BTreeSet::new();
    let mut addresses = BTreeSet::new();
    let mut sites = Vec::with_capacity(document.sites.len());
    for declared in document.sites {
        let address = parse_hex(&declared.address)?;
        require(address % 4 == 0 && addresses.insert(address), "diagnostic: a site is misaligned or repeated")?;
        require(!declared.label.is_empty() && labels.insert(declared.label.clone()), "diagnostic: a site label is empty or repeated")?;
        sites.push(DiagnosticSite { label: declared.label, address: Address(address) });
    }
    labels.clear();
    let mut reads = Vec::with_capacity(document.reads.len());
    for declared in document.reads {
        let address = parse_hex(&declared.address)?;
        require(address % 4 == 0 && declared.bytes > 0 && declared.bytes <= 256, "diagnostic: a site read is invalid")?;
        require(!declared.label.is_empty() && labels.insert(declared.label.clone()), "diagnostic: a read label is empty or repeated")?;
        reads.push(DiagnosticRead { label: declared.label, address: Address(address), bytes: declared.bytes });
    }
    labels.clear();
    let mut writes = Vec::with_capacity(document.writes.len());
    for declared in document.writes {
        let (start, end) = (parse_hex(&declared.start)?, parse_hex(&declared.end)?);
        require(start % 4 == 0 && end % 4 == 0 && start < end, "diagnostic: a write range is invalid")?;
        require(!declared.label.is_empty() && labels.insert(declared.label.clone()), "diagnostic: a write label is empty or repeated")?;
        require(!writes.iter().any(|range: &DiagnosticRange| start < range.end.0 && range.start.0 < end),
            "diagnostic: write ranges overlap")?;
        writes.push(DiagnosticRange { label: declared.label, start: Address(start), end: Address(end) });
    }
    labels.clear();
    require(document.dumps.len() <= DIAGNOSTIC_DUMP_DECL_LIMIT, "diagnostic: dump count is outside bounds")?;
    let mut dumps = Vec::with_capacity(document.dumps.len());
    for declared in document.dumps {
        require(!declared.label.is_empty() && labels.insert(declared.label.clone()), "diagnostic: a dump label is empty or repeated")?;
        let site = sites.iter().find(|site| site.label == declared.site).ok_or("diagnostic: a dump names an undeclared site")?.address;
        let when = match declared.when {
            Some(condition) => {
                require(STOP_REGISTERS.contains(&condition.register.as_str()), "diagnostic: a dump condition names an unread register")?;
                Some(DiagnosticCondition { register: condition.register, at: condition.at, value: Address(parse_hex(&condition.value)?) })
            }
            None => None,
        };
        require(!declared.ranges.is_empty() && declared.ranges.len() <= DIAGNOSTIC_DUMP_RANGE_LIMIT, "diagnostic: a dump range count is outside bounds")?;
        let mut ranges: Vec<DiagnosticSpan> = Vec::with_capacity(declared.ranges.len());
        let mut bytes = 0u64;
        for span in declared.ranges {
            let (start, end) = (parse_hex(&span.start)?, parse_hex(&span.end)?);
            require(start % 4 == 0 && end % 4 == 0 && start < end, "diagnostic: a dump range is invalid")?;
            require(!ranges.iter().any(|range| start < range.end.0 && range.start.0 < end), "diagnostic: dump ranges overlap")?;
            bytes += u64::from(end - start);
            ranges.push(DiagnosticSpan { start: Address(start), end: Address(end) });
        }
        require(bytes <= DIAGNOSTIC_DUMP_BYTES, "diagnostic: a dump exceeds its byte bound")?;
        dumps.push(DiagnosticDump { label: declared.label, site, when, ranges });
    }
    let lowest_after = document.lowest_after.map(|label| {
        require(writes.len() == 1, "diagnostic: lowest-after needs one write range")?;
        sites.iter().find(|site| site.label == label).map(|site| site.address)
            .ok_or_else(|| "diagnostic: lowest-after names an undeclared site".to_owned())
    }).transpose()?;
    let retained_calls = if document.retained_calls.is_empty() { None } else {
        require(writes.len() == 1, "diagnostic: retained calls need one physical task stack range")?;
        Some(saclac_retained_stack::Calls::parse(document.retained_calls, writes[0].clone())?)
    };
    Ok(DiagnosticPlan { sites, reads, writes, dumps, lowest_after, retained_calls })
}

#[derive(Clone, Debug, Serialize)]
struct DiagnosticHit {
    label: String,
    address: Address,
    instructions: u64,
    board_tick: u64,
    core: usize,
    cpsr: u32,
    sp: String,
    lr: String,
    registers: BTreeMap<String, String>,
    memory: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
struct DiagnosticDumpRecord {
    label: String,
    index: usize,
    instructions: u64,
    core: usize,
    file: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize)]
struct DiagnosticReport {
    sites: Vec<DiagnosticSite>,
    reads: Vec<DiagnosticRead>,
    write_ranges: Vec<DiagnosticRange>,
    dump_plans: Vec<DiagnosticDump>,
    hits: Vec<DiagnosticHit>,
    writes: Vec<serde_json::Value>,
    dumps: Vec<DiagnosticDumpRecord>,
    hit_overflow: u64,
    write_overflow: u64,
    dump_overflow: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    lowest: Option<LowestWrites>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_calls: Option<saclac_retained_stack::Calls>,
}

#[derive(Clone, Debug, Serialize)]
struct LowestWrite {
    physical: u64,
    instructions: u64,
    row: serde_json::Value,
}

#[derive(Clone, Debug, Default, Serialize)]
struct LowestWrites {
    after: Option<u64>,
    route_after: Option<u64>,
    post_site: Option<LowestWrite>,
    route: Option<LowestWrite>,
}

impl LowestWrites {
    fn observe(&mut self, physical: u64, instructions: u64, row: &serde_json::Value) {
        let Some(after) = self.after else { return };
        if instructions <= after { return }
        let update = |slot: &mut Option<LowestWrite>| {
            if slot.as_ref().is_none_or(|old| (physical, instructions) < (old.physical, old.instructions)) {
                *slot = Some(LowestWrite { physical, instructions, row: row.clone() });
            }
        };
        update(&mut self.post_site);
        if self.route_after.is_some_and(|after| instructions > after) {
            update(&mut self.route);
        }
    }
}

#[derive(Debug)]
struct DiagnosticState {
    plan: DiagnosticPlan,
    output: PathBuf,
    hits: Vec<DiagnosticHit>,
    writes: Vec<serde_json::Value>,
    dumps: Vec<DiagnosticDumpRecord>,
    capture_dumps: bool,
    cursor: usize,
    hit_overflow: u64,
    write_overflow: u64,
    dump_overflow: u64,
    lowest: Option<LowestWrites>,
}

impl DiagnosticState {
    fn new(plan: DiagnosticPlan, output: &Path) -> Self {
        let lowest = plan.lowest_after.map(|_| LowestWrites::default());
        Self {
            plan, output: output.join("dumps"), hits: Vec::new(), writes: Vec::new(), dumps: Vec::new(), cursor: 0,
            capture_dumps: true,
            hit_overflow: 0, write_overflow: 0, dump_overflow: 0,
            lowest,
        }
    }

    fn classes(&self) -> impl Iterator<Item = WatchRange> + '_ {
        self.plan.writes.iter().map(|range| WatchRange {
            start: u64::from(range.start.0), end: u64::from(range.end.0), kinds: WatchKinds::WRITES,
        })
    }

    fn site_reads(&self) -> Vec<SiteRead> {
        self.plan.reads.iter().map(|read| SiteRead::Absolute([u64::from(read.address.0), u64::from(read.bytes)])).collect()
    }

    fn mark_site(&mut self, address: Address, instructions: u64) {
        if self.plan.lowest_after == Some(address) {
            if let Some(lowest) = &mut self.lowest { lowest.after.get_or_insert(instructions); }
        }
    }

    fn begin_route(&mut self, instructions: u64) {
        if let Some(lowest) = &mut self.lowest {
            lowest.route_after = Some(instructions);
        }
    }

    fn hit(&mut self, machine: &Machine, stop: &Stop) -> Result<(), String> {
        if let Some(calls) = &mut self.plan.retained_calls { calls.hit(machine, stop)?; }
        self.mark_site(Address(stop.address), stop.instructions);
        let Some(site) = self.plan.sites.iter().find(|site| site.address.0 == stop.address) else { return Ok(()) };
        if self.hits.len() >= DIAGNOSTIC_HIT_LIMIT {
            self.hit_overflow += 1;
        } else {
            self.hits.push(DiagnosticHit {
                label: site.label.clone(),
                address: site.address,
                instructions: stop.instructions,
                board_tick: machine.session.board.now(),
                core: stop.core,
                cpsr: stop.cpsr,
                sp: stop.sp.clone(),
                lr: stop.lr.clone(),
                registers: stop.registers.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect(),
                memory: stop.memory.clone(),
            });
        }
        if !self.capture_dumps { return Ok(()); }
        for dump in &self.plan.dumps {
            if dump.site.0 != stop.address { continue }
            if let Some(condition) = &dump.when {
                let held = parse_hex(stop.registers.get(condition.register.as_str()).ok_or("diagnostic: a dump register was not read")?)?;
                let held = match condition.at {
                    Some(offset) => {
                        let mut word = [0u8; 4];
                        let address = held.checked_add(offset).ok_or("diagnostic: a dump condition address overflows")?;
                        machine.session.board.read_memory(stop.core, u64::from(address), &mut word)?;
                        u32::from_le_bytes(word)
                    }
                    None => held,
                };
                if held != condition.value.0 { continue }
            }
            let index = self.dumps.iter().filter(|record| record.label == dump.label).count();
            if index >= DIAGNOSTIC_DUMP_COUNT {
                self.dump_overflow += 1;
                continue;
            }
            let mut bytes = Vec::new();
            for range in &dump.ranges {
                let start = bytes.len();
                bytes.resize(start + (range.end.0 - range.start.0) as usize, 0);
                machine.session.board.read_memory(stop.core, u64::from(range.start.0), &mut bytes[start..])?;
            }
            std::fs::create_dir_all(&self.output).map_err(|error| format!("{}: {error}", self.output.display()))?;
            let file = format!("{}-{index:04}.bin", dump.label);
            write(&self.output.join(&file), &bytes)?;
            self.dumps.push(DiagnosticDumpRecord {
                label: dump.label.clone(), index, instructions: stop.instructions, core: stop.core,
                file: format!("dumps/{file}"), bytes: bytes.len() as u64, sha256: sha256(&bytes),
            });
        }
        Ok(())
    }

    fn stores(&mut self, rows: &[serde_json::Value]) -> Result<(), String> {
        for row in rows.get(self.cursor..).ok_or("diagnostic watch cursor exceeds its rows")? {
            let source = row.get("source").and_then(serde_json::Value::as_str).unwrap_or_default();
            if !matches!(source, "cpu-write" | "host-write" | "model-bus-write") { continue }
            let Some(start) = row.get("physical").and_then(serde_json::Value::as_u64) else { continue };
            let end = start.saturating_add(row.get("size").and_then(serde_json::Value::as_u64).unwrap_or(0));
            if !self.plan.writes.iter().any(|range| start < u64::from(range.end.0) && u64::from(range.start.0) < end) { continue }
            if let Some(calls) = &mut self.plan.retained_calls {
                if source == "cpu-write" { calls.store(start, row)?; }
            }
            if let Some(lowest) = &mut self.lowest {
                if source == "cpu-write" {
                    let instructions = row.get("instructions").and_then(serde_json::Value::as_u64)
                        .ok_or("diagnostic lowest write lacks its instruction coordinate")?;
                    let physical = start.max(u64::from(self.plan.writes[0].start.0));
                    lowest.observe(physical, instructions, row);
                }
                continue;
            }
            if self.plan.retained_calls.is_some() { continue; }
            if self.writes.len() < DIAGNOSTIC_WRITE_LIMIT {
                self.writes.push(row.clone());
            } else {
                self.write_overflow += 1;
            }
        }
        self.cursor = rows.len();
        Ok(())
    }

    fn restart(&mut self) { self.cursor = 0; }

    fn report(&self) -> DiagnosticReport {
        DiagnosticReport {
            sites: self.plan.sites.clone(),
            reads: self.plan.reads.clone(),
            write_ranges: self.plan.writes.clone(),
            dump_plans: self.plan.dumps.clone(),
            hits: self.hits.clone(),
            writes: self.writes.clone(),
            dumps: self.dumps.clone(),
            hit_overflow: self.hit_overflow,
            write_overflow: self.write_overflow,
            dump_overflow: self.dump_overflow,
            lowest: self.lowest.clone(),
            retained_calls: self.plan.retained_calls.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct FetchRow { source: String, address: u64 }

fn containing(ranges: impl Iterator<Item = (u32, u32)>, address: u32) -> Option<usize> {
    ranges.enumerate().find(|(_, (start, end))| *start <= address && address < *end).map(|(index, _)| index)
}

fn watch_restart_due(elapsed: u64, rows: usize) -> bool {
    elapsed >= SEGMENT_INSTRUCTIONS || rows >= WATCH_ROTATE_ROWS
}


struct FetchWatch { watch: Box<MemoryWatch>, started: u64 }
impl FetchWatch {
    fn begin(machine: &Machine, maps: &[MemoryMap], classes: Vec<WatchRange>) -> Result<Self, String> {
        let watch = machine.session.board.memory_watch_begin_classified(classes, WATCH_LIMIT, maps.to_vec(), ViewPolicy::Observe)?;
        Ok(Self { watch, started: machine.instructions() })
    }

    fn records(&self) -> Result<usize, String> {
        Ok(self.watch.records.borrow().row_count())
    }
    fn end(
        mut self,
        machine: &Machine,
        plan: &[Range],
        watch: &[Watch],
        stats: &mut [RangeStats],
        watch_stats: &mut [RangeStats],
    ) -> Result<(), String> {
        let counted = (|| {
            let records = self.watch.records.borrow();
            if let Some(violation) = records.violation() { return Err(format!("action fetch watch: {violation}")); }
            for row in records.rows_since(0)? {
                let row = FetchRow::deserialize(row).map_err(|error| format!("action fetch row: {error}"))?;
                if row.source != "cpu-fetch" { continue; }
                let address = u32::try_from(row.address).map_err(|_| "fetch row exceeds 32 bits".to_owned())?;
                if let Some(index) = containing(plan.iter().map(|range| (range.start, range.end)), address) {
                    stats[index].fetch(address);
                } else if let Some(index) = containing(watch.iter().map(|range| (range.start, range.end)), address) {
                    watch_stats[index].fetch(address);
                }
            }
            Ok(())
        })();
        let ended = machine.session.board.memory_watch_end(&mut self.watch);
        counted.and(ended)
    }
}

#[derive(Serialize)]
struct Binding { path: PathBuf, sha256: String }

#[derive(Serialize)]
struct PreparationReceipt {
    origin: Origin,
    boundary: Origin,
    interface_events: usize,
    raw_events: usize,
    context: time_interface::Boundary,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ContextPhase { Boot, Route }

#[derive(Serialize)]
struct ContextHit<'a> {
    #[serde(flatten)]
    hit: &'a Hit,
    board_tick: Option<u64>,
}

#[derive(Serialize)]
struct ContextReceipt {
    raw_events: usize,
    raw_phase: ContextPhase,
    raw_phase_events: usize,
    #[serde(flatten)]
    coverage: time_interface::Coverage,
}

struct ContextHistory {
    recorder: time_interface::Recorder,
    writer: BufWriter<File>,
    raw_events: usize,
    phase_start: usize,
    phase: ContextPhase,
}

impl ContextHistory {
    fn new(bytes: &[u8], output: &Path, phase: ContextPhase) -> Result<Self, String> {
        Ok(Self {
            recorder: time_interface::Recorder::new(bytes, &output.join("pending-context.jsonl"))?,
            writer: BufWriter::new(File::create(output.join("context-traffic.jsonl")).map_err(|error| error.to_string())?),
            raw_events: 0, phase_start: 0, phase,
        })
    }

    fn observe(&mut self, machine: &Machine, hit: &Hit) -> Result<BTreeMap<u32, String>, String> {
        require(self.raw_events - self.phase_start < CONTEXT_HIT_LIMIT, "pending-context phase hit bound exceeded")?;
        self.recorder.before_hit(hit.instructions)?;
        serde_json::to_writer(&mut self.writer, &ContextHit {
            hit, board_tick: (hit.instructions == machine.instructions()).then(|| machine.session.board.now()),
        }).map_err(|error| error.to_string())?;
        self.writer.write_all(b"\n").map_err(|error| error.to_string())?;
        self.raw_events += 1;
        self.recorder.observe(machine, hit)
    }

    fn finish(&mut self) -> Result<ContextReceipt, String> {
        let coverage = self.recorder.finish()?;
        self.writer.flush().map_err(|error| error.to_string())?;
        Ok(ContextReceipt { raw_events: self.raw_events, raw_phase: self.phase, raw_phase_events: self.raw_events - self.phase_start, coverage })
    }
}

#[derive(Serialize)]
struct Limits {
    sites: usize, contexts: usize, callers: usize, addresses: usize, instructions: u64, watch_rows: usize, segment_instructions: u64,
    context_hits_per_phase: usize,
}

#[derive(Serialize)]
struct PointRow<'a> {
    label: &'a str,
    role: Role,
    machine: Option<u8>,
    address: Address,
    entries: u64,
    first: Option<u64>,
    last: Option<u64>,
    contexts: Vec<Counted<EntryContext>>,
    context_overflow: u64,
    callers: Vec<Counted<u32>>,
    caller_overflow: u64,
}

#[derive(Serialize)]
struct RangeRow {
    machine: u8,
    start: Address,
    end: Address,
    fetches: u64,
    addresses: Vec<Counted<u32>>,
    address_overflow: u64,
}

#[derive(Serialize)]
struct Dispatcher {
    entries: u64,
    machines: Vec<Counted<u8>>,
    states: Vec<Counted<(u8, u16)>>,
    rows: Vec<Counted<(u8, u32)>>,
    transitions: Vec<Counted<(u8, u16, u32)>>,
}

fn dispatcher_from_contexts(entries: u64, contexts: &BTreeMap<EntryContext, u64>) -> Dispatcher {
    let mut machines: BTreeMap<u8, u64> = BTreeMap::new();
    let mut states: BTreeMap<(u8, u16), u64> = BTreeMap::new();
    let mut rows: BTreeMap<(u8, u32), u64> = BTreeMap::new();
    let mut transitions: BTreeMap<(u8, u16, u32), u64> = BTreeMap::new();
    for (context, count) in contexts {
        let machine = u8::try_from(context.r0).unwrap_or(u8::MAX);
        *machines.entry(machine).or_default() += count;
        *rows.entry((machine, context.r1)).or_default() += count;
        if let Some(state) = context.state {
            *states.entry((machine, state)).or_default() += count;
            *transitions.entry((machine, state, context.r1)).or_default() += count;
        }
    }
    Dispatcher { entries, machines: counted(&machines), states: counted(&states), rows: counted(&rows), transitions: counted(&transitions) }
}

#[derive(Serialize)]
struct Queue43 {
    task_id: u8,
    posts: u64,
    ops: Vec<Counted<u32>>,
    callers: Vec<Counted<u32>>,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct DispatchEvent {
    machine: u8,
    state: u16,
    row: u16,
    action: Address,
    instructions: u64,
}

#[derive(Serialize)]
struct DispatchTrace {
    events: Vec<DispatchEvent>,
    overflow: u64,
}

#[derive(Serialize)]
struct WatchRow {
    label: String,
    start: Address,
    end: Address,
    fetches: u64,
    addresses: Vec<Counted<u32>>,
    address_overflow: u64,
}

#[derive(Serialize)]
struct Report<'a> {
    schema: u32,
    scenario: Scenario,
    checkpoint: Option<PostBootReceipt>,
    inputs: Vec<Binding>,
    limits: Limits,
    instructions: u64,
    observation_start_instructions: u64,
    executed_instructions: u64,
    counts: Option<[u64; 2]>,
    route_origin: Origin,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_anchor: Option<RouteAnchorWitness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cycle_window: Option<&'a saclac_cycle_route::Witness>,
    preparation: Option<PreparationReceipt>,
    /// The SD RAM image swapped in at the ROM handoff, built from the `--update` DAT over `--installed-dat`, which
    /// supplies the NAND; kept out of `inputs`, whose entries other than the DAT must agree between compared roles.
    #[serde(skip_serializing_if = "Option::is_none")]
    sd_ram_image: Option<Binding>,
    context: Option<ContextReceipt>,
    stimuli: StimulusReceipt<'a, Stimulus>,
    milestones: &'a [Milestone],
    menu_trace: &'a [MenuSample],
    presses: &'a [PressRow],
    key_pulses: &'a [Pulse],
    mode_dial: Option<DialRow>,
    points: Vec<PointRow<'a>>,
    dispatcher: Dispatcher,
    queue43: Queue43,
    action_ranges: Vec<RangeRow>,
    dispatch: Option<DispatchTrace>,
    watch: Vec<WatchRow>,
    interface: &'a saclac_interface::Stream,
    task_stack: Option<TaskStackSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<DiagnosticReport>,
    error: Option<String>,
    machine_failure: Option<String>,
}


fn decode_hex(text: &str) -> Result<Vec<u8>, String> {
    require(text.len() % 2 == 0, "a dispatcher site read is not whole bytes")?;
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).map_err(|_| "a dispatcher site read is not hexadecimal".to_string()))
        .collect()
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

/// The dispatcher's inputs and selected action at one entry: the row the router
/// stored, the state the arrays hold, and the word the cell selects.
fn dispatch_event(machine: &Machine, dispatch: &Dispatch, stop: &Stop) -> Result<DispatchEvent, String> {
    let register = |name: &str| stop.registers.get(name).and_then(|text| parse_hex(text).ok()).ok_or("a trace entry lacks a register");
    let index = register("r0")?;
    let state = u16::try_from(register("r1")?).map_err(|_| "a trace state exceeds a halfword")?;
    let row = u16::try_from(register("r2")?).map_err(|_| "a trace row exceeds a halfword")?;
    require(index < u32::from(dispatch.machines), "a trace machine index leaves the declared tables")?;
    require(stop.memory.len() == 5, "a trace entry lacks its five site reads")?;
    let cells = decode_hex(&stop.memory[0])?;
    let actions = decode_hex(&stop.memory[1])?;
    let counts = decode_hex(&stop.memory[2])?;
    let machine_index = usize::try_from(index).map_err(|_| "trace machine index exceeds the host")?;
    let cell_base = read_u32(&cells, machine_index * 4);
    let action_base = read_u32(&actions, machine_index * 4);
    let state_count = read_u16(&counts, machine_index * 2);
    let action = if cell_base == 0 {
        0
    } else {
        let cell_index = u32::from(state).wrapping_add(u32::from(row).wrapping_mul(u32::from(state_count))) as u16;
        let mut cell = [0u8; 2];
        machine.session.board.read_memory(stop.core, u64::from(cell_base) + u64::from(cell_index) * 2, &mut cell)?;
        if cell[0] == 0 {
            0
        } else {
            let mut word = [0u8; 4];
            machine.session.board.read_memory(stop.core, u64::from(action_base) + u64::from(cell[0]) * 4, &mut word)?;
            u32::from_le_bytes(word)
        }
    };
    Ok(DispatchEvent {
        machine: u8::try_from(index).map_err(|_| "dispatcher machine index exceeds a byte")?,
        state,
        row,
        action: Address(action),
        instructions: stop.instructions,
    })
}

#[derive(Deserialize)]
struct RouteAnchorDocument {
    schema: u32,
    publish_pc: String,
    published_levels: String,
    publish_bank: String,
    rotation_pc: String,
    rotation_return: String,
    rotation_period_ticks: u64,
    plateau_levels: [u16; 2],
    plateau_frames: NonZeroUsize,
    search_ticks: u64,
    press_offset_ticks: u64,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct RouteAnchorWitness {
    rotation: Origin,
    publish: Origin,
    bank: Address,
    levels: [u16; 2],
}

struct RouteAnchor {
    publish_pc: Address,
    published_levels: Address,
    publish_bank: Address,
    rotation_pc: Address,
    rotation_return: Address,
    plateau_levels: [u16; 2],
    plateau_frames: usize,
    rotation_period_ticks: u64,
    search_ticks: u64,
    latest_bank: Option<Address>,
    press_offset_ticks: u64,
    matching: usize,
    rotation: Option<Origin>,
    witness: Option<RouteAnchorWitness>,
}

impl RouteAnchor {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let doc: RouteAnchorDocument = serde_json::from_slice(bytes).map_err(|error| format!("route anchor: {error}"))?;
        require(doc.schema == 1, "route anchor: unsupported schema")?;
        require(doc.press_offset_ticks > 0 && doc.press_offset_ticks < doc.rotation_period_ticks
            && doc.search_ticks >= doc.rotation_period_ticks, "route anchor: invalid tick bounds")?;
        let address = |text: &str| -> Result<Address, String> {
            let word = parse_hex(text)?;
            require(word % 4 == 0, "route anchor: unaligned address")?;
            Ok(Address(word))
        };
        Ok(Self {
            publish_pc: address(&doc.publish_pc)?, published_levels: address(&doc.published_levels)?,
            publish_bank: address(&doc.publish_bank)?, rotation_pc: address(&doc.rotation_pc)?,
            rotation_return: address(&doc.rotation_return)?, plateau_levels: doc.plateau_levels,
            plateau_frames: doc.plateau_frames.get(), rotation_period_ticks: doc.rotation_period_ticks,
            search_ticks: doc.search_ticks, press_offset_ticks: doc.press_offset_ticks,
            matching: 0, rotation: None, witness: None, latest_bank: None,
        })
    }

    fn publish(&mut self, publish: Origin, bank: Address, levels: [u16; 2]) -> Result<(), String> {
        self.latest_bank = Some(bank);
        if self.witness.is_some() { return Ok(()); }
        if levels != self.plateau_levels {
            self.matching = 0;
            return Ok(());
        }
        self.matching = self.matching.saturating_add(1);
        if self.matching < self.plateau_frames || bank != self.publish_bank { return Ok(()); }
        let rotation = self.rotation.ok_or("route anchor: no retained rotation precedes the publish")?;
        let lag = publish.board_tick - rotation.board_tick;
        require(lag > 0 && lag < self.rotation_period_ticks - self.press_offset_ticks,
            "route anchor: publish is outside the declared rotation phase")?;
        self.witness = Some(RouteAnchorWitness { rotation, publish, bank, levels });
        Ok(())
    }

    fn stop(&mut self, machine: &Machine, stop: &Stop, track_cycles: bool) -> Result<(), String> {
        if self.witness.is_some() && (!track_cycles || stop.address != self.publish_pc.0) { return Ok(()); }
        let origin = Origin { board_tick: machine.session.board.now(), instructions: stop.instructions };
        if stop.address == self.rotation_pc.0 && parse_hex(&stop.lr)? == self.rotation_return.0 {
            self.rotation = Some(origin);
        } else if stop.address == self.publish_pc.0 {
            let bank = stop.registers.get("r5").ok_or("route anchor: publish bank was not sampled")?;
            let mut levels = [0; 4];
            machine.session.board.read_physical(u64::from(self.published_levels.0), &mut levels)?;
            self.publish(origin, Address(parse_hex(bank)?), [read_u16(&levels, 0), read_u16(&levels, 2)])?;
        }
        Ok(())
    }

    fn start_tick(&self) -> Result<u64, String> {
        let witness = self.witness.ok_or("route anchor: no matching publish before the search deadline")?;
        witness.publish.board_tick.checked_add(self.press_offset_ticks).ok_or("route anchor: press tick overflows".into())
    }
}

struct Census<'a> {
    plan: &'a Plan,
    maps: Vec<MemoryMap>,
    points: Vec<PointStats>,
    ranges: Vec<RangeStats>,
    watch_ranges: Vec<RangeStats>,
    dispatch: Vec<DispatchEvent>,
    dispatch_overflow: u64,
    watch: Option<FetchWatch>,
    phase: String,
    milestones: Vec<Milestone>,
    menu_trace: Vec<MenuSample>,
    presses: Vec<PressRow>,
    key_pulses: Vec<Pulse>,
    mode_dial: Option<DialRow>,
    interface: saclac_interface::Stream,
    sites: BTreeSet<u32>,
    context: Option<ContextHistory>,
    diagnostic: Option<DiagnosticState>,
    route_anchor: Option<RouteAnchor>,
    cycle_route: Option<CycleRoute>,
    cycle_start_event: Option<usize>,
    cycle_anchor_deadline: Option<u64>,
    owned_phase: Option<Address>,
    stimuli: Stimuli<Stimulus>,
    /// The cold start and its setup have run, here or before a restored checkpoint.
    prepared: bool,
    /// The NAND holds programmed settings: no first-start screen comes up and none is answered.
    programmed_settings: bool,
}

fn byte_at(machine: &Machine, address: Address) -> Result<u8, String> {
    let mut byte = [0];
    machine.session.board.read_physical(u64::from(address.0), &mut byte)?;
    Ok(byte[0])
}

fn stop_register(stop: &Stop, name: &str) -> Result<u32, String> {
    parse_hex(stop.registers.get(name).ok_or_else(|| format!("Root cycle route: missing {name}"))?)
}

fn acquisition_delivery(machine: &Machine, stop: &Stop, probe: DeliveryProbe) -> Result<bool, String> {
    if stop.address != probe.address().0 { return Ok(false); }
    match probe {
        DeliveryProbe::OwnedCollector(_) => Ok(true),
        DeliveryProbe::StockReceive => {
            if stop_register(stop, "r8")? != 43 { return Ok(false); }
            let mut header = [0; 3];
            machine.session.board.read_memory(stop.core, u64::from(stop_register(stop, "r5")?), &mut header)?;
            Ok(header == [0x87, 0x3b, 45])
        }
    }
}

fn cycle_task_context(machine: &Machine) -> Result<(u32, u32), String> {
    let mut word = [0; 4];
    machine.session.board.read_memory(0, u64::from(CURRENT_TASK), &mut word)?;
    let task = u32::from_le_bytes(word);
    machine.session.board.read_memory(0, u64::from(CONTEXT_DEPTH), &mut word)?;
    Ok((task, u32::from_le_bytes(word)))
}

fn planner_phase(machine: &Machine, probe: PlannerProbe, owned: Option<Address>) -> Result<u8, String> {
    let address = match probe {
        PlannerProbe::Stock => Address(0x016d_8ff0),
        PlannerProbe::OwnedEntry(_) => owned.ok_or("Root cycle route: no planner instance observed")?,
    };
    byte_at(machine, address)
}

impl<'a> Census<'a> {
    fn point_index(&self, address: u32) -> Option<usize> {
        self.plan.points.iter().position(|point| point.address == address)
    }

    fn classes(&self) -> Vec<WatchRange> {
        self.plan.ranges.iter().map(|range| WatchRange {
            start: u64::from(range.start),
            end: u64::from(range.end),
            kinds: WatchKinds::CPU_FETCH,
        }).chain(self.plan.watch.iter().map(|range| WatchRange {
            start: u64::from(range.start),
            end: u64::from(range.end),
            kinds: WatchKinds::CPU_FETCH,
        })).chain(self.plan.interface.iter().flat_map(|plan| plan.classes()))
            .chain(self.diagnostic.iter().flat_map(DiagnosticState::classes))
            .chain(self.cycle_route.iter().flat_map(|_| {
                CycleRoute::bank_domains().map(|(start, end)| WatchRange {
                    start: u64::from(start), end: u64::from(end), kinds: WatchKinds::CPU_READ,
                }).chain([CURRENT_TASK, CONTEXT_DEPTH].into_iter().map(|address| {
                    let address = u64::from(task_cell_physical(address));
                    WatchRange { start: address, end: address + 4, kinds: WatchKinds::CPU_WRITE }
                }))
            })).collect()
    }

    fn restart_watch(&mut self, machine: &Machine) -> Result<(), String> {
        self.record_stores()?;
        let watch = self.watch.take().ok_or("action fetch watch is not active")?;
        watch.end(machine, &self.plan.ranges, &self.plan.watch, &mut self.ranges, &mut self.watch_ranges)?;
        self.interface.restart();
        if let Some(diagnostic) = &mut self.diagnostic { diagnostic.restart(); }
        if let Some(cycle) = &mut self.cycle_route { cycle.restart_watch(); }
        self.watch = Some(FetchWatch::begin(machine, &self.maps, self.classes())?);
        Ok(())
    }

    fn record_stores(&mut self) -> Result<(), String> {
        if let Some(watch) = &self.watch {
            let records = watch.watch.records.borrow();
            let rows = records.rows_since(0)?;
            if let Some(plan) = &self.plan.interface { self.interface.stores(plan, rows, records.violation())?; }
            if let Some(diagnostic) = &mut self.diagnostic { diagnostic.stores(rows)?; }
            if let Some(cycle) = &mut self.cycle_route {
                if let Some(start) = cycle.witness.start {
                    let end = cycle.witness.end.map_or(u64::MAX, |end| end.instructions);
                    cycle.read_rows(rows, start.at.instructions, end)?;
                } else {
                    cycle.skip_reads(rows.len());
                }
            }
        }
        Ok(())
    }

    fn stop(&mut self, machine: &Machine, stops: &[Stop]) -> Result<(), String> {
        self.record_stores()?;
        if let Some(cycle) = self.cycle_route.as_ref().filter(|route| route.witness.start.is_some()) {
            let (task, depth) = cycle_task_context(machine)?;
            cycle.check_task_context(task, depth)?;
        }
        for stop in stops {
            let had_anchor = self.route_anchor.as_ref().is_some_and(|anchor| anchor.witness.is_some());
            if let Some(anchor) = &mut self.route_anchor {
                anchor.stop(machine, stop, self.cycle_route.is_some())?;
            }
            let at = Origin { board_tick: machine.session.board.now(), instructions: stop.instructions };
            if let Some(cycle) = &mut self.cycle_route {
                if !had_anchor && self.route_anchor.as_ref().is_some_and(|anchor| anchor.witness.is_some())
                    && self.cycle_anchor_deadline.is_some_and(|end| at.board_tick <= end) { cycle.anchor(); }
                if stop.address == cycle.enable_entry.0 { cycle.enable(at)?; }
                if stop.address == cycle.wake_callback.0 { cycle.wake(at); }
                if cycle.planner_probe.entry() == Some(Address(stop.address)) {
                    self.owned_phase = Some(Address(stop_register(stop, "r0")? + 0xb));
                }
                if acquisition_delivery(machine, stop, cycle.delivery_probe)? {
                    let bank = self.route_anchor.as_ref().and_then(|anchor| anchor.latest_bank);
                    let phase = cycle.planner_probe;
                    let pass = cycle.pass_address;
                    let owned_phase = self.owned_phase;
                    let acquisition = self.interface.events.iter().rposition(|event| matches!(event.event,
                        saclac_interface::Event::QueueIn { sender: 45, operation: 0x3b87, .. }))
                        .ok_or("Root cycle route: acquisition delivery lacks its queued event")?;
                    let post = AcquisitionPost(self.interface.events[acquisition].instructions);
                    let edge = cycle.delivery(post, at, bank, || byte_at(machine, pass), || planner_phase(machine, phase, owned_phase))?;
                    if edge != Edge::Continue {
                        match edge {
                            Edge::Start => {
                                let (task, depth) = cycle_task_context(machine)?;
                                cycle.task_context(task, depth);
                                self.cycle_start_event = Some(acquisition);
                            }
                            Edge::End => self.interface.events.truncate(acquisition),
                            Edge::Continue => unreachable!(),
                        }
                    }
                }
            }
            if let Some(diagnostic) = &mut self.diagnostic { diagnostic.hit(machine, stop)?; }
            if let Some(plan) = &self.plan.interface {
                let first = self.interface.events.len();
                self.interface.entry(machine, plan, stop)?;
                if let Some(cycle) = &mut self.cycle_route {
                    let pass = cycle.pass_address;
                    for event in &self.interface.events[first..] {
                        cycle.interface(at, &event.event, || byte_at(machine, pass))?;
                    }
                }
            }
            if let Some(dispatch) = &self.plan.dispatch {
                if stop.address == dispatch.trace {
                    if self.dispatch.len() >= DISPATCH_LIMIT {
                        self.dispatch_overflow += 1;
                    } else {
                        let event = dispatch_event(machine, dispatch, stop)?;
                        self.dispatch.push(event);
                    }
                }
            }
            let Some(index) = self.point_index(stop.address) else { continue };
            let register = |name: &str| stop.registers.get(name).and_then(|text| parse_hex(text).ok()).unwrap_or(0);
            let r0 = register("r0");
            let state = if self.plan.points[index].role == Role::Dispatcher {
                require(r0 < 37, "dispatcher entry names no machine")?;
                let address = self.plan.state_base + r0 * 2;
                let mut bytes = [0u8; 2];
                machine.session.board.read_physical(u64::from(address), &mut bytes)
                    .map_err(|error| format!("machine {r0} state: {error}"))?;
                Some(u16::from_le_bytes(bytes))
            } else {
                None
            };
            let context = EntryContext {
                core: stop.core,
                mode: stop.cpsr & 0x1f,
                lr: parse_hex(&stop.lr).unwrap_or(0),
                sp: parse_hex(&stop.sp).unwrap_or(0),
                r0,
                r1: register("r1"),
                r2: register("r2"),
                r3: register("r3"),
                state,
            };
            self.points[index].enter(context, stop.instructions);
        }
        Ok(())
    }

    /// Runs to `deadline`, recording every census stop on the way.
    fn run_to(&mut self, machine: &mut Machine, deadline: Deadline) -> Result<(), String> {
        self.run_until(machine, deadline, |_| false)
    }

    fn run_until(
        &mut self,
        machine: &mut Machine,
        deadline: Deadline,
        done: impl Fn(&Self) -> bool,
    ) -> Result<(), String> {
        while !deadline.reached(machine) && !done(self) {
            let before = machine.instructions();
            require(before < INSTRUCTION_LIMIT, "census instruction bound exceeded")?;
            let before_tick = machine.session.board.now();
            machine.traces.hits.clear();
            let budget = if self.context.is_some() { (INSTRUCTION_LIMIT - before).min(CONTEXT_STEP_INSTRUCTIONS) } else { INSTRUCTION_LIMIT - before };
            let outcome = deadline.run(machine, budget);
            machine.require_running()?;
            require(matches!(outcome, RunOutcome::Stopped | RunOutcome::Completed), "unexpected census run outcome")?;
            if let Some(context) = &mut self.context { context.recorder.end_watch(machine)?; }
            let mut added = BTreeMap::new();
            let mut stops = Vec::new();
            for hit in &machine.traces.hits {
                if let Some(context) = &mut self.context {
                    //Raw hits and pending frames remain continuous across preparation.
                    added.extend(context.observe(machine, hit)?);
                }
                let address = parse_hex(&hit.address)?;
                if !self.sites.contains(&address) { continue; }
                require(hit.instructions == machine.instructions(), "census stop is no longer current")?;
                stops.push(Stop {
                    core: hit.core, address, instructions: hit.instructions,
                    registers: hit.registers.clone(), memory: hit.memory.clone(),
                    sp: hit.sp.clone(), lr: hit.lr.clone(), cpsr: hit.cpsr,
                });
            }
            if let Some(context) = &mut self.context {
                context.recorder.after_hits()?;
                context.recorder.require_owned()?;
                if !added.is_empty() { machine.traces.add_sites(&machine.session, added)?; }
                context.recorder.begin_watch(machine)?;
            }
            if machine.traces.hits.is_empty() && self.context.is_none() {
                require(deadline.reached(machine) || machine.instructions() < INSTRUCTION_LIMIT, "census instruction bound exceeded")?;
                require(deadline.reached(machine), "run ended early without a census stop")?;
            }
            if !stops.is_empty() { self.stop(machine, &stops)?; }
            require(machine.instructions() > before || machine.session.board.now() > before_tick || !machine.traces.hits.is_empty(),
                "census made no progress")?;
            let restart_watch = if let Some(watch) = &self.watch {
                watch_restart_due(machine.instructions() - watch.started, watch.records()?)
            } else {
                false
            };
            if restart_watch { self.restart_watch(machine)?; }
        }
        Ok(())
    }

    fn advance(&mut self, machine: &mut Machine, budget: u64) -> Result<(), String> {
        let end = machine.instructions().checked_add(budget).filter(|end| *end <= INSTRUCTION_LIMIT)
            .ok_or("census instruction bound exceeded")?;
        self.run_to(machine, Deadline::instructions(end))
    }

    /// Runs `budget` instructions on the instruction clock; on the board-tick clock, to the next point's tick.
    fn wait(&mut self, machine: &mut Machine, budget: u64) -> Result<(), String> {
        match self.stimuli.clock() {
            StimulusClock::Instructions => self.advance(machine, budget),
            StimulusClock::BoardTicks => {
                let deadline = self.stimuli.deadline(machine, budget)?;
                self.run_to(machine, deadline)
            }
        }
    }

    /// Runs to the next point's deadline and records it; the caller applies `stimulus` there.
    fn reach(&mut self, machine: &mut Machine, stimulus: Stimulus) -> Result<(), String> {
        let deadline = self.stimuli.deadline(machine, 0)?;
        self.run_to(machine, deadline)?;
        self.stimuli.reach(machine, stimulus)
    }

    /// Calls `probe` before each slice of at most `slice` instructions until it holds or the window
    /// closes: after `cap` instructions on the instruction clock, at the next point's tick on the
    /// board-tick clock. Returns the instruction count it stopped at and whether `probe` held.
    fn poll(
        &mut self,
        machine: &mut Machine,
        cap: u64,
        slice: u64,
        mut probe: impl FnMut(&mut Self, &Machine) -> Result<bool, String>,
    ) -> Result<(u64, bool), String> {
        let start = machine.instructions();
        loop {
            if probe(self, machine)? { return Ok((machine.instructions(), true)); }
            match self.stimuli.clock() {
                StimulusClock::Instructions => {
                    let spent = machine.instructions() - start;
                    if spent >= cap { return Ok((machine.instructions(), false)); }
                    self.advance(machine, (cap - spent).min(slice))?;
                }
                StimulusClock::BoardTicks => {
                    let deadline = self.stimuli.deadline(machine, 0)?;
                    if deadline.reached(machine) { return Ok((machine.instructions(), false)); }
                    self.run_to(machine, deadline.within(machine, slice))?;
                }
            }
        }
    }

    fn hold(&mut self, machine: &mut Machine, hold: Hold) -> Result<(), String> {
        let count = Self::count(machine, hold);
        self.wait(machine, count)
    }

    /// The census runs a bound as instructions: a tick bound as the most its ticks can hold.
    fn count(machine: &Machine, bound: Hold) -> u64 {
        match bound {
            Hold::Instructions(count) => count,
            Hold::BoardTicks(ticks) => machine.hold_bound(ticks),
        }
    }

    fn pulse(&mut self, machine: &mut Machine, key: Key, pulse: KeyPulse) -> Result<Pulse, String> {
        let row = match key.route() {
            None => {
                let gpio = machine.document.firmware.fn_key(&machine.session)?;
                let (pressed, released, settled, debounced) = self.gpio_row(machine, Input::Key(key), gpio, pulse)?;
                Pulse { key, pressed, released, settled, debounced }
            }
            Some(route) => {
                self.reach(machine, Stimulus::Press { input: Input::Key(key) })?;
                let pressed = machine.instructions();
                machine.press(route)?;
                self.hold(machine, pulse.hold)?;
                self.reach(machine, Stimulus::Release { input: Input::Key(key) })?;
                machine.release_key(route)?;
                let released = machine.instructions();
                let release = Self::count(machine, pulse.release);
                let (settled, debounced) = self.poll(machine, release, RELEASE_POLL,
                    |_, machine| machine.document.firmware.released(&machine.session, route))?;
                Pulse { key, pressed, released, settled, debounced }
            }
        };
        self.key_pulses.push(row);
        Ok(row)
    }

    /// Holds a GPIO key down; a stop inside the hold is recorded.
    fn gpio_down(&mut self, machine: &mut Machine, input: Input, gpio: GpioKey, hold: Hold) -> Result<u64, String> {
        let node = machine.document.gpio.clone();
        self.reach(machine, Stimulus::Press { input })?;
        let pressed = machine.instructions();
        machine.session.gpio(&node.0, gpio.port, gpio.pin, gpio.pressed_high)?;
        self.hold(machine, hold)?;
        Ok(pressed)
    }

    /// Releases a GPIO key and waits for the firmware-debounced release byte.
    fn gpio_up(&mut self, machine: &mut Machine, input: Input, gpio: GpioKey, release: u64) -> Result<(u64, u64, bool), String> {
        let node = machine.document.gpio.clone();
        self.reach(machine, Stimulus::Release { input })?;
        machine.session.gpio(&node.0, gpio.port, gpio.pin, !gpio.pressed_high)?;
        let released = machine.instructions();
        let (settled, debounced) = self.poll(machine, release, RELEASE_POLL,
            |_, machine| machine.document.firmware.gpio_released(&machine.session, gpio))?;
        Ok((released, settled, debounced))
    }

    /// Holds and releases a GPIO key, advancing through the census so a stop inside the hold is recorded.
    fn gpio_row(&mut self, machine: &mut Machine, input: Input, gpio: GpioKey, pulse: KeyPulse) -> Result<(u64, u64, u64, bool), String> {
        let pressed = self.gpio_down(machine, input, gpio, pulse.hold)?;
        let release = Self::count(machine, pulse.release);
        let (released, settled, debounced) = self.gpio_up(machine, input, gpio, release)?;
        Ok((pressed, released, settled, debounced))
    }

    fn press_row(&mut self, machine: &mut Machine, kind: PressKind, gpio: GpioKey, pulse: KeyPulse) -> Result<(), String> {
        let (pressed, released, settled, debounced) = self.gpio_row(machine, Input::Gpio(kind), gpio, pulse)?;
        self.presses.push(PressRow { kind, pressed, released, settled, debounced });
        Ok(())
    }

    fn sample_menu(&mut self, machine: &Machine) -> Result<(), String> {
        let counts = machine.session.board.instruction_counts().try_into().ok();
        self.menu_trace.push(MenuSample { instructions: machine.instructions(), menu: Self::menu(machine)?, counts });
        Ok(())
    }

    fn menu(machine: &Machine) -> Result<Option<MenuTriple>, String> {
        Ok(machine.menu()?.map(|menu| MenuTriple { menu: menu.menu_id, setting: menu.setting_id, cursor: menu.cursor }))
    }

    fn endpoint(
        &mut self,
        machine: &Machine,
        pulse: Option<Pulse>,
        expected: MenuTriple,
        first: Option<u64>,
    ) -> Result<(), String> {
        let observed = Self::menu(machine)?;
        let reached = (observed == Some(expected)).then(|| machine.instructions());
        self.milestones.push(Milestone { phase: self.phase.clone(), pulse, expected: Some(expected), first, reached, observed, finished: machine.instructions() });
        require(reached.is_some(), "menu endpoint differs")
    }

    /// Advances `budget` instructions in menu polls, on the board-tick clock to the next point's tick,
    /// recording the first instruction at which the expected menu is observed.
    fn advance_to(&mut self, machine: &mut Machine, budget: u64, expected: MenuTriple) -> Result<Option<u64>, String> {
        let mut first = None;
        let mut spent = 0;
        loop {
            match self.stimuli.clock() {
                StimulusClock::Instructions => {
                    if spent >= budget { break; }
                    let step = (budget - spent).min(MENU_POLL);
                    self.advance(machine, step)?;
                    spent += step;
                }
                StimulusClock::BoardTicks => {
                    let deadline = self.stimuli.deadline(machine, budget)?;
                    if deadline.reached(machine) { break; }
                    self.run_to(machine, deadline.within(machine, MENU_POLL))?;
                }
            }
            if first.is_none() && Self::menu(machine)? == Some(expected) {
                first = Some(machine.instructions());
            }
        }
        Ok(first)
    }

    fn state(&mut self, machine: &mut Machine, pulse: Pulse, expected: MenuTriple) -> Result<(), String> {
        let (at, met) = self.poll(machine, STEP_STATE_CAP, MENU_POLL, |census, machine| {
            census.sample_menu(machine)?;
            Ok(Self::menu(machine)? == Some(expected))
        })?;
        let reached = met.then_some(at);
        if reached.is_some() { self.wait(machine, STEP_SETTLE)?; }
        let observed = Self::menu(machine)?;
        self.milestones.push(Milestone { phase: self.phase.clone(), pulse: Some(pulse), expected: Some(expected), first: reached, reached, observed, finished: machine.instructions() });
        require(reached.is_some() && observed == Some(expected), "menu trajectory state differs")
    }

    /// Runs the cold start and the initial setup. With `open_menu`, the MENU press that opens
    /// the shooting menu follows; the key routes start from the live view before it.
    fn boot(&mut self, machine: &mut Machine, open_menu: bool) -> Result<(), String> {
        if !self.prepared {
            self.prepare_boot(machine)?;
        }
        self.open_menu(machine, open_menu)
    }

    fn prepare_boot(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.prepared = true;
        self.phase = "cold-start".into();
        if self.programmed_settings {
            return self.wait(machine, INITIAL_MENU + SETUP_SETTLE);
        }
        let erased = MenuTriple { menu: 69, setting: 52, cursor: 12 };
        let first = self.advance_to(machine, INITIAL_MENU, erased)?;
        self.endpoint(machine, None, erased, first)?;
        self.phase = "initial-setup".into();
        for key in std::iter::repeat_n(Key::Up, 12).chain([Key::Ok, Key::Ok]) {
            self.pulse(machine, key, KeyPulse::instructions(SETUP_HOLD, SETUP_RELEASE))?;
        }
        self.wait(machine, SETUP_SETTLE)
    }

    fn open_menu(&mut self, machine: &mut Machine, open_menu: bool) -> Result<(), String> {
        if !open_menu { return Ok(()); }
        self.phase = "shooting-menu".into();
        let pulse = self.pulse(machine, Key::Menu, KeyPulse::instructions(SETUP_HOLD, SETUP_RELEASE))?;
        let shooting = MenuTriple { menu: 1, setting: 5, cursor: 2 };
        let first = self.advance_to(machine, SHOOTING_SETTLE, shooting)?;
        self.endpoint(machine, Some(pulse), shooting, first)
    }

    /// Opens the shooting menu at SHOOT WITHOUT LENS, selects ON, commits and closes it.
    fn prepare_no_lens(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.phase = "shoot-without-lens".into();
        let mut pulse = None;
        for _ in 2..LENS_ROW {
            pulse = Some(self.pulse(machine, Key::Down, Key::Down.pulse())?);
        }
        let pulse = pulse.ok_or("SHOOT WITHOUT LENS needs a navigation step")?;
        self.state(machine, pulse, MenuTriple { menu: 1, setting: 5, cursor: LENS_ROW })?;
        let pulse = self.pulse(machine, Key::Right, Key::Right.pulse())?;
        self.state(machine, pulse, MenuTriple { menu: 1, setting: LENS_SETTING, cursor: 1 })?;
        let pulse = self.pulse(machine, Key::Up, Key::Up.pulse())?;
        self.state(machine, pulse, MenuTriple { menu: 1, setting: LENS_SETTING, cursor: LENS_ON_CURSOR })?;
        self.pulse(machine, Key::Ok, Key::Ok.pulse())?;
        self.wait(machine, SETUP_SETTLE)?;
        self.pulse(machine, Key::Back, Key::Back.pulse())?;
        self.wait(machine, SETUP_SETTLE)
    }

    fn half_press(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.phase = "half-press".into();
        let pulse = KeyPulse::instructions(HALF_PRESS_HOLD, HALF_PRESS_RELEASE);
        let gpio = machine.document.firmware.shutter(&machine.session, ShutterStage::Half)?;
        self.press_row(machine, PressKind::HalfPress, gpio, pulse)?;
        self.wait(machine, HALF_PRESS_SETTLE)?;
        self.phase = "half-press-settled".into();
        self.wait(machine, HALF_PRESS_SETTLE)
    }

    fn cycle_half_press(&mut self, machine: &mut Machine, deadline: Deadline) -> Result<(), String> {
        let gpio = machine.document.firmware.shutter(&machine.session, ShutterStage::Half)?;
        let node = machine.document.gpio.clone();
        let input = Input::Gpio(PressKind::HalfPress);
        let pressed = machine.instructions();
        self.stimuli = Stimuli::instructions(machine);
        self.stimuli.reach(machine, Stimulus::Press { input })?;
        machine.session.gpio(&node.0, gpio.port, gpio.pin, gpio.pressed_high)?;
        self.run_until(machine, deadline, |census| census.cycle_route.as_ref().is_some_and(|route| route.witness.release.is_some()))?;
        let released = self.cycle_route.as_ref().and_then(|route| route.witness.release)
            .ok_or("Root cycle route: missed release boundary")?.instructions;
        self.stimuli.reach(machine, Stimulus::Release { input })?;
        machine.session.gpio(&node.0, gpio.port, gpio.pin, !gpio.pressed_high)?;
        self.run_until(machine, deadline, |census| census.cycle_route.as_ref().is_some_and(|route| route.witness.end.is_some()))?;
        let end = self.cycle_route.as_ref().and_then(|route| route.witness.end)
            .ok_or("Root cycle route: missed end boundary")?.instructions;
        self.stimuli.reach(machine, Stimulus::End)?;
        let debounced = machine.document.firmware.gpio_released(&machine.session, gpio)?;
        self.presses.push(PressRow { kind: PressKind::HalfPress, pressed, released, settled: end, debounced });
        self.milestones.push(Milestone {
            phase: "cycle-window-end".into(), pulse: None, expected: None, first: Some(end),
            reached: Some(end), observed: None, finished: end,
        });
        self.record_stores()?;
        self.cycle_route.as_mut().ok_or("Root cycle route: no cycle observer")?.finish();
        Ok(())
    }

    fn full_press(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.phase = "full-press".into();
        let pulse = KeyPulse::instructions(FULL_PRESS_HOLD, FULL_PRESS_RELEASE);
        let gpio = machine.document.firmware.shutter(&machine.session, ShutterStage::Full)?;
        self.press_row(machine, PressKind::FullPress, gpio, pulse)?;
        self.wait(machine, HALF_PRESS_SETTLE)
    }

    /// S1 held, S2 pressed and released, then S1 released.
    fn capture(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.phase = "s1-s2".into();
        let half = machine.document.firmware.shutter(&machine.session, ShutterStage::Half)?;
        let full = machine.document.firmware.shutter(&machine.session, ShutterStage::Full)?;
        let (half_input, full_input) = (Input::Gpio(PressKind::HalfPress), Input::Gpio(PressKind::FullPress));
        let pressed = self.gpio_down(machine, half_input, half, Hold::Instructions(HALF_PRESS_HOLD))?;
        let full_pressed = self.gpio_down(machine, full_input, full, Hold::Instructions(FULL_PRESS_HOLD))?;
        let (full_released, full_settled, full_debounced) = self.gpio_up(machine, full_input, full, FULL_PRESS_RELEASE)?;
        self.presses.push(PressRow { kind: PressKind::FullPress, pressed: full_pressed, released: full_released, settled: full_settled, debounced: full_debounced });
        self.wait(machine, HALF_PRESS_SETTLE)?;
        let (half_released, half_settled, half_debounced) = self.gpio_up(machine, half_input, half, HALF_PRESS_RELEASE)?;
        self.presses.push(PressRow { kind: PressKind::HalfPress, pressed, released: half_released, settled: half_settled, debounced: half_debounced });
        self.wait(machine, HALF_PRESS_SETTLE)
    }

    fn playback(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.phase = "playback".into();
        let gpio = machine.document.firmware.play(&machine.session)?;
        self.press_row(machine, PressKind::Play, gpio, MENU_PULSE)?;
        self.wait(machine, PLAY_SETTLE)
    }

    fn mode_dial(&mut self, machine: &mut Machine) -> Result<(), String> {
        self.phase = "mode-dial".into();
        self.reach(machine, Stimulus::ModeDial { position: ModeDialPosition::M })?;
        let window = machine.set_mode_dial(ModeDialPosition::M)?;
        self.mode_dial = Some(DialRow { position: window.position, low: window.low, high: window.high });
        self.wait(machine, MODE_DIAL_SETTLE)
    }

    /// Runs a session's actions in order: each key or GPIO input is pressed once with the bridge key's
    /// default pulse, each idle runs its seconds of board ticks, and each stop records a milestone.
    fn session(&mut self, machine: &mut Machine, actions: Vec<SessionAction>) -> Result<(), String> {
        self.phase = "session".into();
        for action in actions {
            match action {
                SessionAction::Press(Input::Key(key)) => { self.pulse(machine, key, key.pulse())?; }
                SessionAction::Press(Input::Gpio(kind)) => {
                    let gpio = match kind {
                        PressKind::HalfPress => machine.document.firmware.shutter(&machine.session, ShutterStage::Half)?,
                        PressKind::FullPress => machine.document.firmware.shutter(&machine.session, ShutterStage::Full)?,
                        PressKind::Play => machine.document.firmware.play(&machine.session)?,
                    };
                    self.press_row(machine, kind, gpio, SESSION_GPIO_PULSE)?;
                }
                SessionAction::Idle(seconds) => {
                    let ticks = seconds.checked_mul(SESSION_SECOND_TICKS).ok_or("session idle overflows")?;
                    self.idle_ticks(machine, ticks)?;
                }
                SessionAction::Stop(stop) => {
                    self.reach(machine, Stimulus::Mark { stop: stop.clone() })?;
                    let at = machine.instructions();
                    let observed = Self::menu(machine)?;
                    self.milestones.push(Milestone {
                        phase: stop.clone(), pulse: None, expected: None, first: Some(at), reached: Some(at), observed, finished: at,
                    });
                    self.phase = stop;
                }
            }
        }
        Ok(())
    }

    /// Runs `ticks` board ticks on the instruction clock; on the board-tick clock the next point's
    /// scheduled tick already places what follows.
    fn idle_ticks(&mut self, machine: &mut Machine, ticks: u64) -> Result<(), String> {
        match self.stimuli.clock() {
            StimulusClock::Instructions => {
                let end = machine.session.board.now().checked_add(ticks).ok_or("session idle overflows")?;
                self.run_to(machine, Deadline::board_tick(end))
            }
            StimulusClock::BoardTicks => Ok(()),
        }
    }

    fn scenario(&mut self, machine: &mut Machine, scenario: Scenario, trajectory: Vec<TrajectoryPhase>, session: Vec<SessionAction>) -> Result<(), String> {
        match scenario {
            Scenario::PrepareBoot => self.boot(machine, false),
            Scenario::ColdBoot => self.boot(machine, true),
            Scenario::MenuRoute => {
                self.boot(machine, false)?;
                for phase in trajectory {
                    self.phase = phase.phase.clone();
                    for shape in phase.steps {
                        let step = Step::from(shape);
                        let pulse = self.pulse(machine, step.key, step.key.pulse())?;
                        self.state(machine, pulse, step.expected)?;
                    }
                }
                Ok(())
            }
            Scenario::HalfPress => {
                self.boot(machine, false)?;
                self.half_press(machine)
            }
            Scenario::ShootWithoutLens => {
                self.boot(machine, true)?;
                self.prepare_no_lens(machine)?;
                self.half_press(machine)?;
                self.full_press(machine)
            }
            Scenario::Capture => {
                self.boot(machine, true)?;
                self.prepare_no_lens(machine)?;
                self.capture(machine)
            }
            Scenario::Playback => {
                self.boot(machine, false)?;
                self.playback(machine)
            }
            Scenario::ModeDial => {
                self.boot(machine, false)?;
                self.mode_dial(machine)
            }
            Scenario::Session => {
                self.boot(machine, false)?;
                self.session(machine, session)
            }
        }?;
        self.reach(machine, Stimulus::End)?;
        self.stimuli.require_complete()
    }

    fn point_rows(&self) -> Vec<PointRow<'_>> {
        self.plan.points.iter().zip(&self.points).map(|(point, stats)| PointRow {
            label: &point.label,
            role: point.role,
            machine: point.machine,
            address: Address(point.address),
            entries: stats.entries,
            first: stats.first,
            last: stats.last,
            contexts: counted(&stats.contexts),
            context_overflow: stats.context_overflow,
            callers: counted(&stats.callers),
            caller_overflow: stats.caller_overflow,
        }).collect()
    }

    fn dispatcher(&self) -> Dispatcher {
        let stats = self.plan.points.iter().position(|point| point.role == Role::Dispatcher).map(|index| &self.points[index]);
        match stats {
            Some(stats) => dispatcher_from_contexts(stats.entries, &stats.contexts),
            None => Dispatcher { entries: 0, machines: Vec::new(), states: Vec::new(), rows: Vec::new(), transitions: Vec::new() },
        }
    }

    fn queue43(&self) -> Queue43 {
        let stats = self.plan.points.iter().position(|point| point.role == Role::Producer).map(|index| &self.points[index]);
        let Some(stats) = stats else { return Queue43 { task_id: self.plan.task_id, posts: 0, ops: Vec::new(), callers: Vec::new() } };
        let mut ops: BTreeMap<u32, u64> = BTreeMap::new();
        for (context, count) in &stats.contexts {
            *ops.entry(context.r0).or_default() += count;
        }
        Queue43 { task_id: self.plan.task_id, posts: stats.entries, ops: counted(&ops), callers: counted(&stats.callers) }
    }
}

fn arguments() -> Result<BTreeMap<String, PathBuf>, String> {
    const REQUIRED: [&str; 6] = ["--run", "--update", "--boot-rom", "--sites", "--scenario", "--output"];
    let mut arguments = std::env::args_os().skip(1);
    let mut paths = BTreeMap::new();
    while let Some(flag) = arguments.next() {
        let name = flag.to_str().ok_or(USAGE)?.to_owned();
        let value = arguments.next().ok_or(USAGE)?;
        require(REQUIRED.contains(&name.as_str()) || ["--steps", "--session", "--checkpoints", "--start", "--stimulus-ticks", "--preparation-ticks", "--context-interface", "--route-anchor", "--cycle-route", "--diagnostic", "--committed-nand", "--sd-ram-image", "--installed-dat", "--idle", "--sd-card-image"].contains(&name.as_str()), USAGE)?;
        require(paths.insert(name, PathBuf::from(value)).is_none(), USAGE)?;
    }
    for name in REQUIRED {
        require(paths.contains_key(name), USAGE)?;
    }
    Ok(paths)
}

fn bound(path: &Path) -> Result<(Vec<u8>, Binding), String> {
    let bytes = read(path)?;
    let digest = sha256(&bytes);
    Ok((bytes, Binding { path: path.to_owned(), sha256: digest }))
}

fn parse_scenario(text: &str) -> Result<Scenario, String> {
    Ok(match text {
        "prepare-boot" => Scenario::PrepareBoot,
        "cold-boot" => Scenario::ColdBoot,
        "menu-route" => Scenario::MenuRoute,
        "half-press" => Scenario::HalfPress,
        "shoot-without-lens" => Scenario::ShootWithoutLens,
        "capture" => Scenario::Capture,
        "playback" => Scenario::Playback,
        "mode-dial" => Scenario::ModeDial,
        "session" => Scenario::Session,
        "movie" => return Err("movie: the fujimod-xm1 input API declares no movie key".into()),
        _ => return Err(format!("{text}: unknown scenario")),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ObservationStart { Reset, PostBoot }

fn drive() -> Result<(), String> {
    let paths = arguments()?;
    let output = paths["--output"].clone();
    let scenario = parse_scenario(paths["--scenario"].to_str().ok_or("scenario is not text")?)?;
    let reset_boot = matches!(scenario, Scenario::PrepareBoot | Scenario::ColdBoot);
    require(!reset_boot || !paths.contains_key("--checkpoints"), "--checkpoints is not allowed for reset boot")?;
    let start = match paths.get("--start").and_then(|path| path.to_str()) {
        None if reset_boot => ObservationStart::Reset,
        None | Some("post-boot") => ObservationStart::PostBoot,
        Some("reset") => ObservationStart::Reset,
        Some(_) => return Err("--start must be reset or post-boot".into()),
    };
    require(!reset_boot || start == ObservationStart::Reset, "boot scenarios require --start reset")?;
    require(start != ObservationStart::Reset || !paths.contains_key("--checkpoints"), "--checkpoints is not allowed with --start reset")?;
    require(start == ObservationStart::Reset || !paths.contains_key("--committed-nand") && !paths.contains_key("--sd-ram-image"),
        "--committed-nand and --sd-ram-image require --start reset")?;
    let (committed, committed_binding) = paths.get("--committed-nand").map(|path| bound(path)).transpose()?.unzip();
    let (sd_image, sd_image_binding, sd_input_dat, installed) = match paths.get("--sd-ram-image") {
        Some(directory) => {
            let (installed, installed_binding) = bound(paths.get("--installed-dat").ok_or("--sd-ram-image requires --installed-dat")?)?;
            let (manifest, _) = bound(&directory.join("manifest.json"))?;
            let manifest: serde_json::Value = serde_json::from_slice(&manifest).map_err(|error| format!("SD RAM image manifest: {error}"))?;
            let (image, image_binding) = bound(&directory.join("ffboot.bin"))?;
            let named = |field: &str| manifest[field]["sha256"].as_str().map(str::to_owned);
            require(named("ffboot").as_deref() == Some(image_binding.sha256.as_str()), "ffboot.bin is not the SD image manifest's")?;
            require(named("official_dat").as_deref() == Some(installed_binding.sha256.as_str()),
                "--installed-dat is not the SD image's official DAT")?;
            (Some(RamImage::new(image)?), Some(image_binding), named("input_dat"), Some((installed, installed_binding)))
        }
        None => {
            require(!paths.contains_key("--installed-dat"), "--installed-dat belongs to --sd-ram-image")?;
            (None, None, None, None)
        }
    };
    let (installed, installed_binding) = installed.unzip();
    let idle = paths.get("--idle").map(|text| text.to_str().and_then(|text| text.parse::<u64>().ok()).ok_or("--idle takes an instruction count"))
        .transpose()?;
    require(idle.is_none() || !paths.contains_key("--route-anchor"), "--idle does not follow an anchored route")?;
    let anchored = paths.contains_key("--route-anchor");
    require(!anchored || scenario == Scenario::HalfPress && start == ObservationStart::PostBoot
        && !paths.contains_key("--stimulus-ticks"), "--route-anchor requires a post-boot half-press and replaces --stimulus-ticks")?;
    require(anchored || !paths.contains_key("--cycle-route"), "--cycle-route requires --route-anchor")?;
    let board_clock = paths.contains_key("--stimulus-ticks") || anchored;
    let observed_preparation = board_clock && start == ObservationStart::PostBoot;
    require(!observed_preparation || paths.contains_key("--preparation-ticks"), "board-clock post-boot scenarios require --preparation-ticks")?;
    require(!paths.contains_key("--preparation-ticks") || observed_preparation, "--preparation-ticks requires a board-clock post-boot scenario")?;
    require(!board_clock || paths.contains_key("--context-interface"), "board-clock observations require --context-interface for continuous pending-context history")?;
    require(!paths.contains_key("--context-interface") || board_clock, "--context-interface requires a board-clock observation")?;
    let (run_bytes, run_binding) = bound(&paths["--run"])?;
    let (dat, dat_binding) = bound(&paths["--update"])?;
    require(sd_input_dat.as_ref().is_none_or(|input| *input == dat_binding.sha256), "the SD RAM image is not built from --update")?;
    let (rom, rom_binding) = bound(&paths["--boot-rom"])?;
    let (sites_bytes, sites_binding) = bound(&paths["--sites"])?;
    let (cycle_route, cycle_binding) = if let Some(path) = paths.get("--cycle-route") {
        let (bytes, binding) = bound(path)?;
        (Some(CycleRoute::parse(&bytes, &dat_binding)?), Some(binding))
    } else { (None, None) };
    let plan = load_sites(&sites_bytes)?;
    let (trajectory, trajectory_binding) = match (scenario, paths.get("--steps")) {
        (Scenario::MenuRoute, Some(path)) => {
            let (bytes, binding) = bound(path)?;
            let trajectory: Trajectory = serde_json::from_slice(&bytes).map_err(|error| format!("trajectory: {error}"))?;
            require(!trajectory.before_unload.is_empty(), "trajectory has no phase")?;
            (trajectory, Some(binding))
        }
        (Scenario::MenuRoute, None) => return Err("menu-route needs --steps".into()),
        (_, Some(_)) => return Err("--steps belongs to menu-route only".into()),
        (_, None) => (Trajectory { before_unload: Vec::new() }, None),
    };
    let phases = trajectory.before_unload;
    let (session_actions, session_binding) = match (scenario, paths.get("--session")) {
        (Scenario::Session, Some(path)) => {
            let (bytes, binding) = bound(path)?;
            (parse_session(&bytes)?, Some(binding))
        }
        (Scenario::Session, None) => return Err("session needs --session".into()),
        (_, Some(_)) => return Err("--session belongs to session only".into()),
        (_, None) => (Vec::new(), None),
    };
    let (anchor, mut schedule, schedule_binding) = match paths.get("--route-anchor").or_else(|| paths.get("--stimulus-ticks")) {
        Some(path) => {
            let (bytes, binding) = bound(path)?;
            let anchor = if anchored { Some(RouteAnchor::parse(&bytes)?) } else { None };
            (anchor, Some(TickSchedule::<Stimulus>::parse(&bytes)?), Some(binding))
        }
        None => (None, None, None),
    };
    let (preparation_schedule, preparation_binding) = match paths.get("--preparation-ticks") {
        Some(path) => {
            let (bytes, binding) = bound(path)?;
            (Some(TickSchedule::<Stimulus>::parse(&bytes)?), Some(binding))
        }
        None => (None, None),
    };
    let (context_bytes, context_binding) = match paths.get("--context-interface") {
        Some(path) => { let (bytes, binding) = bound(path)?; (Some(bytes), Some(binding)) }
        None => (None, None),
    };
    let (diagnostic, diagnostic_binding) = match paths.get("--diagnostic") {
        Some(path) => {
            let (bytes, binding) = bound(path)?;
            let mut diagnostic = DiagnosticState::new(load_diagnostic(&bytes)?, &output);
            diagnostic.capture_dumps = !anchored;
            (Some(diagnostic), Some(binding))
        }
        None => (None, None),
    };
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let (executable_bytes, executable_binding) = bound(&executable)?;
    let boot_identity = BootIdentity::new(&run_bytes, &dat, &rom, &[], None,
        b"saclac-post-setup-liveview-v1:80m;up12-ok-ok:8m-8m;settle40m")
        .with_emulator_binary(&executable_bytes);
    std::fs::create_dir(&output).map_err(|error| format!("{}: {error}", output.display()))?;

    fujimod_emulator_exr2_board::register_board_builder();
    fujimod_emulator_models::register();
    let document = RunDocument::parse(&run_bytes)?;
    let maps = run::memory_maps(&document)?;
    let flash = ValidatedUpdate(installed.unwrap_or(dat));
    let mut session = run::open(&document, &flash, &rom)?;
    session.board.set_execution_policy(document.execution_policy.into())?;
    if let Some(bytes) = &committed {
        CommittedImage::parse(bytes)?.apply_owned(&mut session, &document.nand, run::nand_base(&document, &flash)?.as_ref())?;
    }
    let mut machine = Machine::new(document, session)?;
    let mut card_binding = None;
    if let Some(path) = paths.get("--sd-card-image") {
        let card = fujimod_xm1::bridge::load_card(&run_bytes, path, fujimod_xm1::sd_host::Backing::Sparse)?;
        card_binding = Some(Binding { path: path.clone(), sha256: card.image.sha256.clone() });
        machine.insert_card(card)?;
    }
    let mut substitution = sd_image.as_ref().map(|image| Substitution::begin(&mut machine, image)).transpose()?;
    let mut checkpoint = None;
    let context = context_bytes.as_deref().map(|bytes| ContextHistory::new(bytes, &output,
        if reset_boot || observed_preparation { ContextPhase::Boot } else { ContextPhase::Route })).transpose()?;
    let mut sites: BTreeMap<u32, String> = plan.points.iter().map(|point| (point.address, SITE_LABEL.to_owned())).collect();
    if let Some(dispatch) = &plan.dispatch { sites.insert(dispatch.trace, SITE_LABEL.to_owned()); }
    if let Some(interface) = &plan.interface {
        sites.extend(interface.sites().into_iter().map(|address| (address, SITE_LABEL.to_owned())));
    }
    if let Some(route) = &cycle_route {
        require(sites.contains_key(&route.wake_callback.0) && plan.interface.is_some(), "Root cycle route: missing wake observation")?;
        sites.insert(route.enable_entry.0, SITE_LABEL.to_owned());
        sites.insert(route.delivery_probe.address().0, SITE_LABEL.to_owned());
        if let Some(entry) = route.planner_probe.entry() { sites.insert(entry.0, SITE_LABEL.to_owned()); }
    }
    if let Some(diagnostic) = &diagnostic {
        for site in &diagnostic.plan.sites {
            require(sites.insert(site.address.0, SITE_LABEL.to_owned()).is_none(), "diagnostic: a site overlaps another trace site")?;
        }
        if let Some(calls) = &diagnostic.plan.retained_calls {
            for address in calls.sites() { sites.entry(address.0).or_insert_with(|| SITE_LABEL.to_owned()); }
        }
    }
    if let Some(anchor) = &anchor {
        for address in [anchor.publish_pc, anchor.rotation_pc] {
            sites.insert(address.0, SITE_LABEL.to_owned());
        }
    }

    let mut census = Census {
        points: plan.points.iter().map(|_| PointStats::default()).collect(),
        ranges: plan.ranges.iter().map(|_| RangeStats::default()).collect(),
        watch_ranges: plan.watch.iter().map(|_| RangeStats::default()).collect(),
        dispatch: Vec::new(),
        dispatch_overflow: 0,
        maps,
        plan: &plan,
        watch: None,
        phase: String::new(),
        milestones: Vec::new(),
        menu_trace: Vec::new(),
        presses: Vec::new(),
        key_pulses: Vec::new(),
        mode_dial: None,
        interface: saclac_interface::Stream::default(),
        sites: sites.keys().copied().collect(),
        context,
        diagnostic,
        route_anchor: None,
        cycle_route,
        cycle_start_event: None,
        cycle_anchor_deadline: None,
        owned_phase: None,
        stimuli: Stimuli::instructions(&machine),
        prepared: false,
        programmed_settings: committed.is_some(),
    };
    let setup = if start == ObservationStart::PostBoot && !observed_preparation {
        let root = paths.get("--checkpoints").map(PathBuf::as_path).unwrap_or_else(|| Path::new(SHARED_STORE));
        post_boot(&mut machine, &boot_identity, root, |machine| census.prepare_boot(machine)).map(|receipt| {
            checkpoint = Some(receipt);
            census.prepared = true;
            census.milestones.clear();
            census.menu_trace.clear();
            census.key_pulses.clear();
        })
    } else { Ok(()) };
    let observation_start_instructions = machine.instructions();
    let reused_instructions = checkpoint.as_ref().filter(|receipt| receipt.lookup == fujimod_xm1::checkpoint::CacheLookup::Hit)
        .map_or(0, |receipt| receipt.record.instructions);
    let anchored_schedule = if anchored { schedule.take() } else { None };
    census.stimuli = match (preparation_schedule, schedule) {
        (Some(preparation), Some(route)) => {
            require(machine.instructions() == 0 && machine.session.board.now() == 0, "observed preparation must start from reset")?;
            Stimuli::board_ticks(&machine, preparation.followed_by(route)?)
        }
        (Some(preparation), None) => Stimuli::board_ticks(&machine, preparation),
        (None, Some(schedule)) => Stimuli::board_ticks(&machine, schedule),
        (None, None) => Stimuli::instructions(&machine),
    };
    machine.traces.bound_full_registers(NonZeroUsize::new(2).ok_or("zero hit bound")?);
    machine.traces.stop_labels = [SITE_LABEL.to_owned(), "pending-context".into(), "time-return".into()].into_iter().collect();
    let mut site_reads = BTreeMap::new();
    if let Some(dispatch) = &plan.dispatch {
        let machines = u64::from(dispatch.machines);
        site_reads.insert(dispatch.trace, vec![
            SiteRead::Absolute([u64::from(dispatch.cell_tables), machines * 4]),
            SiteRead::Absolute([u64::from(dispatch.action_tables), machines * 4]),
            SiteRead::Absolute([u64::from(dispatch.state_counts), machines * 2]),
            SiteRead::Absolute([u64::from(dispatch.rows), machines * 2]),
            SiteRead::Absolute([u64::from(dispatch.states), machines * 2]),
        ]);
    }
    if let Some(diagnostic) = &census.diagnostic {
        let reads = diagnostic.site_reads();
        for site in &diagnostic.plan.sites { site_reads.insert(site.address.0, reads.clone()); }
    }
    machine.traces.site_reads = site_reads;
    if let Some(context) = &census.context {
        for address in context.recorder.site_addresses() { sites.entry(address).or_insert_with(|| "pending-context".into()); }
    }
    let mut preparation = None;
    let mut route_origin = Origin { board_tick: machine.session.board.now(), instructions: machine.instructions() };
    let observed = (|| -> Result<(), String> {
        setup?;
        if let Some(context) = &mut census.context {
            machine.traces.arm_with_task_capture(&machine.session, sites, TaskCapture::Logical)?;
            context.recorder.begin_watch(&machine)?;
        } else {
            machine.traces.arm(&machine.session, sites)?;
        }
        census.watch = Some(FetchWatch::begin(&machine, &census.maps, census.classes())?);
        let mut cycle_deadline = None;
        if observed_preparation {
            let origin = Origin { board_tick: machine.session.board.now(), instructions: machine.instructions() };
            census.prepare_boot(&mut machine)?;
            census.reach(&mut machine, Stimulus::End)?;
            if let Some(anchor) = anchor {
                census.stimuli.require_complete()?;
                let end = machine.session.board.now().checked_add(anchor.search_ticks)
                    .ok_or("route anchor: search deadline overflows")?;
                census.route_anchor = Some(anchor);
                if let Some(cycle) = &census.cycle_route {
                    census.cycle_anchor_deadline = Some(end);
                    let deadline = Deadline::board_tick(end.checked_add(cycle.timeout_ticks).ok_or("Root cycle route: deadline overflows")?);
                    census.run_until(&mut machine, deadline, |census| census.cycle_start_event.is_some())?;
                    census.cycle_route.as_ref().ok_or("Root cycle route: no cycle observer")?.require_started()?;
                    cycle_deadline = Some(deadline);
                } else {
                    census.run_until(&mut machine, Deadline::board_tick(end),
                        |census| census.route_anchor.as_ref().is_some_and(|anchor| anchor.witness.is_some()))?;
                    let start = census.route_anchor.as_ref().ok_or("route anchor: absent search")?.start_tick()?;
                    census.run_to(&mut machine, Deadline::board_tick(start))?;
                    census.stimuli = Stimuli::board_ticks(&machine, anchored_schedule.ok_or("route anchor: absent schedule")?);
                }
            }
            census.record_stores()?;
            let history = census.context.as_mut().ok_or("observed preparation lacks pending context")?;
            history.recorder.end_watch(&machine)?;
            history.recorder.after_hits()?;
            let context = history.recorder.boundary();
            let raw_events = history.raw_events;
            history.recorder.begin_watch(&machine)?;
            history.phase_start = history.raw_events;
            history.phase = ContextPhase::Route;
            preparation = Some(PreparationReceipt {
                origin, boundary: Origin { board_tick: machine.session.board.now(), instructions: machine.instructions() },
                interface_events: census.interface.events.len(), raw_events, context,
            });
            if anchored {
                if let Some(start) = census.cycle_start_event.take() {
                    census.interface.events.drain(..start);
                } else {
                    census.interface.events.clear();
                }
                if let Some(diagnostic) = &mut census.diagnostic { diagnostic.capture_dumps = true; }
            }
        }
        route_origin = Origin { board_tick: machine.session.board.now(), instructions: machine.instructions() };
        if let Some(diagnostic) = &mut census.diagnostic {
            diagnostic.begin_route(route_origin.instructions);
        }
        match cycle_deadline {
            Some(deadline) => census.cycle_half_press(&mut machine, deadline),
            None => census.scenario(&mut machine, scenario, phases, session_actions).and_then(|()| match idle {
                Some(budget) => {
                    census.phase = "idle".into();
                    census.wait(&mut machine, budget)
                }
                None => Ok(()),
            }),
        }
    })();
    let interface_end = census.record_stores();
    let ended = match census.watch.take() {
        Some(watch) => watch.end(&machine, &plan.ranges, &plan.watch, &mut census.ranges, &mut census.watch_ranges),
        None => Ok(()),
    };
    let context_end = match &mut census.context {
        Some(context) => context.recorder.end_watch(&machine).and_then(|()| context.finish()).map(Some),
        None => Ok(None),
    };
    let (context, context_error) = match context_end {
        Ok(context) => (context, None),
        Err(error) => (None, Some(error)),
    };
    let (task_stack, task_stack_error) = match census.plan.task_stack.as_ref().map(|read| read.snapshot(&machine, &census.maps)).transpose() {
        Ok(snapshot) => (snapshot, None),
        Err(error) => (None, Some(error)),
    };
    let sd_end = substitution.take().map(|open| open.finish(&machine, &output.join("sd-ram-image.json"))).transpose()
        .map_err(|error| format!("SD RAM image receipt: {error}"));
    let error = observed.err().or(interface_end.err()).or(ended.err()).or(context_error).or(task_stack_error).or(sd_end.err());
    let inputs = [Some(run_binding), Some(dat_binding), Some(rom_binding), Some(sites_binding), trajectory_binding, session_binding, schedule_binding,
        cycle_binding, preparation_binding, context_binding, diagnostic_binding, committed_binding, installed_binding, card_binding, Some(executable_binding)]
        .into_iter().flatten().collect();
    let report = Report {
        schema: if census.diagnostic.is_some() { 6 } else { 5 },
        scenario,
        checkpoint,
        inputs,
        limits: Limits {
            sites: SITE_LIMIT, contexts: CONTEXT_LIMIT, callers: CALLER_LIMIT, addresses: ADDRESS_LIMIT,
            instructions: INSTRUCTION_LIMIT, watch_rows: WATCH_LIMIT, segment_instructions: SEGMENT_INSTRUCTIONS,
            context_hits_per_phase: CONTEXT_HIT_LIMIT,
        },
        instructions: machine.instructions(),
        observation_start_instructions,
        executed_instructions: machine.instructions() - reused_instructions,
        counts: machine.session.board.instruction_counts().try_into().ok(),
        route_origin,
        route_anchor: census.route_anchor.as_ref().and_then(|anchor| anchor.witness),
        cycle_window: census.cycle_route.as_ref().map(|route| &route.witness),
        preparation,
        sd_ram_image: sd_image_binding,
        context,
        stimuli: census.stimuli.receipt(),
        milestones: &census.milestones,
        menu_trace: &census.menu_trace,
        presses: &census.presses,
        key_pulses: &census.key_pulses,
        mode_dial: census.mode_dial,
        points: census.point_rows(),
        dispatcher: census.dispatcher(),
        queue43: census.queue43(),
        action_ranges: census.plan.ranges.iter().zip(&census.ranges).map(|(range, stats)| RangeRow {
            machine: range.machine,
            start: Address(range.start),
            end: Address(range.end),
            fetches: stats.fetches,
            addresses: counted(&stats.addresses),
            address_overflow: stats.address_overflow,
        }).collect(),
        dispatch: census.plan.dispatch.as_ref().map(|_| DispatchTrace {
            events: census.dispatch.clone(),
            overflow: census.dispatch_overflow,
        }),
        watch: census.plan.watch.iter().zip(&census.watch_ranges).map(|(range, stats)| WatchRow {
            label: range.label.clone(),
            start: Address(range.start),
            end: Address(range.end),
            fetches: stats.fetches,
            addresses: counted(&stats.addresses),
            address_overflow: stats.address_overflow,
        }).collect(),
        interface: &census.interface,
        task_stack,
        diagnostic: census.diagnostic.as_ref().map(DiagnosticState::report),
        error: error.clone(),
        machine_failure: machine.failure.clone(),
    };
    write(&output.join("census.json"), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    match error { Some(error) => Err(error), None => Ok(()) }
}

/// The schedule of a census receipt's points, with each point after a release at least
/// `SCANNED_HOLD_TICKS` after it.
fn schedule_from_receipt(bytes: &[u8]) -> Result<TickSchedule<Stimulus>, String> {
    #[derive(Deserialize)]
    struct Receipt<'a> {
        #[serde(borrow)]
        stimuli: &'a serde_json::value::RawValue,
    }
    let receipt: Receipt = serde_json::from_slice(bytes).map_err(|error| format!("census receipt: {error}"))?;
    Ok(TickSchedule::parse(receipt.stimuli.get().as_bytes())?
        .widened(SCANNED_HOLD_TICKS, |stimulus| matches!(stimulus, Stimulus::Release { .. })))
}

fn write_schedule(census: &Path, output: &Path) -> Result<(), String> {
    let schedule = schedule_from_receipt(&read(census)?)?;
    write(output, &serde_json::to_vec_pretty(&schedule).map_err(|error| error.to_string())?)
}

/// A session's board-tick schedule, built in board time with no instruction-clocked run: the first
/// action at `start`, each idle advancing its seconds, each press held and given its release budget
/// as the RAM-push bridge's default pulse does (an ADC key's `key_pulse`, a GPIO input
/// `SESSION_GPIO_PULSE`), the next action after that budget, each stop a mark, and the end at the
/// last action's tick. The bridge's render-gated settle after a key is not modelled.
fn session_schedule(actions: &[SessionAction], start: u64) -> Result<TickSchedule<Stimulus>, String> {
    let mut tick = start;
    let mut points = Vec::new();
    let mut point = |stimulus: Stimulus, tick: u64| points.push(serde_json::json!({"stimulus": stimulus, "tick": tick}));
    for action in actions {
        match action {
            SessionAction::Press(input) => {
                let pulse = match input { Input::Key(key) => key.pulse(), Input::Gpio(_) => SESSION_GPIO_PULSE };
                let (Hold::BoardTicks(hold), Hold::BoardTicks(release)) = (pulse.hold, pulse.release) else {
                    return Err(format!("session schedule: {input:?} has an instruction-clocked pulse"));
                };
                point(Stimulus::Press { input: *input }, tick);
                let released = tick.checked_add(hold).ok_or("session schedule overflows")?;
                point(Stimulus::Release { input: *input }, released);
                tick = released.checked_add(release).ok_or("session schedule overflows")?;
            }
            SessionAction::Idle(seconds) => {
                tick = seconds.checked_mul(SESSION_SECOND_TICKS).and_then(|ticks| tick.checked_add(ticks))
                    .ok_or("session schedule overflows")?;
            }
            SessionAction::Stop(stop) => point(Stimulus::Mark { stop: stop.clone() }, tick),
        }
    }
    point(Stimulus::End, tick);
    TickSchedule::parse(&serde_json::to_vec(&serde_json::json!({"points": points})).map_err(|error| error.to_string())?)
}

fn write_session_schedule(session: &Path, start: &std::ffi::OsStr, output: &Path) -> Result<(), String> {
    let start = start.to_str().and_then(|text| text.parse::<u64>().ok()).ok_or("session-schedule takes the first action's board tick")?;
    let schedule = session_schedule(&parse_session(&read(session)?)?, start)?;
    write(output, &serde_json::to_vec_pretty(&schedule).map_err(|error| error.to_string())?)
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match arguments.as_slice() {
        [command, census, output] if command == "schedule" => write_schedule(Path::new(census), Path::new(output)),
        [command, session, start, output] if command == "session-schedule" => write_session_schedule(Path::new(session), start, Path::new(output)),
        _ => drive(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("saclac-census: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANCHORED_SCHEDULE: &[u8] = br#"{
        "schema":1,"publish_pc":"0x1000","published_levels":"0x2000","publish_bank":"0x3000",
        "rotation_pc":"0x4000","rotation_return":"0x5000","rotation_period_ticks":40,
        "plateau_levels":[333,900],"plateau_frames":2,"search_ticks":160,"press_offset_ticks":5,
        "points":[{"stimulus":{"action":"end"},"tick":0}]
    }"#;

    #[test]
    fn the_same_anchored_schedule_starts_on_each_roles_eligible_frame() {
        let clocks = |offset: u64| {
            let at = |local: u64| Origin { board_tick: offset + local, instructions: 3 * local };
            let mut anchor = RouteAnchor::parse(ANCHORED_SCHEDULE).unwrap();
            anchor.rotation = Some(at(10));
            anchor.publish(at(30), Address(0x3000), [333, 900]).unwrap();
            anchor.rotation = Some(at(40));
            anchor.publish(at(50), Address(0x3004), [333, 900]).unwrap();
            assert!(anchor.start_tick().is_err());
            anchor.rotation = Some(at(60));
            anchor.publish(at(70), Address(0x3000), [333, 900]).unwrap();
            (anchor.start_tick().unwrap(), TickSchedule::<Stimulus>::parse(ANCHORED_SCHEDULE).unwrap())
        };
        let (stock, stock_schedule) = clocks(500);
        let (owned, owned_schedule) = clocks(550);
        assert_eq!((stock, owned), (575, 625));
        assert_eq!(stock_schedule, owned_schedule);
    }

    #[test]
    fn missing_plateau_or_incomparable_first_publish_refuses_the_start() {
        let at = |board_tick| Origin { board_tick, instructions: 0 };
        let mut anchor = RouteAnchor::parse(ANCHORED_SCHEDULE).unwrap();
        anchor.rotation = Some(at(100));
        anchor.publish(at(110), Address(0x3000), [333, 900]).unwrap();
        anchor.publish(at(115), Address(0x3000), [332, 900]).unwrap();
        anchor.publish(at(120), Address(0x3000), [333, 900]).unwrap();
        assert!(anchor.start_tick().is_err());
        assert!(anchor.publish(at(138), Address(0x3000), [333, 900]).is_err());
        assert!(anchor.start_tick().is_err());
    }

    #[test]
    fn lowest_write_preserves_the_first_deepest_store_after_each_boundary() {
        let plan = load_diagnostic(br#"{
            "schema":1,"sites":[{"label":"return","address":"0x1000"}],"reads":[],
            "writes":[{"label":"stack","start":"0x2000","end":"0x2200"}],"lowest_after":"return"
        }"#).unwrap();
        let write = |physical, instructions, source|
            serde_json::json!({"source": source, "physical": physical, "instructions": instructions, "size": 4});
        let mut state = DiagnosticState::new(plan, Path::new("."));
        state.stores(&[write(0x2000, 8, "cpu-write")]).unwrap();
        state.mark_site(Address(0x1000), 10);
        state.mark_site(Address(0x1000), 20);
        state.restart();
        state.stores(&[write(0x2040, 11, "cpu-write")]).unwrap();
        state.begin_route(30);
        state.restart();
        state.stores(&[write(0x20a0, 31, "cpu-write"), write(0x2000, 32, "host-write"),
            write(0x2040, 33, "cpu-write"), write(0x2040, 34, "cpu-write")]).unwrap();
        let report = serde_json::to_value(state.report()).unwrap();
        assert_eq!(report["lowest"]["post_site"]["row"], write(0x2040, 11, "cpu-write"));
        assert_eq!(report["lowest"]["route"]["row"], write(0x2040, 33, "cpu-write"));
        assert_eq!(report["write_overflow"], 0);
    }

    fn sites(state_base: Option<&str>, schema: u32) -> Vec<u8> {
        let mut points = vec![
            serde_json::json!({"address": "0x00001000", "label": "task-entry", "role": "actor"}),
            serde_json::json!({"address": "0x00001004", "label": "queue-43-producer", "role": "producer"}),
            serde_json::json!({"address": "0x00001008", "label": "dispatcher", "role": "dispatcher"}),
        ];
        for machine in 0..37u8 {
            points.push(serde_json::json!({
                "address": format!("{:#x}", 0x2000 + u32::from(machine) * 4),
                "label": format!("row-{machine:02}"),
                "role": "row",
                "machine": machine,
            }));
        }
        let ranges: Vec<_> = (0..37u8).map(|machine| {
            let start = 0x10000 + u32::from(machine) * 0x100;
            serde_json::json!({"machine": machine, "start": format!("{start:#x}"), "end": format!("{:#x}", start + 0x100)})
        }).collect();
        let mut document = serde_json::json!({"schema": schema, "task_id": 43, "points": points, "action_ranges": ranges});
        if let Some(base) = state_base {
            document["state_base"] = serde_json::json!(base);
        }
        serde_json::to_vec(&document).unwrap()
    }

    #[test]
    fn invalid_sites_layouts_are_refused() {
        assert!(load_sites(&sites(None, 2)).is_err(), "a sites file without a state base is refused");
        assert!(load_sites(&sites(Some("0x0169d4b5"), 2)).is_err(), "an odd state base is refused");
        assert!(load_sites(&sites(Some("0x0169d4b4"), 1)).is_err(), "schema 1 is refused");
    }

    #[test]
    fn diagnostic_plan_bounds_sites_reads_and_write_ranges() {
        let valid = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sites": [{"label": "compare", "address": "0x00001000"}],
            "reads": [{"label": "capacity", "address": "0x40002000", "bytes": 4}],
            "writes": [{"label": "capacity-writes", "start": "0x00002000", "end": "0x00002004"}],
        })).unwrap();
        let plan = load_diagnostic(&valid).unwrap();
        assert_eq!(plan.sites[0].address.0, 0x1000);
        assert_eq!(plan.reads[0].address.0, 0x4000_2000);
        assert_eq!((plan.writes[0].start.0, plan.writes[0].end.0), (0x2000, 0x2004));

        let overlapping = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sites": [],
            "reads": [],
            "writes": [
                {"label": "first", "start": "0x00002000", "end": "0x00002008"},
                {"label": "second", "start": "0x00002004", "end": "0x0000200c"}
            ],
        })).unwrap();
        assert!(load_diagnostic(&overlapping).is_err());

        let dumping = |site: &str, register: &str, ranges: serde_json::Value| serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sites": [{"label": "capture", "address": "0x00001000"}],
            "reads": [],
            "writes": [{"label": "level", "start": "0x00002000", "end": "0x00002004"}],
            "dumps": [{"label": "state", "site": site, "when": {"register": register, "value": "0x0"}, "ranges": ranges}],
        })).unwrap();
        let plan = load_diagnostic(&dumping("capture", "r0", serde_json::json!([
            {"start": "0x00900000", "end": "0x00a00000"}, {"start": "0x01690000", "end": "0x01710000"}]))).unwrap();
        assert_eq!((plan.dumps[0].site.0, plan.dumps[0].ranges.len()), (0x1000, 2));
        let one = serde_json::json!([{"start": "0x00900000", "end": "0x00900100"}]);
        assert!(load_diagnostic(&dumping("absent", "r0", one.clone())).is_err(), "a dump at an undeclared site is refused");
        assert!(load_diagnostic(&dumping("capture", "sp", one)).is_err(), "a condition on an unread register is refused");
        assert!(load_diagnostic(&dumping("capture", "r0", serde_json::json!([{"start": "0x00000000", "end": "0x01000004"}]))).is_err(),
            "a dump over its byte bound is refused");
        assert!(load_diagnostic(&dumping("capture", "r0", serde_json::json!([
            {"start": "0x00900000", "end": "0x00900100"}, {"start": "0x009000fc", "end": "0x00900200"}]))).is_err(),
            "overlapping dump ranges are refused");
    }

    fn context(machine: u32, row: u32, state: Option<u16>) -> EntryContext {
        EntryContext { core: 0, mode: 0x13, lr: 0, sp: 0, r0: machine, r1: row, r2: 0, r3: 0, state }
    }

    #[test]
    fn dispatcher_groups_machine_state_and_row() {
        let mut contexts = BTreeMap::new();
        contexts.insert(context(12, 0xab, Some(5)), 2);
        contexts.insert(context(12, 0xab, Some(6)), 1);
        contexts.insert(context(8, 0xbc, Some(0)), 4);
        let dispatcher = dispatcher_from_contexts(7, &contexts);
        assert_eq!(dispatcher.entries, 7);
        assert_eq!(dispatcher.machines, vec![Counted { key: 8, count: 4 }, Counted { key: 12, count: 3 }]);
        assert_eq!(dispatcher.states, vec![
            Counted { key: (8, 0), count: 4 },
            Counted { key: (12, 5), count: 2 },
            Counted { key: (12, 6), count: 1 },
        ]);
        assert_eq!(dispatcher.rows, vec![Counted { key: (8, 0xbc), count: 4 }, Counted { key: (12, 0xab), count: 3 }]);
        assert_eq!(dispatcher.transitions, vec![
            Counted { key: (8, 0, 0xbc), count: 4 },
            Counted { key: (12, 5, 0xab), count: 2 },
            Counted { key: (12, 6, 0xab), count: 1 },
        ]);
    }

    #[test]
    fn dense_fetches_rotate_before_the_instruction_boundary() {
        assert!(!watch_restart_due(SEGMENT_INSTRUCTIONS - 1, WATCH_ROTATE_ROWS - 1));
        assert!(watch_restart_due(SEGMENT_INSTRUCTIONS - 1, WATCH_ROTATE_ROWS));
        assert!(watch_restart_due(SEGMENT_INSTRUCTIONS, 0));
    }

    #[test]
    fn unsupported_scenarios_are_refused() {
        assert!(parse_scenario("movie").is_err());
        assert!(parse_scenario("still").is_err());
    }

    #[test]
    fn a_receipt_stimulus_section_is_a_schedule_of_census_stimuli() {
        let points = [
            Stimulus::Press { input: Input::Key(Key::Down) },
            Stimulus::Release { input: Input::Key(Key::Fn) },
            Stimulus::Press { input: Input::Gpio(PressKind::HalfPress) },
            Stimulus::ModeDial { position: ModeDialPosition::M },
            Stimulus::Mark { stop: "menu-2".into() },
            Stimulus::End,
        ];
        let section = serde_json::json!({
            "clock": "instructions",
            "origin": {"board_tick": 7, "instructions": 9},
            "points": points.iter().enumerate().map(|(tick, stimulus)| serde_json::json!({
                "stimulus": stimulus, "tick": tick * 1_000, "instructions": tick * 24_000,
            })).collect::<Vec<_>>(),
        });
        assert_eq!(section["points"][0]["stimulus"], serde_json::json!({"action": "press", "input": "down"}));
        assert_eq!(section["points"][2]["stimulus"], serde_json::json!({"action": "press", "input": "half-press"}));
        assert_eq!(section["points"][4]["stimulus"], serde_json::json!({"action": "mark", "stop": "menu-2"}));
        assert_eq!(section["points"][5]["stimulus"], serde_json::json!({"action": "end"}));
        let schedule = TickSchedule::<Stimulus>::parse(&serde_json::to_vec(&section).unwrap()).unwrap();
        let reparsed = serde_json::json!({"points": points.iter().enumerate().map(|(tick, stimulus)| serde_json::json!({
            "stimulus": stimulus, "tick": tick * 1_000,
        })).collect::<Vec<_>>()});
        for stimulus in &points {
            assert_eq!(&serde_json::from_value::<Stimulus>(serde_json::to_value(stimulus).unwrap()).unwrap(), stimulus);
        }
        assert_eq!(schedule, TickSchedule::parse(&serde_json::to_vec(&reparsed).unwrap()).unwrap());
    }

    #[test]
    fn a_schedule_from_a_receipt_leaves_a_scanned_hold_after_each_release() {
        let down = |action: &str, tick: u64| serde_json::json!({"stimulus": {"action": action, "input": "down"}, "tick": tick, "instructions": 0});
        let receipt = serde_json::json!({
            "schema": 3,
            "stimuli": {"clock": "instructions", "origin": {"board_tick": 0, "instructions": 0}, "points": [
                down("press", 0), down("release", 1_000), down("press", 1_100), down("release", 2_000_000),
                {"stimulus": {"action": "end"}, "tick": 9_000_000, "instructions": 0},
            ]},
        });
        let schedule = schedule_from_receipt(&serde_json::to_vec(&receipt).unwrap()).unwrap();
        let ticks: Vec<_> = serde_json::to_value(&schedule).unwrap()["points"].as_array().unwrap().iter()
            .map(|point| point["tick"].as_u64().unwrap()).collect();
        assert_eq!(ticks, [0, 1_000, 721_000, 2_719_900, 9_719_900]);
    }

    #[test]
    fn a_session_reads_halt_read_words_in_order() {
        let actions = parse_session(br#"{"actions": ["idle:2", "stop:idle", "play", "right", "half-press", "menu", "down",
            "back", "idle:1", "stop:menu"]}"#).unwrap();
        assert_eq!(actions, [
            SessionAction::Idle(2), SessionAction::Stop("idle".into()), SessionAction::Press(Input::Gpio(PressKind::Play)),
            SessionAction::Press(Input::Key(Key::Right)), SessionAction::Press(Input::Gpio(PressKind::HalfPress)),
            SessionAction::Press(Input::Key(Key::Menu)), SessionAction::Press(Input::Key(Key::Down)),
            SessionAction::Press(Input::Key(Key::Back)), SessionAction::Idle(1), SessionAction::Stop("menu".into()),
        ]);
    }

    #[test]
    fn a_session_refuses_repeated_stops_bad_idles_unknown_words_and_no_stop() {
        for document in [
            r#"{"actions": ["stop:menu", "menu", "stop:menu"]}"#,
            r#"{"actions": ["idle:0", "stop:idle"]}"#,
            r#"{"actions": ["idle:x", "stop:idle"]}"#,
            r#"{"actions": ["press-key:play", "stop:play"]}"#,
            r#"{"actions": ["stop:", "menu"]}"#,
            r#"{"actions": ["menu", "idle:1"]}"#,
        ] {
            assert!(parse_session(document.as_bytes()).is_err(), "{document}");
        }
    }

    #[test]
    fn a_session_schedule_is_laid_out_in_board_ticks() {
        let actions = parse_session(br#"{"actions": ["idle:2", "stop:idle", "play", "idle:1", "down", "stop:menu"]}"#).unwrap();
        let schedule = serde_json::to_value(session_schedule(&actions, 1_000).unwrap()).unwrap();
        let points: Vec<_> = schedule["points"].as_array().unwrap().iter()
            .map(|point| (point["stimulus"]["action"].as_str().unwrap().to_owned(), point["tick"].as_u64().unwrap())).collect();
        let idle = 1_000 + 2 * SESSION_SECOND_TICKS;
        let gpio = 360 * TICKS_PER_MS;
        let down = idle + 2 * gpio + SESSION_SECOND_TICKS;
        let Hold::BoardTicks(directional) = key_pulse(RouteKey::Down).release else { panic!("directional release in ticks") };
        assert_eq!(points, [
            ("mark".into(), idle), ("press".into(), idle), ("release".into(), idle + gpio),
            ("press".into(), down), ("release".into(), down + SCANNED_HOLD_TICKS),
            ("mark".into(), down + SCANNED_HOLD_TICKS + directional), ("end".into(), down + SCANNED_HOLD_TICKS + directional),
        ]);
    }
}
