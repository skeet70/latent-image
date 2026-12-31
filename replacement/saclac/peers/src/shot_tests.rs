//! Every value here is made up for the test.

use core::cell::{Cell, RefCell};

use xm1_kernel::PostError;
use xm1_saclac_interface::ImgDcOperation::{self, *};

use super::{next_shot, send, DriveCommands, ExposureLevel, FlashMode, Measured, MeasuredShot, NextShot, ShotLimits, ShotRefusal, ShotSource, ShotState, TableError, CALLBACKS, FLASH_BYTE, REQUEST_BYTES};
use crate::PeerError;

const SHOT: MeasuredShot = MeasuredShot {
    source: ShotSource::Camera,
    callbacks: [true, false, true, true, true, true],
    request: { let mut bytes = [7; REQUEST_BYTES]; bytes[FLASH_BYTE] = 0; bytes },
    varies: &[(0x20, 0x24)],
    frame_us: 20_000,
    exposure_us: 20_000,
    movement_us: 200_001,
    drive_us: 30_000,
    reserve_percent: 150,
    following: &[Request4e, Request43, Request26],
};

fn payload() -> Vec<u8> {
    let mut bytes: Vec<u8> = SHOT.callbacks.iter().flat_map(|&present| if present { [1, 0, 0, 0] } else { [0; 4] }).collect();
    bytes.extend(SHOT.request);
    bytes
}

const RUN_LIMIT: u32 = 45;
const REST: DriveCommands = DriveCommands { motor_a: 0, drive_b: 0 };

struct State {
    armed: Cell<Option<u32>>,
    sent: Cell<Option<usize>>,
    commands: Cell<DriveCommands>,
    /// When stock's stop comes: never, or after this many more ticks.
    stops_in: Cell<Option<u32>>,
    run_ticks: Cell<u32>,
    waited: Cell<u32>,
    holds: Cell<u32>,
    refusal: Cell<u32>,
}
impl Default for State {
    fn default() -> Self {
        Self { armed: Cell::default(), sent: Cell::default(), commands: Cell::new(REST), stops_in: Cell::default(), run_ticks: Cell::default(), waited: Cell::default(), holds: Cell::default(), refusal: Cell::default() }
    }
}
impl ShotState for State {
    fn commands(&self) -> DriveCommands { self.commands.get() }
    fn run_ticks_left(&self) -> u32 { RUN_LIMIT.saturating_sub(self.run_ticks.get()) }
    fn wait_tick(&self) {
        self.waited.set(self.waited.get() + 1);
        self.run_ticks.set(self.run_ticks.get() + 1);
        if self.stops_in.get() == Some(self.waited.get()) { self.commands.set(REST); }
    }
    fn count_hold(&self) { self.holds.set(self.holds.get() + 1); }
    fn keep_refusal(&self, word: u32) { self.refusal.set(word); }
    fn armed(&self) -> bool { self.armed.get().is_some() }
    fn arm(&self, ticks: u32) { self.armed.set(Some(ticks)); }
    fn disarm(&self) { self.armed.set(None); }
    fn sent(&self) -> Option<usize> { self.sent.get() }
    fn set_sent(&self, sent: usize) { self.sent.set(Some(sent)); }
}

/// The image task's queue: each message with the armed ticks at the time it arrived.
struct Camera { limits: Option<ShotLimits>, state: State, queue: RefCell<Vec<(ImgDcOperation, Option<u32>)>> }
impl Camera {
    fn new(limits: Option<ShotLimits>) -> Self { Self { limits, state: State::default(), queue: RefCell::default() } }
    fn measured() -> Self { Self::new(Some(ShotLimits::new(SHOT).unwrap())) }
    fn send(&self, operation: ImgDcOperation) -> Result<(), PeerError> { self.send_with(operation, &payload(), Ok(())) }
    fn send_with(&self, operation: ImgDcOperation, payload: &[u8], kernel: Result<(), PostError>) -> Result<(), PeerError> {
        send(self.limits.as_ref(), &self.state, operation, payload, || {
            kernel?;
            self.queue.borrow_mut().push((operation, self.state.armed.get()));
            Ok(())
        })
    }
    fn received(&self) -> Vec<ImgDcOperation> { self.queue.borrow().iter().map(|row| row.0).collect() }
}

fn refused(refusal: ShotRefusal) -> Result<(), PeerError> { Err(PeerError::Shot(refusal)) }

#[test]
fn without_a_measurement_no_still_is_sent_and_live_view_goes_on() {
    let camera = Camera::new(None);
    for operation in [Request49, Request4e, Request4a, Request4f, Request18, Request56, Request1d] {
        assert_eq!(camera.send(operation), refused(ShotRefusal::NotMeasured));
    }
    camera.send(Request26).unwrap();
    assert_eq!(camera.received(), [Request26]);
    assert_eq!(camera.state.armed.get(), None);
}

#[test]
fn the_measured_shot_is_armed_when_the_image_task_receives_it() {
    let camera = Camera::measured();
    camera.send(Request49).unwrap();
    // 200.001 ms and half of it again are 30.00015 ticks, and the first tick is a partial one.
    assert_eq!(*camera.queue.borrow(), [(Request49, Some(32))]);
}

#[test]
fn a_request_the_kernel_refuses_leaves_nothing_armed() {
    let camera = Camera::measured();
    assert_eq!(camera.send_with(Request49, &payload(), Err(PostError::NoBlock)), Err(PeerError::Refused(PostError::NoBlock)));
    assert_eq!(camera.state.armed.get(), None);
    assert_eq!(camera.send(Request4e), refused(ShotRefusal::Order));
    camera.send(Request49).unwrap();
}

#[test]
fn a_second_shot_waits_for_the_shutter() {
    let camera = Camera::measured();
    camera.send(Request49).unwrap();
    assert_eq!(camera.send(Request49), refused(ShotRefusal::Armed));
    assert_eq!(camera.state.armed.get(), Some(32));
    camera.state.disarm();
    camera.send(Request49).unwrap();
}

#[test]
fn any_byte_that_was_not_measured_refuses_the_shot() {
    for at in 0..REQUEST_BYTES {
        let camera = Camera::measured();
        let mut changed = payload();
        changed[4 * CALLBACKS + at] ^= 0x40;
        let expected = if (0x20..0x24).contains(&at) { Ok(()) } else { refused(ShotRefusal::Request(at)) };
        assert_eq!(camera.send_with(Request49, &changed, Ok(())), expected, "{at:#x}");
        assert_eq!(camera.state.armed(), expected.is_ok(), "{at:#x}");
    }
}

#[test]
fn a_missing_or_extra_callback_and_another_length_refuse_the_shot() {
    let camera = Camera::measured();
    for callback in 0..CALLBACKS {
        let mut changed = payload();
        changed[4 * callback] ^= 1;
        assert_eq!(camera.send_with(Request49, &changed, Ok(())), refused(ShotRefusal::Callbacks), "{callback}");
    }
    for length in [0, 23, 24, 175] {
        assert_eq!(camera.send_with(Request49, &payload()[..length], Ok(())), refused(ShotRefusal::Length), "{length}");
    }
    let long = [payload(), vec![0]].concat();
    assert_eq!(camera.send_with(Request49, &long, Ok(())), refused(ShotRefusal::Length));
    assert!(camera.received().is_empty());
}

#[test]
fn during_the_shot_only_the_measured_messages_pass_in_their_order() {
    let camera = Camera::measured();
    camera.send(Request49).unwrap();
    for operation in [Request43, Request26, Request1a, Request27, Request4a, Request4f, Request18] {
        assert_eq!(camera.send(operation), refused(ShotRefusal::Order), "{operation:?}");
    }
    camera.send(Request4e).unwrap();
    assert_eq!(camera.send(Request4e), refused(ShotRefusal::Order));
    camera.send(Request43).unwrap();
    assert_eq!(camera.received(), [Request49, Request4e, Request43]);
}

#[test]
fn a_message_the_kernel_refuses_is_still_the_next_one() {
    let camera = Camera::measured();
    camera.send(Request49).unwrap();
    assert_eq!(camera.send_with(Request4e, &[], Err(PostError::NoBlock)), Err(PeerError::Refused(PostError::NoBlock)));
    camera.send(Request4e).unwrap();
}

#[test]
fn after_the_shot_live_view_goes_on_and_no_other_still_passes() {
    let camera = Camera::measured();
    camera.send(Request49).unwrap();
    camera.state.disarm();
    camera.send(Request1a).unwrap();
    assert_eq!(camera.send(Request4a), refused(ShotRefusal::Order));
    for operation in SHOT.following { camera.send(*operation).unwrap(); }
    assert_eq!(camera.send(Request4e), refused(ShotRefusal::Order));
    camera.send(Request26).unwrap();
}

/// A camera whose shot is over but for a drive that `commands` left running `run_ticks` ago.
fn with_open_run(commands: DriveCommands, run_ticks: u32, stops_in: Option<u32>) -> Camera {
    let camera = Camera::measured();
    camera.state.commands.set(commands);
    camera.state.run_ticks.set(run_ticks);
    camera.state.stops_in.set(stops_in);
    camera
}

const RUNS: [DriveCommands; 3] = [
    DriveCommands { motor_a: 1, drive_b: 0 }, DriveCommands { motor_a: 0, drive_b: 1 }, DriveCommands { motor_a: 0, drive_b: 2 },
];

#[test]
fn live_view_starts_at_once_with_the_drives_stopped() {
    for motor_a in [0, 2] {
        let camera = with_open_run(DriveCommands { motor_a, drive_b: 0 }, 0, None);
        camera.send(Request13).unwrap();
        assert_eq!(camera.received(), [Request13]);
        assert_eq!((camera.state.waited.get(), camera.state.holds.get()), (0, 0));
    }
}

#[test]
fn live_view_waits_for_a_run_that_ends_within_its_limit() {
    for commands in RUNS {
        for (run_ticks, stops_in) in [(0, 1), (30, 7), (0, RUN_LIMIT), (30, 15)] {
            let camera = with_open_run(commands, run_ticks, Some(stops_in));
            camera.send(Request13).unwrap();
            assert_eq!(camera.received(), [Request13], "{commands:?}");
            assert_eq!((camera.state.waited.get(), camera.state.holds.get()), (stops_in, 1), "{commands:?}");
        }
    }
}

#[test]
fn live_view_never_starts_over_a_run_that_does_not_end() {
    for commands in RUNS {
        for (armed, left_armed) in [(None, Some(0)), (Some(32), Some(32))] {
            let camera = with_open_run(commands, 10, None);
            camera.state.armed.set(armed);
            assert_eq!(camera.send(Request13), refused(ShotRefusal::DriveRuns));
            assert!(camera.received().is_empty());
            assert_eq!(camera.state.waited.get(), RUN_LIMIT - 10);
            assert_eq!(camera.state.armed.get(), left_armed, "the watch's next tick has to switch the outputs off");
        }
    }
}

#[test]
fn a_run_left_open_by_an_earlier_shot_gets_no_second_limit() {
    let camera = with_open_run(RUNS[0], RUN_LIMIT, None);
    assert_eq!(camera.send(Request13), refused(ShotRefusal::DriveRuns));
    assert_eq!((camera.state.waited.get(), camera.state.holds.get()), (0, 1));
    assert!(camera.received().is_empty());
}

#[test]
fn no_message_that_starts_the_image_unit_passes_an_open_run() {
    for operation in [Request1a, Request1e, Request26, Request42, Request46, Request49, Request56, Request57] {
        let camera = with_open_run(RUNS[0], 0, None);
        assert_eq!(camera.send(operation), refused(ShotRefusal::DriveRuns), "{operation:?}");
        assert!(camera.received().is_empty());
    }
}

#[test]
fn stock_s_messages_during_a_movement_are_not_held() {
    let camera = Camera::measured();
    camera.send(Request49).unwrap();
    camera.state.commands.set(RUNS[0]);
    camera.send(Request4e).unwrap();
    assert_eq!(camera.received(), [Request49, Request4e]);
    assert_eq!(camera.state.waited.get(), 0);
}

#[test]
fn a_table_that_cannot_be_right_is_refused() {
    let with = |change: fn(&mut MeasuredShot)| { let mut shot = SHOT; change(&mut shot); ShotLimits::new(shot).map(|limits| limits.ticks()) };
    assert_eq!(with(|_| ()), Ok(32));
    assert_eq!(with(|shot| shot.request[FLASH_BYTE] = 1), Err(TableError::FlashFires));
    for varies in [&[(0x90, 0x94)], &[(5, 5)], &[(6, 5)], &[(0x97, 0x99)]] as [&'static [(usize, usize)]; 4] {
        let mut shot = SHOT;
        shot.varies = varies;
        assert_eq!(ShotLimits::new(shot).err(), Some(TableError::Varies), "{varies:?}");
    }
    assert_eq!(with(|shot| shot.exposure_us = 20_001), Err(TableError::LongerThanFrame));
    assert_eq!(with(|shot| shot.exposure_us = 0), Err(TableError::Time));
    assert_eq!(with(|shot| shot.movement_us = shot.exposure_us), Err(TableError::Time));
    assert_eq!(with(|shot| shot.reserve_percent = 149), Err(TableError::Time));
    assert_eq!(with(|shot| (shot.movement_us, shot.reserve_percent) = (u32::MAX, u32::MAX)), Err(TableError::Time));
    assert_eq!(with(|shot| shot.drive_us = 0), Err(TableError::Time));
    assert_eq!(with(|shot| shot.drive_us = shot.movement_us + 1), Err(TableError::Time));
    assert_eq!(with(|shot| shot.following = &[Request26; 9]), Err(TableError::Following));
    for operation in [Request18, Request49, Request4a, Request4f] {
        let mut shot = SHOT;
        shot.following = match operation { Request18 => &[Request18], Request49 => &[Request49], Request4a => &[Request4a], _ => &[Request4f] };
        assert_eq!(ShotLimits::new(shot).err(), Some(TableError::Following), "{operation:?}");
    }
}

#[test]
fn a_drive_limit_keeps_half_of_the_longest_run_in_reserve() {
    let limits = ShotLimits::new(SHOT).unwrap();
    assert_eq!([4, 5].map(|ticks| limits.allows_drive_limit(ticks)), [false, true]);
}

#[test]
fn a_refused_request_leaves_its_first_wrong_byte() {
    let camera = Camera::measured();
    let mut other = payload();
    for at in [0x21, 0x40, 0x50] { other[4 * CALLBACKS + at] ^= 1; }
    assert_eq!(camera.send_with(Request49, &other, Ok(())), Err(PeerError::Shot(ShotRefusal::Request(0x40))));
    assert_eq!(camera.state.refusal.get(), 0x5_0040);
    assert_eq!(camera.received(), []);
}

fn after(level: i16) -> Measured { Measured { level: ExposureLevel(level), flash: FlashMode::OFF, flash_blocked: false } }

/// 1/40 s is level 532.19, so 533 is the longest exposure within a frame of 25 ms.
#[test]
fn the_answer_after_a_half_press_is_what_the_send_would_find() {
    const FREE: MeasuredShot = MeasuredShot { varies: &[(0, FLASH_BYTE)], frame_us: 25_000, ..SHOT };
    let limits = ShotLimits::new(FREE).unwrap();
    for (level, answer, sent) in [(533, NextShot::Takes, Ok(())), (532, NextShot::LongerThanFrame, refused(ShotRefusal::LongerThanFrame)), (-500, NextShot::LongerThanFrame, refused(ShotRefusal::LongerThanFrame))] {
        assert_eq!(next_shot(Some(&limits), after(level)), answer, "{level}");
        let mut request = payload();
        request[24 + 0x24..24 + 0x26].copy_from_slice(&level.to_le_bytes());
        assert_eq!(Camera::new(Some(limits)).send_with(Request49, &request, Ok(())), sent, "{level}");
    }
}

#[test]
fn a_flash_that_may_fire_is_refused_unless_the_record_blocks_it() {
    let limits = ShotLimits::new(MeasuredShot { varies: &[(0, FLASH_BYTE)], ..SHOT }).unwrap();
    let raised = Measured { flash: FlashMode(1), ..after(1000) };
    assert_eq!(next_shot(Some(&limits), raised), NextShot::FlashMayFire);
    assert_eq!(next_shot(Some(&limits), Measured { flash_blocked: true, ..raised }), NextShot::Takes);
}

#[test]
fn a_table_with_one_exposure_answers_for_that_one_only() {
    let limits = ShotLimits::new(MeasuredShot { varies: &[], ..SHOT }).unwrap();
    assert_eq!(next_shot(Some(&limits), after(0x0707)), NextShot::Takes);
    assert_eq!(next_shot(Some(&limits), after(0x0708)), NextShot::OutsideTable);
    assert_eq!(next_shot(None, after(0x0707)), NextShot::NoTable);
}
