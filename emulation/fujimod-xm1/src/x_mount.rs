//! An X-mount lens on serial port 2, by the run document's `x_mount_lens`.
//! Read in stock's bytes: the words, the pages' form, the registers, the pins and the edges the camera waits for. Recorded on
//! a camera with one lens: its description and profile, 64 words, and how long its movements take.
//! Declared: the transfer rate, when the attention line falls and rises at the attach, the order of the pages, the place
//! after a start, and every answer without a row in `values`.

mod contrast;
mod lens;
mod port;
mod wire;

use crate::bridge::sha256;
use fujimod_emulator::session::Session;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::exr2::gpio::{Pads, interrupt_signal};
use fujimod_emulator_devices::exr2::irq::Inputs;
use fujimod_emulator_devices::graph::{DeviceGraph, Mapping, validate_mappings};
use fujimod_emulator_devices::parts::pins::{Pin, Pins};
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_exr2_plan::{CoreInterrupts, Resources};
use contrast::{Contrast, ContrastOutput};
use fujimod_emulator_imaging::scene::StatisticsFrames;
use lens::{Lens, Place};
use port::{CHANNEL_BYTES, PORT, PORT_BYTES, RECEIVE_CHANNEL, Register, SerialPort};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::path::PathBuf;
use wire::{CommandId, Page, PageHeader};

const NAME: &str = "x-mount-lens";
/// Owns DMA channel 2, which the boot loader's serial program also uses.
const CHANNEL_NODE: &str = "power_peripherals";
const PORT_NODE: &str = "lens_serial";
const CORE: usize = 0;
/// The receive channel's row 3 in stock's table `0x7c9124`.
const TRANSFER_LINE: u32 = 94;
const ATTENTION_LINE: u32 = 15;
const REMOVAL_LINE: u32 = 12;
pub(crate) const TICKS_PER_SECOND: u64 = 1000 * crate::machine::TICKS_PER_MS;
/// Declared: 4 Mbit/s.
const BYTE_TICKS: u64 = 24;
/// Declared: nothing drives the camera's input.
const IDLE: u8 = 0xff;

const fn pin(port: u8, pin: u8) -> Pin { Pin { port, pin } }
const DETECTION: Pin = pin(0, 4);
const ATTENTION: Pin = pin(0, 7);
const SUPPLIES: [Pin; 2] = [pin(2, 14), pin(2, 15)];
/// What stock takes for fitting contacts at `0x6c28f4`.
const CONTACTS: [(Pin, bool); 4] = [(pin(2, 12), true), (pin(13, 8), true), (pin(13, 2), false), (pin(13, 5), true)];

const DESCRIPTION_BYTES: usize = 0x80;
const PROFILE_PAGE_BYTES: usize = 0x800;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Fault { NeverAnswers, StaysBusy, MovementNeverEnds }

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    #[default]
    FixedAperture,
    /// Experimental: no such lens is recorded.
    ElectronicAperture,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DataFile { path: PathBuf, sha256: String }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Options {
    data: DataFile,
    #[serde(default)]
    kind: Kind,
    #[serde(default)]
    values: BTreeMap<CommandId, u16>,
    travel: [Place; 2],
    /// Steps per second.
    top_speed: NonZeroU16,
    attached: bool,
    #[serde(default)]
    fault: Option<Fault>,
    #[serde(default)]
    contrast: Option<Contrast>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Change {
    Attach,
    Detach,
    /// In the middle of the next transfer of more than one word.
    DetachInPage,
    DetachInWord,
    Fault(Fault),
}

/// The description, the second page and the profile.
struct LensData(Vec<u8>);
impl LensData {
    fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let profile = bytes.len().checked_sub(2 * DESCRIPTION_BYTES).filter(|bytes| bytes % PROFILE_PAGE_BYTES == 0).ok_or("the lens data end inside a page")?;
        // Stock writes past its bank from 129 pages on.
        if !(4..=128).contains(&(profile / PROFILE_PAGE_BYTES)) { return Err("a lens profile has 4 to 128 pages".into()); }
        Ok(Self(bytes))
    }
    fn profile_pages(&self) -> u16 { ((self.0.len() - 2 * DESCRIPTION_BYTES) / PROFILE_PAGE_BYTES) as u16 }
    fn page(&self, page: Page, header: PageHeader) -> &[u8] {
        let (description, rest) = self.0.split_at(DESCRIPTION_BYTES);
        let (second, profile) = rest.split_at(DESCRIPTION_BYTES);
        match page {
            Page::Description => description,
            Page::Second => second,
            Page::Camera => &[],
            Page::Profile => profile.chunks_exact(PROFILE_PAGE_BYTES).nth(header.0.into()).unwrap_or(&[]),
        }
    }
}

struct Model { data: LensData, kind: Kind, values: BTreeMap<CommandId, u16>, travel: [Place; 2], top_speed: NonZeroU16 }

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Leaving { InPage, InWord }

#[derive(Clone, Debug, Deserialize, Serialize)]
struct State {
    lens: Lens,
    attached: bool,
    leaving: Option<Leaving>,
    port: SerialPort,
    /// DMA channel 2 carries the lens port's program.
    claimed: bool,
    contrast_due: Option<u64>,
    levels: [bool; 2],
    changes: Vec<(u64, Changed)>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Changed { Attached, Detached, DetachedInTransfer, SupplyOn, SupplyOff, AttentionFell, AttentionRose }

/// Stands in the place of `inner`, whose registers it passes on.
struct XMountLens { inner: Box<dyn Device>, options: Options, model: Model, board: Board, absent: Vec<(Pin, bool)>, contrast: Option<ContrastOutput>, state: State }

struct Board { pads: Pads, interrupts: Inputs, statistics: Option<StatisticsFrames> }

impl XMountLens {
    fn pins(&self, now: u64) -> Result<Vec<(Pin, bool)>, String> {
        if !self.state.attached { return Ok(self.absent.clone()); }
        let pad = self.board.pads.pad_state(ATTENTION)?;
        let camera_pulls = pad.direction == Some(1) && pad.latch == Some(0);
        let attention = !camera_pulls && !self.state.lens.pulls_attention(now);
        Ok([(DETECTION, false), (ATTENTION, attention)].into_iter().chain(CONTACTS).collect())
    }

    fn supplied(&self) -> Result<bool, String> {
        let on = |pin| Ok::<_, String>(self.board.pads.output_level(pin)? == Some(true));
        Ok(self.state.attached && on(SUPPLIES[0])? && on(SUPPLIES[1])?)
    }

    /// The levels of the attention and the removal line, where the camera has chosen levels.
    fn lines(&self) -> Result<[bool; 2], String> {
        let level = |line, pin, only_high: bool| -> Result<bool, String> {
            let source = self.board.interrupts.source(line)?;
            let sense = source.mode180.unwrap_or(0);
            // Line 12 also serves other sources of stock's table, with other senses.
            if !source.enabled || source.source_config || sense == 0 || only_high && sense != 1 { return Ok(false); }
            Ok(interrupt_signal(false, sense.into(), false, self.board.pads.input_level(pin)?)?.1)
        };
        Ok([level(ATTENTION_LINE, ATTENTION, false)?, level(REMOVAL_LINE, DETECTION, true)?])
    }

    fn settle(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        let now = cx.now();
        let supplied = self.supplied()?;
        if supplied != self.state.lens.supplied() {
            self.state.changes.push((now, if supplied { Changed::SupplyOn } else { Changed::SupplyOff }));
            self.state.lens.supply(now, supplied);
        }
        self.state.lens.advance(now);
        for (pin, high) in self.pins(now)? {
            if self.board.pads.input_level(pin)? == high { continue; }
            self.board.pads.input(cx, pin, high)?;
            if pin != ATTENTION { continue; }
            self.state.changes.push((now, if high { Changed::AttentionRose } else { Changed::AttentionFell }));
            let source = self.board.interrupts.source(ATTENTION_LINE)?;
            let sense = source.mode140.unwrap_or(0);
            if source.source_config && sense != 0 && interrupt_signal(true, sense.into(), !high, high)?.1 { cx.raise_irq(CORE, ATTENTION_LINE)?; }
        }
        for ((line, high), before) in [ATTENTION_LINE, REMOVAL_LINE].into_iter().zip(self.lines()?).zip(&mut self.state.levels) {
            if high != *before {
                cx.set_core_irq(CORE, line, high)?;
                *before = high;
            }
        }
        Ok(())
    }

    fn settled(&self, now: u64) -> Result<bool, String> {
        let pins = self.pins(now)?.into_iter().map(|(pin, high)| Ok(self.board.pads.input_level(pin)? == high)).collect::<Result<Vec<_>, String>>()?;
        Ok(pins.into_iter().all(|settled| settled) && self.supplied()? == self.state.lens.supplied() && self.lines()? == self.state.levels)
    }

    fn leaves_at(&self) -> Option<u64> {
        let transfer = self.state.port.transfer()?;
        let page = transfer.bytes > 4;
        (self.state.leaving? == if page { Leaving::InPage } else { Leaving::InWord }).then(|| transfer.middle())
    }

    fn own_deadline(&self, now: u64) -> Option<u64> {
        if !self.settled(now).unwrap_or(false) { return Some(now); }
        [self.state.lens.next_change(now), self.state.port.transfer().map(port::Transfer::due), self.leaves_at(), self.state.contrast_due].into_iter().flatten().min()
    }

    fn work(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        let now = cx.now();
        if self.leaves_at().is_some_and(|at| at <= now) {
            self.state.leaving = None;
            self.detach(now, Changed::DetachedInTransfer);
        }
        if let Some(transfer) = self.state.port.finish(now) {
            let mut sent = vec![0; transfer.bytes];
            cx.ram_read(transfer.source, &mut sent)?;
            let mut received = vec![IDLE; transfer.bytes];
            if transfer.whole() == transfer.bytes {
                if let Some(answer) = self.state.lens.exchange(now, &sent, &self.model) { received = answer; }
            }
            cx.ram_write(transfer.target, &received)?;
            cx.raise_irq(CORE, TRANSFER_LINE)?;
        }
        self.settle(cx)?;
        if let (Some(contrast), Some(due)) = (&self.contrast, &mut self.state.contrast_due) && *due <= now {
            contrast.show(self.state.lens.place(now))?;
            *due = now + contrast::PERIOD;
        }
        Ok(())
    }

    fn detach(&mut self, now: u64, how: Changed) {
        self.state.attached = false;
        self.state.changes.push((now, how));
        if let Some(transfer) = self.state.port.transfer_mut() { transfer.cut_at(now); }
    }

    fn change(&mut self, now: u64, change: Change) -> Result<(), String> {
        match change {
            Change::Attach if self.state.attached => return Err("a lens is on already".into()),
            Change::Detach | Change::DetachInPage | Change::DetachInWord if !self.state.attached => return Err("no lens is on".into()),
            Change::Attach => {
                self.state.attached = true;
                self.state.changes.push((now, Changed::Attached));
            }
            Change::Detach => self.detach(now, Changed::Detached),
            Change::DetachInPage => self.state.leaving = Some(Leaving::InPage),
            Change::DetachInWord => self.state.leaving = Some(Leaving::InWord),
            Change::Fault(fault) => self.state.lens.fail(fault),
        }
        Ok(())
    }

    fn decode(&self, saved: &Checkpoint) -> Result<State, String> {
        let (options, state): (Options, State) = saved.decode(NAME)?;
        let [inner] = saved.children() else { return Err("invalid lens checkpoint".into()) };
        if options != self.options { return Err("the checkpoint holds another lens".into()); }
        self.inner.validate_checkpoint(inner)?;
        Ok(state)
    }

    fn own(&self, address: u64, width: u8, value: Option<u32>) -> Option<Register> {
        let register = Register::at(address, width)?;
        let claimed = value.and_then(|value| register.claims(value)).unwrap_or(self.state.claimed);
        (claimed || !self.passes(register)).then_some(register)
    }
    fn passes(&self, register: Register) -> bool { matches!(register, Register::Channel(port::Direction::Transmit, _)) }
}

impl Device for XMountLens {
    fn name(&self) -> &'static str { NAME }

    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 {
        let Some(register) = self.own(address, width, None) else { return self.inner.read(cx, address, width) };
        self.state.port.read(register).unwrap_or_else(|error| { cx.unsupported(error); 0 }).into()
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        let Some(register) = self.own(address, width, Some(value as u32)) else {
            if Register::at(address, width).is_some_and(|register| register.claims(value as u32).is_some()) { self.state.claimed = false; }
            return self.inner.write(cx, address, width, value);
        };
        self.state.claimed |= register.claims(value as u32).is_some();
        if let Err(error) = self.state.port.write(cx.now(), register, value as u32) { cx.unsupported(error); }
    }

    fn pollable(&self, address: u64, width: u8) -> bool { self.own(address, width, None).is_none() && self.inner.pollable(address, width) }

    fn next_deadline(&self, now: u64) -> Option<u64> { self.inner.next_deadline(now).into_iter().chain(self.own_deadline(now)).min() }

    fn event(&mut self, cx: &mut Cx<'_>, token: u64) {
        self.inner.event(cx, token);
        self.advance(cx);
    }

    fn advance(&mut self, cx: &mut Cx<'_>) {
        self.inner.advance(cx);
        let now = cx.now();
        let mut cursor = now;
        while let Some(due) = self.own_deadline(cursor).filter(|due| *due <= now) {
            cursor = due;
            cx.at_tick(due, |cx| if let Err(error) = self.work(cx) { cx.fail(error); });
            if cx.refusal().is_some() { return; }
        }
    }

    fn save(&self) -> Value { json!({"inner": self.inner.save(), "lens": self.state}) }
    fn checkpoint(&self) -> Result<Checkpoint, String> { Ok(Checkpoint::encode(NAME, &(&self.options, &self.state))?.with_children(vec![self.inner.checkpoint()?])) }
    fn validate_checkpoint(&self, saved: &Checkpoint) -> Result<(), String> { self.decode(saved).map(|_| ()) }
    fn restore_checkpoint(&mut self, saved: &Checkpoint) -> Result<(), String> {
        let state = self.decode(saved)?;
        self.inner.restore_checkpoint(&saved.children()[0])?;
        self.state = state;
        Ok(())
    }
    fn fingerprint(&self) -> Result<Value, String> { Ok(json!({"inner": self.inner.fingerprint()?, "lens": self.state})) }
}

/// `gpio` names the node of the pins.
pub(crate) fn install(graph: &mut DeviceGraph, nodes: &mut BTreeMap<String, usize>, options: Option<&Options>, gpio: &str, resources: &Resources, interrupts: &[CoreInterrupts]) -> Result<(), String> {
    let Some(options) = options else { return Ok(()) };
    let bytes = std::fs::read(&options.data.path).map_err(|error| format!("{}: {error}", options.data.path.display()))?;
    if sha256(&bytes) != options.data.sha256 { return Err("the lens data differ from their digest".into()); }
    let interrupts = interrupts.iter().find(|controller| controller.core == CORE).ok_or("the lens needs core 0's interrupt controller")?.inputs.clone();
    let statistics = resources.inputs.statistics.get("live_statistics").map(|frames| StatisticsFrames(frames.0.clone()));
    install_with(graph, nodes, options.clone(), bytes, Board { pads: resources.pads(gpio)?, interrupts, statistics })
}

fn install_with(graph: &mut DeviceGraph, nodes: &mut BTreeMap<String, usize>, options: Options, data: Vec<u8>, board: Board) -> Result<(), String> {
    if options.travel[0] >= options.travel[1] { return Err("a lens's travel goes from its first place to a later one".into()); }
    let node = |name: &str| nodes.get(name).copied().ok_or_else(|| format!("the lens needs the node {name}"));
    let (id, port) = (node(CHANNEL_NODE)?, node(PORT_NODE)?);
    graph.nodes[port].mappings.clear();
    let windows = [Mapping { base: PORT, size: PORT_BYTES }, Mapping { base: RECEIVE_CHANNEL, size: CHANNEL_BYTES }];
    validate_mappings(&windows, graph.nodes.iter().flat_map(|node| &node.mappings))?;
    let sources = graph.nodes[port].native_dependencies.iter().chain(&graph.nodes[id].native_dependencies).copied().chain([node("irq0")?]);
    let mut sources: Vec<usize> = sources.filter(|source| *source != id).collect();
    sources.sort_unstable();
    sources.dedup();
    graph.depend_on(id, sources)?;
    let absent = [DETECTION, ATTENTION].into_iter().chain(CONTACTS.map(|(pin, _)| pin))
        .map(|pin| Ok((pin, pin == DETECTION || board.pads.input_level(pin)?))).collect::<Result<_, String>>()?;
    let contrast = options.contrast.map(|contrast| Ok::<_, String>(ContrastOutput::new(contrast, board.statistics.as_ref().ok_or("the lens's contrast needs live_statistics")?))).transpose()?;
    let model = Model { data: LensData::parse(data)?, kind: options.kind, values: options.values.clone(), travel: options.travel, top_speed: options.top_speed };
    let state = State { lens: Lens::new(options.fault), attached: options.attached, leaving: None, port: SerialPort::default(), claimed: false,
        contrast_due: contrast.is_some().then_some(0), levels: [false; 2], changes: Vec::new() };
    let place = &mut graph.nodes[id];
    place.mappings.extend(windows);
    let inner = std::mem::replace(&mut place.device, Box::new(crate::face_search::Vacant));
    place.device = Box::new(XMountLens { inner, options, model, board, absent, contrast, state });
    if nodes.insert(NAME.into(), id).is_some() { return Err(format!("run document uses reserved node name {NAME}")); }
    Ok(())
}

pub fn apply(session: &mut Session, change: Change) -> Result<(), String> {
    let id = *session.nodes.get(NAME).ok_or("the run document has no lens")?;
    session.board.device_input::<XMountLens, _>(id, |lens, cx| {
        lens.change(cx.now(), change)?;
        lens.settle(cx)
    })
}

pub fn receipt(session: &Session) -> Result<Option<Value>, String> {
    let Some(&id) = session.nodes.get(NAME) else { return Ok(None) };
    session.board.inspect_device::<XMountLens, _>(id, |device| {
        let State { lens, attached, port, changes, .. } = &device.state;
        Ok(json!({"attached": attached, "supplied": lens.supplied(), "place": lens.place(session.board.now()), "transfers": port.transfers(), "changes": changes, "record": lens.record()}))
    }).map(Some)
}

#[cfg(test)]
mod tests;
