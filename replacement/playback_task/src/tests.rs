use crate::order::{self, Answer, Ask, Identity};
use crate::{Progress, Stage, Target, Why};
use crate::{CardFault, Choice, Command, DecodeRequest, DeviceError, Entry, FileAnswer, FileHandle, Kind, Message, Name, Notice, Numbered, Numbering, Output, Port, Reason, Refused, Screen, Start, State, Tag, Task, View, ZoomKey, ZoomMarks};
use std::collections::VecDeque;
use xm1_player::border::Frame;
use xm1_player::measure::MeasuredArea;
use xm1_player::pieces::PieceKind;
use xm1_player::request::EdgeCompletion;
use xm1_player::session::{DecodeFailure, Device, DisplayBuffer, ReadFailure};
use xm1_player::view::{Display, Grid};
use xm1_player::zoom::Direction;
use xm1_player::{BusAddress, ScaleRequest};

const FILE_BYTES: u32 = 3_000_000;

/// A camera whose devices answer with messages, in the order of the requests.
struct Camera {
    task: Task,
    port: Devices,
}

struct Devices {
    messages: VecDeque<Message>,
    head: Vec<u8>,
    /// What the file service finds next.
    next: u32,
    chosen: u32,
    kept: u32,
    path: u32,
    file_open: bool,
    decoder: bool,
    drawing: Option<Device>,
    drawing_fails: bool,
    lost: Option<Device>,
    decoded: Vec<(u32, BusAddress, u32)>,
    shown: Vec<BusAddress>,
    notices: Vec<Notice>,
    marks: Vec<ZoomMarks>,
    pictures: u32,
    card: Result<(), CardFault>,
    announced: Vec<u32>,
    found: Vec<(u32, bool)>,
    states: Vec<State>,
    output: Output,
    mode: Option<Output>,
    visible: bool,
    /// The files on the card, in the order of the places.
    files: Vec<u32>,
    /// What the worker answers for a file, if not that all is well.
    trouble: Vec<(u32, Ask, Answer)>,
    /// The digest the worker finds is not that of the shown file.
    changed: bool,
    insertions: u32,
    worker: bool,
    pair: bool,
    orders: Vec<(u32, Ask)>,
    answer: Option<Answer>,
    lent: Vec<bool>,
    recalls: u32,
}

fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let mut segment = vec![0xff, marker];
    segment.extend((body.len() as u16 + 2).to_be_bytes());
    segment.extend(body);
    segment
}

fn frame(width: u16, height: u16) -> Vec<u8> {
    let [h1, h0] = height.to_be_bytes();
    let [w1, w0] = width.to_be_bytes();
    segment(0xc0, &[8, h1, h0, w1, w0, 3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1])
}

fn photo() -> Vec<u8> {
    let mut stream = b"FPXR\0\0\x02\0\x02".to_vec();
    stream.resize(60, 0);
    stream.extend([0xff, 0xd8]);
    stream.extend(frame(320, 240));
    let mut file = vec![0xff, 0xd8];
    file.extend(segment(0xe2, &stream));
    file.extend(frame(4896, 2760));
    file
}

fn name(place: u32) -> Name {
    Name { folder: 100, file: place as u16 + 1, text: *b"DSCF0001.JPG", kind: Kind(1) }
}

impl Port for Devices {
    fn open_catalog(&mut self) {
        self.messages.push_back(Message::CatalogOpened);
    }

    fn darken_output(&mut self) -> bool {
        let darken = self.visible && self.mode != Some(self.output);
        if darken {
            self.visible = false;
            self.messages.push_back(Message::OutputDark);
        }
        darken
    }

    fn set_output(&mut self) {
        assert!(!self.visible || self.mode == Some(self.output), "the change shows");
        self.mode = Some(self.output);
        self.messages.push_back(Message::OutputSettled);
    }

    fn confirm_output(&mut self) {
        self.visible = true;
        self.messages.push_back(Message::OutputReady);
    }

    fn list_files(&mut self, _: Numbering) -> bool {
        self.pictures = self.pictures.min(self.files.len() as u32);
        if self.card.is_ok() {
            self.messages.push_back(Message::FilesListed);
        }
        self.card.is_ok()
    }

    fn examine_card(&mut self) -> Result<(), CardFault> {
        self.card
    }

    fn choose(&mut self, _: Choice) {
        self.chosen = self.next;
    }

    fn announce_choice(&mut self) {
        self.announced.push(self.chosen);
    }

    fn leave_output(&mut self) {
        assert!(!self.file_open && !self.decoder && self.drawing.is_none(), "live view would share a device");
        (self.mode, self.visible) = (None, false);
        self.messages.push_back(Message::OutputLeft);
    }

    fn clear_output(&mut self) {
        self.messages.push_back(Message::OutputCleared);
    }

    fn connect(&mut self, output: Output) {
        self.output = output;
    }

    fn on_display(&self) -> DisplayBuffer {
        match self.shown.last() {
            Some(BusAddress(0x4323_c000)) => DisplayBuffer::Second,
            _ => DisplayBuffer::First,
        }
    }

    fn pictures(&self) -> u32 {
        self.pictures
    }

    fn chosen(&self) -> (u32, Name) {
        (self.kept, name(self.kept))
    }

    fn find(&mut self, place: u32, choose: bool) {
        assert!(!self.file_open);
        self.found.push((place, choose));
        self.path = place;
        self.messages.push_back(Message::File(Ok(FileAnswer::Found)));
    }

    fn found(&mut self) -> (u32, Name) {
        (self.path, name(self.path))
    }

    fn erases(&self) -> bool {
        self.worker
    }

    fn order(&mut self, ask: Ask) {
        assert!(!self.file_open && !self.decoder && self.drawing.is_none(), "the worker's memory is in use");
        let file = self.files[self.path as usize];
        self.orders.push((file, ask));
        let answer = self.trouble.iter().find(|(of, at, _)| (*of, *at) == (file, ask)).map_or(
            match ask {
                Ask::Identify => Answer::Identified,
                Ask::CheckCard => Answer::CardSound,
                Ask::Erase | Ask::EraseNameOnly => Answer::Erased,
            },
            |(.., answer)| *answer,
        );
        if answer.erased() {
            self.files.remove(self.path as usize);
        }
        self.answer = Some(answer);
        self.messages.push_back(Message::Ordered);
    }

    fn ordered(&mut self) -> (Option<Answer>, Identity, bool) {
        let head = order::digest(order::NO_BYTES, &self.head) ^ u32::from(self.changed);
        (self.answer, Identity { bytes: FILE_BYTES, head, insertions: self.insertions, ..Identity::default() }, self.pair)
    }

    fn measure(&mut self, _: BusAddress, _: &MeasuredArea) -> u32 {
        0x468a_cc00
    }

    fn lend(&mut self, lent: bool) {
        assert!(!lent || !self.file_open && !self.decoder && self.drawing.is_none(), "a device still uses the memory");
        self.lent.push(lent);
    }

    fn recall(&mut self) {
        self.recalls += 1;
    }

    fn publish(&mut self, state: &State) {
        assert_ne!(self.states.last(), Some(state), "the interface is woken for nothing");
        self.states.push(*state);
    }

    fn keep_chosen_path(&mut self) {
        self.kept = self.chosen;
    }

    fn take_kept_path(&mut self) {
        assert!(!self.file_open);
        self.path = self.kept;
    }

    fn open(&mut self) {
        assert!(!self.file_open, "a second file is opened");
        self.file_open = true;
        self.messages.push_back(Message::File(Ok(FileAnswer::Opened(FileHandle(3)))));
    }

    fn file_bytes(&mut self, _: FileHandle) -> Option<u32> {
        Some(FILE_BYTES)
    }

    fn position(&mut self, _: FileHandle, offset: u32) {
        assert_eq!(offset, 0x19000);
        self.messages.push_back(Message::File(Ok(FileAnswer::Positioned)));
    }

    fn read(&mut self, _: FileHandle, _: u32, _: BusAddress) {
        assert!(!self.decoder, "a read into the memory of a running decoder");
        self.messages.push_back(Message::File(Ok(FileAnswer::Read)));
    }

    fn close(&mut self, _: FileHandle, _: u32) {
        assert!(self.file_open);
        self.file_open = false;
        self.messages.push_back(Message::File(Ok(FileAnswer::Closed)));
    }

    fn head(&self, _: u32) -> &[u8] {
        &self.head
    }

    fn copy_from_head(&mut self, offset: u32, bytes: u32, _: BusAddress) {
        assert_eq!(self.head[offset as usize..][..2], [0xff, 0xd8]);
        assert!(offset + bytes <= self.head.len() as u32);
    }

    fn start_decoder(&mut self, start: Start, request: &DecodeRequest) {
        assert!(!self.decoder && !self.file_open && self.drawing.is_none());
        assert_eq!(request.kind, PieceKind::Whole);
        self.decoder = true;
        self.decoded.push((self.path, request.source, request.bytes));
        self.messages.push_back(Message::Decoded(start));
    }

    fn stop_decoder_limit(&mut self) {}

    fn resume_decoder(&mut self, _: Start, _: PieceKind, _: BusAddress, _: u32) {}

    fn decoder_result(&self) -> Result<(), DecodeFailure> {
        Ok(())
    }

    fn release_decoder(&mut self) {
        assert!(self.decoder, "a decoder is given back that nobody holds");
        self.decoder = false;
    }

    fn start_scaler(&mut self, start: Start, _: &ScaleRequest) -> Result<(), Refused> {
        assert!(!self.decoder && self.drawing.is_none());
        if self.lost(Device::Scaler) {
            return Err(Refused);
        }
        self.drawing = Some(Device::Scaler);
        self.messages.push_back(Message::Drawn(start));
        Ok(())
    }

    fn start_turn(&mut self, _: Start, _: &ScaleRequest) -> Result<(), Refused> {
        unreachable!("the photo is upright")
    }

    fn drawing_result(&self, _: Device) -> Result<(), DeviceError> {
        if self.drawing_fails { Err(DeviceError) } else { Ok(()) }
    }

    fn release_drawing(&mut self, device: Device) {
        assert_eq!(self.drawing.take(), Some(device));
    }

    fn abort_drawing(&mut self, device: Device) {
        assert_eq!(self.drawing.take(), Some(device));
    }

    fn lost(&self, device: Device) -> bool {
        self.lost == Some(device)
    }

    fn complete(&mut self, _: &EdgeCompletion) {}

    fn frame(&mut self, _: BusAddress, _: &Frame) {}

    fn show(&mut self, buffer: BusAddress, _: Display) {
        assert!(self.visible && self.mode == Some(self.output), "the picture is on an output that is not set");
        assert_ne!(self.shown.last(), Some(&buffer));
        self.shown.push(buffer);
        self.messages.push_back(Message::FrameShown);
    }

    fn zoom_marks(&mut self, marks: ZoomMarks) {
        self.marks.push(marks);
    }

    fn notify(&mut self, notice: Notice) {
        self.notices.push(notice);
    }
}

impl Camera {
    /// In playback, before the first picture is chosen.
    fn new() -> Self {
        let mut camera = Self::outside();
        camera.enter(1);
        assert_eq!(camera.port.notices.drain(..).collect::<Vec<_>>(), [Notice::Entered, Notice::Done(Tag(1))]);
        camera
    }

    fn enter(&mut self, tag: u32) {
        self.message(ENTER(tag));
        self.settle();
    }

    fn outside() -> Self {
        let port = Devices {
            messages: VecDeque::new(),
            head: photo(),
            next: 0,
            chosen: 0,
            kept: 0,
            path: 0,
            file_open: false,
            decoder: false,
            drawing: None,
            drawing_fails: false,
            lost: None,
            decoded: vec![],
            shown: vec![],
            notices: vec![],
            marks: vec![],
            pictures: 25,
            card: Ok(()),
            announced: vec![],
            found: vec![],
            states: vec![],
            output: PANEL,
            mode: None,
            visible: false,
            files: (0..25).collect(),
            trouble: vec![],
            changed: false,
            insertions: 3,
            worker: true,
            pair: false,
            orders: vec![],
            answer: None,
            lent: vec![],
            recalls: 0,
        };
        Self { task: Task::new(), port }
    }

    fn message(&mut self, message: Message) {
        self.task.handle(message, &mut self.port);
    }

    fn choose(&mut self, picture: u32) {
        self.port.next = picture;
        self.message(Message::Choose(CHOICE, Choice::Step(1)));
        self.message(Message::Chosen(Ok(())));
        assert_eq!(self.port.notices.pop(), Some(Notice::Done(CHOICE)));
    }

    fn step(&mut self) -> bool {
        match self.port.messages.pop_front() {
            Some(message) => {
                self.message(message);
                true
            }
            None => false,
        }
    }

    /// In playback, with the picture at `place` on the display.
    fn entered(place: u32) -> Self {
        let mut camera = Self::new();
        camera.choose(place);
        camera.message(SHOW(1));
        camera.settle();
        camera
    }

    fn own(&mut self, number: u32, command: Command) {
        self.message(Message::Own(Numbered(Tag(number), command)));
    }

    fn state(&self) -> State {
        *self.port.states.last().expect("nothing was published")
    }

    fn settle(&mut self) {
        while self.step() {}
    }

    fn failed(&self, tag: u32) -> bool {
        self.port.notices.last() == Some(&Notice::CannotDisplay(Tag(tag)))
    }

    fn done(&self, tag: u32) -> bool {
        self.port.notices.last() == Some(&Notice::Done(Tag(tag)))
    }
}

const CHOICE: Tag = Tag(0x4081);
const PANEL: Output = Output { row: 1, resolution: 0xd0, fill: false };
const ENTER: fn(u32) -> Message = |tag| Message::Enter(Entry { tag: Tag(tag), numbering: Numbering(0), output: PANEL });
const SHOW: fn(u32) -> Message = |tag| Message::Show(Tag(tag), PANEL, View::OnePicture);

#[test]
fn a_picture_shows_its_preview_and_then_the_whole_photo() {
    let mut camera = Camera::new();
    camera.choose(7);
    camera.message(SHOW(0x4141));
    camera.settle();
    assert_eq!(camera.port.notices, [Notice::PreviewShown(Tag(0x4141)), Notice::Done(Tag(0x4141))]);
    let [preview, photo] = camera.port.decoded[..] else { panic!() };
    assert_eq!((preview.0, preview.1), (7, BusAddress(0x4678_0c00)));
    assert_eq!(photo, (7, BusAddress(0x45fc_9c00), FILE_BYTES));
    assert_eq!(camera.port.shown.len(), 2);
    assert_eq!(camera.port.announced, [7]);
}

#[test]
fn the_last_picture_asked_for_is_shown_at_every_moment_of_the_one_before() {
    for steps in 0..20 {
        let mut camera = Camera::new();
        camera.choose(1);
        camera.message(SHOW(1));
        for _ in 0..steps {
            camera.step();
        }
        camera.choose(2);
        camera.message(SHOW(2));
        camera.settle();
        assert!(camera.done(2), "{steps}: {:?}", camera.port.notices);
        assert_eq!(camera.port.decoded.last().unwrap().0, 2);
    }
}

#[test]
fn a_card_pulled_at_any_step_ends_on_a_notice_and_the_next_picture_works() {
    for at in 0..7 {
        let mut camera = Camera::new();
        camera.choose(1);
        camera.message(SHOW(1));
        let mut answers = 0;
        while let Some(message) = camera.port.messages.pop_front() {
            let file = matches!(message, Message::File(_));
            let pulled = file && answers == at;
            answers += usize::from(file);
            if pulled {
                if matches!(message, Message::File(Ok(FileAnswer::Opened(_)))) {
                    camera.port.file_open = false;
                }
                camera.message(Message::File(Err(ReadFailure::NoCard)));
            } else {
                camera.message(message);
            }
        }
        let only_closing = at == 2 || at == 6;
        assert!(if only_closing { camera.done(1) } else { camera.failed(1) }, "{at}: {:?}", camera.port.notices);
        camera.choose(2);
        camera.message(SHOW(2));
        camera.settle();
        assert!(camera.done(2), "{at}");
    }
}

#[test]
fn a_silent_device_ends_on_a_notice_and_the_next_picture_works() {
    let limit = |message| match message {
        Message::Decoded(start) => Some(Message::DecoderLimit(start)),
        Message::Drawn(start) => Some(Message::DrawingLimit(start)),
        _ => None,
    };
    for silent in 0..4 {
        let mut camera = Camera::new();
        camera.choose(1);
        camera.message(SHOW(1));
        let mut late = None;
        let mut seen = 0;
        while let Some(message) = camera.port.messages.pop_front() {
            let end = limit(message).filter(|_| seen == silent);
            seen += usize::from(limit(message).is_some());
            if end.is_some() {
                late = Some(message);
            }
            camera.message(end.unwrap_or(message));
        }
        assert!(camera.failed(1), "{silent}");
        camera.choose(2);
        camera.message(SHOW(2));
        for _ in 0..4 {
            camera.step();
        }
        camera.message(late.unwrap());
        camera.settle();
        assert!(camera.done(2), "{silent}");
        assert_eq!(camera.port.notices.iter().filter(|notice| **notice == Notice::Done(Tag(2))).count(), 1);
    }
}

#[test]
fn with_a_lost_device_every_picture_ends_on_a_notice_and_the_exit_stays_open() {
    for device in [Device::Decoder, Device::Scaler] {
        let mut camera = Camera::new();
        camera.choose(1);
        camera.message(SHOW(1));
        camera.settle();
        assert!(camera.done(1));
        camera.port.lost = Some(device);
        for tag in 2..5 {
            camera.choose(tag);
            camera.message(SHOW(tag));
            camera.settle();
            assert!(camera.failed(tag), "{device:?} {tag}");
        }
        camera.message(Message::Leave(Tag(5)));
        camera.settle();
        assert!(camera.done(5), "{device:?}");
    }
}

#[test]
fn a_device_that_reports_an_error_ends_on_a_notice_and_the_next_picture_works() {
    let mut camera = Camera::new();
    camera.port.drawing_fails = true;
    camera.choose(1);
    camera.message(SHOW(1));
    camera.settle();
    assert!(camera.failed(1), "{:?}", camera.port.notices);
    camera.port.drawing_fails = false;
    camera.choose(2);
    camera.message(SHOW(2));
    camera.settle();
    assert!(camera.done(2));
}

/// The interface sends its next command only after the notice for the last one.
#[test]
fn every_zoom_key_gets_its_notice_and_the_level_before_it() {
    let mut camera = Camera::new();
    camera.choose(1);
    camera.message(SHOW(1));
    camera.settle();
    assert_eq!(camera.port.marks, [ZoomMarks { level: 0, levels: 19, moves: [0; 4] }]);
    let decoded = camera.port.decoded.len();
    let keys = [
        (ZoomKey::Move(Direction::Right), None),
        (ZoomKey::Closer, Some(1)),
        (ZoomKey::Closer, Some(2)),
        (ZoomKey::Move(Direction::Right), Some(2)),
        (ZoomKey::Farther, Some(1)),
        (ZoomKey::Farther, Some(0)),
        (ZoomKey::Farther, None),
        (ZoomKey::FocusPoint, Some(19)),
        (ZoomKey::Closer, Some(19)),
        (ZoomKey::NewOutput, Some(0)),
    ];
    for (tag, (key, level)) in (2..).zip(keys) {
        camera.port.marks.clear();
        camera.message(Message::Show(Tag(tag), PANEL, View::Zoom(key)));
        camera.settle();
        assert!(camera.done(tag), "{key:?}");
        assert_eq!(camera.port.marks.iter().map(|marks| marks.level).last(), level, "{key:?}");
    }
    assert_eq!(camera.port.decoded.len(), decoded, "zooming takes no decode");
}

#[test]
fn a_zoom_key_on_a_picture_that_cannot_be_shown_gets_its_notice() {
    let mut camera = Camera::new();
    camera.port.drawing_fails = true;
    camera.choose(1);
    camera.message(SHOW(1));
    camera.settle();
    assert!(camera.failed(1));
    assert_eq!(camera.port.marks.last().unwrap().levels, 0, "zoom is offered");
    camera.message(Message::Show(Tag(2), PANEL, View::Zoom(ZoomKey::Closer)));
    camera.settle();
    assert!(camera.done(2));
}

#[test]
fn the_owned_interface_browses_over_both_ends_of_the_card() {
    let mut camera = Camera::entered(24);
    for (number, (steps, place)) in (1..).zip([(1, 0), (1, 1), (-2, 24), (-1, 23)]) {
        camera.own(number, Command::Step(steps));
        assert_eq!((camera.state().command, camera.state().screen, camera.state().place), (number, Screen::Loading, place));
        camera.settle();
        let state = camera.state();
        assert_eq!((state.screen, state.place, state.name, state.pictures), (Screen::Photo, place, name(place), 25));
        assert_eq!(camera.port.found.last(), Some(&(place, true)), "stock keeps another choice");
        assert_eq!(camera.port.decoded.last().unwrap().0, place);
    }
}

#[test]
fn stock_gets_its_notice_when_the_owned_interface_takes_over_at_any_moment() {
    for steps in 0..20 {
        let mut camera = Camera::new();
        camera.choose(3);
        camera.message(SHOW(7));
        for _ in 0..steps {
            camera.step();
        }
        camera.own(1, Command::Step(1));
        camera.settle();
        assert_eq!(camera.port.notices.iter().filter(|notice| **notice == Notice::Done(Tag(7))).count(), 1, "{steps}");
        assert_eq!((camera.state().screen, camera.state().place), (Screen::Photo, 4), "{steps}");
        camera.message(Message::Leave(Tag(8)));
        camera.settle();
        assert!(camera.done(8), "{steps}");
        assert_eq!(camera.state().screen, Screen::Nothing, "{steps}");
    }
}

#[test]
fn a_page_loads_once_and_the_selection_moves_in_it() {
    let mut camera = Camera::entered(10);
    camera.own(1, Command::Page(Grid::Nine, 0));
    camera.settle();
    let page = camera.state();
    assert_eq!((page.screen, page.cells, page.first, page.place, page.failed), (Screen::Page, 9, 9, 10, [0; 4]));
    let asked: Vec<_> = camera.port.found.drain(..).collect();
    assert_eq!(asked, (9..18).map(|place| (place, false)).collect::<Vec<_>>());
    camera.own(2, Command::Step(3));
    camera.settle();
    assert_eq!((camera.state().place, camera.state().name, camera.port.found.len()), (13, name(13), 0));
    camera.own(3, Command::Page(Grid::Nine, 100));
    camera.settle();
    assert_eq!((camera.state().first, camera.state().place, camera.port.found.len()), (18, 24, 7));
    camera.own(4, Command::Single);
    camera.settle();
    assert_eq!((camera.state().screen, camera.state().place, camera.state().cells), (Screen::Photo, 24, 0));
}

#[test]
fn a_page_names_the_cells_that_failed() {
    let mut camera = Camera::entered(0);
    camera.own(1, Command::Page(Grid::Hundred, 0));
    let mut reads = 0;
    while let Some(message) = camera.port.messages.pop_front() {
        let read = message == Message::File(Ok(FileAnswer::Read));
        reads += u32::from(read);
        camera.message(if read && [3, 21].contains(&reads) { Message::File(Err(ReadFailure::File)) } else { message });
    }
    assert_eq!((camera.state().screen, camera.state().failed), (Screen::Page, [1 << 2 | 1 << 20, 0, 0, 0]));
}

#[test]
fn zoom_and_a_failure_reach_the_state() {
    let mut camera = Camera::entered(5);
    camera.own(1, Command::Zoom(ZoomKey::Closer));
    camera.settle();
    assert_eq!((camera.state().screen, camera.state().zoom), (Screen::Photo, ZoomMarks { level: 1, levels: 19, moves: [1, 1, 7, 7] }));
    camera.port.drawing_fails = true;
    camera.own(2, Command::Step(1));
    camera.settle();
    assert_eq!((camera.state().screen, camera.state().reason, camera.state().zoom.levels), (Screen::CannotDisplay, Reason::NoAnswer, 0));
}

#[test]
fn details_are_measured_for_each_photo_while_they_are_on() {
    let mut camera = Camera::entered(5);
    camera.own(1, Command::Details(true));
    camera.settle();
    assert_ne!(camera.state().measured, 0);
    camera.own(2, Command::Step(1));
    camera.settle();
    assert_ne!(camera.state().measured, 0);
    camera.own(3, Command::Details(false));
    camera.own(4, Command::Step(1));
    camera.settle();
    assert_eq!(camera.state().measured, 0);
}

#[test]
fn an_empty_card_and_a_command_outside_playback_start_nothing() {
    let mut camera = Camera::outside();
    camera.own(1, Command::Step(1));
    camera.settle();
    assert!(camera.port.states.is_empty() && camera.port.found.is_empty());
    camera.port.pictures = 0;
    camera.enter(1);
    camera.own(2, Command::Step(1));
    camera.settle();
    assert_eq!((camera.state().screen, camera.port.found.len()), (Screen::NoPictures, 0));
}

#[test]
fn playback_opens_once_everything_has_answered_in_any_order() {
    for swapped in [false, true] {
        let mut camera = Camera::outside();
        camera.message(ENTER(1));
        if swapped {
            camera.port.messages.make_contiguous().reverse();
        }
        while !camera.port.messages.is_empty() {
            assert_eq!(camera.port.notices, [Notice::Entered], "{swapped}");
            camera.step();
        }
        assert_eq!(camera.port.notices, [Notice::Entered, Notice::Done(Tag(1))], "{swapped}");
    }
}

#[test]
fn without_a_card_the_interface_gets_the_reason_and_can_leave() {
    let mut camera = Camera::outside();
    camera.port.card = Err(CardFault::NoCard);
    camera.enter(1);
    assert_eq!(camera.port.notices, [Notice::Entered, Notice::CardFault(Tag(1), CardFault::NoCard)]);
    camera.message(Message::Leave(Tag(2)));
    camera.settle();
    assert!(camera.done(2));
}

#[test]
fn the_exit_waits_for_every_device_and_playback_opens_again() {
    for steps in 0..20 {
        let mut camera = Camera::new();
        camera.choose(1);
        camera.message(SHOW(1));
        for _ in 0..steps {
            camera.step();
        }
        camera.message(Message::Leave(Tag(9)));
        camera.settle();
        assert!(camera.done(9), "{steps}");
        assert_eq!(camera.port.notices.iter().filter(|notice| **notice == Notice::Done(Tag(9))).count(), 1, "{steps}");
        camera.port.shown.clear();
        camera.enter(10);
        camera.choose(2);
        camera.message(SHOW(11));
        camera.settle();
        assert!(camera.done(11), "{steps}");
    }
}

const TELEVISION: Output = Output { row: 6, resolution: 0xd5, fill: false };

#[test]
fn a_television_that_comes_gets_what_is_shown_and_the_next_picture() {
    let mut camera = Camera::entered(3);
    camera.choose(1);
    camera.message(SHOW(4));
    camera.settle();
    camera.port.shown.clear();
    camera.message(Message::Connect(Tag(5), TELEVISION));
    camera.settle();
    assert!(camera.done(5) && camera.port.visible);
    assert_eq!(camera.port.mode, Some(TELEVISION));
    assert!(!camera.port.shown.is_empty());
    camera.message(Message::Show(Tag(6), TELEVISION, View::OnePicture));
    camera.settle();
    assert!(camera.done(6));
    camera.message(Message::Connect(Tag(7), PANEL));
    camera.settle();
    assert!(camera.done(7));
    camera.message(SHOW(8));
    camera.settle();
    assert!(camera.done(8));
}

#[test]
fn playback_opens_on_a_television_that_is_already_there() {
    let mut camera = Camera::outside();
    camera.message(Message::Enter(Entry { tag: Tag(1), numbering: Numbering(0), output: TELEVISION }));
    camera.settle();
    assert_eq!(camera.port.mode, Some(TELEVISION));
    camera.choose(2);
    camera.message(Message::Show(Tag(3), TELEVISION, View::OnePicture));
    camera.settle();
    assert!(camera.done(3) && camera.port.visible);
}

#[test]
fn a_page_moves_to_the_television_with_its_selection() {
    let mut camera = Camera::entered(10);
    camera.own(1, Command::Page(Grid::Nine, 0));
    camera.settle();
    camera.own(2, Command::Step(3));
    camera.settle();
    let page = camera.state();
    camera.port.shown.clear();
    camera.message(Message::Connect(Tag(5), TELEVISION));
    camera.settle();
    assert_eq!(camera.state(), page);
    assert!(!camera.port.shown.is_empty());
}

#[test]
fn playback_can_be_left_while_the_output_changes() {
    for steps in 0..4 {
        let mut camera = Camera::entered(3);
        camera.message(Message::Connect(Tag(5), TELEVISION));
        for _ in 0..steps {
            camera.step();
        }
        camera.message(Message::Leave(Tag(9)));
        camera.settle();
        assert_eq!(camera.port.notices.iter().filter(|notice| **notice == Notice::Done(Tag(9))).count(), 1, "{steps}");
        camera.enter(10);
        camera.choose(1);
        camera.message(SHOW(11));
        camera.settle();
        assert!(camera.done(11), "{steps}");
    }
}

#[test]
fn a_command_that_0_1_does_not_have_gets_an_answer_and_changes_nothing() {
    let mut camera = Camera::entered(3);
    let shown = camera.port.shown.clone();
    for (tag, message) in [(5, Message::Refused(Tag(5))), (6, Message::Show(Tag(6), PANEL, View::Other)), (7, ENTER(7))] {
        camera.message(message);
        assert!(camera.failed(tag), "{message:?}");
    }
    let notices = camera.port.notices.len();
    camera.message(Message::Unknown);
    camera.settle();
    assert_eq!((camera.port.notices.len(), camera.port.shown), (notices, shown));
}

#[test]
fn stock_s_interface_gets_its_pages_too() {
    let mut camera = Camera::entered(13);
    for (tag, grid, looked_up) in [(2, Grid::Nine, Some(9)), (3, Grid::Nine, None), (4, Grid::Hundred, Some(0))] {
        camera.message(Message::Show(Tag(tag), PANEL, View::Page(grid)));
        camera.settle();
        assert!(camera.done(tag), "{tag}");
        assert_eq!(camera.port.found.drain(..).next(), looked_up.map(|place| (place, false)), "{tag}");
    }
    camera.message(SHOW(5));
    camera.settle();
    assert_eq!((camera.done(5), camera.port.decoded.last().unwrap().0), (true, 13));
}

/// The erase fields after `settle`.
fn erase(camera: &mut Camera, number: u32, command: Command) -> Progress {
    camera.own(number, command);
    camera.settle();
    camera.state().erase
}
fn stage(progress: Progress) -> (Stage, Why) {
    (progress.stage, progress.why)
}
const THIS: Command = Command::Erase(Target::Shown);
const ALL: Command = Command::Erase(Target::All);
const YES: fn(u32) -> Command = |number| Command::EraseConfirmed(Tag(number));

#[test]
fn only_the_answer_to_its_own_question_erases_the_picture_on_the_display() {
    let mut camera = Camera::entered(7);
    assert_eq!(stage(erase(&mut camera, 1, THIS)), (Stage::Ask, Why::None));
    assert_eq!(erase(&mut camera, 2, YES(9)).stage, Stage::Ask);
    assert_eq!(erase(&mut camera, 3, Command::Step(1)), Progress::NONE);
    assert_eq!(erase(&mut camera, 4, YES(1)).stage, Stage::None);
    assert_eq!(camera.port.files.len(), 25);

    erase(&mut camera, 5, THIS);
    let decoded = camera.port.decoded.len();
    let end = erase(&mut camera, 6, YES(5));
    assert!(camera.port.decoded.len() > decoded, "the erased picture stays on the display");
    assert_eq!((stage(end), end.pictures, end.erased), ((Stage::Done, Why::None), 1, 1));
    assert!(camera.port.files.len() == 24 && !camera.port.files.contains(&8));
    let state = camera.state();
    assert_eq!((state.screen, state.pictures, state.place), (Screen::Photo, 24, 8));
    assert_eq!(erase(&mut camera, 7, YES(5)).erased, 1);
    assert_eq!(camera.port.files.len(), 24);
}

#[test]
fn a_picture_that_may_not_go_stays() {
    let refusal = |prepare: fn(&mut Camera)| {
        let mut camera = Camera::entered(7);
        prepare(&mut camera);
        let mut progress = erase(&mut camera, 40, THIS);
        if progress.stage == Stage::Ask {
            progress = erase(&mut camera, 41, YES(40));
        }
        assert_eq!((progress.stage, camera.port.files.len()), (Stage::Refused, 25));
        progress.why
    };
    assert_eq!(refusal(|camera| camera.port.trouble.push((7, Ask::Identify, Answer::Protected))), Why::Protected);
    assert_eq!(refusal(|camera| camera.port.trouble.push((7, Ask::Erase, Answer::SupplyLow))), Why::SupplyLow);
    assert_eq!(refusal(|camera| camera.port.trouble.push((7, Ask::Identify, Answer::SupplyLow))), Why::SupplyLow);
    assert_eq!(refusal(|camera| camera.port.trouble.push((7, Ask::Identify, Answer::FileOpen))), Why::Saving);
    assert_eq!(refusal(|camera| camera.port.changed = true), Why::Changed);
    assert_eq!(refusal(|camera| camera.port.worker = false), Why::NotInImage);
    assert_eq!(refusal(|camera| camera.own(1, Command::Page(Grid::Nine, 0))), Why::NotNow);
    assert_eq!(refusal(|camera| camera.port.trouble.push((7, Ask::Identify, Answer::Pair))), Why::Changed);
    assert_eq!(refusal(|camera| camera.own(1, Command::Step(1))), Why::NotNow);
}

#[test]
fn a_damaged_chain_takes_a_second_question() {
    let mut camera = Camera::entered(7);
    camera.port.trouble.push((7, Ask::Erase, Answer::ChainDamaged));
    erase(&mut camera, 1, THIS);
    assert_eq!(stage(erase(&mut camera, 2, YES(1))), (Stage::Ask, Why::CardDamaged));
    assert_eq!(camera.port.files.len(), 25);
    assert_eq!(erase(&mut camera, 3, YES(1)).stage, Stage::Done);
    assert_eq!(camera.port.orders.last(), Some(&(7, Ask::EraseNameOnly)));
}

#[test]
fn erasing_all_leaves_protected_pictures_and_counts_them() {
    let mut camera = Camera::entered(7);
    camera.port.trouble.extend([(3, Ask::Identify, Answer::Protected), (24, Ask::Identify, Answer::Protected)]);
    let question = erase(&mut camera, 1, ALL);
    assert_eq!((question.stage, question.pictures), (Stage::Ask, 25));
    let end = erase(&mut camera, 2, YES(1));
    assert_eq!((stage(end), end.erased, end.protected), ((Stage::Done, Why::None), 23, 2));
    assert_eq!(camera.port.files, [3, 24]);
    assert_eq!((camera.state().screen, camera.state().pictures), (Screen::Photo, 2));
}

#[test]
fn erasing_all_of_an_ordinary_card_ends_without_pictures() {
    let mut camera = Camera::entered(7);
    erase(&mut camera, 1, ALL);
    let shown = camera.port.shown.len();
    assert_eq!(erase(&mut camera, 2, YES(1)).erased, 25);
    assert_eq!(camera.port.shown.len(), shown + 1, "the last picture stays on the display");
    assert_eq!((camera.state().screen, camera.state().pictures), (Screen::NoPictures, 0));
}

#[test]
fn erasing_all_ends_at_the_first_trouble() {
    for (ask, answer, why, left) in [
        (Ask::Erase, Answer::NotErased, Why::CardError, 21),
        (Ask::Erase, Answer::ChainDamaged, Why::CardDamaged, 21),
        (Ask::Erase, Answer::CardGone, Why::CardGone, 21),
        (Ask::Erase, Answer::ErasedSpaceKept, Why::CardError, 20),
        (Ask::Erase, Answer::ErasedCardClosed, Why::CardDamaged, 20),
        (Ask::Identify, Answer::ReadFailed, Why::CardError, 21),
        (Ask::Identify, Answer::Pair, Why::Changed, 21),
        (Ask::Erase, Answer::HalfErased, Why::CardError, 21),
    ] {
        let mut camera = Camera::entered(7);
        camera.port.trouble.push((20, ask, answer));
        erase(&mut camera, 1, ALL);
        let end = erase(&mut camera, 2, YES(1));
        assert_eq!((stage(end), camera.port.files.len()), ((Stage::EndedEarly, why), left), "{answer:?}");
        assert_eq!(end.erased, 25 - left as u32, "{answer:?}");
    }
    let mut camera = Camera::entered(7);
    camera.port.trouble.push((7, Ask::CheckCard, Answer::ChainDamaged));
    assert_eq!(stage(erase(&mut camera, 1, ALL)), (Stage::Refused, Why::CardDamaged));
}

#[test]
fn stopping_and_leaving_wait_for_the_picture_in_work() {
    for steps in 0..12 {
        let mut camera = Camera::entered(7);
        erase(&mut camera, 1, ALL);
        camera.own(2, YES(1));
        for _ in 0..steps {
            camera.step();
        }
        camera.own(3, Command::StopErasing);
        camera.own(4, Command::Step(1));
        camera.settle();
        let end = camera.state().erase;
        assert_eq!((stage(end), end.erased), ((Stage::EndedEarly, Why::Stopped), 25 - camera.port.files.len() as u32), "{steps}");
        assert!(camera.port.files.len() >= 20, "{steps}");

        let mut camera = Camera::entered(7);
        erase(&mut camera, 1, ALL);
        camera.own(2, YES(1));
        for _ in 0..steps {
            camera.step();
        }
        camera.message(Message::Leave(Tag(9)));
        let ordered = camera.port.orders.len();
        camera.settle();
        assert!(camera.done(9), "{steps}: {:?}", camera.port.notices);
        assert!(camera.port.orders.len() <= ordered + 2, "{steps}");
    }
}

#[test]
fn a_list_ends_when_another_card_comes() {
    for steps in 0..12 {
        let mut camera = Camera::entered(7);
        erase(&mut camera, 1, ALL);
        camera.own(2, YES(1));
        for _ in 0..steps {
            camera.step();
        }
        camera.port.insertions += 1;
        let left = camera.port.files.len();
        camera.settle();
        assert_eq!(stage(camera.state().erase), (Stage::EndedEarly, Why::Changed), "{steps}");
        // An order that was given already names the first card, and the worker refuses it by itself.
        assert!(camera.port.files.len() + 1 >= left, "{steps}");
    }
    let mut camera = Camera::entered(7);
    erase(&mut camera, 1, ALL);
    camera.port.insertions += 1;
    erase(&mut camera, 2, YES(1));
    assert_eq!(camera.port.files.len(), 25);
}

#[test]
fn a_file_of_a_pair_that_stays_is_listed_anew() {
    let mut camera = Camera::entered(7);
    camera.port.trouble.push((7, Ask::Erase, Answer::HalfErased));
    camera.port.pair = true;
    erase(&mut camera, 1, THIS);
    assert_eq!(camera.state().erase.pair, 1);
    let decoded = camera.port.decoded.len();
    assert_eq!(stage(erase(&mut camera, 2, YES(1))), (Stage::EndedEarly, Why::CardError));
    assert!(camera.port.decoded.len() > decoded);
}

#[test]
fn an_order_is_given_only_while_every_device_is_at_rest() {
    let mut camera = Camera::entered(7);
    camera.port.lost = Some(Device::Scaler);
    assert_eq!(stage(erase(&mut camera, 1, THIS)), (Stage::Refused, Why::NotNow));
    assert!(camera.port.orders.is_empty());

    let mut camera = Camera::entered(7);
    erase(&mut camera, 1, THIS);
    camera.port.lost = Some(Device::CopyEngine);
    assert_eq!(stage(erase(&mut camera, 2, YES(1))), (Stage::Refused, Why::NotNow));
    assert_eq!(camera.port.orders.len(), 1);
}

#[test]
fn stock_s_interface_takes_the_question_away() {
    let television = Output { row: 6, ..PANEL };
    for message in [SHOW(8), Message::Choose(Tag(8), Choice::Step(1)), Message::Connect(Tag(8), television)] {
        for settled in [false, true] {
            let mut camera = Camera::entered(7);
            erase(&mut camera, 1, THIS);
            camera.message(message);
            if settled {
                camera.settle();
            }
            camera.message(Message::Chosen(Ok(())));
            erase(&mut camera, 2, YES(1));
            assert_eq!(camera.port.files.len(), 25, "{message:?}");
        }
    }
}

#[test]
fn a_computer_gets_the_memory_and_the_picture_comes_back() {
    let mut camera = Camera::entered(7);
    camera.port.notices.clear();
    camera.message(Message::Borrow);
    camera.settle();
    assert_eq!(camera.port.lent, [true]);
    let decoded = camera.port.decoded.len();
    camera.message(SHOW(2));
    camera.own(1, Command::Step(1));
    camera.settle();
    assert!(camera.failed(2));
    assert_eq!(camera.port.decoded.len(), decoded, "the picture loads into lent memory");
    camera.message(Message::Returned);
    camera.settle();
    assert_eq!(camera.port.decoded[decoded..].iter().map(|piece| piece.0).collect::<Vec<_>>(), [7, 7]);
    camera.message(Message::Show(Tag(3), PANEL, View::Zoom(ZoomKey::Closer)));
    camera.settle();
    assert!(camera.done(3), "{:?}", camera.port.notices);
}

#[test]
fn playback_is_left_only_when_the_computer_gave_the_memory_back() {
    let mut camera = Camera::entered(7);
    camera.message(Message::Borrow);
    camera.settle();
    camera.message(Message::Leave(Tag(9)));
    camera.settle();
    assert_eq!((camera.port.recalls, camera.done(9)), (1, false));
    camera.message(Message::Returned);
    camera.settle();
    assert!(camera.done(9));
    camera.message(Message::Borrow);
    assert_eq!(camera.port.lent, [true, false]);
}

#[test]
fn a_picture_that_loads_keeps_the_memory() {
    let mut camera = Camera::new();
    camera.choose(1);
    camera.message(SHOW(1));
    camera.message(Message::Borrow);
    camera.settle();
    assert_eq!(camera.port.lent, [false]);
    assert!(camera.done(1));
}
