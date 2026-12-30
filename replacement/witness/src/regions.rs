//! Core 1's leaf compares core 1's MPU regions with what KD1 read on Body B: a region every `PERIOD` ticks, each register
//! with its value. The first difference is kept (`page::core1::REGION_CHANGE`), and the check ends there.

use crate::bus::{Bus, TICK_CELL};
use crate::form::Form;
use crate::page::{core1, region_change};
use xm1_trace_wire::core1_regions as sampler;

const REGIONS: u32 = 8;
/// Ticks between two regions, a power of two.
pub const PERIOD: u32 = 16;

/// The tick of the first settled sample KD1's sampler took on core 1, after image 4's clear of `GUARDS` to 7 ran there.
pub const SETTLED_AT: u32 = sampler::ALIAS | (sampler::BASE + sampler::LOG);
/// The first region image 4 sets.
const GUARDS: u32 = 5;

/// DRBAR, then DRSR with DRACR from bit 16, as boot record 2 sets them on core 1. Regions 5 to 7 are 0 once the plain image is
/// loaded.
pub static SETTLED: [[u32; 2]; REGIONS as usize] = [
    [0x0000_0000, 0x0303_003b],
    [0x4000_0000, 0x030c_003b],
    [0x8000_0000, 0x0305_003d],
    [0xfff0_0000, 0x030c_0017],
    [0xffff_0000, 0x0303_001f],
    [0; 2],
    [0; 2],
    [0; 2],
];

/// One tick of the check. Regions 5 to 7 are compared once `SETTLED_AT` is set.
#[inline(always)]
pub fn step<B: Bus>(bus: &mut B, form: &Form) {
    let tick = bus.load32(TICK_CELL);
    if tick % PERIOD == 0 {
        compare(bus, form, tick);
    }
}

#[inline(never)]
fn compare<B: Bus>(bus: &mut B, form: &Form, tick: u32) {
    let region = tick / PERIOD % REGIONS;
    let change = form.core1 + core1::REGION_CHANGE;
    if bus.load32(change) != 0 {
        return;
    }
    if region >= GUARDS && bus.load32(SETTLED_AT) == 0 {
        return;
    }
    let held = bus.region(region);
    let Some(wanted) = SETTLED.get(region as usize) else { return };
    let base = held[0] != wanted[0];
    if base || held[1] != wanted[1] {
        bus.store32(form.core1 + core1::REGION_VALUE, if base { held[0] } else { held[1] });
        bus.store32(form.core1 + core1::REGION_TICK, tick);
        bus.store32(change, region_change::SEEN | region << region_change::REGION_SHIFT | !base as u32);
    }
}

/// The status bit a frame from core 1 carries after a change.
#[inline(always)]
pub fn status<B: Bus>(bus: &mut B, form: &Form) -> u32 {
    if bus.load32(form.core1 + core1::REGION_CHANGE) != 0 { crate::page::status::CORE1_REGIONS } else { 0 }
}
