//! Every value here is made up for the test.

use core::cell::{Cell, RefCell};

use xm1_kernel::PostError;
use xm1_saclac_interface::ImgDcOperation::{self, *};

use super::{send, MeasuredShot, ShotLimits, ShotRefusal, ShotState, TableError, CALLBACKS, FLASH_BYTE, REQUEST_BYTES};
use crate::PeerError;

const SHOT: MeasuredShot = MeasuredShot {
    callbacks: [true, false, true, true, true, true],
    request: { let mut bytes = [7; REQUEST_BYTES]; bytes[FLASH_BYTE] = 0; bytes },
    varies: &[(0x20, 0x24)],
    frame_us: 20_000,
    exposure_us: 20_000,
    movement_us: 200_001,
    reserve_percent: 150,
    following: &[Request4e, Request43, Request26],
};

fn payload() -> Vec<u8> {
    let mut bytes: Vec<u8> = SHOT.callbacks.iter().flat_map(|&present| if present { [1, 0, 0, 0] } else { [0; 4] }).collect();
    bytes.extend(SHOT.request);
    bytes
}

#[derive(Default)]
struct State { armed: Cell<Option<u32>>, sent: Cell<Option<usize>> }
impl ShotState for State {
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
    assert_eq!(with(|shot| shot.reserve_percent = 99), Err(TableError::Time));
    assert_eq!(with(|shot| (shot.movement_us, shot.reserve_percent) = (u32::MAX, u32::MAX)), Err(TableError::Time));
    for operation in [Request18, Request49, Request4a, Request4f] {
        let mut shot = SHOT;
        shot.following = match operation { Request18 => &[Request18], Request49 => &[Request49], Request4a => &[Request4a], _ => &[Request4f] };
        assert_eq!(ShotLimits::new(shot).err(), Some(TableError::Following), "{operation:?}");
    }
}
