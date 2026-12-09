//! Mounted ordinary FRAME NO confirmation and independent configuration
//! admission. Stock menu eligibility and transport remain separate.

use super::{FrameNumber, ModeChange, NumberedSaveOwner, NumberedSaveState, NumberingError, NumberProfile,
    PreparedMember, PreparedMemberOutcome, PreparedPairOutcome, PreparedPairState, SelectedPath};
use super::capture_save::{CaptureError, CaptureSaveObservation, CaptureTransaction};
use menu_value::{self as value, ChoiceCode, PropertyId, RowToken, ValueTables};
use ordinary_picker::{self as controller, picker, ImageConfigurationPort, ValuePost};
use xm1_property_service::{self as property, PersistedPropertyWriteResult, PropertyWriteOutcome, ValueBits};
use xm1_settings_storage_core::{ProfileSelection, SettingsBackend, SettingsBank, SettingsConfiguration, SettingsStorage, WriteValue};
use xm1_develop_save::{SaveRequest, Services};
use xm1_save_file_machine::machine::WorkerCompletion;
use xm1_save_portable::{contract::{DescriptorBank, RawStatus}, session::SessionContext};
use xm1_vendor_protocol::{filesystem_catalog::MediaPath, filesystem_runtime::SectorIo,
    filesystem_worker::{completion::MediaReport, PlaybackDispatchOwner, SectorFileWorker},
    playback_browse::{self, BrowseError, ConsumedPhoto, DcfError, DcfObjectKey, MountedPhotoPlayback, PhotoReadOperation, PhotoSource}};

#[path = "frame_number_picker.rs"]
mod ui;
pub use ui::{PickerEffect, PickerOpen, PickerPolicy};
use ui::{Confirmation, FrameNumberPicker};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerFault { Navigation(controller::Fault), MissingProjection, Value(value::Refusal) }
impl From<controller::Fault> for PickerFault {
    fn from(fault: controller::Fault) -> Self { Self::Navigation(fault) }
}
impl From<value::Refusal> for PickerFault {
    fn from(fault: value::Refusal) -> Self { Self::Value(fault) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickerResult {
    pub route: picker::Outcome,
    pub highlighted: Option<FrameNumber>,
    pub selection: Option<SelectionOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionOutcome {
    Back,
    Property { persistence: PersistedPropertyWriteResult, queued: Option<FrameNumber> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission { Accepted, Rejected }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryOutcome {
    NoPending,
    Rejected(FrameNumber),
    Accepted { mode: FrameNumber, change: Result<ModeChange, NumberingError> },
}

struct PendingRequest(FrameNumber);

struct Assignment<'s, 'a, B, C> {
    settings: &'s mut SettingsStorage<'a, B>,
    configuration: &'s C,
    report: Option<PersistedPropertyWriteResult>,
    tables: &'s ValueTables,
    applied: FrameNumber,
    queued: Option<FrameNumber>,
}
impl<B: SettingsBackend, C: SettingsConfiguration> value::Settings for Assignment<'_, '_, B, C> {
    fn write(&mut self, property: PropertyId, choice: ChoiceCode) {
        self.report = Some(property::write_persisted_property(self.settings, self.configuration,
            property::PropertyId::decode(u32::from(property.get())).unwrap(), WriteValue::Value(ValueBits::new(choice.get())),
            SettingsBank::Active, ProfileSelection::Current));
    }
}
impl<B: SettingsBackend, C: SettingsConfiguration> ImageConfigurationPort for Assignment<'_, '_, B, C> {
    fn value_effects(&mut self, _: &value::Commit) {
        // Body-write refusal does not roll back a live assignment.
        if self.report.unwrap().property.assignment == PropertyWriteOutcome::Assigned {
            self.queued = FrameNumber::from_settings(self.settings, self.configuration, self.tables)
                .filter(|mode| *mode != self.applied);
        }
    }
}

pub struct CaptureInspection<'r, A, C> {
    pub issuer: &'r PlaybackDispatchOwner,
    pub source: PhotoSource,
    pub scratch: &'r mut [u8],
    pub admit: A,
    pub consume: C,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureInspectionOutcome {
    NotAttempted,
    Inspected(Result<ConsumedPhoto, BrowseError>),
}

#[derive(Debug)]
pub struct CapturePlaybackObservation {
    pub capture: CaptureSaveObservation,
    pub inspection: CaptureInspectionOutcome,
}

/// One mounted application's numbering lifetime. The worker borrow prevents
/// applying a request or reservation to another mount.
pub struct FrameNumberApplication<'w, 'a, I: SectorIo> {
    worker: &'w mut SectorFileWorker<'a, I>,
    numbering: NumberedSaveState,
    pending: Option<PendingRequest>,
    picker: FrameNumberPicker,
    playback_key: Option<DcfObjectKey>,
}
impl<'w, 'a, I: SectorIo> FrameNumberApplication<'w, 'a, I> {
    /// Cold construction from the already loaded ordinary setting; read-only.
    pub fn open<B, C: SettingsConfiguration>(worker: &'w mut SectorFileWorker<'a, I>, settings: &SettingsStorage<'_, B>,
        configuration: &C, tables: &ValueTables) -> Option<Self> {
        Some(Self { worker, numbering: NumberedSaveState::new(FrameNumber::from_settings(settings, configuration, tables)?),
            pending: None, picker: FrameNumberPicker::new(), playback_key: None })
    }

    pub fn open_picker<B, C: SettingsConfiguration>(&mut self, settings: &SettingsStorage<'_, B>, configuration: &C,
        tables: &ValueTables, policy: PickerPolicy, mut effects: impl FnMut(PickerEffect)) -> Result<PickerOpen, PickerFault> {
        if policy.busy || self.pending.is_some() { return Ok(PickerOpen::Busy); }
        if let Some(highlighted) = self.picker.highlighted() { return Ok(PickerOpen::AlreadyOpen(highlighted)); }
        let desired = FrameNumber::from_settings(settings, configuration, tables).ok_or(PickerFault::MissingProjection)?;
        Ok(self.picker.open(desired, policy, &mut effects)?)
    }

    pub fn picker_key<B: SettingsBackend, C: SettingsConfiguration>(&mut self, action: picker::PickerAction,
        settings: &mut SettingsStorage<'_, B>, configuration: &C, tables: &ValueTables, mut policy: PickerPolicy,
        mut effects: impl FnMut(PickerEffect)) -> Result<PickerResult, PickerFault> {
        policy.busy |= self.pending.is_some();
        let (route, confirmation) = self.picker.key(action, policy, &mut effects)?;
        let selection = match confirmation {
            Confirmation::None => None,
            Confirmation::Back => Some(SelectionOutcome::Back),
            Confirmation::Confirmed(token) => Some(self.commit_confirmed(token, settings, configuration, tables)?),
        };
        Ok(PickerResult { route, highlighted: self.picker.highlighted(), selection })
    }

    fn commit_confirmed<B: SettingsBackend, C: SettingsConfiguration>(&mut self, token: RowToken,
        settings: &mut SettingsStorage<'_, B>, configuration: &C, tables: &ValueTables,
    ) -> Result<SelectionOutcome, value::Refusal> {
        let mut assignment = Assignment { settings, configuration, tables, applied: self.numbering.mode, report: None, queued: None };
        controller::consume_value(tables, ValuePost { property: FrameNumber::PROPERTY, token }, &mut assignment)?;
        let persistence = assignment.report.unwrap();
        let queued = assignment.queued;
        self.pending = queued.map(PendingRequest);
        Ok(SelectionOutcome::Property { persistence, queued })
    }

    /// Consume once, including rejection or lower-level refusal.
    pub fn deliver<P: NumberProfile>(&mut self, admission: Admission, profile: &mut P,
    ) -> DeliveryOutcome {
        let Some(PendingRequest(mode)) = self.pending.take() else { return DeliveryOutcome::NoPending; };
        match admission {
            Admission::Rejected => DeliveryOutcome::Rejected(mode),
            Admission::Accepted => DeliveryOutcome::Accepted { mode, change: self.numbering.owner(self.worker, profile).apply_configuration_inner(mode) },
        }
    }

    /// Reborrow the same applied mode, known pair and outstanding reservation.
    pub fn numbering_owner<'b, P: NumberProfile>(&'b mut self, profile: &'b mut P) -> NumberedSaveOwner<'b, 'a, I, P, &'b mut NumberedSaveState> {
        self.numbering.owner(self.worker, profile)
    }

    pub(crate) fn has_outstanding_numbered_save(&self) -> bool { self.worker.has_outstanding_numbered_save() }

    /// PLAY borrows the same mount without rebuilding the numbered save owner.
    pub fn photo_playback(&mut self) -> Result<MountedPhotoPlayback<'_, 'a, I>, DcfError> {
        MountedPhotoPlayback::open(self.worker, &mut self.playback_key)
    }

    pub(crate) fn inspect_movie<'op>(&'op mut self, browse: &'op playback_browse::MovieBrowse)
        -> Result<playback_browse::SelectedMovie<'op, I>, BrowseError> {
        let (catalog, files) = self.worker.file_context();
        browse.inspect_current(catalog, files, &mut [0; 64])
    }

    pub(crate) fn save_capture<K: PartialEq, P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, transaction: &mut CaptureTransaction<'_, '_, '_, K>, profile: &mut P,
        context: &mut C, report: R, cached_status: RawStatus,
    ) -> Result<CaptureSaveObservation, CaptureError> {
        let capture = transaction.save(&mut self.numbering_owner(profile), context, report, cached_status)?;
        if let Some(saved) = Self::completed_path(&capture) {
            self.remember_saved_path(saved.as_str());
        }
        Ok(capture)
    }

    pub(crate) fn save_prepared_single<'s, P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport)>(
        &mut self, profile: &mut P, selected: &'s SelectedPath, member: PreparedMember<'s, '_, C>, raw: bool, report: R,
    ) -> Result<PreparedMemberOutcome<'s>, NumberingError> {
        let (kind, bank, extension) = if raw { (SaveRequest::Raw, DescriptorBank::BANK2, b".RAF") }
            else { (SaveRequest::Primary, DescriptorBank::BANK0, b".JPG") };
        let (session, result) = self.numbering_owner(profile).save_prepared(selected, member.buffers, member.context,
            report, kind, bank, member.variant, member.cached_status)?;
        let outcome = PreparedMemberOutcome { session, result };
        if outcome.written(&selected.member_name(extension)) {
            self.remember_saved_path(outcome.session.saved_path().expect("completed prepared member path"));
        }
        Ok(outcome)
    }

    /// Only a completed prepared group becomes the next PLAY selection. A
    /// written primary of an incomplete group does not displace the prior key.
    pub fn save_prepared_pair<'s, P: NumberProfile, C1: Services + SessionContext, C2: Services + SessionContext,
        R: FnMut(MediaReport)>(&mut self, profile: &mut P, selected: &'s SelectedPath,
        primary: PreparedMember<'s, '_, C1>, raw: PreparedMember<'s, '_, C2>, report: R,
    ) -> Result<PreparedPairOutcome<'s>, NumberingError> {
        let outcome = self.numbering_owner(profile).save_prepared_pair(selected, primary, raw, report)?;
        if outcome.state == PreparedPairState::Complete {
            self.remember_saved_path(outcome.primary.session.saved_path().expect("complete prepared primary path"));
        }
        Ok(outcome)
    }

    fn remember_saved_path(&mut self, saved: &str) {
        // The numbered save constructs its closed path from the validated reserve.
        let path = MediaPath::parse(saved).expect("numbered saved path");
        self.playback_key = Some(DcfObjectKey::from_photo_path(&path).expect("numbered DCF photo path"));
    }

    /// Explicit post-save inspection on this mount. A reader refusal is not a
    /// save refusal and does not make the written capture retryable.
    pub fn save_and_consume_capture<K: PartialEq, P: NumberProfile, C: Services + SessionContext, R: FnMut(MediaReport),
        A: FnMut(PhotoReadOperation) -> bool, F: FnMut(&[u8])>(
        &mut self, transaction: &mut CaptureTransaction<'_, '_, '_, K>, profile: &mut P,
        context: &mut C, report: R, cached_status: RawStatus, inspection: CaptureInspection<'_, A, F>,
    ) -> Result<CapturePlaybackObservation, CaptureError> {
        let capture = self.save_capture(transaction, profile, context, report, cached_status)?;
        let inspection = self.inspect_completed_capture(&capture, inspection);
        Ok(CapturePlaybackObservation { capture, inspection })
    }

    fn completed_path(capture: &CaptureSaveObservation) -> Option<&super::capture_save::SavedPath> {
        if capture.result != Ok(0) || capture.completion != Some(0)
            || !matches!(capture.last_completion, Some(WorkerCompletion::Closed(reply)) if reply.status == 0)
            || capture.registered || capture.handle.is_some() || capture.cancel_finished {
            return None;
        }
        capture.saved_path.as_ref()
    }

    fn inspect_completed_capture(&mut self, capture: &CaptureSaveObservation,
        inspection: CaptureInspection<'_, impl FnMut(PhotoReadOperation) -> bool, impl FnMut(&[u8])>,
    ) -> CaptureInspectionOutcome {
        let Some(saved) = Self::completed_path(capture) else { return CaptureInspectionOutcome::NotAttempted; };
        let result = MediaPath::parse(saved.as_str()).map_err(BrowseError::Catalog).and_then(|path|
            playback_browse::consume_photo_path(self.worker, &path, inspection.issuer, inspection.source,
                inspection.scratch, inspection.admit, inspection.consume));
        CaptureInspectionOutcome::Inspected(result)
    }
}
