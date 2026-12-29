use super::*;

fn clock(tick: u64, core0: u64, core1: u64) -> Clock { Clock { tick, core_instructions: [core0, core1], vector: None } }

/// `clock` with vector heads and acquisitions per core.
fn counted(clock: Clock, heads: [u64; 2], acquired: [u64; 2]) -> Clock { Clock { vector: Some(VectorCounts { heads, acquired }), ..clock } }

/// KD1's first commit against K6T's on the PLAY slice pair (`kd1p-play-base`/`-candidate` calls).
#[test]
fn kd1_first_commit_is_mostly_core_one() {
    let offset = Span::between(clock(20_820_275, 484_329_433, 12_078_684), clock(20_822_281, 484_335_572, 12_132_730));
    assert_eq!(offset, Span { ticks: 2_006, core_instructions: [6_139, 54_046], idle_slots: -12_041 });
    let attribution = attribute(offset, 2);
    assert_eq!((attribution.class, attribution.core0_slots, attribution.core1_slots), (Cause::Mixed, 6_139, 42_005));
}

#[test]
fn added_core_one_work_alone_is_a_core_one_shift() {
    let attribution = attribute(Span::between(clock(1_000, 12_000, 12_000), clock(1_100, 12_000, 14_400)), 2);
    assert_eq!((attribution.class, attribution.core0_slots, attribution.core1_slots), (Cause::Core1Shift, 0, 2_400));
}

#[test]
fn a_longer_wait_is_a_core_zero_delay() {
    let attribution = attribute(Span::between(clock(1_000, 12_000, 12_000), clock(1_100, 12_000, 12_000)), 2);
    assert_eq!((attribution.class, attribution.core0_slots, attribution.core1_slots), (Cause::Core0Delay, 2_400, 0));
}

#[test]
fn core_one_work_absorbed_by_idle_time_moves_nothing() {
    let offset = Span::between(clock(1_000, 12_000, 6_000), clock(1_000, 12_000, 12_000));
    assert_eq!(attribute(offset, 2).class, Cause::WithinTolerance);
}

#[test]
fn an_earlier_commit_from_removed_core_one_work_is_a_core_one_shift() {
    let attribution = attribute(Span::between(clock(1_100, 12_000, 14_400), clock(1_000, 12_000, 12_000)), 2);
    assert_eq!((attribution.class, attribution.core1_slots), (Cause::Core1Shift, 2_400));
}

#[test]
fn removed_core_zero_work_does_not_offset_added_core_one_work() {
    // Core 0 lost 2,400 instructions and core 1 gained 4,800: the 100-tick delay is core 1's.
    let attribution = attribute(Span::between(clock(1_000, 12_000, 12_000), clock(1_100, 9_600, 16_800)), 2);
    assert_eq!((attribution.class, attribution.core0_slots, attribution.core1_slots), (Cause::Core1Shift, 0, 2_400));
}

#[test]
fn a_spin_is_a_head_run_without_an_acquisition() {
    let mut counts = VectorCounts::default();
    for pc in [0x40258, 0x40258, 0x402c0, 0xd0258, 0x402c0] { counts.record(0, pc); }
    counts.record(1, 0xd0258);
    counts.record(1, 0x40258);
    assert_eq!(Spins::between(VectorCounts::default(), counts), Spins { entries: [2, 0], spins: [0, 1] });
}

/// KD1's first commit with each role's core-1 vector counts from the vector to it (`kd1p-play-*` fetch counts):
/// 137 entries in both, 82 spins in K6T and 789 in KD1.
#[test]
fn kd1_first_commit_core_one_part_reads_as_contention() {
    let base = counted(clock(20_820_275, 484_329_433, 12_078_684), [1_446, 219], [1_446, 137]);
    let candidate = counted(clock(20_822_281, 484_335_572, 12_132_730), [1_486, 926], [1_443, 137]);
    let annotation = annotate([Clock::START; 2], [base, candidate], 2);
    assert_eq!(annotation.attribution.class, Cause::Mixed);
    assert_eq!(annotation.spins.unwrap()[1], Spins { entries: [1_443, 137], spins: [43, 789] });
    assert_eq!(annotation.reading, Some(Reading::CrossCoreContention));
}

#[test]
fn a_core_one_shift_at_the_twins_spin_level_is_clock_arithmetic() {
    let base = counted(clock(1_000, 12_000, 12_000), [50, 60], [50, 40]);
    let candidate = counted(clock(1_100, 12_000, 14_400), [50, 60], [50, 40]);
    let annotation = annotate([Clock::START; 2], [base, candidate], 2);
    assert_eq!((annotation.attribution.class, annotation.reading), (Cause::Core1Shift, Some(Reading::ClockArithmetic)));
}

#[test]
fn a_core_zero_delay_has_no_reading() {
    let base = counted(clock(1_000, 12_000, 12_000), [50, 60], [50, 40]);
    let candidate = counted(clock(1_100, 12_000, 12_000), [50, 90], [50, 40]);
    assert_eq!(annotate([Clock::START; 2], [base, candidate], 2).reading, None);
}

#[test]
fn spins_need_counts_at_both_ends() {
    let base = counted(clock(1_000, 12_000, 12_000), [50, 60], [50, 40]);
    let annotation = annotate([Clock::START; 2], [base, clock(1_100, 12_000, 14_400)], 2);
    assert_eq!((annotation.spins, annotation.reading), (None, None));
}

#[test]
fn windows_split_each_role_at_its_points() {
    let base = [Some(clock(100, 2_000, 400)), Some(clock(200, 3_000, 1_000))];
    let candidate = [Some(clock(100, 1_900, 500)), Some(clock(200, 3_100, 1_300))];
    let windows = windows(&base, &candidate).unwrap();
    assert_eq!(windows[1].spans, [Span { ticks: 100, core_instructions: [1_000, 600], idle_slots: 800 },
        Span { ticks: 100, core_instructions: [1_200, 800], idle_slots: 400 }]);
    assert_eq!(windows[1].offset, Span { ticks: 0, core_instructions: [100, 300], idle_slots: -400 });
    assert!(super::windows(&base, &[candidate[0], None]).is_none());
}
