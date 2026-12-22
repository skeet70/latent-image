use super::*;

fn clock(tick: u64, core0: u64, core1: u64) -> Clock { Clock { tick, core_instructions: [core0, core1] } }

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
fn windows_split_each_role_at_its_points() {
    let base = [Some(clock(100, 2_000, 400)), Some(clock(200, 3_000, 1_000))];
    let candidate = [Some(clock(100, 1_900, 500)), Some(clock(200, 3_100, 1_300))];
    let windows = windows(&base, &candidate).unwrap();
    assert_eq!(windows[1].spans, [Span { ticks: 100, core_instructions: [1_000, 600], idle_slots: 800 },
        Span { ticks: 100, core_instructions: [1_200, 800], idle_slots: 400 }]);
    assert_eq!(windows[1].offset, Span { ticks: 0, core_instructions: [100, 300], idle_slots: -400 });
    assert!(super::windows(&base, &[candidate[0], None]).is_none());
}
