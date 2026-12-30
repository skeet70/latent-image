use crate::limit::{Tick, Ticks};
use crate::supply::{Levels, Reading, Supply};

fn levels() -> Levels {
    Levels::new(Reading(560), Reading(600), Ticks(10)).unwrap()
}

#[test]
fn a_supply_is_good_only_after_it_stayed_good() {
    let mut supply = Supply::new(levels());
    assert!(!supply.read(Reading(700), Tick(0)));
    assert!(!supply.read(Reading(700), Tick(9)));
    assert!(supply.read(Reading(700), Tick(10)));
}

#[test]
fn a_dip_below_good_starts_the_time_again() {
    let mut supply = Supply::new(levels());
    supply.read(Reading(700), Tick(0));
    supply.read(Reading(590), Tick(5));
    supply.read(Reading(700), Tick(6));
    assert!(!supply.read(Reading(700), Tick(15)));
    assert!(supply.read(Reading(700), Tick(16)));
}

#[test]
fn a_good_supply_stays_good_down_to_low() {
    let mut supply = Supply::new(levels());
    supply.read(Reading(700), Tick(0));
    supply.read(Reading(700), Tick(10));
    assert!(supply.read(Reading(561), Tick(11)));
    assert!(!supply.read(Reading(560), Tick(12)));
}

#[test]
fn the_good_level_lies_above_the_low_one() {
    assert_eq!(Levels::new(Reading(560), Reading(560), Ticks(10)), None);
}
