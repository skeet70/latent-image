use super::{Configuration, Request};
use core::ptr::{addr_of, read_volatile};
use core::sync::atomic::{AtomicU32, Ordering::{Acquire, Relaxed, Release}};

#[repr(u32)]
#[derive(Clone, Copy)]
enum Phase { Empty = 0, Submitted = 1, Programmed = 2, Releasing = 3, Returned = 4, Refused = 5 }

#[repr(u32)]
pub(super) enum ReleaseKind { Cancel = 1, Finish = 2 }

#[repr(C)]
struct Row {
    phase: AtomicU32,
    covered: AtomicU32,
    logical_source: AtomicU32,
    logical_bytes: AtomicU32,
    source: AtomicU32,
    source_bytes: AtomicU32,
    destination: AtomicU32,
    dimensions: AtomicU32,
    capacity: AtomicU32,
    produced: AtomicU32,
    output_event: AtomicU32,
    input_event: AtomicU32,
    status: AtomicU32,
    signal: AtomicU32,
    build: AtomicU32,
    release: AtomicU32,
}

impl Row {
    const fn new() -> Self {
        Self { phase: AtomicU32::new(0), covered: AtomicU32::new(0), logical_source: AtomicU32::new(0),
            logical_bytes: AtomicU32::new(0), source: AtomicU32::new(0), source_bytes: AtomicU32::new(0),
            destination: AtomicU32::new(0), dimensions: AtomicU32::new(0), capacity: AtomicU32::new(0),
            produced: AtomicU32::new(0), output_event: AtomicU32::new(0), input_event: AtomicU32::new(0),
            status: AtomicU32::new(0), signal: AtomicU32::new(0), build: AtomicU32::new(0), release: AtomicU32::new(0) }
    }

    fn at(&self, phase: Phase) -> bool { self.phase.load(Acquire) == phase as u32 }
    fn publish(&self, phase: Phase) { self.phase.store(phase as u32, Release); }
}

#[repr(C, align(32))]
struct PlayReceipt([Row; 2]);

#[unsafe(no_mangle)]
#[unsafe(link_section = ".bss.XM1_COLD_PLAY_RECEIPT")]
static XM1_COLD_PLAY_RECEIPT: PlayReceipt = PlayReceipt([Row::new(), Row::new()]);

const _: () = assert!(core::mem::size_of::<PlayReceipt>() == 128);
const ALIAS: usize = 0x4000_0000;
const BUILD: *const u32 = 0x40ac_a410 as *const u32;
const FILE: *const AtomicU32 = 0x40ad_ff20 as *const AtomicU32;

fn build_id() -> u32 { unsafe { read_volatile(BUILD) } }

fn receipt() -> &'static PlayReceipt {
    let linked = addr_of!(XM1_COLD_PLAY_RECEIPT) as usize;
    unsafe { &*((linked + ALIAS) as *const PlayReceipt) }
}

fn physical(address: u32) -> Option<u32> {
    match address {
        0..=0x1fff_ffff => Some(address),
        0x4000_0000..=0x5fff_ffff => Some(address - 0x4000_0000),
        _ => None,
    }
}

fn file_word(index: usize) -> u32 { unsafe { (*FILE.add(index)).load(Acquire) } }

fn files_cover(source: u32, bytes: u32, closed: bool) -> bool {
    let phase = if closed { 4..=4 } else { 3..=4 };
    if !phase.contains(&file_word(8)) || !phase.contains(&file_word(16)) || file_word(6) != 0
        || file_word(0) != u32::from_le_bytes(*b"XMF1") || file_word(1) != build_id() || file_word(2) != 2 {
        return false;
    }
    let first = file_word(15);
    let second = file_word(23);
    first != 0 && second != 0 && first == file_word(14) && second == file_word(22)
        && file_word(10) == file_word(18) && file_word(11) == file_word(19)
        && file_word(12) == 0 && file_word(20) == first
        && file_word(13) == source && source.checked_add(first) == Some(file_word(21))
        && first.checked_add(second) == Some(bytes)
}

fn active() -> Option<&'static Row> {
    receipt().0.iter().find(|row| row.at(Phase::Submitted) || row.at(Phase::Programmed) || row.at(Phase::Releasing))
}

pub(super) fn submitted(request: *const Request) {
    let state = receipt();
    if let Some(row) = active() { row.publish(Phase::Refused); return; }
    let Some(row) = state.0.iter().find(|row| row.at(Phase::Empty)) else {
        state.0[0].publish(Phase::Refused);
        return;
    };
    let Some(source) = physical(read_field!(request, source).0) else { row.publish(Phase::Refused); return; };
    let bytes = read_field!(request, source_bytes).0;
    if bytes == 0 || source.checked_add(bytes).is_none_or(|end| end > 0x2000_0000) {
        row.publish(Phase::Refused);
        return;
    }
    row.logical_source.store(source, Relaxed);
    row.logical_bytes.store(bytes, Relaxed);
    row.covered.store(u32::from(files_cover(source, bytes, false)), Relaxed);
    row.build.store(build_id(), Relaxed);
    row.publish(Phase::Submitted);
}

pub(super) fn programmed(configuration: *const Configuration) {
    let Some(row) = active().filter(|row| row.at(Phase::Submitted)) else { return; };
    let source = physical(read_field!(configuration, source).0);
    let destination = physical(read_field!(configuration, destination).0);
    let (Some(source), Some(destination)) = (source, destination) else { row.publish(Phase::Refused); return; };
    let input = read_field!(configuration, source_bytes).0;
    let capacity = read_field!(configuration, capacity).0;
    let width = read_field!(configuration, width).0;
    let height = read_field!(configuration, height).0;
    let logical_source = row.logical_source.load(Relaxed);
    let logical_bytes = row.logical_bytes.load(Relaxed);
    let padding = logical_source & 31;
    if logical_source.checked_sub(padding) != Some(source) || logical_bytes.checked_add(padding) != Some(input)
        || source.checked_add(input).is_none_or(|end| end > 0x2000_0000)
        || capacity == 0 || destination.checked_add(capacity).is_none_or(|end| end > 0x2000_0000)
        || width == 0 || width > u32::from(u16::MAX) || height == 0 || height > u32::from(u16::MAX) {
        row.publish(Phase::Refused);
        return;
    }
    row.source.store(source, Relaxed);
    row.source_bytes.store(input, Relaxed);
    row.destination.store(destination, Relaxed);
    row.dimensions.store(width | (height << 16), Relaxed);
    row.capacity.store(capacity, Relaxed);
    row.publish(Phase::Programmed);
}

pub(super) fn invalidate() {
    if let Some(row) = active() { row.publish(Phase::Refused); }
}

pub(super) fn begin_release() {
    if let Some(row) = active() {
        row.publish(if row.at(Phase::Programmed) { Phase::Releasing } else { Phase::Refused });
    }
}

fn releasing() -> Option<&'static Row> {
    receipt().0.iter().find(|row| row.at(Phase::Releasing))
}

pub(super) fn stopped(request: *const Request, expected: bool, irq_removed: bool) {
    let Some(row) = releasing() else { return; };
    if !expected || !irq_removed
        || physical(read_field!(request, destination).0) != Some(row.destination.load(Relaxed)) {
        row.publish(Phase::Refused);
        return;
    }
    row.produced.store(read_field!(request, produced_bytes).0, Relaxed);
    row.output_event.store(read_field!(request, output_event).0, Relaxed);
    row.input_event.store(read_field!(request, input_event).0, Relaxed);
    row.status.store(read_field!(request, status).0, Relaxed);
}

pub(super) fn signal(result: i32) {
    if let Some(row) = releasing() { row.signal.store(result as u32, Relaxed); }
}

pub(super) fn released(kind: ReleaseKind) {
    let Some(row) = releasing() else { return; };
    row.release.store(kind as u32, Relaxed);
    let produced = row.produced.load(Relaxed);
    let covers = row.covered.load(Relaxed) == 1;
    if row.status.load(Relaxed) != 0 || row.input_event.load(Relaxed) != 0
        || produced == 0 || produced > row.capacity.load(Relaxed) || row.signal.load(Relaxed) != 0
        || (covers && !files_cover(row.logical_source.load(Relaxed), row.logical_bytes.load(Relaxed), true)) {
        row.publish(Phase::Refused);
        return;
    }
    row.publish(Phase::Returned);
}
