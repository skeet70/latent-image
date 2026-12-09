//! One mounted initialized ordinary UI owner. The actor retains its engine
//! and visit, the mount retains its numbering lifetime, and both borrow the
//! same already loaded settings storage. Retained UI and rendering services
//! remain explicit ports.

use super::{NumberPair, read_header_pair, frame_number_delivery::FrameNumberApplication};
use menu_engine::{
    block::RecordAddress,
    engine::{Effect, EngineResult, EngineServices, StageEvent, StageKind, StageNode, UiStateWord},
    frame::{MenuClass, MenuFrameSnapshot, RowToken},
    state::{EngineState, OpenNode, RowState},
    tree::Tree,
};
use menu_value::{self as value, ChoiceCode, PropertyId, ValueTables};
use ordinary_application::{ApplicationTransport, ExternalServiceAccess, Iteration, IterationPorts,
    OrdinaryApplication, PublicationResult, ReceivedInput, RenderClaim, RenderEpoch, RenderOwner, RenderRequest,
    RenderSession, RenderTarget, RendererAcknowledgement, RendererRequestId, Work, WorkEpoch};
use ordinary_picker::{self as controller, picker::{self, PickerAction, PickerNode}};
use ordinary_render::{BoundOutput, JoinError, OrdinaryRenderer, RenderError, ViewSource};
use render_commands::{DrawCommand, SurfaceId, context::{ContextError, DrawBackend, OutputBatch, OutputMode, RenderOutputError, SurfaceFrame},
    producer::RowView, publisher::{CloseState, DrainState, SubmissionError}, raster::{Orientation, OrientationPolicy, RasterError, RgbRaster}};
use xm1_lens_transport::{control_device::KeyPublication, control_types::KeyPublicationSink};
use xm1_power_lifecycle::record_task43_application::{ApplicationDispatcher, ApplicationGate, ApplicationMarker,
    EarlyApplicationBuffer, HistoryReplay, InvalidHistoryCount};
use xm1_property_service::{self as property, PersistedPropertyWriteResult, ReadMode, ValueBits};
use xm1_settings_storage_core::{ProfileSelection, SettingsBank, SettingsConfiguration, SettingsStorage, WriteValue,
    mirror::{BackupDriver, SharedBacking}};
use xm1_vendor_protocol::{filesystem_catalog::MediaPath, filesystem_runtime::SectorIo, filesystem_worker::SectorFileWorker,
    media_parser::MediaFormat, playback_browse::{BrowseError, DecodedPhotoRaster, PhotoRasterIdentity, PhotoSource, SelectedPhotoMember}};

mod capture;
mod movie;
mod startup;
pub use startup::{PreparedMountedSettings, RejectedStartup, StartupReport, StartupSource};
pub use movie::{BoundMovieFrame, MovieRenderError, PresentedMovieFrame, SelectedMovieFrameIdentity};
pub use capture::MountedCapture;
pub use capture::{AppliedQuality, PreparedOutputError, PreparedOutputOutcome};

pub type MountedSettings<'a, D> = SettingsStorage<'a, SharedBacking<'a, D>>;

const IMAGE_SIZE: PropertyId = PropertyId::new(0xf6);

/// Supplies configuration samples and receives admitted posts and assignments.
/// Navigation availability and configuration release remain independent of value posting.
pub trait MountedPickerPort: controller::NavigationServices + controller::ImageConfigurationPort {
    /// Current working chooser cells, sampled at each IMAGE SIZE opening.
    fn image_size_chooser_pair(&self) -> Option<value::ImageSizePair>;
    fn applied_image_size(&self) -> Option<value::ImageSizePair>;
    /// Independently released effective quality and file type for this owner.
    /// Stored property assignment is not a release.
    fn applied_quality(&self) -> Option<AppliedQuality>;
    fn post_value(&mut self, post: controller::ValuePost);
    fn property_written(&mut self, property: PropertyId, choice: ChoiceCode, report: PersistedPropertyWriteResult);
}

pub struct PickerEntry<'t> {
    pub tree: &'t Tree,
    pub tables: &'t ValueTables,
    pub picker: PickerNode,
    pub open: StageEvent,
    pub push: StageEvent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryRefusal {
    MissingFrameProjection,
    WrongStage,
    Navigation(controller::Fault),
    Rejected(StageKind),
    WrongPicker,
    RendererNotFresh,
}

/// A refused entry returns the caller's exact graphics resource owner,
/// including any pre-existing work; it has not been silently adopted.
pub struct RejectedEntry { pub reason: EntryRefusal, pub renderer: OrdinaryRenderer }
impl core::fmt::Debug for RejectedEntry {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RejectedEntry").field("reason", &self.reason).finish_non_exhaustive()
    }
}

struct MountState<'s, 'a, 'w, 'm, 't, I: SectorIo, D, C> {
    storage: &'s mut PreparedMountedSettings<'a, D>,
    frames: FrameNumberApplication<'w, 'm, I>,
    configuration: &'t C,
    tables: &'t ValueTables,
}
struct MountedMenuServices<'s, 'a, 'w, 'm, 't, I: SectorIo, D, C, P> {
    mount: MountState<'s, 'a, 'w, 'm, 't, I, D, C>,
    port: P,
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P> MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P> {
    fn read(&self, id: PropertyId) -> ChoiceCode {
        ChoiceCode::new(property::read_property(self.mount.storage.storage(), self.mount.configuration,
            property::PropertyId::decode(u32::from(id.get())).unwrap(), SettingsBank::Active, ReadMode::Live,
            ProfileSelection::Current).get())
    }
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> EngineServices
    for MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P> {
    fn perform(&mut self, state: &EngineState, effect: Effect) { self.port.perform(state, effect); }
    fn availability(&mut self, state: &EngineState, class: MenuClass, token: RowToken) -> RowState {
        self.port.availability(state, class, token)
    }
    fn initial_row(&mut self, state: &EngineState, kind: StageKind, node: StageNode, class: MenuClass) -> Option<RowToken> {
        if self.mount.tables.image_size_rule().is_some_and(|rule| class.get() == u32::from(rule.size_property.get())) {
            self.port.image_size_chooser_pair().and_then(|pair| self.mount.tables.image_size_token(pair))
                .map(|token| RowToken::new(token.get()))
        } else { self.port.initial_row(state, kind, node, class) }
    }
    fn memory_word(&mut self, address: u32) -> u32 { self.port.memory_word(address) }
    fn open_node(&mut self, record: RecordAddress) -> OpenNode { self.port.open_node(record) }
    fn record_address(&mut self, node: OpenNode) -> RecordAddress { self.port.record_address(node) }
    fn live_snapshot(&mut self, state: &EngineState) -> MenuFrameSnapshot { self.port.live_snapshot(state) }
    fn ui_state(&mut self) -> UiStateWord { self.port.ui_state() }
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> value::Settings
    for MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P> {
    fn write(&mut self, id: PropertyId, choice: ChoiceCode) {
        let report = property::write_persisted_property(self.mount.storage.storage_mut(), self.mount.configuration,
            property::PropertyId::decode(u32::from(id.get())).unwrap(), WriteValue::Value(ValueBits::new(choice.get())),
            SettingsBank::Active, ProfileSelection::Current);
        self.port.property_written(id, choice, report);
    }
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> controller::ImageConfigurationPort
    for MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P> {
    fn value_effects(&mut self, commit: &value::Commit) { self.port.value_effects(commit); }
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> controller::NavigationServices
    for MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P> {
    fn special_post(&mut self, event: StageEvent, previous: Option<controller::Selection>, state: &EngineState) {
        self.port.special_post(event, previous, state);
    }
    fn busy(&mut self) -> bool { self.port.busy() }
    fn router_continuation(&mut self, result: EngineResult) -> picker::RouterResult { self.port.router_continuation(result) }
    fn notify(&mut self, code: picker::NotifyCode) { self.port.notify(code); }
    fn read_word(&mut self, cell: picker::WordCell) -> u32 { self.port.read_word(cell) }
    fn write_word(&mut self, cell: picker::WordCell, word: u32) { self.port.write_word(cell, word); }
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> controller::Services
    for MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P> {
    fn read_live(&mut self, property: PropertyId) -> ChoiceCode { self.read(property) }
    fn value_allowed(&mut self, mode: controller::ValueMode, selection: controller::Selection) -> bool {
        // On the X-M1 IMAGE SIZE route the first (mode 3) query succeeds
        // without inspecting the token. No later query decides this post.
        mode == controller::ValueMode::Three && selection.class.get() == u32::from(IMAGE_SIZE.get())
    }
    fn post_value(&mut self, post: controller::ValuePost) { self.port.post_value(post); }
    fn dispatch_value(&mut self, post: controller::ValuePost) -> Result<(), value::Refusal> {
        controller::consume_value(self.mount.tables, post, self)
    }
}
impl<'s, 'a, 'w, 'm, 't, I: SectorIo, D, C, P> ExternalServiceAccess
    for MountedMenuServices<'s, 'a, 'w, 'm, 't, I, D, C, P> {
    type Access = Self;
    fn external_access(&mut self) -> &mut Self::Access { self }
}

struct IterationBridge<'p, T>(&'p mut T);
impl<I: SectorIo, D, C, P, T: IterationPorts<P>> IterationPorts<MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P>> for IterationBridge<'_, T> {
    fn initial_render(&mut self, settings: &mut MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P>, epoch: RenderEpoch) -> Option<RendererRequestId> {
        self.0.initial_render(&mut settings.port, epoch)
    }
    fn held(&mut self) -> bool { self.0.held() }
    fn service_pending(&mut self, settings: &mut MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P>) -> bool {
        self.0.service_pending(&mut settings.port)
    }
    fn accept_received(&mut self, input: &ReceivedInput<'_>, held: bool) -> bool { self.0.accept_received(input, held) }
    fn normalize(&mut self, input: &ReceivedInput<'_>) -> Option<PickerAction> { self.0.normalize(input) }
    fn pump(&mut self, settings: &mut MountedMenuServices<'_, '_, '_, '_, '_, I, D, C, P>, epoch: RenderEpoch, work: Work) -> Option<RendererRequestId> {
        self.0.pump(&mut settings.port, epoch, work)
    }
}

/// The public owner never lends its replaceable actor, numbering or storage
/// slots. Ports receive only retained services, not the mounted service bundle.
pub struct MountedOrdinaryApplication<'s, 'a, 'w, 'm, 't, Q, I: SectorIo, D, C, P> {
    actor: OrdinaryApplication<'t, Q, MountedMenuServices<'s, 'a, 'w, 'm, 't, I, D, C, P>>,
    renderer: OrdinaryRenderer,
}
impl<'s, 'a, 'w, 'm, 't, Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>
    MountedOrdinaryApplication<'s, 'a, 'w, 'm, 't, Q, I, D, C, P> {
    /// An initialized picker requires the storage owner's admitted startup.
    /// No device cold boot is inferred.
    pub fn open_picker(storage: &'s mut PreparedMountedSettings<'a, D>, worker: &'w mut SectorFileWorker<'m, I>,
        configuration: &'t C, entry: PickerEntry<'t>, port: P, history: EarlyApplicationBuffer<'t>,
        dispatcher: ApplicationDispatcher, transport: Q, renderer: OrdinaryRenderer, iteration: &mut impl IterationPorts<P>) -> Result<Self, RejectedEntry> {
        if !renderer.is_fresh() { return Err(RejectedEntry { reason: EntryRefusal::RendererNotFresh, renderer }); }
        match Self::initialize_actor(storage, worker, configuration, entry, port, history, dispatcher, transport, iteration) {
            Ok(actor) => Ok(Self { actor, renderer }),
            Err(reason) => Err(RejectedEntry { reason, renderer }),
        }
    }

    fn initialize_actor(storage: &'s mut PreparedMountedSettings<'a, D>, worker: &'w mut SectorFileWorker<'m, I>,
        configuration: &'t C, entry: PickerEntry<'t>, port: P, history: EarlyApplicationBuffer<'t>,
        dispatcher: ApplicationDispatcher, transport: Q, iteration: &mut impl IterationPorts<P>)
        -> Result<OrdinaryApplication<'t, Q, MountedMenuServices<'s, 'a, 'w, 'm, 't, I, D, C, P>>, EntryRefusal> {
        if StageKind::parse(entry.open.kind) != Some(StageKind::Open) || StageKind::parse(entry.push.kind) != Some(StageKind::Push) {
            return Err(EntryRefusal::WrongStage);
        }
        let rule = entry.tables.image_size_rule().ok_or(EntryRefusal::WrongPicker)?;
        if rule.size_property != IMAGE_SIZE || entry.picker.property.0 != IMAGE_SIZE.get()
            || property::PropertyId::decode(u32::from(rule.aspect_property.get())).is_none() {
            return Err(EntryRefusal::WrongPicker);
        }
        let frames = FrameNumberApplication::open(worker, storage.storage(), configuration, entry.tables).ok_or(EntryRefusal::MissingFrameProjection)?;
        let mut services = MountedMenuServices { mount: MountState { storage, frames, configuration, tables: entry.tables }, port };
        let mut engine = EngineState::EMPTY;
        let mut visit = controller::ImageSizeVisit::default();
        for (kind, event) in [(StageKind::Open, entry.open), (StageKind::Push, entry.push)] {
            let result = controller::consume_stage(entry.tree, &mut engine, &mut visit, event, entry.tables, &mut services)
                .map_err(EntryRefusal::Navigation)?;
            if result != EngineResult::Accepted { return Err(EntryRefusal::Rejected(kind)); }
        }
        if controller::current_selection(entry.tree, &engine)
            .is_none_or(|selection| selection.class.get() != u32::from(rule.size_property.get())) {
            return Err(EntryRefusal::WrongPicker);
        }
        Ok(OrdinaryApplication::from_initialized(history, dispatcher, transport, services,
            entry.tree, entry.tables, entry.picker, engine, visit, &mut IterationBridge(iteration)))
    }

    pub fn install_default(&mut self) { self.actor.install_default(); }
    pub fn replay_history(&mut self, marker: impl FnMut(ApplicationMarker)) -> Result<HistoryReplay, InvalidHistoryCount> {
        self.actor.replay_history(marker)
    }
    pub fn step(&mut self, iteration: &mut impl IterationPorts<P>) -> Iteration { self.actor.step(&mut IterationBridge(iteration)) }
    pub fn ready(&self) -> Option<WorkEpoch> { self.actor.ready() }
    pub fn selection(&self) -> Option<controller::Selection> { self.actor.selection() }
    pub fn render_request(&self) -> Option<RenderRequest> { self.actor.render_request() }
    pub fn gate(&self) -> ApplicationGate { self.actor.gate() }
    pub fn last_publication(&self) -> Option<PublicationResult> { self.actor.last_publication() }
    pub fn transport(&self) -> &Q { self.actor.transport() }
    pub fn retained_port(&self) -> &P { &self.actor.settings().port }
    pub fn settings(&self) -> &MountedSettings<'a, D> { self.actor.settings().mount.storage.storage() }
    pub fn startup_report(&self) -> StartupReport { self.actor.settings().mount.storage.report() }
    pub fn profile_pair(&self) -> NumberPair { read_header_pair(self.settings().backend_ref()) }

    /// Consume the ordinary admission's two direct stored assignments in
    /// order. Applied configuration remains the retained port's decision.
    pub fn store_quality(&mut self, admitted: controller::quality::AdmittedPost) -> Result<(), value::Refusal> {
        self.actor.with_external_access(|services| {
            controller::quality::resolve_direct(services.mount.tables, admitted)?.write_to(services);
            Ok(())
        })
    }

    /// PLAY borrows the same worker and completed-save selection.
    pub fn with_photo_playback<R>(&mut self, operation: impl for<'op> FnOnce(&mut xm1_vendor_protocol::playback_browse::MountedPhotoPlayback<'op, 'm, I>) -> R)
        -> Result<R, xm1_vendor_protocol::playback_browse::DcfError> {
        self.actor.with_external_access(|services| {
            Ok(operation(&mut services.mount.frames.photo_playback()?))
        })
    }

    /// A trusted software decoder receives only the admitted member, not the
    /// mount's mutable PLAY cursor. Its explicit raster is separate from menu readiness.
    pub fn render_selected_photo<F: DecodedPhotoRaster, E>(
        &mut self, path: &MediaPath, source: PhotoSource, mode: OutputMode, policy: OrientationPolicy,
        decode: impl for<'op> FnOnce(SelectedPhotoMember<'op, 'm, I>) -> Result<F, E>,
    ) -> Result<BoundPhoto, PhotoRenderError<E>> {
        self.renderer.require_raster(mode).map_err(|error| PhotoRenderError::Render(RenderOutputError::Context(error)))?;
        let (frame, identity) = self.with_photo_playback(|play| {
            let member = play.admit_member(path).map_err(PhotoRenderError::Selection)?;
            let (path, object, bytes) = (*member.path(), member.object(), member.initialized_bytes());
            if !matches!((source, member.format()), (PhotoSource::Full, MediaFormat::Jpeg) | (PhotoSource::Embedded, MediaFormat::Raf)) {
                return Err(PhotoRenderError::UnsupportedSource);
            }
            let frame = decode(member).map_err(PhotoRenderError::Decode)?;
            let identity = frame.identity();
            let range_matches = match (source, identity.embedded) {
                (PhotoSource::Full, None) => true,
                (PhotoSource::Embedded, Some(range)) => range.bytes > 0 &&
                    u64::from(range.offset) + u64::from(range.bytes) <= bytes,
                _ => false,
            };
            if identity.path != path || identity.object != object || identity.source != source || !range_matches {
                return Err(PhotoRenderError::Identity);
            }
            Ok((frame, identity))
        }).map_err(|error| PhotoRenderError::Selection(error.into()))??;
        let (width, height) = identity.dimensions;
        let orientation = policy.resolve(identity.metadata_orientation).map_err(PhotoRenderError::Raster)?;
        let raster = RgbRaster::new(u32::from(width), u32::from(height), frame.rgb8()).map_err(PhotoRenderError::Raster)?.oriented(orientation);
        let batch = self.renderer.render_raster(mode, raster).map_err(PhotoRenderError::Render)?;
        Ok(BoundPhoto { owner: self.actor.render_owner(), identity, orientation, batch })
    }

    pub fn submit_photo_member<E>(&mut self, photo: &BoundPhoto, member: SurfaceFrame,
        submit: impl FnOnce(SurfaceAttachment, &[u8]) -> Result<(), SubmissionError<E>>,
    ) -> Result<Result<(), SubmissionError<E>>, JoinError> {
        self.submit_media_member(photo.owner, photo.batch, member, submit)
    }

    pub fn acknowledge_photo_member(&mut self, photo: &BoundPhoto, attachment: SurfaceAttachment)
        -> Result<Option<PresentedPhoto>, JoinError> {
        Ok(self.acknowledge_media_member(photo.owner, photo.batch, attachment)?
            .map(|output| PresentedPhoto { identity: photo.identity, orientation: photo.orientation, batch: output.batch }))
    }

    pub fn cancel_photo(&mut self, photo: &BoundPhoto) -> Result<(), JoinError> {
        self.cancel_media(photo.owner, photo.batch)
    }

    fn submit_media_member<E>(&mut self, owner: RenderOwner, batch: OutputBatch, member: SurfaceFrame,
        submit: impl FnOnce(SurfaceAttachment, &[u8]) -> Result<(), SubmissionError<E>>,
    ) -> Result<Result<(), SubmissionError<E>>, JoinError> {
        if owner != self.actor.render_owner() { return Err(JoinError::ForeignOwner); }
        self.renderer.submit_raster_member(batch, member, |member, bytes| submit(SurfaceAttachment { owner, member }, bytes))
    }
    fn acknowledge_media_member(&mut self, owner: RenderOwner, batch: OutputBatch, attachment: SurfaceAttachment)
        -> Result<Option<render_commands::context::OutputPresented>, JoinError> {
        if owner != self.actor.render_owner() || attachment.owner != owner { return Err(JoinError::ForeignOwner); }
        self.renderer.acknowledge_raster_member(batch, attachment.member)
    }
    fn cancel_media(&mut self, owner: RenderOwner, batch: OutputBatch) -> Result<(), JoinError> {
        if owner != self.actor.render_owner() { return Err(JoinError::ForeignOwner); }
        self.renderer.cancel_raster(batch)
    }

    pub fn render_output<'assets, V: ViewSource<'assets, MountedSettings<'a, D>>, B: DrawBackend>(
        &mut self, mode: OutputMode, view: &mut V,
        rows: &mut [RowView<'assets>], commands: &mut [DrawCommand<'assets>], backend: &mut B,
    ) -> Result<BoundOutput, RenderError<V::Error, B::Error>> {
        self.renderer.render(&mut MountedRenderSession(&mut self.actor), mode, view, rows, commands, backend)
    }
    pub fn submit_render_member<E>(&mut self, member: SurfaceFrame,
        submit: impl FnOnce(SurfaceAttachment, &[u8]) -> Result<(), SubmissionError<E>>,
    ) -> Result<Result<(), SubmissionError<E>>, JoinError> {
        let owner = self.actor.render_owner();
        self.renderer.submit_member(&MountedRenderSession(&mut self.actor), member,
            |member, bytes| submit(SurfaceAttachment { owner, member }, bytes))
    }
    pub fn acknowledge_render_member(&mut self, attachment: SurfaceAttachment)
        -> Result<Option<RendererAcknowledgement>, JoinError> {
        if attachment.owner != self.actor.render_owner() { return Err(JoinError::ForeignOwner); }
        self.renderer.acknowledge(&mut MountedRenderSession(&mut self.actor), attachment.member)
    }
    pub fn cancel_render(&mut self) -> Result<(), JoinError> {
        self.renderer.cancel(&mut MountedRenderSession(&mut self.actor))
    }
    /// Consume normal work access and close the exact bound graphics owner.
    /// This is not the independent settings Close barrier or a physical Off.
    pub fn begin_retirement(mut self) -> RetiringMountedApplication<'s, 'a, 'w, 'm, 't, Q, I, D, C, P> {
        self.renderer.close();
        RetiringMountedApplication { actor: self.actor, renderer: self.renderer }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhotoRenderError<E> {
    Selection(BrowseError), UnsupportedSource, Decode(E), Identity, Raster(RasterError), Render(RenderOutputError<RasterError>),
}

#[derive(Debug, Eq, PartialEq)]
pub struct BoundPhoto { owner: RenderOwner, identity: PhotoRasterIdentity, orientation: Orientation, batch: OutputBatch }
impl BoundPhoto {
    pub const fn identity(&self) -> PhotoRasterIdentity { self.identity }
    pub const fn orientation(&self) -> Orientation { self.orientation }
    pub const fn rendered_dimensions(&self) -> (u32, u32) {
        self.orientation.dimensions(self.identity.dimensions.0 as u32, self.identity.dimensions.1 as u32)
    }
    pub const fn batch(&self) -> OutputBatch { self.batch }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PresentedPhoto { identity: PhotoRasterIdentity, orientation: Orientation, batch: OutputBatch }
impl PresentedPhoto {
    pub const fn identity(&self) -> PhotoRasterIdentity { self.identity }
    pub const fn orientation(&self) -> Orientation { self.orientation }
    pub const fn rendered_dimensions(&self) -> (u32, u32) {
        self.orientation.dimensions(self.identity.dimensions.0 as u32, self.identity.dimensions.1 as u32)
    }
    pub const fn batch(&self) -> OutputBatch { self.batch }
}

/// Identity issued only in the actual validated presentation callback. The
/// external presenter retains it if scanout may have acquired the frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceAttachment { owner: RenderOwner, member: SurfaceFrame }
impl SurfaceAttachment {
    pub const fn member(self) -> SurfaceFrame { self.member }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetirementBlocker { GraphicsPending, NumberedSaveOutstanding }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetachmentError { ForeignOwner, WrongSurface, Graphics(ContextError) }

/// Only the actual renderer's matching detachment/retained buffers remain
/// accessible; normal actor, capture, render and numbering access is fenced.
#[must_use]
pub struct RetiringMountedApplication<'s, 'a, 'w, 'm, 't, Q, I: SectorIo, D, C, P> {
    actor: OrdinaryApplication<'t, Q, MountedMenuServices<'s, 'a, 'w, 'm, 't, I, D, C, P>>,
    renderer: OrdinaryRenderer,
}

impl<'s, 'a, 'w, 'm, 't, Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>
    RetiringMountedApplication<'s, 'a, 'w, 'm, 't, Q, I, D, C, P> {
    pub fn close_state(&self) -> CloseState { self.renderer.close_state() }
    pub fn drain_state(&self) -> DrainState { self.renderer.drain_state() }
    /// The external presenter reports actual detachment of this whole surface,
    /// including pending submissions, with its retained attachment identity.
    pub fn acknowledge_detached(&mut self, surface: SurfaceId, attachment: SurfaceAttachment) -> Result<CloseState, DetachmentError> {
        if attachment.owner != self.actor.render_owner() { return Err(DetachmentError::ForeignOwner); }
        if attachment.member.surface != surface { return Err(DetachmentError::WrongSurface); }
        self.renderer.acknowledge_detached_member(attachment.member).map_err(DetachmentError::Graphics)
    }
    pub fn reclaim(&mut self, surface: SurfaceId) -> Result<[&'static mut [u8]; 2], ContextError> { self.renderer.release(surface) }
    /// Refusal returns the same owner, including its unresolved worker borrow.
    pub fn try_finish(self) -> Result<&'s mut PreparedMountedSettings<'a, D>, (Self, RetirementBlocker)> {
        if self.renderer.close_state() != CloseState::Released { return Err((self, RetirementBlocker::GraphicsPending)); }
        if self.actor.settings().mount.frames.has_outstanding_numbered_save() {
            return Err((self, RetirementBlocker::NumberedSaveOutstanding));
        }
        let MountedMenuServices { mount, .. } = self.actor.into_services();
        let MountState { storage, frames, .. } = mount;
        drop(frames);
        Ok(storage)
    }
}

struct MountedRenderSession<'r, 's, 'a, 'w, 'm, 't, Q, I: SectorIo, D, C, P>(
    &'r mut OrdinaryApplication<'t, Q, MountedMenuServices<'s, 'a, 'w, 'm, 't, I, D, C, P>>);

impl<'a, Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> RenderSession
    for MountedRenderSession<'_, '_, 'a, '_, '_, '_, Q, I, D, C, P> {
    type RenderSettings = MountedSettings<'a, D>;
    fn render_owner(&self) -> RenderOwner { self.0.render_owner() }
    fn render_target(&self) -> Option<RenderTarget<'_, Self::RenderSettings>> {
        self.0.render_target().map(|target| target.map_settings(|services| services.mount.storage.storage()))
    }
    fn claim_render(&mut self, request: RenderRequest) -> Option<RenderClaim> { self.0.claim_render(request) }
    fn release_render_claim(&mut self, claim: RenderClaim) -> bool { self.0.release_render_claim(claim) }
    fn acknowledge_claimed_render(&mut self, claim: RenderClaim) -> Option<RendererAcknowledgement> {
        self.0.acknowledge_claimed_render(claim)
    }
}
impl<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort> KeyPublicationSink
    for MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P> {
    fn publish_key(&mut self, publication: KeyPublication) { self.actor.publish_key(publication); }
}
