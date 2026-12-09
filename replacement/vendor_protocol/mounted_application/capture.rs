use super::{MountState, MountedOrdinaryApplication, MountedPickerPort};
use crate::{HeaderNumberProfile, capture_save::{CaptureAdmission, CaptureError, CaptureOutputLease, CapturePhase,
    ordinary::{OrdinaryCapture, OrdinaryDevelopPort, OutputRequest}}, frame_number_delivery::{CaptureInspection, CapturePlaybackObservation}};
use ordinary_application::ApplicationTransport;
use xm1_develop_save::Services;
use menu_value::{self as value, Column, ConversionMode, ImageSizePair, PropertyId};
use xm1_power_lifecycle::capture_output_settings::{self as output, EffectiveCode, EffectiveSettings, ModeAvailability,
    OrdinaryJpegOutput, OutputInput, OutputProperty, OutputTuple};
use xm1_property_service::{self as property, ReadMode};
use xm1_save_portable::{contract::RawStatus, session::SessionContext};
use xm1_settings_storage_core::{SettingsConfiguration, SettingsBank, ProfileSelection, mirror::{BackupDriver, NumberField, NumberFieldOutcome}};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::completion::MediaReport, playback_browse::PhotoReadOperation};

struct AppliedSettings<'r, 's, 'a, 'w, 'm, 't, I: SectorIo, D, C> {
    mount: &'r MountState<'s, 'a, 'w, 'm, 't, I, D, C>,
    applied: ImageSizePair,
}
impl<I: SectorIo, D: BackupDriver, C: SettingsConfiguration> EffectiveSettings for AppliedSettings<'_, '_, '_, '_, '_, '_, I, D, C> {
    fn effective(&mut self, property: OutputProperty) -> Option<EffectiveCode> {
        let id = PropertyId::new(property.property_id());
        let (code, mode) = match property {
            OutputProperty::Size => (self.applied.size.get(), ConversionMode::Effective),
            OutputProperty::Aspect => (self.applied.aspect.get(), ConversionMode::Effective),
            OutputProperty::Quality | OutputProperty::FileType => (property::read_property(self.mount.storage, self.mount.configuration,
                property::PropertyId::decode(u32::from(id.get()))?, SettingsBank::Active, ReadMode::Live,
                ProfileSelection::Current).get(), ConversionMode::Stored),
        };
        value::convert(self.mount.tables.conversion(id)?, code, mode, Column::Effective).map(|code| EffectiveCode(code.get()))
    }
}

// This host lane admits only the semantic ordinary JPEG subset after refresh;
// no other mode's availability or preferred/cached value is inferred.
struct OrdinaryMode;
impl ModeAvailability for OrdinaryMode {
    fn available(&mut self, _: OutputProperty, _: EffectiveCode) -> bool { true }
    fn preferred(&mut self, _: OutputProperty) -> Option<EffectiveCode> { None }
}

pub struct MountedCapture<'op, 'a, 'w, 'm, 'owner, 'lease, 'data, I: SectorIo, D, K, B, Report> {
    inner: OrdinaryCapture<'op, 'w, 'm, 'owner, 'lease, 'data, I, K, B>,
    profile: HeaderNumberProfile<'op, 'a, D, Report>,
}

impl<'owner, 'data, I: SectorIo, D: BackupDriver, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>, Report: FnMut(NumberField, NumberFieldOutcome)>
    MountedCapture<'_, '_, '_, '_, 'owner, '_, 'data, I, D, K, B, Report> {
    pub fn phase(&self) -> CapturePhase { self.inner.phase() }
    pub fn poll(&mut self) -> Result<bool, CaptureError> { self.inner.poll() }
    pub fn cancel(&mut self) -> Result<(), CaptureError> { self.inner.cancel() }

    pub fn save_and_consume<C: Services + SessionContext, R: FnMut(MediaReport), A: FnMut(PhotoReadOperation) -> bool, F: FnMut(&[u8])>(
        &mut self, context: &mut C, report: R, cached_status: RawStatus, inspection: CaptureInspection<'_, A, F>,
    ) -> Result<CapturePlaybackObservation, CaptureError> {
        self.inner.save_and_consume(&mut self.profile, context, report, cached_status, inspection)
    }
}

impl<'s, 'a, 'w, 'm, 't, Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>
    MountedOrdinaryApplication<'s, 'a, 'w, 'm, 't, Q, I, D, C, P> {
    pub fn configured_output(&self) -> Result<OrdinaryJpegOutput, CaptureError> {
        let services = self.actor.settings();
        let applied = services.port.applied_image_size().ok_or(CaptureError::MissingAppliedOutput)?;
        let invalid = EffectiveCode(u32::MAX);
        let unavailable = OutputTuple { size: invalid, quality: invalid, aspect: invalid };
        let mut input = OutputInput { output: unavailable, file_type: invalid };
        let mut settings = AppliedSettings { mount: &services.mount, applied };
        output::refresh_ordinary(&mut input, unavailable, &mut settings, &mut OrdinaryMode)
            .map_err(CaptureError::OutputProjection)?;
        input.ordinary_jpeg().map_err(CaptureError::UnsupportedOutput)
    }

    /// One externally admitted capture borrows the mount's existing numbered
    /// application and the header of its original settings storage together.
    pub fn with_capture<'owner, 'lease, 'data, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>, Report, R>(
        &mut self, admission: CaptureAdmission<'owner, K>, lease: &'lease mut CaptureOutputLease<'owner, 'data, K>,
        backend: &mut B, report: Report,
        operation: impl for<'op> FnOnce(&mut MountedCapture<'op, 'a, 'w, 'm, 'owner, 'lease, 'data, I, D, K, B, Report>) -> R,
    ) -> Result<R, CaptureError> where Report: FnMut(NumberField, NumberFieldOutcome) {
        let output = self.configured_output()?;
        self.actor.with_external_access(|mount| {
            let inner = mount.frames.begin_capture(admission, lease, backend, OutputRequest::Configured(output))?;
            let profile = HeaderNumberProfile::new(mount.storage.backend(), report);
            Ok(operation(&mut MountedCapture { inner, profile }))
        })
    }
}
