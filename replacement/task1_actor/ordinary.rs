//! Ordinary, initialized application input owner. The queue, retained command
//! admission/normalizer, pending services and renderer remain external ports.
//! This joins the existing producer ingress, actor decision and picker; it
//! does not establish cold startup, raw key mappings or a device transport.
#![no_std]
use core::sync::atomic::{AtomicU64, Ordering};

use menu_engine::{state::EngineState, tree::Tree};
use menu_value::ValueTables;
use ordinary_picker::{self as controller, picker::{PickerAction, PickerNode, Outcome}};
use xm1_lens_transport::{control_device::KeyPublication, control_types::KeyPublicationSink};
use xm1_power_lifecycle::{
    record_task43_application::{ApplicationDispatcher, ApplicationGate, ApplicationIngress, ApplicationMarker,
        EarlyApplicationBuffer, HistoryReplay, InstalledCallback, InvalidHistoryCount},
    shutdown::{KernelStatus, ShutdownRtos},
    ui_events::{self, DispatchStep, EventRecord, ReceiveStep},
};

/// A blocked receive is a live wait, not a returned failure or empty event.
pub enum QueueReceive<'a> {
    Blocked,
    Returned { status: u32, record: &'a [u8; 76] },
}

pub trait ApplicationTransport: ShutdownRtos {
    fn receive_forever(&mut self) -> QueueReceive<'_>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command {
    pub raw: u32,
    pub base: u32,
    pub modifiers: u16,
    pub argument: u32,
}

/// Keep the received record distinct from its low-command projection.
pub struct ReceivedInput<'a> {
    pub command: Command,
    pub payload: &'a [u8; 68],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControllerStep {
    pub action: PickerAction,
    pub result: Result<Outcome, controller::Fault>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Work {
    Pending,
    Accepted { command: Command, held: bool, controller: Option<ControllerStep> },
    Rejected,
    ReceiveFailed(u32),
}
impl Work {
    fn eligible(self) -> bool {
        match self {
            Self::Pending => true,
            Self::Accepted { held: false, controller, .. } => controller.is_none_or(|step|
                matches!(step.result, Ok(Outcome::Result(_)))),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkEpoch(u64);

/// Process-local rendering owner, never recycled by another initialized app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderOwner(u64);
static NEXT_RENDER_OWNER: AtomicU64 = AtomicU64::new(1);
impl RenderOwner {
    fn next() -> Self {
        Self(NEXT_RENDER_OWNER.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1))
            .expect("render owner identity exhausted"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderEpoch {
    pub owner: RenderOwner,
    pub epoch: WorkEpoch,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RendererRequestId(pub u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderRequest {
    pub owner: RenderOwner,
    pub epoch: WorkEpoch,
    pub id: RendererRequestId,
}

/// A renderer completion is an external receipt, not a request value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RendererAcknowledgement {
    pub owner: RenderOwner,
    pub epoch: WorkEpoch,
    pub id: RendererRequestId,
}

/// Opaque admission for one publication attempt. A later attempt for the same
/// request cannot be released or completed with an earlier admission.
pub struct RenderClaim { request: RenderRequest, attempt: u64 }

/// A borrow of the eligible current request and its actual initialized view state.
/// Only the application owner can construct this pairing.
pub struct RenderTarget<'a, S: ?Sized> {
    request: RenderRequest,
    tree: &'a Tree,
    engine: &'a EngineState,
    opening: Option<menu_value::StoredImageSizePair>,
    settings: &'a S,
}
impl<'a, S: ?Sized> RenderTarget<'a, S> {
    pub fn request(&self) -> RenderRequest { self.request }
    pub fn tree(&self) -> &Tree { self.tree }
    pub fn engine(&self) -> &EngineState { self.engine }
    pub fn opening_pair(&self) -> Option<menu_value::StoredImageSizePair> { self.opening }
    pub fn settings(&self) -> &S { self.settings }
    pub fn map_settings<T: ?Sized>(self, project: impl FnOnce(&'a S) -> &'a T) -> RenderTarget<'a, T> {
        RenderTarget { request: self.request, tree: self.tree, engine: self.engine,
            opening: self.opening, settings: project(self.settings) }
    }
}

pub trait RenderSession {
    type RenderSettings: ?Sized;
    fn render_owner(&self) -> RenderOwner;
    fn render_target(&self) -> Option<RenderTarget<'_, Self::RenderSettings>>;
    fn claim_render(&mut self, request: RenderRequest) -> Option<RenderClaim>;
    /// Only for a publication that has certainly not submitted any member.
    fn release_render_claim(&mut self, claim: RenderClaim) -> bool;
    fn acknowledge_claimed_render(&mut self, claim: RenderClaim) -> Option<RendererAcknowledgement>;
}

/// Pending work is reported only after servicing a duty. The retained
/// normalizer selects on the received command; the pump returns a renderer
/// request identity only for an actual request, with acknowledgement separate.
pub trait IterationPorts<S> {
    fn initial_render(&mut self, settings: &mut S, epoch: RenderEpoch) -> Option<RendererRequestId>;
    fn held(&mut self) -> bool;
    fn service_pending(&mut self, settings: &mut S) -> bool;
    fn accept_received(&mut self, input: &ReceivedInput<'_>, held: bool) -> bool;
    fn normalize(&mut self, input: &ReceivedInput<'_>) -> Option<PickerAction>;
    fn pump(&mut self, settings: &mut S, epoch: RenderEpoch, work: Work) -> Option<RendererRequestId>;
}

/// A service owner may expose a restricted external-operation view, not its
/// replaceable service bundle.
pub trait ExternalServiceAccess {
    type Access;
    fn external_access(&mut self) -> &mut Self::Access;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Iteration {
    Blocked { held: bool },
    Pumped { epoch: WorkEpoch, work: Work, render: Option<RenderRequest> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicationResult {
    pub status: Result<(), KernelStatus>,
    pub marker: Option<ApplicationMarker>,
}

/// Admitted initialization supplies one existing engine/visit and, separately,
/// the initial outstanding renderer request, if any.
pub struct OrdinaryApplication<'a, Q, S> {
    ingress: ApplicationIngress<'a>,
    transport: Q,
    settings: S,
    tree: &'a Tree,
    tables: &'a ValueTables,
    picker: PickerNode,
    engine: EngineState,
    visit: controller::ImageSizeVisit,
    record: EventRecord,
    modifiers: u16,
    // A blocked receive resumes the same iteration and held decision; it
    // must not repeat the pending scan or consume a second input.
    waiting: Option<bool>,
    blocked_unheld: bool,
    render_owner: RenderOwner,
    epoch: WorkEpoch,
    render: Option<RenderRequest>,
    render_claim: Option<u64>,
    next_render_attempt: u64,
    acknowledged: bool,
    eligible: bool,
    last_publication: Option<PublicationResult>,
}
impl<'a, Q: ApplicationTransport, S: controller::Services> OrdinaryApplication<'a, Q, S> {
    pub fn from_initialized(history: EarlyApplicationBuffer<'a>, dispatcher: ApplicationDispatcher, transport: Q, mut settings: S,
        tree: &'a Tree, tables: &'a ValueTables, picker: PickerNode, engine: EngineState,
        visit: controller::ImageSizeVisit, ports: &mut impl IterationPorts<S>) -> Self {
        let epoch = WorkEpoch(0);
        let render_owner = RenderOwner::next();
        let render = ports.initial_render(&mut settings, RenderEpoch { owner: render_owner, epoch })
            .map(|id| RenderRequest { owner: render_owner, epoch, id });
        Self { ingress: ApplicationIngress::new(history, dispatcher), transport, settings, tree, tables, picker, engine, visit,
            record: EventRecord { command: 0, argument: 0, payload: [0; 68] }, modifiers: 0,
            waiting: None, blocked_unheld: false, render_owner, epoch, render, render_claim: None,
            next_render_attempt: 0, acknowledged: false,
            eligible: true, last_publication: None }
    }

    pub fn install_default(&mut self) {
        self.ingress.install(InstalledCallback::Default);
        self.blocked_unheld = false;
    }

    pub fn replay_history(&mut self, marker: impl FnMut(ApplicationMarker)) -> Result<HistoryReplay, InvalidHistoryCount> {
        self.blocked_unheld = false;
        let result = self.ingress.replay_history(&mut self.transport, marker);
        match result {
            Ok(replay) if replay.first_failure.is_none() => {
                if replay.attempted != 0 { self.invalidate_render(); }
            }
            _ => self.invalidate_work(),
        }
        result
    }

    fn invalidate_render(&mut self) {
        self.blocked_unheld = false;
        self.render = None;
        self.render_claim = None;
        self.acknowledged = false;
    }

    fn invalidate_work(&mut self) {
        self.invalidate_render();
        self.eligible = false;
    }

    pub fn last_publication(&self) -> Option<PublicationResult> { self.last_publication }
    pub fn transport(&self) -> &Q { &self.transport }
    pub fn settings(&self) -> &S { &self.settings }
    pub fn into_services(self) -> S { self.settings }

    /// Mutable work outside the actor invalidates the old renderer receipt.
    /// Only a subsequent actual iteration/pump may qualify readiness again.
    pub fn with_external_access<R>(&mut self, operation: impl FnOnce(&mut S::Access) -> R) -> R
    where S: ExternalServiceAccess {
        self.invalidate_work();
        operation(self.settings.external_access())
    }
    pub fn gate(&self) -> ApplicationGate { self.ingress.gate() }
    pub fn selection(&self) -> Option<controller::Selection> { controller::current_selection(self.tree, &self.engine) }
    pub fn render_request(&self) -> Option<RenderRequest> { self.render }
    fn has_render_claim(&self, claim: &RenderClaim) -> bool {
        self.render == Some(claim.request) && self.render_claim == Some(claim.attempt)
    }

    pub fn acknowledge_render(&mut self, acknowledgement: RendererAcknowledgement) -> bool {
        // Retained external completion contract, only when no host publication owns this request.
        if self.render_claim.is_none() && self.render_target().is_some_and(|target| {
            let request = target.request();
            request.owner == acknowledgement.owner && request.epoch == acknowledgement.epoch && request.id == acknowledgement.id
        }) {
            self.acknowledged = true;
            true
        } else { false }
    }

    /// Current initialization history replayed, pending work scanned and
    /// unheld receive blocked, with the independent current render receipt.
    pub fn ready(&self) -> Option<WorkEpoch> {
        let gate = self.ingress.gate();
        (self.ingress.active() && self.ingress.history_complete() && self.blocked_unheld && self.eligible
            && self.acknowledged && gate.issued == gate.consumed).then_some(self.epoch)
    }

    fn input(&self) -> ReceivedInput<'_> {
        ReceivedInput { command: Command { raw: self.record.command,
            base: ui_events::low_command(self.record.command).map_or(self.record.command, |(base, _)| base),
            modifiers: self.modifiers, argument: self.record.argument }, payload: &self.record.payload }
    }

    fn clear_command(&mut self) {
        self.record.command = 0;
        self.record.argument = 0;
        self.modifiers = 0;
    }

    pub fn step(&mut self, ports: &mut impl IterationPorts<S>) -> Iteration {
        self.blocked_unheld = false;
        let resumed = self.waiting.take();
        let held = resumed.unwrap_or_else(|| ports.held());
        let mut context = (&mut *self, ports);
        let step = ui_events::dispatch_step(&mut context, held,
            |(owner, ports)| resumed.is_none() && ports.service_pending(&mut owner.settings),
            |(owner, _)| match owner.transport.receive_forever() {
                QueueReceive::Blocked => ReceiveStep::Blocked,
                QueueReceive::Returned { status, record } => ReceiveStep::Returned(
                    owner.ingress.receive_record(|| (status, record), &mut owner.record)),
            },
            |(owner, ports), held| {
                if let Some((_, modifiers)) = ui_events::low_command(owner.record.command) {
                    owner.modifiers = modifiers;
                }
                let input = owner.input();
                // Held admission is restricted to the source's two held commands.
                let accepted = ports.accept_received(&input, held);
                accepted && (!held || matches!(input.command.base, 0x837 | 0x838))
            });
        let (owner, ports) = context;
        let work = match step {
            DispatchStep::Blocked => {
                owner.waiting = Some(held);
                owner.blocked_unheld = !held && !owner.settings.busy();
                return Iteration::Blocked { held };
            }
            DispatchStep::Pending => Work::Pending,
            DispatchStep::ReceiveFailed(status) => { owner.clear_command(); Work::ReceiveFailed(status) }
            DispatchStep::Rejected => { owner.clear_command(); Work::Rejected }
            DispatchStep::Accepted => {
                let input = owner.input();
                let command = input.command;
                let selected = if held { None } else { ports.normalize(&input) };
                let controller = selected.map(|action| ControllerStep { action,
                    result: controller::run_picker(action, &owner.picker, owner.tree, &mut owner.engine,
                        &mut owner.visit, owner.tables, &mut owner.settings) });
                Work::Accepted { command, held, controller }
            }
        };
        // The source pumps even after failed receive and pending-only work.
        owner.epoch = WorkEpoch(owner.epoch.0.checked_add(1).expect("application work epoch exhausted"));
        owner.eligible = work.eligible();
        owner.acknowledged = false;
        owner.render_claim = None;
        owner.render = ports.pump(&mut owner.settings, RenderEpoch { owner: owner.render_owner, epoch: owner.epoch }, work)
            .map(|id| RenderRequest { owner: owner.render_owner, epoch: owner.epoch, id });
        Iteration::Pumped { epoch: owner.epoch, work, render: owner.render }
    }
}

impl<Q: ApplicationTransport, S: controller::Services> RenderSession for OrdinaryApplication<'_, Q, S> {
    type RenderSettings = S;
    fn render_owner(&self) -> RenderOwner { self.render_owner }
    fn render_target(&self) -> Option<RenderTarget<'_, S>> {
        if !self.eligible || self.acknowledged || self.waiting == Some(true) { return None; }
        Some(RenderTarget { request: self.render?, tree: self.tree, engine: &self.engine,
            opening: self.visit.opening_pair(self.tree, &self.engine, self.tables), settings: &self.settings })
    }

    fn claim_render(&mut self, request: RenderRequest) -> Option<RenderClaim> {
        if self.render_claim.is_some() || self.render_target()?.request() != request { return None; }
        let attempt = self.next_render_attempt.checked_add(1).expect("render attempt identity exhausted");
        self.next_render_attempt = attempt;
        self.render_claim = Some(attempt);
        Some(RenderClaim { request, attempt })
    }

    fn release_render_claim(&mut self, claim: RenderClaim) -> bool {
        if !self.has_render_claim(&claim) { return false; }
        self.render_claim = None;
        true
    }

    fn acknowledge_claimed_render(&mut self, claim: RenderClaim) -> Option<RendererAcknowledgement> {
        if !self.has_render_claim(&claim) || self.render_target()?.request() != claim.request { return None; }
        self.acknowledged = true;
        let request = claim.request;
        Some(RendererAcknowledgement { owner: request.owner, epoch: request.epoch, id: request.id })
    }
}

impl<Q: ApplicationTransport, S: controller::Services> KeyPublicationSink for OrdinaryApplication<'_, Q, S> {
    fn publish_key(&mut self, publication: KeyPublication) {
        // A posted input cannot resurrect the preceding renderer acknowledgement.
        self.invalidate_render();
        let mut marker = None;
        let status = self.ingress.dispatch(&mut self.transport, &publication.notification_payload(), |value| marker = Some(value));
        if status.is_err() { self.invalidate_work(); }
        self.last_publication = Some(PublicationResult { status, marker });
    }
}
