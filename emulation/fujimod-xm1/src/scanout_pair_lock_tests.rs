use super::*;

fn stop(core: usize, pc: u32, registers: [u32; 4], site: u32, word: u32, instructions: [u64; 2]) -> Stop {
    Stop { core, pc, registers, site, word, stamps: instructions.map(|instructions| Stamp { tick: instructions.max(24) / 24, instructions }), pcs: [0xb25010, 0xd0294] }
}

/// Core 0 holds the lock with `tag` over its instructions `from..to`.
fn hold(locks: &mut Locks, tag: u32, site: u32, line: Option<u32>, from: u64, to: u64) {
    locks.stop(&stop(0, TRY[0], [LOCK | ALIAS, tag, 0, 0], site, 0, [from, 50]));
    if let Some(line) = line { locks.stop(&stop(0, LINE_FOUND[0], [0, 0, 0, line], 0, tag, [from + 20, 50])); }
    locks.stop(&stop(0, RELEASE[0], [LOCK | ALIAS, 0, 0, 0], 0, tag, [to, 50]));
}

fn role(locks: Locks) -> Role { Role { locks, units: vec![Unit { unit: "witness".into(), start: 0xb25000, end: 0xb26000 }] } }

#[test]
fn a_hold_is_the_holders_instructions_from_acquisition_to_release() {
    let mut locks = Locks::default();
    hold(&mut locks, 0x11, 0x402b8, Some(32), 1_000, 5_000);
    assert_eq!((locks.holds[0].length(), locks.holds[0].tag, locks.holds[0].lines.as_slice()), (4_000, 0x11, &[32][..]));
}

#[test]
fn a_try_whose_store_lost_the_race_holds_nothing() {
    let mut locks = Locks::default();
    locks.stop(&stop(1, TRY[1], [LOCK, 0x12, 0, 0], 0xd02b8, 0, [1_000, 50]));
    locks.stop(&stop(1, TRY[1], [LOCK, 0x12, 0, 0], 0xd02b8, 0x11, [1_900, 60]));
    locks.stop(&stop(1, TRY[1], [LOCK, 0x12, 0, 0], 0xd02b8, 0, [2_500, 90]));
    locks.stop(&stop(1, RELEASE[1], [LOCK, 0, 0, 0], 0, 0x12, [2_600, 190]));
    assert_eq!((locks.holds.len(), locks.holds[0].length(), locks.refusals.len()), (1, 100, 1));
}

#[test]
fn a_refused_try_inside_a_handler_keeps_the_handlers_hold() {
    let mut locks = Locks::default();
    locks.stop(&stop(0, TRY[0], [LOCK, 0x11, 0, 0], 0x402b8, 0, [1_000, 50]));
    locks.stop(&stop(0, TRY[0], [LOCK, 0x21, 0, 0], 0x700000, 0x11, [1_500, 50]));
    locks.stop(&stop(0, RELEASE[0], [LOCK, 0, 0, 0], 0, 0x11, [2_000, 50]));
    assert_eq!((locks.holds[0].tag, locks.holds[0].length()), (0x11, 1_000));
}

#[test]
fn other_lock_words_are_ignored() {
    let mut locks = Locks::default();
    locks.stop(&stop(0, TRY[0], [0x409c_280c, 2, 0, 0], 0x726100, 0, [1_000, 50]));
    locks.stop(&stop(0, RELEASE[0], [0x409c_280c, 0, 0, 0], 0x726100, 0, [1_100, 50]));
    assert!(locks.holds.is_empty() && locks.refusals.is_empty() && locks.stray_releases == 0);
}

/// Two turns of core 1 inside one 1,500-instruction hold, then a separate wait.
#[test]
fn a_wait_spans_turns_and_names_the_hold_behind_it() {
    let mut locks = Locks::default();
    hold(&mut locks, 0x21, 0x700000, None, 1_900, 3_400);
    for (spin, holder) in [2_000, 2_000, 2_000, 3_000, 3_000].into_iter().enumerate() {
        locks.stop(&stop(1, SPIN_COMPARE[1], [0x21, 0, 0, 0], 0, 0x21, [holder, 100 + 24 * spin as u64]));
    }
    locks.stop(&stop(1, SPIN_COMPARE[1], [0x11, 0, 0, 0], 0, 0x11, [9_000, 900]));
    locks.stop(&stop(1, SPIN_COMPARE[1], [0x12, 0, 0, 0], 0, 0x12, [9_000, 924]));
    let report = role(locks).report();
    let spins = &report["spins"][1];
    assert_eq!(spins["wait_sizes"], serde_json::json!({"1": 1, "5": 1}));
    assert_eq!(spins["pass_instructions"], serde_json::json!({"24": 3}));
    assert_eq!(spins["holder_units"], serde_json::json!({"witness": 6}));
    let largest = &spins["largest_waits"][0];
    assert_eq!((largest["turns"].as_array().unwrap().len(), &largest["holds"][0]["site"]), (2, &serde_json::json!(0x700000)));
}

#[test]
fn equal_length_multisets_leave_no_hold_without_a_twin() {
    let (mut first, mut second) = (Locks::default(), Locks::default());
    hold(&mut first, 0x11, 0x402b8, Some(32), 1_000, 1_500);
    hold(&mut first, 0x11, 0x402b8, Some(32), 2_000, 2_700);
    hold(&mut second, 0x11, 0x402b8, Some(32), 5_000, 5_700);
    hold(&mut second, 0x11, 0x402b8, Some(32), 6_000, 6_500);
    hold(&mut second, 0x11, 0x402b8, Some(56), 7_000, 7_500);
    let report = report(&[role(first), role(second)], [&[], &[]], [&[], &[]]);
    let unmatched: Vec<_> = report["holds"].as_array().unwrap().iter().map(|row| (row["key"]["line"].clone(), row["lengths_without_a_twin"].clone())).collect();
    assert_eq!(unmatched, [(serde_json::json!(32), serde_json::json!([0, 0])), (serde_json::json!(56), serde_json::json!([0, 1]))]);
}

#[test]
fn a_commit_is_counted_in_the_hold_open_at_its_entry() {
    let mut locks = Locks::default();
    hold(&mut locks, 0x11, 0x402b8, Some(56), 1_000, 2_000);
    hold(&mut locks, 0x11, 0x402b8, Some(56), 3_000, 9_000);
    let report = role(locks).commits(&[(0, 1_200), (1, 2_500), (2, 3_100)]);
    assert_eq!((&report["inside_a_hold"], &report["longest"][0]["commit"], &report["longest"][0]["length"]), (&serde_json::json!(2), &serde_json::json!(2), &serde_json::json!(6_000)));
}

#[test]
fn an_acquiring_site_is_the_critical_pairs_caller_through_either_try_slot() {
    let stack = |address: u32| Ok([(0x7f0, 0x7236_8c), (0x7ec, 0x900), (0x900, 0x40aa_0010)].into_iter().find(|(at, _)| *at == address).unwrap().1);
    assert_eq!(acquiring_site(0xd12e4, 0x7f0, stack), Ok(0xaa_0010));
    assert_eq!(acquiring_site(0x72368c, 0x900, stack), Ok(0xaa_0010));
    assert_eq!(acquiring_site(0x402b8, 0, stack), Ok(0x402b8));
}

/// Lock stops every 10 ticks around the window `[100, 130)`.
#[test]
fn a_profile_records_from_the_first_stop_in_a_window_to_the_first_past_it() {
    let inside = |tick: u64| (100..130).contains(&tick);
    let mut interval = ProfileInterval::default();
    let mut recording = interval.begin(inside(0));
    let mut recorded = Vec::new();
    for tick in (10..200).step_by(10) {
        if recording { recorded.push(tick); }
        if interval.drains(inside(tick)) { recording = interval.begin(inside(tick)); }
    }
    assert_eq!(recorded, [110, 120, 130]);
}

#[test]
fn a_later_unit_wins_an_overlap() {
    let units = [Unit { unit: "tasks".into(), start: 0x100, end: 0x200 }, Unit { unit: "lifecycle".into(), start: 0x180, end: 0x190 }];
    assert_eq!((unit_of(&units, 0x184), unit_of(&units, 0x4000_0104), unit_of(&units, 0x300)), ("lifecycle", "tasks", "stock"));
}
