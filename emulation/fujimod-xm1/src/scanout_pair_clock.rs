//! Per-core instruction accounting of compared windows. Under FujiMod's exact policy one board timeline advances one
//! tick per `INSTRUCTIONS_PER_TICK` instructions retired on either core, and skips ticks only while every released
//! core waits (`emulator/src/board/mod.rs` `State::sync`, `run_inner`; `emulator-cpu/src/timeline.rs`). Over any
//! window, then, `INSTRUCTIONS_PER_TICK · ticks = core 0 + core 1 + idle slots`.

use crate::scanout_pair_laws::Call;
use serde::{Deserialize, Serialize};
use std::ops::Sub;

/// `xm1-150.json` `execution.instructions_per_tick` (24/1); a scanout role refuses any other rate.
pub const INSTRUCTIONS_PER_TICK: i64 = 24;

/// A role's board tick and core 0's and core 1's retired-instruction counters at one point.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Clock { pub tick: u64, pub core_instructions: [u64; 2] }

impl Clock {
    /// The counters a role starts from.
    pub const START: Clock = Clock { tick: 0, core_instructions: [0, 0] };

    /// The clock at a call's entry, when its per-core counters sum to its total counter.
    pub fn at_entry(call: &Call) -> Option<Clock> {
        (call.core_instructions[0].checked_add(call.core_instructions[1]) == Some(call.instructions[0]))
            .then_some(Clock { tick: call.ticks[0], core_instructions: call.core_instructions })
    }
}

/// Ticks and per-core instructions from one clock to another: a window of one role, or the candidate's clock
/// minus the base's at matched points. `idle_slots` is `INSTRUCTIONS_PER_TICK · ticks − core 0 − core 1`, the
/// instruction slots board time skipped with every core waiting, exact to within one tick's slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Span { pub ticks: i64, pub core_instructions: [i64; 2], pub idle_slots: i64 }

impl Span {
    pub const ZERO: Span = Span { ticks: 0, core_instructions: [0, 0], idle_slots: 0 };

    pub fn between(from: Clock, to: Clock) -> Span {
        let difference = |a: u64, b: u64| b as i64 - a as i64;
        let ticks = difference(from.tick, to.tick);
        let core_instructions = [0, 1].map(|core| difference(from.core_instructions[core], to.core_instructions[core]));
        Span { ticks, core_instructions, idle_slots: INSTRUCTIONS_PER_TICK * ticks - core_instructions[0] - core_instructions[1] }
    }

    /// `[ticks, core 0, core 1, idle slots]`.
    pub fn row(self) -> [i64; 4] { [self.ticks, self.core_instructions[0], self.core_instructions[1], self.idle_slots] }
}

impl Sub for Span {
    type Output = Span;
    fn sub(self, other: Span) -> Span {
        Span {
            ticks: self.ticks - other.ticks,
            core_instructions: [0, 1].map(|core| self.core_instructions[core] - other.core_instructions[core]),
            idle_slots: self.idle_slots - other.idle_slots,
        }
    }
}

/// What an offset change rests on. Core 0's added instructions and added all-wait slots, taken toward the change's
/// sign, bound the part core 0 can have caused (`core0_slots`). The rest (`core1_slots`) is board time spent on added
/// core-1 instructions, which the parallel body does not charge to core 0 unless core 0 waited on core 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    WithinTolerance,
    /// The core-1 part is within tolerance.
    Core0Delay,
    /// The core-0 part is within tolerance.
    Core1Shift,
    Mixed,
}

#[derive(Debug, Serialize)]
pub struct Attribution { pub class: Cause, pub change: Span, pub core0_slots: i64, pub core1_slots: i64, pub arithmetic: String }

/// Splits `change` between core 0 and core 1; parts at most `tolerance` ticks count as zero.
pub fn attribute(change: Span, tolerance: i64) -> Attribution {
    let sign = change.ticks.signum();
    let needed = INSTRUCTIONS_PER_TICK * change.ticks.abs();
    let core0_slots = needed.min((sign * change.core_instructions[0]).max(0) + (sign * change.idle_slots).max(0));
    let core1_slots = needed - core0_slots;
    let slack = INSTRUCTIONS_PER_TICK * tolerance;
    let class = if change.ticks.abs() <= tolerance { Cause::WithinTolerance }
        else if core1_slots <= slack { Cause::Core0Delay }
        else if core0_slots <= slack { Cause::Core1Shift }
        else { Cause::Mixed };
    let term = |value: i64, name: &str| format!("{} {} ({name})", if value < 0 { '-' } else { '+' }, value.abs());
    let ticks = |slots: i64| slots as f64 / INSTRUCTIONS_PER_TICK as f64;
    let arithmetic = format!("{INSTRUCTIONS_PER_TICK} x {} = {} = {} (core 0) {} {}; core 0 at most {core0_slots} ({:.1} ticks), core 1 at least {core1_slots} ({:.1} ticks)",
        change.ticks, INSTRUCTIONS_PER_TICK * change.ticks, change.core_instructions[0], term(change.core_instructions[1], "core 1"),
        term(change.idle_slots, "idle"), ticks(core0_slots), ticks(core1_slots));
    Attribution { class, change, core0_slots, core1_slots, arithmetic }
}

/// The entry clock of each returned commit head, in order.
pub fn commit_clocks(calls: &[Call]) -> Vec<Option<Clock>> {
    calls.iter().filter(|call| call.head && call.returned).map(Clock::at_entry).collect()
}

/// One route window: each role's span from its previous point (the first from `Clock::START`), in the report's role
/// order, and the second role's offset from the first at the window's end.
#[derive(Debug, Serialize)]
pub struct Window { pub spans: [Span; 2], pub offset: Span }

/// `None` when the point counts differ or a point lacks per-core counters.
pub fn windows(first: &[Option<Clock>], second: &[Option<Clock>]) -> Option<Vec<Window>> {
    if first.len() != second.len() { return None; }
    let mut previous = [Clock::START; 2];
    first.iter().zip(second).map(|(first, second)| {
        let ends = [(*first)?, (*second)?];
        let window = Window { spans: [0, 1].map(|role| Span::between(previous[role], ends[role])), offset: Span::between(ends[0], ends[1]) };
        previous = ends;
        Some(window)
    }).collect()
}

#[cfg(test)]
#[path = "scanout_pair_clock_tests.rs"]
mod tests;
