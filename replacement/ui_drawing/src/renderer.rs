use crate::{raster, BufferIndex, Command, Damage, DisplayList, Pixel, Radius, Rect, Surface};

/// What each display buffer holds.
pub struct Renderer {
    shown: [DisplayList; 2],
    known: [bool; 2],
}

impl Renderer {
    pub const fn new() -> Self {
        Self { shown: [DisplayList::new(), DisplayList::new()], known: [false; 2] }
    }
    /// The buffers no longer hold what this renderer drew; the next frame in each is painted whole.
    pub fn forget(&mut self) {
        self.known = [false; 2];
    }
    /// What `draw` would paint to make `buffer` show `next`.
    pub fn damage(&self, buffer: BufferIndex, next: &DisplayList) -> Damage {
        let index = buffer as usize;
        if self.known[index] { Damage::between(&self.shown[index], next) } else { Damage::everything() }
    }
    /// Makes `surface`, the pixels of `buffer`, show `next`, and returns the area it painted.
    pub fn draw(&mut self, buffer: BufferIndex, surface: &mut Surface, next: &DisplayList) -> Damage {
        let index = buffer as usize;
        let damage = self.damage(buffer, next);
        for clip in damage.rects() {
            paint(surface, next, *clip);
        }
        self.shown[index].copy_from(next);
        self.known[index] = true;
        damage
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

fn paint(surface: &mut Surface, list: &DisplayList, clip: Rect) {
    let commands = list.commands();
    // Nothing below an opaque fill over the whole area shows.
    let first = commands.iter().rposition(|command| matches!(*command,
        Command::Fill { rect, radius: Radius::SQUARE, colour, backdrop } if rect.contains(clip) && (colour.alpha == 255 || backdrop.is_opaque())));
    if first.is_none() {
        surface.fill(clip, Pixel::CLEAR);
    }
    for command in &commands[first.unwrap_or(0)..] {
        raster::paint(surface, command, list.samples(), clip);
    }
}
