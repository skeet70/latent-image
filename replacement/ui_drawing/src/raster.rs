use crate::font::SUBPIXELS;
use crate::pixel::{flat, Ramp};
use crate::{Colour, Command, Face, Label, Pixel, Point, Radius, Rect, Samples, Stroke, Surface};

/// Distances below are in 1 / `UNIT` pixel.
const UNIT: i32 = 32;

pub(crate) fn paint(surface: &mut Surface, command: &Command, samples: &Samples, clip: Rect) {
    if command.bounds().intersect(clip).is_empty() {
        return;
    }
    match *command {
        Command::Nothing => {}
        Command::Fill { rect, radius: Radius::SQUARE, colour, backdrop } => surface.fill(rect.intersect(clip), flat(colour, backdrop)),
        Command::Fill { rect, radius, colour, backdrop } => {
            let r = radius.pixels();
            let pixel = flat(colour, backdrop);
            surface.fill(Rect { top: rect.top + r, bottom: rect.bottom - r, ..rect }.intersect(clip), pixel);
            surface.fill(Rect { left: rect.left + r, right: rect.right - r, bottom: rect.top + r, ..rect }.intersect(clip), pixel);
            surface.fill(Rect { left: rect.left + r, right: rect.right - r, top: rect.bottom - r, ..rect }.intersect(clip), pixel);
            corners(surface, rect, Corner::new(radius, None), &Ramp::new(colour, backdrop), clip);
        }
        Command::Outline { rect, radius, stroke, colour, backdrop } => {
            let (r, width) = (radius.pixels(), i16::from(stroke.0));
            let pixel = flat(colour, backdrop);
            surface.fill(Rect { left: rect.left + r, right: rect.right - r, bottom: rect.top + width, ..rect }.intersect(clip), pixel);
            surface.fill(Rect { left: rect.left + r, right: rect.right - r, top: rect.bottom - width, ..rect }.intersect(clip), pixel);
            surface.fill(Rect { top: rect.top + r, bottom: rect.bottom - r, right: rect.left + width, ..rect }.intersect(clip), pixel);
            surface.fill(Rect { top: rect.top + r, bottom: rect.bottom - r, left: rect.right - width, ..rect }.intersect(clip), pixel);
            corners(surface, rect, Corner::new(radius, Some(stroke)), &Ramp::new(colour, backdrop), clip);
        }
        Command::Text { origin, face, colour, ref label, backdrop, .. } => text(surface, origin, face, label, &Ramp::new(colour, backdrop), clip),
        Command::Trace { rect, colour, backdrop } => trace(surface, rect, samples, colour, backdrop, clip),
    }
}

/// The coverage of a rounded corner's square, from its outer tip inwards.
struct Corner {
    size: usize,
    coverage: [[u8; Radius::MAX]; Radius::MAX],
}

impl Corner {
    /// `stroke` leaves only the ring that wide.
    fn new(radius: Radius, stroke: Option<Stroke>) -> Self {
        let size = radius.pixels() as usize;
        let outer = size as i32 * UNIT;
        let inner = stroke.map(|stroke| outer - i32::from(stroke.0) * UNIT);
        let mut coverage = [[0; Radius::MAX]; Radius::MAX];
        for y in 0..size {
            for x in 0..=y {
                let from_centre = |at: usize| outer - at as i32 * UNIT - UNIT / 2;
                let distance = root(from_centre(x) * from_centre(x) + from_centre(y) * from_centre(y));
                let value = within(outer - distance) - inner.map_or(0, |inner| within(inner - distance));
                coverage[y][x] = value;
                coverage[x][y] = value;
            }
        }
        Self { size, coverage }
    }
}

/// The coverage of a pixel whose centre lies `depth` inside an edge.
fn within(depth: i32) -> u8 {
    ((depth + UNIT / 2).clamp(0, UNIT) * Ramp::FULL as i32 / UNIT) as u8
}

fn root(value: i32) -> i32 {
    let mut result = 0;
    let mut bit = 1 << 12;
    while bit != 0 {
        let next = result + bit;
        if next * next <= value {
            result = next;
        }
        bit >>= 1;
    }
    result
}

fn corners(surface: &mut Surface, rect: Rect, corner: Corner, ramp: &Ramp, clip: Rect) {
    let last = corner.size as i16;
    for (row, coverage) in (0i16..).zip(&corner.coverage[..corner.size]) {
        for y in [rect.top + row, rect.bottom - 1 - row] {
            if y < clip.top || y >= clip.bottom {
                continue;
            }
            for (left, mirrored) in [(rect.left, false), (rect.right - last, true)] {
                let start = left.max(clip.left);
                let span = surface.span(y, start, (left + last).min(clip.right));
                for (x, pixel) in (start - left..).zip(span) {
                    let value = coverage[(if mirrored { last - 1 - x } else { x }) as usize];
                    if value != 0 {
                        *pixel = ramp.at(value);
                    }
                }
            }
        }
    }
}

fn text(surface: &mut Surface, origin: Point, face: Face, label: &Label, ramp: &Ramp, clip: Rect) {
    let mut pen = i32::from(origin.x) * SUBPIXELS;
    for glyph in label.as_str().chars().filter_map(|character| face.glyph(character)) {
        let left = ((pen + SUBPIXELS / 2) / SUBPIXELS) as i16 + i16::from(glyph.left);
        let top = origin.y - i16::from(glyph.top);
        pen += i32::from(glyph.advance);
        let bounds = Rect::new(left, top, i16::from(glyph.width), i16::from(glyph.height));
        let drawn = bounds.intersect(clip);
        if drawn.is_empty() {
            continue;
        }
        let stride = usize::from(glyph.width).div_ceil(2);
        let rows = face.0.coverage[glyph.offset as usize..].chunks_exact(stride).skip((drawn.top - top) as usize);
        for (y, row) in (drawn.top..drawn.bottom).zip(rows) {
            let span = surface.span(y, drawn.left, drawn.right);
            if drawn.left == left && drawn.right == bounds.right {
                for (pair, packed) in span.chunks_mut(2).zip(row) {
                    if *packed == 0 {
                        continue;
                    }
                    if packed & 15 != 0 {
                        pair[0] = ramp.at(packed & 15);
                    }
                    if let (Some(pixel), true) = (pair.get_mut(1), packed >> 4 != 0) {
                        *pixel = ramp.at(packed >> 4);
                    }
                }
            } else {
                for (x, pixel) in ((drawn.left - left) as usize..).zip(span) {
                    let value = row[x / 2] >> (x % 2 * 4) & 15;
                    if value != 0 {
                        *pixel = ramp.at(value);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Segment {
    from: (i32, i32),
    along: (i32, i32),
    length: i32,
}

impl Segment {
    fn distance(self, at: (i32, i32)) -> i32 {
        let offset = (at.0 - self.from.0, at.1 - self.from.1);
        let projected = offset.0 * self.along.0 + offset.1 * self.along.1;
        if projected <= 0 {
            return root(offset.0 * offset.0 + offset.1 * offset.1);
        }
        if projected >= self.length * self.length {
            let past = (offset.0 - self.along.0, offset.1 - self.along.1);
            return root(past.0 * past.0 + past.1 * past.1);
        }
        (offset.0 * self.along.1 - offset.1 * self.along.0).abs() / self.length
    }
}

fn trace(surface: &mut Surface, rect: Rect, samples: &Samples, colour: Colour, backdrop: Pixel, clip: Rect) {
    const REACH: i32 = UNIT + UNIT / 2;
    let ramp = Ramp::new(colour, backdrop);
    let last = Samples::COUNT as i32 - 1;
    let point = |index: usize| (
        i32::from(rect.left) * UNIT + UNIT / 2 + index as i32 * i32::from(rect.width() - 1) * UNIT / last,
        i32::from(rect.bottom) * UNIT - UNIT / 2 - i32::from(samples.0[index]) * i32::from(rect.height() - 1) * UNIT / 255,
    );
    let run = i32::from(rect.width() - 1) * UNIT;
    let segment = |index: usize| {
        let (from, to) = (point(index), point(index + 1));
        let along = (to.0 - from.0, to.1 - from.1);
        Segment { from, along, length: root(along.0 * along.0 + along.1 * along.1).max(1) }
    };
    let area = rect.grown(2).intersect(clip);
    for x in area.left..area.right {
        let centre = i32::from(x) * UNIT + UNIT / 2;
        let nearest = |at: i32| ((at - i32::from(rect.left) * UNIT) * last / run).clamp(0, last - 1) as usize;
        let segments = (nearest(centre - REACH - UNIT)..=nearest(centre + REACH)).map(segment);
        // A trace is at least as many pixels wide as it has samples, so no more reach one column.
        let mut reaching = [None; 8];
        for (slot, segment) in reaching.iter_mut().zip(segments) {
            *slot = Some(segment);
        }
        let ends = reaching.iter().flatten().flat_map(|segment| [segment.from.1, segment.from.1 + segment.along.1]);
        let (high, low) = ends.fold((i32::MAX, i32::MIN), |(high, low), y| (high.min(y), low.max(y)));
        let rows = ((high - REACH) / UNIT) as i16..((low + REACH) / UNIT + 1) as i16;
        for y in rows.start.max(area.top)..rows.end.min(area.bottom) {
            let at = (centre, i32::from(y) * UNIT + UNIT / 2);
            let distance = reaching.iter().flatten().map(|segment| segment.distance(at)).min().unwrap_or(i32::MAX - UNIT);
            let value = within(UNIT - distance);
            if value != 0 {
                if let Some(pixel) = surface.span(y, x, x + 1).first_mut() {
                    *pixel = ramp.at(value);
                }
            }
        }
    }
}
