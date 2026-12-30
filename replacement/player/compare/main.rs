//! `player-compare MEMORY SEED [CHECK=COUNT ...]`: gives stock's functions and the player's the same random input.
//!
//! MEMORY is a copy of the camera's memory from address 0.

mod stock;

use std::collections::BTreeMap;
use std::process::ExitCode;

use stock::{Fault, Stock};
use xm1_player::border::{Frame, PixelPair, Sides};
use xm1_player::geometry::{place, Align, Aspect, Margins, Part, Picture, PictureKind, Placement, Scaling, Target};
use xm1_player::measure::{BlownFrom, Channel, Histogram, MeasuredArea};
use xm1_player::request::{EdgeCompletion, EdgePadding, FilterTable, Passes, ScaleRequest, Turn};
use xm1_player::view::{Display, Drawing, Source, Step};
use xm1_player::zoom::{PartShape, Zoom};
use xm1_player::{BusAddress, Orientation, Refusal, Rotation, Size};

const PICTURE: u32 = 0x7001_0000;
const TARGET: u32 = 0x7002_0000;
const PART: u32 = 0x7003_0000;
const JOB: u32 = 0x7004_0000;
const CONFIGURATION: u32 = 0x7008_0000;
const PIXELS: u32 = 0x7010_0000;

const DECODED: BusAddress = BusAddress(0x4383_cc00);
const BACK: BusAddress = BusAddress(0x42e4_0000);
const SCALED: BusAddress = BusAddress(0x0121_fe84);
const TURNED: BusAddress = BusAddress(0x0121_ad7c);

const SCALER_BLOCK: u32 = 0x014e_ad40;
const SECOND_JOB: u32 = SCALER_BLOCK + 0x30;
const PASSES_LEFT: u32 = SCALER_BLOCK + 0xe4;
const SINGLE_VIEW: u32 = 0x014e_aed8;
const ZOOM_VIEW: u32 = 0x014f_d204;
const STOP_PICTURE_TASK: u32 = 0x0151_52d0;

const DEVICE_CALLS: [u32; 6] = [0x006d_f094, 0x006d_f978, 0x006d_f134, 0x00da_9824, 0x00da_9914, 0x00da_98f4];

struct Random(u64);

impl Random {
    fn below(&mut self, bound: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % u64::from(bound)) as u32
    }

    fn within(&mut self, low: u32, high: u32) -> u32 {
        low + self.below(high - low)
    }

    fn one_in(&mut self, times: u32) -> bool {
        self.below(times) == 0
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u32) as usize]
    }
}

type Requests = Vec<Vec<u32>>;

struct Case {
    input: String,
    owned: Result<Requests, Refusal>,
    stock: Result<Requests, Fault>,
}

type Check = fn(&mut Random, &Stock) -> Case;

const CHECKS: [(&str, Check, u32); 9] = [
    ("place", place_check, 2000),
    ("passes", passes_check, 1000),
    ("frame", frame_check, 500),
    ("complete", complete_check, 500),
    ("single", single_check, 200),
    ("zoomed", zoomed_check, 200),
    ("steps", steps_check, 30),
    ("histogram", histogram_check, 500),
    ("blown", blown_check, 200),
];

const ORIENTATIONS: [Orientation; 4] = [Orientation::Upright, Orientation::Quarter, Orientation::Half, Orientation::ThreeQuarters];

const PHOTOS: [Size; 10] = [
    Size::new(4896, 3264),
    Size::new(4896, 2760),
    Size::new(3264, 3264),
    Size::new(3456, 2304),
    Size::new(3456, 1944),
    Size::new(2304, 2304),
    Size::new(2496, 1664),
    Size::new(2496, 1408),
    Size::new(1664, 1664),
    Size::new(4896, 3672),
];

fn half(value: u32) -> u16 {
    value.try_into().unwrap()
}

fn sides(size: Size) -> [u32; 2] {
    [size.width.into(), size.height.into()]
}

fn scale_words(request: &ScaleRequest) -> Vec<u32> {
    vec![
        request.source.0,
        request.target.0,
        request.source_width,
        request.source_height,
        request.target_width,
        request.target_height,
        request.source_stride,
        request.target_stride,
        request.source_edge.left.into(),
        request.source_edge.right.into(),
    ]
}

fn job(stock: &Stock, address: u32) -> Vec<u32> {
    let mut words = stock.words(address, 8);
    words.extend(stock.halves(address + 0x24, 2).into_iter().map(u32::from));
    words
}

fn write_picture(stock: &Stock, picture: &Picture, kind: u32) {
    let Picture { size, unused, edge, slack, shape, .. } = *picture;
    let native = match picture.kind {
        PictureKind::Still => size,
        PictureKind::Clip { native } => native,
    };
    stock.write(PICTURE, &[0; 0x600]);
    stock.write_words(PICTURE, &[kind]);
    let halves = [native.width, native.height, size.width, size.height, unused.top, unused.bottom, unused.left, unused.right, edge.left, edge.right];
    stock.write_halves(PICTURE + 4, &halves);
    stock.write_halves(PICTURE + 0x1a, &[slack]);
    stock.write_words(PICTURE + 0x1c, &[shape.0, shape.1]);
    stock.write_words(PICTURE + 0x90, &[if picture.kind == PictureKind::Still { 0 } else { 4 }]);
    stock.write_words(PICTURE + 0x1b0, &[if picture.always_whole { 0x20 } else { 0 }]);
}

fn placement_words(placement: &Placement) -> Vec<u32> {
    let Margins { left, right, top, bottom } = placement.borders;
    let mut words = Vec::new();
    words.extend([placement.picture, placement.buffer].into_iter().flat_map(sides));
    words.extend([top, bottom, left, right].map(u32::from));
    words.extend([placement.native, placement.canvas, placement.framed, placement.aligned_canvas].into_iter().flat_map(sides));
    words
}

fn place_check(random: &mut Random, stock: &Stock) -> Case {
    let mut size = if random.one_in(5) {
        Size::new(half(random.within(4, 5000)), half(random.within(4, 3500)))
    } else {
        random.pick(&[PHOTOS[0], PHOTOS[1], PHOTOS[2], PHOTOS[3], PHOTOS[6], PHOTOS[7], Size::new(320, 240), Size::new(160, 120), Size::new(720, 480)])
    };
    if random.one_in(5) {
        size = size.turned();
    }
    let unused = if random.one_in(5) {
        let mut margin = |side: u16| half(random.below(u32::from(side) / 4 + 1));
        Margins { left: margin(size.width), right: margin(size.width), top: margin(size.height), bottom: margin(size.height) }
    } else {
        Margins::default()
    };
    let seen = (u32::from(size.width - unused.left - unused.right), u32::from(size.height - unused.top - unused.bottom));
    let picture = Picture {
        address: DECODED,
        size,
        unused,
        edge: EdgePadding { left: random.pick(&[0, 0, 8, 16]), right: random.pick(&[0, 0, 8, 16]) },
        slack: random.pick(&[0, 0, 8, 16]),
        shape: if random.one_in(3) { random.pick(&[(4896, 3264), (4896, 2760), (3264, 3264), (4, 3), (3, 4)]) } else { seen },
        kind: if random.one_in(7) { PictureKind::Clip { native: random.pick(&[Size::new(1920, 1080), Size::new(1280, 720)]) } } else { PictureKind::Still },
        always_whole: random.one_in(10),
    };
    let (area, canvas) = random.pick(&[
        (Size::new(720, 480), Size::new(720, 480)),
        (Size::new(640, 424), Size::new(640, 480)),
        (Size::new(640, 480), Size::new(640, 480)),
        (Size::new(1920, 1080), Size::new(1920, 1088)),
        (Size::new(320, 240), Size::new(320, 240)),
    ]);
    let aspects = [(0x15555, 0xc000), (0x18000, 0xaaaa), (0x1c71c, 0x9000), (0xc000, 0x15555), (0xaaaa, 0x18000), (0x10000, 0x10000)];
    let align = [Align::Centre, Align::Start, Align::End];
    let target = Target {
        address: BACK,
        area,
        buffer: canvas,
        canvas,
        aspect: random.one_in(2).then(|| random.pick(&aspects)).map(|(width_to_height, height_to_width)| Aspect { width_to_height, height_to_width }),
        scaling: if random.one_in(4) { Scaling::Fill } else { Scaling::Whole },
        orientation: random.pick(&ORIENTATIONS),
        cut_bars: random.one_in(5),
        horizontal: random.pick(&align),
        vertical: random.pick(&align),
    };
    let part = random.one_in(3).then(|| {
        let [width, height] = sides(size).map(|side| random.within(1, side + 1));
        Part { size: Size::new(half(width), half(height)), left: half(random.below(u32::from(size.width) - width + 1)), top: half(random.below(u32::from(size.height) - height + 1)) }
    });

    let owned = place(&picture, &target, part).map(|(request, placement)| {
        let mut placed = placement_words(&placement);
        placed.extend([placement.scale.0, placement.scale.1]);
        vec![scale_words(&request), placed, placement_words(&placement.after_turn(target.orientation))]
    });
    let run = || {
        write_picture(stock, &picture, 0);
        let bits = |align| match align {
            Align::Centre => 0u8,
            Align::Start => 1,
            Align::End => 2,
        };
        stock.write(TARGET, &[0; 0x40]);
        let (width_to_height, height_to_width) = target.aspect.map_or((0, 0), |aspect| (aspect.width_to_height, aspect.height_to_width));
        let [[area_width, area_height], [width, height]] = [area, canvas].map(sides);
        let words = [DECODED.0, if part.is_some() { PART } else { 0 }, BACK.0, area_width, area_height, width, height, width, height, width_to_height, height_to_width];
        stock.write_words(TARGET, &words);
        let scaling = if target.scaling == Scaling::Fill { 1 } else { 2 };
        stock.write(TARGET + 0x2c, &[scaling, target.orientation as u8, target.cut_bars.into(), 0, bits(target.horizontal) | bits(target.vertical) << 3]);
        if let Some(part) = part {
            let [width, height] = sides(part.size);
            stock.write_words(PART, &[width, height, part.left.into(), part.top.into()]);
        }
        let route = stock.call(0x0123_2098, &[TARGET])?;
        stock.call(0x0123_1450, &[PICTURE, JOB, TARGET, route])?;
        let placed = |count| stock.halves(PICTURE + 0x5bc, count).into_iter().map(u32::from).collect::<Vec<_>>();
        let mut before = placed(16);
        before.extend(stock.words(PICTURE + 0x5dc, 2));
        stock.call(0x0123_20ec, &[PICTURE, target.orientation as u32])?;
        Ok(vec![job(stock, JOB), before, placed(16)])
    };
    Case { input: format!("{picture:?} {target:?} {part:?}"), owned, stock: run() }
}

fn passes_check(random: &mut Random, stock: &Stock) -> Case {
    let mut side = |usual: &[u32], most| if random.one_in(3) { random.within(2, most) } else { random.pick(usual) };
    let (source_width, source_height) = (side(&[4896, 3264, 2488, 320, 160], 5000), side(&[3264, 2760, 240, 120], 3500));
    let (target_width, target_height) = (side(&[720, 640, 1920, 160, 48], 1920), side(&[480, 424, 1080, 90], 1080));
    let mut limits: [u8; 5] = std::array::from_fn(|_| random.below(90) as u8);
    limits.sort();
    let filters = FilterTable { limits, filters: std::array::from_fn(|_| random.below(3) as u8) };
    let request = ScaleRequest {
        source: DECODED,
        target: BusAddress(BACK.0 + if random.one_in(20) { 8 } else { 16 * random.below(50) }),
        source_width,
        source_height,
        target_width,
        target_height,
        source_stride: source_width.next_multiple_of(8) + if random.one_in(20) { 4 } else { 0 },
        target_stride: target_width.next_multiple_of(16) + 16 * random.below(4),
        source_edge: EdgePadding::default(),
        rotation: Rotation::None,
    };
    let owned = request.passes().and_then(|passes| {
        let one = |request: ScaleRequest| Ok([scale_words(&request), request.configuration(&filters, SCALED)?.0.to_vec()]);
        Ok(match passes {
            Passes::One(only) => one(only)?.to_vec(),
            Passes::Two { first, second } => [one(first)?, one(second)?].concat(),
        })
    });
    let run = || {
        for call in DEVICE_CALLS {
            stock.answer(call, 0);
        }
        stock.write_words(0x0096_ca50, &[CONFIGURATION]);
        stock.write(CONFIGURATION + 0xc0b0, &[&limits[..], &filters.filters[..]].concat());
        stock.write(JOB, &[0; 0x30]);
        stock.write_words(JOB, &scale_words(&request)[..8]);
        stock.write(SCALER_BLOCK, &[0; 0x198]);
        stock.call(0x0122_058c, &[JOB])?;
        stock.call(0x0122_062c, &[])?;
        let mut requests = Vec::new();
        let jobs: &[u32] = if stock.words(PASSES_LEFT, 1)[0] == 1 { &[SCALER_BLOCK] } else { &[SCALER_BLOCK, SECOND_JOB] };
        for &address in jobs {
            let words = job(stock, address);
            if stock.call(0x0122_0914, &[address])? != 0 {
                return Err(Fault("refused".into()));
            }
            requests.extend([words, stock.words(SCALER_BLOCK + 0x60, 20)]);
        }
        Ok(requests)
    };
    Case { input: format!("{request:?} {filters:?}"), owned, stock: run() }
}

fn pattern(words: u32) -> Vec<u32> {
    (0..words).map(|index| index.wrapping_mul(0x9e37_79b1)).collect()
}

fn frame_check(random: &mut Random, stock: &Stock) -> Case {
    let mut around = |lines: &[u32], columns: &[u32]| Sides { left: random.pick(columns), right: random.pick(columns), top: random.pick(lines), bottom: random.pick(lines) };
    let (borders, padding) = (around(&[0, 0, 1, 2, 3], &[0, 0, 2, 4, 8]), around(&[0, 0, 1, 2, 3], &[0, 0, 2, 4, 8]));
    let (picture_width, picture_height) = (2 * random.within(1, 12), random.within(1, 9));
    let across = picture_width + borders.left + borders.right + padding.left + padding.right;
    let lines = picture_height + borders.top + borders.bottom + padding.top + padding.bottom;
    let frame = Frame {
        picture_width,
        picture_height,
        borders,
        padding,
        stride: across + random.pick(&[0, 0, 2, 8]),
        height: lines + random.below(2),
        colour: PixelPair(0x8080_0000),
    };
    let mut pixels = pattern((lines + 2) * frame.stride / 2);
    let count = pixels.len();
    let owned = frame.draw(&mut pixels).map(|()| vec![pixels]);
    let run = || {
        stock.write_words(PIXELS, &pattern(count as u32));
        stock.write_words(STOP_PICTURE_TASK, &[0]);
        let first = PIXELS + padding.top * frame.stride * 2;
        let words = [first, frame.colour.0, 0, picture_width, picture_height, borders.top, borders.bottom, borders.left, borders.right];
        stock.write_words(JOB, &words);
        stock.write_words(JOB + 0x24, &[padding.top, padding.bottom, padding.left, padding.right, frame.stride, frame.height]);
        stock.call(0x0125_acbc, &[JOB])?;
        Ok(vec![stock.words(PIXELS, count)])
    };
    Case { input: format!("{frame:?}"), owned, stock: run() }
}

fn complete_check(random: &mut Random, stock: &Stock) -> Case {
    let (width, height) = (random.within(2, 40), random.within(1, 12));
    let edge = EdgeCompletion { address: BusAddress(PIXELS), stride: width.next_multiple_of(16) + 16 * random.below(2), width, height };
    let mut pixels = pattern(edge.stride / 2 * (height + 5));
    let count = pixels.len();
    let owned = edge.apply(&mut pixels).map(|()| vec![pixels]);
    let run = || {
        stock.write_words(PIXELS, &pattern(count as u32));
        stock.call(0x0122_07f0, &[0, PIXELS, edge.stride, width, height, 4, 4])?;
        Ok(vec![stock.words(PIXELS, count)])
    };
    Case { input: format!("{edge:?}"), owned, stock: run() }
}

fn decoded(size: Size, photo: Size) -> Picture {
    Picture {
        address: DECODED,
        size,
        unused: Margins::default(),
        edge: EdgePadding::default(),
        slack: 0,
        shape: (photo.width.into(), photo.height.into()),
        kind: PictureKind::Still,
        always_whole: false,
    }
}

/// Each output with its row in stock's table.
const DISPLAYS: [(Display, u32); 5] =
    [(Display::Standard, 0), (Display::Letterbox, 3), (Display::Vga, 7), (Display::High { fill: false }, 6), (Display::High { fill: true }, 6)];

fn drawing_words(drawing: &Drawing) -> Result<Requests, Refusal> {
    let mut requests = Vec::new();
    for step in drawing.steps() {
        match step {
            Step::Scale(request) => requests.push(scale_words(&request)),
            Step::Turn(request) => match request.turn(TURNED)? {
                Turn::Engine(words) => requests.push(words.to_vec()),
                Turn::Processor { .. } => return Err(Refusal::Rotation),
            },
            Step::Frame { memory, frame: Frame { colour, picture_width, picture_height, borders, padding: _, stride, height } } => requests.push(vec![
                memory.0,
                colour.0,
                picture_width,
                picture_height,
                borders.top,
                borders.bottom,
                borders.left,
                borders.right,
                stride,
                height,
            ]),
            Step::Complete(_) => {}
        }
    }
    if let Some(area) = drawing.measured() {
        requests.push(vec![area.top, area.bottom, area.left, area.right, area.stride, area.height]);
    }
    Ok(requests)
}

struct View {
    prepare: u32,
    border: u32,
    turn: u32,
    measured: bool,
}

const SINGLE: View = View { prepare: 0x0122_94cc, border: 0x0122_5b20, turn: 0x0122_5bfc, measured: true };
const ZOOMED: View = View { prepare: 0x0123_7548, border: 0x0123_4e1c, turn: 0x0123_4ef4, measured: false };

impl View {
    fn stock(&self, stock: &Stock, display: (Display, u32), orientation: Orientation, set_up: impl Fn(&Stock)) -> Result<Requests, Fault> {
        const REQUEST: u32 = 0x7005_0000;
        for call in DEVICE_CALLS {
            stock.answer(call, 0);
        }
        stock.answer(0x0121_e668, display.1);
        stock.answer(0x0121_e844, if display.0 == (Display::High { fill: true }) { 1 } else { 2 });
        stock.answer(0x0121_c98c, BACK.0);
        stock.answer(0x0123_7504, 0);
        stock.keep_request(0x0125_a278, REQUEST);
        stock.keep_request(0x0125_a3a8, REQUEST);
        set_up(stock);
        let kept = |indices: &[u32]| indices.iter().map(|index| stock.words(REQUEST + index * 4, 1)[0]).collect::<Vec<_>>();

        stock.call(self.prepare, &[])?;
        stock.call(0x0122_062c, &[])?;
        let mut requests = vec![job(stock, SCALER_BLOCK)];
        if stock.words(PASSES_LEFT, 1)[0] != 1 {
            requests.push(job(stock, SECOND_JOB));
        }
        stock.call(self.border, &[])?;
        requests.push(kept(&[1, 2, 4, 5, 6, 7, 8, 9, 14, 15]));
        if orientation != Orientation::Upright {
            stock.write(SINGLE_VIEW + 0x6be, &[1]);
            stock.call(self.turn, &[])?;
            stock.call(0x0122_0cc8, &[])?;
            requests.push(stock.words(SCALER_BLOCK + 0xb0, 6));
        }
        if self.measured {
            stock.call(0x0125_2608, &[1, 0])?;
            requests.push(kept(&[1, 2, 3, 4, 6, 7]));
        }
        Ok(requests)
    }
}

fn copy_picture(stock: &Stock, to: u32) {
    let picture = stock.bytes(PICTURE, 0x5f0);
    stock.write(to, &picture);
}

fn single_check(random: &mut Random, stock: &Stock) -> Case {
    let photo = random.pick(&PHOTOS);
    let (source, size) = if random.one_in(3) { (Source::Preview, random.pick(&[Size::new(320, 240), Size::new(160, 120)])) } else { (Source::Photo, photo) };
    let (display, orientation) = (random.pick(&DISPLAYS), random.pick(&ORIENTATIONS));
    let picture = decoded(size, photo);
    let owned = Drawing::single(&picture, source, display.0, orientation, BACK).and_then(|drawing| drawing_words(&drawing));
    let requests = SINGLE.stock(stock, display, orientation, |stock| {
        write_picture(stock, &picture, u32::from(source == Source::Preview));
        copy_picture(stock, SINGLE_VIEW + 0x14);
        stock.write(SINGLE_VIEW + 0x6bd, &[orientation as u8]);
    });
    Case { input: format!("{photo:?} {source:?} {display:?} {orientation:?}"), owned, stock: requests }
}

fn zoomed_check(random: &mut Random, stock: &Stock) -> Case {
    let photo = random.pick(&PHOTOS);
    let (shape, across, down, aspect_row) = random.pick(&[(PartShape::ThreeToTwo, 3, 2, 1), (PartShape::SixteenToNine, 16, 9, 2), (PartShape::TwoToThree, 2, 3, 4)]);
    let [photo_width, photo_height] = sides(photo);
    let width = 16 * random.within(32, photo_width.min(photo_height * across / down) / 16 + 1);
    let height = width * down / across & !1;
    let left = 8 * random.below((photo_width - width) / 8 + 1);
    let part = Part { size: Size::new(half(width), half(height)), left: half(left), top: half(random.below(photo_height - height + 1)) };
    let (display, orientation) = (random.pick(&DISPLAYS), random.pick(&ORIENTATIONS));
    let picture = decoded(photo, photo);
    let owned = Drawing::zoomed(&picture, part, shape, display.0, orientation, BACK).and_then(|drawing| drawing_words(&drawing));
    let requests = ZOOMED.stock(stock, display, orientation, |stock| {
        write_picture(stock, &picture, 0);
        stock.write(ZOOM_VIEW, &[0; 0x1800]);
        stock.write_halves(ZOOM_VIEW + 0x1c, &[part.top, part.left, part.size.width, part.size.height]);
        stock.write(ZOOM_VIEW + 0x2a, &[1]);
        stock.write_words(ZOOM_VIEW + 0x2c, &[PICTURE]);
        stock.write(ZOOM_VIEW + 0x34, &[orientation as u8]);
        stock.write_words(ZOOM_VIEW + 0x1664, &[aspect_row]);
        stock.write(SINGLE_VIEW + 0x6bd, &[orientation as u8]);
    });
    Case { input: format!("{photo:?} {part:?} {display:?} {orientation:?}"), owned, stock: requests }
}

fn steps_check(random: &mut Random, stock: &Stock) -> Case {
    const CLOSEST: u32 = 0x8f;
    const FARTHER: u32 = 0x90;
    let photo = random.pick(&PHOTOS);
    let (shape, row) = random.pick(&[(PartShape::ThreeToTwo, 0), (PartShape::SixteenToNine, 1), (PartShape::TwoToThree, 2)]);
    let owned = Zoom::start(photo, shape, None).map(|zoom| {
        let steps = std::iter::successors(Some(zoom.closest()), |zoom| zoom.farther());
        steps.map(|zoom| zoom.part()).map(|part| vec![part.top.into(), part.left.into(), part.size.width.into(), part.size.height.into()]).collect()
    });
    let run = || {
        for screen_call in [0x0121_b2a0, 0x0121_b1bc, 0x0121_b258, 0x0121_b2cc, 0x0121_b354, 0x0121_b3b0, 0x0064_744c] {
            stock.answer(screen_call, 0);
        }
        stock.answer(0x0123_5ac0, row);
        write_picture(stock, &decoded(photo, photo), 0);
        stock.write(ZOOM_VIEW, &[0; 0x1800]);
        stock.write_words(ZOOM_VIEW + 0x2c, &[PICTURE]);
        stock.call(0x00eb_884c, &[ZOOM_VIEW + 0x3c])?;
        stock.call(0x0123_61ec, &[CLOSEST])?;
        let mut steps = Vec::new();
        while stock.bytes(ZOOM_VIEW + 0x2a, 1)[0] != 0 {
            steps.push(stock.halves(ZOOM_VIEW + 0x1c, 4).into_iter().map(u32::from).collect());
            stock.call(0x0123_61ec, &[FARTHER])?;
        }
        Ok(steps)
    };
    Case { input: format!("{photo:?} {shape:?}"), owned, stock: run() }
}

fn histogram_check(random: &mut Random, stock: &Stock) -> Case {
    const COUNTS: u32 = 0x7000_2000;
    let (left, right) = (random.below(30), random.below(30));
    let area = MeasuredArea {
        top: random.below(20),
        bottom: random.below(20),
        left,
        right,
        stride: (left + right + 8 + 2 * random.within(1, 60)).next_multiple_of(2),
        height: random.within(44, 90),
    };
    let (channel, component) = random.pick(&[(Channel::Luma, 0), (Channel::Red, 1), (Channel::Green, 2), (Channel::Blue, 3)]);
    let pixels = pattern(area.stride / 2 * area.height);
    let run = || {
        stock.write_words(PIXELS, &pixels);
        stock.write_words(STOP_PICTURE_TASK, &[0]);
        stock.write_words(JOB, &[area.top, area.bottom, left, right, PIXELS, area.stride, area.height, component, COUNTS]);
        stock.call(0x0125_b7dc, &[JOB])?;
        Ok(vec![stock.words(COUNTS, 256)])
    };
    Case { input: format!("{area:?} {channel:?}"), owned: Histogram::count(&pixels, &area, channel).map(|counts| vec![counts.0.to_vec()]), stock: run() }
}

fn blown_check(random: &mut Random, stock: &Stock) -> Case {
    const MARK: u32 = 0x8080_0000;
    let (width, height, from) = (2 * random.within(4, 60), random.within(4, 60), random.within(100, 256) as u8);
    let pixels = pattern(width * height / 2);
    let marked = pixels.iter().map(|&pair| if BlownFrom(from).marks(pair) { MARK } else { pair }).collect();
    let run = || {
        let output = PIXELS + pixels.len() as u32 * 4;
        stock.write_words(PIXELS, &pixels);
        stock.write_words(STOP_PICTURE_TASK, &[0]);
        stock.write_words(JOB, &[PIXELS, 0, output, MARK]);
        stock.write(JOB + 0x10, &[1, from, 0x80, 0x80]);
        stock.write_halves(JOB + 0x14, &[half(width), half(height)]);
        stock.call(0x0125_bf14, &[JOB])?;
        Ok(vec![stock.words(output, pixels.len())])
    };
    Case { input: format!("{width}x{height} from {from}"), owned: Ok(vec![marked]), stock: run() }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [memory, seed, wanted @ ..] = &arguments[..] else {
        eprintln!("player-compare MEMORY SEED [CHECK=COUNT ...]");
        return ExitCode::from(2);
    };
    let memory = std::fs::read(memory).expect("MEMORY is readable");
    let seed: u64 = seed.parse().expect("SEED is a number");
    let wanted: BTreeMap<&str, u32> =
        wanted.iter().map(|check| check.split_once('=').expect("CHECK=COUNT")).map(|(name, count)| (name, count.parse().expect("COUNT is a number"))).collect();
    assert!(wanted.keys().all(|name| CHECKS.iter().any(|(check, ..)| check == name)), "unknown check");

    let mut different = 0;
    for (name, check, usual) in CHECKS {
        let count = if wanted.is_empty() { usual } else { wanted.get(name).copied().unwrap_or(0) };
        if count == 0 {
            continue;
        }
        let mut random = Random((seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let stock = Stock::new(&memory);
        let (mut equal, mut refused, mut both, mut wrong) = (0, 0, 0, 0);
        for _ in 0..count {
            let case = check(&mut random, &stock);
            match (&case.owned, &case.stock) {
                (Ok(owned), Ok(stock)) if owned == stock => equal += 1,
                (Err(_), Ok(_)) => refused += 1,
                (Err(_), Err(_)) => both += 1,
                _ => {
                    wrong += 1;
                    if wrong <= 3 {
                        println!("{name}: {}\n  owned {:x?}\n  stock {:x?}", case.input, case.owned, case.stock.as_ref().map_err(|fault| &fault.0));
                    }
                }
            }
        }
        println!("{name}: {count} cases, {equal} equal, {wrong} different, {both} refused by both, {refused} refused only by the player");
        different += wrong;
    }
    ExitCode::from(u8::from(different != 0))
}
