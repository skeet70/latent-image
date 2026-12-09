use super::*;
use crate::{Alpha, CatalogTextId, PaletteIndex, SurfaceId,
    context::{GraphicsContext, OutputMode, RenderOutputError},
    font_core::{FontAsset, FontConfig, FontSize, FontWorkspace, PixelExtent},
    producer::{CommandBuffer, MenuLayout, MenuStyle, MenuView, ResourceContent, RowState, RowView},
    publisher::{ContextId, Publisher, SubmissionError},
    resources::{DataAddress, DataRegion, LanguageCatalog, ResourceMemory},
    test_buffers::StaticBuffers, RowIndex};
use core::num::NonZeroU16;

const FONT: &[u8] = b"STARTFONT 2.1\r\nFONT cell-test\r\nSIZE 4 75 75\r\nFONTBOUNDINGBOX 4 4 0 0\r\nCHARS 2\r\nSTARTCHAR A\r\nENCODING 65\r\nSWIDTH 500 0\r\nDWIDTH 4 0\r\nBBX 3 2 1 -1\r\nBITMAP\r\nA0\r\n40\r\nENDCHAR\r\nSTARTCHAR B\r\nENCODING 66\r\nSWIDTH 500 0\r\nDWIDTH 3 0\r\nBBX 2 2 0 0\r\nBITMAP\r\nC0\r\n80\r\nENDCHAR\r\nENDFONT\r\n";
const BASE: [u8;4] = [10,20,30,255];
const NORMAL: [u8;4] = [100,110,120,255];
const DISABLED: [u8;4] = [30,40,50,255];
const SELECT_BG: [u8;4] = [20,80,100,255];
const SELECT_TEXT: [u8;4] = [135,90,70,255];
const PALETTE: [[u8;3];5] = [[10,20,30],[100,110,120],[30,40,50],[20,80,100],[250,100,40]];
fn c(index: u32, alpha: u8) -> Colour { Colour { palette: PaletteIndex(index), alpha: Alpha(alpha) } }
fn point(x: u16, y: u16) -> PanelPoint { PanelPoint::new(x,y).unwrap() }
fn rect(x: u16,y: u16,w: u16,h: u16) -> PanelRect { PanelRect::new(point(x,y),w,h).unwrap() }
fn resource(id: u32) -> ResourceContent<'static> { ResourceContent::Text(TextRef::Catalog(CatalogTextId::new(id).unwrap())) }
fn record(bytes: &mut [u8], record: usize, metrics: usize, text: usize, units: &[u16]) {
    bytes[record+2] = 1;
    bytes[record+4..record+8].copy_from_slice(&(0x1000 + metrics as u32).to_le_bytes());
    bytes[metrics..metrics+4].copy_from_slice(&(0x1000 + text as u32).to_le_bytes());
    for (index, unit) in units.iter().chain(core::iter::once(&0)).enumerate() {
        bytes[text+index*2..text+index*2+2].copy_from_slice(&unit.to_le_bytes());
    }
}

#[test]
fn catalog_menu_glyphs_clip_blend_and_qualify_exact_publisher_receipt() {
    let mut bytes = [0;512];
    // Language 2 deliberately differs from 1; all asset offsets are invented.
    record(&mut bytes, 8, 0x80, 0x100, &[66]);
    record(&mut bytes, 0x48, 0x90, 0x110, &[65,66]);
    record(&mut bytes, 0x50, 0xa0, 0x120, &[66,65]);
    record(&mut bytes, 0x58, 0xb0, 0x130, &[65]);
    record(&mut bytes, 0x60, 0xc0, 0x140, &[0x03b1]);
    record(&mut bytes, 0x68, 0xd0, 0x150, &[90]);
    let regions = [DataRegion { base: DataAddress(0x1000), bytes: &bytes }];
    let catalogs = [LanguageCatalog { language: LanguageId::new(1), records: DataAddress(0x1000) },
        LanguageCatalog { language: LanguageId::new(2), records: DataAddress(0x1040) }];
    let catalog = CatalogSet { memory: ResourceMemory::new(&regions).unwrap(), catalogs: &catalogs };
    let mut glyph_bytes = [0;4];
    let mut font = FontEngine::new(FontAsset::parse(FONT).unwrap(), FontConfig {
        size: FontSize { width: PixelExtent::new(4), height: PixelExtent::new(4) },
        coverage: CoverageEncoding::PackedMsb1, writing: WritingMode::Horizontal,
    }, FontWorkspace::bitmap(&mut glyph_bytes)).unwrap();
    let mut text = [0;16];
    let mut draw = OrdinaryMenuDraw::new(&catalog, LanguageId::new(2), TextVariant(0), FontId(8), &mut font, 2, &PALETTE, &mut text);
    let rows = [RowView { label: resource(1), value: None, state: RowState::Enabled },
        RowView { label: resource(2), value: None, state: RowState::Enabled },
        RowView { label: resource(3), value: None, state: RowState::Disabled }];
    let layout = MenuLayout { bounds: rect(3,4,7,12), row_height: NonZeroU16::new(4).unwrap(), label_inset: 1, value_inset: 6 };
    let style = MenuStyle { font: FontId(8), background: c(0,255), normal: c(1,255), disabled: c(2,255),
        selection_background: c(3,255), selected: c(4,128) };
    let mut commands = [DrawCommand::ResetClip;16];
    let mut list = CommandBuffer::new(&mut commands);
    list.compose_menu(MenuView { rows: &rows, cursor: Some(RowIndex(1)), scroll_top: RowIndex(0), layout, style }).unwrap();
    static BUFFERS: StaticBuffers = StaticBuffers::new(0xa5);
    let [first,second] = BUFFERS.take();
    let mut graphics = GraphicsContext::new();
    let install = graphics.install(Publisher::new(ContextId::new(0x101).unwrap(),SurfaceId::Osd,first,second).unwrap());
    assert!(install.is_ok());
    let batch = graphics.render_output(OutputMode::Panel,list.draw_list(),None,&mut draw).unwrap();
    let member = batch.frames()[0].unwrap();
    assert_eq!(graphics.take_output_presented(),None);
    graphics.submit_member(batch,member,|actual,pixels| {
        assert_eq!(actual, member);
        // Literal independent expected ink coordinates, including the clipped A
        // at the selected row's right edge (the x=10 pixel must stay BASE).
        for (i, pixel) in pixels.chunks_exact(4).enumerate() {
            let (x,y) = (i%720,i/720);
            let expected = if [(5,5),(7,5),(6,6),(8,4),(9,4),(8,5)].contains(&(x,y)) { NORMAL }
                else if [(4,8),(5,8),(4,9),(8,9),(9,10)].contains(&(x,y)) { SELECT_TEXT }
                else if [(5,13),(7,13),(6,14)].contains(&(x,y)) { DISABLED }
                else if (3..10).contains(&x) && (8..12).contains(&y) { SELECT_BG }
                else { BASE };
            assert_eq!(pixel,expected,"pixel ({x},{y})");
        }
        Ok::<_,SubmissionError<()>>(())
    }).unwrap().unwrap();
    assert_eq!(graphics.take_output_presented(),None);
    graphics.acknowledge(member.surface,member.frame).unwrap();
    assert_eq!(graphics.take_output_presented().unwrap().batch,batch);
    let retained = graphics.surface(SurfaceId::Osd).unwrap().states();
    let prefix = [DrawCommand::ResetClip,DrawCommand::Fill { rect: rect(0,0,720,480),colour:c(0,255) }];
    for (id,error) in [(4,DrawError::UnsupportedText),(5,DrawError::Font(FontError::MissingGlyph(GlyphId::new(90)))),
        (6,DrawError::Resource(ResourceError::Variant))] {
        let bad = [prefix[0],prefix[1],DrawCommand::Text { origin: point(0,0),font: FontId(8),colour:c(1,255),text:TextRef::Catalog(CatalogTextId::new(id).unwrap()) }];
        assert!(matches!(graphics.render_output(OutputMode::Panel,DrawList::new(SurfaceId::Osd,&bad),None,&mut draw),
            Err(RenderOutputError::Draw { error: actual, .. }) if actual == error));
        assert_eq!(graphics.surface(SurfaceId::Osd).unwrap().states(),retained);
        assert_eq!(graphics.take_output_presented(),None);
    }
    assert!(matches!(graphics.render_output(OutputMode::Panel,DrawList::new(SurfaceId::Osd,&prefix[..1]),None,&mut draw),
        Err(RenderOutputError::Draw { error: DrawError::MissingOpaqueBase, .. })));
    assert_eq!(graphics.surface(SurfaceId::Osd).unwrap().states(),retained);

    // A smaller RGBA plan must not accept geometry valid only on a larger one.
    let half = SurfaceId::Stage2;
    static HALF: StaticBuffers<{360*240*4}> = StaticBuffers::new(0);
    let [first,second] = HALF.take();
    assert!(graphics.install(Publisher::new(ContextId::new(0x102).unwrap(),half,first,second).unwrap()).is_ok());
    let full = rect(0,0,360,240);
    let outside = rect(359,239,2,1);
    for (base, command, expected) in [
        (255, DrawCommand::Fill { rect: outside, colour:c(1,255) }, DrawError::Geometry),
        (255, DrawCommand::Clip(outside), DrawError::Geometry),
        (255, DrawCommand::Text { origin: point(360,0),font:FontId(8),colour:c(1,255),text:TextRef::Inline("A") }, DrawError::Geometry),
        (255, DrawCommand::Glyph { origin: point(0,0),font:FontId(8),glyph:'A',colour:c(1,255) }, DrawError::UnsupportedCommand),
        (255, DrawCommand::Text { origin: point(0,0),font:FontId(8),colour:c(1,255),text:TextRef::Inline("α") }, DrawError::UnsupportedText),
        (254, DrawCommand::ResetClip, DrawError::MissingOpaqueBase),
    ] {
        let commands = [DrawCommand::ResetClip, DrawCommand::Fill { rect:full,colour:c(0,base) }, command];
        assert!(matches!(graphics.render_output(OutputMode::HalfPanel,DrawList::new(half,&commands),None,&mut draw),
            Err(RenderOutputError::Draw { error, .. }) if error == expected));
        assert_eq!(graphics.take_output_presented(),None);
    }
}
