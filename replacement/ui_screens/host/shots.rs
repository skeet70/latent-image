//! Writes every example screen as a PNG at the panel's resolution: over a picture in place of live view, or as the
//! display plane with its alpha.
//! Usage: ui-shots OUT_DIR [BACKGROUND.ppm], a binary 8-bit PPM of 720 x 480 pixels.

#[path = "../examples/gallery.rs"]
mod gallery;
#[path = "../examples/line_pattern.rs"]
mod line_pattern;
#[path = "../../ui_drawing/host/png.rs"]
mod png;
#[path = "../examples/states.rs"]
mod states;

use ui_drawing::{BufferIndex, DisplayList, Pixel, Renderer, Surface, PANEL_HEIGHT, PANEL_PIXELS, PANEL_WIDTH};

fn background(path: &str) -> Result<Vec<[u8; 3]>, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let header = format!("P6\n{PANEL_WIDTH} {PANEL_HEIGHT}\n255\n");
    let pixels = bytes.strip_prefix(header.as_bytes()).filter(|pixels| pixels.len() == PANEL_PIXELS * 3)
        .ok_or_else(|| format!("{path} is not a {PANEL_WIDTH} x {PANEL_HEIGHT} PPM"))?;
    Ok(pixels.chunks_exact(3).map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect())
}

fn alone(pixel: &Pixel) -> [u8; 4] {
    let colour = pixel.colour();
    [colour.red, colour.green, colour.blue, colour.alpha]
}

fn over(pixel: &Pixel, below: [u8; 3]) -> [u8; 4] {
    let colour = pixel.colour();
    let alpha = u32::from(colour.alpha);
    let mix = |a: u8, b: u8| ((u32::from(a) * alpha + u32::from(b) * (255 - alpha) + 127) / 255) as u8;
    [mix(colour.red, below[0]), mix(colour.green, below[1]), mix(colour.blue, below[2]), 255]
}

fn main() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (directory, below) = match arguments.as_slice() {
        [directory] => (directory, None),
        [directory, picture] => (directory, Some(background(picture)?)),
        _ => return Err("usage: ui-shots OUT_DIR [BACKGROUND.ppm]".into()),
    };
    let screens = gallery::gallery().into_iter().map(|(name, screen)| {
        let mut list = DisplayList::new();
        screen.lay_out(&mut list);
        (name, list)
    });
    let mut pattern = DisplayList::new();
    line_pattern::line_pattern(&mut pattern);
    for (name, list) in screens.chain([("line-pattern", pattern)]) {
        let mut pixels = Box::new([Pixel::CLEAR; PANEL_PIXELS]);
        Renderer::new().draw(BufferIndex::First, &mut Surface::new(&mut pixels), &list);
        let composed: Vec<[u8; 4]> = match &below {
            Some(below) => pixels.iter().zip(below).map(|(pixel, below)| over(pixel, *below)).collect(),
            None => pixels.iter().map(alone).collect(),
        };
        let path = format!("{directory}/{name}.png");
        std::fs::write(&path, png::encode(PANEL_WIDTH, &composed)).map_err(|error| format!("{path}: {error}"))?;
        println!("{path}: {} commands", list.commands().len());
    }
    Ok(())
}
