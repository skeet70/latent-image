use crate::lamp::*;

fn inputs(machine2: u16, machine5: u16, phase2_created: bool, presented: bool) -> Inputs {
    Inputs { machine2, machine5, phase2_created, presented }
}

/// Rising edges of the lamp over one cycle, split at the first dark stretch longer than a pulse.
fn groups(stall: Stall, journal: Journal) -> (u32, u32) {
    let mut counts = [0u32; 2];
    let (mut group, mut was, mut dark) = (0, false, 0);
    for tick in 0..CYCLE {
        let now = lit(stall, journal, tick);
        if now && !was {
            if dark > PULSE && counts[0] > 0 { group = 1; }
            counts[group] += 1;
        }
        dark = if now { 0 } else { dark + 1 };
        was = now;
    }
    (counts[0], counts[1])
}

#[test]
fn healthy_boot_has_no_code() {
    assert_eq!(stall(inputs(5, 2, true, true)), None);
}

#[test]
fn stall_names_the_first_missing_input_in_test_order() {
    assert_eq!(stall(inputs(1, 1, false, false)), Some(Stall::Channel5));
    assert_eq!(stall(inputs(1, 2, false, false)), Some(Stall::OutputMode));
    assert_eq!(stall(inputs(2, 2, false, false)), Some(Stall::Preset));
    assert_eq!(stall(inputs(3, 2, false, false)), Some(Stall::Configuration));
    assert_eq!(stall(inputs(4, 2, false, false)), Some(Stall::Panel));
    assert_eq!(stall(inputs(5, 2, true, false)), Some(Stall::Presenter));
    assert_eq!(stall(inputs(5, 2, false, true)), Some(Stall::Other));
}

#[test]
fn each_code_blinks_its_two_groups_once_per_cycle() {
    for stall in [Stall::Channel5, Stall::OutputMode, Stall::Preset, Stall::Configuration, Stall::Panel, Stall::Presenter, Stall::Other] {
        for journal in [Journal::NoGeneration, Journal::Generation2] {
            assert_eq!(groups(stall, journal), (stall as u32, journal as u32), "{stall:?} {journal:?}");
            assert_eq!(lit(stall, journal, 0), lit(stall, journal, CYCLE));
        }
    }
}
