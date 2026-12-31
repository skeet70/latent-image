//! A declared model of the block at `0xfff6f000`, which turns packed 4:2:2 pictures by quarter turns.
//! The registers are those stock's driver at `0x68d86c..0x68de00` uses. The time and the
//! chroma of a turned pair, which is its first pixel's, are choices.

use fujimod_emulator::session::Session;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::graph::DeviceGraph;
use fujimod_emulator_devices::{Cx, Device};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const NAME: &str = "declared-image-turn";
pub(crate) const BASE: u64 = 0xfff6_f000;
/// The part of the address space the processors see, which the catalog leaves out.
pub(crate) const PAGE: usize = 0x1000;
const SIZE: u64 = 0x28;
const CONTROL: u64 = 0;
const START: u64 = 4;
const MODE: u64 = 8;
const LINES: u64 = 0xc;
const EXTENT: u64 = 0x10;
const SOURCE: u64 = 0x14;
const TARGET: u64 = 0x18;
const STATUS: u64 = 0x1c;
const ACKNOWLEDGE: u64 = 0x20;
const ENABLE: u64 = 0x24;
const IDLE: u32 = 0x1_0000;
/// Stock takes bits 0, 1, 16 and 17 as errors at `0xda9a60` and enables this one.
const DONE: u32 = 0x1000_0000;
/// Stock's interrupt 36 in its table at `0x7c9124`.
const LINE: u32 = 59;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Turn { None, Clockwise, Half, Counterclockwise }

impl Turn {
    /// Stock turns a photo of EXIF orientation 6 with code 1.
    fn parse(code: u32) -> Option<Self> {
        Some(match code {
            0 => Self::None,
            1 => Self::Clockwise,
            2 => Self::Half,
            3 => Self::Counterclockwise,
            _ => return None,
        })
    }

    /// The source pixel of target pixel `(x, y)`.
    fn source(self, (width, height): (usize, usize), (x, y): (usize, usize)) -> (usize, usize) {
        match self {
            Self::None => (x, y),
            Self::Clockwise => (y, height - 1 - x),
            Self::Half => (width - 1 - x, height - 1 - y),
            Self::Counterclockwise => (width - 1 - y, x),
        }
    }

    fn picture(self, source: &[u8], width: usize, height: usize) -> Vec<u8> {
        let (columns, rows) = match self {
            Self::None | Self::Half => (width, height),
            Self::Clockwise | Self::Counterclockwise => (height, width),
        };
        let group = |(x, y): (usize, usize)| 2 * (y * width + (x & !1));
        let mut target = Vec::with_capacity(source.len());
        for y in 0..rows {
            for x in (0..columns).step_by(2) {
                let [first, second] = [x, x + 1].map(|x| self.source((width, height), (x, y)));
                target.extend([source[group(first) + (first.0 & 1)], source[group(second) + (second.0 & 1)]]);
                target.extend_from_slice(&source[group(first) + 2..][..2]);
            }
        }
        target
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Request { tick: u64, code: u32, turn: Turn, width: usize, height: usize, source: u64, target: u64 }

#[derive(Default, Deserialize, Serialize)]
struct Record { registers: BTreeMap<u64, u32>, idle: bool, due: Option<u64>, requests: Vec<Request> }

struct ImageTurn { ticks: u64, record: Record }

impl ImageTurn {
    fn register(&self, offset: u64) -> u32 { self.record.registers.get(&offset).copied().unwrap_or(0) }

    fn start(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        let (mode, extent) = (self.register(MODE), self.register(EXTENT));
        let (width, height) = ((extent >> 16) as usize + 1, (extent & 0xffff) as usize + 1);
        let turn = Turn::parse(mode & 7).ok_or_else(|| format!("image turn code {} is unknown", mode & 7))?;
        if self.register(LINES) != 0 || width % 8 != 0 || height % 8 != 0 || width > 8192 || height > 8192 {
            return Err(format!("image turn of {width}x{height} with line controls {:#x} is unknown", self.register(LINES)));
        }
        let [source, target] = [SOURCE, TARGET].map(|offset| u64::from(self.register(offset)));
        if source.abs_diff(target) < (2 * width * height) as u64 {
            return Err("the turned picture overlaps its source".into());
        }
        self.record.requests.push(Request { tick: cx.now(), code: mode & 7, turn, width, height, source, target });
        self.record.due = Some(cx.now() + self.ticks);
        self.record.idle = false;
        Ok(())
    }

    fn complete(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        if self.record.due.is_none_or(|due| cx.now() < due) { return Ok(()); }
        self.record.due = None;
        self.record.idle = true;
        let request = self.record.requests.last().ok_or("an image turn is due without its request")?;
        let mut picture = vec![0; 2 * request.width * request.height];
        cx.ram_read(request.source, &mut picture)?;
        cx.ram_write(request.target, &request.turn.picture(&picture, request.width, request.height))?;
        *self.record.registers.entry(STATUS).or_default() |= DONE;
        cx.raise_irq(0, LINE)
    }

    fn offset(cx: &mut Cx<'_>, address: u64, width: u8) -> Option<u64> {
        let offset = address.wrapping_sub(BASE);
        if width == 4 && offset % 4 == 0 && offset < SIZE { Some(offset) } else { cx.unmodeled(); None }
    }
}

impl Device for ImageTurn {
    fn name(&self) -> &'static str { NAME }

    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 {
        match Self::offset(cx, address, width) {
            Some(CONTROL) => u64::from(if self.record.idle { IDLE } else { 0 }),
            Some(offset) => self.register(offset).into(),
            None => 0,
        }
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        let Some(offset) = Self::offset(cx, address, width) else { return };
        let value = value as u32;
        match offset {
            CONTROL if value & !IDLE == 0 => {
                self.record.due = None;
                self.record.idle = true;
            }
            START if value == 1 && self.record.due.is_none() => {
                if let Err(error) = self.start(cx) { cx.unsupported(error); }
            }
            ACKNOWLEDGE => *self.record.registers.entry(STATUS).or_default() &= !value,
            MODE | LINES | EXTENT | SOURCE | TARGET if self.record.due.is_none() => { self.record.registers.insert(offset, value); }
            ENABLE => { self.record.registers.insert(offset, value); }
            _ => cx.unmodeled(),
        }
    }

    fn pollable(&self, address: u64, _: u8) -> bool { address == BASE }

    fn next_deadline(&self, _: u64) -> Option<u64> { self.record.due }

    fn event(&mut self, cx: &mut Cx<'_>, _: u64) { self.advance(cx); }

    fn advance(&mut self, cx: &mut Cx<'_>) {
        if let Err(error) = self.complete(cx) { cx.fail(error); }
    }

    fn save(&self) -> Value { json!(self.record) }

    fn checkpoint(&self) -> Result<Checkpoint, String> { Checkpoint::encode(NAME, &self.record) }

    fn validate_checkpoint(&self, state: &Checkpoint) -> Result<(), String> {
        let record: Record = state.decode(NAME)?;
        if record.due.is_some() && record.requests.is_empty() { return Err("invalid image turn checkpoint".into()); }
        Ok(())
    }

    fn restore_checkpoint(&mut self, state: &Checkpoint) -> Result<(), String> {
        self.validate_checkpoint(state)?;
        self.record = state.decode(NAME)?;
        Ok(())
    }

    fn fingerprint(&self) -> Result<Value, String> { Ok(self.save()) }
}

/// Adds the block to an unopened graph.
pub(crate) fn install(graph: &mut DeviceGraph, nodes: &mut BTreeMap<String, usize>, ticks: Option<u64>) -> Result<(), String> {
    let Some(ticks) = ticks else { return Ok(()) };
    if ticks == 0 { return Err("the declared image turn takes at least one tick".into()); }
    let id = graph.register(BASE, SIZE, Box::new(ImageTurn { ticks, record: Record::default() }))?;
    if nodes.insert(NAME.into(), id).is_some() { return Err(format!("run document uses reserved node name {NAME}")); }
    Ok(())
}

pub(crate) fn receipt(session: &Session) -> Result<Option<Value>, String> {
    session.nodes.get(NAME).map(|&id| session.board.inspect_device::<ImageTurn, _>(id, |turn| Ok(json!(turn.record.requests)))).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_emulator_devices::test_host::TestHost;

    const WIDTH: usize = 16;
    const HEIGHT: usize = 8;

    fn luminance(picture: &[u8], width: usize, x: usize, y: usize) -> u8 { picture[2 * (y * width + (x & !1)) + (x & 1)] }

    fn turned(code: u64) -> Vec<u8> {
        let mut host = TestHost { ram: vec![0; 0x2000], ..TestHost::default() };
        for (index, byte) in host.ram[0x1000..][..2 * WIDTH * HEIGHT].iter_mut().enumerate() { *byte = index as u8; }
        let mut block = ImageTurn { ticks: 10, record: Record::default() };
        let store = |block: &mut ImageTurn, host: &mut TestHost, offset: u64, value: u64| {
            let mut cx = Cx::new(host, 0, 0, 0);
            block.write(&mut cx, BASE + offset, 4, value);
            assert_eq!(cx.take_refusal(), None);
        };
        store(&mut block, &mut host, 0, 0);
        assert_eq!(block.read(&mut Cx::new(&mut host, 0, 0, 0), BASE, 4), 0x1_0000);
        for (offset, value) in [(0x20, 0x1003_0003), (8, code), (0xc, 0), (0x10, 0xf_0007), (0x14, 0x1000), (0x18, 0x1800), (0x24, 0x1000_0000), (4, 1)] {
            store(&mut block, &mut host, offset, value);
        }
        host.now = 9;
        block.event(&mut Cx::new(&mut host, usize::MAX, 0, 0), 0);
        assert!(host.irqs.is_empty() && host.ram[0x1800..].iter().all(|byte| *byte == 0));
        host.now = 10;
        block.event(&mut Cx::new(&mut host, usize::MAX, 0, 0), 0);
        assert_eq!(host.irqs, [(0, 59)]);
        host.ram[0x1800..][..2 * WIDTH * HEIGHT].to_vec()
    }

    #[test]
    fn a_quarter_turn_moves_the_corners_and_four_give_the_picture_back() {
        let source: Vec<u8> = (0..2 * WIDTH * HEIGHT).map(|index| index as u8).collect();
        let (top_left, top_right) = (luminance(&source, WIDTH, 0, 0), luminance(&source, WIDTH, WIDTH - 1, 0));
        let clockwise = turned(1);
        assert_eq!(luminance(&clockwise, HEIGHT, HEIGHT - 1, 0), top_left);
        assert_eq!(luminance(&clockwise, HEIGHT, HEIGHT - 1, WIDTH - 1), top_right);
        let counterclockwise = turned(3);
        assert_eq!(luminance(&counterclockwise, HEIGHT, 0, WIDTH - 1), top_left);
        assert_eq!(luminance(&counterclockwise, HEIGHT, 0, 0), top_right);
        let half = turned(2);
        assert_eq!(luminance(&half, WIDTH, WIDTH - 1, HEIGHT - 1), top_left);
        assert_eq!(turned(0), source);
    }
}
