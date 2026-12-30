//! Stock's requests for each view: single photo `0x012294cc` and `0x01225bfc`; zoom
//! `0x01237548` and `0x01234ef4`.

use crate::border::{Frame, PixelPair, Sides};
use crate::geometry::{place, Align, Aspect, Part, Picture, Placement, Scaling, Target};
use crate::request::{EdgeCompletion, EdgePadding, Passes, ScaleRequest};
use crate::zoom::PartShape;
use crate::measure::MeasuredArea;
use crate::{BusAddress, Orientation, Refusal, Rotation, Size};

const BEFORE_TURN: BusAddress = BusAddress(0x4638_4c00);

/// Luma 0, as stock's `0x0121df50` returns it for kind 0.
const BLACK: PixelPair = PixelPair(0x8080_0000);

/// The outputs of stock's table at `0x0121c80c`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Standard,
    Letterbox,
    Vga,
    High { fill: bool },
}

impl Display {
    pub const fn area(self) -> Size {
        match self {
            Self::Standard => Size::new(720, 480),
            Self::Letterbox => Size::new(640, 424),
            Self::Vga => Size::new(640, 480),
            Self::High { .. } => Size::new(1920, 1080),
        }
    }

    const fn lines(self) -> u16 {
        match self {
            Self::High { .. } => 1080,
            _ => 480,
        }
    }

    const fn aligned_lines(self) -> u16 {
        self.lines().next_multiple_of(16)
    }

    const fn vertical(self) -> Align {
        match self {
            Self::High { .. } => Align::Start,
            _ => Align::Centre,
        }
    }

    fn target(self, orientation: Orientation, back: BusAddress, lines: u16) -> Target {
        let canvas = Size::new(self.area().width, lines);
        Target {
            address: if orientation == Orientation::Upright { back } else { BEFORE_TURN },
            area: self.area(),
            buffer: canvas,
            canvas,
            aspect: None,
            scaling: Scaling::Whole,
            orientation,
            cut_bars: false,
            horizontal: Align::Centre,
            vertical: self.vertical(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The small JPEG. Its bars are cut off.
    Preview,
    Photo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Scale(ScaleRequest),
    Complete(EdgeCompletion),
    Turn(ScaleRequest),
    Frame { memory: BusAddress, frame: Frame },
}

const MOST_STEPS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawing {
    steps: [Option<Step>; MOST_STEPS],
    measured: Option<MeasuredArea>,
}

impl Drawing {
    pub fn steps(&self) -> impl Iterator<Item = Step> + '_ {
        self.steps.iter().flatten().copied()
    }

    /// `None` when only a part of the photo or a thumbnail is drawn.
    pub const fn measured(&self) -> Option<MeasuredArea> {
        self.measured
    }

    pub fn blank(display: Display, back: BusAddress) -> Self {
        let (width, lines) = (u32::from(display.area().width), u32::from(display.lines()));
        let frame = Frame {
            picture_width: 0,
            picture_height: 0,
            borders: Sides { right: width, top: lines, ..Sides::default() },
            padding: Sides::default(),
            stride: width,
            height: lines,
            colour: BLACK,
        };
        Self { steps: [Some(Step::Frame { memory: back, frame }), None, None, None, None], measured: None }
    }

    pub fn single(picture: &Picture, source: Source, display: Display, orientation: Orientation, back: BusAddress) -> Result<Self, Refusal> {
        let lines = if orientation == Orientation::Upright { display.lines() } else { display.aligned_lines() };
        let scaling = match display {
            Display::High { fill: true } => Scaling::Fill,
            _ => Scaling::Whole,
        };
        let target = Target { scaling, cut_bars: source == Source::Preview, ..display.target(orientation, back, lines) };
        Self::placed(picture, &target, None, back)
    }

    pub fn zoomed(picture: &Picture, part: Part, shape: PartShape, display: Display, orientation: Orientation, back: BusAddress) -> Result<Self, Refusal> {
        let aspect = match shape {
            PartShape::ThreeToTwo => Aspect { width_to_height: 0x18000, height_to_width: 0xaaaa },
            PartShape::SixteenToNine => Aspect { width_to_height: 0x1_c71c, height_to_width: 0x9000 },
            PartShape::TwoToThree => Aspect { width_to_height: 0xaaaa, height_to_width: 0x18000 },
        };
        let target = Target { aspect: Some(aspect), ..display.target(orientation, back, display.aligned_lines()) };
        Self::placed(picture, &target, Some(part), back)
    }

    /// The scaler needs `tile.left` in multiples of 8 and writes widths in multiples of 16.
    pub fn tile(picture: &Picture, tile: Tile, display: Display, back: BusAddress) -> Result<Self, Refusal> {
        let stride = u32::from(display.area().width);
        let request = ScaleRequest {
            source: picture.address,
            target: BusAddress(back.0 + (stride * u32::from(tile.top) + u32::from(tile.left)) * crate::BYTES_PER_PIXEL),
            source_width: picture.size.width.into(),
            source_height: picture.size.height.into(),
            target_width: tile.size.width.into(),
            target_height: tile.size.height.into(),
            source_stride: u32::from(picture.size.width) + u32::from(picture.slack),
            target_stride: stride,
            source_edge: EdgePadding::default(),
            rotation: Rotation::None,
        };
        let [first, between, second] = scaling_steps(request)?;
        Ok(Self { steps: [first, between, second, None, None], measured: None })
    }

    fn placed(picture: &Picture, target: &Target, part: Option<Part>, back: BusAddress) -> Result<Self, Refusal> {
        let (request, before) = place(picture, target, part)?;
        let after = before.after_turn(target.orientation);
        let [first, between, second] = scaling_steps(request)?;
        let turn = (target.orientation != Orientation::Upright).then(|| Step::Turn(turn_request(&before, &after, target.orientation, back)));
        let frame = Step::Frame { memory: target.address, frame: frame(&before) };
        let measured = part.is_none().then(|| MeasuredArea::of(&after));
        Ok(Self { steps: [first, between, second, Some(frame), turn], measured })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub left: u16,
    pub top: u16,
    pub size: Size,
}

fn scaling_steps(request: ScaleRequest) -> Result<[Option<Step>; 3], Refusal> {
    let passes = request.passes()?;
    let between = passes.completed_between().map(Step::Complete);
    Ok(match passes {
        Passes::One(one) => [Some(Step::Scale(one)), None, None],
        Passes::Two { first, second } => [Some(Step::Scale(first)), between, Some(Step::Scale(second))],
    })
}

fn turn_request(before: &Placement, after: &Placement, orientation: Orientation, to: BusAddress) -> ScaleRequest {
    ScaleRequest {
        source: BEFORE_TURN,
        target: to,
        source_width: before.aligned_canvas.width.into(),
        source_height: before.aligned_canvas.height.into(),
        target_width: after.aligned_canvas.width.into(),
        target_height: after.aligned_canvas.height.into(),
        source_stride: before.buffer.width.into(),
        target_stride: after.buffer.width.into(),
        source_edge: EdgePadding::default(),
        rotation: orientation.rotation(),
    }
}

fn frame(placement: &Placement) -> Frame {
    Frame {
        picture_width: placement.picture.width.into(),
        picture_height: placement.picture.height.into(),
        borders: Sides {
            left: placement.borders.left.into(),
            right: placement.borders.right.into(),
            top: placement.borders.top.into(),
            bottom: placement.borders.bottom.into(),
        },
        padding: Sides::default(),
        stride: placement.buffer.width.into(),
        height: placement.buffer.height.into(),
        colour: BLACK,
    }
}
