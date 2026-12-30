//! Requests to the scaler and the copy engine, split and checked as stock does at `0x0122062c`, `0x012207f0`,
//! `0x01220914` and `0x01220cc8`.

use crate::{BusAddress, Refusal, Rotation, Size};

/// Pixels repeated beyond the picture's left and right edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct EdgePadding {
    pub left: u16,
    pub right: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaleRequest {
    pub source: BusAddress,
    pub target: BusAddress,
    pub source_width: u32,
    pub source_height: u32,
    pub target_width: u32,
    pub target_height: u32,
    pub source_stride: u32,
    pub target_stride: u32,
    pub source_edge: EdgePadding,
    pub rotation: Rotation,
}

const BETWEEN_PASSES: BusAddress = BusAddress(0x5d52_2900);
const BETWEEN_PASSES_BYTES: u32 = 10 * 1024 * 1024;

/// 20.12.
const LARGEST_REDUCTION: u32 = 8 << 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passes {
    One(ScaleRequest),
    Two { first: ScaleRequest, second: ScaleRequest },
}

fn too_small(source: u32, target: u32) -> Result<bool, Refusal> {
    let steps = target.checked_sub(1).filter(|&steps| steps != 0).ok_or(Refusal::Target)?;
    Ok(((source - 1) << 12) / steps > LARGEST_REDUCTION)
}

fn needs_more_than_one(request: &ScaleRequest, times: u32) -> Result<bool, Refusal> {
    Ok(too_small(request.source_width, request.target_width * times)? || too_small(request.source_height, request.target_height * times)?)
}

impl ScaleRequest {
    pub fn passes(self) -> Result<Passes, Refusal> {
        let request = Self {
            source_width: self.source_width.max(2),
            source_height: self.source_height.max(2),
            target_width: self.target_width.max(2),
            target_height: self.target_height.max(2),
            ..self
        };
        if [request.source_width, request.source_height, request.target_width, request.target_height].iter().any(|&side| side > 0xffff) {
            return Err(Refusal::Shape);
        }
        if !needs_more_than_one(&request, 1)? {
            return Ok(Passes::One(request));
        }
        let mut times = 2;
        while needs_more_than_one(&request, times)? {
            times += 1;
        }
        let (width, height) = (request.target_width * times, request.target_height * times);
        let stride = (width + 15) & !15;
        if stride * 16 * ((height + 7) >> 3) > BETWEEN_PASSES_BYTES {
            return Err(Refusal::Target);
        }
        let first = Self { target: BETWEEN_PASSES, target_width: width, target_height: height, target_stride: stride, ..request };
        // Stock keeps the original record here, with its sizes before the lower bound of two.
        let second = Self { source: BETWEEN_PASSES, source_width: width, source_height: height, source_stride: stride, ..self };
        Ok(Passes::Two { first, second })
    }
}

impl Passes {
    /// To apply between the two passes.
    pub fn completed_between(&self) -> Option<EdgeCompletion> {
        match self {
            Self::One(_) => None,
            Self::Two { second, .. } => Some(EdgeCompletion {
                address: second.source,
                stride: second.source_stride,
                width: second.source_width,
                height: second.source_height,
            }),
        }
    }
}

/// Repeats the last pixel pair of each line and the last line until both sides are multiples of four.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeCompletion {
    pub address: BusAddress,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

impl EdgeCompletion {
    /// `lines` starts at the picture, two pixels to a word.
    pub fn apply(&self, lines: &mut [u32]) -> Result<(), Refusal> {
        let words = |pixels: u32| (pixels / 2) as usize;
        let stride = words(self.stride);
        let (width, height) = (self.width & !1, self.height as usize);
        let full_width = self.width.next_multiple_of(4);
        let full_height = height.next_multiple_of(4);
        if width == 0 || height == 0 || full_width > self.stride || lines.len() < (full_height - 1) * stride + words(full_width) {
            return Err(Refusal::Shape);
        }
        if full_width != width {
            for line in lines.chunks_mut(stride).take(height) {
                let last = line[words(width) - 1];
                line[words(width)..words(full_width)].fill(last);
            }
        }
        let last = (height - 1) * stride;
        for line in height..full_height {
            lines.copy_within(last..last + words(full_width), line * stride);
        }
        Ok(())
    }
}

/// Stock's filter choice: the camera's configuration bytes `0xc0b0` to `0xc0ba`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterTable {
    pub limits: [u8; 5],
    pub filters: [u8; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Filter(pub u32);

impl FilterTable {
    /// `reduction` is source to target in tenths, for width and height.
    fn select(&self, reduction: (u32, u32)) -> Filter {
        let least = reduction.0.min(reduction.1);
        if least <= 19 {
            return Filter(0);
        }
        let row = self.limits.iter().position(|&limit| u32::from(limit) > least).unwrap_or(self.limits.len());
        match self.filters[row] {
            2 if least <= 39 => Filter(1),
            filter => Filter(filter.into()),
        }
    }
}

/// The twenty words that `xm1_pipeline_image_warp_configure` reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct WarpConfigurationWords(pub [u32; 20]);

fn enlarged(source: u32, target: u32, multiple: u32) -> (u32, u32) {
    let whole = target.next_multiple_of(multiple);
    if whole == target { (source, target) } else { (source * whole / target, whole) }
}

impl ScaleRequest {
    pub fn configuration(&self, filters: &FilterTable, completed: BusAddress) -> Result<WarpConfigurationWords, Refusal> {
        if self.source_stride % 8 != 0 || self.target_stride % 16 != 0 || self.target.0 % 16 != 0 {
            return Err(Refusal::Alignment);
        }
        if [self.source_width, self.source_height, self.target_width, self.target_height].iter().any(|&side| side == 0 || side > 0xffff) {
            return Err(Refusal::Shape);
        }
        if needs_more_than_one(self, 1)? {
            return Err(Refusal::Reduction);
        }
        let (source_width, target_width) = enlarged(self.source_width, self.target_width, 16);
        let (source_height, target_height) = enlarged(self.source_height, self.target_height, 8);
        if target_width > self.target_stride {
            return Err(Refusal::Target);
        }
        let tenths = |source: u32, target: u32| source * 10 / target & 0xffff;
        let filter = filters.select((tenths(self.source_width, self.target_width), tenths(self.source_height, self.target_height)));
        let mut words = [0; 20];
        words[1] = filter.0;
        words[4] = self.source.0;
        words[5] = self.source_stride;
        words[6] = source_width;
        words[7] = source_height;
        words[10] = self.target.0;
        words[11] = self.target_stride;
        words[14] = target_width;
        words[15] = target_height;
        words[19] = completed.0;
        Ok(WarpConfigurationWords(words))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// The six words of the copy engine's request.
    Engine([u32; 6]),
    /// Small pictures that are no multiple of sixteen are turned by the processor.
    Processor { source: BusAddress, target: BusAddress, source_size: Size, target_size: Size, rotation: Rotation },
}

const SMALL: u32 = 160;

impl ScaleRequest {
    pub fn turn(&self, completed: BusAddress) -> Result<Turn, Refusal> {
        let format = match self.rotation {
            Rotation::None => return Err(Refusal::Rotation),
            Rotation::Quarter => 1,
            Rotation::Half => 2,
            Rotation::ThreeQuarters => 3,
        };
        let sides = [self.source_width, self.source_height, self.target_width, self.target_height];
        if sides.iter().any(|&side| side == 0 || side > 0xffff) {
            return Err(Refusal::Shape);
        }
        if self.target_width <= SMALL && self.target_height <= SMALL && sides.iter().any(|side| side % 16 != 0) {
            let size = |width: u32, height: u32| Size::new(width as u16, height as u16);
            return Ok(Turn::Processor {
                source: self.source,
                target: self.target,
                source_size: size(self.source_width, self.source_height),
                target_size: size(self.target_width, self.target_height),
                rotation: self.rotation,
            });
        }
        if self.source_width % 8 != 0 || self.source_height % 8 != 0 {
            return Err(Refusal::Alignment);
        }
        Ok(Turn::Engine([format, self.source_width, self.source_height, self.source.0, self.target.0, completed.0]))
    }
}
