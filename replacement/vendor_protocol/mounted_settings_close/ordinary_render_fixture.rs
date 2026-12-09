use super::{settings, CLASS, PAGE, CHILD, SIZE, ASPECT, Menu, Transport, Configuration};
use menu_engine::{frame::MenuClass, tree::RowChild};
use ordinary_application::{RenderTarget, RendererAcknowledgement};
use ordinary_render::{BoundOutput, JoinError, MenuIdentity, MenuRow, OrdinaryRenderer, RowContent, ViewSource};
use render_commands::{Alpha, Colour, DrawCommand, DrawList, FontId, PaletteIndex, PanelPoint, PanelRect, SurfaceId, TextRef, PANEL_BYTES,
    context::{DrawBackend, GraphicsContext, OutputMode, SurfaceFrame},
    producer::{MenuLayout, MenuStyle, ResourceContent, RowState, RowView, SemanticPrerequisite},
    publisher::{CloseState, ContextId, DrainState, Publisher, SubmissionError}};
use std::num::NonZeroU16;
use xm1_sector_save::mounted_application::MountedOrdinaryApplication;
use xm1_vendor_protocol::filesystem_runtime::SectorIo;

type Mounted<'s, 'a, 'w, 'm, 't, I> = MountedOrdinaryApplication<'s, 'a, 'w, 'm, 't,
    Transport, I, settings::RetainedDriver, Configuration, Menu>;

#[path = "../../render_commands/src/test_buffers.rs"]
mod test_buffers;
use test_buffers::StaticBuffers;

const fn colour(index: u32) -> Colour { Colour { palette: PaletteIndex(index), alpha: Alpha(255) } }
const WIDE_RECT: PanelRect = PanelRect::new(PanelPoint::new(0, 0).unwrap(), 100, 60).unwrap();
const WIDE_ONE: [DrawCommand<'static>; 2] = [DrawCommand::ResetClip, DrawCommand::Fill { rect: WIDE_RECT, colour: colour(0x81) }];
const WIDE_TWO: [DrawCommand<'static>; 2] = [DrawCommand::ResetClip, DrawCommand::Fill { rect: WIDE_RECT, colour: colour(0x82) }];
const EMPTY_ROW: RowView<'static> = RowView { label: ResourceContent::Unavailable(SemanticPrerequisite::MenuData), value: None, state: RowState::Hidden };

fn size_label(size: u32, aspect: u32) -> Option<&'static str> {
    match (size, aspect) { (0, 1) => Some("L 3:2"), (0, 2) => Some("L 16:9"), _ => None }
}
fn live_label(storage: &settings::Storage<'_>) -> Option<&'static str> { size_label(settings::read(storage, SIZE), settings::read(storage, ASPECT)) }
fn text(value: &'static str) -> ResourceContent<'static> { ResourceContent::Text(TextRef::Inline(value)) }

// Independent synthetic semantic resources for the mounted fixture's two actual tree nodes.
struct Catalog;
impl<'a> ViewSource<'static, settings::Storage<'a>> for Catalog {
    type Error = (MenuClass, u32);
    fn menu_layout(&mut self, target: &RenderTarget<'_, settings::Storage<'a>>, menu: MenuIdentity) -> Result<(MenuLayout, MenuStyle), Self::Error> {
        if menu.node == CHILD && menu.class == CLASS {
            assert_eq!(target.tree().node(CHILD).unwrap().class, CLASS);
            let pair = menu.opening.expect("opened IMAGE SIZE visit");
            assert_eq!((pair.size.get(), pair.aspect.get()), (0, 1));
        } else if menu.node == PAGE && menu.class == MenuClass::new(5) {
            assert_eq!(menu.opening, None);
        } else { return Err((menu.class, 0)); }
        Ok((MenuLayout { bounds: PanelRect::new(PanelPoint::new(10, 20).unwrap(), 300, 140).unwrap(),
            row_height: NonZeroU16::new(20).unwrap(), label_inset: 4, value_inset: 160 },
            MenuStyle { font: FontId(4), background: colour(1), normal: colour(2), selected: colour(3), disabled: colour(4), selection_background: colour(5) }))
    }
    fn row_content(&mut self, target: &RenderTarget<'_, settings::Storage<'a>>, menu: MenuIdentity, row: MenuRow) -> Result<RowContent<'static>, Self::Error> {
        let error = (menu.class, row.token.get());
        let (label, value) = match (menu.node, row.token.get(), row.child) {
            (CHILD, token @ (1 | 2), RowChild::Leaf) => (size_label(0, token).ok_or(error)?, None),
            (PAGE, 0xf6, RowChild::Node(CHILD)) => ("IMAGE SIZE", Some(text(live_label(target.settings()).ok_or(error)?))),
            _ => return Err(error),
        };
        Ok(RowContent { label: text(label), value })
    }
    fn secondary(&mut self, target: &RenderTarget<'_, settings::Storage<'a>>, surface: SurfaceId) -> Result<DrawList<'static>, Self::Error> {
        if surface != SurfaceId::Stage3 { return Err((CLASS, 0)); }
        let commands = match live_label(target.settings()) {
            Some("L 3:2") => &WIDE_ONE,
            Some("L 16:9") => &WIDE_TWO,
            _ => return Err((CLASS, 0)),
        };
        Ok(DrawList::new(surface, commands))
    }
}

struct Draw;
impl DrawBackend for Draw {
    type Error = ();
    fn draw(&mut self, member: SurfaceFrame, list: DrawList<'_>, pixels: &mut [u8]) -> Result<(), ()> {
        assert_eq!(list.surface(), member.surface);
        assert_eq!(pixels.len(), member.surface.byte_len());
        let marker = match member.surface {
            SurfaceId::Osd => {
                let mut selected = list.commands().iter().filter_map(|command| match command {
                    DrawCommand::Text { text: TextRef::Inline(label), colour: ink, .. } if *ink == colour(3) => Some(*label),
                    _ => None,
                });
                match (selected.next(), selected.next(), selected.next()) {
                    (Some("L 3:2"), None, None) => 1,
                    (Some("L 16:9"), None, None) => 2,
                    (Some("IMAGE SIZE"), Some("L 3:2"), None) => 0x11,
                    (Some("IMAGE SIZE"), Some("L 16:9"), None) => 0x12,
                    _ => return Err(()),
                }
            }
            SurfaceId::Stage3 => match list.commands() {
                [DrawCommand::ResetClip, DrawCommand::Fill { rect, colour: ink }] if *rect == WIDE_RECT && *ink == colour(0x81) => 0x81,
                [DrawCommand::ResetClip, DrawCommand::Fill { rect, colour: ink }] if *rect == WIDE_RECT && *ink == colour(0x82) => 0x82,
                _ => return Err(()),
            },
            _ => return Err(()),
        };
        pixels.fill(marker);
        Ok(())
    }
}

fn lane(surface: SurfaceId) -> usize {
    match surface { SurfaceId::Osd => 0, SurfaceId::Stage3 => 1, _ => panic!("unexpected fixture surface") }
}
#[derive(Default)]
struct Presenter {
    queued: [Option<SurfaceFrame>; 2],
    displayed: [Option<SurfaceFrame>; 2],
}
impl Presenter {
    fn submit(&mut self, member: SurfaceFrame, pixels: &[u8], expected_panel: u8) -> Result<(), SubmissionError<()>> {
        let index = lane(member.surface);
        let expected = if index == 0 { expected_panel } else { 0x80 | (expected_panel & 0xf) };
        assert_eq!(pixels.len(), member.surface.byte_len());
        assert!(pixels.iter().all(|&pixel| pixel == expected), "presentation payload differs from expected view");
        assert!(self.queued[index].replace(member).is_none(), "replayed submission");
        Ok(())
    }
    fn latch(&mut self, surface: SurfaceId) -> SurfaceFrame {
        let index = lane(surface);
        let frame = self.queued[index].take().expect("independent presentation requires submitted member");
        self.displayed[index] = Some(frame);
        frame
    }
    fn attached_context(&self, surface: SurfaceId) -> ContextId {
        let index = lane(surface);
        self.queued[index].or(self.displayed[index]).expect("attached surface").frame.context()
    }
    fn detach(&mut self, surface: SurfaceId) -> ContextId {
        let index = lane(surface);
        let old = self.displayed[index].take();
        let queued = self.queued[index].take();
        if let (Some(old), Some(next)) = (old, queued) { assert_eq!(old.frame.context(), next.frame.context()); }
        queued.or(old).expect("detachment requires an attached surface").frame.context()
    }
}

pub(super) struct RenderFixture {
    pub(super) renderer: OrdinaryRenderer,
    presenter: Presenter,
}
impl RenderFixture {
    pub(super) fn new() -> Self {
        static PANEL: StaticBuffers = StaticBuffers::new(0);
        static WIDE: StaticBuffers<{960 * 544 * 4}> = StaticBuffers::new(0);
        let mut context = GraphicsContext::new();
        for (surface, id, buffers) in [(SurfaceId::Osd, 101, PANEL.take()), (SurfaceId::Stage3, 102, WIDE.take())] {
            let [first, second] = buffers;
            assert!(context.install(Publisher::new(ContextId::new(id).unwrap(), surface, first, second).unwrap()).is_ok());
        }
        Self { renderer: OrdinaryRenderer::new(context), presenter: Presenter::default() }
    }
    pub(super) fn queue<I: SectorIo>(&mut self, app: &mut Mounted<'_, '_, '_, '_, '_, I>, mode: OutputMode, expected_panel: u8) -> BoundOutput {
        let output = app.render_output(&mut self.renderer, mode, &mut Catalog, &mut [EMPTY_ROW; 2], &mut [DrawCommand::ResetClip; 16], &mut Draw).unwrap();
        assert_eq!(app.render_request(), Some(output.request()));
        let first = output.batch().frames()[0].unwrap();
        assert!(app.acknowledge_render_member(&mut self.renderer, first).is_err(), "draw is not presentation");
        for member in output.batch().frames().into_iter().flatten() {
            assert_eq!(app.submit_render_member(&mut self.renderer, member, |actual, pixels| self.presenter.submit(actual, pixels, expected_panel)), Ok(Ok(())));
        }
        output
    }
    pub(super) fn latch<I: SectorIo>(&mut self, app: &mut Mounted<'_, '_, '_, '_, '_, I>, surface: SurfaceId) -> Result<Option<RendererAcknowledgement>, JoinError> {
        app.acknowledge_render_member(&mut self.renderer, self.presenter.latch(surface))
    }
    pub(super) fn detach_all(&mut self) {
        assert_eq!(self.renderer.close(), CloseState::Pending);
        let panel = self.presenter.detach(SurfaceId::Osd);
        let wrong = self.presenter.attached_context(SurfaceId::Stage3);
        assert!(self.renderer.acknowledge_detached(SurfaceId::Osd, wrong).is_err());
        assert_eq!(self.renderer.acknowledge_detached(SurfaceId::Osd, panel), Ok(CloseState::Pending));
        assert!(self.renderer.release(SurfaceId::Stage3).is_err());
        let wide = self.presenter.detach(SurfaceId::Stage3);
        assert_eq!(self.renderer.acknowledge_detached(SurfaceId::Stage3, wide), Ok(CloseState::Released));
        assert_eq!(self.renderer.drain_state(), DrainState::Drained);
        assert!(self.renderer.release(SurfaceId::Osd).is_ok());
        assert!(self.renderer.release(SurfaceId::Stage3).is_ok());
    }
}
