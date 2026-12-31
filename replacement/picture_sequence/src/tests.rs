use crate::{Action::{self, *}, CardError, Ending, ExposureFailure, Fault, FaultPathLimits, File, FrameEvent::{self, *}, Input, LimitError, Limits, NextName, Notice, Refusal, Request, RequestId, Sequence, ShutterWord, Tick, Ticks};

const ID: RequestId = RequestId(0x2381);
const NEXT: RequestId = RequestId(0x2382);

fn ticks(count: u32) -> Ticks { Ticks::new(count).expect("a positive time") }

fn fault_path(shutter: u32, unasked: u32) -> FaultPathLimits { FaultPathLimits { shutter: ticks(shutter), unasked: ticks(unasked), part: ticks(1500) } }

/// Made up: shutter 100, taking 200, live view 100, file 1000, free space 50, end 40.
fn limits() -> Limits { Limits::new(fault_path(100, 1291), ticks(200), ticks(100), ticks(1000), ticks(50), ticks(40)).expect("ordered limits") }

struct Camera { sequence: Sequence, now: Tick, shutter: ShutterWord, done: Vec<Action> }

impl Camera {
    fn new() -> Self { Self::starting_at(0) }
    fn starting_at(tick: u32) -> Self { Self { sequence: Sequence::new(limits()), now: Tick(tick), shutter: ShutterWord::Clear, done: Vec::new() } }
    fn pressed() -> Self { let mut camera = Self::new(); camera.press(ID, 2); camera }
    /// Up to the open file, live view running.
    fn developing() -> Self {
        let mut camera = Self::pressed();
        camera.frames(&[Accepted, ExposureSent, ExposureEnded, RawTaken(ID), SensorFree(ID)]);
        camera.give(Input::LiveViewRuns);
        camera
    }

    fn give(&mut self, input: Input) -> Vec<Action> {
        let actions: Vec<_> = self.sequence.take(input, self.now).into_iter().flat_map(|actions| actions.iter()).collect();
        self.done.extend(&actions);
        actions
    }
    fn press(&mut self, id: RequestId, exposure: u32) -> Vec<Action> { self.give(Input::Request(Request { id, exposure: ticks(exposure), next_name: NextName::Free })) }
    fn frame(&mut self, event: FrameEvent) -> Vec<Action> { self.give(Input::Frame(event)) }
    fn frames(&mut self, events: &[FrameEvent]) { events.iter().for_each(|event| { self.frame(*event); }); }

    /// Lets time pass as the task does, waking at each limit.
    fn wait(&mut self, time: u32) {
        let end = Tick(self.now.0.wrapping_add(time));
        while let Some(due) = self.sequence.deadline().filter(|due| due.left(self.now) <= end.left(self.now)) {
            self.now = due;
            self.done.extend(self.sequence.expire(due, self.shutter).into_iter().flat_map(|actions| actions.iter()));
        }
        self.now = end;
    }
    fn endings(&self) -> Vec<Ending> { self.done.iter().filter_map(|action| match action { Notify(Notice::Ended(ending)) => Some(*ending), _ => None }).collect() }
}

fn card_error() -> CardError { CardError::new(2).expect("a status other than 0") }

/// The answers in the order of stock's recorded FINE shot, with what stock's task did after each.
#[test]
fn a_jpeg_goes_through_stock_s_recorded_order() {
    let mut camera = Camera::new();
    assert_eq!(camera.press(ID, 2), [Notify(Notice::Accepted), RefreshRecord, TakePicture, HoldFlashCharge]);
    assert_eq!(camera.frame(Accepted), []);
    assert_eq!(camera.frame(ExposureSent), [Notify(Notice::ExposureSent)]);
    assert_eq!(camera.frame(ExposureEnded), []);
    assert_eq!(camera.frame(RawTaken(ID)), [CountTaken, Notify(Notice::Taken), AllowDevelopment]);
    assert_eq!(camera.frame(SensorFree(ID)), [ReleaseHalfPress]);
    assert_eq!(camera.frame(DisplayReady(ID)), [Notify(Notice::DisplayReady)]);
    assert_eq!(camera.frame(Saved(ID)), [CountStored, AskFreeSpace, Notify(Notice::FileClosed)]);
    assert_eq!(camera.give(Input::FreeSpaceRead), [ShowFreeSpace]);
    assert_eq!(camera.give(Input::LiveViewRuns), [ReleaseDisplay, Notify(Notice::DisplayReleased)]);
    assert_eq!(camera.frame(Ended(ID)), [Notify(Notice::Ended(Ending::Saved)), AllowFlashCharge]);
    assert_eq!(camera.sequence.admits(), Ok(()));
}

#[test]
fn a_card_slower_than_live_view_holds_the_end_back() {
    let mut camera = Camera::developing();
    camera.frame(Ended(ID));
    camera.wait(900);
    assert_eq!(camera.endings(), []);
    assert_eq!(camera.frame(Saved(ID)), [CountStored, AskFreeSpace, Notify(Notice::FileClosed)]);
    assert_eq!(camera.endings(), []);
    assert_eq!(camera.give(Input::FreeSpaceRead), [ShowFreeSpace, Notify(Notice::Ended(Ending::Saved)), AllowFlashCharge]);
}

#[test]
fn a_press_before_the_end_is_refused_and_leaves_the_picture_alone() {
    let mut camera = Camera::pressed();
    let busy = Err(Refusal::Busy);
    for event in [Accepted, ExposureSent, ExposureEnded, RawTaken(ID), SensorFree(ID), DisplayReady(ID), Saved(ID)] {
        assert_eq!(camera.sequence.admits(), busy);
        assert_eq!(camera.press(NEXT, 2), [Notify(Notice::Refused)]);
        camera.frame(event);
    }
    camera.give(Input::FreeSpaceRead);
    camera.give(Input::LiveViewRuns);
    camera.frame(Ended(ID));
    assert_eq!(camera.endings(), [Ending::Saved]);
    assert_eq!(camera.done.iter().filter(|action| **action == TakePicture).count(), 1);
    assert_eq!(camera.press(NEXT, 2)[0], Notify(Notice::Accepted));
}

#[test]
fn a_failed_write_ends_the_picture_and_the_next_one_may_follow() {
    let mut camera = Camera::pressed();
    camera.frames(&[Accepted, ExposureSent, ExposureEnded, RawTaken(ID), SensorFree(ID), DisplayReady(ID)]);
    assert_eq!(camera.frame(SaveFailed(ID, card_error())), [CountStored, AskFreeSpace, Notify(Notice::FileClosed)]);
    camera.give(Input::FreeSpaceRead);
    assert_eq!(camera.give(Input::LiveViewRuns), [ReleaseDisplay]);
    assert_eq!(camera.frame(Ended(ID)), [Notify(Notice::Ended(Ending::CardFailed)), AllowFlashCharge]);
    assert_eq!(camera.press(NEXT, 2)[0], Notify(Notice::Accepted));
}

#[test]
fn without_a_raw_frame_no_further_picture_is_taken() {
    let mut camera = Camera::pressed();
    camera.frames(&[Accepted, ExposureSent]);
    camera.wait(201);
    assert_eq!(camera.endings(), []);
    camera.wait(1);
    assert_eq!(camera.done.last(), Some(&Notify(Notice::Ended(Ending::GivenUp(Fault::NoRawFrame, File::NotSaved)))));
    assert_eq!(camera.frame(RawTaken(ID)), []);
    assert_eq!(camera.press(NEXT, 2), [Notify(Notice::Refused)]);
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::NoRawFrame)));
}

#[test]
fn a_reported_exposure_failure_ends_the_picture_at_once_and_only_once() {
    let mut camera = Camera::pressed();
    camera.frame(Accepted);
    let failed = Input::ExposureFailed(ExposureFailure::AfterMovement);
    assert_eq!(camera.give(failed), [Notify(Notice::Ended(Ending::GivenUp(Fault::NoRawFrame, File::NotSaved)))]);
    camera.give(failed);
    camera.wait(1000);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::NoRawFrame, File::NotSaved)]);
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::NoRawFrame)));
}

#[test]
fn an_exposure_that_never_started_allows_the_next_picture_once_live_view_runs() {
    let mut camera = Camera::pressed();
    camera.frame(Accepted);
    assert_eq!(camera.give(Input::ExposureFailed(ExposureFailure::NotStarted)), [ReleaseHalfPress]);
    assert_eq!(camera.press(NEXT, 2), [Notify(Notice::Refused)]);
    assert_eq!(camera.give(Input::LiveViewRuns), [Notify(Notice::Ended(Ending::NotTaken)), AllowFlashCharge]);
    assert_eq!(camera.press(NEXT, 2)[0], Notify(Notice::Accepted));
}

#[test]
fn an_exposure_that_never_started_still_needs_live_view_back() {
    let mut camera = Camera::pressed();
    camera.give(Input::ExposureFailed(ExposureFailure::NotStarted));
    camera.wait(100);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::LiveViewLost, File::NotSaved)]);
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::LiveViewLost)));
}

#[test]
fn not_started_is_not_believed_once_the_capture_command_is_out() {
    let mut camera = Camera::pressed();
    camera.frames(&[Accepted, ExposureSent]);
    camera.give(Input::ExposureFailed(ExposureFailure::NotStarted));
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::NoRawFrame)));
}

#[test]
fn a_picture_is_not_given_up_while_the_shutter_s_word_is_set() {
    let mut camera = Camera::pressed();
    camera.shutter = ShutterWord::Set;
    camera.wait(500);
    assert_eq!(camera.endings(), []);
    camera.shutter = ShutterWord::Clear;
    camera.wait(1);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::NoRawFrame, File::NotSaved)]);
}

#[test]
fn a_raw_frame_that_comes_late_under_a_set_word_still_becomes_a_picture() {
    let mut camera = Camera::pressed();
    camera.shutter = ShutterWord::Set;
    camera.wait(500);
    assert_eq!(camera.frame(RawTaken(ID)), [CountTaken, Notify(Notice::Taken), AllowDevelopment]);
}

#[test]
fn without_a_free_name_no_picture_is_taken_and_the_next_press_is_heard() {
    let mut camera = Camera::new();
    let request = Request { id: ID, exposure: ticks(2), next_name: NextName::NotFree };
    assert_eq!(camera.give(Input::Request(request)), [Notify(Notice::Refused)]);
    assert_eq!(camera.press(NEXT, 2)[0], Notify(Notice::Accepted));
}

#[test]
fn a_long_exposure_is_not_given_up_while_it_runs() {
    let mut camera = Camera::new();
    camera.press(ID, 3000);
    camera.wait(3199);
    assert_eq!(camera.endings(), []);
    camera.wait(1);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::NoRawFrame, File::NotSaved)]);
}

#[test]
fn a_still_processor_that_never_answers_ends_the_picture_and_refuses_the_next() {
    let mut camera = Camera::developing();
    camera.wait(999);
    assert_eq!(camera.endings(), []);
    camera.wait(1);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::FileOverdue, File::NotSaved)]);
    assert_eq!(camera.press(NEXT, 2), [Notify(Notice::Refused)]);
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::FileOverdue)));
}

#[test]
fn lost_live_view_does_not_cost_the_file() {
    let mut camera = Camera::pressed();
    camera.frames(&[Accepted, ExposureSent, ExposureEnded, RawTaken(ID), SensorFree(ID)]);
    camera.wait(500);
    assert_eq!(camera.endings(), []);
    assert_eq!(camera.frame(Saved(ID)), [CountStored, AskFreeSpace, Notify(Notice::FileClosed)]);
    assert_eq!(camera.give(Input::FreeSpaceRead), [ShowFreeSpace, Notify(Notice::Ended(Ending::GivenUp(Fault::LiveViewLost, File::Closed)))]);
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::LiveViewLost)));
}

#[test]
fn a_missing_answer_after_the_file_ends_the_picture_too() {
    let mut camera = Camera::developing();
    camera.frame(Saved(ID));
    camera.wait(50);
    assert_eq!((camera.endings(), camera.sequence.admits()), (vec![Ending::GivenUp(Fault::FreeSpaceOverdue, File::Closed)], Err(Refusal::Fault(Fault::FreeSpaceOverdue))));

    let mut camera = Camera::developing();
    camera.frame(Saved(ID));
    camera.give(Input::FreeSpaceRead);
    camera.wait(40);
    assert_eq!((camera.endings(), camera.sequence.admits()), (vec![Ending::GivenUp(Fault::EndOverdue, File::Closed)], Err(Refusal::Fault(Fault::EndOverdue))));
}

#[test]
fn a_fault_after_a_failed_write_does_not_claim_a_saved_picture() {
    for (answers, fault) in [(&[][..], Fault::FreeSpaceOverdue), (&[Input::FreeSpaceRead][..], Fault::EndOverdue)] {
        let mut camera = Camera::developing();
        camera.frame(SaveFailed(ID, card_error()));
        for answer in answers { camera.give(*answer); }
        camera.wait(100);
        assert_eq!(camera.endings(), [Ending::GivenUp(fault, File::NotSaved)]);
    }
}

#[test]
fn a_sensor_free_before_the_raw_frame_releases_the_press_with_it() {
    let mut camera = Camera::pressed();
    camera.frames(&[Accepted, SensorFree(ID)]);
    assert!(!camera.done.contains(&ReleaseHalfPress));
    assert_eq!(camera.frame(RawTaken(ID)), [CountTaken, Notify(Notice::Taken), AllowDevelopment, ReleaseHalfPress]);
}

#[test]
fn answers_about_another_picture_or_given_twice_change_nothing() {
    let mut camera = Camera::developing();
    for event in [Saved(NEXT), SaveFailed(NEXT, card_error()), Ended(NEXT), RawTaken(ID), SensorFree(ID)] { assert_eq!(camera.frame(event), []); }
    assert_eq!(camera.give(Input::LiveViewRuns), []);
    assert_eq!(camera.give(Input::FreeSpaceRead), []);
    assert_eq!(camera.sequence.strays(), 7);
    camera.frame(Saved(ID));
    assert_eq!(camera.frame(SaveFailed(ID, card_error())), []);
    camera.give(Input::FreeSpaceRead);
    camera.frame(Ended(ID));
    assert_eq!(camera.endings(), [Ending::Saved]);
}

#[test]
fn stock_s_own_end_frees_the_sequence_in_every_state() {
    let events = [Accepted, ExposureSent, ExposureEnded, RawTaken(ID), SensorFree(ID), DisplayReady(ID), Saved(ID)];
    for reached in 0..=events.len() {
        let mut camera = Camera::pressed();
        camera.frames(&events[..reached]);
        camera.give(Input::EndedByStock(NEXT));
        assert_eq!(camera.sequence.admits(), Err(Refusal::Busy));
        camera.give(Input::EndedByStock(ID));
        camera.wait(5000);
        assert_eq!((camera.endings(), camera.sequence.admits(), camera.sequence.overruled()), (vec![], Ok(()), 1));
    }
}

#[test]
fn stock_s_end_after_the_own_one_changes_nothing() {
    let mut camera = Camera::developing();
    camera.frame(Saved(ID));
    camera.give(Input::FreeSpaceRead);
    camera.frame(Ended(ID));
    camera.give(Input::EndedByStock(ID));
    assert_eq!((camera.endings(), camera.sequence.admits(), camera.sequence.overruled()), (vec![Ending::Saved], Ok(()), 0));

    let mut camera = Camera::pressed();
    camera.wait(202);
    camera.give(Input::EndedByStock(ID));
    assert_eq!(camera.sequence.admits(), Err(Refusal::Fault(Fault::NoRawFrame)));
}

#[test]
fn limits_hold_across_the_tick_s_wrap() {
    let mut camera = Camera::starting_at(u32::MAX - 50);
    camera.press(ID, 2);
    camera.wait(201);
    assert_eq!(camera.endings(), []);
    camera.wait(1);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::NoRawFrame, File::NotSaved)]);
}

#[test]
fn a_picture_is_not_given_up_before_the_fault_path_has_acted() {
    let with_taking = |taking| Limits::new(fault_path(100, 1000), ticks(taking), ticks(1), ticks(1), ticks(1), ticks(1)).map(|_| ());
    assert_eq!(with_taking(100), Err(LimitError::TakingNotBeyondShutter));
    assert_eq!(with_taking(101), Ok(()));
}

#[test]
fn limits_that_outlast_the_fault_path_s_wait_at_a_switch_off_are_refused() {
    let with = |live_view, file, unasked| Limits::new(fault_path(100, unasked), ticks(200), ticks(live_view), ticks(file), ticks(50), ticks(40)).map(|_| ());
    let too_long = Err(LimitError::PictureOutlastsSwitchOff);
    assert_eq!((with(100, 1000, 1290), with(100, 1000, 1291)), (too_long, Ok(())));
    assert_eq!((with(600, 1000, 1440), with(600, 1000, 1441)), (too_long, Ok(())));
}

#[test]
fn the_slowest_picture_ends_within_the_time_the_limits_allow() {
    let mut camera = Camera::pressed();
    camera.wait(201);
    camera.frames(&[RawTaken(ID), SensorFree(ID)]);
    camera.give(Input::LiveViewRuns);
    camera.wait(999);
    camera.frame(Saved(ID));
    camera.wait(49);
    camera.give(Input::FreeSpaceRead);
    camera.wait(39);
    assert_eq!(camera.endings(), []);
    camera.wait(1);
    assert_eq!(camera.endings(), [Ending::GivenUp(Fault::EndOverdue, File::Closed)]);
}

/// Without an end for every accepted picture the switch-off waits for good.
#[test]
fn every_accepted_picture_ends_once_whatever_comes() {
    let mut random = 0x2545_f491u32;
    let mut next = |below: u32| { random ^= random << 13; random ^= random >> 17; random ^= random << 5; random % below };
    for _ in 0..20_000 {
        let mut camera = Camera::pressed();
        for _ in 0..next(24) {
            match next(15) {
                0 => { camera.frame(Accepted); }
                1 => { camera.frame(ExposureSent); }
                2 => { camera.frame(ExposureEnded); }
                3 | 4 => { camera.frame(RawTaken(ID)); }
                5 => { camera.frame(SensorFree(ID)); }
                6 => { camera.frame(DisplayReady(ID)); }
                7 => { camera.frame(Saved(ID)); }
                8 => { camera.frame(SaveFailed(ID, card_error())); }
                9 => { camera.frame(Ended(ID)); }
                10 => { camera.give(Input::LiveViewRuns); }
                11 => { camera.give(Input::FreeSpaceRead); }
                12 => { camera.give(Input::ExposureFailed(ExposureFailure::NotStarted)); }
                13 => { camera.give(Input::ExposureFailed(ExposureFailure::AfterMovement)); }
                _ => camera.wait(next(150)),
            }
        }
        camera.wait(5000);
        assert_eq!(camera.endings().len(), 1, "{:?}", camera.done);
        for once in [TakePicture, ReleaseHalfPress, AskFreeSpace, ReleaseDisplay, AllowDevelopment] {
            assert!(camera.done.iter().filter(|action| **action == once).count() <= 1, "{once:?} in {:?}", camera.done);
        }
    }
}
