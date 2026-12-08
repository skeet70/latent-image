//! Ordinary host application FRAME NO handoff. The caller supplies an already
//! confirmed or cancelled picker selection and a separate configuration
//! admission decision. Neither stock picker eligibility nor its message/event
//! transport is claimed by this interface.

use super::{FrameNumber, ModeChange, NumberedSaveOwner, NumberedSaveState, NumberingError, NumberProfile};
use menu_value::{self as value, ChoiceCode, PropertyId, RowToken, ValueTables};
use ordinary_picker::{self as controller, ImageConfigurationPort, ValuePost};
use xm1_property_service::{self as property, PersistedPropertyWriteResult, PropertyWriteOutcome, ValueBits};
use xm1_settings_storage_core::{ProfileSelection, SettingsBackend, SettingsBank, SettingsConfiguration, SettingsStorage, WriteValue};
use xm1_vendor_protocol::{filesystem_catalog::{CatalogError, EntryName, MediaPath}, filesystem_runtime::SectorIo, filesystem_worker::SectorFileWorker,
    playback_browse::MountedPhotoPlayback};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection { Back, Confirmed(RowToken) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionOutcome {
    Back,
    PendingDelivery,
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

/// One mounted application's numbering lifetime. The worker borrow prevents
/// applying a request or reservation to another mount.
pub struct FrameNumberApplication<'w, 'a, I: SectorIo> {
    worker: &'w mut SectorFileWorker<'a, I>,
    numbering: NumberedSaveState,
    pending: Option<PendingRequest>,
}
impl<'w, 'a, I: SectorIo> FrameNumberApplication<'w, 'a, I> {
    /// Cold construction from the already loaded ordinary setting; read-only.
    pub fn open<B, C: SettingsConfiguration>(worker: &'w mut SectorFileWorker<'a, I>, settings: &SettingsStorage<'_, B>,
        configuration: &C, tables: &ValueTables) -> Option<Self> {
        Some(Self { worker, numbering: NumberedSaveState::new(FrameNumber::from_settings(settings, configuration, tables)?), pending: None })
    }

    /// Compare the desired projection to the applied mode, not the prior live
    /// property. A fresh confirmation can recover an earlier refused delivery.
    pub fn submit_selection<B: SettingsBackend, C: SettingsConfiguration>(&mut self, selection: Selection,
        settings: &mut SettingsStorage<'_, B>, configuration: &C, tables: &ValueTables,
    ) -> Result<SelectionOutcome, value::Refusal> {
        let Selection::Confirmed(token) = selection else { return Ok(SelectionOutcome::Back); };
        if self.pending.is_some() { return Ok(SelectionOutcome::PendingDelivery); }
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

    /// PLAY borrows the same mount without rebuilding the numbered save owner.
    pub fn photo_playback(&mut self, directory: MediaPath, initial: Option<&EntryName>) -> Result<MountedPhotoPlayback<'_, 'a, I>, CatalogError> {
        MountedPhotoPlayback::open(self.worker, directory, initial)
    }
}
