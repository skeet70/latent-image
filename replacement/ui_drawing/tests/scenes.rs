//! Small scenes against reviewed pictures, and the law that a partial repaint leaves what a whole one would.

#[path = "../host/png.rs"]
mod png;
#[allow(dead_code)]
mod fonts {
    include!(env!("UI_FONTS_RS"));
}

use std::path::PathBuf;
use ui_drawing::*;

const WHITE: Colour = Colour::rgb(0xf2f2f2);
const DARK: Colour = Colour::rgb(0x1a1a1a);
const ORANGE: Colour = Colour::rgb(0xf0901e);
const BAND: Colour = Colour::rgb(0).with_alpha(140);

fn blank() -> Box<[Pixel; PANEL_PIXELS]> {
    Box::new([Pixel::CLEAR; PANEL_PIXELS])
}

fn painted(list: &DisplayList) -> Box<[Pixel; PANEL_PIXELS]> {
    let mut pixels = blank();
    Renderer::new().draw(BufferIndex::First, &mut Surface::new(&mut pixels), list);
    pixels
}

fn list(build: impl FnOnce(&mut DisplayList)) -> DisplayList {
    let mut list = DisplayList::new();
    build(&mut list);
    assert!(!list.overflowed());
    list
}

/// Compares the panel's top left corner with the reviewed picture of the same name.
fn matches_reference(name: &str, width: usize, height: usize, scene: &DisplayList) {
    let pixels = painted(scene);
    let corner: Vec<[u8; 4]> = pixels.chunks_exact(PANEL_WIDTH).take(height).flat_map(|row| &row[..width]).map(|pixel| {
        let Colour { red, green, blue, alpha } = pixel.colour();
        [red, green, blue, alpha]
    }).collect();
    let picture = png::encode(width, &corner);
    if let Some(directory) = std::env::var_os("UI_SCENES_OUT") {
        std::fs::write(PathBuf::from(directory).join(format!("{name}.png")), picture).expect("the scene is written");
        return;
    }
    let directory = std::env::var_os("UI_SCENES_REFERENCE").expect("UI_SCENES_REFERENCE names the reviewed pictures");
    let reviewed = std::fs::read(PathBuf::from(directory).join(format!("{name}.png"))).expect("the scene has a reviewed picture");
    assert!(picture == reviewed, "{name} differs from its reviewed picture");
}

#[test]
fn rectangles() {
    matches_reference("rectangles", 160, 72, &list(|list| {
        list.fill(Rect::new(4, 4, 40, 28), Radius::SQUARE, WHITE);
        list.fill(Rect::new(50, 4, 40, 28), Radius::new(8), DARK);
        list.fill(Rect::new(96, 4, 32, 32), Radius::new(16), ORANGE);
        list.outline(Rect::new(4, 40, 40, 28), Radius::SQUARE, Stroke(2), WHITE);
        list.outline(Rect::new(50, 40, 40, 28), Radius::new(10), Stroke(3), ORANGE);
        list.outline(Rect::new(96, 40, 40, 28), Radius::new(2), Stroke(4), WHITE);
        list.fill(Rect::new(140, 4, 20, 64), Radius::SQUARE, BAND);
    }));
}

#[test]
fn shapes_on_a_tile_take_its_colour_at_their_edges() {
    matches_reference("on-a-tile", 120, 64, &list(|list| {
        list.fill(Rect::new(0, 0, 120, 64), Radius::SQUARE, Colour::rgb(0x0b0b0b));
        list.fill(Rect::new(8, 8, 104, 48), Radius::new(8), DARK);
        list.outline(Rect::new(8, 8, 104, 48), Radius::new(8), Stroke(3), ORANGE);
        list.text(Point { x: 60, y: 40 }, Align::Middle, Face(&fonts::ITEM), WHITE, "AF-S");
    }));
}

#[test]
fn five_text_sizes() {
    matches_reference("text-sizes", 232, 216, &list(|list| {
        list.fill(Rect::new(0, 160, 232, 56), Radius::SQUARE, BAND);
        for (y, face, text) in [
            (62, &fonts::HERO, "F4.5"), (112, &fonts::VALUE, "+0.7"), (144, &fonts::ITEM, "1/250 AUTO"),
            (184, &fonts::ROW, "Velvia ISO 6400"), (206, &fonts::CAPTION, "OK: open \u{b7} \u{25c0} \u{25b6} move"),
        ] {
            list.text(Point { x: 6, y }, Align::Start, Face(face), WHITE, text);
        }
    }));
}

#[test]
fn text_alignment() {
    matches_reference("text-alignment", 120, 72, &list(|list| {
        list.fill(Rect::new(60, 0, 1, 72), Radius::SQUARE, ORANGE);
        for (y, align) in [(20, Align::Start), (44, Align::Middle), (68, Align::End)] {
            list.text(Point { x: 60, y }, align, Face(&fonts::ROW), WHITE, "gM10");
        }
    }));
}

#[test]
fn histogram() {
    let samples = Samples(core::array::from_fn(|index| match index {
        0..=9 => 0,
        10 => 255,
        11..=30 => (index as u8 - 11) * 12,
        31..=50 => 228 - (index as u8 - 31) * 10,
        _ => 20,
    }));
    matches_reference("histogram", 176, 84, &list(|list| {
        list.fill(Rect::new(0, 0, 176, 84), Radius::SQUARE, BAND);
        list.trace(Rect::new(8, 8, 160, 68), WHITE, &samples);
    }));
}

/// Screens that differ in one element, in several, in length, in the trace and in the background.
fn sequence() -> Vec<DisplayList> {
    let status = |value: &'static str, focus: i16, background: Option<Colour>, height: u8| list(|list| {
        match background {
            Some(colour) => list.fill(Rect::PANEL, Radius::SQUARE, colour),
            None => list.nothing(),
        }
        list.fill(Rect::new(0, 412, 720, 68), Radius::SQUARE, BAND);
        list.text(Point { x: 24, y: 456 }, Align::Start, Face(&fonts::ITEM), WHITE, value);
        list.outline(Rect::new(focus, 200, 84, 64), Radius::new(6), Stroke(3), ORANGE);
        list.trace(Rect::new(500, 300, 200, 80), WHITE, &Samples(core::array::from_fn(|index| if index % 2 == 0 { height } else { 40 })));
    });
    vec![
        status("1/250", 100, None, 200), status("1/320", 100, None, 200), status("1/4000", 160, None, 90),
        status("1/4000", 160, Some(DARK), 90), status("8\"", 636, Some(DARK), 255), status("8\"", -20, None, 0), DisplayList::new(),
        status("1/250", 100, None, 200),
    ]
}

#[test]
fn a_repaint_of_what_changed_leaves_the_whole_screen_right() {
    let mut renderer = Renderer::new();
    let mut buffers = [blank(), blank()];
    // Each buffer sees every second screen, as on the display, then the same one again.
    for (frame, next) in sequence().iter().enumerate() {
        for (index, pixels) in [(BufferIndex::First, 0), (BufferIndex::Second, 1)].into_iter().skip(frame % 2) {
            renderer.draw(index, &mut Surface::new(&mut buffers[pixels]), next);
            assert!(buffers[pixels] == painted(next), "screen {frame} differs in buffer {pixels}");
        }
    }
}

#[test]
fn an_unchanged_screen_paints_nothing_and_a_small_change_little() {
    let screens = sequence();
    let mut renderer = Renderer::new();
    let mut pixels = blank();
    let mut draw = |next: &DisplayList| renderer.draw(BufferIndex::First, &mut Surface::new(&mut pixels), next);
    draw(&screens[0]);
    assert!(draw(&screens[0]).is_empty());
    let damage = draw(&screens[1]);
    assert!(damage.pixels() < 5_000, "one value repaints {} pixels", damage.pixels());
}

#[test]
fn a_forgotten_buffer_is_painted_whole() {
    let screen = &sequence()[0];
    let mut renderer = Renderer::new();
    let mut pixels = blank();
    renderer.draw(BufferIndex::First, &mut Surface::new(&mut pixels), screen);
    pixels.fill(Pixel::new(ORANGE));
    renderer.forget();
    renderer.draw(BufferIndex::First, &mut Surface::new(&mut pixels), screen);
    assert!(pixels == painted(screen));
}
