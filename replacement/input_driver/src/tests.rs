use crate::controls::{Controls, Readings};
use crate::table::Code;
use core::num::NonZeroI8;
use input::{Direction, InputKind, Key, KeyChange, ModePosition, Shutter, ShutterStage, Tick};

const OPEN: Readings = Readings { half_closed: false, full_closed: false, mode: None };
const HALF_CLOSED: Readings = Readings { half_closed: true, ..OPEN };
const FULL_CLOSED: Readings = Readings { full_closed: true, ..OPEN };
const BOTH_CLOSED: Readings = Readings { half_closed: true, full_closed: true, ..OPEN };
const AT: Tick = Tick(7);

fn kinds<const N: usize>(controls: &mut Controls<N>) -> Vec<InputKind> { core::iter::from_fn(|| controls.take()).map(|(event, _)| event.kind).collect() }
fn shutter<const N: usize>(controls: &mut Controls<N>) -> Vec<Shutter> {
    kinds(controls).into_iter().map(|kind| match kind { InputKind::Shutter(change) => change, other => panic!("{other:?}") }).collect()
}
fn scan<const N: usize>(controls: &mut Controls<N>, readings: Readings, scans: usize) { for _ in 0..scans { controls.scanned(AT, readings); } }

const WHOLE_PRESS: [Shutter; 4] = [Shutter::HalfPressed, Shutter::FullPressed, Shutter::FullReleased, Shutter::HalfReleased];

#[test]
fn half_ends_only_when_both_contacts_are_open() {
    let mut controls = Controls::<16>::NEW;
    controls.delivered(AT, Code::HALF);
    controls.delivered(AT, Code::FULL);
    scan(&mut controls, FULL_CLOSED, 5);
    controls.delivered(AT, Code::HALF.released());
    assert_eq!(shutter(&mut controls), WHOLE_PRESS[..2]);
    scan(&mut controls, OPEN, 1);
    assert_eq!(shutter(&mut controls), []);
    scan(&mut controls, OPEN, 1);
    assert_eq!(shutter(&mut controls), WHOLE_PRESS[2..]);
}

#[test]
fn either_interrupt_first_gives_the_same_press() {
    for order in [[Code::HALF, Code::FULL], [Code::FULL, Code::HALF], [Code::FULL, Code::HALF.released()]] {
        let mut controls = Controls::<16>::NEW;
        for code in order { controls.delivered(AT, code); }
        scan(&mut controls, BOTH_CLOSED, 3);
        scan(&mut controls, HALF_CLOSED, 2);
        assert_eq!(shutter(&mut controls), WHOLE_PRESS[..3], "{order:x?}");
        scan(&mut controls, OPEN, 2);
        assert_eq!(shutter(&mut controls), WHOLE_PRESS[3..], "{order:x?}");
    }
}

#[test]
fn a_contact_that_opens_for_one_scan_releases_nothing() {
    let mut controls = Controls::<16>::NEW;
    controls.delivered(AT, Code::HALF);
    for _ in 0..4 {
        scan(&mut controls, OPEN, 1);
        scan(&mut controls, HALF_CLOSED, 1);
    }
    assert_eq!(shutter(&mut controls), [Shutter::HalfPressed]);
}

#[test]
fn a_full_queue_gives_one_loss_and_the_state_after_it() {
    let mut controls = Controls::<2>::NEW;
    controls.delivered(AT, Code::HALF);
    controls.delivered(AT, Code::UP);
    controls.delivered(AT, Code::DOWN);
    scan(&mut controls, OPEN, 2);
    let (event, state) = controls.take().unwrap();
    assert_eq!((event.kind, state.shutter), (InputKind::Lost, ShutterStage::Released));
    assert!(state.keys.contains(Key::Up) && state.keys.contains(Key::Down));
    assert_eq!(kinds(&mut controls), []);
    controls.delivered(AT, Code::UP.released());
    assert_eq!(kinds(&mut controls), [InputKind::Key(Key::Up, KeyChange::Released)]);
}

#[test]
fn only_arrows_repeat() {
    let mut controls = Controls::<16>::NEW;
    for code in [Code::LEFT, Code::LEFT.repeated(), Code::MENU_OK, Code::MENU_OK.repeated()] { controls.delivered(AT, code); }
    assert_eq!(kinds(&mut controls), [InputKind::Key(Key::Left, KeyChange::Pressed), InputKind::Key(Key::Left, KeyChange::Repeated), InputKind::Key(Key::MenuOk, KeyChange::Pressed)]);
}

#[test]
fn the_mode_is_unknown_until_it_reads_the_same_for_200_ms() {
    let mut controls = Controls::<16>::NEW;
    let reading = |mode| Readings { mode: Some(mode), ..OPEN };
    controls.delivered(AT, Code::AUTO_MODE);
    scan(&mut controls, reading(ModePosition::Manual), 7);
    scan(&mut controls, reading(ModePosition::Auto), 7);
    assert_eq!(kinds(&mut controls), []);
    scan(&mut controls, reading(ModePosition::Auto), 1);
    assert_eq!(kinds(&mut controls), [InputKind::Mode(ModePosition::Auto)]);
    scan(&mut controls, OPEN, 20);
    scan(&mut controls, reading(ModePosition::Auto), 20);
    assert_eq!(kinds(&mut controls), []);
}

#[test]
fn a_main_dial_turn_keeps_its_steps() {
    let mut controls = Controls::<16>::NEW;
    controls.delivered(AT, Code::MAIN_DIAL_UP);
    controls.turned(AT, NonZeroI8::new(-3).unwrap());
    let [InputKind::Turn { direction, steps, .. }] = kinds(&mut controls)[..] else { panic!("one turn") };
    assert_eq!((direction, steps.get()), (Direction::Left, 3));
}
