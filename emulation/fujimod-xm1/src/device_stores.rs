//! Every CPU store into peripheral space, recorded by every machine when `XM1_DEVICE_STORE_LOG` names a directory.
//! Peripheral space is `[0xfff00000, 0xffffffff]` and every window of the run document's device plan outside it. Each
//! machine keeps `device-stores-PID-N.json` there, rewritten at most once per 16 M instructions and when the machine is
//! dropped: per register block (the plan
//! window holding the address, or the 4 KiB page of an address no window holds), its interleaved store sequence's
//! SHA-256 and, per register, the store count, widths, the run-length value sequence (its first `RUN_CAP` runs), the
//! value histogram, the writers (core, pc, lr, processor mode and running task) and the SHA-256 of its whole
//! `(width, value)` sequence; and, for the plan's `gpio` node, every change of a pin's output latch, direction, enable
//! or function field with the store that made it. `XM1_DEVICE_STORE_RAW` (`BEGIN-END,...`, hexadecimal, END exclusive)
//! adds `device-stores-PID-N.raw.jsonl`, one line per store in those ranges. [`compare`] sets two censuses side by side.
//!
//! A store's position is its [`Span`]: the machine instruction counts (all cores) and board ticks bounding the run
//! window that made it. A memory hook has no board count, so stores inside one window are ordered (per core exactly,
//! across cores by hook order) but not counted. Every register also keeps its running sequence hash after every
//! `CHECKPOINT_STORES` stores, so two censuses covering different guest time can be compared over their shared part.
//! The running task is the stock kernel's current-task word for the storing core
//! (`0x40054760` core 0, `0x400e4720` core 1), read when the store is made; a word naming a node of that core's task
//! table (`0x4005ff0c`, `0x400efecc`, 56 bytes per node, node `id - 1`) gives the task id. The hook reads processor
//! registers and RAM only; it changes no guest or device state.
use fujimod_emulator::session::Session;
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookId, HookRange, Register, arm};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::{cell::RefCell, ffi::c_void, rc::Rc};

pub const PERIPHERAL: (u32, u32) = (0xfff0_0000, 0xffff_ffff);
/// Current-task word and task-node table base per core.
pub const TASK_CELLS: [(u32, u32); 2] = [(0x4005_4760, 0x4005_ff0c), (0x400e_4720, 0x400e_fecc)];
const TASK_NODE_BYTES: u32 = 56;
const TASK_NODES: u32 = 256;
const FLUSH_INSTRUCTIONS: u64 = 16_000_000;
pub const RUN_CAP: usize = 512;
pub const VALUE_CAP: usize = 64;
pub const WRITER_CAP: usize = 64;
pub const PIN_CHANGE_CAP: usize = 1024;
pub const CHECKPOINT_STORES: u64 = 1024;
const GPIO_PORTS: u32 = 18;

static MACHINES: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Store {
    pub core: usize,
    pub address: u32,
    pub size: u32,
    pub value: u64,
    pub pc: u32,
    pub lr: u32,
    pub sp: u32,
    pub cpsr: u32,
    pub task_word: u32,
}

fn hex(value: u64) -> String { format!("{value:#x}") }

pub fn task_id(core: usize, word: u32) -> Option<u32> {
    let (_, base) = *TASK_CELLS.get(core)?;
    let offset = word.checked_sub(base)?;
    (offset % TASK_NODE_BYTES == 0 && offset / TASK_NODE_BYTES < TASK_NODES).then_some(offset / TASK_NODE_BYTES + 1)
}

pub fn mode_name(cpsr: u32) -> &'static str {
    match cpsr & 0x1f {
        0x10 => "usr", 0x11 => "fiq", 0x12 => "irq", 0x13 => "svc", 0x17 => "abt", 0x1b => "und", 0x1f => "sys",
        _ => "other",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Writer { core: usize, pc: u32, lr: u32, mode: u32, task_word: u32 }

impl Writer {
    fn of(store: &Store) -> Self {
        Self { core: store.core, pc: store.pc, lr: store.lr, mode: store.cpsr & 0x1f, task_word: store.task_word }
    }
    fn json(&self) -> Value {
        json!({"core": self.core, "pc": hex(self.pc.into()), "lr": hex(self.lr.into()), "mode": mode_name(self.mode),
            "task": task_id(self.core, self.task_word), "task_word": hex(self.task_word.into())})
    }
}

/// One device window of the run document's plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window { pub node: String, pub kind: String, pub base: u32, pub size: u32 }

impl Window {
    fn contains(&self, address: u32) -> bool { address.wrapping_sub(self.base) < self.size }
}

#[derive(Deserialize)]
struct PlanWindow { base: u64, size: u64 }
#[derive(Deserialize)]
struct PlanPin { port: u32, pin: u32 }
#[derive(Deserialize)]
struct PlanOutput { pin: PlanPin, high: bool }
#[derive(Deserialize, Default)]
struct PlanOptions { #[serde(default)] output_levels: Vec<PlanOutput> }
#[derive(Deserialize)]
struct PlanModel { kind: String, #[serde(default)] options: Option<PlanOptions> }
#[derive(Deserialize)]
struct PlanNode { name: String, model: PlanModel, windows: Vec<PlanWindow> }
#[derive(Deserialize)]
struct PlanNodes { nodes: Vec<PlanNode> }

/// The device windows, the hooked ranges and the GPIO node's initial output latches.
#[derive(Clone, Debug)]
pub struct Plan {
    pub windows: Vec<Window>,
    /// Inclusive address ranges the hook covers.
    pub hooked: Vec<(u32, u32)>,
    /// Base of the gpio node's register file, the lowest of its windows.
    pub gpio_base: Option<u32>,
    pub gpio_initial: Vec<((u32, u32), bool)>,
    /// Inclusive processor RAM ranges; a page block inside one is labelled `ram`.
    pub ram: Vec<(u32, u32)>,
    /// Inclusive non-device ranges hooked only for raw rows (`XM1_DEVICE_STORE_WATCH`), outside the census.
    pub watch: Vec<(u32, u32)>,
}

impl Plan {
    pub fn parse(devices: &str) -> Result<Self, String> {
        let plan: PlanNodes = serde_json::from_str(devices).map_err(|error| format!("device store plan: {error}"))?;
        let mut windows = Vec::new();
        let mut gpio_base = None;
        let mut gpio_initial = Vec::new();
        for node in plan.nodes {
            for window in &node.windows {
                let base = u32::try_from(window.base).map_err(|_| format!("{} window base exceeds 32 bits", node.name))?;
                let size = u32::try_from(window.size).map_err(|_| format!("{} window size exceeds 32 bits", node.name))?;
                if size == 0 || base.checked_add(size - 1).is_none() { return Err(format!("{} window is empty or wraps", node.name)) }
                windows.push(Window { node: node.name.clone(), kind: node.model.kind.clone(), base, size });
            }
            if node.model.kind == "gpio" {
                if gpio_base.is_some() { return Err("device store plan names two gpio nodes".into()) }
                gpio_base = Some(node.windows.iter().map(|window| window.base as u32).min().ok_or("gpio node has no window")?);
                for output in node.model.options.unwrap_or_default().output_levels {
                    gpio_initial.push(((output.pin.port, output.pin.pin), output.high));
                }
            }
        }
        windows.sort_by_key(|window| window.base);
        let ranges: Vec<(u32, u32)> = std::iter::once(PERIPHERAL)
            .chain(windows.iter().map(|window| (window.base, window.base + (window.size - 1))))
            .collect();
        Ok(Self { windows, hooked: merge(ranges), gpio_base, gpio_initial, ram: Vec::new(), watch: Vec::new() })
    }

    /// Also hooks WATCH, whose stores only reach the raw rows.
    pub fn watching(mut self, watch: Vec<(u32, u32)>) -> Self {
        self.hooked = merge(self.hooked.iter().chain(&watch).copied().collect());
        self.watch = watch;
        self
    }

    pub fn watches(&self, address: u32) -> bool {
        self.watch.iter().any(|&(begin, end)| (begin..=end).contains(&address))
    }

    /// The plan window holding ADDRESS.
    pub fn window(&self, address: u32) -> Option<usize> {
        let index = self.windows.partition_point(|window| window.base <= address).checked_sub(1)?;
        self.windows[index].contains(address).then_some(index)
    }
}

fn merge(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (begin, end) in ranges {
        match merged.last_mut() {
            Some(last) if u64::from(begin) <= u64::from(last.1) + 1 => last.1 = last.1.max(end),
            _ => merged.push((begin, end)),
        }
    }
    merged
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlockKey { Window(usize), Page(u32) }

/// Run-window bounds of a store: machine instructions `[0..2)` and board ticks `[2..4)` at the window's start and end.
pub type Span = [u64; 4];

struct Run { value: u64, size: u32, count: u64, first: Span }

struct RegisterRecord {
    count: u64,
    sizes: BTreeSet<u32>,
    first: Span,
    last: Span,
    hash: Sha256,
    /// The sequence hash after every `CHECKPOINT_STORES` stores, with the span of that store.
    checkpoints: Vec<(String, Span)>,
    runs: Vec<Run>,
    runs_complete: bool,
    values: BTreeMap<u64, u64>,
    values_omitted: u64,
    writers: BTreeMap<Writer, u64>,
    writers_omitted: u64,
}

impl RegisterRecord {
    fn new(window: Span) -> Self {
        Self { count: 0, sizes: BTreeSet::new(), first: window, last: window, hash: Sha256::new(), checkpoints: Vec::new(),
            runs: Vec::new(), runs_complete: true, values: BTreeMap::new(), values_omitted: 0, writers: BTreeMap::new(),
            writers_omitted: 0 }
    }

    fn add(&mut self, store: &Store, window: Span) {
        self.count += 1;
        self.sizes.insert(store.size);
        self.last = window;
        self.hash.update(store.size.to_le_bytes());
        self.hash.update(store.value.to_le_bytes());
        if self.count % CHECKPOINT_STORES == 0 {
            self.checkpoints.push((format!("{:x}", self.hash.clone().finalize())[..16].to_owned(), window));
        }
        let extends = self.runs.last().is_some_and(|run| run.value == store.value && run.size == store.size);
        if self.runs_complete && extends {
            if let Some(run) = self.runs.last_mut() { run.count += 1 }
        } else if self.runs_complete && self.runs.len() < RUN_CAP {
            self.runs.push(Run { value: store.value, size: store.size, count: 1, first: window });
        } else {
            self.runs_complete = false;
        }
        if let Some(count) = self.values.get_mut(&store.value) { *count += 1 }
        else if self.values.len() < VALUE_CAP { self.values.insert(store.value, 1); }
        else { self.values_omitted += 1 }
        let writer = Writer::of(store);
        if let Some(count) = self.writers.get_mut(&writer) { *count += 1 }
        else if self.writers.len() < WRITER_CAP { self.writers.insert(writer, 1); }
        else { self.writers_omitted += 1 }
    }

    fn json(&self, address: u32, base: u32) -> Value {
        json!({
            "offset": hex((address - base).into()), "address": hex(address.into()), "stores": self.count,
            "sizes": self.sizes, "first": self.first, "last": self.last,
            "sequence_sha256": format!("{:x}", self.hash.clone().finalize()),
            "checkpoint_stores": CHECKPOINT_STORES,
            "checkpoints": self.checkpoints.iter().map(|(hash, at)| json!({"hash": hash, "at": at})).collect::<Vec<_>>(),
            "runs": self.runs.iter().map(|run| json!({"value": hex(run.value), "size": run.size, "count": run.count, "first": run.first}))
                .collect::<Vec<_>>(),
            "runs_complete": self.runs_complete,
            "values": self.values.iter().map(|(value, count)| json!({"value": hex(*value), "stores": count})).collect::<Vec<_>>(),
            "values_omitted": self.values_omitted,
            "writers": self.writers.iter().map(|(writer, count)| { let mut row = writer.json(); row["stores"] = json!(count); row })
                .collect::<Vec<_>>(),
            "writers_omitted": self.writers_omitted,
        })
    }
}

struct Block { count: u64, first: Span, last: Span, hash: Sha256 }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinField { Latch, Direction, Enable, Function }

struct PinChange { from: Option<u32>, to: u32, window: Span, store: Store }

#[derive(Default)]
struct Pin { writes: u64, changes: Vec<PinChange>, changes_total: u64 }

/// GPIO register file as the FujiMod EXR II model applies stores: word 0 the output latch, words 1 and 2 direction and
/// enable, words 3 and 4 two-bit function fields (pins 0-7, 8-15), each a masked write (mask in the upper half).
struct Gpio {
    base: u32,
    latch: [[Option<u32>; 16]; GPIO_PORTS as usize],
    fields: [[[Option<u32>; 16]; 3]; GPIO_PORTS as usize],
    words: [[(u32, u32); 4]; GPIO_PORTS as usize],
    initial: BTreeMap<(u32, u32), bool>,
    pins: BTreeMap<(u32, u32, PinField), Pin>,
}

impl Gpio {
    fn new(base: u32, initial: &[((u32, u32), bool)]) -> Self {
        let mut latch = [[None; 16]; GPIO_PORTS as usize];
        for &((port, pin), high) in initial {
            if port < GPIO_PORTS && pin < 16 { latch[port as usize][pin as usize] = Some(u32::from(high)) }
        }
        Self { base, latch, fields: [[[None; 16]; 3]; GPIO_PORTS as usize], words: [[(0, 0); 4]; GPIO_PORTS as usize],
            initial: initial.iter().copied().collect(), pins: BTreeMap::new() }
    }

    fn note(&mut self, key: (u32, u32, PinField), old: Option<u32>, new: u32, store: &Store, window: Span) {
        let pin = self.pins.entry(key).or_default();
        pin.writes += 1;
        if old != Some(new) {
            pin.changes_total += 1;
            if pin.changes.len() < PIN_CHANGE_CAP { pin.changes.push(PinChange { from: old, to: new, window, store: *store }) }
        }
    }

    fn add(&mut self, store: &Store, window: Span) {
        let Some(offset) = store.address.checked_sub(self.base) else { return };
        let (port, word) = (offset / 0x40, (offset % 0x40) / 4);
        if store.size != 4 || offset % 4 != 0 || port >= GPIO_PORTS || offset % 0x40 >= 0x20 || word > 4 { return }
        let value = store.value as u32;
        let mask = value >> 16;
        let p = port as usize;
        if word == 0 {
            for pin in (0..16).filter(|pin| mask & (1 << pin) != 0) {
                let new = (value >> pin) & 1;
                let old = self.latch[p][pin as usize].replace(new);
                self.note((port, pin, PinField::Latch), old, new, store, window);
            }
            return;
        }
        let w = word as usize - 1;
        let (register, known) = &mut self.words[p][w];
        *register = (*register & !mask) | (value & mask);
        *known |= mask;
        let (register, known) = self.words[p][w];
        if word <= 2 {
            let field = if word == 1 { PinField::Direction } else { PinField::Enable };
            for pin in (0..16).filter(|pin| mask & (1 << pin) != 0) {
                let new = (register >> pin) & 1;
                let old = self.fields[p][w][pin as usize].replace(new);
                self.note((port, pin, field), old, new, store, window);
            }
        } else {
            for slot in (0..8).filter(|slot| mask & (3 << (2 * slot)) != 0) {
                let pin = slot + 8 * (word - 3);
                if known & (3 << (2 * slot)) != 3 << (2 * slot) { continue }
                let new = (register >> (2 * slot)) & 3;
                let old = self.fields[p][2][pin as usize].replace(new);
                self.note((port, pin, PinField::Function), old, new, store, window);
            }
        }
    }

    fn json(&self) -> Value {
        json!({
            "base": hex(self.base.into()),
            "pins": self.pins.iter().map(|((port, pin, field), record)| json!({
                "port": port, "pin": pin, "field": field,
                "initial": (*field == PinField::Latch).then(|| self.initial.get(&(*port, *pin)).map(|high| u32::from(*high))).flatten(),
                "writes": record.writes, "changes_total": record.changes_total,
                "changes": record.changes.iter().map(|change| {
                    let mut row = Writer::of(&change.store).json();
                    row["from"] = json!(change.from);
                    row["to"] = json!(change.to);
                    row["window"] = json!(change.window);
                    row["address"] = json!(hex(change.store.address.into()));
                    row["value"] = json!(hex(change.store.value));
                    row
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
}

/// Every store's effect on the census, independent of how stores are captured.
pub struct Census {
    plan: Plan,
    registers: BTreeMap<u32, RegisterRecord>,
    blocks: BTreeMap<BlockKey, Block>,
    gpio: Option<Gpio>,
    stores: u64,
    span: Option<Span>,
}

impl Census {
    pub fn new(plan: Plan) -> Self {
        let gpio = plan.gpio_base.map(|base| Gpio::new(base, &plan.gpio_initial));
        Self { plan, registers: BTreeMap::new(), blocks: BTreeMap::new(), gpio, stores: 0, span: None }
    }

    pub fn block(&self, address: u32) -> BlockKey {
        self.plan.window(address).map_or(BlockKey::Page(address & !0xfff), BlockKey::Window)
    }

    pub fn add(&mut self, store: &Store, window: Span) {
        self.stores += 1;
        self.span = Some(self.span.map_or(window, |first| [first[0], window[1], first[2], window[3]]));
        self.registers.entry(store.address).or_insert_with(|| RegisterRecord::new(window)).add(store, window);
        let key = self.block(store.address);
        let block = self.blocks.entry(key).or_insert_with(|| Block { count: 0, first: window, last: window, hash: Sha256::new() });
        block.count += 1;
        block.last = window;
        block.hash.update(store.address.to_le_bytes());
        block.hash.update(store.size.to_le_bytes());
        block.hash.update(store.value.to_le_bytes());
        if key.window_kind(&self.plan) == Some("gpio") {
            if let Some(gpio) = &mut self.gpio { gpio.add(store, window) }
        }
    }

    pub fn json(&self) -> Value {
        let blocks: Vec<Value> = self.blocks.iter().map(|(key, block)| {
            let (node, kind, base, size) = match *key {
                BlockKey::Window(index) => {
                    let window = &self.plan.windows[index];
                    (Some(window.node.as_str()), Some(window.kind.as_str()), window.base, window.size)
                }
                BlockKey::Page(page) => {
                    let ram = self.plan.ram.iter().any(|&(begin, end)| (begin..=end).contains(&page));
                    (None, ram.then_some("ram"), page, 0x1000)
                }
            };
            let end = u64::from(base) + u64::from(size);
            let registers: Vec<Value> = self.registers.range(base..)
                .take_while(|(address, _)| u64::from(**address) < end)
                .filter(|(address, _)| self.block(**address) == *key)
                .map(|(address, register)| register.json(*address, base)).collect();
            json!({"node": node, "kind": kind, "base": hex(base.into()), "size": size, "stores": block.count,
                "first": block.first, "last": block.last, "sequence_sha256": format!("{:x}", block.hash.clone().finalize()),
                "registers": registers})
        }).collect();
        json!({
            "schema": 1,
            "hooked": self.plan.hooked.iter().map(|(begin, end)| [hex((*begin).into()), hex((*end).into())]).collect::<Vec<_>>(),
            "task_cells": TASK_CELLS.iter().map(|(cell, nodes)| json!({"current": hex((*cell).into()), "nodes": hex((*nodes).into()),
                "node_bytes": TASK_NODE_BYTES})).collect::<Vec<_>>(),
            "stores": self.stores, "span": self.span, "blocks": blocks,
            "gpio": self.gpio.as_ref().map(Gpio::json),
        })
    }
}

impl BlockKey {
    fn window_kind<'a>(&self, plan: &'a Plan) -> Option<&'a str> {
        match self { Self::Window(index) => Some(plan.windows[*index].kind.as_str()), Self::Page(_) => None }
    }
}

#[derive(Default)]
struct State { stores: Vec<Store>, failure: Option<String> }

struct Context { cpu: *const dyn Cpu, core: usize, state: Rc<RefCell<State>> }

impl Context {
    fn register(&self, register: arm::Register) -> Result<u32, String> {
        let mut bytes = [0; 4];
        if unsafe { &*self.cpu }.read_register(Register::Arm32(register), &mut bytes)? != 4 {
            return Err("device store log register width differs".into());
        }
        Ok(u32::from_le_bytes(bytes))
    }

    fn store(&self, address: u64, size: i32, value: i64) -> Result<Store, String> {
        let size = u32::try_from(size).ok().filter(|size| (1..=8).contains(size)).ok_or("device store width differs")?;
        let address = u32::try_from(address).map_err(|_| "device store address exceeds 32 bits")?;
        let (cell, _) = *TASK_CELLS.get(self.core).ok_or("device store log names task cells for two cores")?;
        let mut task = [0; 4];
        unsafe { &*self.cpu }.read_memory(u64::from(cell), &mut task)?;
        // A memory hook's instruction entry names the last observed instruction, not this store; r15 does.
        Ok(Store {
            core: self.core, address, size, value: value as u64 & (u64::MAX >> (64 - 8 * size)),
            pc: self.register(arm::Register::R(15))?, lr: self.register(arm::Register::R(14))?,
            sp: self.register(arm::Register::R(13))?, cpsr: self.register(arm::Register::Cpsr)?,
            task_word: u32::from_le_bytes(task),
        })
    }
}

unsafe fn stored(_access: Access, address: u64, size: i32, value: i64, data: *mut c_void) {
    // The boxed context outlives its installed hook.
    let context = unsafe { &*data.cast::<Context>() };
    let result = context.store(address, size, value);
    let mut state = context.state.borrow_mut();
    match result {
        Ok(store) => state.stores.push(store),
        Err(error) => { state.failure.get_or_insert(error); }
    }
}

#[derive(Serialize)]
struct RawLine {
    sequence: u64,
    core: usize,
    address: String,
    size: u32,
    value: String,
    pc: String,
    lr: String,
    sp: String,
    cpsr: String,
    mode: &'static str,
    task: Option<u32>,
    task_word: String,
    window: Span,
}

/// `BEGIN-END,...` in hexadecimal, END exclusive.
pub fn parse_ranges(text: &str) -> Result<Vec<(u32, u32)>, String> {
    let number = |text: &str| u64::from_str_radix(text.trim().trim_start_matches("0x"), 16)
        .map_err(|error| format!("device store raw range {text}: {error}"));
    text.split(',').filter(|part| !part.trim().is_empty()).map(|part| {
        let (begin, end) = part.split_once('-').ok_or_else(|| format!("device store raw range {part} lacks END"))?;
        let (begin, end) = (number(begin)?, number(end)?);
        if begin >= end || end > 1 << 32 { return Err(format!("device store raw range {part} is empty or exceeds 32 bits")) }
        Ok((begin as u32, (end - 1) as u32))
    }).collect()
}

pub struct Collector {
    census: Census,
    state: Rc<RefCell<State>>,
    contexts: Vec<Box<Context>>,
    hooks: Vec<(usize, HookId)>,
    path: PathBuf,
    raw: Option<(PathBuf, Vec<(u32, u32)>)>,
    sequence: u64,
    window_start: [u64; 2],
    dirty: bool,
    flushed_at: u64,
}

fn instructions(session: &Session) -> u64 { session.board.instruction_counts().iter().sum() }

impl Collector {
    pub(crate) fn from_environment(session: &Session, devices: &str) -> Result<Option<Self>, String> {
        let Some(directory) = std::env::var_os("XM1_DEVICE_STORE_LOG") else { return Ok(None) };
        let mut raw = std::env::var("XM1_DEVICE_STORE_RAW").ok().map(|text| parse_ranges(&text)).transpose()?;
        let watch = std::env::var("XM1_DEVICE_STORE_WATCH").ok().map(|text| parse_ranges(&text)).transpose()?.unwrap_or_default();
        if !watch.is_empty() { raw.get_or_insert_with(Vec::new).extend(&watch) }
        let index = MACHINES.fetch_add(1, Ordering::Relaxed);
        std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", Path::new(&directory).display()))?;
        let stem = Path::new(&directory).join(format!("device-stores-{}-{index}", std::process::id()));
        Self::begin(session, Plan::parse(devices)?.watching(watch), stem.with_extension("json"),
            raw.map(|ranges| (stem.with_extension("raw.jsonl"), ranges))).map(Some)
    }

    pub(crate) fn begin(session: &Session, mut plan: Plan, path: PathBuf, raw: Option<(PathBuf, Vec<(u32, u32)>)>) -> Result<Self, String> {
        plan.ram = session.board.mappings().iter().filter_map(|map| {
            let end = map.address.checked_add(u64::try_from(map.size).ok()?)?.checked_sub(1)?;
            Some((u32::try_from(map.address).ok()?, u32::try_from(end).ok()?))
        }).collect();
        if let Some((raw_path, _)) = &raw {
            std::fs::File::create(raw_path).map_err(|error| format!("{}: {error}", raw_path.display()))?;
        }
        let mut collector = Self { census: Census::new(plan), state: Rc::default(), contexts: Vec::new(), hooks: Vec::new(), path, raw,
            sequence: 0, window_start: [instructions(session), session.board.now()], dirty: true, flushed_at: instructions(session) };
        collector.flush()?;
        collector.rearm(session)?;
        Ok(collector)
    }

    pub(crate) fn disarm(&mut self, session: &Session) -> Result<(), String> {
        while let Some(&(core, hook)) = self.hooks.last() {
            session.board.cpu(core)?.remove_hook(hook)?;
            self.hooks.pop();
        }
        self.contexts.clear();
        Ok(())
    }

    pub(crate) fn rearm(&mut self, session: &Session) -> Result<(), String> {
        let cores = session.board.instruction_counts().len();
        if cores > TASK_CELLS.len() { return Err("device store log names task cells for two cores".into()) }
        for core in 0..cores {
            let cpu = session.board.cpu(core)?;
            // The CPU outlives the hook, which disarm removes.
            let pointer = unsafe { std::mem::transmute::<*const (dyn Cpu + '_), *const dyn Cpu>(cpu as *const dyn Cpu) };
            let context = Box::new(Context { cpu: pointer, core, state: self.state.clone() });
            let data = (&*context as *const Context).cast_mut().cast();
            self.contexts.push(context);
            for &(begin, end) in &self.census.plan.hooked {
                let range = HookRange::Inclusive { begin: u64::from(begin), end: u64::from(end) };
                match unsafe { cpu.install_hook(Hook::Memory { callback: stored, data, read: false, write: true, range }) } {
                    Ok(hook) => self.hooks.push((core, hook)),
                    Err(error) => { self.disarm(session)?; return Err(error) }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn begin_advance(&mut self, session: &Session) { self.window_start = [instructions(session), session.board.now()]; }

    /// Adds the stores made since the last collection, also after a window that stopped the machine.
    pub(crate) fn collect(&mut self, session: &Session) -> Result<(), String> {
        let (stores, failure) = {
            let mut state = self.state.borrow_mut();
            (std::mem::take(&mut state.stores), state.failure.take())
        };
        let window = [self.window_start[0], instructions(session), self.window_start[1], session.board.now()];
        let mut lines = Vec::new();
        for store in &stores {
            if !self.census.plan.watches(store.address) { self.census.add(store, window) }
            if let Some((_, ranges)) = &self.raw {
                if ranges.iter().any(|&(begin, end)| (begin..=end).contains(&store.address)) {
                    serde_json::to_writer(&mut lines, &RawLine {
                        sequence: self.sequence, core: store.core, address: hex(store.address.into()), size: store.size,
                        value: hex(store.value), pc: hex(store.pc.into()), lr: hex(store.lr.into()), sp: hex(store.sp.into()),
                        cpsr: hex(store.cpsr.into()), mode: mode_name(store.cpsr), task: task_id(store.core, store.task_word),
                        task_word: hex(store.task_word.into()), window,
                    }).map_err(|error| error.to_string())?;
                    lines.push(b'\n');
                }
            }
            self.sequence += 1;
        }
        self.dirty |= !stores.is_empty();
        if let (Some((path, _)), false) = (&self.raw, lines.is_empty()) {
            std::fs::OpenOptions::new().append(true).open(path)
                .and_then(|mut file| file.write_all(&lines)).map_err(|error| format!("{}: {error}", path.display()))?;
        }
        failure.map_or(Ok(()), Err)
    }

    /// Rewrites the census file at most once per `FLUSH_INSTRUCTIONS`; dropping the collector rewrites it last.
    pub(crate) fn flush_due(&mut self, session: &Session) -> Result<(), String> {
        let now = instructions(session);
        if now.saturating_sub(self.flushed_at) < FLUSH_INSTRUCTIONS { return Ok(()) }
        self.flushed_at = now;
        self.flush()
    }

    /// Rewrites the census file when stores arrived since the last rewrite.
    pub(crate) fn flush(&mut self) -> Result<(), String> {
        if !self.dirty { return Ok(()) }
        let temporary = self.path.with_extension("json.partial");
        let bytes = serde_json::to_vec(&self.census.json()).map_err(|error| error.to_string())?;
        std::fs::write(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, &self.path))
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        self.dirty = false;
        Ok(())
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        if let Err(error) = self.flush() { eprintln!("device store log: {error}") }
    }
}

fn number(value: &Value) -> Result<u64, String> {
    let text = value.as_str().ok_or_else(|| format!("{value} is not a hexadecimal string"))?;
    u64::from_str_radix(text.trim_start_matches("0x"), 16).map_err(|error| format!("{text}: {error}"))
}

fn rows<'a>(census: &'a Value, list: &str, key: impl Fn(&Value) -> Result<String, String>) -> Result<BTreeMap<String, &'a Value>, String> {
    census[list].as_array().ok_or_else(|| format!("census has no {list}"))?.iter()
        .map(|row| Ok((key(row)?, row))).collect()
}

fn block_key(block: &Value) -> Result<String, String> { Ok(format!("{:08x}", number(&block["base"])?)) }
fn register_key(register: &Value) -> Result<String, String> { Ok(format!("{:08x}", number(&register["offset"])?)) }
fn pin_key(pin: &Value) -> Result<String, String> {
    Ok(format!("{:02}.{:02}.{}", pin["port"].as_u64().ok_or("pin has no port")?, pin["pin"].as_u64().ok_or("pin has no pin")?,
        pin["field"].as_str().ok_or("pin has no field")?))
}

fn registers_of(block: Option<&Value>) -> Result<BTreeMap<String, &Value>, String> {
    block.map_or_else(|| Ok(BTreeMap::new()), |block| rows(block, "registers", register_key))
}

fn pins_of(census: &Value) -> Result<BTreeMap<String, &Value>, String> {
    if census["gpio"].is_null() { Ok(BTreeMap::new()) } else { rows(&census["gpio"], "pins", pin_key) }
}

fn writer_key(writer: &Value) -> String {
    format!("core {} pc {} lr {} {} task {}", writer["core"], writer["pc"].as_str().unwrap_or("?"), writer["lr"].as_str().unwrap_or("?"),
        writer["mode"].as_str().unwrap_or("?"), writer["task"])
}

fn set_of(rows: &Value, key: impl Fn(&Value) -> String) -> BTreeSet<String> {
    rows.as_array().map(|rows| rows.iter().map(key).collect()).unwrap_or_default()
}

fn count(register: &Value) -> u64 { register["stores"].as_u64().unwrap_or(0) }
fn tick(span: &Value, index: usize) -> Option<u64> { span.get(index).and_then(Value::as_u64) }

/// Whether the register with fewer stores made a prefix of the other's sequence: exactly from the recorded runs when
/// they reach far enough, otherwise from the running hashes every `CHECKPOINT_STORES` stores. `ends` are the censuses'
/// last board ticks (stock, candidate).
fn relation(stock: &Value, candidate: &Value, ends: [Option<u64>; 2]) -> Value {
    let stock_shorter = count(stock) <= count(candidate);
    let (short, long, shorter, short_end) =
        if stock_shorter { (stock, candidate, "stock", ends[0]) } else { (candidate, stock, "candidate", ends[1]) };
    let empty = Vec::new();
    let (short_runs, long_runs) = (short["runs"].as_array().unwrap_or(&empty), long["runs"].as_array().unwrap_or(&empty));
    let run_count = |run: &Value| run["count"].as_u64().unwrap_or(0);
    let mut stores = 0;
    let mut verdict = None;
    for (index, run) in short_runs.iter().enumerate() {
        let Some(other) = long_runs.get(index) else { break };
        let same = run["value"] == other["value"] && run["size"] == other["size"];
        let last = index + 1 == short_runs.len() && short["runs_complete"] == true;
        if same && (run_count(run) == run_count(other) || last && run_count(run) <= run_count(other)) {
            stores += run_count(run);
            if last { verdict = Some(json!({"relation": "prefix", "agree_through": stores})) }
            continue;
        }
        let agree = if same { run_count(run).min(run_count(other)) } else { 0 };
        verdict = Some(json!({"relation": "different", "agree_through": stores + agree, "divergence": {
            "run": index, "store": stores + agree + 1,
            "stock": if stock_shorter { run } else { other }, "candidate": if stock_shorter { other } else { run }}}));
        break;
    }
    let verdict = verdict.unwrap_or_else(|| {
        let (short_marks, long_marks) = (short["checkpoints"].as_array().unwrap_or(&empty), long["checkpoints"].as_array().unwrap_or(&empty));
        let agreed = short_marks.iter().zip(long_marks).take_while(|(a, b)| a["hash"] == b["hash"]).count();
        let step = short["checkpoint_stores"].as_u64().unwrap_or(CHECKPOINT_STORES);
        if agreed < short_marks.len() {
            let at = |marks: &Vec<Value>| marks.get(agreed).map(|mark| mark["at"].clone());
            json!({"relation": "different", "agree_through": agreed as u64 * step, "divergence": {
                "stores": [agreed as u64 * step + 1, (agreed as u64 + 1) * step],
                "stock_at": at(if stock_shorter { short_marks } else { long_marks }),
                "candidate_at": at(if stock_shorter { long_marks } else { short_marks })}})
        } else {
            json!({"relation": "prefix-tail-unverified", "agree_through": agreed as u64 * step,
                "unverified": count(short) - agreed as u64 * step})
        }
    });
    // When did the longer side reach the shorter side's count, against the shorter side's last tick?
    let step = long["checkpoint_stores"].as_u64().unwrap_or(CHECKPOINT_STORES);
    let long_marks = long["checkpoints"].as_array().unwrap_or(&empty);
    let full = (count(short) / step) as usize;
    let before = full.checked_sub(1).and_then(|index| long_marks.get(index)).and_then(|mark| tick(&mark["at"], 2));
    let after = long_marks.get(full).and_then(|mark| tick(&mark["at"], 3));
    let explained = match (short_end, before, after) {
        (Some(end), Some(before), _) if before > end => Some(true),
        (Some(end), _, Some(after)) if after <= end => Some(false),
        _ => None,
    };
    let mut verdict = verdict;
    verdict["shorter"] = json!(shorter);
    verdict["shorter_end_tick"] = json!(short_end);
    verdict["longer_reaches_shorter_count_between_ticks"] = json!([before, after]);
    verdict["explained_by_coverage"] = json!(explained);
    verdict
}

fn register_difference(stock: Option<&Value>, candidate: Option<&Value>, ends: [Option<u64>; 2]) -> Option<Value> {
    let (status, relation) = match (stock, candidate) {
        (Some(a), Some(b)) if a["sequence_sha256"] == b["sequence_sha256"] => return None,
        (Some(a), Some(b)) => {
            let relation = relation(a, b, ends);
            let status = match relation["relation"].as_str() {
                Some("prefix") if relation["explained_by_coverage"] == false => "prefix-rate-differs",
                Some("prefix") => "equal-over-shared",
                Some("prefix-tail-unverified") => "prefix-tail-unverified",
                _ => "different",
            };
            (status, relation)
        }
        (Some(a), None) => ("stock-only", json!({"beyond_candidate_end": tick(&a["first"], 2).zip(ends[1]).map(|(first, end)| first > end)})),
        (None, Some(b)) => ("candidate-only", json!({"beyond_stock_end": tick(&b["first"], 2).zip(ends[0]).map(|(first, end)| first > end)})),
        (None, None) => return None,
    };
    let present = stock.or(candidate)?;
    let values = |register: Option<&Value>| register.map_or_else(BTreeSet::new,
        |register| set_of(&register["values"], |row| row["value"].as_str().unwrap_or("?").to_owned()));
    let writers = |register: Option<&Value>| register.map_or_else(BTreeSet::new, |register| set_of(&register["writers"], writer_key));
    let (stock_values, candidate_values) = (values(stock), values(candidate));
    let (stock_writers, candidate_writers) = (writers(stock), writers(candidate));
    let runs = |register: Option<&Value>| register.map(|row| row["runs"].as_array().map(|runs| runs.iter().take(16).cloned().collect::<Vec<_>>()));
    Some(json!({
        "offset": present["offset"], "address": present["address"], "status": status, "relation": relation,
        "stores": [stock.map(|row| &row["stores"]), candidate.map(|row| &row["stores"])],
        "first": [stock.map(|row| &row["first"]), candidate.map(|row| &row["first"])],
        "last": [stock.map(|row| &row["last"]), candidate.map(|row| &row["last"])],
        "values_only_stock": stock_values.difference(&candidate_values).collect::<Vec<_>>(),
        "values_only_candidate": candidate_values.difference(&stock_values).collect::<Vec<_>>(),
        "values_complete": [stock.map(|row| row["values_omitted"] == 0), candidate.map(|row| row["values_omitted"] == 0)],
        "writers_only_stock": stock_writers.difference(&candidate_writers).collect::<Vec<_>>(),
        "writers_only_candidate": candidate_writers.difference(&stock_writers).collect::<Vec<_>>(),
        "runs_head": [runs(stock), runs(candidate)],
    }))
}

const SHARED: [&str; 3] = ["equal-over-shared", "prefix-tail-unverified", "prefix-rate-differs"];

/// Every block, register and GPIO pin field of two censuses. A register is equal when its whole `(width, value)`
/// sequence is, `equal-over-shared` when the side with fewer stores made a prefix of the other's and the longer side
/// reached that count only after the shorter side's last tick (`prefix-rate-differs` when before it), and otherwise
/// different at its first divergence; a pin field likewise on its recorded changes (from, to).
pub fn compare(stock: &Value, candidate: &Value) -> Result<Value, String> {
    let ends = [tick(&stock["span"], 3), tick(&candidate["span"], 3)];
    let (stock_blocks, candidate_blocks) = (rows(stock, "blocks", block_key)?, rows(candidate, "blocks", block_key)?);
    let keys: BTreeSet<&String> = stock_blocks.keys().chain(candidate_blocks.keys()).collect();
    let mut blocks = Vec::new();
    for key in keys {
        let (a, b) = (stock_blocks.get(key).copied(), candidate_blocks.get(key).copied());
        let present = a.or(b).ok_or("block vanished")?;
        let (stock_registers, candidate_registers) = (registers_of(a)?, registers_of(b)?);
        let offsets: BTreeSet<&String> = stock_registers.keys().chain(candidate_registers.keys()).collect();
        let differences: Vec<Value> = offsets.iter()
            .filter_map(|offset| register_difference(stock_registers.get(*offset).copied(), candidate_registers.get(*offset).copied(), ends))
            .collect();
        let shared = differences.iter().filter(|row| SHARED.iter().any(|status| row["status"] == *status)).count();
        let status = match (a, b) {
            (Some(_), None) => "stock-only",
            (None, Some(_)) => "candidate-only",
            _ if differences.is_empty() => "equal",
            _ if shared == differences.len() => "equal-over-shared",
            _ => "different",
        };
        blocks.push(json!({
            "node": present["node"], "kind": present["kind"], "base": present["base"], "size": present["size"], "status": status,
            "stores": [a.map(|block| &block["stores"]), b.map(|block| &block["stores"])],
            "registers": offsets.len(), "registers_shared": shared, "registers_different": differences.len() - shared,
            "differences": differences,
        }));
    }
    let (stock_pins, candidate_pins) = (pins_of(stock)?, pins_of(candidate)?);
    let keys: BTreeSet<&String> = stock_pins.keys().chain(candidate_pins.keys()).collect();
    let levels = |pin: &Value| pin["changes"].as_array().map(|changes| changes.iter()
        .map(|change| (change["from"].clone(), change["to"].clone())).collect::<Vec<_>>()).unwrap_or_default();
    let mut pin_rows = Vec::new();
    for key in keys {
        let (a, b) = (stock_pins.get(key).copied(), candidate_pins.get(key).copied());
        let present = a.or(b).ok_or("pin vanished")?;
        let mut divergence = Value::Null;
        let status = match (a, b) {
            (Some(_), None) => "stock-only",
            (None, Some(_)) => "candidate-only",
            (Some(a), Some(b)) => {
                let (left, right) = (levels(a), levels(b));
                let agreed = left.iter().zip(&right).take_while(|(x, y)| x == y).count();
                let complete = |pin: &Value, changes: &Vec<(Value, Value)>| pin["changes_total"].as_u64() == Some(changes.len() as u64);
                if left == right && a["changes_total"] == b["changes_total"] { "equal" }
                else if agreed == left.len().min(right.len()) && complete(a, &left) && complete(b, &right) && {
                    // The longer side's next change must come after the shorter side stopped observing.
                    let (longer, end) = if left.len() > right.len() { (a, ends[1]) } else { (b, ends[0]) };
                    tick(&longer["changes"][agreed]["window"], 2).zip(end).is_some_and(|(next, end)| next > end)
                } { "equal-over-shared" }
                else {
                    divergence = json!({"change": agreed, "stock": a["changes"].get(agreed), "candidate": b["changes"].get(agreed)});
                    "different"
                }
            }
            (None, None) => "different",
        };
        let changes = |pin: Option<&Value>| pin.map(|pin| pin["changes"].as_array().map(|changes| changes.iter().map(|change| json!({
            "from": change["from"], "to": change["to"], "window": change["window"], "pc": change["pc"], "lr": change["lr"],
            "task": change["task"], "mode": change["mode"], "core": change["core"]})).collect::<Vec<_>>()).unwrap_or_default());
        pin_rows.push(json!({
            "port": present["port"], "pin": present["pin"], "field": present["field"], "status": status, "divergence": divergence,
            "initial": present["initial"],
            "writes": [a.map(|pin| &pin["writes"]), b.map(|pin| &pin["writes"])],
            "changes_total": [a.map(|pin| &pin["changes_total"]), b.map(|pin| &pin["changes_total"])],
            "stock": changes(a), "candidate": changes(b),
        }));
    }
    Ok(json!({"schema": 2, "stores": [stock["stores"], candidate["stores"]], "span": [stock["span"], candidate["span"]],
        "blocks": blocks, "pins": pin_rows}))
}

/// The shortest edit script (Myers) turning `stock` into `candidate`, at most `limit` edits: `('-', stock index)`
/// for a stock-only element, `('+', candidate index)` for a candidate-only one, in sequence order; `None` past the limit.
pub fn edits<T: PartialEq>(stock: &[T], candidate: &[T], limit: usize) -> Option<Vec<(char, usize)>> {
    let (n, m) = (stock.len() as isize, candidate.len() as isize);
    let offset = limit as isize + 1;
    let mut v = vec![0isize; 2 * offset as usize + 1];
    let mut trace = Vec::new();
    for d in 0..=limit as isize {
        trace.push(v.clone());
        for k in (-d..=d).step_by(2) {
            let at = |k: isize| (k + offset) as usize;
            let mut x = if k == -d || k != d && v[at(k - 1)] < v[at(k + 1)] { v[at(k + 1)] } else { v[at(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && stock[x as usize] == candidate[y as usize] { x += 1; y += 1; }
            v[at(k)] = x;
            if x >= n && y >= m {
                let mut script = Vec::new();
                let (mut x, mut y) = (n, m);
                for d in (1..=d).rev() {
                    let v = &trace[d as usize];
                    let k = x - y;
                    let down = k == -d || k != d && v[at(k - 1)] < v[at(k + 1)];
                    let previous = if down { k + 1 } else { k - 1 };
                    let px = v[at(previous)];
                    let py = px - previous;
                    script.push(if down { ('+', py as usize) } else { ('-', px as usize) });
                    (x, y) = (px, py);
                }
                script.reverse();
                return Some(script);
            }
        }
    }
    None
}

/// The ordered stores to the inclusive address ranges `within` in two raw logs (`XM1_DEVICE_STORE_RAW` rows), each cut
/// to the rows whose window starts before tick `until`, compared store by store (address, width, value), interleaving
/// across registers included: the edit script as hunks of stock-only and candidate-only rows.
pub fn stream(stock: &[Value], candidate: &[Value], within: &[(u32, u32)], until: u64, limit: usize) -> Value {
    let inside = |row: &Value| number(&row["address"]).ok().and_then(|address| u32::try_from(address).ok())
        .is_some_and(|address| within.iter().any(|&(begin, end)| (begin..=end).contains(&address)));
    let select = |rows: &[Value]| -> Vec<Value> {
        rows.iter().filter(|row| inside(row) && tick(&row["window"], 2).is_some_and(|start| start < until)).cloned().collect()
    };
    let (left, right) = (select(stock), select(candidate));
    let values = |rows: &[Value]| rows.iter().map(|row| (row["address"].clone(), row["value"].clone(), row["size"].clone())).collect::<Vec<_>>();
    let row = |row: &Value| json!({"address": row["address"], "value": row["value"], "pc": row["pc"], "lr": row["lr"], "task": row["task"],
        "mode": row["mode"], "window": row["window"]});
    let within: Vec<[String; 2]> = within.iter().map(|(begin, end)| [hex((*begin).into()), hex((*end).into())]).collect();
    let Some(script) = edits(&values(&left), &values(&right), limit) else {
        return json!({"within": within, "until_tick": until, "stores": [left.len(), right.len()], "status": "beyond-edit-limit", "limit": limit});
    };
    let mut hunks: Vec<Value> = Vec::new();
    let mut last: Option<(char, usize)> = None;
    for (kind, index) in script {
        let contiguous = last.is_some_and(|(previous, at)| previous == kind && at + 1 == index || previous == '-' && kind == '+');
        if !contiguous { hunks.push(json!({"stock_only": [], "candidate_only": []})); }
        let hunk = hunks.last_mut().expect("a hunk");
        if kind == '-' {
            hunk["stock_only"].as_array_mut().expect("array").push(json!({"index": index, "row": row(&left[index])}));
        } else {
            hunk["candidate_only"].as_array_mut().expect("array").push(json!({"index": index, "row": row(&right[index])}));
        }
        last = Some((kind, index));
    }
    json!({"within": within, "until_tick": until, "stores": [left.len(), right.len()],
        "status": if hunks.is_empty() { "equal" } else { "different" }, "hunks": hunks})
}

/// One Markdown row per block and per GPIO pin field of a comparison.
pub fn table(comparison: &Value) -> String {
    let text = |value: &Value| match value { Value::String(text) => text.clone(), Value::Null => "-".into(), other => other.to_string() };
    let mut out = String::from("| block | node | kind | stock stores | candidate stores | status | registers different/shared/total |\n|---|---|---|---|---|---|---|\n");
    for block in comparison["blocks"].as_array().into_iter().flatten() {
        out += &format!("| {} | {} | {} | {} | {} | {} | {}/{}/{} |\n", text(&block["base"]), text(&block["node"]), text(&block["kind"]),
            text(&block["stores"][0]), text(&block["stores"][1]), text(&block["status"]), block["registers_different"],
            block["registers_shared"], block["registers"]);
    }
    out += "\n| GPIO port.pin | field | initial | stock writes/changes | candidate writes/changes | status |\n|---|---|---|---|---|---|\n";
    for pin in comparison["pins"].as_array().into_iter().flatten() {
        out += &format!("| {}.{} | {} | {} | {}/{} | {}/{} | {} |\n", pin["port"], pin["pin"], text(&pin["field"]), text(&pin["initial"]),
            text(&pin["writes"][0]), text(&pin["changes_total"][0]), text(&pin["writes"][1]), text(&pin["changes_total"][1]), text(&pin["status"]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{RunOutcome, tests::machine_with_code};

    const CODE: u32 = 0x0010_0000;
    const DEVICES: &str = r#"{"nodes":[
        {"name":"serial_gpio","model":{"kind":"gpio","options":{"output_levels":[{"pin":{"port":11,"pin":3},"high":true}]}},
         "windows":[{"base":4294479872,"size":1052},{"base":4294480928,"size":96}]},
        {"name":"clocks","model":{"kind":"clocks"},"windows":[{"base":4294480924,"size":4}]},
        {"name":"companion","model":{"kind":"fe80-processing"},"windows":[{"base":4264656896,"size":4096},{"base":4264660992,"size":4096}]}]}"#;

    fn at(instruction: u64) -> Span { [instruction, instruction + 1, 10 * instruction, 10 * instruction + 10] }

    fn store(address: u32, value: u64, pc: u32) -> Store {
        Store { core: 0, address, size: 4, value, pc, lr: 0x1234, sp: 0xa4b000, cpsr: 0x13, task_word: 0x4005_ff0c + 56 * 42 }
    }

    #[test]
    fn the_plan_hooks_peripheral_space_and_merges_device_windows_outside_it() {
        let plan = Plan::parse(DEVICES).unwrap();
        assert_eq!(plan.hooked, vec![(0xfe31_8000, 0xfe31_9fff), PERIPHERAL]);
        assert_eq!(plan.gpio_base, Some(0xfff8_9000));
        assert_eq!(plan.windows[plan.window(0xfff8_941c).unwrap()].node, "clocks");
        assert_eq!(plan.windows[plan.window(0xfff8_9420).unwrap()].node, "serial_gpio");
        assert_eq!(plan.window(0xfff8_0000), None);
        assert!(Plan::parse(r#"{"nodes":[{"name":"g","model":{"kind":"gpio"},"windows":[]}]}"#).is_err());
        let watched = Plan::parse(DEVICES).unwrap().watching(vec![(0x4268_1000, 0x4268_1fff), (0xfe31_a000, 0xfe31_afff)]);
        assert_eq!(watched.hooked, vec![(0x4268_1000, 0x4268_1fff), (0xfe31_8000, 0xfe31_afff), PERIPHERAL]);
        assert!(watched.watches(0x4268_1004) && !watched.watches(0xfe31_8000));
    }

    #[test]
    fn task_ids_name_nodes_of_the_storing_cores_table_only() {
        assert_eq!(task_id(0, 0x4005_ff0c + 56 * 42), Some(43));
        assert_eq!(task_id(1, 0x400e_fecc + 56 * 102), Some(103));
        assert_eq!(task_id(1, 0x4005_ff0c), None);
        assert_eq!(task_id(0, 0x4005_ff0c + 4), None);
        assert_eq!(task_id(0, 0), None);
    }

    #[test]
    fn registers_keep_run_length_values_writers_and_a_sequence_hash() {
        let mut census = Census::new(Plan::parse(DEVICES).unwrap());
        for value in [1, 1, 2, 1] { census.add(&store(0xfff8_941c, value, 0x6b5c94), at(10)); }
        census.add(&store(0xfff7_0010, 5, 0x6b5ca0), at(20));
        let report = census.json();
        let blocks = report["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1]["node"], Value::Null);
        assert_eq!(blocks[1]["base"], "0xfff70000");
        assert_eq!(blocks[1]["registers"][0]["offset"], "0x10");
        let clocks = &blocks[0];
        assert_eq!(clocks["node"], "clocks");
        let register = &clocks["registers"][0];
        assert_eq!(register["stores"], 4);
        let runs: Vec<(String, u64)> = register["runs"].as_array().unwrap().iter()
            .map(|run| (run["value"].as_str().unwrap().to_owned(), run["count"].as_u64().unwrap())).collect();
        assert_eq!(runs, [("0x1".into(), 2), ("0x2".into(), 1), ("0x1".into(), 1)]);
        assert_eq!(register["writers"][0]["task"], 43);
        assert_eq!(register["writers"][0]["mode"], "svc");
        assert_eq!(register["writers"][0]["stores"], 4);
        let mut other = Census::new(Plan::parse(DEVICES).unwrap());
        for value in [1, 2, 1, 1] { other.add(&store(0xfff8_941c, value, 0x6b5c94), at(10)); }
        assert_ne!(other.json()["blocks"][0]["registers"][0]["sequence_sha256"], register["sequence_sha256"]);
    }

    #[test]
    fn run_lengths_stop_at_the_cap_while_counts_and_hash_continue() {
        let mut census = Census::new(Plan::parse(DEVICES).unwrap());
        for value in 0..(RUN_CAP as u64 + 10) { census.add(&store(0xfff8_941c, value, 0x100), at(0)); }
        let register = &census.json()["blocks"][0]["registers"][0];
        assert_eq!(register["runs"].as_array().unwrap().len(), RUN_CAP);
        assert_eq!(register["runs_complete"], false);
        assert_eq!(register["stores"], RUN_CAP as u64 + 10);
        assert_eq!(register["values"].as_array().unwrap().len(), VALUE_CAP);
        assert_eq!(register["values_omitted"], RUN_CAP as u64 + 10 - VALUE_CAP as u64);
    }

    #[test]
    fn gpio_masked_latch_stores_record_only_level_changes() {
        let mut census = Census::new(Plan::parse(DEVICES).unwrap());
        let latch = 0xfff8_9000 + 11 * 0x40;
        census.add(&store(latch, 0x0008_0008, 0x10), at(0)); // pin 3 high: declared high already
        census.add(&store(latch, 0x0008_0000, 0x20), at(1)); // pin 3 low
        census.add(&store(latch, 0x0003_0001, 0x30), at(2)); // pins 0 high, 1 low: first known levels
        census.add(&store(latch + 4, 0x0001_0001, 0x40), at(3)); // pin 0 direction out
        census.add(&store(latch + 0xc, 0x0003_0002, 0x50), at(4)); // pin 0 function 2
        census.add(&store(latch + 0xc, 0x000c_0004, 0x60), at(5)); // pin 1 function 1
        census.add(&store(latch + 0x14, 0, 0x70), at(6)); // input status: no pin field
        let pins = census.json()["gpio"]["pins"].clone();
        let rows: Vec<(u64, u64, String, u64, u64, Value)> = pins.as_array().unwrap().iter().map(|pin| (
            pin["port"].as_u64().unwrap(), pin["pin"].as_u64().unwrap(), pin["field"].as_str().unwrap().to_owned(),
            pin["writes"].as_u64().unwrap(), pin["changes_total"].as_u64().unwrap(), pin["changes"][0]["pc"].clone())).collect();
        assert_eq!(rows, [
            (11, 0, "latch".into(), 1, 1, json!("0x30")),
            (11, 0, "direction".into(), 1, 1, json!("0x40")),
            (11, 0, "function".into(), 1, 1, json!("0x50")),
            (11, 1, "latch".into(), 1, 1, json!("0x30")),
            (11, 1, "function".into(), 1, 1, json!("0x60")),
            (11, 3, "latch".into(), 2, 1, json!("0x20")),
        ]);
        let pin3 = &pins.as_array().unwrap()[5];
        assert_eq!(pin3["initial"], 1);
        assert_eq!(pin3["changes"][0]["from"], 1);
        assert_eq!(pin3["changes"][0]["to"], 0);
        assert_eq!(pin3["changes"][0]["window"], json!(at(1)));
        assert_eq!(pins.as_array().unwrap()[2]["changes"][0]["to"], 2);
    }

    #[test]
    fn comparison_names_equal_different_and_one_sided_registers_and_pins() {
        let plan = Plan::parse(DEVICES).unwrap();
        let latch = 0xfff8_9000 + 11 * 0x40;
        let (mut stock, mut candidate) = (Census::new(plan.clone()), Census::new(plan));
        for census in [&mut stock, &mut candidate] {
            census.add(&store(0xfff8_941c, 1, 0x10), at(0));
            census.add(&store(latch + 4, 0x0001_0001, 0x10), at(0));
        }
        for value in [5, 5, 6, 7] { stock.add(&store(0xfff8_9000, value, 0x20), at(1)); }
        for value in [5, 5, 6, 8] { candidate.add(&store(0xfff8_9000, value, 0x30), at(1)); }
        stock.add(&store(latch, 0x0001_0001, 0x40), at(2));
        stock.add(&store(0xfff7_0000, 1, 0x50), at(3));
        candidate.add(&store(0xfff6_0000, 1, 0x60), at(3));
        let comparison = compare(&stock.json(), &candidate.json()).unwrap();
        let statuses: Vec<(String, String)> = comparison["blocks"].as_array().unwrap().iter()
            .map(|block| (block["base"].as_str().unwrap().to_owned(), block["status"].as_str().unwrap().to_owned())).collect();
        assert_eq!(statuses, [("0xfff60000".into(), "candidate-only".into()), ("0xfff70000".into(), "stock-only".into()),
            ("0xfff89000".into(), "different".into()), ("0xfff8941c".into(), "equal".into())]);
        let gpio = &comparison["blocks"][2];
        assert_eq!(gpio["registers"], 3);
        let differences = gpio["differences"].as_array().unwrap();
        assert_eq!(differences.len(), 2);
        assert_eq!(differences[0]["offset"], "0x0");
        assert_eq!(differences[0]["relation"]["divergence"]["run"], 2);
        assert_eq!(differences[0]["relation"]["divergence"]["store"], 4);
        assert_eq!(differences[0]["values_only_stock"], json!(["0x7"]));
        assert_eq!(differences[0]["values_only_candidate"], json!(["0x8"]));
        assert_eq!(differences[0]["writers_only_stock"].as_array().unwrap().len(), 1);
        assert_eq!(differences[1]["offset"], "0x2c0");
        assert_eq!(differences[1]["status"], "stock-only");
        let pins: Vec<(String, String)> = comparison["pins"].as_array().unwrap().iter()
            .map(|pin| (pin["field"].as_str().unwrap().to_owned(), pin["status"].as_str().unwrap().to_owned())).collect();
        assert_eq!(pins, [("direction".into(), "equal".into()), ("latch".into(), "stock-only".into())]);
        let table = table(&comparison);
        assert!(table.contains("| 0xfff89000 | serial_gpio | gpio | 6 | 5 | different | 2/0/3 |"), "{table}");
        assert!(table.contains("| 11.0 | latch | - | 1/1 | -/- | stock-only |"), "{table}");
    }

    #[test]
    fn a_shorter_side_agreeing_through_its_checkpoints_is_shared_and_a_later_divergence_is_located_between_two() {
        let plan = Plan::parse(DEVICES).unwrap();
        let census = |stores: u64, changed: Option<u64>, ticks: u64| {
            let mut census = Census::new(plan.clone());
            for index in 0..stores {
                let value = if Some(index) == changed { 7 } else { index % 2 };
                census.add(&store(0xfff8_941c, value, 0x10), [index, index + 1, index * ticks, (index + 1) * ticks]);
            }
            census.json()
        };
        let stock = census(3000, None, 10);
        let register = |comparison: &Value| comparison["blocks"][0]["differences"][0].clone();
        let shorter = register(&compare(&stock, &census(2500, None, 1)).unwrap());
        assert_eq!(shorter["status"], "prefix-tail-unverified");
        assert_eq!(shorter["relation"]["agree_through"], 2048);
        assert_eq!(shorter["relation"]["shorter"], "candidate");
        assert_eq!(shorter["relation"]["explained_by_coverage"], true);
        let changed = register(&compare(&stock, &census(3000, Some(1500), 10)).unwrap());
        assert_eq!(changed["status"], "different");
        assert_eq!(changed["relation"]["divergence"]["stores"], json!([1025, 2048]));
        let runs = register(&compare(&census(3, None, 10), &census(5, None, 10)).unwrap());
        assert_eq!(runs["status"], "equal-over-shared");
        assert_eq!(runs["relation"]["agree_through"], 3);
    }

    #[test]
    fn the_word_stream_names_exactly_the_words_one_side_omits_or_adds_within_the_shared_ticks() {
        let row = |value: u64, tick: u64| json!({"address": "0xfff8405c", "value": hex(value), "size": 4, "pc": "0x64c4e0",
            "lr": "0x6a5754", "task": 1, "mode": "svc", "window": [tick, tick + 1, tick, tick + 1]});
        let stock: Vec<Value> = [0x23, 0xd556, 0x10, 0xdf12, 0xe0f0, 0x11].iter().enumerate().map(|(tick, value)| row(*value, tick as u64)).collect();
        let mut candidate: Vec<Value> = [0x23, 0x10, 0xe0f0, 0x77, 0x11, 0x99].iter().enumerate().map(|(tick, value)| row(*value, tick as u64)).collect();
        candidate.push(json!({"address": "0xfff84000", "value": "0x1", "size": 4, "window": [0, 1, 0, 1]}));
        let tx = [(0xfff8_405c, 0xfff8_405f)];
        let report = stream(&stock, &candidate, &tx, 6, 100);
        assert_eq!(report["stores"], json!([6, 6]));
        let words = |side: &str| -> Vec<Value> { report["hunks"].as_array().unwrap().iter()
            .flat_map(|hunk| hunk[side].as_array().unwrap().iter().map(|word| word["row"]["value"].clone())).collect() };
        assert_eq!(words("stock_only"), [json!("0xd556"), json!("0xdf12")]);
        assert_eq!(words("candidate_only"), [json!("0x77"), json!("0x99")]);
        assert_eq!(stream(&stock, &candidate, &tx, 5, 100)["stores"], json!([5, 5]));
        assert_eq!(stream(&stock, &stock, &tx, 10, 100)["status"], "equal");
        assert_eq!(stream(&stock, &candidate, &[(0xfff8_4000, 0xfff8_405f)], 6, 100)["stores"], json!([6, 7]));
        assert_eq!(edits(&[1, 2, 3], &[4, 5, 6], 2), None);
    }

    #[test]
    fn a_pin_change_the_other_side_lacks_is_shared_only_past_that_sides_last_tick() {
        let plan = Plan::parse(DEVICES).unwrap();
        let latch = 0xfff8_9000 + 11 * 0x40;
        let mut stock = Census::new(plan.clone());
        stock.add(&store(latch, 0x0001_0001, 0x10), at(1));
        stock.add(&store(latch, 0x0001_0000, 0x10), at(5));
        let candidate = |end: u64| {
            let mut census = Census::new(plan.clone());
            census.add(&store(latch, 0x0001_0001, 0x10), at(1));
            census.add(&store(0xfff8_941c, 0, 0x10), at(end));
            census.json()
        };
        let status = |end: u64| compare(&stock.json(), &candidate(end)).unwrap()["pins"][0]["status"].clone();
        assert_eq!(status(2), "equal-over-shared");
        assert_eq!(status(9), "different");
    }

    #[test]
    fn raw_ranges_are_hexadecimal_and_end_exclusive() {
        assert_eq!(parse_ranges("0xfff84000-0xfff84040,fff89000-fff89480").unwrap(),
            vec![(0xfff8_4000, 0xfff8_403f), (0xfff8_9000, 0xfff8_947f)]);
        assert!(parse_ranges("0x10-0x10").is_err());
        assert!(parse_ranges("0x10").is_err());
    }

    #[test]
    fn guest_stores_into_peripheral_space_are_logged_with_their_registers_and_reads_and_ram_stores_are_not() {
        let mut machine = machine_with_code(&[0xeaff_fffe]);
        let directory = std::env::temp_dir().join(format!("device-store-log-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("census.json");
        let raw = directory.join("raw.jsonl");
        let devices = machine.document.devices.get().to_owned();
        let mut collector = Collector::begin(&machine.session, Plan::parse(&devices).unwrap(), path.clone(),
            Some((raw.clone(), vec![(0xfff8_9000, 0xfff8_947f)]))).unwrap();
        // movw r0, #0x92c0; movt r0, #0xfff8; movw r1, #8; movt r1, #8; str r1, [r0]; mov r1, #0; movt r1, #8;
        // str r1, [r0]; ldr r2, [r0]; movw r3, #0x100; movt r3, #0x10; str r1, [r3]
        let code = [0xe30902c0u32, 0xe34f0ff8, 0xe3001008, 0xe3401008, 0xe5801000, 0xe3a01000, 0xe3401008,
            0xe5801000, 0xe5902000, 0xe3003100, 0xe3403010, 0xe5831000];
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
        machine.session.board.write_physical(u64::from(CODE), &bytes).unwrap();
        machine.session.board.write_physical(u64::from(TASK_CELLS[0].0 - 0x4000_0000), &(0x4005_ff0cu32 + 56 * 42).to_le_bytes()).unwrap();
        machine.session.board.write_register(0, Register::Pc, u64::from(CODE)).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(14)), 0x0069_e4fc).unwrap();
        // A stopping trace site at the entry gives the processor an instruction entry the stores must not report.
        machine.traces.add_sites(&machine.session, std::collections::BTreeMap::from([(CODE, "entry".to_owned())])).unwrap();
        collector.begin_advance(&machine.session);
        assert_eq!(machine.run(code.len() as u64), RunOutcome::Stopped);
        assert_eq!(machine.run(code.len() as u64), RunOutcome::Completed);
        collector.collect(&machine.session).unwrap();
        collector.disarm(&machine.session).unwrap();
        drop(collector);
        let report: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let lines: Vec<Value> = std::fs::read_to_string(&raw).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(report["stores"], 2);
        let block = &report["blocks"][0];
        assert_eq!(block["node"], "serial_gpio");
        assert_eq!(block["registers"][0]["address"], "0xfff892c0");
        assert_eq!(block["registers"][0]["writers"][0]["pc"], hex((CODE + 16).into()));
        assert_eq!(block["registers"][0]["writers"][0]["lr"], "0x69e4fc");
        assert_eq!(block["registers"][0]["writers"][0]["task"], 43);
        let pins = report["gpio"]["pins"].as_array().unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!((pins[0]["port"].as_u64(), pins[0]["pin"].as_u64(), pins[0]["changes_total"].as_u64()), (Some(11), Some(3), Some(1)));
        assert_eq!(pins[0]["changes"][0]["pc"], hex((CODE + 28).into()));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["value"], "0x80000");
        assert!(lines[0]["window"][0].as_u64().unwrap() < lines[0]["window"][1].as_u64().unwrap());
    }
}
