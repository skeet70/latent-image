use xm1_picture_sequence::{Action, Ending, FaultPathLimits, Input, Limits, NextName, Notice as SequenceNotice, Request, RequestId, Sequence, ShutterWord, Tick, Ticks};

use crate::{Machine, Meaning, Message, Notice, Press, Restart, Task, Verdict, Wait, Watch, WatchLimits};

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

/// Made up: taking 200, live view 100, file 1000, free space 50, end 40, stop 30.
fn limits() -> WatchLimits {
    let picture = Limits::new(FaultPathLimits { shutter: ticks(100), unasked: ticks(6000) }, ticks(200), ticks(100), ticks(1000), ticks(50), ticks(40));
    WatchLimits { picture: picture.expect("ordered limits"), stop: ticks(30) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent { Notice(Notice, RequestId), PowerPart }
use Sent::PowerPart;

struct Recording { now: Tick, next_name: NextName, single_picture: u16, power_part: u16, sent: Vec<Sent>, restart: Option<Restart> }

impl Task for Recording {
    fn now(&mut self) -> Tick { self.now }
    fn next_name(&mut self) -> NextName { self.next_name }
    fn shutter(&mut self) -> ShutterWord { ShutterWord::Clear }
    fn state(&mut self, machine: Machine) -> u16 {
        match machine { Machine::SinglePicture => self.single_picture, Machine::PowerPart => self.power_part, Machine::HalfPress => 9, Machine::Release => 0, Machine::Focus => 7 }
    }
    fn notify(&mut self, notice: Notice, number: RequestId) { self.sent.push(Sent::Notice(notice, number)); }
    fn answer_power_part(&mut self) { self.sent.push(PowerPart); }
    fn ask_for_restart(&mut self, restart: Restart) { self.restart = Some(restart); }
}

struct Camera { watch: Watch, task: Recording }

impl Camera {
    fn new() -> Self {
        let task = Recording { now: Tick(1000), next_name: NextName::Free, single_picture: 0, power_part: 0, sent: vec![], restart: None };
        Self { watch: Watch::new(limits()), task }
    }
    fn receive(&mut self, code: u16, payload: &[u32]) -> Verdict {
        self.watch.before_wait(ticks(2), &mut self.task);
        self.watch.message(Message { code, payload }, &mut self.task)
    }
    fn press(&mut self, id: RequestId) -> Verdict { self.receive(0x206, &[0x87, 0, 0, 0, 0, 0, id.0]) }
    fn half_press(&mut self) -> Verdict { self.receive(0x204, &[0x9f, 0, 0, 0x22c1]) }
    fn release(&mut self) -> Verdict { self.receive(0x205, &[0x2301, 0, 0]) }
    fn stop(&mut self) -> Verdict { self.receive(0x201, &[0xe6, 0x81, 0, 0x81, STOP.0]) }
    fn power_part(&mut self) -> Verdict { self.receive(0x13e7, &[1, 0, 0]) }
    fn stock_notices(&mut self, notice: Notice, number: RequestId) -> bool { self.watch.notice(notice as u16, number, self.task.now) }

    /// Lets time pass as the loop does, each receive running into its timeout.
    fn wait(&mut self, time: u32) {
        let mut left = time;
        loop {
            match self.watch.before_wait(ticks(2), &mut self.task) {
                Wait::For(first) if first <= left => { left -= first; self.task.now.0 += first; }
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
                Line::Notice { code, number } => assert!(camera.watch.notice(code, number, camera.task.now), "{code:x} kept"),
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
    }
}

#[test]
fn without_a_raw_frame_nothing_reaches_stock_and_the_stop_is_answered_at_once() {
    let mut camera = Camera::without_raw_frame();
    for late in [0x1378, 0x137e, 0x13a4] { assert_eq!(camera.receive(late, &[2]), Verdict::Kept); }
    assert_eq!((camera.half_press(), camera.press(NEXT), camera.release()), (Verdict::Kept, Verdict::Kept, Verdict::Kept));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, RequestId(0x22c1)), Sent::Notice(Notice::Refused, NEXT)]);
    assert_eq!(camera.stop(), Verdict::Kept);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Done, STOP)]);
    assert_eq!((camera.power_part(), camera.power_part()), (Verdict::Kept, Verdict::Kept));
    assert_eq!(camera.sent(), [PowerPart, PowerPart]);
}

#[test]
fn a_stop_that_stock_answers_after_a_lost_file_gets_no_second_answer() {
    let mut camera = Camera::without_file();
    assert_eq!(camera.stop(), Verdict::ToStock);
    camera.wait(20);
    assert!(camera.stock_notices(Notice::Done, STOP));
    camera.wait(100);
    assert_eq!(camera.power_part(), Verdict::ToStock);
    camera.task.power_part = 5;
    camera.wait(20);
    camera.task.power_part = 0;
    camera.wait(100);
    assert_eq!(camera.sent(), []);
}

#[test]
fn a_stop_that_stock_leaves_open_is_answered_once() {
    let mut camera = Camera::without_file();
    camera.stop();
    camera.wait(29);
    assert_eq!(camera.sent(), []);
    camera.wait(1);
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Done, STOP)]);
    assert!(!camera.stock_notices(Notice::Done, STOP));
    camera.power_part();
    camera.task.power_part = 5;
    camera.wait(30);
    assert_eq!(camera.sent(), [PowerPart]);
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
fn after_a_fault_a_press_is_refused_with_its_release() {
    let mut camera = Camera::without_file();
    assert_eq!((camera.half_press(), camera.press(NEXT), camera.release()), (Verdict::Kept, Verdict::Kept, Verdict::Kept));
    assert_eq!(camera.release(), Verdict::ToStock);
}

#[test]
fn without_a_free_name_stock_hears_the_release_but_not_the_press() {
    let mut camera = Camera::new();
    camera.task.next_name = NextName::NotFree;
    assert_eq!((camera.half_press(), camera.press(PICTURE), camera.release()), (Verdict::ToStock, Verdict::Kept, Verdict::ToStock));
    assert_eq!(camera.sent(), [Sent::Notice(Notice::Refused, PICTURE)]);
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
