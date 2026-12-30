//! One-pixel lines with one-pixel gaps, standing on the left and lying on the right. A panel with fewer columns than the
//! plane shows bands in the left group only.

use ui_drawing::{Colour, DisplayList, Radius, Rect};

pub fn line_pattern(list: &mut DisplayList) {
    const LINES: i16 = 52;
    const WHITE: Colour = Colour::rgb(0xffffff);
    list.clear();
    list.fill(Rect::PANEL, Radius::SQUARE, Colour::rgb(0));
    for line in 0..LINES {
        list.fill(Rect::new(200 + 2 * line, 188, 1, 2 * LINES), Radius::SQUARE, WHITE);
        list.fill(Rect::new(416, 188 + 2 * line, 2 * LINES, 1), Radius::SQUARE, WHITE);
    }
}
