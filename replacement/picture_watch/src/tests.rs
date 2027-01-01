use xm1_picture_sequence::{Action, Ending, FaultPathLimits, Input, Limits, Mode, NextName, Notice as SequenceNotice, Request, RequestId, Sequence, ShutterWord, Tick, Ticks, PICTURES};

use crate::{ClosingLimits, ClosingOutlastsFaultPath, Devices, Machine, Meaning, Message, NextShot, Notice, Order::{self, *}, Press, Restart, Route, Task, Verdict, Wait, Watch, WatchLimits};

/// What stock's recording task received and told the interface in emulated shots, without its two notices about the live record.
const RECORDINGS: [&str; 4] = [
    include_str!("../recordings/fine.txt"),
    include_str!("../recordings/fine-raw.txt"),
    include_str!("../recordings/card-pulled.txt"),
    include_str!("../recordings/switched-off-while-saving.txt"),
];
const PICTURE: RequestId = RequestId(0x2381);
const NEXT: RequestId = RequestId(0x2382);
const STOP: RequestId = RequestId(0x2041);

#[derive(Debug)]
enum Line { Message { code: u16, payload: Vec<u32> }, Notice { code: u16, number: RequestId } }

fn lines(recording: &str) -> impl Iterator<Item = Line> + '_ {
    recording.lines().map(|line| {
        let mut words = line.split(' ');
        let kind = words.next().expect("a kind");
        let mut numbers = words.map(|word| u32::from_str_radix(word, 16).expect("a hexadecimal word"));
        let code = numbers.next().expect("a code") as u16;
        match kind {
            "message" => Line::Message { code, payload: numbers.collect() },
            "notice" => Line::Notice { code, number: RequestId(numbers.next().expect("a number")) },
            other => panic!("unknown line {other}"),
        }
    })
}

fn ticks(count: u32) -> Ticks { Ticks::new(count).expect("a positive time") }

const FAULT_PATH: FaultPathLimits = FaultPathLimits { shutter: Ticks::new(100).unwrap(), unasked: Ticks::new(6000).unwrap(), part: Ticks::new(1500).unwrap() };

fn closing(lens: Ticks) -> Result<ClosingLimits, ClosingOutlastsFaultPath> { ClosingLimits::new(FAULT_PATH, ticks(30), ticks(50), lens, ticks(10), ticks(20)) }

/// Made up: taking 200, live view 100, file 1000, free space 50, end 40.
fn limits() -> WatchLimits {
    let picture = Limits::new(FAULT_PATH, ticks(200), ticks(100), ticks(1000), ticks(50), ticks(40));
    WatchLimits { picture: picture.expect("ordered limits"), closing: closing(ticks(60)).expect("a short closing"), half_press: ticks(60) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent { Notice(Notice, RequestId), To(Order), PowerPart }
use Sent::{PowerPart, To};

struct Recording { now: Tick, mode: Mode, devices: Devices, next_name: NextName, next_shot: NextShot, switching_off: bool, half_press_measures: bool, shutter: ShutterWord, takes_series: bool, single_picture: u16, lens_moves: bool, sent: Vec<Sent>, restart: Option<Restart>, busy: bool, unsaved: u32, saved: u32, ends_told: u32 }

impl Task for Recording {
    fn now(&mut self) -> Tick { self.now }
    fn next_name(&mut self) -> NextName { self.next_name }
    fn next_shot(&mut self) -> NextShot { self.next_shot }
    fn switching_off(&mut self) -> bool { self.switching_off }
    fn half_press_measures(&mut self) -> bool { self.half_press_measures }
    fn devices(&mut self) -> Devices { self.devices }
    fn mode(&mut self) -> Mode { self.mode }
    fn shutter(&mut self) -> ShutterWord { self.shutter }
    fn takes_series(&mut self) -> bool { self.takes_series }
    fn state(&mut self, machine: Machine) -> u16 {
        match machine { Machine::SinglePicture => self.single_picture, Machine::HalfPress => 9, Machine::Release => 0, Machine::Focus => 7 }
    }
    fn notify(&mut self, notice: Notice, number: RequestId) { self.sent.push(Sent::Notice(notice, number)); }
    fn lens_moves(&mut self) -> bool { self.lens_moves }
    fn order(&mut self, order: Order) { self.sent.push(To(order)); }
    fn answer_power_part(&mut self) { self.sent.push(PowerPart); }
    fn ask_for_restart(&mut self, restart: Restart) { self.restart = Some(restart); }
    fn show_busy(&mut self, busy: bool) { self.busy = busy; }
    fn show_unsaved(&mut self, pictures: u32) { self.unsaved = pictures; }
    fn count_saved(&mut self) { self.saved += 1; }
    fn tell_fault_path_of_an_end(&mut self) { self.ends_told += 1; }
}

struct Camera { watch: Watch, task: Recording }

impl Camera {
    fn new() -> Self {
        let task = Recording { now: Tick(1000), mode: Mode::Followed, devices: Devices::Ready, next_name: NextName::Free, next_shot: NextShot::Taken, switching_off: false, half_press_measures: true, shutter: ShutterWord::Clear, takes_series: true, single_picture: 0, lens_moves: false, sent: vec![], restart: None, busy: false, unsaved: 0, saved: 0, ends_told: 0 };
        Self { watch: Watch::new(limits()), task }
    }
    fn receive(&mut self, code: u16, payload: &[u32]) -> Verdict {
        self.watch.before_wait(ticks(2), &mut self.task);
        let verdict = self.watch.message(Message { code, payload }, &mut self.task);
        self.watch.before_wait(ticks(2), &mut self.task);
        verdict
    }
    fn press(&mut self, id: RequestId) -> Verdict { self.receive(0x206, &[0x87, 0, 0, 0, 0, 0, id.0]) }
    fn half_press(&mut self) -> Verdict { self.receive(0x204, &[0x9f, 0, 0, 0x22c1]) }
    fn release(&mut self) -> Verdict { self.receive(0x205, &[0x2301, 0, 0]) }
    fn stop(&mut self) -> Verdict { self.receive(0x201, &[0xe6, 0x81, 0, 0x81, STOP.0]) }
    fn power_part(&mut self) -> Verdict { self.receive(0x13e7, &[1, 0, 0]) }
    fn stock_notices(&mut self, notice: Notice, number: RequestId) -> bool { self.watch.notice(notice as u16, number, &mut self.task) }

    /// Lets time pass as the loop does, each receive running into its timeout.
    fn wait(&mut self, time: u32) {
        let mut left = time;
        loop {
            match self.watch.before_wait(ticks(2), &mut self.task) {
                Wait::For(first) if first > 0 && first <= left => { left -= first; self.task.now.0 += first; }
                _ => { self.task.now.0 += left; break; }
            }
        }
        self.watch.before_wait(ticks(2), &mut self.task);
    }
    fn sent(&mut self) -> Vec<Sent> { std::mem::take(&mut self.task.sent) }

    fn without_raw_frame() -> Self {
        let mut camera = Self::new();
        camera.press(PICTURE);
        camera.task.single_picture = 2;
        camera.wait(500);
        assert_eq!(camera.sent(), [Sent::Notice(Notice::Failed, PICTURE)]);
        camera
    }
    /// The raw frame is there and live view runs, but the file does not close.
    fn without_file() -> Self {
        let mut camera = Self::new();
        camera.press(PICTURE);
        camera.task.single_picture = 2;
        for (code, payload) in [(0x1354, vec![0, 0, 0, 0, 0, PICTURE.0]), (0x135d, vec![PICTURE.0]), (0x13a4, vec![])] { camera.receive(code, &payload); }
        camera.wait(2000);
        assert_eq!(camera.sent(), [Sent::Notice(Notice::Failed, PICTURE)]);
        camera
    }
}

fn stock_codes(notice: SequenceNotice) -> &'static [u16] {
    match notice {
        SequenceNotice::Accepted => &[0x837],
        SequenceNotice::Refused => &[0x838],
        SequenceNotice::ExposureSent => &[0x839],
        SequenceNotice::Taken => &[0x83b],
        SequenceNotice::DisplayReady => &[0x847],
        SequenceNotice::FileClosed => &[0x848],
        SequenceNotice::DisplayReleased => &[0x83d, 0x83c],
        SequenceNotice::Ended(Ending::Saved) => &[0x816],
        SequenceNotice::Ended(_) => &[0x906],
    }
}

#[test]
fn the_sequence_gives_stock_s_notices_in_stock_s_order() {
    for recording in RECORDINGS {
        let mut sequence = Sequence::new(limits().picture);
        let (mut ours, mut stocks) = (vec![], vec![]);
        for line in lines(recording) {
            match line {
                Line::Notice { code, number: PICTURE } => stocks.push(code),
                Line::Notice { .. } => {}
                Line::Message { code, payload } => {
                    let input = match (Message { code, payload: &payload }).meaning() {
                        Meaning::Pressed(Press::Single, id) => Input::Request(Request { id, exposure: ticks(2), next_name: NextName::Free }),
                        Meaning::Picture(input) => input,
                        _ => continue,
                    };
                    let actions = sequence.take(input, Tick(0)).into_iter().flat_map(|actions| actions.iter());
                    ours.extend(actions.filter_map(|action| match action { Action::Notify(notice) => Some(stock_codes(notice)), _ => None }).flatten().copied());
                }
            }
        }
        assert_eq!(ours, stocks);
        assert_eq!((sequence.admits(), sequence.strays()), (Ok(()), 0));
    }
}

#[test]
fn a_sound_picture_and_a_sound_stop_are_left_to_stock() {
    for recording in RECORDINGS {
        let mut camera = Camera::new();
        for line in lines(recording) {
            match line {
                Line::Notice { code, number } => assert!(camera.watch.notice(code, number, &mut camera.task), "{code:x} kept"),
                Line::Message { code, payload } => {
                    assert_eq!(camera.receive(code, &payload), Verdict::ToStock, "{code:x}");
                    if code == 0x206 && payload[0] == 0x87 { camera.task.single_picture = 2; }
                    if code == 0x9334 { camera.task.single_picture = 0; }
                }
            }
        }
        camera.wait(5000);
        assert_eq!(camera.sent(), []);
        assert_eq!((camera.watch.sequence().admits(), camera.watch.sequence().overruled(), camera.watch.counts().unrecorded_presses), (Ok(()), 0, 0));
        let done = lines(recording).filter(|line| matches!(line, Line::Notice { code: 0x816, number: PICTURE })).count();
        assert_eq!(camera.task.saved as usize, done);
    }
}

#[test]
fn after_a_fault_nothing_reaches_stock_and_no_press_is_taken() {
    for mut camera in [Camera::without_raw_frame(), Camera::without_file()] {
        for late in [0x1378, 0x137e, 0x13a4] { assert_eq!(camera.receive(late, &[2]), Verdict::Kept); }
        assert_eq!((camera.half_press(), camera.press(NEXT), camera.release()), (Verdict::Kept, Verdict::Kept, Verdict::Kept));
        assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, RequestId(0x22c1)), Sent::Notice(Notice::Refused, NEXT), Sent::Notice(Notice::Accepted, RequestId(0x2301)), Sent::Notice(Notice::Done, RequestId(0x2301))]);
        assert!(camera.watch.keeps_all());
        assert_eq!((camera.stop(), camera.power_part()), (Verdict::Kept, Verdict::Kept));
    }
}

#[test]
fn the_interface_sees_a_picture_as_busy_until_it_has_ended_or_is_given_up() {
    let mut camera = Camera::new();
    camera.half_press();
    assert!(!camera.task.busy);
    camera.press(PICTURE);
    camera.task.single_picture = 2;
    camera.wait(1);
    assert!(camera.task.busy);
    for (code, payload) in [(0x1354, vec![0, 0, 0, 0, 0, PICTURE.0]), (0x135d, vec![PICTURE.0]), (0x13a4, vec![])] { camera.receive(code, &payload); }
    assert!(!camera.task.busy);
    assert!(camera.stock_notices(Notice::Done, PICTURE));
    camera.wait(1);
    assert!(!camera.task.busy);
    let lost = Camera::without_file();
    assert_eq!((lost.task.busy, lost.task.saved), (false, 0));
}

#[test]
fn the_interface_sees_how_many_pictures_are_not_on_the_card() {
    let mut camera = pressed_through();
    assert_eq!(camera.task.unsaved, 1);
    camera.stock_notices(Notice::Done, HALF);
    handed_on(&mut camera);
    up_to_live_view(&mut camera, PICTURE);
    assert_eq!((camera.task.busy, camera.task.unsaved), (false, 1));
    up_to_live_view(&mut camera, NEXT);
    assert_eq!(camera.task.unsaved, 2);
    for code in [0x136a, 0x9334] { camera.receive(code, &[PICTURE.0]); }
    assert_eq!(camera.task.unsaved, 1);
    camera.wait(100_000);
    assert_eq!((camera.task.restart.is_some(), camera.task.unsaved), (true, 0));
}

#[test]
fn a_press_in_a_mode_left_out_is_refused_and_the_next_mode_s_is_taken() {
    let mut camera = Camera::new();
    for (number, shake_reduction) in [(25, false), (26, false), (29, false), (30, false), (31, false), (32, false), (1, true)] {
        camera.task.mode = Mode::of_next_picture(number, shake_reduction);
        assert_eq!((camera.half_press(), camera.press(PICTURE)), (Verdict::ToStock, Verdict::Kept));
        assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
    }
    for number in [0, 1, 24, 27, 33, 36, 44] {
        camera.task.mode = Mode::of_next_picture(number, false);
        assert_eq!(camera.press(PICTURE), Verdict::ToStock);
        camera.release();
    }
}

#[test]
fn a_mode_that_shows_only_after_the_press_ends_it_as_a_fault_and_the_camera_still_switches_off() {
    let mut camera = Camera::new();
    assert_eq!(camera.press(PICTURE), Verdict::ToStock);
    camera.watch.found_unfollowed_mode();
    camera.wait(1);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Failed, PICTURE)]);
    assert_eq!((camera.task.restart, camera.watch.counts().unfollowed_modes), (Some(Restart::PictureLost), 1));
    assert_eq!((camera.press(NEXT), camera.stop()), (Verdict::Kept, Verdict::Kept));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, NEXT), ACCEPTED, To(StopLiveView)]);
}

#[test]
fn a_full_press_is_refused_as_long_as_the_shutter_s_word_is_set() {
    let mut camera = Camera::new();
    camera.task.shutter = ShutterWord::Set;
    assert_eq!((camera.half_press(), camera.press(PICTURE)), (Verdict::ToStock, Verdict::Kept));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
    camera.task.shutter = ShutterWord::Clear;
    assert_eq!(camera.press(NEXT), Verdict::ToStock);
}

#[test]
fn a_press_of_another_drive_is_refused_while_a_picture_is_under_way() {
    let mut camera = Camera::new();
    camera.press(PICTURE);
    camera.task.single_picture = 2;
    camera.wait(1);
    for (code, key) in [(0x207, 0x87), (0x206, 0x9a)] {
        assert_eq!(camera.receive(code, &[key, 0, 0, 0, 0, 0, NEXT.0]), Verdict::Kept);
        assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, NEXT)]);
    }
}

/// A picture from the press until live view runs again, its file still open.
fn up_to_live_view(camera: &mut Camera, id: RequestId) {
    assert_eq!(camera.press(id), Verdict::ToStock);
    camera.task.single_picture = 2;
    camera.wait(1);
    for (code, payload) in [(0x1354, vec![0, 0, 0, 0, 0, id.0]), (0x135d, vec![id.0]), (0x13a4, vec![])] { assert_eq!(camera.receive(code, &payload), Verdict::ToStock); }
    camera.task.single_picture = 11;
}

#[test]
fn a_press_while_the_file_is_open_is_taken_and_both_pictures_are_saved() {
    for state in [11, 12, 15] {
        let mut camera = Camera::new();
        up_to_live_view(&mut camera, PICTURE);
        assert!(!camera.task.busy);
        camera.task.single_picture = state;
        assert_eq!(camera.press(NEXT), Verdict::ToStock);
        camera.task.single_picture = 2;
        camera.wait(1);
        assert!(camera.task.busy);
        for (code, payload) in [(0x136a, PICTURE.0), (0x9334, PICTURE.0)] { assert_eq!(camera.receive(code, &[payload]), Verdict::ToStock); }
        assert_eq!(camera.task.saved, 1);
        for (code, payload) in [(0x1354, vec![0, 0, 0, 0, 0, NEXT.0]), (0x135d, vec![NEXT.0]), (0x13a4, vec![]), (0x136a, vec![NEXT.0]), (0xac27, vec![0, u32::MAX]), (0x9334, vec![NEXT.0])] { camera.receive(code, &payload); }
        camera.wait(5000);
        assert_eq!((camera.task.saved, camera.sent(), camera.task.busy), (2, vec![], false));
    }
}

#[test]
fn a_press_is_refused_when_nothing_can_take_the_picture_in() {
    let mut camera = Camera::new();
    for index in 0..PICTURES as u32 { up_to_live_view(&mut camera, RequestId(PICTURE.0 + index)); }
    let further = RequestId(PICTURE.0 + PICTURES as u32);
    camera.wait(1);
    assert!(camera.task.busy);
    assert_eq!((camera.press(further), camera.release()), (Verdict::Kept, Verdict::ToStock));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, further)]);
    for code in [0x136a, 0x9334] { camera.receive(code, &[PICTURE.0]); }
    assert!(!camera.task.busy);
    camera.task.single_picture = 17;
    assert_eq!(camera.press(further), Verdict::Kept);
    camera.task.single_picture = 11;
    assert_eq!(camera.press(further), Verdict::ToStock);
}

#[test]
fn a_burst_or_bracket_is_refused_where_this_unit_does_not_take_them() {
    for takes_series in [true, false] {
        let mut camera = Camera::new();
        camera.task.takes_series = takes_series;
        assert_eq!(camera.receive(0x207, &[0x87, 0, 0, 0, 0, 0, NEXT.0]), if takes_series { Verdict::ToStock } else { Verdict::Kept });
        assert_eq!(camera.press(PICTURE), Verdict::ToStock);
    }
}

#[test]
fn the_fault_path_hears_of_every_end_and_of_no_lost_picture() {
    let mut camera = Camera::new();
    for id in [PICTURE, NEXT] { up_to_live_view(&mut camera, id); }
    camera.receive(0x136c, &[2, PICTURE.0, 0]);
    assert_eq!(camera.task.ends_told, 0);
    camera.receive(0x9334, &[PICTURE.0]);
    assert_eq!((camera.task.ends_told, camera.task.saved), (1, 0));
    camera.wait(5000);
    assert_eq!((camera.task.ends_told, camera.sent()), (1, vec![Sent::Notice(Notice::Failed, NEXT)]));
}

const HALF: RequestId = RequestId(0x22c1);

/// The interface's messages that the loop hands on after one receive.
fn handed_on(camera: &mut Camera) -> Vec<(u16, Verdict)> {
    camera.wait(0);
    std::iter::from_fn(|| {
        let kept = camera.watch.next_kept(camera.task.now)?;
        Some((kept.code, camera.watch.message(Message { code: kept.code, payload: kept.payload() }, &mut camera.task)))
    }).collect()
}

fn pressed_through() -> Camera {
    let mut camera = Camera::new();
    camera.half_press();
    camera.stock_notices(Notice::Accepted, HALF);
    assert_eq!((camera.press(PICTURE), camera.release()), (Verdict::Kept, Verdict::Kept));
    camera
}

#[test]
fn a_press_through_waits_for_the_half_press_and_goes_on_before_the_release() {
    let mut camera = pressed_through();
    camera.wait(59);
    assert_eq!((handed_on(&mut camera), camera.sent()), (vec![], vec![]));
    assert_eq!(camera.receive(0x13a2, &[0]), Verdict::ToStock);
    camera.stock_notices(Notice::Done, HALF);
    assert_eq!(handed_on(&mut camera), [(0x206, Verdict::ToStock), (0x205, Verdict::ToStock)]);
    assert_eq!(camera.half_press(), Verdict::ToStock);
}

#[test]
fn a_half_press_that_never_ends_costs_the_picture_but_not_the_next_one() {
    let mut camera = pressed_through();
    camera.wait(60);
    assert_eq!(handed_on(&mut camera), [(0x206, Verdict::Kept), (0x205, Verdict::ToStock)]);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
    camera.stock_notices(Notice::Done, HALF);
    assert_eq!(camera.press(NEXT), Verdict::ToStock);
}

#[test]
fn after_the_switch_went_to_off_only_a_press_from_before_it_is_taken() {
    let mut camera = pressed_through();
    camera.task.switching_off = true;
    camera.stock_notices(Notice::Done, HALF);
    assert_eq!(handed_on(&mut camera), [(0x206, Verdict::ToStock), (0x205, Verdict::ToStock)]);
    assert_eq!((camera.press(NEXT), camera.sent()), (Verdict::Kept, vec![Sent::Notice(Notice::Refused, NEXT)]));
}

#[test]
fn more_requests_than_can_be_held_go_on_in_their_order_without_the_picture() {
    let mut camera = pressed_through();
    for number in [0x2302, 0x2303] { camera.receive(0x205, &[number, 0, 0]); }
    assert_eq!(handed_on(&mut camera), [(0x206, Verdict::Kept), (0x205, Verdict::ToStock), (0x205, Verdict::ToStock), (0x205, Verdict::ToStock)]);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
}

#[test]
fn a_second_press_behind_an_overdue_one_keeps_its_place_before_its_release() {
    let mut camera = pressed_through();
    camera.press(NEXT);
    camera.receive(0x205, &[0x2302, 0, 0]);
    let codes = handed_on(&mut camera).iter().map(|(code, _)| *code).collect::<Vec<_>>();
    assert_eq!(codes, [0x206, 0x205, 0x206, 0x205]);
}

#[test]
fn a_picture_lost_while_a_press_is_held_answers_the_press_and_lets_the_task_rest() {
    let mut camera = Camera::new();
    up_to_live_view(&mut camera, PICTURE);
    let mut same = Camera::new();
    up_to_live_view(&mut same, PICTURE);
    let lost_in = 1 + (0..10_000).find(|_| { same.wait(1); same.task.restart.is_some() }).expect("the file's limit");
    camera.wait(lost_in - 10);
    camera.half_press();
    camera.stock_notices(Notice::Accepted, HALF);
    camera.press(NEXT);
    camera.release();
    camera.wait(10);
    assert!(camera.task.restart.is_some());
    assert_eq!(handed_on(&mut camera).iter().map(|(_, verdict)| *verdict).collect::<Vec<_>>(), [Verdict::Kept; 2]);
    let release = RequestId(0x2301);
    assert_eq!(camera.sent(), [(Notice::Failed, PICTURE), (Notice::Done, HALF), (Notice::Refused, NEXT), (Notice::Accepted, release), (Notice::Done, release)].map(|(notice, id)| Sent::Notice(notice, id)));
    assert_eq!(camera.task.unsaved, 0);
    camera.task.now.0 += 1000;
    camera.watch.before_wait(ticks(2), &mut camera.task);
    assert_ne!(camera.watch.before_wait(ticks(2), &mut camera.task), Wait::For(0));
}

#[test]
fn the_fault_path_hears_of_a_picture_that_stock_ends_first() {
    let mut camera = Camera::new();
    up_to_live_view(&mut camera, PICTURE);
    let told = camera.task.ends_told;
    camera.stock_notices(Notice::Done, PICTURE);
    assert_eq!(camera.task.ends_told, told + 1);
}

#[test]
fn a_shot_that_root_does_not_take_is_refused_and_the_next_one_is_taken() {
    let mut camera = Camera::new();
    camera.task.next_shot = NextShot::NotTaken;
    assert_eq!((camera.half_press(), camera.press(PICTURE), camera.release()), (Verdict::ToStock, Verdict::Kept, Verdict::ToStock));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
    camera.task.next_shot = NextShot::Taken;
    assert_eq!(camera.press(NEXT), Verdict::ToStock);
}

#[test]
fn beside_stock_s_root_a_press_through_goes_on_at_once() {
    let mut camera = Camera::new();
    camera.task.half_press_measures = false;
    camera.half_press();
    camera.stock_notices(Notice::Accepted, HALF);
    assert_eq!(camera.press(PICTURE), Verdict::ToStock);
}

/// The interface waits for the end of each picture it was promised.
#[test]
fn pictures_lost_together_each_get_their_end_and_the_switch_still_works() {
    let mut camera = Camera::new();
    for id in [PICTURE, NEXT] {
        up_to_live_view(&mut camera, id);
        camera.stock_notices(Notice::Accepted, id);
    }
    camera.wait(2000);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Failed, PICTURE), Sent::Notice(Notice::Failed, NEXT)]);
    assert_eq!((camera.task.restart, camera.stop()), (Some(Restart::PictureLost), Verdict::Kept));
}

#[test]
fn a_shutter_fault_is_told_only_after_the_picture_before_it_is_saved() {
    let mut camera = Camera::new();
    up_to_live_view(&mut camera, PICTURE);
    camera.press(NEXT);
    camera.task.single_picture = 2;
    camera.wait(400);
    assert_eq!((camera.sent(), camera.task.restart), (vec![], None));
    camera.receive(0x136a, &[PICTURE.0]);
    camera.receive(0x9334, &[PICTURE.0]);
    assert_eq!((camera.sent(), camera.task.saved, camera.task.restart), (vec![Sent::Notice(Notice::Failed, NEXT)], 1, Some(Restart::ShutterFailed)));
}

const ACCEPTED: Sent = Sent::Notice(Notice::Accepted, STOP);
const STOPPED: Sent = Sent::Notice(Notice::Done, STOP);

#[test]
fn with_the_shutter_at_rest_live_view_the_lens_and_its_link_end_in_this_order() {
    let mut camera = Camera::without_file();
    camera.stop();
    assert_eq!(camera.sent(), [ACCEPTED, To(StopLiveView)]);
    camera.receive(0x139d, &[0; 5]);
    assert_eq!(camera.sent(), [STOPPED]);
    camera.power_part();
    assert_eq!(camera.sent(), [To(EndLens(Route::SensorTask))]);
    camera.receive(0x139a, &[]);
    assert_eq!(camera.sent(), [To(EndLensControl(Route::SensorTask))]);
    camera.receive(0x1395, &[]);
    assert_eq!(camera.sent(), [To(CloseLensLink)]);
    camera.receive(0x13ea, &[]);
    assert_eq!(camera.sent(), [PowerPart]);
    camera.power_part();
    camera.wait(1000);
    assert_eq!(camera.sent(), [PowerPart]);
}

#[test]
fn without_a_raw_frame_the_lens_ends_without_task_43() {
    let mut camera = Camera::without_raw_frame();
    camera.stop();
    assert_eq!(camera.sent(), [ACCEPTED, STOPPED]);
    camera.power_part();
    assert_eq!(camera.sent(), [To(EndLens(Route::Direct))]);
    camera.receive(0x139a, &[]);
    assert_eq!(camera.sent(), [To(EndLensControl(Route::Direct)), To(CloseLensLink)]);
}

#[test]
fn parts_that_do_not_answer_hold_the_switch_off_no_longer_than_their_limits() {
    let mut camera = Camera::without_file();
    camera.stop();
    camera.wait(29);
    assert_eq!(camera.sent(), [ACCEPTED, To(StopLiveView)]);
    camera.wait(1);
    assert_eq!(camera.sent(), [STOPPED]);
    camera.power_part();
    camera.wait(59);
    assert_eq!(camera.sent(), [To(EndLens(Route::Direct))]);
    camera.wait(20);
    assert_eq!(camera.sent(), [To(CloseLensLink)]);
    camera.wait(1);
    assert_eq!(camera.sent(), [PowerPart]);
}

#[test]
fn lens_control_that_does_not_answer_task_43_costs_its_limit() {
    let mut camera = Camera::without_file();
    camera.power_part();
    camera.receive(0x139d, &[0; 5]);
    camera.receive(0x139a, &[]);
    assert_eq!(camera.sent(), [To(StopLiveView), To(EndLens(Route::SensorTask)), To(EndLensControl(Route::SensorTask))]);
    camera.wait(9);
    assert_eq!(camera.sent(), []);
    camera.wait(1);
    assert_eq!(camera.sent(), [To(CloseLensLink)]);
}

#[test]
fn a_closing_that_reaches_the_fault_path_s_limit_is_refused() {
    assert!(closing(ticks(1389)).is_ok());
    assert_eq!(closing(ticks(1390)).err(), Some(ClosingOutlastsFaultPath));
}

#[test]
fn the_lens_gets_its_end_when_it_has_come_to_rest() {
    let mut camera = Camera::without_raw_frame();
    camera.task.lens_moves = true;
    camera.power_part();
    camera.wait(40);
    assert_eq!(camera.sent(), []);
    camera.task.lens_moves = false;
    camera.wait(1);
    assert_eq!(camera.sent(), [To(EndLens(Route::Direct))]);
}

#[test]
fn a_lens_that_does_not_come_to_rest_gets_no_end_and_only_its_link_closes() {
    let mut camera = Camera::without_raw_frame();
    camera.task.lens_moves = true;
    camera.power_part();
    camera.wait(49);
    assert_eq!(camera.sent(), []);
    camera.wait(1);
    assert_eq!(camera.sent(), [To(CloseLensLink)]);
}

#[test]
fn a_switch_off_that_does_not_ask_the_interface_still_stops_live_view_first() {
    let mut camera = Camera::without_file();
    camera.power_part();
    assert_eq!(camera.sent(), [To(StopLiveView)]);
    camera.receive(0x139d, &[0; 5]);
    assert_eq!(camera.sent(), [To(EndLens(Route::SensorTask))]);
}

#[test]
fn a_request_that_stock_had_accepted_ends_with_the_picture() {
    const OTHER: RequestId = RequestId(0x23c1);
    const ENDED: RequestId = RequestId(0x22c1);
    let mut camera = Camera::new();
    for number in [ENDED, OTHER, PICTURE] { assert!(camera.stock_notices(Notice::Accepted, number)); }
    assert!(camera.stock_notices(Notice::Done, ENDED));
    camera.press(PICTURE);
    camera.task.single_picture = 2;
    camera.wait(500);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Failed, PICTURE), Sent::Notice(Notice::Done, OTHER)]);
    assert!(!camera.stock_notices(Notice::Done, OTHER));
}

#[test]
fn the_message_that_brings_the_fault_does_not_reach_stock() {
    let mut camera = Camera::new();
    camera.press(PICTURE);
    camera.task.single_picture = 2;
    for (code, payload) in [(0x1354, vec![0, 0, 0, 0, 0, PICTURE.0]), (0x135d, vec![PICTURE.0])] { camera.receive(code, &payload); }
    camera.wait(500);
    assert_eq!(camera.receive(0x136a, &[PICTURE.0]), Verdict::ToStock);
    assert_eq!(camera.receive(0xac27, &[0, u32::MAX]), Verdict::Kept);
}

#[test]
fn after_a_fault_every_request_the_interface_waits_for_gets_its_end() {
    // Codes, lengths and numbers as stock's interface builds them.
    let requests: [(u16, usize, u32); 15] = [
        (0x200, 5, 0x2001), (0x202, 2, 0x2081), (0x203, 4, 0x2401), (0x206, 7, 0x2382), (0x209, 5, 0x23c1), (0x209, 5, 0x2341), (0x20b, 4, 0x2241),
        (0x20c, 2, 0x2341), (0x20d, 2, 0x2281), (0x20e, 6, 0x2181), (0x20e, 6, 0x21c1), (0x20e, 6, 0x2201), (0x20f, 2, 0x2101), (0x210, 3, 0x2441), (0x213, 3, 0x24c1),
    ];
    for (code, words, number) in requests {
        let mut camera = Camera::without_raw_frame();
        let mut payload = vec![0x8080_8080; words];
        payload[0] = 0x40;
        payload[words - 1] = number;
        assert_eq!(camera.receive(code, &payload), Verdict::Kept);
        assert_eq!(camera.sent(), [Notice::Accepted, Notice::Done].map(|notice| Sent::Notice(notice, RequestId(number))), "{code:x}");
    }
    let mut camera = Camera::without_raw_frame();
    for (code, payload) in [(0x20a, &[0, 0][..]), (0x212, &[0xa2, 0, 0x2001]), (0x209, &[0x87, 0, 0, 0, 0x8080_8080])] { camera.receive(code, payload); }
    assert_eq!(camera.sent(), []);
}

#[test]
fn after_a_fault_a_full_press_of_another_mode_is_refused() {
    let mut camera = Camera::without_file();
    assert_eq!(camera.receive(0x206, &[0x9a, 0, 0, 0, 0, 0, NEXT.0]), Verdict::Kept);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, NEXT)]);
}

#[test]
fn the_owner_is_told_what_became_of_the_picture() {
    assert_eq!(Camera::without_raw_frame().task.restart, Some(Restart::ShutterFailed));
    assert_eq!(Camera::without_file().task.restart, Some(Restart::PictureLost));

    let mut camera = Camera::new();
    camera.press(PICTURE);
    camera.task.single_picture = 2;
    for (code, payload) in [(0x1354, vec![0, 0, 0, 0, 0, PICTURE.0]), (0x135d, vec![PICTURE.0])] { camera.receive(code, &payload); }
    camera.wait(500);
    assert_eq!(camera.task.restart, None);
    camera.receive(0x136a, &[PICTURE.0]);
    camera.receive(0xac27, &[0, u32::MAX]);
    assert_eq!(camera.task.restart, Some(Restart::PictureSaved));
}

#[test]
fn a_picture_given_up_ends_once_for_the_interface() {
    let mut camera = Camera::without_file();
    assert_eq!(camera.receive(0x136a, &[PICTURE.0]), Verdict::Kept);
    assert!(!camera.stock_notices(Notice::Done, PICTURE));
    camera.wait(5000);
    assert_eq!(camera.sent(), []);
}

#[test]
fn without_a_free_name_stock_hears_the_release_but_not_the_press() {
    let mut camera = Camera::new();
    camera.task.next_name = NextName::NotFree;
    assert_eq!((camera.half_press(), camera.press(PICTURE), camera.release()), (Verdict::ToStock, Verdict::Kept, Verdict::ToStock));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
}

#[test]
fn with_a_lost_device_every_full_press_is_refused_and_the_rest_stays_with_stock() {
    let mut camera = Camera::new();
    camera.task.devices = Devices::Lost;
    assert_eq!((camera.half_press(), camera.task.restart), (Verdict::ToStock, Some(Restart::DeviceLost)));
    for (code, key) in [(0x206, 0x87), (0x206, 0x9a), (0x207, 0x87)] {
        assert_eq!(camera.receive(code, &[key, 0, 0, 0, 0, 0, NEXT.0]), Verdict::Kept);
        assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, NEXT)]);
    }
    assert_eq!((camera.release(), camera.stop(), camera.power_part()), (Verdict::ToStock, Verdict::ToStock, Verdict::ToStock));
    assert_eq!(camera.sent(), []);
}

#[test]
fn a_device_lost_during_a_picture_leaves_that_picture_alone() {
    let mut camera = Camera::new();
    camera.press(PICTURE);
    camera.task.single_picture = 2;
    camera.wait(1);
    camera.task.devices = Devices::Lost;
    assert_eq!((camera.receive(0x1354, &[0, 0, 0, 0, 0, PICTURE.0]), camera.press(NEXT)), (Verdict::ToStock, Verdict::ToStock));
    assert_eq!((camera.sent(), camera.task.restart), (vec![], None));
}

#[test]
fn a_lost_device_is_told_only_once_the_last_picture_is_saved() {
    let mut camera = Camera::new();
    up_to_live_view(&mut camera, PICTURE);
    camera.task.devices = Devices::Lost;
    assert_eq!((camera.press(NEXT), camera.task.restart), (Verdict::Kept, None));
    for (code, payload) in [(0x136a, vec![PICTURE.0]), (0xac27, vec![0, u32::MAX]), (0x9334, vec![PICTURE.0]), (0x205, vec![0x2301, 0, 0])] { camera.receive(code, &payload); }
    assert_eq!((camera.task.saved, camera.task.restart), (1, Some(Restart::DeviceLost)));
}

#[test]
fn a_press_that_waits_for_focus_does_not_run_against_the_limit() {
    let mut camera = Camera::new();
    camera.press(PICTURE);
    camera.wait(5000);
    assert_eq!(camera.sent(), []);
    camera.task.single_picture = 2;
    camera.wait(201);
    assert_eq!(camera.sent(), []);
    camera.wait(1);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Failed, PICTURE)]);
}

#[test]
fn a_press_that_stock_refuses_or_the_finger_takes_back_starts_no_clock() {
    for refused in [true, false] {
        let mut camera = Camera::new();
        camera.press(PICTURE);
        if refused { camera.stock_notices(Notice::Refused, PICTURE); } else { camera.release(); }
        camera.task.single_picture = 2;
        camera.wait(5000);
        assert_eq!(camera.sent(), []);
    }
}
