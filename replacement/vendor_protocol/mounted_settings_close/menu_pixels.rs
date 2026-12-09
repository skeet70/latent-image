//! Synthetic mounted-menu resources and an independent submitted-RGBA oracle.
//! No stock font, catalog, palette or secondary layout is implied.
use super::ordinary_render_fixture::{IMAGE_SIZE, L169, L32};
use render_commands::{FontId, SurfaceId,
    font_core::{CoverageEncoding, FontAsset, FontConfig, FontEngine, FontSize, FontWorkspace, PixelExtent, WritingMode},
    ordinary_menu_draw::OrdinaryMenuDraw,
    resources::{CatalogSet, DataAddress, DataRegion, LanguageCatalog, LanguageId, ResourceMemory, TextVariant}};

macro_rules! glyph {
    ($name:literal, $code:literal, $bits:literal) => { concat!("STARTCHAR ", $name, "\r\nENCODING ", $code,
        "\r\nSWIDTH 500 0\r\nDWIDTH 4 0\r\nBBX 3 5 0 0\r\nBITMAP\r\n", $bits, "\r\nENDCHAR\r\n") };
}
const FONT: &str = concat!("STARTFONT 2.1\r\nFONT mounted-fixture\r\nSIZE 5 75 75\r\nFONTBOUNDINGBOX 5 5 0 0\r\nCHARS 15\r\n",
    glyph!("space",32,"00\r\n00\r\n00\r\n00\r\n00"), glyph!("one",49,"40\r\nC0\r\n40\r\n40\r\nE0"),
    glyph!("two",50,"E0\r\n20\r\nE0\r\n80\r\nE0"), glyph!("three",51,"E0\r\n20\r\nE0\r\n20\r\nE0"),
    glyph!("six",54,"E0\r\n80\r\nE0\r\nA0\r\nE0"), glyph!("nine",57,"E0\r\nA0\r\nE0\r\n20\r\nE0"),
    glyph!("colon",58,"00\r\n40\r\n00\r\n40\r\n00"), glyph!("A",65,"40\r\nA0\r\nE0\r\nA0\r\nA0"),
    glyph!("E",69,"E0\r\n80\r\nC0\r\n80\r\nE0"), glyph!("G",71,"E0\r\n80\r\nA0\r\nA0\r\nE0"),
    glyph!("I",73,"E0\r\n40\r\n40\r\n40\r\nE0"), glyph!("L",76,"80\r\n80\r\n80\r\n80\r\nE0"),
    glyph!("M",77,"A0\r\nE0\r\nE0\r\nA0\r\nA0"), glyph!("S",83,"E0\r\n80\r\nE0\r\n20\r\nE0"),
    glyph!("Z",90,"E0\r\n20\r\n40\r\n80\r\nE0"), "ENDFONT\r\n");
const PALETTE: [[u8; 3]; 8] = [[19,28,37], [10,20,30], [201,35,48], [231,246,52], [81,82,83], [42,63,91], [13,86,148], [107,30,87]];

pub(super) fn with_painter<R>(run: impl FnOnce(&mut OrdinaryMenuDraw<'_, '_, '_, '_>) -> R) -> R {
    // One synthetic language, three variant-0 UTF-16 records at invented offsets.
    const BASE: u32 = 0x1000;
    let mut bytes = [0; 0x560];
    for (i, (id, label)) in [(L32, "L3:2"), (L169, "L16:9"), (IMAGE_SIZE, "IMAGE SIZE")].into_iter().enumerate() {
        let record = id as usize * 8;
        let metrics = 0x4c0 + i * 12;
        let text = 0x500 + i * 32;
        bytes[record+2] = 1;
        bytes[record+4..record+8].copy_from_slice(&(BASE + metrics as u32).to_le_bytes());
        bytes[metrics..metrics+4].copy_from_slice(&(BASE + text as u32).to_le_bytes());
        for (dst, unit) in bytes[text..].chunks_exact_mut(2).zip(label.encode_utf16()) { dst.copy_from_slice(&unit.to_le_bytes()); }
    }
    let regions = [DataRegion { base: DataAddress(BASE), bytes: &bytes }];
    let language = LanguageId::new(1);
    let languages = [LanguageCatalog { language, records: DataAddress(BASE) }];
    let catalog = CatalogSet { memory: ResourceMemory::new(&regions).unwrap(), catalogs: &languages };
    let mut glyph = [0; 8];
    let mut font = FontEngine::new(FontAsset::parse(FONT.as_bytes()).unwrap(), FontConfig {
        size: FontSize { width: PixelExtent::new(5), height: PixelExtent::new(5) },
        coverage: CoverageEncoding::PackedMsb1, writing: WritingMode::Horizontal,
    }, FontWorkspace::bitmap(&mut glyph)).unwrap();
    run(&mut OrdinaryMenuDraw::new(&catalog, language, TextVariant(0), FontId(4), &mut font, 5, &PALETTE, &mut [0; 16]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExpectedMenu { Picker32, Picker169, Parent32, Parent169 }

// Literal complete label rasters, not decoded from the font or draw commands.
const R32: [&str;5] = ["#.. ### ... ###", "#.. ..# .#. ..#", "#.. ### ... ###", "#.. ..# .#. #..", "### ### ... ###"];
const R169: [&str;5] = ["#.. .#. ### ... ###", "#.. ##. #.. .#. #.#", "#.. .#. ### ... ###", "#.. .#. #.# .#. ..#", "### ### ### ... ###"];
const TITLE: [&str;5] = ["### #.# .#. ### ### ... ### ### ### ###", ".#. ### #.# #.. #.. ... #.. .#. ..# #..",
    ".#. ### ### #.# ##. ... ### .#. .#. ##.", ".#. #.# #.# #.# #.. ... ..# .#. #.. #..", "### #.# #.# ### ### ... ### ### ### ###"];
type Pixel = [u8;4];
fn ink(line: &mut [Pixel], x: usize, mask: &str, colour: Pixel) {
    for (offset, byte) in mask.bytes().enumerate() { if byte == b'#' { line[x+offset] = colour; } }
}

impl ExpectedMenu {
    pub(super) fn check(self, surface: SurfaceId, pixels: &[u8]) {
        let wide_value = matches!(self, Self::Picker169 | Self::Parent169);
        match surface {
            SurfaceId::Osd => {
                assert_eq!(pixels.len(), 720*480*4);
                let parent = matches!(self, Self::Parent32 | Self::Parent169);
                let selected = if self == Self::Picker169 { 40 } else { 20 };
                let base = [[10,20,30,255];720];
                let mut bar = base;
                bar[10..310].fill([42,63,91,255]);
                for (y, row) in pixels.chunks_exact(720*4).enumerate() {
                    let in_bar = (selected..selected+20).contains(&y);
                    let background = if in_bar { &bar } else { &base };
                    let mut marked;
                    let expected = if (20..25).contains(&y) || (!parent && (40..45).contains(&y)) {
                        let n = y % 20;
                        let foreground = if in_bar { [231,246,52,255] } else { [201,35,48,255] };
                        marked = *background;
                        if parent {
                            ink(&mut marked, 14, TITLE[n], foreground);
                            ink(&mut marked, 170, if wide_value { R169[n] } else { R32[n] }, foreground);
                        } else { ink(&mut marked, 14, if y < 40 { R32[n] } else { R169[n] }, foreground); }
                        &marked
                    } else { background };
                    assert!(row == expected.as_flattened(), "{self:?}: panel RGBA row {y} differs");
                }
            }
            SurfaceId::Stage3 => {
                assert_eq!(pixels.len(), 960*544*4);
                let base = [[19,28,37,255];960];
                let mut filled = base;
                filled[933..956].fill(if wide_value { [107,30,87,255] } else { [13,86,148,255] });
                for (y, row) in pixels.chunks_exact(960*4).enumerate() {
                    let expected = if (515..536).contains(&y) { &filled } else { &base };
                    assert!(row == expected.as_flattened(), "{self:?}: wide RGBA row {y} differs");
                }
            }
            _ => panic!("unexpected mounted surface {surface:?}"),
        }
    }
}
