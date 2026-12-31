use super::{channel, meeting_failure, peer_failure, report, wait_for_peer, Failure, Registers};

const TICKS_PER_MS: u64 = 188;

/// Each register access takes one tick of the 187.5 kHz timer.
struct Camera {
    tick: u64,
    lamp: Vec<(u64, bool)>,
    ended: Option<u64>,
    transfer: bool,
    first_transfer: Option<u64>,
    peer_done: Option<u64>,
    peer_fault: Option<u64>,
    /// The two cores' record faults. Erased space reads as ones.
    record_faults: [[u32; 3]; 2],
    link: Link,
    off: Vec<(u64, u64)>,
    /// The tick timer's prescale and reload, 30,000 counts of 3 MHz, in place of the boot records'.
    ticking: bool,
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
            ended: None,
            transfer: false,
            first_transfer: None,
            peer_done: Some(0),
            peer_fault: None,
            record_faults: [[u32::MAX; 3]; 2],
            link: Link::Answers,
            off: vec![],
            ticking: false,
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
        self.blinks(|_| failure)
    }

    fn blinks(&mut self, failure: impl Fn(&mut Self) -> Failure) -> Vec<usize> {
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| report(self, failure))).is_ok();
        self.ended = ended.then(|| self.tick / TICKS_PER_MS);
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
            0xfff9_1000 if self.ticking => (self.tick * 16 % 30_000) as u32,
            0xfff9_1000 => self.tick as u32,
            0xfff9_1004 => if self.ticking { 30_000 } else { 0xffff_ffff },
            0xfff9_1008 => if self.ticking { 0x23 } else { 0x63 },
            0x4002_0004 => match self.peer_done {
                Some(done) if self.tick >= done => 0,
                _ => 0x22b,
            },
            0x40b2_064c => u32::from(self.peer_fault.is_some_and(|fault| self.tick >= fault)),
            0x4000_6fe0..0x4000_6fec => self.record_faults[0][(address as usize - 0x4000_6fe0) / 4],
            0x4000_6ff0..0x4000_6ffc => self.record_faults[1][(address as usize - 0x4000_6ff0) / 4],
            0xfff8_4050 => u32::from(self.transfer),
            0xfff8_404c => if self.transfer && self.link != Link::NeverCompletes { 0x200 } else { 0 },
            0xfff8_4058 => match self.link {
                Link::ReadsOnes => 0xffff,
                _ => 0x12 | u32::from(self.switch_is_off()),
            },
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
        (Failure::FirstTaskMissing, 8),
    ] {
        let groups = Camera::new().blink_groups(failure);
        assert!(groups.len() >= 5, "{failure:?} {groups:?}");
        assert!(groups[..groups.len() - 1].iter().all(|group| *group == count), "{failure:?} {groups:?}");
    }
}

#[test]
fn every_blink_can_be_read_whichever_way_the_timer_runs() {
    for ticking in [false, true] {
        let mut camera = Camera { ticking, ..Camera::new() };
        camera.blink_groups(Failure::FirstTaskMissing);
        let lengths: Vec<u64> = camera.lamp.windows(2).filter(|pair| pair[0].1).map(|pair| (pair[1].0 - pair[0].0) / TICKS_PER_MS).collect();
        assert!(lengths.len() > 30 && lengths.iter().all(|length| (240..262).contains(length)), "{ticking} {lengths:?}");
    }
}

#[test]
fn a_fault_of_core_1_turns_code_6_into_7() {
    let mut camera = Camera::new();
    camera.peer_fault = Some(12_000 * TICKS_PER_MS);
    let groups = camera.blinks(meeting_failure);
    assert_eq!(groups[..2], [6, 6]);
    assert_eq!(groups[4], 7, "{groups:?}");
}

/// The words of the first frame after the first group of blinks. Every half-bit is one write.
fn first_frame(camera: &Camera) -> Vec<u32> {
    let half = 100 * TICKS_PER_MS;
    let sync = camera.lamp.windows(2).position(|pair| pair[0].1 && pair[1].1 && pair[1].0 - pair[0].0 < half + half / 4).unwrap();
    let frame = &camera.lamp[sync..sync + channel::slots(3) as usize];
    assert!(frame.windows(2).all(|pair| (pair[1].0 - pair[0].0).abs_diff(half) < half / 50));
    let bit = |slot: u32| frame[slot as usize].1;
    (0..3)
        .map(|word| {
            let first = channel::SYNC + channel::WORD_SLOTS * word;
            let bits: Vec<bool> = (0..33)
                .map(|bit_index| {
                    let (one, two) = (bit(first + 2 * bit_index), bit(first + 2 * bit_index + 1));
                    assert_ne!(one, two, "word {word} bit {bit_index}");
                    one
                })
                .collect();
            let value = bits[..32].iter().fold(0, |value, one| value << 1 | u32::from(*one));
            assert_eq!(bits[32], value.count_ones() % 2 == 1, "parity of word {word}");
            value
        })
        .collect()
}

#[test]
fn a_record_fault_sends_its_place_after_nine_blinks() {
    let mut camera = Camera { record_faults: [[0x0c00, 0x3488, 0x1f30], [u32::MAX; 3]], ..Camera::new() };
    let groups = camera.blinks(|_| Failure::RecordFault);
    assert_eq!(groups[0], 9);
    assert_eq!(first_frame(&camera), [0x0c00, 0x3488, 0x1f30]);
}

#[test]
fn a_fault_in_core_1s_record_is_not_a_missing_core_1() {
    let mut faulted = Camera { peer_done: None, record_faults: [[u32::MAX; 3], [0x1b00, 0x1_2ad4, 0x1_1d34]], ..Camera::new() };
    assert_eq!(peer_failure(&mut faulted), Failure::RecordFault);
    assert_eq!(meeting_failure(&mut faulted), Failure::RecordFault);
    assert_eq!(faulted.blinks(peer_failure)[0], 9);
    assert_eq!(first_frame(&faulted), [0x1b00, 0x1_2ad4, 0x1_1d34]);
    assert_eq!(peer_failure(&mut Camera { peer_done: None, ..Camera::new() }), Failure::PeerMissing);
}

#[test]
fn the_report_ends_dark_after_two_seconds_off() {
    let mut camera = Camera::new().off_between(6000, 40_000);
    camera.blink_groups(Failure::Trailer);
    let ended = camera.ended.unwrap();
    assert!((7900..8300).contains(&ended), "{ended}");
    assert_eq!(camera.lamp.last().map(|(_, lit)| *lit), Some(false));
}

#[test]
fn switch_toggling_during_the_entry_gesture_keeps_the_blink() {
    let mut camera = (0..8).fold(Camera::new(), |camera, step| camera.off_between(1500 * step, 1500 * step + 750));
    let groups = camera.blink_groups(Failure::Trailer);
    assert_eq!(camera.ended, None);
    assert!(groups.len() >= 5);
}

#[test]
fn a_dead_link_does_not_stop_the_blink() {
    for link in [Link::NeverCompletes, Link::ReadsOnes] {
        let mut camera = Camera { link, ..Camera::new() }.off_between(0, 40_000);
        let groups = camera.blink_groups(Failure::BlockScan);
        assert_eq!(camera.ended, None);
        assert!(groups.len() >= 5 && groups[0] == 2);
    }
}

#[test]
fn the_link_is_left_to_core_1_until_it_finishes() {
    let first = |peer_done: Option<u64>| {
        let mut camera = Camera { peer_done: peer_done.map(|ms| ms * TICKS_PER_MS), ..Camera::new() };
        camera.blink_groups(Failure::PeerMissing);
        camera.first_transfer.map(|tick| tick / TICKS_PER_MS)
    };
    let after_finish = first(Some(5200)).unwrap();
    assert!((5200..5310).contains(&after_finish), "{after_finish}");
    assert_eq!(first(None), None);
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
