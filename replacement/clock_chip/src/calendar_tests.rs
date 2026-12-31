use crate::calendar::{Counter, DateTime, Difference};

fn counter(year: u8, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Counter {
    DateTime::new(year, month, day, hour, minute, second).unwrap().counter()
}

#[test]
fn known_dates_have_their_counters() {
    assert_eq!(counter(0, 1, 1, 0, 0, 0).seconds(), 0);
    // `date -u -d 2026-12-30T12:34:56 +%s` less that of 2000-01-01.
    assert_eq!(counter(26, 12, 30, 12, 34, 56).seconds(), 1_798_634_096 - 946_684_800);
    assert_eq!(counter(50, 12, 31, 23, 59, 59).seconds(), 2_556_143_999 - 946_684_800);
}

#[test]
fn every_day_comes_back_from_its_counter() {
    let mut day = 0;
    let mut before = None;
    while let Some(counter) = Counter::new(day * 86_400 + 43_201) {
        let date = DateTime::from(counter);
        assert_eq!(date.counter(), counter);
        let fields = date.fields();
        assert!(Some(fields) > before);
        before = Some(fields);
        day += 1;
    }
    assert_eq!(day, 18_628);
}

#[test]
fn dates_that_do_not_exist_are_refused() {
    assert_eq!(DateTime::new(26, 2, 29, 0, 0, 0), None);
    assert!(DateTime::new(24, 2, 29, 0, 0, 0).is_some());
    assert_eq!(DateTime::new(26, 4, 31, 0, 0, 0), None);
    assert_eq!(DateTime::new(26, 0, 1, 0, 0, 0), None);
    assert_eq!(DateTime::new(51, 1, 1, 0, 0, 0), None);
    assert_eq!(DateTime::new(26, 1, 1, 24, 0, 0), None);
    assert_eq!(Counter::new(u32::MAX), None);
}

#[test]
fn a_difference_crosses_the_year() {
    let difference = Difference::new(5, 3).unwrap();
    assert_eq!(counter(26, 12, 31, 20, 0, 0).plus(difference), counter(27, 1, 1, 1, 45, 0));
    assert_eq!(counter(27, 1, 1, 1, 45, 0).minus(difference), counter(26, 12, 31, 20, 0, 0));
    assert_eq!(Difference::new(24, 0), None);
    assert_eq!(Difference::new(3, 4), None);
}
