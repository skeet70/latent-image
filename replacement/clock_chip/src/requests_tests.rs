use core::time::Duration;

use crate::chip::{Status, Switch};
use crate::requests::{Activity, AutoOff, AutoOffSetting, PowerSwitch};

const ON: Status = Status(0x12);
const OFF: Status = Status(0x13);

fn moves(switch: &mut PowerSwitch, scans: &[Result<Status, ()>]) -> Vec<Option<Switch>> {
    scans.iter().map(|&status| switch.scan(true, || status)).collect()
}

#[test]
fn the_switch_moves_after_four_equal_scans() {
    let mut switch = PowerSwitch::new(ON);
    assert_eq!(moves(&mut switch, &[Ok(OFF); 5]), [None, None, None, Some(Switch::Off), None]);
    assert_eq!(moves(&mut switch, &[Ok(ON); 4]), [None, None, None, Some(Switch::On)]);
}

#[test]
fn a_bouncing_switch_starts_the_count_again() {
    let mut switch = PowerSwitch::new(ON);
    assert_eq!(moves(&mut switch, &[Ok(OFF), Ok(OFF), Ok(OFF), Ok(ON), Ok(OFF), Ok(OFF), Ok(OFF)]), [None; 7]);
    assert_eq!(moves(&mut switch, &[Ok(OFF)]), [Some(Switch::Off)]);
}

#[test]
fn a_silent_chip_never_moves_the_switch() {
    let mut switch = PowerSwitch::new(ON);
    assert_eq!(moves(&mut switch, &[Err(()); 20]), [None; 20]);
}

#[test]
fn without_attention_the_chip_is_left_alone_after_eight_reads() {
    let mut switch = PowerSwitch::new(ON);
    let mut reads = 0;
    for _ in 0..30 {
        switch.scan(false, || -> Result<Status, ()> {
            reads += 1;
            Ok(ON)
        });
    }
    assert_eq!(reads, 8);
}

#[test]
fn auto_off_waits_for_the_whole_quiet_time() {
    let second = Duration::from_secs;
    let mut auto_off = AutoOff::new(AutoOffSetting::AfterTwoMinutes, second(10));
    assert!(!auto_off.due(Activity::Idle, second(129)));
    assert!(!auto_off.due(Activity::Busy, second(130)));
    assert!(!auto_off.due(Activity::Idle, second(249)));
    assert!(auto_off.due(Activity::Idle, second(250)));

    auto_off.set(AutoOffSetting::AfterFiveMinutes, second(250));
    assert!(!auto_off.due(Activity::Idle, second(549)));
    assert!(auto_off.due(Activity::Idle, second(550)));

    auto_off.set(AutoOffSetting::Never, second(550));
    assert!(!auto_off.due(Activity::Idle, second(1_000_000)));
}
