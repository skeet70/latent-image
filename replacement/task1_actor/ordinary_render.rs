//! Portable initialized-application render join. See `picker_labels` for the
//! host IMAGE SIZE row source; other menu views remain caller-supplied.
#![no_std]

pub mod picker_labels;

use menu_engine::{frame::{MenuClass, NodeId, RowIndex as EngineRowIndex, RowToken}, state::{EngineState, MenuOpen, OpenNode, RowState as EngineRowState}, tree::{Availability, Node, NodeRef, Row, RowChild, TreeIdentity, Values}};
use menu_value::StoredImageSizePair;
use ordinary_application::{RenderClaim, RenderOwner, RenderRequest, RenderSession, RenderTarget, RendererAcknowledgement};
use render_commands::{DrawCommand, DrawList, RowIndex, SurfaceId, context::{ContextError, DrawBackend, GraphicsContext, OutputBatch, OutputMode, OutputPresented, RenderOutputError, SurfaceFrame}, producer::{CommandBuffer, MenuLayout, MenuStyle, MenuView, ProducerError, ResourceContent, RowState, RowView, SemanticPrerequisite}, publisher::{CloseState, ContextId, DrainState, SubmissionError}, raster::{RasterError, RgbRaster}};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuFault { Closed, UnknownNode, MissingRows, RowCount, Availability, RowState, Cursor, Scroll, Layout, Capacity, UnsupportedOutput }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuIdentity {
    pub tree: TreeIdentity,
    pub node: NodeRef,
    pub id: NodeId,
    pub class: MenuClass,
    pub rows: u32,
    pub visible: u32,
    pub page_rows: u32,
    pub cursor: EngineRowIndex,
    pub scroll_ordinal: u32,
    pub scroll_start: EngineRowIndex,
    pub opening: Option<StoredImageSizePair>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuRow {
    pub index: EngineRowIndex,
    pub token: RowToken,
    pub child: RowChild,
    pub availability: EngineRowState,
    pub state: RowState,
}

pub struct MenuProjection<'a> {
    identity: MenuIdentity,
    node: &'a Node,
    rows: &'a [Row],
    engine: &'a EngineState,
}
impl<'a> MenuProjection<'a> {
    pub fn from_target<S: ?Sized>(target: &'a RenderTarget<'_, S>) -> Result<Self, MenuFault> {
        let engine = target.engine();
        if engine.menu_open != MenuOpen::Open { return Err(MenuFault::Closed); }
        let OpenNode::Tree(reference) = engine.node else { return Err(MenuFault::UnknownNode); };
        let node = target.tree().node(reference).ok_or(MenuFault::UnknownNode)?;
        let Values::Rows(source_rows) = node.values else { return Err(MenuFault::MissingRows); };
        let rows = engine.total.get();
        if source_rows.is_empty() || usize::try_from(rows).ok() != Some(source_rows.len()) { return Err(MenuFault::RowCount); }
        let page_rows = node.rows_per_page.get();
        if page_rows == 0 { return Err(MenuFault::Layout); }
        let cursor = engine.live.cursor;
        if cursor.get() >= rows { return Err(MenuFault::Cursor); }
        let scroll_ordinal = engine.live.scroll.get();
        let mut visible = 0;
        let mut cursor_ordinal = None;
        let mut raw_scroll = None;
        for raw in 0..rows {
            let (_, state) = row_state(node, engine, raw)?;
            if state == RowState::Hidden { continue; }
            if raw == cursor.get() && state == RowState::Enabled { cursor_ordinal = Some(visible); }
            if visible == scroll_ordinal { raw_scroll = Some(EngineRowIndex::new(raw)); }
            visible += 1;
        }
        if visible != engine.live.count.get() { return Err(MenuFault::RowCount); }
        let ordinal = cursor_ordinal.ok_or(MenuFault::Cursor)?;
        if ordinal != engine.live.ordinal.get() { return Err(MenuFault::Cursor); }
        if ordinal.checked_sub(scroll_ordinal).is_none_or(|offset| offset >= page_rows) { return Err(MenuFault::Scroll); }
        let identity = MenuIdentity { tree: target.tree().identity, node: reference, id: node.id, class: node.class,
            rows, visible, page_rows, cursor, scroll_ordinal, scroll_start: raw_scroll.ok_or(MenuFault::Scroll)?,
            opening: target.opening_pair() };
        Ok(Self { identity, node, rows: source_rows, engine })
    }
    pub fn identity(&self) -> MenuIdentity { self.identity }
    pub fn row(&self, index: EngineRowIndex) -> Option<MenuRow> {
        let raw = index.get();
        let row = self.rows.get(raw as usize)?;
        let (availability, state) = row_state(self.node, self.engine, raw).ok()?;
        Some(MenuRow { index, token: row.token, child: row.child, availability, state })
    }
}

fn row_state(node: &Node, engine: &EngineState, raw: u32) -> Result<(EngineRowState, RowState), MenuFault> {
    let availability = match node.availability {
        Availability::Fixed => EngineRowState::OFFERED,
        Availability::Queried => *engine.row_states.get(raw as usize).ok_or(MenuFault::RowCount)?,
        Availability::Other(_) => return Err(MenuFault::Availability),
    };
    let state = match availability.raw() {
        0 | 1 => RowState::Enabled,
        2 => RowState::Disabled,
        3 => RowState::Hidden,
        _ => return Err(MenuFault::RowState),
    };
    Ok((availability, state))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RowContent<'a> { pub label: ResourceContent<'a>, pub value: Option<ResourceContent<'a>> }

/// The ordinary engine does not carry the widget resource IDs, label/value hooks,
/// geometry or other-surface draw lists. A source must supply those for this target.
pub trait ViewSource<'assets, S: ?Sized> {
    type Error;
    fn menu_layout(&mut self, target: &RenderTarget<'_, S>, menu: MenuIdentity) -> Result<(MenuLayout, MenuStyle), Self::Error>;
    fn row_content(&mut self, target: &RenderTarget<'_, S>, menu: MenuIdentity, row: MenuRow) -> Result<RowContent<'assets>, Self::Error>;
    fn secondary(&mut self, target: &RenderTarget<'_, S>, surface: SurfaceId) -> Result<DrawList<'assets>, Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderError<V, D> {
    NoEligibleRequest, AlreadyClaimed, Busy, Menu(MenuFault), View(V), Compose(ProducerError), Graphics(RenderOutputError<D>),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BoundOutput { request: RenderRequest, batch: OutputBatch }
impl BoundOutput {
    pub fn request(self) -> RenderRequest { self.request }
    pub fn batch(self) -> OutputBatch { self.batch }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalidation { RequestChanged, SubmissionRejected, SubmissionUncertain }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinError { NoPending, WrongKind, ForeignOwner, UnknownMember, Invalidated(Invalidation), Context(ContextError), BatchMismatch }

enum Content { Menu { request: RenderRequest, claim: RenderClaim }, Raster }
struct Binding { batch: OutputBatch, content: Content, invalidated: Option<Invalidation> }
impl Binding {
    fn menu_request(&self, owner: RenderOwner) -> Result<RenderRequest, JoinError> {
        match self.content {
            Content::Menu { request, .. } if request.owner == owner => Ok(request),
            Content::Menu { .. } => Err(JoinError::ForeignOwner),
            Content::Raster => Err(JoinError::WrongKind),
        }
    }
    fn member(&self, member: SurfaceFrame) -> Result<(), JoinError> {
        if self.batch.frames().contains(&Some(member)) { Ok(()) } else { Err(JoinError::UnknownMember) }
    }
}

/// Once a batch exists, only a successful definite cancellation permits a retry of that request.
/// After uncertain submission or abandonment by close, the next request starts a new attempt.
pub struct OrdinaryRenderer { graphics: GraphicsContext, pending: Option<Binding> }
impl OrdinaryRenderer {
    pub fn new(graphics: GraphicsContext) -> Self { Self { graphics, pending: None } }
    pub fn is_fresh(&self) -> bool { self.pending.is_none() && self.graphics.is_fresh() }
    /// The pending menu request, if any. Raster output never owns a menu claim.
    pub fn pending(&self) -> Option<BoundOutput> {
        let binding = self.pending.as_ref()?;
        match binding.content {
            Content::Menu { request, .. } => Some(BoundOutput { request, batch: binding.batch }),
            Content::Raster => None,
        }
    }

    pub fn require_raster(&self, mode: OutputMode) -> Result<(), ContextError> {
        if self.pending.is_some() { return Err(ContextError::Busy); }
        self.graphics.require_output(mode).map(|_| ())
    }
    pub fn render_raster(&mut self, mode: OutputMode, raster: RgbRaster<'_>) -> Result<OutputBatch, RenderOutputError<RasterError>> {
        let batch = self.graphics.render_contained_rgb(mode, raster)?;
        self.pending = Some(Binding { batch, content: Content::Raster, invalidated: None });
        Ok(batch)
    }

    pub fn render<'assets, A: RenderSession, V: ViewSource<'assets, A::RenderSettings>, B: DrawBackend>(
        &mut self, app: &mut A, mode: OutputMode, view: &mut V,
        rows: &mut [RowView<'assets>], commands: &mut [DrawCommand<'assets>], backend: &mut B,
    ) -> Result<BoundOutput, RenderError<V::Error, B::Error>> {
        if self.pending.is_some() { return Err(RenderError::Busy); }
        let request = app.render_target().ok_or(RenderError::NoEligibleRequest)?.request();
        let claim = app.claim_render(request).ok_or(RenderError::AlreadyClaimed)?;
        let Some(target) = app.render_target().filter(|target| target.request() == request) else {
            app.release_render_claim(claim);
            return Err(RenderError::NoEligibleRequest);
        };
        match self.draw_output(&target, mode, view, rows, commands, backend) {
            Ok(batch) => {
                let output = BoundOutput { request, batch };
                self.pending = Some(Binding { batch, content: Content::Menu { request, claim }, invalidated: None });
                Ok(output)
            }
            Err(error) => {
                app.release_render_claim(claim);
                Err(error)
            }
        }
    }

    fn draw_output<'assets, S: ?Sized, V: ViewSource<'assets, S>, B: DrawBackend>(
        &mut self, target: &RenderTarget<'_, S>, mode: OutputMode, view: &mut V,
        rows: &mut [RowView<'assets>], commands: &mut [DrawCommand<'assets>], backend: &mut B,
    ) -> Result<OutputBatch, RenderError<V::Error, B::Error>> {
        let plan = self.graphics.require_output(mode).map_err(|error| RenderError::Graphics(RenderOutputError::Context(error)))?;
        if plan.first != SurfaceId::Osd { return Err(RenderError::Menu(MenuFault::UnsupportedOutput)); }
        let menu = MenuProjection::from_target(target).map_err(RenderError::Menu)?;
        let identity = menu.identity();
        let rows = rows.get_mut(..identity.rows as usize).ok_or(RenderError::Menu(MenuFault::Capacity))?;
        let (layout, style) = view.menu_layout(target, identity).map_err(RenderError::View)?;
        if u32::from(layout.bounds.height() / layout.row_height.get()) != identity.page_rows {
            return Err(RenderError::Menu(MenuFault::Layout));
        }
        let mut drawn = 0;
        for (index, output) in rows.iter_mut().enumerate() {
            let row = menu.row(EngineRowIndex::new(index as u32)).ok_or(RenderError::Menu(MenuFault::RowCount))?;
            let content = if row.state != RowState::Hidden && row.index.get() >= identity.scroll_start.get() && drawn < identity.page_rows {
                drawn += 1;
                view.row_content(target, identity, row).map_err(RenderError::View)?
            } else {
                RowContent { label: ResourceContent::Unavailable(SemanticPrerequisite::MenuData), value: None }
            };
            *output = RowView { label: content.label, value: content.value, state: row.state };
        }
        let mut commands = CommandBuffer::new(commands);
        commands.compose_menu(MenuView { rows, cursor: Some(RowIndex(identity.cursor.get())), scroll_top: RowIndex(identity.scroll_start.get()), layout, style })
            .map_err(RenderError::Compose)?;
        let second = match plan.second {
            Some(surface) => Some(view.secondary(target, surface).map_err(RenderError::View)?),
            None => None,
        };
        self.graphics.render_output(mode, commands.draw_list(), second, backend).map_err(RenderError::Graphics)
    }

    fn menu_member<A: RenderSession>(&mut self, app: &A, member: SurfaceFrame) -> Result<(), JoinError> {
        let binding = self.pending.as_mut().ok_or(JoinError::NoPending)?;
        let request = binding.menu_request(app.render_owner())?;
        binding.member(member)?;
        if app.render_target().is_none_or(|target| target.request() != request) {
            binding.invalidated.get_or_insert(Invalidation::RequestChanged);
        }
        Ok(())
    }
    fn raster_binding(&self, batch: OutputBatch) -> Result<&Binding, JoinError> {
        let binding = self.pending.as_ref().ok_or(JoinError::NoPending)?;
        if !matches!(binding.content, Content::Raster) { return Err(JoinError::WrongKind); }
        if binding.batch != batch { return Err(JoinError::BatchMismatch); }
        Ok(binding)
    }

    pub fn submit_member<A: RenderSession, E>(&mut self, app: &A, member: SurfaceFrame,
        submit: impl FnOnce(SurfaceFrame, &[u8]) -> Result<(), SubmissionError<E>>,
    ) -> Result<Result<(), SubmissionError<E>>, JoinError> {
        self.menu_member(app, member)?;
        self.submit_bound(member, submit)
    }
    pub fn submit_raster_member<E>(&mut self, batch: OutputBatch, member: SurfaceFrame,
        submit: impl FnOnce(SurfaceFrame, &[u8]) -> Result<(), SubmissionError<E>>,
    ) -> Result<Result<(), SubmissionError<E>>, JoinError> {
        self.raster_binding(batch)?.member(member)?;
        self.submit_bound(member, submit)
    }
    fn submit_bound<E>(&mut self, member: SurfaceFrame, submit: impl FnOnce(SurfaceFrame, &[u8]) -> Result<(), SubmissionError<E>>)
        -> Result<Result<(), SubmissionError<E>>, JoinError> {
        let binding = self.pending.as_mut().expect("validated member");
        if let Some(reason) = binding.invalidated { return Err(JoinError::Invalidated(reason)); }
        let result = self.graphics.submit_member(binding.batch, member, submit).map_err(JoinError::Context)?;
        if let Err(error) = &result {
            binding.invalidated = Some(match error {
                SubmissionError::Rejected(_) => Invalidation::SubmissionRejected,
                SubmissionError::Uncertain(_) => Invalidation::SubmissionUncertain,
            });
        }
        Ok(result)
    }

    /// Exact member acknowledgments still drain an invalidated batch; they never
    /// mint a readiness token for a newer, held or uncertain request.
    pub fn acknowledge<A: RenderSession>(&mut self, app: &mut A, member: SurfaceFrame)
        -> Result<Option<RendererAcknowledgement>, JoinError> {
        self.menu_member(app, member)?;
        match self.acknowledge_bound(member)? {
            None => Ok(None),
            Some((Content::Menu { claim, .. }, _)) =>
                app.acknowledge_claimed_render(claim).map(Some).ok_or(JoinError::Invalidated(Invalidation::RequestChanged)),
            Some((Content::Raster, _)) => unreachable!("validated menu member"),
        }
    }
    pub fn acknowledge_raster_member(&mut self, batch: OutputBatch, member: SurfaceFrame) -> Result<Option<OutputPresented>, JoinError> {
        self.raster_binding(batch)?.member(member)?;
        self.acknowledge_bound(member).map(|receipt| receipt.map(|(_, presented)| presented))
    }
    fn acknowledge_bound(&mut self, member: SurfaceFrame) -> Result<Option<(Content, OutputPresented)>, JoinError> {
        let binding = self.pending.as_ref().expect("validated member");
        self.graphics.acknowledge(member.surface, member.frame).map_err(JoinError::Context)?;
        let Some(presented) = self.graphics.take_output_presented() else {
            return binding.invalidated.map_or(Ok(None), |reason| Err(JoinError::Invalidated(reason)));
        };
        if presented.batch != binding.batch { return Err(JoinError::BatchMismatch); }
        let binding = self.pending.take().expect("presented binding");
        if let Some(reason) = binding.invalidated { return Err(JoinError::Invalidated(reason)); }
        Ok(Some((binding.content, presented)))
    }

    pub fn cancel<A: RenderSession>(&mut self, app: &mut A) -> Result<(), JoinError> {
        self.pending.as_ref().ok_or(JoinError::NoPending)?.menu_request(app.render_owner())?;
        let Content::Menu { claim, .. } = self.cancel_bound()? else { unreachable!("validated menu binding") };
        app.release_render_claim(claim);
        Ok(())
    }
    pub fn cancel_raster(&mut self, batch: OutputBatch) -> Result<(), JoinError> {
        self.raster_binding(batch)?;
        self.cancel_bound().map(|_| ())
    }
    fn cancel_bound(&mut self) -> Result<Content, JoinError> {
        let binding = self.pending.as_ref().expect("validated cancellation");
        self.graphics.cancel_output(binding.batch).map_err(JoinError::Context)?;
        Ok(self.pending.take().expect("cancelled binding").content)
    }
    pub fn drain_state(&self) -> DrainState { self.graphics.drain_state() }
    pub fn close(&mut self) -> CloseState { self.pending = None; self.graphics.close() }
    pub fn close_state(&self) -> CloseState { self.graphics.close_state() }
    pub fn acknowledge_detached(&mut self, surface: SurfaceId, context: ContextId) -> Result<CloseState, ContextError> {
        self.graphics.acknowledge_detached(surface, context)?;
        Ok(self.graphics.close_state())
    }
    /// A detach must cover the most recent potentially acquired frame on
    /// this surface. After close, queued frames are all submitted (possibly
    /// uncertain), and an older scanning frame cannot release newer work.
    pub fn acknowledge_detached_member(&mut self, member: SurfaceFrame) -> Result<CloseState, ContextError> {
        use render_commands::publisher::BufferState;
        let publisher = self.graphics.surface(member.surface)?;
        let latest = publisher.states().into_iter().filter_map(|state| match state {
            BufferState::Queued(frame) | BufferState::Scanning(frame) => Some(frame),
            _ => None,
        }).max();
        if latest != Some(member.frame) { return Err(ContextError::UnknownMember); }
        self.acknowledge_detached(member.surface, member.frame.context())
    }
    pub fn release(&mut self, surface: SurfaceId) -> Result<[&'static mut [u8]; 2], ContextError> { self.graphics.release(surface) }
}
