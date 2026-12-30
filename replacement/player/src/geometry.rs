//! Where a decoded picture goes on the display: stock's placement at `0x01231450` and `0x012320ec`.

use crate::{BusAddress, EdgePadding, Orientation, Refusal, Rotation, ScaleRequest, Size, BYTES_PER_PIXEL};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Margins {
    pub left: u16,
    pub right: u16,
    pub top: u16,
    pub bottom: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureKind {
    Still,
    /// The still picture of a clip, shown at eight tenths.
    Clip { native: Size },
}

/// A decoded picture in memory, before any turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub address: BusAddress,
    pub size: Size,
    /// Decoded pixels that are not part of the photo.
    pub unused: Margins,
    pub edge: EdgePadding,
    /// Pixels after each line beyond the picture and its edge padding.
    pub slack: u16,
    /// Width to height as the photo is meant to be seen.
    pub shape: (u32, u32),
    pub kind: PictureKind,
    pub always_whole: bool,
}

/// The visible part when zoomed in, in pixels of the photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub size: Size,
    pub left: u16,
    pub top: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scaling {
    Fill,
    Whole,
}

/// 16.16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Aspect {
    pub width_to_height: u32,
    pub height_to_width: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Centre,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub address: BusAddress,
    pub area: Size,
    pub buffer: Size,
    pub canvas: Size,
    pub aspect: Option<Aspect>,
    pub scaling: Scaling,
    pub orientation: Orientation,
    /// Cuts the bars off a 4:3 preview that holds a photo of another shape.
    pub cut_bars: bool,
    pub horizontal: Align,
    pub vertical: Align,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub picture: Size,
    /// The frame drawn around a clip; the picture itself for a photo.
    pub framed: Size,
    /// The clip's own size at this scale; the picture itself for a photo.
    pub native: Size,
    pub borders: Margins,
    pub buffer: Size,
    pub canvas: Size,
    pub aligned_canvas: Size,
    /// Source pixels per display pixel, 20.12.
    pub scale: (u32, u32),
}

fn quotient(numerator: u32, denominator: u32) -> Result<u32, Refusal> {
    numerator.checked_div(denominator).ok_or(Refusal::EmptyPicture)
}

fn per(numerator: u32, denominator: u32) -> Result<u32, Refusal> {
    quotient(numerator << 16, denominator)
}

fn up_to_eight(value: u16) -> u16 {
    value.wrapping_add(7) & !7
}

struct Crop {
    size: (u32, u32),
    unused: Margins,
}

fn crop(picture: &Picture, target: &Target, part: Option<Part>) -> Result<Crop, Refusal> {
    let mut unused = picture.unused;
    if target.cut_bars {
        let shape = per(picture.shape.0, picture.shape.1)?;
        let (width, height) = (u32::from(picture.size.width), u32::from(picture.size.height));
        unused = if shape < FOUR_TO_THREE {
            let kept = (height * shape) >> 16;
            let spare = width.checked_sub(kept).ok_or(Refusal::Shape)?;
            Margins { left: (spare / 2) as u16, right: (spare - spare / 2) as u16, top: 0, bottom: 0 }
        } else {
            let kept = per(width, shape)?;
            let spare = height.checked_sub(kept).ok_or(Refusal::Shape)?;
            Margins { left: 0, right: 0, top: (spare / 2) as u16, bottom: (spare - spare / 2) as u16 }
        };
    }
    let size = match part {
        Some(part) => part.size,
        None => Size::new(
            picture.size.width.checked_sub(unused.left).and_then(|w| w.checked_sub(unused.right)).ok_or(Refusal::Shape)?,
            picture.size.height.checked_sub(unused.top).and_then(|h| h.checked_sub(unused.bottom)).ok_or(Refusal::Shape)?,
        ),
    };
    if size.width == 0 || size.height == 0 {
        return Err(Refusal::EmptyPicture);
    }
    Ok(Crop { size: (size.width.into(), size.height.into()), unused })
}

const FOUR_TO_THREE: u32 = 0x15555;

fn whole_groups(width: u32) -> u32 {
    width & !3
}

struct Fitted {
    source: (u32, u32),
    picture: (u32, u32),
    framed: (u32, u32),
    native: (u32, u32),
}

fn plain(source: (u32, u32), picture: (u32, u32)) -> Fitted {
    Fitted { source, picture, framed: picture, native: picture }
}

fn fit_clip(crop: (u32, u32), area: (u32, u32), wider: bool, native: Size) -> Result<Fitted, Refusal> {
    let shape = per(crop.0, crop.1)?;
    let source = (crop.0, per(crop.0, shape)?);
    let framed = if wider {
        (area.0, per(area.0, shape)?)
    } else {
        (per(area.1, per(crop.1, crop.0)?)?, area.1)
    };
    let width = (framed.0 * 8 / 10) & !15;
    let picture = (width, per(width, shape)?);
    let scale = quotient(source.0 << 12, width)?;
    let shown = |pixels: u16| quotient(u32::from(pixels) << 12, scale);
    Ok(Fitted { source, picture, framed, native: (shown(native.width)?, shown(native.height)?) })
}

fn fit_wider(crop: (u32, u32), area: (u32, u32), scaling: Scaling, aspect: Aspect) -> Result<Fitted, Refusal> {
    let area_shape = per(area.0, area.1)?;
    let shape = per(crop.0, crop.1)?;
    match scaling {
        Scaling::Fill => {
            let width = per(crop.1, per(area.1, area.0)?)?;
            let source = if width < 4 {
                (1, per(1, area_shape)?.max(1))
            } else if width & 3 != 0 {
                (whole_groups(width), per(whole_groups(width), area_shape)?)
            } else {
                (width, crop.1)
            };
            Ok(plain(source, area))
        }
        Scaling::Whole => {
            let height = (per(area.0, aspect.width_to_height)? & 0xffff).clamp(1, area.1);
            let width = if crop.0 & 3 != 0 { whole_groups(crop.0) } else { crop.0 };
            Ok(plain((width, per(width, shape)?), (area.0, height)))
        }
    }
}

fn fit_taller(crop: (u32, u32), area: (u32, u32), scaling: Scaling, aspect: Aspect) -> Result<Fitted, Refusal> {
    if scaling == Scaling::Fill {
        return Ok(plain((crop.0, per(crop.0, per(area.0, area.1)?)?), area));
    }
    let shape = per(crop.0, crop.1)?;
    let mut width = (per(area.1, aspect.height_to_width)? & 0xffff).clamp(1, area.0);
    let mut source = (per(crop.1, per(crop.1, crop.0)?)?, crop.1);
    let scale = quotient(source.0 << 12, width)?;
    if source.0 < 4 {
        source.0 = 4;
        if scale <= 0x1000 {
            width = whole_groups(quotient(0x4000, scale)?.min(area.0));
        }
    } else if source.0 & 3 != 0 {
        source.0 = whole_groups(source.0);
        source.1 = per(source.0, shape)?;
    }
    if width < 4 {
        width = 4;
        if scale > 0x1000 {
            source.0 = whole_groups(scale >> 10);
        }
    }
    Ok(plain(source, (whole_groups(width), area.1)))
}

fn split(spare: u32, spare_area: u32, align: Align) -> (u16, u16) {
    let first = (spare & 0xffff) >> 1;
    let last = spare.wrapping_sub(first);
    let shift = (spare_area & 0xffff) >> 1;
    match align {
        Align::Centre => (first as u16, last as u16),
        Align::Start => (first.wrapping_sub(shift) as u16, last.wrapping_add(shift) as u16),
        Align::End => (first.wrapping_add(shift) as u16, last.wrapping_sub(shift) as u16),
    }
}

/// `horizontal` and `vertical` name sides of the seen picture; memory holds it unturned.
fn before_turn(target: &Target) -> (Align, Align) {
    let flipped = |align| match align {
        Align::Centre => Align::Centre,
        Align::Start => Align::End,
        Align::End => Align::Start,
    };
    let (horizontal, vertical) = (target.horizontal, target.vertical);
    match target.orientation {
        Orientation::Upright => (horizontal, vertical),
        Orientation::Quarter => (vertical, flipped(horizontal)),
        Orientation::Half => (flipped(horizontal), flipped(vertical)),
        Orientation::ThreeQuarters => (flipped(vertical), horizontal),
    }
}

/// The first scale request for `picture`, and its place on the canvas before any turn.
pub fn place(picture: &Picture, target: &Target, part: Option<Part>) -> Result<(ScaleRequest, Placement), Refusal> {
    let quarter = target.orientation.is_quarter();
    let scaling = if quarter || picture.always_whole { Scaling::Whole } else { target.scaling };
    let shape = part.map_or(picture.shape, |part| (part.size.width.into(), part.size.height.into()));
    let shape = (shape.0.max(1), shape.1.max(1));
    if shape.0 > 0xffff || shape.1 > 0xffff {
        return Err(Refusal::Shape);
    }
    let aspect = match target.aspect {
        Some(aspect) => aspect,
        None => Aspect { width_to_height: per(shape.0, shape.1)?, height_to_width: per(shape.1, shape.0)? },
    };
    let turned = |size: Size| if quarter { size.turned() } else { size };
    let (area, buffer, canvas) = (turned(target.area), turned(target.buffer), turned(target.canvas));
    if area.width > canvas.width || area.height > canvas.height {
        return Err(Refusal::Target);
    }

    let crop = crop(picture, target, part)?;
    let room = (u32::from(area.width), u32::from(area.height));
    let wider = per(room.0, room.1)? < per(crop.size.0, crop.size.1)?;
    let fitted = match picture.kind {
        PictureKind::Clip { native } if !target.cut_bars => fit_clip(crop.size, room, wider, native)?,
        _ if wider => fit_wider(crop.size, room, scaling, aspect)?,
        _ => fit_taller(crop.size, room, scaling, aspect)?,
    };

    let size = |(width, height): (u32, u32)| Size::new(width as u16, height as u16);
    let aligned_canvas = Size::new(up_to_eight(canvas.width), up_to_eight(canvas.height));
    let (horizontal, vertical) = before_turn(target);
    let spare = |whole: u16, used: u32| u32::from(whole).wrapping_sub(used);
    let (left, right) = split(spare(canvas.width, fitted.picture.0), spare(canvas.width, room.0), horizontal);
    let (top, bottom) = split(spare(canvas.height, fitted.picture.1), spare(canvas.height, room.1), vertical);
    let borders = Margins { left: left & !7, right: right.wrapping_add(left & 7), top, bottom };

    let (from_left, from_top) = match part {
        Some(part) if target.cut_bars => (part.left.wrapping_add(crop.unused.left), part.top.wrapping_add(crop.unused.top)),
        Some(part) => (part.left, part.top),
        None => (
            (u32::from(picture.size.width).wrapping_sub(fitted.source.0) >> 1) as u16,
            (u32::from(picture.size.height).wrapping_sub(fitted.source.1) >> 1) as u16,
        ),
    };
    let stride = u32::from(picture.size.width) + u32::from(picture.edge.left) + u32::from(picture.edge.right) + u32::from(picture.slack);
    // Rounding can make the source a line taller than the picture, so the first line may be -1.
    let pixel = |base: BusAddress, stride: u32, left: u16, top: u16| {
        let pixels = stride as i32 * i32::from(top as i16) + i32::from(left as i16);
        BusAddress(base.0.wrapping_add_signed(pixels * BYTES_PER_PIXEL as i32))
    };
    let request = ScaleRequest {
        source: pixel(picture.address, stride, from_left, from_top),
        target: pixel(target.address, buffer.width.into(), borders.left, borders.top),
        source_width: fitted.source.0,
        source_height: fitted.source.1,
        target_width: fitted.picture.0,
        target_height: fitted.picture.1,
        source_stride: stride,
        target_stride: buffer.width.into(),
        source_edge: picture.edge,
        rotation: Rotation::None,
    };
    let placement = Placement {
        picture: size(fitted.picture),
        framed: size(fitted.framed),
        native: size(fitted.native),
        borders,
        buffer,
        canvas,
        aligned_canvas,
        scale: (quotient(fitted.source.0 << 12, fitted.picture.0)?, quotient(fitted.source.1 << 12, fitted.picture.1)?),
    };
    Ok((request, placement))
}

impl Placement {
    pub fn after_turn(self, orientation: Orientation) -> Self {
        let Margins { left, right, top, bottom } = self.borders;
        let borders = match orientation {
            Orientation::Upright => self.borders,
            Orientation::Quarter => Margins { left: bottom, right: top, top: left, bottom: right },
            Orientation::Half => Margins { left: right, right: left, top: bottom, bottom: top },
            Orientation::ThreeQuarters => Margins { left: top, right: bottom, top: right, bottom: left },
        };
        if !orientation.is_quarter() {
            return Self { borders, ..self };
        }
        Self {
            picture: self.picture.turned(),
            framed: self.framed.turned(),
            native: self.native.turned(),
            borders,
            buffer: self.buffer.turned(),
            canvas: self.canvas.turned(),
            aligned_canvas: self.aligned_canvas.turned(),
            scale: self.scale,
        }
    }
}
