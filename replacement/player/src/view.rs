//! Stock's requests for each view: single photo `0x012294cc` and `0x01225bfc`; zoom
//! `0x01237548` and `0x01234ef4`.

use crate::border::{Frame, PixelPair, Sides};
use crate::geometry::{place, Align, Aspect, Part, Picture, Placement, Scaling, Target};
use crate::request::{EdgeCompletion, EdgePadding, Passes, ScaleRequest};
use crate::zoom::PartShape;
use crate::measure::MeasuredArea;
use crate::{BusAddress, Orientation, Refusal, Size};

const BEFORE_TURN: BusAddress = BusAddress(0x4638_4c00);

/// Luma 0, as stock's `0x0121df50` returns it for kind 0.
pub(crate) const BLACK: PixelPair = PixelPair(0x8080_0000);
/// Stock's sign for a photo that it cannot show.
pub(crate) const GREY: PixelPair = PixelPair(0x8080_8080);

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

/// Holds what the steps are made of, because it lies on a small task stack several times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawing {
    picture: Option<ScaleRequest>,
    frame: Option<(BusAddress, Frame)>,
    turn: Option<ScaleRequest>,
    measured: Option<MeasuredArea>,
}

impl Drawing {
    pub fn steps(&self) -> impl Iterator<Item = Step> + '_ {
        (0..).map_while(|index| self.step(index))
    }

    pub fn step(&self, index: usize) -> Option<Step> {
        let mut index = index;
        if let Some(Ok(passes)) = self.picture.map(ScaleRequest::passes) {
            match (passes, index) {
                (Passes::One(one), 0) => return Some(Step::Scale(one)),
                (Passes::Two { first, .. }, 0) => return Some(Step::Scale(first)),
                (Passes::Two { .. }, 1) => return passes.completed_between().map(Step::Complete),
                (Passes::Two { second, .. }, 2) => return Some(Step::Scale(second)),
                (Passes::One(_), _) => index -= 1,
                (Passes::Two { .. }, _) => index -= 3,
            }
        }
        if let Some((memory, frame)) = self.frame {
            if index == 0 {
                return Some(Step::Frame { memory, frame });
            }
            index -= 1;
        }
        self.turn.filter(|_| index == 0).map(Step::Turn)
    }

    /// `None` when only a part of the photo or a thumbnail is drawn.
    pub const fn measured(&self) -> Option<MeasuredArea> {
        self.measured
    }

    pub fn blank(display: Display, back: BusAddress, colour: PixelPair) -> Self {
        let (width, lines) = (u32::from(display.area().width), u32::from(display.lines()));
        let frame = Frame {
            picture_width: 0,
            picture_height: 0,
            borders: Sides { right: width, top: lines, ..Sides::default() },
            padding: Sides::default(),
            stride: width,
            height: lines,
            colour,
        };
        Self { picture: None, frame: Some((back, frame)), turn: None, measured: None }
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

    /// Fills whole steps of the scaler, which would otherwise read and write past the picture: the photo loses a little at
    /// two sides instead.
    pub fn tile(picture: &Picture, source: Source, tile: Tile, display: Display, back: BusAddress) -> Result<Self, Refusal> {
        let size = tile.filled_by(picture.shape);
        let left = tile.left + (tile.size.width - size.width) / 2;
        let top = tile.top + (tile.size.height - size.height) / 2;
        let stride = u32::from(display.area().width);
        let target = Target {
            address: BusAddress(back.0 + (stride * u32::from(top) + u32::from(left)) * crate::BYTES_PER_PIXEL),
            area: size,
            buffer: Size::new(display.area().width, size.height),
            canvas: size,
            aspect: None,
            scaling: Scaling::Fill,
            orientation: Orientation::Upright,
            cut_bars: source == Source::Preview,
            horizontal: Align::Centre,
            vertical: Align::Centre,
        };
        let (request, _) = place(picture, &target, None)?;
        request.passes()?;
        Ok(Self { picture: Some(request), frame: None, turn: None, measured: None })
    }

    fn placed(picture: &Picture, target: &Target, part: Option<Part>, back: BusAddress) -> Result<Self, Refusal> {
        let (request, before) = place(picture, target, part)?;
        let after = before.after_turn(target.orientation);
        request.passes()?;
        Ok(Self {
            picture: Some(request),
            frame: Some((target.address, frame(&before))),
            turn: (target.orientation != Orientation::Upright).then(|| turn_request(&before, &after, target.orientation, back)),
            measured: part.is_none().then(|| MeasuredArea::of(&after)),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub left: u16,
    pub top: u16,
    pub size: Size,
}

impl Tile {
    /// What a photo of this shape takes of the tile, in steps of the scaler.
    fn filled_by(self, shape: (u32, u32)) -> Size {
        const WIDTHS: u32 = 16;
        const HEIGHTS: u32 = 8;
        let (width, height) = (u32::from(self.size.width), u32::from(self.size.height));
        let (across, down) = (u64::from(shape.0.max(1)), u64::from(shape.1.max(1)));
        let nearest = |side: u32, of: u64, to: u64, step: u32, most: u32| {
            let fitted = (u64::from(side) * of / to).min(most.into()) as u32;
            ((fitted + step / 2) / step * step).clamp(step, most)
        };
        if u64::from(height) * across >= u64::from(width) * down {
            Size::new(width as u16, nearest(width, down, across, HEIGHTS, height) as u16)
        } else {
            Size::new(nearest(height, across, down, WIDTHS, width) as u16, height as u16)
        }
    }
}

/// How a page of thumbnails is laid out. The interface draws its frame from the same numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grid {
    Nine,
    Hundred,
}

impl Grid {
    pub const fn columns(self) -> u8 {
        match self {
            Self::Nine => 3,
            Self::Hundred => 10,
        }
    }

    pub const fn cells(self) -> u8 {
        self.columns() * self.columns()
    }

    /// The scaler takes left edges in multiples of 8, widths in multiples of 16 and heights in multiples of 8.
    pub fn tile(self, cell: u8, display: Display) -> Tile {
        let (left, top, across, down, size) = match (self, display) {
            (Self::Nine, Display::Standard) => (24, 12, 232, 148, Size::new(208, 136)),
            (Self::Nine, Display::Letterbox | Display::Vga) => (16, 17, 208, 148, Size::new(192, 128)),
            (Self::Nine, Display::High { .. }) => (160, 27, 560, 354, Size::new(480, 320)),
            (Self::Hundred, Display::Standard) => (40, 8, 64, 43, Size::new(64, 40)),
            (Self::Hundred, Display::Letterbox | Display::Vga) => (0, 8, 64, 43, Size::new(64, 40)),
            (Self::Hundred, Display::High { .. }) => (168, 18, 160, 105, Size::new(144, 96)),
        };
        let (row, column) = (u16::from(cell / self.columns()), u16::from(cell % self.columns()));
        Tile { left: left + column * across, top: top + row * down, size }
    }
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
