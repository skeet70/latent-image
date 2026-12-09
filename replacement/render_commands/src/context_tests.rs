use super::context::{ContextError, DrawBackend, GraphicsContext, OutputMode, OutputPlan, RenderOutputError, SurfaceFrame};
use super::publisher::{BufferState, CloseState, ContextId, DrainState, Publisher, SubmissionError};
use super::raster::{RasterError, RgbRaster};
use super::test_buffers::StaticBuffers;
use super::{Alpha, Colour, DrawCommand, DrawList, FontId, PaletteIndex, PanelPoint, PanelRect, RowIndex, SurfaceId, TextRef};
use super::producer::{CommandBuffer, MenuLayout, MenuStyle, MenuView, ResourceContent, RowState, RowView};

fn publisher(surface: SurfaceId, identity: u64, buffers: [&'static mut [u8]; 2]) -> Publisher {
    let [first, second] = buffers;
    Publisher::new(ContextId::new(identity).unwrap(), surface, first, second).unwrap()
}

#[test]
fn all_twelve_buffers_close_without_egl_and_dual_output_requires_both_surfaces() {
    static S0: StaticBuffers = StaticBuffers::new(0);
    static S1: StaticBuffers = StaticBuffers::new(0);
    static S2: StaticBuffers<{ 360 * 240 * 4 }> = StaticBuffers::new(0);
    static S3: StaticBuffers<{ 960 * 544 * 4 }> = StaticBuffers::new(0);
    static S4: StaticBuffers<{ 1280 * 720 * 4 }> = StaticBuffers::new(0);
    static S5: StaticBuffers<{ 640 * 480 * 4 }> = StaticBuffers::new(0);
    let mut context = GraphicsContext::new();
    assert!(context.install(publisher(SurfaceId::Osd, 1, S0.take())).is_ok());
    assert_eq!(context.require_output(OutputMode::from_stock(8)), Err(ContextError::MissingSurface));
    assert!(context.install(publisher(SurfaceId::Stage1, 2, S1.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage2, 3, S2.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage3, 4, S3.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage4, 5, S4.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage5, 6, S5.take())).is_ok());
    assert_eq!(context.require_output(OutputMode::from_stock(8)), Ok(OutputPlan { first: SurfaceId::Osd, second: Some(SurfaceId::Stage3) }));
    assert_eq!(context.require_output(OutputMode::from_stock(10)), Ok(OutputPlan { first: SurfaceId::Osd, second: Some(SurfaceId::Stage5) }));
    assert_eq!(context.require_output(OutputMode::from_stock(6)), Ok(OutputPlan { first: SurfaceId::Stage4, second: None }));
    assert_eq!(context.close(), CloseState::Released);
    assert_eq!(context.drain_state(), DrainState::Drained);
    assert_eq!(context.require_output(OutputMode::Panel), Err(ContextError::Closed));
    for surface in [SurfaceId::Osd, SurfaceId::Stage1, SurfaceId::Stage2, SurfaceId::Stage3, SurfaceId::Stage4, SurfaceId::Stage5] {
        let [first, second] = context.release(surface).unwrap();
        assert_eq!(first.len(), surface.byte_len());
        assert_eq!(second.len(), surface.byte_len());
    }
}

#[test]
fn context_close_keeps_uncertain_transport_until_corresponding_detach() {
    static BUFFERS: StaticBuffers = StaticBuffers::new(0);
    let mut context = GraphicsContext::new();
    assert!(context.install(publisher(SurfaceId::Osd, 7, BUFFERS.take())).is_ok());
    let batch = context.begin_output(OutputMode::Panel).unwrap();
    let frame = batch.frames()[0].unwrap();
    context.publish_output(batch).unwrap();
    assert_eq!(context.submit_member(batch, frame, |_, _| Err(SubmissionError::Uncertain(17))), Ok(Err(SubmissionError::Uncertain(17))));
    assert_eq!(context.close(), CloseState::Pending);
    assert!(context.release(SurfaceId::Osd).is_err());
    assert_eq!(context.close_state(), CloseState::Pending);
    assert!(context.acknowledge_detached(SurfaceId::Osd, ContextId::new(6).unwrap()).is_err());
    assert_eq!(context.acknowledge_detached(SurfaceId::Osd, ContextId::new(7).unwrap()), Ok(CloseState::Released));
    assert_eq!(context.close_state(), CloseState::Released);
    assert!(context.release(SurfaceId::Osd).is_ok());
}

#[test]
fn dual_output_waits_for_both_actual_acknowledgments_and_repeats_after_completion() {
    static PANEL: StaticBuffers = StaticBuffers::new(0);
    static WIDE: StaticBuffers<{ 960 * 544 * 4 }> = StaticBuffers::new(0);
    let mut context = GraphicsContext::new();
    assert!(context.install(publisher(SurfaceId::Osd, 8, PANEL.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage3, 9, WIDE.take())).is_ok());
    let batch = context.begin_output(OutputMode::PanelAndWide).unwrap();
    let [Some(first), Some(second)] = batch.frames() else { panic!("dual output omitted a surface") };
    assert_eq!(context.begin_output(OutputMode::PanelAndWide), Err(ContextError::Busy));
    context.publish_output(batch).unwrap();
    for frame in [first, second] {
        context.submit_member(batch, frame, |_, _| Ok::<_, SubmissionError<()>> (())).unwrap().unwrap();
    }
    assert_eq!(context.take_output_presented(), None);
    context.acknowledge(second.surface, second.frame).unwrap();
    assert_eq!(context.take_output_presented(), None);
    assert!(context.acknowledge(first.surface, second.frame).is_err());
    context.acknowledge(first.surface, first.frame).unwrap();
    assert_eq!(context.take_output_presented().unwrap().batch, batch);
    assert_eq!(context.take_output_presented(), None);
    let next = context.begin_output(OutputMode::PanelAndWide).unwrap();
    context.cancel_output(next).unwrap();
    assert_eq!(context.take_output_presented(), None);
    assert!(context.begin_output(OutputMode::PanelAndWide).is_ok());
}

#[test]
fn only_fresh_publishers_and_exact_live_batch_members_are_admitted() {
    static PANEL: StaticBuffers = StaticBuffers::new(0);
    static STANDARD: StaticBuffers<{ 640 * 480 * 4 }> = StaticBuffers::new(0);
    let mut context = GraphicsContext::new();
    assert!(context.install(publisher(SurfaceId::Osd, 10, PANEL.take())).is_ok());
    let mut used = publisher(SurfaceId::Stage5, 11, STANDARD.take());
    let old = used.begin().unwrap();
    used.cancel(old).unwrap();
    let (error, mut used) = context.install(used).err().unwrap();
    assert_eq!(error, ContextError::PublisherNotFresh);
    assert_eq!(used.close(), CloseState::Released);
    let buffers = used.release().ok().unwrap();
    let mut closed = publisher(SurfaceId::Stage5, 12, buffers);
    closed.close();
    let (error, closed) = context.install(closed).err().unwrap();
    assert_eq!(error, ContextError::PublisherNotFresh);
    assert!(context.install(publisher(SurfaceId::Stage5, 13, closed.release().ok().unwrap())).is_ok());
    let batch = context.begin_output(OutputMode::PanelAndStandard).unwrap();
    let [Some(first), Some(second)] = batch.frames() else { panic!("dual output omitted a surface") };
    let wrong = SurfaceFrame { surface: first.surface, frame: second.frame };
    assert_eq!(context.drawing_pixels(batch, wrong), Err(ContextError::UnknownMember));
    assert_eq!(context.submit_member::<()>(batch, wrong, |_, _| panic!("wrong member reached backend")), Err(ContextError::UnknownMember));
    context.drawing_pixels(batch, first).unwrap()[0] = 19;
    context.drawing_pixels(batch, second).unwrap()[0] = 23;
    context.publish_output(batch).unwrap();
    assert!(context.drawing_pixels(batch, first).is_err());
    context.cancel_output(batch).unwrap();
    let next = context.begin_output(OutputMode::PanelAndStandard).unwrap();
    assert_eq!(context.drawing_pixels(batch, first), Err(ContextError::UnknownBatch));
    assert!(context.publish_output(batch).is_err());
    context.cancel_output(next).unwrap();
    assert_eq!(context.drain_state(), DrainState::Drained);
}

fn colour(index: u32) -> Colour { Colour { palette: PaletteIndex(index), alpha: Alpha::OPAQUE } }
fn rect(x: u16, y: u16, width: u16, height: u16) -> PanelRect {
    PanelRect::new(PanelPoint::new(x, y).unwrap(), width, height).unwrap()
}

struct ExternalDraw<'a> {
    expected: [&'a [DrawCommand<'a>]; 2],
    calls: [usize; 2],
    fail: Option<SurfaceId>,
}
fn lane(surface: SurfaceId) -> usize {
    match surface { SurfaceId::Osd => 0, SurfaceId::Stage3 => 1, _ => panic!("unexpected output") }
}
fn payload(member: SurfaceFrame) -> (u8, [u8; 4], [u8; 4]) {
    let n = lane(member.surface) as u8;
    let sequence = member.frame.sequence() as u8;
    (0x41 + n, [1, 2, n, sequence], [sequence, n, 0xfe, 0xfd])
}
fn assert_payload(member: SurfaceFrame, pixels: &[u8]) {
    let (fill, first, last) = payload(member);
    assert_eq!(pixels.len(), member.surface.byte_len());
    assert_eq!(&pixels[..4], &first);
    assert_eq!(&pixels[pixels.len()-4..], &last);
    assert!(pixels[4..pixels.len()-4].iter().all(|&byte| byte == fill));
}
impl DrawBackend for ExternalDraw<'_> {
    type Error = u8;
    fn draw(&mut self, member: SurfaceFrame, list: DrawList<'_>, pixels: &mut [u8]) -> Result<(), u8> {
        let index = lane(member.surface);
        self.calls[index] += 1;
        assert_eq!(list.surface(), member.surface);
        assert_eq!(list.commands(), self.expected[index]);
        assert_eq!(pixels.len(), member.surface.byte_len());
        let (fill, first, last) = payload(member);
        pixels.fill(fill);
        pixels[..4].copy_from_slice(&first);
        let end = pixels.len();
        pixels[end-4..].copy_from_slice(&last);
        if self.fail == Some(member.surface) { Err(17) } else { Ok(()) }
    }
}

#[test]
fn produced_menu_renders_into_exact_dual_buffers_and_partial_submission_never_replays() {
    static PANEL: StaticBuffers = StaticBuffers::new(0xa3);
    static WIDE: StaticBuffers<{ 960 * 544 * 4 }> = StaticBuffers::new(0xb7);
    let mut context = GraphicsContext::new();
    assert!(context.install(publisher(SurfaceId::Osd, 20, PANEL.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage3, 21, WIDE.take())).is_ok());
    let style = MenuStyle { font: FontId(4), background: colour(1), normal: colour(2),
        selected: colour(3), disabled: colour(4), selection_background: colour(5) };
    let bounds = rect(30, 40, 240, 40);
    let mut storage = [DrawCommand::ResetClip; 8];
    let mut commands = CommandBuffer::new(&mut storage);
    let rows = [RowView { label: ResourceContent::Text(TextRef::Inline("ISO")),
        value: Some(ResourceContent::Text(TextRef::Inline("400"))), state: RowState::Enabled }];
    commands.compose_menu(MenuView { rows: &rows, cursor: Some(RowIndex(0)), scroll_top: RowIndex(0),
        layout: MenuLayout { bounds, row_height: core::num::NonZeroU16::new(20).unwrap(), label_inset: 4, value_inset: 160 }, style }).unwrap();
    let expected = [
        DrawCommand::ResetClip, DrawCommand::Fill { rect: rect(0, 0, 720, 480), colour: colour(1) },
        DrawCommand::Clip(bounds), DrawCommand::Fill { rect: rect(30, 40, 240, 20), colour: colour(5) },
        DrawCommand::Text { origin: PanelPoint::new(34, 40).unwrap(), text: TextRef::Inline("ISO"), font: FontId(4), colour: colour(3) },
        DrawCommand::Text { origin: PanelPoint::new(190, 40).unwrap(), text: TextRef::Inline("400"), font: FontId(4), colour: colour(3) },
        DrawCommand::ResetClip,
    ];
    let wide = [DrawCommand::ResetClip, DrawCommand::Fill { rect: rect(0, 0, 120, 60), colour: colour(9) }];
    let first = commands.draw_list();
    let second = DrawList::new(SurfaceId::Stage3, &wide);
    let mut draw = ExternalDraw { expected: [&expected, &wide], calls: [0; 2], fail: Some(SurfaceId::Stage3) };
    assert_eq!(context.render_output(OutputMode::PanelAndWide, first, None, &mut draw),
        Err(RenderOutputError::Context(ContextError::UnexpectedDrawList)));
    assert_eq!(draw.calls, [0, 0]);
    let error = context.render_output(OutputMode::PanelAndWide, first, Some(second), &mut draw).unwrap_err();
    let RenderOutputError::Draw { member, error: 17 } = error else { panic!("second draw refusal missing") };
    assert_eq!(member.surface, SurfaceId::Stage3);
    assert_eq!(draw.calls, [1, 1]);
    for surface in [SurfaceId::Osd, SurfaceId::Stage3] {
        assert_eq!(context.surface(surface).unwrap().states(), [BufferState::Free; 2]);
        assert_eq!(context.surface(surface).unwrap().queued(), None);
    }
    assert_eq!(context.take_output_presented(), None);
    draw.fail = None;
    let batch = context.render_output(OutputMode::PanelAndWide, first, Some(second), &mut draw).unwrap();
    assert_eq!(draw.calls, [2, 2]);
    let [Some(panel), Some(wide)] = batch.frames() else { panic!("missing paired output") };
    assert_eq!(panel.frame.sequence(), 2);
    assert_eq!(wide.frame.sequence(), 2);
    let mut submitted = [0; 2];
    let mut submit = |member: SurfaceFrame, pixels: &[u8]| {
        assert_payload(member, pixels);
        let index = lane(member.surface);
        submitted[index] += 1;
        match (index, submitted[index]) {
            (0, 1) => Ok(()),
            (1, 1) => Err(SubmissionError::Rejected(8)),
            (1, 2) => Err(SubmissionError::Uncertain(9)),
            _ => panic!("transport replay"),
        }
    };
    assert_eq!(context.submit_member(batch, panel, &mut submit), Ok(Ok(())));
    assert_eq!(context.submit_member(batch, wide, &mut submit), Ok(Err(SubmissionError::Rejected(8))));
    assert!(context.submit_member(batch, panel, &mut submit).is_err());
    assert!(context.cancel_output(batch).is_err());
    assert!(context.acknowledge(wide.surface, wide.frame).is_err());
    context.acknowledge(panel.surface, panel.frame).unwrap();
    assert_eq!(context.take_output_presented(), None);
    assert_eq!(context.begin_output(OutputMode::PanelAndWide), Err(ContextError::Busy));
    assert_eq!(context.submit_member(batch, wide, &mut submit), Ok(Err(SubmissionError::Uncertain(9))));
    assert!(context.submit_member(batch, wide, &mut submit).is_err());
    assert_eq!(submitted, [1, 2]);
    assert!(context.acknowledge(wide.surface, panel.frame).is_err());
    assert_eq!(context.take_output_presented(), None);
    assert_eq!(context.close(), CloseState::Pending);
    assert_eq!(context.drain_state(), DrainState::Pending);
    assert_eq!(context.submit_member::<()>(batch, wide, |_, _| panic!("closed replay")), Err(ContextError::Closed));
    assert!(context.release(panel.surface).is_err());
    assert!(context.release(wide.surface).is_err());
    assert!(context.acknowledge_detached(wide.surface, panel.frame.context()).is_err());
    assert!(context.release(wide.surface).is_err());
    assert_eq!(context.acknowledge_detached(wide.surface, wide.frame.context()), Ok(CloseState::Released));
    let wide_buffers = context.release(wide.surface).unwrap();
    assert_payload(wide, wide_buffers[0]);
    assert_eq!(context.close_state(), CloseState::Pending);
    assert_eq!(context.acknowledge_detached(panel.surface, panel.frame.context()), Ok(CloseState::Released));
    let panel_buffers = context.release(panel.surface).unwrap();
    assert_payload(panel, panel_buffers[0]);
    assert_eq!(context.close_state(), CloseState::Released);
    assert_eq!(context.take_output_presented(), None);
    let mut reopened = GraphicsContext::new();
    assert!(reopened.install(publisher(panel.surface, 22, panel_buffers)).is_ok());
    assert!(reopened.install(publisher(wide.surface, 23, wide_buffers)).is_ok());
    let skipped = reopened.begin_output(OutputMode::PanelAndWide).unwrap();
    reopened.cancel_output(skipped).unwrap();
    let fresh = reopened.render_output(OutputMode::PanelAndWide, first, Some(second), &mut draw).unwrap();
    let next_panel = fresh.frames()[0].unwrap();
    assert_eq!(next_panel.frame.sequence(), panel.frame.sequence());
    assert_eq!(reopened.submit_member::<()>(batch, panel, |_, _| panic!("stale batch replayed")), Err(ContextError::UnknownBatch));
    assert!(reopened.acknowledge(panel.surface, panel.frame).is_err());
    assert_eq!(reopened.take_output_presented(), None);
    reopened.cancel_output(fresh).unwrap();
}

#[test]
fn partial_definite_rejection_is_cancelled_by_close_but_accepted_member_stays_pinned() {
    static PANEL: StaticBuffers = StaticBuffers::new(0);
    static STANDARD: StaticBuffers<{ 640 * 480 * 4 }> = StaticBuffers::new(0);
    let mut context = GraphicsContext::new();
    assert!(context.install(publisher(SurfaceId::Osd, 30, PANEL.take())).is_ok());
    assert!(context.install(publisher(SurfaceId::Stage5, 31, STANDARD.take())).is_ok());
    let batch = context.begin_output(OutputMode::PanelAndStandard).unwrap();
    let [Some(first), Some(second)] = batch.frames() else { panic!("missing paired output") };
    context.drawing_pixels(batch, first).unwrap()[0] = 19;
    context.drawing_pixels(batch, second).unwrap()[0] = 23;
    context.publish_output(batch).unwrap();
    assert_eq!(context.submit_member(batch, first, |member, pixels| {
        assert_eq!(member, first);
        assert_eq!(pixels[0], 19);
        Ok::<_, SubmissionError<u8>>(())
    }), Ok(Ok(())));
    assert_eq!(context.submit_member(batch, second, |member, pixels| {
        assert_eq!(member, second);
        assert_eq!(pixels[0], 23);
        Err(SubmissionError::Rejected(7))
    }), Ok(Err(SubmissionError::Rejected(7))));
    assert!(context.cancel_output(batch).is_err());
    assert_eq!(context.close(), CloseState::Pending);
    let rejected = context.release(second.surface).unwrap();
    assert_eq!(rejected[0][0], 23);
    assert!(context.release(first.surface).is_err());
    assert!(context.acknowledge(second.surface, second.frame).is_err());
    context.acknowledge(first.surface, first.frame).unwrap();
    assert_eq!(context.take_output_presented(), None);
    assert_eq!(context.drain_state(), DrainState::Drained);
    assert!(context.release(first.surface).is_err());
    assert_eq!(context.acknowledge_detached(first.surface, first.frame.context()), Ok(CloseState::Released));
    let accepted = context.release(first.surface).unwrap();
    assert_eq!(accepted[0][0], 19);
    assert_eq!(context.close_state(), CloseState::Released);
}

#[test]
fn raster_requires_a_complete_nonempty_rgb_extent_before_rendering() {
    assert_eq!(RgbRaster::new(0, 1, &[]), Err(RasterError::Dimensions));
    assert_eq!(RgbRaster::new(1, 0, &[]), Err(RasterError::Dimensions));
    assert_eq!(RgbRaster::new(u32::MAX, u32::MAX, &[]), Err(RasterError::Dimensions));
    assert_eq!(RgbRaster::new(2, 1, &[0; 5]), Err(RasterError::InputLength));
    assert_eq!(RgbRaster::new(2, 1, &[0; 7]), Err(RasterError::InputLength));
    let valid = RgbRaster::new(2, 1, &[0; 6]).unwrap();
    assert_eq!(valid.dimensions(), (2, 1));
    let mut short = [0x7e; 4];
    assert_eq!(valid.draw_contained(SurfaceId::Osd, &mut short), Err(RasterError::OutputLength));
    assert_eq!(short, [0x7e; 4]);
}

#[test]
fn contained_photo_queues_exact_dual_surface_pixels_and_waits_for_both_latches() {
    static PANEL: StaticBuffers = StaticBuffers::new(0xd3);
    static WIDE: StaticBuffers<{ 960 * 544 * 4 }> = StaticBuffers::new(0xd3);
    let mut context = GraphicsContext::new();
    context.install(publisher(SurfaceId::Osd, 51, PANEL.take())).ok().unwrap();
    let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 240, 160, 80];
    let raster = RgbRaster::new(2, 2, &rgb).unwrap();
    assert_eq!(context.render_contained_rgb(OutputMode::PanelAndWide, raster),
        Err(RenderOutputError::Context(ContextError::MissingSurface)));
    assert_eq!(context.surface(SurfaceId::Osd).unwrap().states(), [BufferState::Free, BufferState::Free]);
    context.install(publisher(SurfaceId::Stage3, 52, WIDE.take())).ok().unwrap();
    let batch = context.render_contained_rgb(OutputMode::PanelAndWide, raster).unwrap();
    let [Some(panel), Some(wide)] = batch.frames() else { panic!("dual raster omitted a surface") };
    assert_eq!(context.render_contained_rgb(OutputMode::Panel, raster),
        Err(RenderOutputError::Context(ContextError::Busy)));
    assert_eq!(context.take_output_presented(), None);
    for (member, width, height, pillar) in [(panel, 720, 480, 120), (wide, 960, 544, 208)] {
        context.submit_member(batch, member, |actual, pixels| {
            assert_eq!(actual, member);
            assert_eq!(pixels.len(), width * height * 4);
            for (i, pixel) in pixels.chunks_exact(4).enumerate() {
                let x = i % width;
                let y = i / width;
                let expected = if x < pillar || x >= width - pillar {
                    [0, 0, 0, 255]
                } else {
                    match (x - pillar >= height / 2, y >= height / 2) {
                        (false, false) => [255, 0, 0, 255],
                        (true, false) => [0, 255, 0, 255],
                        (false, true) => [0, 0, 255, 255],
                        (true, true) => [240, 160, 80, 255],
                    }
                };
                assert_eq!(pixel, expected);
            }
            Ok::<_, SubmissionError<()>>(())
        }).unwrap().unwrap();
    }
    context.acknowledge(wide.surface, wide.frame).unwrap();
    assert_eq!(context.take_output_presented(), None);
    assert!(context.acknowledge(panel.surface, wide.frame).is_err());
    context.acknowledge(panel.surface, panel.frame).unwrap();
    assert_eq!(context.take_output_presented().unwrap().batch, batch);
    assert_eq!(context.take_output_presented(), None);
    assert_eq!(context.close(), CloseState::Pending);
    assert_eq!(context.acknowledge_detached(wide.surface, wide.frame.context()), Ok(CloseState::Released));
    assert_eq!(context.close_state(), CloseState::Pending);
    assert_eq!(context.acknowledge_detached(panel.surface, panel.frame.context()), Ok(CloseState::Released));
    assert_eq!(context.close_state(), CloseState::Released);
    assert!(context.release(panel.surface).is_ok());
    assert!(context.release(wide.surface).is_ok());
}

#[test]
fn tall_thin_photo_gets_a_nonempty_centered_column_without_overwriting_margins() {
    static PANEL: StaticBuffers = StaticBuffers::new(0x77);
    let mut context = GraphicsContext::new();
    context.install(publisher(SurfaceId::Osd, 53, PANEL.take())).ok().unwrap();
    let rgb = [23u8; 1_800];
    let raster = RgbRaster::new(1, 600, &rgb).unwrap();
    let batch = context.render_contained_rgb(OutputMode::Panel, raster).unwrap();
    let member = batch.frames()[0].unwrap();
    context.submit_member(batch, member, |_, pixels| {
        for (index, color) in pixels.chunks_exact(4).enumerate() {
            assert_eq!(color, if index % 720 == 359 { [23, 23, 23, 255] } else { [0, 0, 0, 255] });
        }
        Ok::<_, SubmissionError<()>>(())
    }).unwrap().unwrap();
    context.acknowledge(member.surface, member.frame).unwrap();
    assert_eq!(context.take_output_presented().unwrap().batch, batch);

    let mut stripes = [0u8; 7 * 3 * 3];
    for (i, pixel) in stripes.chunks_exact_mut(3).enumerate() {
        pixel.copy_from_slice(&[(i % 7) as u8 + 1, (i / 7) as u8 + 1, 19]);
    }
    let raster = RgbRaster::new(7, 3, &stripes).unwrap();
    let next = context.render_contained_rgb(OutputMode::Panel, raster).unwrap();
    let frame = next.frames()[0].unwrap();
    context.submit_member(next, frame, |_, pixels| {
        for (index, color) in pixels.chunks_exact(4).enumerate() {
            let (x, y) = (index % 720, index / 720);
            let expected = if (86..394).contains(&y) {
                [(x * 7 / 720) as u8 + 1, ((y - 86) * 3 / 308) as u8 + 1, 19, 255]
            } else { [0, 0, 0, 255] };
            assert_eq!(color, expected);
        }
        Ok::<_, SubmissionError<()>>(())
    }).unwrap().unwrap();
    context.acknowledge(frame.surface, frame.frame).unwrap();
    assert_eq!(context.take_output_presented().unwrap().batch, next);
    assert_eq!(context.close(), CloseState::Pending);
    assert_eq!(context.acknowledge_detached(frame.surface, frame.frame.context()), Ok(CloseState::Released));
    assert!(context.release(frame.surface).is_ok());
}

#[test]
fn exif_views_contain_all_eight_nonsquare_pixel_orders() {
    use crate::raster::{Orientation, OrientationPolicy};
    static PANEL: StaticBuffers = StaticBuffers::new(0xd3);
    let mut context = GraphicsContext::new();
    context.install(publisher(SurfaceId::Osd, 54, PANEL.take())).ok().unwrap();
    let rgb = [1,11,21, 2,12,22, 3,13,23, 4,14,24, 5,15,25, 6,16,26];
    let raster = RgbRaster::new(3, 2, &rgb).unwrap();
    // Independently enumerated row-major grids from the encoded ABC / DEF.
    let cases = [
        (3,2,[1,2,3,4,5,6]), (3,2,[3,2,1,6,5,4]),
        (3,2,[6,5,4,3,2,1]), (3,2,[4,5,6,1,2,3]),
        (2,3,[1,4,2,5,3,6]), (2,3,[4,1,5,2,6,3]),
        (2,3,[6,3,5,2,4,1]), (2,3,[3,6,2,5,1,4]),
    ];
    for (i, (w,h,grid)) in cases.into_iter().enumerate() {
        let orientation = Orientation::from_exif(i as u16 + 1).unwrap();
        let view = raster.oriented(orientation);
        assert_eq!(view.dimensions(), (w as u32,h as u32));
        let batch = context.render_contained_rgb(OutputMode::Panel, view).unwrap();
        let member = batch.frames()[0].unwrap();
        context.submit_member(batch, member, |_, pixels| {
            // At 720x480, these views fill 720x480 or 320x480 respectively.
            let fit = if w == 3 { 720 } else { 320 };
            let left = (720-fit)/2;
            for (index, pixel) in pixels.chunks_exact(4).enumerate() {
                let (x,y) = (index%720,index/720);
                let expected = if x < left || x >= left+fit { [0,0,0,255] } else {
                    let v = grid[y*h/480*w+(x-left)*w/fit];
                    [v,v+10,v+20,255]
                };
                assert_eq!(pixel, expected);
            }
            Ok::<_, SubmissionError<()>>(())
        }).unwrap().unwrap();
        context.acknowledge(member.surface, member.frame).unwrap();
        assert_eq!(context.take_output_presented().unwrap().batch, batch);
    }
    for invalid in [None,Some(0),Some(9),Some(u16::MAX)] {
        assert_eq!(OrientationPolicy::Metadata.resolve(invalid), Err(RasterError::OrientationUnavailable));
        assert_eq!(OrientationPolicy::Encoded.resolve(invalid), Ok(Orientation::Normal));
    }
}
