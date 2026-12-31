use xm1_clock_chip::calendar::{DateTime, Difference};

use crate::{text, Board, Clock, Epoch, Fields, Mode, Order, Part, Since1990, Zone, MIDNIGHT_2000, NO_ANSWER};

const NOON: Fields = [26, 12, 31, 12, 0, 0];
const LOST: Fields = [51, 0, 0, 0, 0, 0];
const SILENT: Fields = [NO_ANSWER; 6];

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
    const LAST: Fields = [26, 12, 31, 23, 59, 59];
    const FIRST: Fields = [27, 1, 1, 0, 0, 0];
    for reads in 1..14 {
        let mut chip = Chip::new(&[LAST, FIRST], 1000);
        let mut clock = Clock::NEW;
        clock.start(&mut chip);
        assert_eq!(clock.now.fields(), LAST);
        (chip.reads, chip.reads_of_each) = (0, reads);
        for _ in 0..5 {
            clock.refresh(&mut chip);
            assert!([LAST, FIRST].contains(&clock.now.fields()), "{:?} after {reads}", clock.now);
        }
        assert_eq!(clock.now.fields(), FIRST);
    }
}

#[test]
fn neither_silence_nor_a_lost_clock_after_a_good_date_sets_the_chip() {
    for bad in [LOST, SILENT] {
        let mut chip = Chip::new(&[NOON], 1);
        let mut clock = Clock::NEW;
        clock.start(&mut chip);
        chip.dates = vec![bad];
        for _ in 0..1000 {
            clock.refresh(&mut chip);
        }
        assert_eq!((clock.now.fields(), chip.written.len()), (NOON, 0));
    }
}

#[test]
fn a_chip_that_never_answers_is_not_set() {
    let mut half_silent = LOST;
    half_silent[4] = NO_ANSWER;
    for silent in [SILENT, half_silent] {
        let mut chip = Chip::new(&[silent], 1);
        let mut clock = Clock::NEW;
        clock.start(&mut chip);
        for _ in 0..100 {
            clock.refresh(&mut chip);
        }
        assert!(chip.written.is_empty());
    }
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

#[test]
fn seconds_since_1990_as_text() {
    for (seconds, text) in [
        (0, b"90/01/01 00:00:00\0"),
        (315_532_800 - 1, b"99/12/31 23:59:59\0"),
        (320_630_400, b"00/02/29 00:00:00\0"),
        (1_167_609_599, b"26/12/31 23:59:59\0"),
    ] {
        assert_eq!(Since1990(seconds).text(Order::YearMonthDay).escape_ascii().to_string(), text.escape_ascii().to_string());
        assert_eq!(Since1990::from_text(text, Order::YearMonthDay), Some(Since1990(seconds)));
    }
}

#[test]
fn a_text_that_is_no_date_has_no_seconds() {
    for text in [b"26/00/01 00:00:00\0", b"26/13/01 00:00:00\0", b"26/01/00 00:00:00\0", b"26/01/01 24:00:00\0", b"--/--/-- --:--:--\0", b"\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"] {
        assert_eq!(Since1990::from_text(text, Order::YearMonthDay), None);
    }
}

#[test]
fn the_leap_seconds_of_2005_and_2008_count() {
    let new_year = |year| DateTime::new(year, 1, 1, 0, 0, 0).unwrap();
    assert_eq!(Epoch::Year1900.seconds(new_year(0)), 3_155_673_622);
    let between = |from, to| Epoch::Year2000.seconds(new_year(to)) - Epoch::Year2000.seconds(new_year(from));
    assert_eq!([between(5, 6), between(8, 9), between(9, 10)], [365 * 86_400 + 1, 366 * 86_400 + 1, 365 * 86_400]);
}
