use super::*;
use ordinary_application::RenderSession;
use ordinary_render::{BoundOutput, Invalidation, JoinError, MenuIdentity, MenuProjection, MenuRow, OrdinaryRenderer, RenderError, RowContent, ViewSource};
use ordinary_render::picker_labels::{Column, ImageSizePickerView, LabelError, LabelTable};
use menu_engine::tree::{Label, StringId};
use render_commands::{Alpha, Colour, DrawCommand, DrawList, FontId, PaletteIndex, PanelPoint, PanelRect, SurfaceId, TextRef,
    context::{ContextError, DrawBackend, GraphicsContext, OutputMode, OutputPresented, RenderOutputError, SurfaceFrame},
    producer::{MenuLayout, MenuStyle, ProducerError, ResourceContent, RowState as DrawRowState, RowView, SemanticPrerequisite},
    publisher::{CloseState, ContextId, DrainState, Publisher, SubmissionError}, raster::RgbRaster};
use std::num::NonZeroU16;
use render_commands::PANEL_BYTES;

#[path = "../../render_commands/src/test_buffers.rs"]
mod test_buffers;
use test_buffers::StaticBuffers;

fn colour(index: u32) -> Colour { Colour { palette: PaletteIndex(index), alpha: Alpha(255) } }
const EMPTY_ROW: RowView<'static> = RowView { label: ResourceContent::Unavailable(SemanticPrerequisite::MenuData), value: None, state: DrawRowState::Hidden };
const LABELS: [&str; 9] = ["L 3:2", "L 16:9", "L 1:1", "M 3:2", "M 16:9", "M 1:1", "S 3:2", "S 16:9", "S 1:1"];
const SECONDARY: [DrawCommand<'static>; 1] = [DrawCommand::ResetClip];

#[derive(Default)]
struct Catalog { missing: bool, observations: Vec<(MenuIdentity, MenuRow)> }
impl ViewSource<'static, Services<'_, '_>> for Catalog {
    type Error = (MenuClass, RowToken);
    fn menu_layout(&mut self, _: &ordinary_application::RenderTarget<'_, Services<'_, '_>>, menu: MenuIdentity) -> Result<(MenuLayout, MenuStyle), Self::Error> {
        assert_eq!(menu.class, CLASS);
        Ok((MenuLayout { bounds: PanelRect::new(PanelPoint::new(10, 20).unwrap(), 300, 140).unwrap(),
            row_height: NonZeroU16::new(20).unwrap(), label_inset: 4, value_inset: 160 },
            MenuStyle { font: FontId(4), background: colour(1), normal: colour(2), selected: colour(3), disabled: colour(4), selection_background: colour(5) }))
    }
    fn row_content(&mut self, _: &ordinary_application::RenderTarget<'_, Services<'_, '_>>, menu: MenuIdentity, row: MenuRow) -> Result<RowContent<'static>, Self::Error> {
        self.observations.push((menu, row));
        let index = TOKENS.iter().position(|&token| token == row.token.get()).ok_or((menu.class, row.token))?;
        Ok(RowContent { label: if self.missing { ResourceContent::Unavailable(SemanticPrerequisite::MenuData) }
            else { ResourceContent::Text(TextRef::Inline(LABELS[index])) }, value: None })
    }
    fn secondary(&mut self, _: &ordinary_application::RenderTarget<'_, Services<'_, '_>>, surface: SurfaceId) -> Result<DrawList<'static>, Self::Error> {
        assert_eq!(surface, SurfaceId::Stage3);
        Ok(DrawList::new(surface, &SECONDARY))
    }
}

#[derive(Default)]
struct Draw { selected: Vec<&'static str>, calls: Vec<SurfaceFrame>, fail: bool }
impl DrawBackend for Draw {
    type Error = ();
    fn draw(&mut self, member: SurfaceFrame, list: DrawList<'_>, pixels: &mut [u8]) -> Result<(), ()> {
        self.calls.push(member);
        assert_eq!(list.surface(), member.surface);
        if self.fail { return Err(()); }
        if member.surface == SurfaceId::Osd {
            let selected = list.commands().iter().find_map(|command| match command {
                DrawCommand::Text { text: TextRef::Inline(label), colour: ink, .. } if *ink == colour(3) => Some(*label),
                _ => None,
            }).expect("selected row drawn");
            let index = LABELS.iter().position(|label| *label == selected).unwrap();
            self.selected.push(LABELS[index]);
            pixels.fill((index + 1) as u8);
        } else {
            assert_eq!(list.commands(), SECONDARY);
            pixels.fill(0x7f);
        }
        Ok(())
    }
}

fn context(identity: u64, index: usize) -> GraphicsContext {
    static PANEL: [StaticBuffers; 8] = [const { StaticBuffers::new(0) }; 8];
    static WIDE: [StaticBuffers<{960 * 544 * 4}>; 8] = [const { StaticBuffers::new(0) }; 8];
    let mut context = GraphicsContext::new();
    for (surface, id, buffers) in [(SurfaceId::Osd, identity, PANEL[index].take()),
        (SurfaceId::Stage3, identity + 1, WIDE[index].take())] {
        let [first, second] = buffers;
        assert!(context.install(Publisher::new(ContextId::new(id).unwrap(), surface, first, second).unwrap()).is_ok());
    }
    context
}
fn render<Q: ApplicationTransport>(renderer: &mut OrdinaryRenderer, app: &mut OrdinaryApplication<'_, Q, Services<'_, '_>>, mode: OutputMode,
    catalog: &mut Catalog, draw: &mut Draw) -> Result<BoundOutput, RenderError<(MenuClass, RowToken), ()>> {
    renderer.render(app, mode, catalog, &mut [EMPTY_ROW; 9], &mut [DrawCommand::ResetClip; 32], draw)
}
fn submitted<Q: ApplicationTransport>(renderer: &mut OrdinaryRenderer, app: &OrdinaryApplication<'_, Q, Services<'_, '_>>, member: SurfaceFrame, byte: u8) {
    assert_eq!(renderer.submit_member(app, member, |actual, pixels| {
        assert_eq!(actual, member);
        assert_eq!(pixels.len(), member.surface.byte_len());
        assert!(pixels.iter().all(|&pixel| pixel == byte));
        Ok::<_, SubmissionError<()>>(())
    }), Ok(Ok(())));
}

#[test]
fn real_open_picker_moves_drawn_selection_and_dual_output_waits_for_each_latch() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    let mut renderer = OrdinaryRenderer::new(context(100, 0));
    let mut catalog = Catalog::default();
    let mut draw = Draw::default();
    let initial = render(&mut renderer, &mut app, OutputMode::PanelAndWide, &mut catalog, &mut draw).unwrap();
    assert_eq!(Some(initial.request()), app.render_request());
    assert_eq!(draw.selected, [LABELS[0]]);
    assert_eq!(catalog.observations.iter().map(|(_, row)| row.token.get()).collect::<Vec<_>>(), TOKENS[..7]);
    let pair = catalog.observations[0].0.opening.unwrap();
    assert_eq!((pair.size.get(), pair.aspect.get()), (0, 1));
    let [Some(panel), Some(wide)] = initial.batch().frames() else { panic!("missing dual frames"); };
    assert_eq!(renderer.require_raster(OutputMode::Panel), Err(ContextError::Busy));
    assert_eq!(renderer.submit_raster_member::<()>(initial.batch(), panel, |_, _| panic!("menu submitted as raster")), Err(JoinError::WrongKind));
    assert_eq!(renderer.acknowledge_raster_member(initial.batch(), panel), Err(JoinError::WrongKind));
    assert_eq!(renderer.cancel_raster(initial.batch()), Err(JoinError::WrongKind));
    let mut competitor = OrdinaryRenderer::new(context(600, 5));
    let mut competitor_catalog = Catalog::default();
    let mut competitor_draw = Draw::default();
    assert_eq!(render(&mut competitor, &mut app, OutputMode::Panel, &mut competitor_catalog, &mut competitor_draw), Err(RenderError::AlreadyClaimed));
    assert!(competitor_draw.calls.is_empty());
    let request = initial.request();
    assert!(!app.acknowledge_render(RendererAcknowledgement { owner: request.owner, epoch: request.epoch, id: request.id }));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert!(renderer.acknowledge(&mut app, panel).is_err(), "draw alone cannot acknowledge");
    submitted(&mut renderer, &app, panel, 1);
    submitted(&mut renderer, &app, wide, 0x7f);
    let mut foreign_banks = [0xa5; BANK_WINDOW];
    let mut foreign_previous = [0x5a; PREVIOUS_WINDOW];
    let mut foreign_storage = boot(&mut foreign_banks, &mut foreign_previous, seed());
    let mut foreign_history = [[0x5a; 76]; 64];
    let mut foreign_count = BufferedCount(0);
    let foreign_inputs = TransportInputs::default();
    let mut foreign_ports = Ports::new();
    let mut foreign_app = initialized(&mut foreign_history, &mut foreign_count, &foreign_inputs, &mut foreign_storage,
        UiRouting::Other, gate(0, 0), &mut foreign_ports);
    foreign_app.install_default();
    assert_eq!(renderer.acknowledge(&mut foreign_app, panel), Err(JoinError::ForeignOwner));
    assert_eq!(foreign_app.ready(), None);
    let mut foreign_context = context(200, 1);
    let foreign = foreign_context.begin_output(OutputMode::Panel).unwrap().frames()[0].unwrap();
    assert_eq!(renderer.acknowledge(&mut app, foreign), Err(JoinError::UnknownMember));
    assert_eq!(renderer.acknowledge(&mut app, SurfaceFrame { surface: wide.surface, frame: panel.frame }), Err(JoinError::UnknownMember));
    assert_eq!(renderer.acknowledge(&mut app, wide), Ok(None));
    assert_eq!(app.ready(), None);
    assert!(renderer.acknowledge(&mut app, wide).is_err());
    let receipt = renderer.acknowledge(&mut app, panel).unwrap().unwrap();
    assert_eq!((receipt.owner, receipt.epoch, receipt.id), (initial.request().owner, initial.request().epoch, initial.request().id));
    assert_eq!(app.ready(), Some(receipt.epoch));
    assert_eq!(renderer.acknowledge(&mut app, panel), Err(JoinError::NoPending));
    posted(&mut app, publication(0x42, 0xa1));
    let changed = pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
    catalog.observations.clear();
    let follow = render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw).unwrap();
    assert_eq!(follow.request(), changed);
    assert_eq!(draw.selected, [LABELS[0], LABELS[1]]);
    assert_eq!(catalog.observations[0].0.opening, Some(pair));
    let member = follow.batch().frames()[0].unwrap();
    assert_eq!(renderer.acknowledge(&mut app, panel), Err(JoinError::UnknownMember));
    submitted(&mut renderer, &app, member, 2);
    assert_eq!(renderer.acknowledge(&mut app, member).unwrap().unwrap().epoch, changed.epoch);
    posted(&mut app, publication(0x82, 0xb1));
    let newer = pumped(app.step(&mut ports), accepted(0x82, 2, 0x80, None));
    let mixed = render(&mut competitor, &mut app, OutputMode::PanelAndWide, &mut competitor_catalog, &mut competitor_draw).unwrap();
    assert_eq!(mixed.request(), newer);
    let [Some(panel), Some(wide)] = mixed.batch().frames() else { panic!("missing mixed frames"); };
    submitted(&mut competitor, &app, panel, 2);
    assert_eq!(competitor.submit_member(&app, wide, |_, _| Err(SubmissionError::Rejected(3))), Ok(Err(SubmissionError::Rejected(3))));
    assert_eq!(competitor.acknowledge(&mut app, panel), Err(JoinError::Invalidated(Invalidation::SubmissionRejected)));
    assert!(competitor.cancel(&mut app).is_err());
    assert_eq!(render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw), Err(RenderError::AlreadyClaimed));
    assert_eq!(competitor.close(), CloseState::Pending);
    assert_eq!(competitor.acknowledge_detached(panel.surface, panel.frame.context()), Ok(CloseState::Released));
    assert!(competitor.release(wide.surface).is_ok());
    assert_eq!(app.ready(), None);
    foreign_context.close();
}

#[test]
fn ordinary_bridge_never_rebinds_late_or_held_batch_and_refuses_missing_view() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    let mut renderer = OrdinaryRenderer::new(context(300, 2));
    let mut catalog = Catalog { missing: true, ..Catalog::default() };
    let mut draw = Draw::default();
    assert_eq!(render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw), Err(RenderError::Compose(ProducerError::MissingSemantic(SemanticPrerequisite::MenuData))));
    assert!(draw.calls.is_empty());
    assert_eq!(renderer.pending(), None);
    catalog.missing = false;
    draw.fail = true;
    assert!(matches!(render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw), Err(RenderError::Graphics(_))));
    assert_eq!(renderer.pending(), None);
    draw.fail = false;
    let initial = render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw).unwrap();
    let frame = initial.batch().frames()[0].unwrap();
    submitted(&mut renderer, &app, frame, 1);
    posted(&mut app, publication(0x42, 0x51));
    let changed = pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
    assert_eq!(render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw), Err(RenderError::Busy));
    assert_eq!(renderer.pending(), Some(initial));
    assert_eq!(renderer.acknowledge(&mut app, frame), Err(JoinError::Invalidated(Invalidation::RequestChanged)));
    assert_eq!(renderer.pending(), None);
    assert_eq!(app.ready(), None);
    let follow = render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw).unwrap();
    assert_eq!(follow.request(), changed);
    let frame = follow.batch().frames()[0].unwrap();
    submitted(&mut renderer, &app, frame, 2);
    ports.held = true;
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: true });
    assert_eq!(renderer.acknowledge(&mut app, frame), Err(JoinError::Invalidated(Invalidation::RequestChanged)));
    assert_eq!(render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw), Err(RenderError::NoEligibleRequest));
}

#[test]
fn explicit_raster_uses_the_same_renderer_but_never_completes_a_menu_request() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    let request = app.render_request().unwrap();
    let mut renderer = OrdinaryRenderer::new(context(700, 6));
    let mut other = context(800, 7);
    let foreign = other.begin_output(OutputMode::Panel).unwrap();
    let mode = OutputMode::PanelAndWide;
    let rgb = RgbRaster::new(1, 1, &[37, 83, 101]).unwrap();
    assert_eq!(renderer.require_raster(OutputMode::Hd720), Err(ContextError::MissingSurface));
    assert_eq!(renderer.require_raster(mode), Ok(()));
    let refused = renderer.render_raster(OutputMode::Panel, rgb).unwrap();
    let old = refused.frames()[0].unwrap();
    assert_eq!(renderer.submit_raster_member(refused, old, |_, _| Err(SubmissionError::Rejected(3))), Ok(Err(SubmissionError::Rejected(3))));
    assert_eq!(renderer.submit_raster_member::<()>(refused, old, |_, _| panic!("replayed refusal")), Err(JoinError::Invalidated(Invalidation::SubmissionRejected)));
    renderer.cancel_raster(refused).unwrap();

    let batch = renderer.render_raster(mode, rgb).unwrap();
    let [Some(panel), Some(wide)] = batch.frames() else { panic!("missing dual raster frames"); };
    assert_eq!(renderer.require_raster(mode), Err(ContextError::Busy));
    assert_eq!(renderer.render_raster(mode, rgb), Err(RenderOutputError::Context(ContextError::Busy)));
    assert_eq!(render(&mut renderer, &mut app, mode, &mut Catalog::default(), &mut Draw::default()), Err(RenderError::Busy));
    assert_eq!(renderer.submit_member::<_, ()>(&app, panel, |_, _| panic!("raster submitted as menu")), Err(JoinError::WrongKind));
    assert_eq!(renderer.cancel(&mut app), Err(JoinError::WrongKind));
    assert_eq!(renderer.cancel_raster(refused), Err(JoinError::BatchMismatch));
    assert_eq!(renderer.submit_raster_member::<()>(foreign, panel, |_, _| panic!("foreign batch submitted")), Err(JoinError::BatchMismatch));
    assert_eq!(renderer.submit_raster_member::<()>(batch, old, |_, _| panic!("stale member submitted")), Err(JoinError::UnknownMember));
    for member in [panel, wide] {
        renderer.submit_raster_member(batch, member, |actual, pixels| {
            let (w,h) = actual.surface.dimensions();
            let center = 4 * ((h / 2) * w + w / 2);
            assert_eq!((actual, pixels.len()), (member, w * h * 4));
            assert_eq!(&pixels[center..center+4], &[37,83,101,255]);
            assert_eq!(&pixels[..4], &[0,0,0,255]);
            Ok::<_, SubmissionError<()>>(())
        }).unwrap().unwrap();
    }
    assert_eq!(renderer.acknowledge(&mut app, panel), Err(JoinError::WrongKind));
    assert_eq!(renderer.acknowledge_raster_member(foreign, panel), Err(JoinError::BatchMismatch));
    assert_eq!(renderer.acknowledge_raster_member(batch, foreign.frames()[0].unwrap()), Err(JoinError::UnknownMember));
    assert_eq!(renderer.acknowledge_raster_member(batch, wide), Ok(None));
    assert!(renderer.acknowledge_raster_member(batch, wide).is_err());
    assert_eq!(renderer.acknowledge_raster_member(batch, panel), Ok(Some(OutputPresented { batch })));
    assert_eq!(renderer.acknowledge_raster_member(batch, panel), Err(JoinError::NoPending));
    assert_eq!((app.ready(), app.render_request()), (None, Some(request)));
    let menu = render(&mut renderer, &mut app, OutputMode::Panel, &mut Catalog::default(), &mut Draw::default()).unwrap();
    assert_eq!(menu.request(), request);
    renderer.cancel(&mut app).unwrap();

    let uncertain = renderer.render_raster(mode, rgb).unwrap();
    let [Some(next_panel), Some(next_wide)] = uncertain.frames() else { panic!("missing dual raster frames"); };
    renderer.submit_raster_member(uncertain, next_panel, |_, _| Ok::<_,SubmissionError<()>>(())).unwrap().unwrap();
    assert_eq!(renderer.submit_raster_member(uncertain, next_wide, |_, _| Err(SubmissionError::Uncertain(7))), Ok(Err(SubmissionError::Uncertain(7))));
    assert!(renderer.cancel_raster(uncertain).is_err());
    for member in [next_wide, next_panel] {
        assert_eq!(renderer.acknowledge_raster_member(uncertain, member), Err(JoinError::Invalidated(Invalidation::SubmissionUncertain)));
    }
    assert_eq!(renderer.drain_state(), DrainState::Drained);
    assert_eq!(renderer.acknowledge_raster_member(uncertain, next_panel), Err(JoinError::NoPending));
    assert_eq!(renderer.close(), CloseState::Pending);
    assert_eq!(renderer.require_raster(mode), Err(ContextError::Closed));
    assert!(renderer.acknowledge_detached_member(panel).is_err());
    assert!(renderer.release(next_panel.surface).is_err());
    assert_eq!(renderer.acknowledge_detached_member(next_panel), Ok(CloseState::Pending));
    assert_eq!(renderer.acknowledge_detached_member(next_wide), Ok(CloseState::Released));
    assert_eq!((app.ready(),app.render_request()), (None,Some(request)));
}

#[test]
fn determinate_refusal_cancels_and_uncertain_submission_never_qualifies_readiness() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    let mut renderer = OrdinaryRenderer::new(context(400, 3));
    let mut catalog = Catalog::default();
    let mut draw = Draw::default();
    let batch = render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw).unwrap();
    let frame = batch.batch().frames()[0].unwrap();
    assert_eq!(renderer.submit_member(&app, frame, |_, _| Err(SubmissionError::Rejected(9))), Ok(Err(SubmissionError::Rejected(9))));
    assert!(renderer.acknowledge(&mut app, frame).is_err());
    assert_eq!(renderer.submit_member::<_, ()>(&app, frame, |_, _| panic!("refused replay")), Err(JoinError::Invalidated(Invalidation::SubmissionRejected)));
    renderer.cancel(&mut app).unwrap();
    let batch = render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw).unwrap();
    let frame = batch.batch().frames()[0].unwrap();
    assert_eq!(renderer.submit_member(&app, frame, |_, _| Err(SubmissionError::Uncertain(7))), Ok(Err(SubmissionError::Uncertain(7))));
    assert!(renderer.cancel(&mut app).is_err());
    assert_eq!(renderer.acknowledge(&mut app, frame), Err(JoinError::Invalidated(Invalidation::SubmissionUncertain)));
    assert_eq!(renderer.pending(), None);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
    assert_eq!(render(&mut renderer, &mut app, OutputMode::Panel, &mut catalog, &mut draw), Err(RenderError::AlreadyClaimed));
    let request = batch.request();
    assert!(!app.acknowledge_render(RendererAcknowledgement { owner: request.owner, epoch: request.epoch, id: request.id }));
    posted(&mut app, publication(0x82, 0xd4));
    let next = pumped(app.step(&mut ports), accepted(0x82, 2, 0x80, None));
    let batch = render(&mut renderer, &mut app, OutputMode::PanelAndWide, &mut catalog, &mut draw).unwrap();
    assert_eq!(batch.request(), next);
    let [Some(panel), Some(wide)] = batch.batch().frames() else { panic!("missing dual output"); };
    submitted(&mut renderer, &app, panel, 1);
    submitted(&mut renderer, &app, wide, 0x7f);
    posted(&mut app, publication(0x42, 0xe5));
    assert_eq!(renderer.acknowledge(&mut app, panel), Err(JoinError::Invalidated(Invalidation::RequestChanged)));
    assert_eq!(renderer.close(), CloseState::Pending);
    assert_eq!(renderer.acknowledge(&mut app, wide), Err(JoinError::NoPending));
    assert!(renderer.acknowledge_detached(panel.surface, wide.frame.context()).is_err());
    assert_eq!(renderer.acknowledge_detached(panel.surface, panel.frame.context()), Ok(CloseState::Pending));
    assert_eq!(renderer.close_state(), CloseState::Pending);
    assert!(renderer.release(wide.surface).is_err());
    assert_eq!(renderer.acknowledge_detached(wide.surface, wide.frame.context()), Ok(CloseState::Released));
    assert_eq!(renderer.close_state(), CloseState::Released);
    assert_eq!(app.ready(), None);
    assert!(renderer.release(panel.surface).is_ok());
    assert!(renderer.release(wide.surface).is_ok());
}

// Synthetic catalog IDs deliberately unrelated to token, ordinal and language.
const fn label(main: u32) -> Label {
    Label { list_icon: StringId::new(main), preview_icon: StringId::new(0x100 + main),
        help: StringId::new(0x200 + main), name: StringId::new(0x300 + main) }
}
static MAIN: [Label; 9] = [label(31), label(58), label(22), label(19), label(103), label(84), label(13), label(97), label(44)];
static OTHER: [Label; 9] = [label(68); 9];

struct CatalogCommands<'a, B> { seen: Vec<(u32, Colour)>, painter: &'a mut B }
impl<B: DrawBackend> DrawBackend for CatalogCommands<'_, B> {
    type Error = B::Error;
    fn draw(&mut self, member: SurfaceFrame, list: DrawList<'_>, pixels: &mut [u8]) -> Result<(), Self::Error> {
        for command in list.commands() {
            if let DrawCommand::Text { text, colour, .. } = command {
                let TextRef::Catalog(id) = text else { panic!("picker substituted non-catalog text: {text:?}"); };
                self.seen.push((id.value(), *colour));
            }
        }
        self.painter.draw(member, list, pixels)
    }
}

#[test]
fn queried_hidden_disabled_and_variant_rows_keep_actual_visible_scroll() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut services = Services::new(&mut storage);
    static OVERRIDES: [(RowToken, RowState); 3] = [(RowToken::new(2), RowState::HIDDEN), (RowToken::new(3), RowState::DISABLED),
        (RowToken::new(5), RowState::VARIANT)];
    services.row_overrides = &OVERRIDES;
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    for _ in 0..6 {
        key(&mut services, &mut state, &mut visit, PickerAction::Down);
        release(&mut services);
    }
    assert_eq!(highlight(&state), 11);
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = OrdinaryApplication::from_initialized(EarlyApplicationBuffer { slots: &mut history, count: &mut count },
        ApplicationDispatcher { callback: InstalledCallback::Default, routing: UiRouting::Other, first_request_task: TaskId(0), gate: gate(0, 0) },
        Transport::new(&inputs), services, &TREE, &TABLES, PICKER_NODE, state, visit, &mut ports);
    app.install_default();
    let target = app.render_target().unwrap();
    let menu = MenuProjection::from_target(&target).unwrap();
    let identity = menu.identity();
    assert_eq!((identity.rows, identity.visible, identity.cursor.get(), identity.scroll_ordinal, identity.scroll_start.get()), (9, 8, 8, 1, 2));
    let hidden = menu.row(menu_engine::frame::RowIndex::new(1)).unwrap();
    assert_eq!((hidden.state, hidden.availability, hidden.child), (DrawRowState::Hidden, RowState::HIDDEN, RowChild::Leaf));
    let disabled = menu.row(menu_engine::frame::RowIndex::new(2)).unwrap();
    assert_eq!(disabled.state, DrawRowState::Disabled);
    let variant = menu.row(menu_engine::frame::RowIndex::new(3)).unwrap();
    assert_eq!((variant.state, variant.availability), (DrawRowState::Enabled, RowState::VARIANT));
    let labels = LabelTable { tree: TREE.identity, by_node: &[None, Some(&MAIN), Some(&OTHER)] };
    let other = NodeRef::new(2);
    let raw = menu_engine::frame::RowIndex::new(8);
    let last = PICKER_ROWS[8];
    let current = labels.bind(&TREE, PICKER).unwrap();
    assert_eq!([Column::PreviewIcon, Column::ListIcon, Column::Help, Column::Name].map(|c| current.field(raw,last,c).unwrap().get()),
        [0x12c,44,0x22c,0x32c]);
    assert_eq!(current.field(raw,PICKER_ROWS[7],Column::ListIcon), Err(LabelError::WrongRow));
    assert_eq!(current.field(raw,Row { child: RowChild::Node(PAGE), ..last },Column::ListIcon), Err(LabelError::WrongRow));
    assert!(matches!(LabelTable { tree: TreeIdentity([19;32]), ..labels }.bind(&TREE,PICKER), Err(LabelError::WrongTree)));
    assert!(matches!(labels.bind(&TREE,PAGE), Err(LabelError::MissingLabels)));
    assert!(matches!(LabelTable { by_node: &[None,Some(&MAIN[..8]),Some(&OTHER)], ..labels }.bind(&TREE,PICKER), Err(LabelError::CountMismatch)));
    let alternate = labels.bind(&TREE,other).unwrap();
    assert_eq!(alternate.field(raw,last,Column::ListIcon).unwrap().get(),68);
    let (layout,style) = Catalog::default().menu_layout(&target,identity).unwrap();
    let mut wrong = ImageSizePickerView::new(alternate,layout,style);
    assert_eq!(wrong.menu_layout(&target,identity), Err(LabelError::WrongVisit));
    for id in [0,0x83c,0xff000123] {
        let mut entries = MAIN;
        entries[8].list_icon = StringId::new(id);
        let unavailable = LabelTable { by_node: &[None,Some(&entries),Some(&OTHER)], ..labels };
        let mut view = ImageSizePickerView::new(unavailable.bind(&TREE,PICKER).unwrap(),layout,style);
        assert_eq!(view.row_content(&target,identity,menu.row(raw).unwrap()),Err(LabelError::NotCatalogText(StringId::new(id))));
    }
    let mut view = ImageSizePickerView::new(current,layout,style);
    let mut renderer = OrdinaryRenderer::new(context(500, 4));
    use render_commands::{font_core::{CoverageEncoding, FontAsset, FontConfig, FontEngine, FontSize, FontWorkspace, PixelExtent, WritingMode},
        ordinary_menu_draw::OrdinaryMenuDraw, resources::{CatalogSet, DataAddress, DataRegion, LanguageCatalog, LanguageId, ResourceMemory, TextVariant}};
    const FONT: &[u8] = b"STARTFONT 2.1\r\nFONT synthetic-picker\r\nSIZE 2 75 75\r\nFONTBOUNDINGBOX 2 2 0 0\r\nCHARS 2\r\nSTARTCHAR A\r\nENCODING 65\r\nSWIDTH 500 0\r\nDWIDTH 2 0\r\nBBX 2 2 0 0\r\nBITMAP\r\n80\r\n40\r\nENDCHAR\r\nSTARTCHAR B\r\nENCODING 66\r\nSWIDTH 500 0\r\nDWIDTH 2 0\r\nBBX 2 2 0 0\r\nBITMAP\r\n40\r\n80\r\nENDCHAR\r\nENDFONT\r\n";
    const PALETTE: [[u8;3];6] = [[0,0,0], [10,20,30], [201,0,0], [0,202,0], [0,0,203], [40,50,60]];
    let mut bytes = [0u8;2048];
    for (index, (id, glyph)) in [(22, b'A'), (19, b'B'), (103, b'A'), (84, b'B'), (13, b'A'), (97, b'B'), (44, b'A')].into_iter().enumerate() {
        let metrics = 0x400 + index * 12;
        let text = 0x500 + index * 4;
        bytes[id * 8 + 2] = 1;
        bytes[id * 8 + 4..id * 8 + 8].copy_from_slice(&(0x1000 + metrics as u32).to_le_bytes());
        bytes[metrics..metrics+4].copy_from_slice(&(0x1000 + text as u32).to_le_bytes());
        bytes[text] = glyph;
    }
    let regions = [DataRegion { base: DataAddress(0x1000), bytes: &bytes }];
    let languages = [LanguageCatalog { language: LanguageId::new(1), records: DataAddress(0x1000) }];
    let catalog = CatalogSet { memory: ResourceMemory::new(&regions).unwrap(), catalogs: &languages };
    let mut glyph_storage = [0u8; 2];
    let mut font = FontEngine::new(FontAsset::parse(FONT).unwrap(), FontConfig {
        size: FontSize { width: PixelExtent::new(2), height: PixelExtent::new(2) },
        coverage: CoverageEncoding::PackedMsb1, writing: WritingMode::Horizontal,
    }, FontWorkspace::bitmap(&mut glyph_storage)).unwrap();
    let mut text_storage = [0u8; 8];
    let mut painter = OrdinaryMenuDraw::new(&catalog, LanguageId::new(1), TextVariant(0), FontId(4), &mut font, 2, &PALETTE, &mut text_storage);
    let mut draw = CatalogCommands { seen: Vec::new(), painter: &mut painter };
    let output = renderer.render(&mut app,OutputMode::Panel,&mut view,&mut [EMPTY_ROW;9],&mut [DrawCommand::ResetClip;32],&mut draw).unwrap();
    assert_eq!(draw.seen, [(22,colour(4)), (19,colour(2)), (103,colour(2)), (84,colour(2)), (13,colour(2)), (97,colour(2)), (44,colour(3))]);
    let frame = output.batch().frames()[0].unwrap();
    assert_eq!(renderer.submit_member(&app,frame,|actual,pixels| {
        assert_eq!(actual,frame);
        for (i,pixel) in pixels.chunks_exact(4).enumerate() {
            let xy = (i%720,i/720);
            let expected = if [(14,20),(15,21)].contains(&xy) { [0,0,203,255] }
                else if [(15,40),(14,41),(14,60),(15,61),(15,80),(14,81),(14,100),(15,101),(15,120),(14,121)].contains(&xy) { [201,0,0,255] }
                else if [(14,140),(15,141)].contains(&xy) { [0,202,0,255] }
                else if (10..310).contains(&xy.0) && (140..160).contains(&xy.1) { [40,50,60,255] }
                else { [10,20,30,255] };
            assert_eq!(pixel,expected,"pixel {xy:?}");
        }
        Ok::<_,SubmissionError<()>>(())
    }), Ok(Ok(())));
    assert_eq!(renderer.acknowledge(&mut app, frame).unwrap().unwrap().epoch, output.request().epoch);
}
