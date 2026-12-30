use crate::light::{Compensation, Divider, Light, PulseCount, PulseTable, TableError, POINTS};

fn table(point: impl Fn(usize) -> u32) -> [u8; POINTS * 3] {
    let mut bytes = [0; POINTS * 3];
    for (index, bytes) in bytes.chunks_exact_mut(3).enumerate() {
        bytes.copy_from_slice(&point(index).to_le_bytes()[..3]);
    }
    bytes
}

/// 1000 us at 100 stops of a hundredth each, less by 20 us for each half stop.
fn even() -> PulseTable {
    PulseTable::read(&table(|index| 100_000 - 2000 * index as u32)).unwrap()
}

#[test]
fn the_ends_of_the_table_bound_the_length() {
    assert_eq!(even().length(Light(i16::MAX)).nanoseconds(), 1_000_000);
    assert_eq!(even().length(Light(1000)).nanoseconds(), 1_000_000);
    assert_eq!(even().length(Light(-1250)).nanoseconds(), 100_000);
    assert_eq!(even().length(Light(i16::MIN)).nanoseconds(), 100_000);
}

#[test]
fn a_length_between_two_points_lies_on_their_line() {
    assert_eq!(even().length(Light(950)).nanoseconds(), 980_000);
    assert_eq!(even().length(Light(975)).nanoseconds(), 990_000);
    assert_eq!(even().length(Light(-25)).nanoseconds(), 590_000);
}

#[test]
fn compensation_moves_along_the_table() {
    let up = Compensation::new(100).unwrap();
    assert_eq!(even().length(Light(0).compensated(up)), even().length(Light(100)));
    assert_eq!(Compensation::new(201), None);
    assert_eq!(Compensation::new(-201), None);
}

#[test]
fn a_table_that_is_no_adjustment_is_refused() {
    assert_eq!(PulseTable::read(&[0; POINTS * 3]), Err(TableError::Empty(0)));
    assert_eq!(PulseTable::read(&[0xff; POINTS * 3]).map(|_| ()), Ok(()));
    assert_eq!(PulseTable::read(&table(|index| 100 + index as u32)), Err(TableError::Rising(1)));
}

#[test]
fn the_count_uses_the_smallest_divider_that_fits() {
    let count = |nanoseconds: u32| PulseTable::read(&table(|_| nanoseconds / 10)).unwrap().length(Light(0)).count();
    assert_eq!(count(22_000), PulseCount { divider: Divider::By1, counts: 529 });
    assert_eq!(count(5_000_000), PulseCount { divider: Divider::By8, counts: 15_001 });
    assert_eq!(count(30_000_000), PulseCount { divider: Divider::By32, counts: 22_501 });
    assert_eq!(count(160_000_000), PulseCount { divider: Divider::By128, counts: 30_001 });
}
