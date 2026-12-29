//! Holds of the global lock `0x400c0804` and spins on it, from stops at the lock helpers and IRQ vector of both
//! loaders (`decode/loader-40000.dis`, `loader-d0000.dis`; owned K6 keeps the helper entries at the same addresses).
//! A hold runs from the try helper's entry on a free word to the holder's entry into the release helper; its length
//! is the holder's own instructions in between.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ALIAS: u32 = 0x4000_0000;
pub const LOCK: u32 = 0x000c_0804;
/// The try (`r0` lock, `r1` tag) and release (`r0` lock) helpers, A then B; either core may call either copy.
pub const TRY: [u32; 2] = [0x427d4, 0xd27d4];
pub const RELEASE: [u32; 2] = [0x427fc, 0xd27fc];
/// Per core, the IRQ vector's compare of its second lock read (`r0`) with the core's own tag; any other value sends
/// the loop back to its head.
pub const SPIN_COMPARE: [u32; 2] = [0x40280, 0xd0294];
/// Instructions of one pass of core 1's wait loop from `0xd0258`; core 0's takes 23.
pub const SPIN_PASS: u64 = 24;
pub const IRQ_TAGS: [u32; 2] = [0x11, 0x12];
/// Per core, the IRQ dispatcher once its scan of the controller's group words found the line (`r3`).
pub const LINE_FOUND: [u32; 2] = [0x43158, 0xd3158];
/// Where the image-4 critical enter `0x7235d8` calls the try slot returns to; its frame pointer `r11` addresses the
/// word holding its own caller's return address.
pub const CRITICAL_TRY_RETURN: u32 = 0x72368c;
/// The stock try slot's return from the try helper, A then B, inside a frame `r11` addresses the same way, with the
/// caller's `r11` one word below. Owned K6 tail-calls the helper.
pub const TRY_SLOT_RETURN: [u32; 2] = [0x412e4, 0xd12e4];

/// The acquiring code behind a try helper's return address: past the stock try slot, then past the critical enter.
/// `word` reads the trying core's memory.
pub fn acquiring_site(lr: u32, r11: u32, word: impl Fn(u32) -> Result<u32, String>) -> Result<u32, String> {
    let (mut lr, mut r11) = (lr & !ALIAS, r11);
    if TRY_SLOT_RETURN.contains(&lr) { (lr, r11) = (word(r11)? & !ALIAS, word(r11.wrapping_sub(4))?); }
    if lr == CRITICAL_TRY_RETURN { lr = word(r11)? & !ALIAS; }
    Ok(lr)
}

pub fn sites() -> impl Iterator<Item = u32> { TRY.into_iter().chain(RELEASE).chain(SPIN_COMPARE).chain(LINE_FOUND) }

/// The board tick and one core's own instruction counter.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Stamp { pub tick: u64, pub instructions: u64 }

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Hold {
    pub core: usize, pub tag: u32,
    /// The acquiring code's return address: past the critical enter for a critical pair.
    pub site: u32,
    pub start: Stamp, pub end: Option<Stamp>,
    /// Interrupt lines the holder dispatched while it held, in order; nested ones follow the first.
    pub lines: Vec<u32>,
}

impl Hold {
    pub fn length(&self) -> u64 { self.end.map_or(0, |end| end.instructions - self.start.instructions) }
}

/// One failed pass of the vector's wait loop: the word read, and where the other core stood.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Spin { pub core: usize, pub word: u32, pub at: Stamp, pub other_instructions: u64, pub other_pc: u32 }

/// A try on a held word.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Refusal { pub core: usize, pub site: u32, pub tick: u64, pub word: u32 }

/// What a stop at one of `sites()` reads from the board, before the instruction at `pc` runs.
pub struct Stop { pub core: usize, pub pc: u32, pub registers: [u32; 4], pub site: u32, pub word: u32, pub stamps: [Stamp; 2], pub pcs: [u32; 2] }

/// Holds in release order.
#[derive(Default, Deserialize, Serialize)]
pub struct Locks {
    pub holds: Vec<Hold>, pub spins: Vec<Spin>, pub refusals: Vec<Refusal>,
    /// Releases by a core with no open hold, and releases of a word without the holder's tag.
    pub stray_releases: u64, pub mismatched_releases: u64,
    #[serde(skip)] open: [Option<Hold>; 2],
}

impl Locks {
    pub fn stop(&mut self, stop: &Stop) {
        let Stop { core, pc, registers: [r0, r1, _, r3], site, word, stamps, pcs } = *stop;
        let lock = r0 & !ALIAS == LOCK;
        if TRY.contains(&pc) && lock {
            // The helper re-enters itself when its exclusive store fails, so a hold whose word is not its own never began.
            if self.open[core].as_ref().is_some_and(|hold| hold.tag != word) { self.open[core] = None; }
            if word == 0 {
                self.open[core] = Some(Hold { core, tag: r1, site, start: stamps[core], end: None, lines: Vec::new() });
            } else {
                self.refusals.push(Refusal { core, site, tick: stamps[core].tick, word });
            }
        } else if RELEASE.contains(&pc) && lock {
            let Some(mut hold) = self.open[core].take() else { self.stray_releases += 1; return };
            self.mismatched_releases += u64::from(word != hold.tag);
            hold.end = Some(stamps[core]);
            self.holds.push(hold);
        } else if pc == SPIN_COMPARE[core] && r0 != IRQ_TAGS[core] {
            let other = 1 - core;
            self.spins.push(Spin { core, word: r0, at: stamps[core], other_instructions: stamps[other].instructions, other_pc: pcs[other] });
        } else if pc == LINE_FOUND[core] && let Some(hold) = &mut self.open[core] {
            hold.lines.push(r3);
        }
    }

    /// Keeps the holds still open when the route ended, without an end.
    pub fn finish(&mut self) { self.holds.extend(self.open.iter_mut().filter_map(Option::take)); }
}

/// Whether the current watch interval records a fetch profile. An interval keeps the ranges it began with until the
/// next drain.
#[derive(Default)]
pub struct ProfileInterval { recording: bool }

impl ProfileInterval {
    /// A watch interval begins; returns whether it records.
    pub fn begin(&mut self, inside_window: bool) -> bool {
        self.recording = inside_window;
        self.recording
    }

    /// Whether a lock stop must drain: inside a window, or at the first stop past one.
    pub fn drains(&self, inside_window: bool) -> bool { self.recording || inside_window }
}

/// One owned unit's changed span in a role's image; a later entry wins where spans overlap.
#[derive(Clone, Debug, Deserialize)]
pub struct Unit { pub unit: String, pub start: u32, pub end: u32 }

pub fn unit_of(units: &[Unit], pc: u32) -> &str {
    let pc = pc & !ALIAS;
    units.iter().rev().find(|unit| unit.start <= pc && pc < unit.end).map_or("stock", |unit| unit.unit.as_str())
}

/// What a hold is grouped by: the first line an IRQ hold dispatched, or a critical section's site.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Key { pub core: usize, pub tag: u32, #[serde(skip_serializing_if = "Option::is_none")] pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")] pub site: Option<u32> }

fn key(hold: &Hold) -> Key {
    let irq = IRQ_TAGS.contains(&hold.tag);
    Key { core: hold.core, tag: hold.tag, line: hold.lines.first().copied().filter(|_| irq), site: (!irq).then_some(hold.site) }
}

/// Released holds per key.
pub fn grouped(locks: &Locks) -> BTreeMap<Key, Vec<&Hold>> {
    let mut groups: BTreeMap<Key, Vec<&Hold>> = BTreeMap::new();
    for hold in locks.holds.iter().filter(|hold| hold.end.is_some()) { groups.entry(key(hold)).or_default().push(hold); }
    groups
}

/// Upper bounds of powers of two from 32 instructions.
fn bin(length: u64) -> u64 { length.max(32).next_power_of_two() }

fn histogram<K: Ord>(values: impl Iterator<Item = K>) -> BTreeMap<K, usize> {
    let mut counts = BTreeMap::new();
    for value in values { *counts.entry(value).or_insert(0) += 1; }
    counts
}

/// `[length bound, holds]`, the count, the mean, the maximum and the longest hold.
fn summary(holds: &[&Hold]) -> serde_json::Value {
    let total: u64 = holds.iter().map(|hold| hold.length()).sum();
    let longest = holds.iter().max_by_key(|hold| hold.length());
    serde_json::json!({
        "count": holds.len(), "instructions": total, "mean": total / holds.len().max(1) as u64, "max": longest.map(|hold| hold.length()),
        "nested": holds.iter().filter(|hold| hold.lines.len() > 1).count(),
        "bins": histogram(holds.iter().map(|hold| bin(hold.length()))).into_iter().collect::<Vec<_>>(), "longest": longest,
    })
}

/// A key's holds in two roles, and how many of each have no hold of the same length in the other.
fn paired(first: &[&Hold], second: &[&Hold]) -> [usize; 2] {
    let (a, b) = (histogram(first.iter().map(|hold| hold.length())), histogram(second.iter().map(|hold| hold.length())));
    let unmatched = |a: &BTreeMap<u64, usize>, b: &BTreeMap<u64, usize>| a.iter().map(|(length, count)| count.saturating_sub(b.get(length).copied().unwrap_or(0))).sum();
    [unmatched(&a, &b), unmatched(&b, &a)]
}

fn word_name(word: u32) -> String {
    match word {
        0 => "free".into(), 0x11 => "0x11 core-0 IRQ".into(), 0x12 => "0x12 core-1 IRQ".into(),
        0x21 | 0x22 => format!("{word:#x} critical pair"), _ => format!("{word:#x} other"),
    }
}

/// Consecutive spins of one wait: nothing but the wait loop ran on the spinning core in between.
fn waits(spins: &[Spin]) -> Vec<&[Spin]> {
    spins.chunk_by(|a, b| a.core == b.core && b.at.instructions - a.at.instructions <= SPIN_PASS).collect()
}

/// The spinning core's turns within a wait: the other core retired nothing inside one.
fn turns(wait: &[Spin]) -> Vec<&[Spin]> { wait.chunk_by(|a, b| a.other_instructions == b.other_instructions).collect() }

/// Spins and released holds that start inside board ticks `[low, high)`.
fn window(locks: &Locks, units: &[Unit], low: u64, high: u64) -> serde_json::Value {
    let inside = |tick: u64| low <= tick && tick < high;
    let by_core = |core: usize| {
        let spins: Vec<Spin> = locks.spins.iter().filter(|spin| spin.core == core && inside(spin.at.tick)).copied().collect();
        serde_json::json!({
            "interleave_quantized_spins": spins.len(), "waits": waits(&spins).len(), "turns": waits(&spins).into_iter().map(|wait| turns(wait).len()).sum::<usize>(),
            "holder_words": histogram(spins.iter().map(|spin| word_name(spin.word))),
            "holder_units": histogram(spins.iter().map(|spin| unit_of(units, spin.other_pc))),
        })
    };
    let mut holds: BTreeMap<String, Vec<&Hold>> = BTreeMap::new();
    for hold in locks.holds.iter().filter(|hold| hold.end.is_some() && inside(hold.start.tick)) {
        holds.entry(word_name(hold.tag)).or_default().push(hold);
    }
    serde_json::json!({ "spins": [by_core(0), by_core(1)], "holds": holds.into_iter().map(|(name, holds)| (name, summary(&holds))).collect::<BTreeMap<_, _>>() })
}

/// One role's recorded locks and the owned units of its image.
pub struct Role { pub locks: Locks, pub units: Vec<Unit> }

impl Role {
    fn report(&self) -> serde_json::Value {
        let Role { locks, units } = self;
        let per_core = [0, 1].map(|core| locks.holds.iter().filter(|hold| hold.core == core).collect::<Vec<_>>());
        let by_core = [0, 1].map(|core| locks.spins.iter().filter(|spin| spin.core == core).copied().collect::<Vec<_>>());
        let spinning = [0, 1].map(|core| {
            let spins = &by_core[core];
            let all = waits(spins);
            let mut largest = all.clone();
            largest.sort_by_key(|wait| std::cmp::Reverse(wait.len()));
            // The holds the other core had open at any point of the wait.
            let behind = |wait: &[Spin]| -> Vec<&Hold> {
                let (low, high) = (wait[0].other_instructions, wait[wait.len() - 1].other_instructions);
                let holds = &per_core[1 - core];
                holds[holds.partition_point(|hold| hold.end.is_some_and(|end| end.instructions < low))..].iter()
                    .take_while(|hold| hold.start.instructions <= high).copied().collect()
            };
            serde_json::json!({
                "interleave_quantized_spins": spins.len(),
                "pass_instructions": histogram(all.iter().flat_map(|wait| turns(wait)).flat_map(|turn| turn.windows(2).map(|pair| pair[1].at.instructions - pair[0].at.instructions))),
                "wait_sizes": histogram(all.iter().map(|wait| wait.len())), "wait_turns": histogram(all.iter().map(|wait| turns(wait).len())),
                "holder_words": histogram(spins.iter().map(|spin| word_name(spin.word))), "holder_units": histogram(spins.iter().map(|spin| unit_of(units, spin.other_pc))),
                "holds_behind": histogram(all.iter().flat_map(|wait| behind(wait)).map(key)).into_iter().collect::<Vec<_>>(),
                "largest_waits": largest.iter().take(10).map(|wait| serde_json::json!({
                    "spins": wait.len(), "start": wait[0].at, "turns": turns(wait).iter().map(|turn| serde_json::json!({
                        "spins": turn.len(), "word": word_name(turn[0].word), "other_instructions": turn[0].other_instructions, "other_pc": turn[0].other_pc })).collect::<Vec<_>>(),
                    "holds": behind(wait) })).collect::<Vec<_>>(),
            })
        });
        serde_json::json!({
            "unreleased": locks.holds.iter().filter(|hold| hold.end.is_none()).collect::<Vec<_>>(),
            "stray_releases": locks.stray_releases, "mismatched_releases": locks.mismatched_releases,
            "refusals": histogram(locks.refusals.iter().map(|refusal| (refusal.core, refusal.site, word_name(refusal.word)))).into_iter().collect::<Vec<_>>(),
            "spins": spinning,
        })
    }

    /// The holds open on core 0 at each of `entries` (commit, core-0 instructions): how many commits ran inside one,
    /// per key, and the ten longest.
    fn commits(&self, entries: &[(usize, u64)]) -> serde_json::Value {
        let holds: Vec<&Hold> = self.locks.holds.iter().filter(|hold| hold.core == 0 && hold.end.is_some()).collect();
        let mut found: Vec<(usize, &Hold)> = entries.iter().filter_map(|(commit, instructions)| {
            let index = holds.partition_point(|hold| hold.end.is_some_and(|end| end.instructions < *instructions));
            holds.get(index).filter(|hold| hold.start.instructions <= *instructions).map(|hold| (*commit, *hold))
        }).collect();
        found.sort_by_key(|(_, hold)| std::cmp::Reverse(hold.length()));
        let mut groups: BTreeMap<Key, Vec<&Hold>> = BTreeMap::new();
        for (_, hold) in &found { groups.entry(key(hold)).or_default().push(hold); }
        serde_json::json!({
            "commits": entries.len(), "inside_a_hold": found.len(),
            "holds": groups.into_iter().map(|(key, holds)| serde_json::json!({"key": key, "holds": summary(&holds)})).collect::<Vec<_>>(),
            "longest": found.iter().take(10).map(|(commit, hold)| serde_json::json!({"commit": commit, "hold": hold, "length": hold.length()})).collect::<Vec<_>>(),
        })
    }
}

/// Both roles' holds per interrupt line and critical-section site, their spins, the same per route window (`windows`:
/// each role's points' ticks) and the holds their commits ran in (`commits`: core-0 instructions at each commit entry).
pub fn report(roles: &[Role; 2], windows: [&[u64]; 2], commits: [&[(usize, u64)]; 2]) -> serde_json::Value {
    let groups = [0, 1].map(|role: usize| grouped(&roles[role].locks));
    let keys: std::collections::BTreeSet<Key> = groups.iter().flat_map(|groups| groups.keys().copied()).collect();
    let of = |role: usize, key: &Key| groups[role].get(key).map(Vec::as_slice).unwrap_or_default();
    let low = |role: usize, index: usize| index.checked_sub(1).map_or(0, |previous| windows[role][previous]);
    let route: Vec<_> = (0..windows[0].len().min(windows[1].len())).map(|index|
        [0, 1].map(|role: usize| window(&roles[role].locks, &roles[role].units, low(role, index), windows[role][index]))).collect();
    let role_reports = [0, 1].map(|role: usize| roles[role].report());
    let commit_reports = [0, 1].map(|role: usize| roles[role].commits(commits[role]));
    serde_json::json!({
        "holds": keys.iter().map(|key| serde_json::json!({ "key": key, "roles": [summary(of(0, key)), summary(of(1, key))],
            "lengths_without_a_twin": paired(of(0, key), of(1, key)) })).collect::<Vec<_>>(),
        "roles": role_reports, "route_windows": route, "commit_holds": commit_reports,
    })
}

#[cfg(test)]
#[path = "scanout_pair_lock_tests.rs"]
mod tests;
