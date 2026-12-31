use xm1_clock_chip::calendar::{DateTime, Difference};

use crate::{text, Board, Clock, Fields, Mode, Order, Part, Zone, MIDNIGHT_2000};

const NOON: Fields = [26, 12, 31, 12, 0, 0];
const LOST: Fields = [51, 0, 0, 0, 0, 0];

/// A chip whose date moves on to the next of its list after some reads.
struct Chip {
    dates: Vec<Fields>,
    reads: usize,
    reads_of_each: usize,
    written: Vec<DateTime>,
    timer: bool,
}

impl Chip {
    fn new(dates: &[Fields], reads_of_each: usize) -> Self {
        Self { dates: dates.to_vec(), reads: 0, reads_of_each, written: Vec::new(), timer: false }
    }
}

impl Board for Chip {
    fn read(&mut self, part: Part) -> u8 {
        let date = self.dates[(self.reads / self.reads_of_each).min(self.dates.len() - 1)];
        self.reads += 1;
        date[Part::Year as usize - part as usize]
    }

    fn write(&mut self, date: DateTime) {
        self.written.push(date);
    }

    fn start_timer(&mut self) {
        self.timer = true;
    }

    fn stop_timer(&mut self) {
        self.timer = false;
    }
}

#[test]
fn a_year_that_ends_during_the_reading_gives_no_mixed_date() {
    for reads in 1..14 {
        let mut chip = Chip::new(&[[26, 12, 31, 23, 59, 59], [27, 1, 1, 0, 0, 0]], reads);
        let mut clock = Clock::NEW;
        clock.start(&mut chip);
        assert!([[26, 12, 31, 23, 59, 59], [27, 1, 1, 0, 0, 0]].contains(&clock.now.fields()), "{:?} after {reads}", clock.now);
    }
}

#[test]
fn silence_after_a_good_date_never_sets_the_chip() {
    let mut chip = Chip::new(&[NOON], 1);
    let mut clock = Clock::NEW;
    clock.start(&mut chip);
    chip.dates = vec![LOST];
    for _ in 0..1000 {
        clock.refresh(&mut chip);
    }
    assert_eq!((clock.now.fields(), chip.written.len()), (NOON, 0));
}

#[test]
fn a_lost_clock_is_set_once() {
    let mut chip = Chip::new(&[LOST], 1);
    let mut clock = Clock::NEW;
    clock.start(&mut chip);
    clock.refresh(&mut chip);
    assert!(chip.written.is_empty());
    for _ in 0..100 {
        clock.refresh(&mut chip);
    }
    assert_eq!(chip.written, [MIDNIGHT_2000]);
}

#[test]
fn a_stopped_clock_keeps_its_date() {
    let mut chip = Chip::new(&[NOON], 1);
    let mut clock = Clock::NEW;
    clock.start(&mut chip);
    assert!(chip.timer);
    clock.stop(Mode::Paused, &mut chip);
    assert_eq!((clock.now.fields(), clock.mode, chip.timer), (NOON, Mode::Paused, false));
}

#[test]
fn local_time_is_undone_by_home_time() {
    let midnight = DateTime::new(24, 2, 28, 23, 50, 7).unwrap();
    let difference = Difference::new(5, 3).unwrap();
    assert_eq!(Zone::Ahead(difference).local(midnight).fields(), [24, 2, 29, 5, 35, 7]);
    for zone in [Zone::Ahead(difference), Zone::Behind(difference)] {
        assert_eq!(zone.home(zone.local(midnight)), midnight);
    }
}

#[test]
fn a_date_as_text() {
    let date = DateTime::new(5, 9, 30, 7, 8, 59).unwrap();
    assert_eq!(&text(date, Order::YearMonthDay), b"05/09/30 07:08:59\0");
    assert_eq!(&text(date, Order::MonthDayYear), b"09.30.05 07:08:59\0");
    assert_eq!(&text(date, Order::DayMonthYear), b"30/09/05 07:08:59\0");
}
