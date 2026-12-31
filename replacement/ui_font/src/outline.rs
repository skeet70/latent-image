//! Glyph outlines to pixel coverage by signed area.

/// A glyph's edges in pixels, y down from the baseline.
pub struct Outline {
    pub lines: Vec<[(f32, f32); 2]>,
    scale: f32,
    start: (f32, f32),
    at: (f32, f32),
}

impl Outline {
    pub fn new(scale: f32) -> Self {
        Self { lines: Vec::new(), scale, start: (0.0, 0.0), at: (0.0, 0.0) }
    }
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.scale, -y * self.scale)
    }
    fn line(&mut self, to: (f32, f32)) {
        self.lines.push([self.at, to]);
        self.at = to;
    }
    fn curve(&mut self, at: impl Fn(f32) -> (f32, f32)) {
        const STEPS: u8 = 16;
        for step in 1..=STEPS {
            self.line(at(f32::from(step) / f32::from(STEPS)));
        }
    }
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.place(x, y);
        self.start = self.at;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.line(self.place(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, self.place(x1, y1), self.place(x, y));
        let mix = |a: f32, b: f32, c: f32, t: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * (1.0 - t) * t * b + t * t * c;
        self.curve(|t| (mix(a.0, b.0, c.0, t), mix(a.1, b.1, c.1, t)));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.at, self.place(x1, y1), self.place(x2, y2), self.place(x, y));
        let mix = |a: f32, b: f32, c: f32, d: f32, t: f32| {
            let s = 1.0 - t;
            s * s * s * a + 3.0 * s * s * t * b + 3.0 * s * t * t * c + t * t * t * d
        };
        self.curve(|t| (mix(a.0, b.0, c.0, d.0, t), mix(a.1, b.1, c.1, d.1, t)));
    }
    fn close(&mut self) {
        self.line(self.start);
    }
}

/// Coverage from 0 to 1 of the pixels an outline touches.
pub struct Bitmap {
    pub left: i32,
    /// Rows from the baseline up to the first row's top edge.
    pub top: i32,
    pub width: usize,
    pub height: usize,
    coverage: Vec<f32>,
}

impl Bitmap {
    pub fn rows(&self) -> impl Iterator<Item = &[f32]> {
        self.coverage.chunks(self.width.max(1))
    }
}

pub fn rasterize(lines: &[[(f32, f32); 2]]) -> Bitmap {
    let points = || lines.iter().flatten();
    let low = |of: fn(&(f32, f32)) -> f32| points().map(of).fold(f32::INFINITY, f32::min).floor();
    let high = |of: fn(&(f32, f32)) -> f32| points().map(of).fold(f32::NEG_INFINITY, f32::max).ceil();
    if lines.is_empty() {
        return Bitmap { left: 0, top: 0, width: 0, height: 0, coverage: Vec::new() };
    }
    let (left, top) = (low(|point| point.0), low(|point| point.1));
    let (width, height) = ((high(|point| point.0) - left) as usize, (high(|point| point.1) - top) as usize);
    // Each cell holds the change in covered area from the pixel on its left.
    let mut change = vec![0.0f32; (width + 2) * height];
    for [from, to] in lines {
        let (from, to) = ((from.0 - left, from.1 - top), (to.0 - left, to.1 - top));
        if from.1 == to.1 {
            continue;
        }
        let (direction, upper, lower) = if from.1 < to.1 { (1.0, from, to) } else { (-1.0, to, from) };
        let slope = (lower.0 - upper.0) / (lower.1 - upper.1);
        for row in upper.1 as usize..(lower.1.ceil() as usize).min(height) {
            let begin = upper.1.max(row as f32);
            let end = lower.1.min(row as f32 + 1.0);
            let (x0, x1) = (upper.0 + (begin - upper.1) * slope, upper.0 + (end - upper.1) * slope);
            let (x0, x1) = (x0.min(x1).max(0.0), x0.max(x1).max(0.0));
            let cells = &mut change[row * (width + 2)..][..width + 2];
            for column in x0 as usize..=(x1 as usize).min(width) {
                let at = |x: f32| ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
                let (enter, leave) = if x1 > x0 { (at(column as f32), at(column as f32 + 1.0)) } else { (0.0, 1.0) };
                let share = direction * (end - begin) * (leave - enter);
                let middle = (x0 + (enter + leave) / 2.0 * (x1 - x0) - column as f32).clamp(0.0, 1.0);
                cells[column] += share * (1.0 - middle);
                cells[column + 1] += share * middle;
            }
        }
    }
    let coverage = change.chunks(width + 2).flat_map(|row| {
        row[..width].iter().scan(0.0f32, |sum, change| {
            *sum += change;
            Some(sum.abs().min(1.0))
        }).collect::<Vec<_>>()
    }).collect();
    Bitmap { left: left as i32, top: -(top as i32), width, height, coverage }
}
