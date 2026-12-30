//! Draws the owned UI's five faces from Inter at build time and writes them as Rust statics for `ui_drawing::FaceData`.
//! Usage: ui-font INTER.ttc OUT.rs

mod outline;

use outline::{rasterize, Bitmap, Outline};
use std::fmt::Write;

/// `ui_drawing::SUBPIXELS`.
const SUBPIXELS: f32 = 16.0;

const DIGITS: &str = "0123456789";
const VALUES: &str = " +-./\"'%:ABCDEFGHIJKLMNOPQRSTUVWXYZ\u{2212}\u{2014}";
/// ASCII that no text of the UI's own uses. A name the owner types may.
const TYPED_ONLY: &str = "#$;<=>@[\\]^_`{|}~";
const SYMBOLS: &str = "\u{b0}\u{b1}\u{b7}\u{d7}\u{2013}\u{2014}\u{2019}\u{2212}\u{25b2}\u{25b6}\u{25bc}\u{25c0}";

enum Characters {
    /// What an aperture, shutter speed or sensitivity is written with.
    Hero,
    Values,
    /// The UI's own texts.
    English,
    /// Printable ASCII and `SYMBOLS`.
    Typed,
}

impl Characters {
    fn list(&self) -> Vec<char> {
        let mut characters: Vec<char> = match self {
            Self::Hero => format!("{DIGITS} ./\"BFLH\u{2014}").chars().collect(),
            Self::Values => format!("{DIGITS}{VALUES}").chars().collect(),
            Self::English => (' '..='~').filter(|character| !TYPED_ONLY.contains(*character)).chain(SYMBOLS.chars()).collect(),
            Self::Typed => (' '..='~').chain(SYMBOLS.chars()).collect(),
        };
        characters.sort_unstable();
        characters.dedup();
        characters
    }
}

struct FaceSpec {
    name: &'static str,
    postscript_name: &'static str,
    pixels: f32,
    characters: Characters,
}

const FACES: [FaceSpec; 5] = [
    FaceSpec { name: "HERO", postscript_name: "Inter-Bold", pixels: 72.0, characters: Characters::Hero },
    FaceSpec { name: "VALUE", postscript_name: "Inter-SemiBold", pixels: 48.0, characters: Characters::Values },
    FaceSpec { name: "ITEM", postscript_name: "Inter-SemiBold", pixels: 26.0, characters: Characters::English },
    FaceSpec { name: "ROW", postscript_name: "Inter-Medium", pixels: 20.0, characters: Characters::Typed },
    FaceSpec { name: "CAPTION", postscript_name: "Inter-Medium", pixels: 15.0, characters: Characters::English },
];

fn open<'a>(collection: &'a [u8], postscript_name: &str) -> Result<ttf_parser::Face<'a>, String> {
    (0..ttf_parser::fonts_in_collection(collection).unwrap_or(1))
        .filter_map(|index| ttf_parser::Face::parse(collection, index).ok())
        .find(|face| face.names().into_iter().any(|name| name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME
            && name.to_string().as_deref() == Some(postscript_name)))
        .ok_or_else(|| format!("the collection holds no {postscript_name}"))
}

struct Drawn {
    character: char,
    advance: f32,
    bitmap: Bitmap,
}

fn draw(face: &ttf_parser::Face, scale: f32, character: char) -> Result<Drawn, String> {
    let glyph = face.glyph_index(character).ok_or_else(|| format!("the font has no {character:?}"))?;
    let mut outline = Outline::new(scale);
    face.outline_glyph(glyph, &mut outline);
    Ok(Drawn {
        character,
        advance: f32::from(face.glyph_hor_advance(glyph).ok_or("a glyph has no advance")?) * scale,
        bitmap: rasterize(&outline.lines),
    })
}

/// Coverage in fifteenths, two pixels a byte, the left one in the low half.
fn pack(bitmap: &Bitmap) -> Vec<u8> {
    bitmap.rows().flat_map(|row| {
        row.chunks(2).map(|pair| pair.iter().rev().fold(0, |byte, coverage| byte << 4 | (coverage * 15.0).round() as u8))
    }).collect()
}

fn write_face(out: &mut String, collection: &[u8], spec: &FaceSpec) -> Result<(), String> {
    let face = open(collection, spec.postscript_name)?;
    let scale = spec.pixels / f32::from(face.units_per_em());
    let glyphs = spec.characters.list().into_iter().map(|character| draw(&face, scale, character)).collect::<Result<Vec<_>, _>>()?;
    let extent = |of: fn(&Drawn) -> i32| glyphs.iter().filter(|glyph| glyph.bitmap.width > 0).map(of).max().unwrap_or(0).max(0);
    let ascent = extent(|glyph| glyph.bitmap.top);
    let descent = extent(|glyph| glyph.bitmap.height as i32 - glyph.bitmap.top);
    // A pen is rounded to a pixel, so a glyph can sit one further out.
    let overhang = 1 + extent(|glyph| (-glyph.bitmap.left).max(glyph.bitmap.left + glyph.bitmap.width as i32 - glyph.advance.floor() as i32));
    let mut coverage = Vec::new();
    let mut table = String::new();
    for glyph in &glyphs {
        let Bitmap { left, top, width, height, .. } = glyph.bitmap;
        write!(table, "Glyph {{ code: {}, left: {left}, top: {top}, width: {width}, height: {height}, advance: {}, offset: {} }}, ",
            u32::from(glyph.character), (glyph.advance * SUBPIXELS).round() as u16, coverage.len()).map_err(|error| error.to_string())?;
        coverage.extend(pack(&glyph.bitmap));
    }
    let name = spec.name;
    writeln!(out, "static {name}_GLYPHS: [Glyph; {}] = [{table}];\nstatic {name}_COVERAGE: [u8; {}] = {coverage:?};", glyphs.len(), coverage.len())
        .and_then(|()| writeln!(out, "/// {} at {} pixels.\npub static {name}: FaceData = FaceData {{ ascent: {ascent}, descent: {descent}, overhang: {overhang}, glyphs: &{name}_GLYPHS, coverage: &{name}_COVERAGE }};",
            spec.postscript_name, spec.pixels))
        .map_err(|error| error.to_string())
}

fn main() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [font, out] = arguments.as_slice() else { return Err("usage: ui-font INTER.ttc OUT.rs".into()) };
    let collection = std::fs::read(font).map_err(|error| format!("{font}: {error}"))?;
    let mut source = String::from("// Drawn from Inter, Copyright (c) 2016 The Inter Project Authors, SIL Open Font License 1.1.\nuse ui_drawing::{FaceData, Glyph};\n");
    for spec in &FACES {
        write_face(&mut source, &collection, spec)?;
    }
    std::fs::write(out, source).map_err(|error| format!("{out}: {error}"))
}
