use super::{report, wait_for_peer, Failure, Registers};

const TICKS_PER_MS: u64 = 188;

/// Each register access takes one tick of the 187.5 kHz timer.
struct Camera {
    tick: u64,
    lamp: Vec<(u64, bool)>,
    hold: bool,
    hold_dropped: Option<u64>,
    transfer: bool,
    first_transfer: Option<u64>,
    peer_done: Option<u64>,
    link: Link,
    off: Vec<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Link {
    Answers,
    NeverCompletes,
    ReadsOnes,
}

struct Abandoned;

impl Camera {
    fn new() -> Self {
        Camera {
            tick: 0xff00,
            lamp: vec![],
            hold: true,
            hold_dropped: None,
            transfer: false,
            first_transfer: None,
            peer_done: Some(0),
            link: Link::Answers,
            off: vec![],
        }
    }

    fn off_between(mut self, start_ms: u64, end_ms: u64) -> Self {
        self.off.push((start_ms * TICKS_PER_MS, end_ms * TICKS_PER_MS));
        self
    }

    fn switch_is_off(&self) -> bool {
        self.off.iter().any(|(start, end)| (*start..*end).contains(&self.tick))
    }

    /// Abandons a report that is still blinking after 40 s.
    fn blink_groups(&mut self, failure: Failure) -> Vec<usize> {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| report(self, failure)));
        let lit: Vec<u64> = self.lamp.iter().filter(|(_, lit)| *lit).map(|(tick, _)| *tick).collect();
        lit.iter().enumerate().fold(vec![], |mut groups, (index, tick)| {
            if index == 0 || tick - lit[index - 1] > 1000 * TICKS_PER_MS {
                groups.push(0);
            }
            *groups.last_mut().unwrap() += 1;
            groups
        })
    }
}

impl Registers for Camera {
    fn read(&mut self, address: u32) -> u32 {
        self.tick += 1;
        if self.tick > 40_000 * TICKS_PER_MS {
            std::panic::resume_unwind(Box::new(Abandoned));
        }
        match address {
            0xfff9_1000 => self.tick as u32,
            0x4002_0004 => match self.peer_done {
                Some(done) if self.tick >= done => 0,
                _ => 0x22b,
            },
            0xfff8_4050 => u32::from(self.transfer),
            0xfff8_404c => if self.transfer && self.link != Link::NeverCompletes { 0x200 } else { 0 },
            0xfff8_4058 => match self.link {
                Link::ReadsOnes => 0xffff,
                _ => 0x12 | u32::from(self.switch_is_off()),
            },
            0xfff8_8084 => u32::from(self.hold),
            _ => 0,
        }
    }

    fn write(&mut self, address: u32, value: u32) {
        self.tick += 1;
        match address {
            0xfff8_93c0 => {
                assert_eq!(value & 0xffff_0000, 0x0004_0000);
                self.lamp.push((self.tick, value & 4 == 0));
            }
            0xfff8_405c => {
                assert_eq!(value, 0x6000);
                self.transfer = true;
                self.first_transfer.get_or_insert(self.tick);
            }
            0xfff8_8084 => {
                self.hold = value & 1 != 0;
                if !self.hold {
                    self.hold_dropped = Some(self.tick / TICKS_PER_MS);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn each_failure_repeats_its_own_blink_count() {
    for (failure, count) in [
        (Failure::NandSetup, 1),
        (Failure::BlockScan, 2),
        (Failure::Trailer, 3),
        (Failure::ImageStep, 4),
        (Failure::PeerMissing, 5),
    ] {
        let groups = Camera::new().blink_groups(failure);
        assert!(groups.len() >= 5, "{failure:?} {groups:?}");
        assert!(groups[..groups.len() - 1].iter().all(|group| *group == count), "{failure:?} {groups:?}");
    }
}

#[test]
fn power_hold_drops_after_two_seconds_off() {
    let mut camera = Camera::new().off_between(6000, 40_000);
    camera.blink_groups(Failure::Trailer);
    let dropped = camera.hold_dropped.unwrap();
    assert!((7900..8300).contains(&dropped), "{dropped}");
    assert_eq!(camera.lamp.last().map(|(_, lit)| *lit), Some(false));
}

#[test]
fn switch_toggling_during_the_entry_gesture_keeps_the_hold() {
    let mut camera = (0..8).fold(Camera::new(), |camera, step| camera.off_between(1500 * step, 1500 * step + 750));
    let groups = camera.blink_groups(Failure::Trailer);
    assert_eq!(camera.hold_dropped, None);
    assert!(groups.len() >= 5);
}

#[test]
fn a_dead_link_neither_stops_the_blink_nor_drops_the_hold() {
    for link in [Link::NeverCompletes, Link::ReadsOnes] {
        let mut camera = Camera { link, ..Camera::new() }.off_between(0, 40_000);
        let groups = camera.blink_groups(Failure::BlockScan);
        assert_eq!(camera.hold_dropped, None);
        assert!(groups.len() >= 5 && groups[0] == 2);
    }
}

#[test]
fn the_link_is_left_to_core_1_until_it_finishes_or_two_seconds_pass() {
    let first = |peer_done: Option<u64>| {
        let mut camera = Camera { peer_done: peer_done.map(|ms| ms * TICKS_PER_MS), ..Camera::new() };
        let start = camera.tick / TICKS_PER_MS;
        camera.blink_groups(Failure::NandSetup);
        (start, camera.first_transfer.unwrap() / TICKS_PER_MS)
    };
    let (_, after_finish) = first(Some(1200));
    assert!((1200..1310).contains(&after_finish), "{after_finish}");
    let (start, after_limit) = first(None);
    assert!((1990..2110).contains(&(after_limit - start)), "{start} {after_limit}");
}

#[test]
fn the_wait_ends_with_core_1_or_reports_it_missing() {
    assert_eq!(wait_for_peer(&mut Camera::new()), Ok(()));
    let mut late = Camera { peer_done: Some(1900 * TICKS_PER_MS), ..Camera::new() };
    assert_eq!(wait_for_peer(&mut late), Ok(()));
    let mut missing = Camera { peer_done: None, ..Camera::new() };
    let start = missing.tick;
    assert_eq!(wait_for_peer(&mut missing), Err(Failure::PeerMissing));
    let waited = (missing.tick - start) / TICKS_PER_MS;
    assert!((1990..2010).contains(&waited), "{waited}");
}
