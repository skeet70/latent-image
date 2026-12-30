use crate::pixel::flat;
use crate::{Colour, Face, Label, Pixel, Point, Radius, Rect};

/// Commands a display list holds; the Control Screen with an open editor is the longest screen.
pub const CAPACITY: usize = 112;

/// An outline's width in pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stroke(pub u8);

/// A trace's heights from left to right, 0 at the bottom of its rectangle and 255 at the top.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Samples(pub [u8; Self::COUNT]);

impl Samples {
    pub const COUNT: usize = 64;
}

/// Which end of a text its point is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Align {
    Start,
    Middle,
    End,
}

/// One shape and the flat pixel it lies on. `Nothing` is all zeros, so an empty list needs no image bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Command {
    /// Keeps the positions of the commands after an element that is not shown.
    Nothing,
    Fill { rect: Rect, radius: Radius, colour: Colour, backdrop: Pixel },
    Outline { rect: Rect, radius: Radius, stroke: Stroke, colour: Colour, backdrop: Pixel },
    /// `origin` is the pen's start on the baseline.
    Text { origin: Point, bounds: Rect, face: Face, colour: Colour, label: Label, backdrop: Pixel },
    /// A line through the list's samples, two pixels wide.
    Trace { rect: Rect, colour: Colour, backdrop: Pixel },
}

impl Command {
    pub fn bounds(&self) -> Rect {
        match *self {
            Self::Nothing => Rect::new(0, 0, 0, 0),
            Self::Fill { rect, .. } | Self::Outline { rect, .. } => rect,
            Self::Text { bounds, .. } => bounds,
            Self::Trace { rect, .. } => rect.grown(2),
        }
    }
}

/// The shapes of one screen, from back to front. A shape lies wholly on one flat colour: the last fill that contains
/// it, or live view.
pub struct DisplayList {
    commands: [Command; CAPACITY],
    length: usize,
    samples: Samples,
    overflowed: bool,
}

impl DisplayList {
    pub const fn new() -> Self {
        Self { commands: [Command::Nothing; CAPACITY], length: 0, samples: Samples([0; Samples::COUNT]), overflowed: false }
    }
    pub fn clear(&mut self) {
        self.length = 0;
        self.overflowed = false;
    }
    pub fn commands(&self) -> &[Command] {
        &self.commands[..self.length]
    }
    pub(crate) fn samples(&self) -> &Samples {
        &self.samples
    }
    /// Whether a command was left out because the list was full.
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }
    pub(crate) fn copy_from(&mut self, other: &Self) {
        self.commands[..other.length].copy_from_slice(other.commands());
        self.length = other.length;
        self.samples = other.samples;
        self.overflowed = other.overflowed;
    }

    fn push(&mut self, command: Command) {
        match self.commands.get_mut(self.length) {
            Some(slot) => {
                *slot = command;
                self.length += 1;
            }
            None => self.overflowed = true,
        }
    }
    fn backdrop(&self, rect: Rect) -> Pixel {
        self.commands().iter().rev().find_map(|command| match *command {
            Command::Fill { rect: below, colour, backdrop, .. } if below.contains(rect) => Some(flat(colour, backdrop)),
            _ => None,
        }).unwrap_or(Pixel::CLEAR)
    }

    pub fn nothing(&mut self) {
        self.push(Command::Nothing);
    }
    pub fn fill(&mut self, rect: Rect, radius: Radius, colour: Colour) {
        self.push(Command::Fill { rect, radius, colour, backdrop: self.backdrop(rect) });
    }
    pub fn outline(&mut self, rect: Rect, radius: Radius, stroke: Stroke, colour: Colour) {
        self.push(Command::Outline { rect, radius, stroke, colour, backdrop: self.backdrop(rect) });
    }
    /// Draws `label` with its baseline at `at.y`; returns where the text ends.
    pub fn text(&mut self, at: Point, align: Align, face: Face, colour: Colour, label: impl Into<Label>) -> Point {
        let label = label.into();
        let width = face.width(label.as_str());
        let x = match align {
            Align::Start => at.x,
            Align::Middle => at.x - width / 2,
            Align::End => at.x - width,
        };
        let overhang = i16::from(face.0.overhang);
        let bounds = Rect {
            left: x - overhang,
            top: at.y - i16::from(face.0.ascent),
            right: x + width + overhang,
            bottom: at.y + i16::from(face.0.descent),
        };
        self.push(Command::Text { origin: Point { x, y: at.y }, bounds, face, colour, label, backdrop: self.backdrop(bounds) });
        Point { x: x + width, y: at.y }
    }
    /// `rect` is at least `Samples::COUNT` pixels wide. A list holds one trace; a second draws the same samples as the last.
    pub fn trace(&mut self, rect: Rect, colour: Colour, samples: &Samples) {
        debug_assert!(rect.width() >= Samples::COUNT as i16);
        self.samples = *samples;
        self.push(Command::Trace { rect, colour, backdrop: self.backdrop(rect) });
    }
}

impl Default for DisplayList {
    fn default() -> Self {
        Self::new()
    }
}
