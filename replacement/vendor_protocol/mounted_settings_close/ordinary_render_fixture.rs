use super::{settings, CLASS, PAGE, CHILD, SIZE, ASPECT, TREE, Menu, Transport, Configuration};
use menu_engine::{frame::MenuClass, tree::{Label, RowChild, StringId}};
use ordinary_application::{RenderTarget, RendererAcknowledgement};
use ordinary_render::{BoundOutput, JoinError, MenuIdentity, MenuRow, OrdinaryRenderer, RowContent, ViewSource,
    picker_labels::{ImageSizePickerView, LabelTable}};
use render_commands::{Alpha, CatalogTextId, Colour, DrawCommand, DrawList, FontId, PaletteIndex, PanelPoint, PanelRect, SurfaceId, TextRef, PANEL_BYTES,
    context::{DrawBackend, GraphicsContext, OutputMode, SurfaceFrame},
    producer::{MenuLayout, MenuStyle, ResourceContent, RowState, RowView, SemanticPrerequisite},
    publisher::{CloseState, ContextId, DrainState, Publisher, SubmissionError}};
use std::num::NonZeroU16;
use xm1_sector_save::mounted_application::{MountedOrdinaryApplication, RetiringMountedApplication, SurfaceAttachment, RetirementBlocker, DetachmentError};
use xm1_vendor_protocol::filesystem_runtime::SectorIo;

type Mounted<'s, 'a, 'w, 'm, 't, I> = MountedOrdinaryApplication<'s, 'a, 'w, 'm, 't,
    Transport, I, settings::RetainedDriver, Configuration, Menu>;
type Retiring<'s, 'a, 'w, 'm, 't, I> = RetiringMountedApplication<'s, 'a, 'w, 'm, 't,
    Transport, I, settings::RetainedDriver, Configuration, Menu>;

#[path = "../../render_commands/src/test_buffers.rs"]
mod test_buffers;
use test_buffers::StaticBuffers;

const fn colour(index: u32) -> Colour { Colour { palette: PaletteIndex(index), alpha: Alpha(255) } }
const WIDE_RECT: PanelRect = PanelRect::new(PanelPoint::new(0, 0).unwrap(), 100, 60).unwrap();
const WIDE_ONE: [DrawCommand<'static>; 2] = [DrawCommand::ResetClip, DrawCommand::Fill { rect: WIDE_RECT, colour: colour(0x81) }];
const WIDE_TWO: [DrawCommand<'static>; 2] = [DrawCommand::ResetClip, DrawCommand::Fill { rect: WIDE_RECT, colour: colour(0x82) }];
const EMPTY_ROW: RowView<'static> = RowView { label: ResourceContent::Unavailable(SemanticPrerequisite::MenuData), value: None, state: RowState::Hidden };

// Independent resource IDs for this invented two-row tree. The picker itself
// must take the Main/List field, not one of the other three words or the token.
const L32: u32 = 0x61;
const L169: u32 = 0x79;
const IMAGE_SIZE: u32 = 0x93;
const fn label(main: u32) -> Label {
    Label { preview_icon: StringId::new(main + 1), list_icon: StringId::new(main), help: StringId::new(main + 2), name: StringId::new(main + 3) }
}
static SIZE_LABELS: [Label; 2] = [label(L32), label(L169)];
const LABELS: LabelTable<'static> = LabelTable { tree: TREE.identity, by_node: &[None, Some(&SIZE_LABELS)] };
fn live_label(storage: &settings::Storage<'_>) -> Option<u32> {
    match (settings::read(storage, SIZE), settings::read(storage, ASPECT)) {
        (0, 1) => Some(L32), (0, 2) => Some(L169), _ => None,
    }
}
fn text(id: u32) -> ResourceContent<'static> { ResourceContent::Text(TextRef::Catalog(CatalogTextId::new(id).unwrap())) }
fn layout() -> (MenuLayout, MenuStyle) {
    (MenuLayout { bounds: PanelRect::new(PanelPoint::new(10, 20).unwrap(), 300, 140).unwrap(),
        row_height: NonZeroU16::new(20).unwrap(), label_inset: 4, value_inset: 160 },
        MenuStyle { font: FontId(4), background: colour(1), normal: colour(2), selected: colour(3), disabled: colour(4), selection_background: colour(5) })
}

// Parent value and wide-surface semantics remain explicit fixture ports; the
// actual picker uses the shared row/catalog resolver.
struct Catalog { picker: ImageSizePickerView<'static> }
impl Catalog {
    fn new() -> Self {
        let (layout, style) = layout();
        Self { picker: ImageSizePickerView::new(LABELS.bind(&TREE, CHILD).unwrap(), layout, style) }
    }
}
impl<'a> ViewSource<'static, settings::Storage<'a>> for Catalog {
    type Error = (MenuClass, u32);
    fn menu_layout(&mut self, target: &RenderTarget<'_, settings::Storage<'a>>, menu: MenuIdentity) -> Result<(MenuLayout, MenuStyle), Self::Error> {
        if menu.node == CHILD && menu.class == CLASS {
            assert_eq!(target.tree().node(CHILD).unwrap().class, CLASS);
            let pair = menu.opening.expect("opened IMAGE SIZE visit");
            assert_eq!((pair.size.get(), pair.aspect.get()), (0, 1));
            return self.picker.menu_layout(target, menu).map_err(|_| (menu.class, 0));
        } else if menu.node == PAGE && menu.class == MenuClass::new(5) {
            assert_eq!(menu.opening, None);
        } else { return Err((menu.class, 0)); }
        Ok(layout())
    }
    fn row_content(&mut self, target: &RenderTarget<'_, settings::Storage<'a>>, menu: MenuIdentity, row: MenuRow) -> Result<RowContent<'static>, Self::Error> {
        let error = (menu.class, row.token.get());
        match (menu.node, row.token.get(), row.child) {
            (CHILD, _, _) => self.picker.row_content(target, menu, row).map_err(|_| error),
            (PAGE, 0xf6, RowChild::Node(CHILD)) => Ok(RowContent { label: text(IMAGE_SIZE), value: Some(text(live_label(target.settings()).ok_or(error)?)) }),
            _ => Err(error),
        }
    }
    fn secondary(&mut self, target: &RenderTarget<'_, settings::Storage<'a>>, surface: SurfaceId) -> Result<DrawList<'static>, Self::Error> {
        if surface != SurfaceId::Stage3 { return Err((CLASS, 0)); }
        let commands = match live_label(target.settings()) {
            Some(L32) => &WIDE_ONE,
            Some(L169) => &WIDE_TWO,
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
                    DrawCommand::Text { text: TextRef::Catalog(id), colour: ink, .. } if *ink == colour(3) => Some(id.value()),
                    _ => None,
                });
                match (selected.next(), selected.next(), selected.next()) {
                    (Some(L32), None, None) => 1,
                    (Some(L169), None, None) => 2,
                    (Some(IMAGE_SIZE), Some(L32), None) => 0x11,
                    (Some(IMAGE_SIZE), Some(L169), None) => 0x12,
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
    queued: [Option<SurfaceAttachment>; 2],
    displayed: [Option<SurfaceAttachment>; 2],
}
impl Presenter {
    fn submit(&mut self, attachment: SurfaceAttachment, pixels: &[u8], expected_panel: u8) -> Result<(), SubmissionError<()>> {
        let member = attachment.member();
        let index = lane(member.surface);
        let expected = if index == 0 { expected_panel } else { 0x80 | (expected_panel & 0xf) };
        assert_eq!(pixels.len(), member.surface.byte_len());
        assert!(pixels.iter().all(|&pixel| pixel == expected), "presentation payload differs from expected view");
        assert!(self.queued[index].replace(attachment).is_none(), "replayed submission");
        Ok(())
    }
    fn latch(&mut self, surface: SurfaceId) -> SurfaceAttachment {
        let index = lane(surface);
        let frame = self.queued[index].take().expect("independent presentation requires submitted member");
        self.displayed[index] = Some(frame);
        frame
    }
    fn attached(&self, surface: SurfaceId) -> SurfaceAttachment {
        let index = lane(surface);
        self.queued[index].or(self.displayed[index]).expect("attached surface")
    }
    fn detach(&mut self, surface: SurfaceId) -> SurfaceAttachment {
        let index = lane(surface);
        let old = self.displayed[index].take();
        let queued = self.queued[index].take();
        if let (Some(old), Some(next)) = (old, queued) {
            assert_eq!(old.member().frame.context(), next.member().frame.context());
        }
        queued.or(old).expect("detachment requires an attached surface")
    }
}

pub(super) struct RenderFixture {
    presenter: Presenter,
}
impl RenderFixture {
    pub(super) fn new() -> (Self, OrdinaryRenderer) {
        static PANEL: StaticBuffers = StaticBuffers::new(0);
        Self::dual(PANEL.take(), Self::wide_buffers())
    }
    pub(super) fn wide_buffers() -> [&'static mut [u8]; 2] {
        static WIDE: StaticBuffers<{960 * 544 * 4}> = StaticBuffers::new(0);
        WIDE.take()
    }
    pub(super) fn dual(panel: [&'static mut [u8]; 2], wide: [&'static mut [u8]; 2]) -> (Self, OrdinaryRenderer) {
        let mut context = GraphicsContext::new();
        for (surface, id, buffers) in [(SurfaceId::Osd, 101, panel), (SurfaceId::Stage3, 102, wide)] {
            let [first, second] = buffers;
            assert!(context.install(Publisher::new(ContextId::new(id).unwrap(), surface, first, second).unwrap()).is_ok());
        }
        (Self { presenter: Presenter::default() }, OrdinaryRenderer::new(context))
    }
    fn panel_context(buffers: [&'static mut [u8]; 2]) -> GraphicsContext {
        let mut context = GraphicsContext::new();
        let [first, second] = buffers;
        assert!(context.install(Publisher::new(ContextId::new(101).unwrap(), SurfaceId::Osd, first, second).unwrap()).is_ok());
        context
    }
    pub(super) fn panel_only(buffers: [&'static mut [u8]; 2]) -> (Self, OrdinaryRenderer) {
        (Self { presenter: Presenter::default() }, OrdinaryRenderer::new(Self::panel_context(buffers)))
    }
    /// Real prior external graphics use, before admission to the mounted
    /// application. Its independently retained submission cannot be adopted.
    pub(super) fn panel_inflight(buffers: [&'static mut [u8]; 2], latched: bool) -> (OrdinaryRenderer, SurfaceFrame) {
        let mut context = Self::panel_context(buffers);
        let batch = context.begin_output(OutputMode::Panel).unwrap();
        let member = batch.frames()[0].unwrap();
        context.drawing_pixels(batch, member).unwrap().fill(0x39);
        context.publish_output(batch).unwrap();
        let mut retained = None;
        assert_eq!(context.submit_member(batch, member, |actual, pixels| {
            assert!(pixels.iter().all(|&byte| byte == 0x39));
            retained = Some(actual);
            Ok::<(), SubmissionError<()>>(())
        }), Ok(Ok(())));
        if latched {
            context.acknowledge(member.surface, member.frame).unwrap();
            assert!(context.take_output_presented().is_some());
        }
        (OrdinaryRenderer::new(context), retained.unwrap())
    }
    pub(super) fn control_panel_buffers() -> [&'static mut [u8]; 2] {
        static PANEL: StaticBuffers = StaticBuffers::new(0);
        PANEL.take()
    }
    pub(super) fn draw<I: SectorIo>(&mut self, app: &mut Mounted<'_, '_, '_, '_, '_, I>, mode: OutputMode) -> BoundOutput {
        let output = app.render_output(mode, &mut Catalog::new(), &mut [EMPTY_ROW; 2], &mut [DrawCommand::ResetClip; 16], &mut Draw).unwrap();
        assert_eq!(app.render_request(), Some(output.request()));
        assert_eq!(app.ready(), None, "draw is not presentation");
        output
    }
    pub(super) fn submit_panel_control<I: SectorIo>(&mut self, app: &mut Mounted<'_, '_, '_, '_, '_, I>, result: SubmissionError<()>) -> SurfaceAttachment {
        let member = self.draw(app, OutputMode::Panel).batch().frames()[0].unwrap();
        let mut issued = None;
        assert_eq!(app.submit_render_member(member, |attachment, pixels| {
            issued = Some(attachment);
            if result == SubmissionError::Uncertain(()) { self.presenter.submit(attachment, pixels, 1).unwrap(); }
            Err(result)
        }), Ok(Err(result)));
        issued.unwrap()
    }
    pub(super) fn queue<I: SectorIo>(&mut self, app: &mut Mounted<'_, '_, '_, '_, '_, I>, mode: OutputMode, expected_panel: u8) -> BoundOutput {
        let output = self.draw(app, mode);
        for member in output.batch().frames().into_iter().flatten() {
            assert_eq!(app.submit_render_member(member, |attachment, pixels| self.presenter.submit(attachment, pixels, expected_panel)), Ok(Ok(())));
        }
        output
    }
    pub(super) fn latch<I: SectorIo>(&mut self, app: &mut Mounted<'_, '_, '_, '_, '_, I>, surface: SurfaceId) -> Result<Option<RendererAcknowledgement>, JoinError> {
        app.acknowledge_render_member(self.presenter.latch(surface))
    }
    pub(super) fn attached(&self, surface: SurfaceId) -> SurfaceAttachment { self.presenter.attached(surface) }
    pub(super) fn detach(&mut self, surface: SurfaceId) -> SurfaceAttachment { self.presenter.detach(surface) }
    pub(super) fn late_latch(&mut self, surface: SurfaceId) -> SurfaceAttachment { self.presenter.latch(surface) }

    pub(super) fn detach_all<'s, 'a, 'w, 'm, 't, I: SectorIo>(
        &mut self, mut retiring: Retiring<'s, 'a, 'w, 'm, 't, I>,
        first: SurfaceId, stale: SurfaceAttachment,
    ) -> Retiring<'s, 'a, 'w, 'm, 't, I> {
        let second = if first == SurfaceId::Osd { SurfaceId::Stage3 } else { SurfaceId::Osd };
        assert_eq!(retiring.close_state(), CloseState::Pending);
        assert!(retiring.reclaim(first).is_err());
        retiring = blocked(retiring, RetirementBlocker::GraphicsPending);
        assert!(retiring.acknowledge_detached(stale.member().surface, stale).is_err(), "old frame is no detach substitute");
        let first_attachment = self.presenter.detach(first);
        let wrong = self.presenter.attached(second);
        assert_eq!(retiring.acknowledge_detached(first, wrong), Err(DetachmentError::WrongSurface));
        assert_eq!(retiring.acknowledge_detached(first, first_attachment), Ok(CloseState::Pending));
        assert!(retiring.acknowledge_detached(first, first_attachment).is_err());
        assert!(retiring.reclaim(second).is_err());
        retiring = blocked(retiring, RetirementBlocker::GraphicsPending);
        let second_attachment = self.presenter.detach(second);
        assert_eq!(retiring.acknowledge_detached(second, second_attachment), Ok(CloseState::Released));
        assert!(retiring.acknowledge_detached(second, second_attachment).is_err());
        assert_eq!(retiring.drain_state(), DrainState::Drained);
        assert!(retiring.reclaim(first).is_ok());
        assert!(retiring.reclaim(second).is_ok());
        assert!(retiring.reclaim(first).is_err());
        println!("mounted retirement: {first:?} then {second:?}, partial/stale/wrong surface/duplicate refused; actual aggregate Released");
        retiring
    }
}

pub(super) fn blocked<'s, 'a, 'w, 'm, 't, I: SectorIo>(
    retiring: Retiring<'s, 'a, 'w, 'm, 't, I>, reason: RetirementBlocker,
) -> Retiring<'s, 'a, 'w, 'm, 't, I> {
    match retiring.try_finish() {
        Err((same, actual)) => { assert_eq!(actual, reason); same }
        Ok(_) => panic!("incomplete mounted retirement returned storage"),
    }
}
