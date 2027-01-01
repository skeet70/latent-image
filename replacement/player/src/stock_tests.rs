//! Requests that stock's own code made from the same input, run natively.

use crate::geometry::{Margins, Part, Picture, PictureKind};
use crate::request::{EdgePadding, FilterTable, ScaleRequest, Turn};
use crate::view::{Display, Drawing, Grid, Source, Step};
use crate::zoom::{Direction, PartShape, Zoom};
use crate::{BusAddress, Orientation, Refusal, Rotation, Size};

const BACK: BusAddress = BusAddress(0x42e4_0000);
const COMPLETED: BusAddress = BusAddress(0x0121_ad7c);

fn picture(size: Size, photo: Size) -> Picture {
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

#[derive(Debug, PartialEq, Eq)]
enum Request {
    /// Source, target, source size, target size, strides.
    Scale([u32; 8]),
    Turn([u32; 6]),
}

fn requests(drawing: Result<Drawing, Refusal>) -> Vec<Request> {
    let requests = drawing.unwrap();
    let requests = requests.steps().filter_map(|step| match step {
        Step::Scale(r) => Some(Request::Scale([
            r.source.0,
            r.target.0,
            r.source_width,
            r.source_height,
            r.target_width,
            r.target_height,
            r.source_stride,
            r.target_stride,
        ])),
        Step::Turn(r) => match r.turn(COMPLETED) {
            Ok(Turn::Engine(words)) => Some(Request::Turn(words)),
            other => panic!("{other:?}"),
        },
        Step::Complete(_) | Step::Frame { .. } => None,
    });
    requests.collect()
}

const THREE_TO_TWO: Size = Size::new(4896, 3264);
const WIDE: Size = Size::new(4896, 2760);
const SQUARE: Size = Size::new(3264, 3264);

fn single(photo: Size, display: Display, orientation: Orientation) -> Vec<Request> {
    requests(Drawing::single(&picture(photo, photo), Source::Photo, display, orientation, BACK))
}

#[test]
fn a_landscape_photo_takes_one_request() {
    assert_eq!(
        single(THREE_TO_TWO, Display::Letterbox, Orientation::Upright),
        [Request::Scale([1132710912, 1122274304, 4896, 3264, 636, 424, 4896, 640])]
    );
    assert_eq!(
        single(WIDE, Display::High { fill: true }, Orientation::Upright),
        [Request::Scale([1132740288, 1122238464, 4896, 2754, 1920, 1080, 4896, 1920])]
    );
}

#[test]
fn a_portrait_photo_is_scaled_and_then_turned() {
    for (orientation, format) in [(Orientation::Quarter, 1), (Orientation::ThreeQuarters, 3)] {
        assert_eq!(
            single(THREE_TO_TWO, Display::Letterbox, orientation),
            [
                Request::Scale([1132710912, 1565665536, 4896, 3264, 848, 564, 4896, 848]),
                Request::Scale([1565665536, 1178266480, 848, 564, 424, 282, 848, 480]),
                Request::Turn([format, 480, 640, 1178094592, 1122238464, 18984316]),
            ]
        );
    }
    assert_eq!(
        single(THREE_TO_TWO, Display::High { fill: false }, Orientation::Quarter),
        [
            Request::Scale([1132710912, 1179400192, 4896, 3264, 1080, 720, 4896, 1088]),
            Request::Turn([1, 1088, 1920, 1178094592, 1122238464, 18984316]),
        ]
    );
    assert_eq!(
        single(SQUARE, Display::Letterbox, Orientation::Half),
        [
            Request::Scale([1132710912, 1178130640, 3264, 3264, 424, 424, 3264, 640]),
            Request::Turn([2, 640, 480, 1178094592, 1122238464, 18984316]),
        ]
    );
}

#[test]
fn a_preview_loses_the_bars_around_a_wide_photo() {
    let preview = picture(Size::new(320, 240), WIDE);
    assert_eq!(
        requests(Drawing::single(&preview, Source::Preview, Display::Standard, Orientation::Upright, BACK)),
        [Request::Scale([1132730112, 1122291744, 320, 180, 720, 405, 320, 720])]
    );
}

#[test]
fn a_magnified_part_fills_the_display() {
    let zoomed = |photo, part, shape, display, orientation| requests(Drawing::zoomed(&picture(photo, photo), part, shape, display, orientation, BACK));
    assert_eq!(
        zoomed(THREE_TO_TWO, Part { size: Size::new(768, 512), left: 2064, top: 1376 }, PartShape::ThreeToTwo, Display::Letterbox, Orientation::Upright),
        [Request::Scale([1146188832, 1122274304, 768, 512, 636, 424, 4896, 640])]
    );
    assert_eq!(
        zoomed(THREE_TO_TWO, Part { size: Size::new(512, 768), left: 2192, top: 1248 }, PartShape::TwoToThree, Display::Letterbox, Orientation::Quarter),
        [
            Request::Scale([1144935712, 1178096560, 512, 768, 424, 636, 4896, 480]),
            Request::Turn([1, 480, 640, 1178094592, 1122238464, 18984316]),
        ]
    );
    assert_eq!(
        zoomed(WIDE, Part { size: Size::new(768, 432), left: 0, top: 2328 }, PartShape::SixteenToNine, Display::High { fill: true }, Orientation::Upright),
        [Request::Scale([1155506688, 1122238464, 768, 432, 1920, 1080, 4896, 1920])]
    );
}

fn parts_from_closest(photo: Size, shape: PartShape) -> Vec<(u16, u16, u16, u16)> {
    let closest = Zoom::start(photo, shape, None).unwrap().closest();
    core::iter::successors(Some(closest), |zoom| zoom.farther())
        .map(|zoom| {
            let Part { size, left, top } = zoom.part();
            (size.width, size.height, left, top)
        })
        .collect()
}

#[test]
fn zoom_steps_have_stock_sizes() {
    assert_eq!(
        parts_from_closest(THREE_TO_TWO, PartShape::ThreeToTwo),
        [
            (768, 512, 2064, 1376), (784, 522, 2056, 1371), (864, 576, 2016, 1344), (960, 640, 1968, 1312), (1056, 704, 1920, 1280),
            (1152, 768, 1872, 1248), (1264, 842, 1816, 1211), (1392, 928, 1752, 1168), (1536, 1024, 1680, 1120), (1696, 1130, 1600, 1067),
            (1872, 1248, 1512, 1008), (2064, 1376, 1416, 944), (2272, 1514, 1312, 875), (2496, 1664, 1200, 800), (2752, 1834, 1072, 715),
            (3040, 2026, 928, 619), (3344, 2228, 776, 518), (3680, 2452, 608, 406), (4032, 2688, 432, 288), (4448, 2964, 224, 150),
        ]
    );
    assert_eq!(
        parts_from_closest(SQUARE, PartShape::TwoToThree),
        [
            (512, 768, 1376, 1248), (528, 792, 1368, 1236), (576, 864, 1344, 1200), (640, 960, 1312, 1152), (704, 1056, 1280, 1104),
            (768, 1152, 1248, 1056), (848, 1272, 1208, 996), (928, 1392, 1168, 936), (1024, 1536, 1120, 864), (1136, 1704, 1064, 780),
            (1248, 1872, 1008, 696), (1376, 2064, 944, 600), (1504, 2256, 880, 504), (1664, 2496, 800, 384), (1840, 2760, 712, 252),
            (2016, 3024, 624, 120),
        ]
    );
}

#[test]
fn moving_ends_at_the_photo_s_edges_in_every_orientation() {
    for orientation in [Orientation::Upright, Orientation::Quarter, Orientation::Half, Orientation::ThreeQuarters] {
        let start = Zoom::start(THREE_TO_TWO, PartShape::ThreeToTwo, None).unwrap().closest();
        let far = |direction| (0..100).fold(start, |zoom, _| zoom.moved(direction, orientation)).part();
        let seen = [Direction::Up, Direction::Right, Direction::Down, Direction::Left].map(|direction| {
            let part = far(direction);
            (part.left, part.top)
        });
        let clockwise = [(2064, 0), (4128, 1376), (2064, 2752), (0, 1376)];
        let first = match orientation {
            Orientation::Upright => 0,
            Orientation::Quarter => 3,
            Orientation::Half => 2,
            Orientation::ThreeQuarters => 1,
        };
        assert_eq!(seen, core::array::from_fn(|i| clockwise[(first + i) % 4]), "{orientation:?}");
    }
}

#[test]
fn a_photo_as_small_as_the_smallest_part_cannot_be_magnified() {
    assert_eq!(Zoom::start(Size::new(640, 480), PartShape::ThreeToTwo, None), Err(Refusal::Shape));
}

#[test]
fn the_scaler_gets_stock_s_words() {
    let filters = FilterTable { limits: [10, 15, 20, 30, 40], filters: [0, 1, 2, 2, 1, 2] };
    let request = ScaleRequest {
        source: BusAddress(1132710912),
        target: BACK,
        source_width: 4896,
        source_height: 3264,
        target_width: 640,
        target_height: 424,
        source_stride: 4896,
        target_stride: 640,
        source_edge: EdgePadding::default(),
        rotation: Rotation::None,
    };
    assert_eq!(
        request.configuration(&filters, BusAddress(0x0121_fe84)).map(|words| words.0),
        Ok([0, 2, 0, 0, 1132710912, 4896, 4896, 3264, 0, 0, 1122238464, 640, 0, 0, 640, 424, 0, 0, 0, 19005060])
    );
    let second = ScaleRequest { source_width: 640, source_height: 424, target_width: 320, target_height: 212, source_stride: 640, ..request };
    assert_eq!(
        second.configuration(&filters, BusAddress(0x0121_fe84)).map(|words| words.0),
        Ok([0, 1, 0, 0, 1132710912, 640, 640, 432, 0, 0, 1122238464, 640, 0, 0, 320, 216, 0, 0, 0, 19005060])
    );
    assert_eq!(ScaleRequest { target: BusAddress(BACK.0 + 8), ..request }.configuration(&filters, COMPLETED), Err(Refusal::Alignment));
}

#[test]
fn a_thumbnail_shows_only_its_photo_inside_its_cell_and_undistorted() {
    for photo in [Size::new(4896, 3264), Size::new(4896, 2760), Size::new(3264, 3264)] {
        let preview = picture(Size::new(160, 120), photo);
        for display in [Display::Standard, Display::Letterbox, Display::Vga, Display::High { fill: false }] {
            for grid in [Grid::Nine, Grid::Hundred] {
                let cell = grid.tile(4, display);
                let steps: Vec<_> = Drawing::tile(&preview, Source::Preview, cell, display, BACK).unwrap().steps().collect();
                let [Step::Scale(request)] = steps[..] else { panic!("{photo:?} {display:?} {grid:?}: {steps:?}") };
                let case = format!("{photo:?} {display:?} {grid:?} {request:?}");

                let shown = |start: u32, base: u32, stride: u32| ((start - base) / 2 % stride, (start - base) / 2 / stride);
                let (left, top) = shown(request.source.0, preview.address.0, request.source_stride);
                let bars = (120 - (160 * u32::from(photo.height) / u32::from(photo.width)).min(120)) / 2;
                assert!(left + request.source_width <= 160 && top >= bars && top + request.source_height <= 120 - bars, "{case}");

                let (left, top) = shown(request.target.0, BACK.0, request.target_stride);
                let (first, size) = ((u32::from(cell.left), u32::from(cell.top)), cell.size);
                assert!(left >= first.0 && left + request.target_width <= first.0 + u32::from(size.width), "{case}");
                assert!(top >= first.1 && top + request.target_height <= first.1 + u32::from(size.height), "{case}");
                assert_eq!((left % 8, request.target_width % 16, request.target_height % 8), (0, 0, 0), "{case}");

                let across = f64::from(request.target_width) / f64::from(request.source_width);
                let down = f64::from(request.target_height) / f64::from(request.source_height);
                assert!((across / down - 1.0).abs() < 0.04, "{across} {down} {case}");
            }
        }
    }
}
