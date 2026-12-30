use crate::{Command, DisplayList, Rect};

/// The panel areas to repaint. They may overlap.
#[derive(Clone, Copy, Debug)]
pub struct Damage {
    rects: [Rect; Self::CAPACITY],
    length: usize,
}

impl Damage {
    const CAPACITY: usize = 8;

    fn none() -> Self {
        Self { rects: [Rect::new(0, 0, 0, 0); Self::CAPACITY], length: 0 }
    }
    pub(crate) fn everything() -> Self {
        let mut damage = Self::none();
        damage.add(Rect::PANEL);
        damage
    }
    pub(crate) fn between(shown: &DisplayList, next: &DisplayList) -> Self {
        let mut damage = Self::none();
        let (old, new) = (shown.commands(), next.commands());
        let samples_differ = shown.samples() != next.samples();
        for index in 0..old.len().max(new.len()) {
            let (a, b) = (old.get(index).unwrap_or(&Command::Nothing), new.get(index).unwrap_or(&Command::Nothing));
            if a != b || samples_differ && matches!(a, Command::Trace { .. }) {
                damage.add(a.bounds());
                damage.add(b.bounds());
            }
        }
        damage
    }
    pub fn rects(&self) -> &[Rect] {
        &self.rects[..self.length]
    }
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
    /// The pixels the areas hold, overlaps counted twice.
    pub fn pixels(&self) -> i32 {
        self.rects().iter().map(|rect| rect.area()).sum()
    }

    /// Joins `rect` with the area that grows least when that costs few pixels or there is no room for one more.
    fn add(&mut self, rect: Rect) {
        const SLACK: i32 = 256;
        let rect = rect.intersect(Rect::PANEL);
        if rect.is_empty() {
            return;
        }
        let growth = |area: &Rect| area.union(rect).area() - area.area() - rect.area();
        let nearest = self.rects().iter().enumerate().map(|(index, area)| (growth(area), index)).min();
        match nearest {
            Some((growth, index)) if growth <= SLACK || self.length == Self::CAPACITY => {
                self.rects[index] = self.rects[index].union(rect);
            }
            _ => {
                self.rects[self.length] = rect;
                self.length += 1;
            }
        }
    }
}
