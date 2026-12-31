use crate::erase::{Count, Deletion, End, Erase, Next};
use crate::geometry::{Margins, Picture, PictureKind};
use crate::pieces::PieceKind;
use crate::request::EdgePadding;
use crate::session::*;
use crate::view::{Display, Grid, Step};
use crate::zoom::Direction;
use crate::{BusAddress, Orientation, Size};

const FIRST: PictureId = PictureId(1);
const SECOND: PictureId = PictureId(2);

fn decoded(size: Size, photo: Size) -> Picture {
    Picture {
        address: BusAddress(0x4383_cc00),
        size,
        unused: Margins::default(),
        edge: EdgePadding::default(),
        slack: 0,
        shape: (photo.width.into(), photo.height.into()),
        kind: PictureKind::Still,
        always_whole: false,
    }
}

fn header() -> Header {
    let photo = Size::new(4896, 3264);
    Header {
        preview: Some(decoded(Size::new(320, 240), photo)),
        photo: decoded(photo, photo),
        photo_bytes: 4_881_787,
        orientation: Orientation::Upright,
        focus_point: Some((4000, 300)),
    }
}

struct Camera {
    player: Player,
    request: Option<Action>,
    reports: Vec<Report>,
    on_display: Option<BusAddress>,
    display_changes: bool,
}

impl Camera {
    fn new() -> Self {
        Self { player: Player::new(Display::Letterbox), request: None, reports: vec![], on_display: None, display_changes: false }
    }

    fn event(&mut self, event: Event) {
        for action in self.player.handle(event).iter() {
            match action {
                Action::Report(report) => self.reports.push(report),
                Action::Display(buffer, _) => {
                    assert_ne!(self.on_display, Some(buffer), "the player shows the buffer it drew into while it was on the display");
                    self.on_display = Some(buffer);
                    self.display_changes = true;
                }
                Action::DisplayOff => {
                    assert!(self.request.is_none(), "live view would share a device with {:?}", self.request);
                    self.on_display = None;
                    self.display_changes = true;
                }
                Action::Reset(..) => self.request = Some(action),
                Action::Resume(..) => self.request = Some(action),
                Action::Read(..) | Action::Decode(..) | Action::ReadPiece(..) | Action::Draw(..) | Action::Measure(..) => {
                    assert!(self.request.is_none(), "{action:?} while {:?} is under way", self.request);
                    assert!(!self.display_changes, "{action:?} while a buffer changes");
                    self.request = Some(action);
                }
            }
        }
    }

    fn command(&mut self, command: Command) {
        self.event(Event::Command(command));
    }

    fn answer(&mut self, answer: Answer) {
        let number = match self.request.take() {
            Some(
                Action::Read(number, _)
                | Action::Decode(number, ..)
                | Action::ReadPiece(number, ..)
                | Action::Resume(number, _)
                | Action::Draw(number, _)
                | Action::Measure(number, ..)
                | Action::Reset(number, _),
            ) => number,
            other => panic!("nothing to answer: {other:?}"),
        };
        self.event(Event::Answer(number, answer));
    }

    fn succeed(&mut self) -> bool {
        if self.display_changes {
            self.event(Event::FrameInterrupt);
            self.display_changes = false;
            self.event(Event::FrameInterrupt);
            return true;
        }
        let answer = match self.request {
            None => return false,
            Some(Action::Read(..)) => Answer::Read(Ok(header())),
            Some(Action::Decode(.., piece) | Action::Resume(_, piece)) if piece.kind == PieceKind::MoreFollows => Answer::InputNeeded,
            Some(Action::Decode(..) | Action::Resume(..)) => Answer::Decoded(Ok(())),
            Some(Action::ReadPiece(..)) => Answer::PieceRead(Ok(())),
            Some(Action::Measure(..)) => Answer::Measured,
            Some(Action::Draw(..)) => Answer::Drawn,
            Some(_) => Answer::Reset(Ok(())),
        };
        self.answer(answer);
        true
    }

    fn settle(&mut self) {
        for _ in 0..2000 {
            if !self.succeed() {
                return;
            }
        }
        panic!("the player never comes to rest");
    }

    fn until(&mut self, reached: impl Fn(&Action) -> bool) {
        while !self.request.as_ref().is_some_and(&reached) {
            assert!(self.succeed(), "never reached; reports: {:?}", self.reports);
        }
    }

    fn shown(id: PictureId) -> Self {
        let mut camera = Self::new();
        camera.command(Command::Show(id));
        camera.settle();
        camera
    }

    fn last(&self) -> Report {
        *self.reports.last().unwrap()
    }

    fn shows(&self, id: PictureId) -> bool {
        matches!(self.last(), Report::Shown { picture, image: Image::Photo, .. } if picture == id)
    }

    fn part_width(&self) -> Option<u16> {
        match self.last() {
            Report::Shown { zoom, .. } => zoom.map(|zoom| zoom.part().size.width),
            other => panic!("{other:?}"),
        }
    }
}

fn is_decode(action: &Action) -> bool {
    matches!(action, Action::Decode(..))
}

fn is_photo_decode(action: &Action) -> bool {
    matches!(action, Action::Decode(_, _, Image::Photo, _))
}

#[test]
fn a_picture_appears_as_preview_and_then_in_full() {
    let camera = Camera::shown(FIRST);
    assert_eq!(
        camera.reports,
        [
            Report::Loading(FIRST),
            Report::Shown { picture: FIRST, image: Image::Preview, zoom: None },
            Report::Shown { picture: FIRST, image: Image::Photo, zoom: None },
        ]
    );
}

/// The scaler requests and buffer changes of stock's PLAY, RIGHT and LEFT in the emulator: source, target, source size,
/// target size.
#[test]
fn opening_and_browsing_submit_what_stock_submitted() {
    let wide = Size::new(4896, 2760);
    let read = Header { preview: Some(decoded(Size::new(320, 240), wide)), photo: decoded(wide, wide), ..header() };
    let mut camera = Camera { player: Player::new(Display::Standard), ..Camera::new() };
    let mut submitted = vec![];
    for picture in [PictureId(3), PictureId(1), PictureId(3)] {
        camera.command(Command::Show(picture));
        loop {
            if let Some(Action::Draw(_, Step::Scale(r))) = camera.request {
                assert_eq!((r.source_stride, r.target_stride), (r.source_width, 720));
                submitted.push([r.source.0, r.target.0, r.source_width, r.source_height, r.target_width, r.target_height]);
            }
            let more = match camera.request {
                Some(Action::Read(..)) => {
                    camera.answer(Answer::Read(Ok(read)));
                    true
                }
                _ => camera.succeed(),
            };
            if !more {
                break;
            }
        }
        assert_eq!(camera.on_display, Some(BusAddress(0x42e4_0000)));
    }
    let preview = [0x4384_1700, 0x4324_9020, 320, 180, 720, 405];
    let photo = [0x4383_cc00, 0x42e4_d020, 4896, 2760, 720, 405];
    assert_eq!(submitted, [preview, photo, preview, photo, preview, photo]);
}

#[test]
fn a_photo_that_cannot_be_read_after_its_preview_is_reported_and_the_next_one_works() {
    let mut camera = Camera::new();
    camera.command(Command::Show(PictureId(1)));
    camera.until(|action| matches!(action, Action::Decode(_, _, Image::Photo, _)));
    camera.answer(Answer::PieceRead(Err(ReadFailure::NoCard)));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(PictureId(1), Failure::Read(ReadFailure::NoCard)));
    camera.command(Command::Show(PictureId(2)));
    camera.settle();
    assert!(camera.shows(PictureId(2)));
}

#[test]
fn an_output_that_stays_the_same_draws_nothing() {
    let mut camera = Camera::shown(PictureId(1));
    camera.command(Command::Output(Display::Letterbox));
    assert_eq!(camera.request, None);
}

#[test]
fn playback_opens_again_after_it_was_left() {
    let mut camera = Camera::shown(PictureId(1));
    camera.command(Command::Leave);
    camera.settle();
    assert_eq!(camera.last(), Report::Left);
    camera.player.enter(Display::Letterbox, DisplayBuffer::First);
    camera.command(Command::Show(PictureId(2)));
    camera.settle();
    assert!(camera.shows(PictureId(2)));
}

#[test]
fn a_picture_counts_as_shown_after_the_second_frame_interrupt() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    while !camera.display_changes {
        camera.succeed();
    }
    camera.event(Event::FrameInterrupt);
    assert_eq!(camera.last(), Report::Loading(FIRST));
    camera.display_changes = false;
    camera.event(Event::FrameInterrupt);
    assert_eq!(camera.last(), Report::Shown { picture: FIRST, image: Image::Preview, zoom: None });
}

#[test]
fn the_last_key_wins_at_every_moment() {
    for steps in 0..40 {
        let mut camera = Camera::new();
        camera.command(Command::Show(FIRST));
        for _ in 0..steps {
            camera.succeed();
        }
        camera.command(Command::Show(PictureId(9)));
        camera.command(Command::Show(SECOND));
        camera.settle();
        assert!(camera.shows(SECOND), "after {steps} steps: {:?}", camera.reports);
        assert!(!camera.reports.iter().any(|report| matches!(report, Report::Shown { picture: PictureId(9), .. })));
    }
}

#[test]
fn leaving_ends_at_every_moment_and_gives_everything_back() {
    for steps in 0..40 {
        let mut camera = Camera::new();
        camera.command(Command::Show(FIRST));
        for _ in 0..steps {
            camera.succeed();
        }
        camera.command(Command::Leave);
        camera.settle();
        assert_eq!(camera.last(), Report::Left, "after {steps} steps");
        assert_eq!(camera.on_display, None);
        camera.command(Command::Show(SECOND));
        assert!(!camera.succeed(), "the player works after it left");
    }
}

#[test]
fn leaving_ends_after_any_order_of_keys_and_faults() {
    for seed in 0..3000u32 {
        let mut state = seed;
        let mut roll = |sides: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % sides
        };
        let mut camera = Camera::new();
        for _ in 0..60 {
            match roll(16) {
                0 => camera.command(Command::Show(PictureId(roll(3)))),
                1 => camera.command(Command::ShowPage(page(4))),
                2 => camera.command(Command::ZoomIn),
                3 => camera.command(Command::ZoomOut),
                4 => camera.command(Command::ZoomToFocusPoint),
                5 => camera.command(Command::Move(Direction::Down)),
                6 if roll(2) == 0 => camera.command(Command::Details(roll(2) == 0)),
                6 => camera.command(Command::Output(Display::High { fill: roll(2) == 0 })),
                7 | 8 => match camera.request {
                    Some(Action::Read(..)) if roll(2) == 0 => camera.answer(Answer::Read(Ok(Header { photo_bytes: 20_000_000, ..header() }))),
                    Some(Action::Read(..)) => camera.answer(Answer::Read(Err(ReadFailure::File))),
                    Some(Action::ReadPiece(..)) => camera.answer(Answer::PieceRead(Err(ReadFailure::NoCard))),
                    Some(Action::Decode(..)) if roll(2) == 0 => camera.answer(Answer::Decoded(Err(DecodeFailure::TooLarge))),
                    Some(Action::Decode(..) | Action::Draw(_, Step::Scale(_) | Step::Turn(_))) => camera.answer(Answer::LimitReached),
                    Some(Action::Reset(..)) if roll(4) == 0 => camera.answer(Answer::Reset(Err(Lost))),
                    _ => {}
                },
                _ => {
                    camera.succeed();
                }
            }
        }
        camera.command(Command::Leave);
        camera.settle();
        assert_eq!(camera.last(), Report::Left, "seed {seed}");
    }
}

#[test]
fn leaving_ends_without_frame_interrupts() {
    let mut camera = Camera::shown(FIRST);
    camera.command(Command::Leave);
    camera.event(Event::FrameInterruptsStopped);
    assert_eq!(camera.last(), Report::Left);
}

#[test]
fn a_damaged_picture_is_reported_and_the_next_one_works() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.until(is_photo_decode);
    camera.answer(Answer::Decoded(Err(DecodeFailure::Damaged)));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(FIRST, Failure::Decode(DecodeFailure::Damaged)));
    camera.command(Command::Show(SECOND));
    camera.settle();
    assert!(camera.shows(SECOND));
}

#[test]
fn a_picture_larger_than_the_decoder_s_memory_is_never_decoded() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    let huge = Size::new(8000, 6000);
    camera.answer(Answer::Read(Ok(Header { photo: decoded(huge, huge), ..header() })));
    assert!(!camera.request.as_ref().is_some_and(is_decode));
    camera.settle();
    assert!(matches!(camera.last(), Report::CannotDisplay(FIRST, Failure::Request(_))));
}

#[test]
fn a_card_pulled_during_a_read_is_reported() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.answer(Answer::Read(Err(ReadFailure::NoCard)));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(FIRST, Failure::Read(ReadFailure::NoCard)));
}

#[test]
fn a_silent_decoder_that_resets_is_used_again() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.until(is_decode);
    camera.answer(Answer::LimitReached);
    assert!(matches!(camera.request, Some(Action::Reset(_, Device::Decoder))));
    camera.answer(Answer::Reset(Ok(())));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(FIRST, Failure::NoAnswer(Device::Decoder)));
    camera.command(Command::Show(FIRST));
    camera.settle();
    assert!(camera.shows(FIRST));
}

fn camera_with_lost_decoder() -> Camera {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.until(is_decode);
    camera.answer(Answer::LimitReached);
    camera.answer(Answer::Reset(Err(Lost)));
    assert!(camera.reports.contains(&Report::DeviceLost(Device::Decoder)));
    camera.settle();
    camera
}

#[test]
fn a_lost_decoder_gets_no_further_request() {
    let mut camera = camera_with_lost_decoder();
    camera.command(Command::Show(SECOND));
    camera.answer(Answer::Read(Ok(header())));
    assert!(!camera.request.as_ref().is_some_and(is_decode));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(SECOND, Failure::Unusable(Device::Decoder)));
}

#[test]
fn the_user_can_leave_with_a_lost_decoder() {
    let mut camera = camera_with_lost_decoder();
    camera.command(Command::Leave);
    camera.settle();
    assert_eq!(camera.last(), Report::Left);
}

#[test]
fn a_silent_scaler_is_reset() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.until(|action| matches!(action, Action::Draw(_, Step::Scale(_))));
    camera.answer(Answer::LimitReached);
    assert!(matches!(camera.request, Some(Action::Reset(_, Device::Scaler))));
    camera.answer(Answer::Reset(Ok(())));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(FIRST, Failure::NoAnswer(Device::Scaler)));
}

#[test]
fn a_late_answer_changes_nothing() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.until(is_decode);
    let Some(Action::Decode(old, ..)) = camera.request else { unreachable!() };
    camera.command(Command::Show(SECOND));
    let reports = camera.reports.len();
    camera.event(Event::Answer(old, Answer::Decoded(Ok(()))));
    assert_eq!((camera.player.stale_answers(), camera.reports.len()), (1, reports));
    camera.settle();
    assert!(camera.shows(SECOND));
}

fn camera_with_long_photo() -> Camera {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.answer(Answer::Read(Ok(Header { photo_bytes: 20_000_000, ..header() })));
    camera
}

#[test]
fn a_long_photo_reaches_the_decoder_in_pieces_without_gaps() {
    let mut camera = camera_with_long_photo();
    let mut pieces = vec![];
    while !camera.shows(FIRST) {
        if let Some(Action::Decode(_, _, Image::Photo, piece) | Action::ReadPiece(_, _, piece)) = camera.request {
            pieces.push((piece.offset, piece.bytes, piece.kind));
        }
        assert!(camera.succeed());
    }
    assert_eq!(
        pieces,
        [
            (0, 8_089_600, PieceKind::MoreFollows),
            (8_089_600, 8_089_600, PieceKind::MoreFollows),
            (16_179_200, 3_820_800, PieceKind::Last),
        ]
    );
}

#[test]
fn a_card_pulled_between_two_pieces_frees_the_waiting_decoder() {
    let mut camera = camera_with_long_photo();
    camera.until(|action| matches!(action, Action::ReadPiece(..)));
    camera.answer(Answer::PieceRead(Err(ReadFailure::NoCard)));
    assert!(matches!(camera.request, Some(Action::Reset(_, Device::Decoder))));
    camera.answer(Answer::Reset(Ok(())));
    camera.settle();
    assert_eq!(camera.last(), Report::CannotDisplay(FIRST, Failure::Read(ReadFailure::NoCard)));
}

#[test]
fn details_follow_the_whole_photo_and_not_the_preview_or_a_part() {
    let mut camera = Camera::new();
    camera.command(Command::Details(true));
    camera.command(Command::Show(FIRST));
    camera.settle();
    camera.command(Command::ZoomIn);
    camera.settle();
    assert!(matches!(camera.last(), Report::Shown { zoom: Some(_), .. }));
    camera.command(Command::ZoomOut);
    camera.settle();
    assert_eq!(camera.reports.iter().filter(|&&report| report == Report::Measured(FIRST)).count(), 2);
}

#[test]
fn details_switched_on_later_measure_the_photo_on_the_display() {
    let mut camera = Camera::shown(FIRST);
    camera.command(Command::Details(true));
    let Some(Action::Measure(_, memory, _)) = camera.request else { panic!("{:?}", camera.request) };
    assert_eq!(Some(memory), camera.on_display);
    camera.settle();
    assert_eq!(camera.last(), Report::Measured(FIRST));
}

#[test]
fn zooming_in_and_out_returns_to_the_whole_photo() {
    let mut camera = Camera::shown(FIRST);
    let mut widths = vec![];
    for command in [Command::ZoomIn, Command::ZoomIn, Command::ZoomOut, Command::ZoomOut, Command::ZoomOut] {
        camera.command(command);
        camera.settle();
        widths.push(camera.part_width());
    }
    assert_eq!(widths, [Some(4448), Some(4032), Some(4448), None, None]);
}

#[test]
fn quick_zoom_keys_add_up() {
    let mut camera = Camera::shown(FIRST);
    for _ in 0..3 {
        camera.command(Command::ZoomIn);
    }
    camera.settle();
    assert_eq!(camera.part_width(), Some(3680));
}

#[test]
fn zoom_needs_no_second_decode_and_starts_only_with_the_full_photo() {
    let mut camera = Camera::new();
    camera.command(Command::Show(FIRST));
    camera.until(is_photo_decode);
    camera.command(Command::ZoomIn);
    camera.settle();
    assert_eq!(camera.part_width(), None);
    camera.command(Command::ZoomIn);
    assert!(matches!(camera.request, Some(Action::Draw(..))));
}

#[test]
fn zooming_to_the_focus_point_shows_it() {
    let mut camera = Camera::shown(FIRST);
    camera.command(Command::ZoomToFocusPoint);
    camera.settle();
    let Report::Shown { zoom: Some(zoom), .. } = camera.last() else { panic!("{:?}", camera.last()) };
    let part = zoom.part();
    assert_eq!(part.size, Size::new(768, 512));
    assert!((part.left..part.left + 768).contains(&4000) && (part.top..part.top + 512).contains(&300));
    camera.command(Command::Move(Direction::Left));
    camera.settle();
    let Report::Shown { zoom: Some(moved), .. } = camera.last() else { panic!("{:?}", camera.last()) };
    assert!(moved.part().left < part.left);
}

fn page(pictures: u8) -> Page {
    Page { grid: if pictures > 9 { Grid::Hundred } else { Grid::Nine }, first: PictureId(0), pictures }
}

#[test]
fn a_page_shows_the_other_pictures_around_a_damaged_one() {
    let mut camera = Camera::new();
    camera.command(Command::ShowPage(page(9)));
    camera.until(|action| matches!(action, Action::Decode(_, PictureId(4), ..)));
    camera.answer(Answer::Decoded(Err(DecodeFailure::Damaged)));
    camera.settle();
    assert_eq!(camera.reports, [Report::CellFailed(PictureId(4), Failure::Decode(DecodeFailure::Damaged)), Report::PageShown]);
}

#[test]
fn a_full_page_ends_and_a_key_interrupts_it() {
    let mut camera = Camera::new();
    camera.command(Command::ShowPage(page(100)));
    camera.settle();
    assert_eq!(camera.last(), Report::PageShown);
    camera.command(Command::ShowPage(page(100)));
    camera.command(Command::Show(SECOND));
    camera.settle();
    assert!(camera.shows(SECOND));
}

#[test]
fn every_cell_lies_on_the_display_in_steps_the_scaler_takes() {
    for display in [Display::Standard, Display::Letterbox, Display::Vga, Display::High { fill: false }] {
        for grid in [Grid::Nine, Grid::Hundred] {
            for cell in 0..grid.cells() {
                let tile = grid.tile(cell, display);
                let lines = if let Display::High { .. } = display { 1080 } else { 480 };
                assert!(tile.left + tile.size.width <= display.area().width && tile.top + tile.size.height <= lines, "{display:?} {grid:?} {cell}");
                assert_eq!((tile.left % 8, tile.size.width % 16, tile.size.height % 8), (0, 0, 0), "{display:?} {grid:?} {cell}");
                let next = grid.tile((cell + 1) % grid.cells(), display);
                assert!(next.left >= tile.left + tile.size.width || next.left < tile.left, "{display:?} {grid:?} {cell}");
            }
        }
    }
}

#[test]
fn a_page_starts_on_a_cleared_buffer() {
    let mut camera = Camera::shown(FIRST);
    camera.command(Command::ShowPage(page(1)));
    let Some(Action::Draw(_, Step::Frame { memory, frame })) = camera.request else { panic!("{:?}", camera.request) };
    assert_ne!(Some(memory), camera.on_display);
    let mut pixels = vec![1; 640 * 480 / 2];
    frame.draw(&mut pixels).unwrap();
    assert!(pixels.iter().all(|&pair| pair == 0x8080_0000));
}

#[test]
fn a_page_stops_reading_when_the_card_is_gone() {
    let mut camera = Camera::new();
    camera.command(Command::ShowPage(page(9)));
    camera.until(|action| matches!(action, Action::Read(..)));
    camera.answer(Answer::Read(Err(ReadFailure::NoCard)));
    camera.settle();
    assert_eq!(camera.reports, [Report::CellFailed(PictureId(0), Failure::Read(ReadFailure::NoCard)), Report::PageShown]);
}

#[test]
fn a_new_output_draws_the_same_picture_again() {
    let mut camera = Camera::shown(FIRST);
    camera.reports.clear();
    camera.command(Command::Output(Display::High { fill: false }));
    camera.settle();
    assert!(camera.shows(FIRST));
}

#[test]
fn erasing_all_skips_protected_pictures_and_counts_them() {
    let (mut erase, mut next) = Erase::start((0..3).map(PictureId));
    while let Next::Delete(picture) = next {
        next = erase.deleted(picture, if picture == PictureId(1) { Deletion::Protected } else { Deletion::Done });
    }
    assert_eq!(next, Next::Ended(End::Finished, Count { erased: 2, protected: 1 }));
}

#[test]
fn erasing_stops_at_the_first_failure() {
    let (mut erase, first) = Erase::start((0..3).map(PictureId));
    assert_eq!(first, Next::Delete(PictureId(0)));
    assert_eq!(erase.deleted(PictureId(0), Deletion::Done), Next::Delete(PictureId(1)));
    assert_eq!(erase.deleted(PictureId(1), Deletion::Failed), Next::Ended(End::Failed(PictureId(1)), Count { erased: 1, protected: 0 }));
}

#[test]
fn erasing_stops_between_two_pictures_when_asked() {
    let (mut erase, _) = Erase::start((0..3).map(PictureId));
    erase.stop();
    assert_eq!(erase.deleted(PictureId(0), Deletion::Done), Next::Ended(End::Stopped, Count { erased: 1, protected: 0 }));
}
