use super::{MountedOrdinaryApplication, MountedPickerPort};
use crate::{HeaderNumberProfile, NumberingError, PreparedMember, PreparedMemberOutcome, PreparedPairOutcome,
    capture_save::{CaptureAdmission, CaptureError, CaptureOutputLease, CapturePhase,
    ordinary::{OrdinaryCapture, OrdinaryDevelopPort, OutputRequest}}, frame_number_delivery::{CaptureInspection, CapturePlaybackObservation}};
use ordinary_application::ApplicationTransport;
use xm1_develop_save::Services;
use menu_value::{self as value, Column, ConversionMode, ImageSizePair, PropertyId, ValueTables};
use xm1_power_lifecycle::capture_output_settings::{self as output, EffectiveCode, EffectiveSettings, ModeAvailability,
    OrdinaryJpegOutput, OutputInput, OutputProperty, OutputTuple, UnsupportedOutput};
use xm1_save_portable::{contract::RawStatus, session::SessionContext};
use xm1_settings_storage_core::{SettingsConfiguration, mirror::{BackupDriver, NumberField, NumberFieldOutcome}};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::completion::MediaReport, playback_browse::PhotoReadOperation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppliedQuality {
    pub quality: EffectiveCode,
    pub file_type: EffectiveCode,
}

struct AppliedSettings<'t> {
    tables: &'t ValueTables,
    applied: ImageSizePair,
    quality: AppliedQuality,
}
impl EffectiveSettings for AppliedSettings<'_> {
    fn effective(&mut self, property: OutputProperty) -> Option<EffectiveCode> {
        let id = PropertyId::new(property.property_id());
        let code = match property {
            OutputProperty::Size => self.applied.size.get(),
            OutputProperty::Aspect => self.applied.aspect.get(),
            OutputProperty::Quality => return Some(self.quality.quality),
            OutputProperty::FileType => return Some(self.quality.file_type),
        };
        value::convert(self.tables.conversion(id)?, code, ConversionMode::Effective, Column::Effective).map(|code| EffectiveCode(code.get()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparedOutputError {
    MissingAppliedQuality, UnsupportedOutput(UnsupportedOutput), MissingJpeg, MissingRaw, Numbering(NumberingError),
}

pub enum PreparedOutputOutcome<'data> {
    Single(PreparedMemberOutcome<'data>),
    Pair(PreparedPairOutcome<'data>),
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
        let quality = services.port.applied_quality().ok_or(CaptureError::MissingAppliedOutput)?;
        let invalid = EffectiveCode(u32::MAX);
        let unavailable = OutputTuple { size: invalid, quality: invalid, aspect: invalid };
        let mut input = OutputInput { output: unavailable, file_type: invalid };
        let mut settings = AppliedSettings { tables: services.mount.tables, applied, quality };
        output::refresh_ordinary(&mut input, unavailable, &mut settings, &mut OrdinaryMode)
            .map_err(CaptureError::OutputProjection)?;
        input.ordinary_jpeg().map_err(CaptureError::UnsupportedOutput)
    }

    /// Prepared immutable bytes from an independent producer: the released
    /// ordinary output configuration, not the supplied members, chooses which
    /// files to save. Unrequested optional input is ignored. Preflight every
    /// required scatter and storage variant before allocating a number.
    pub fn save_prepared_output<J: Services + SessionContext, F: Services + SessionContext, Report, R>(
        &mut self, jpeg: Option<PreparedMember<'_, '_, J>>, raw: Option<PreparedMember<'_, '_, F>>,
        number_report: Report, media_report: impl FnMut(MediaReport),
        observe: impl for<'op> FnOnce(PreparedOutputOutcome<'op>) -> R,
    ) -> Result<R, PreparedOutputError> where Report: FnMut(NumberField, NumberFieldOutcome) {
        use PreparedOutputError as Error;
        let quality = self.actor.settings().port.applied_quality().ok_or(Error::MissingAppliedQuality)?;
        let (jpeg, raw) = match quality.file_type.0 {
            0 | 2 if !matches!(quality.quality.0, 0 | 1) =>
                return Err(Error::UnsupportedOutput(UnsupportedOutput::Quality(quality.quality))),
            0 => (Some(jpeg.ok_or(Error::MissingJpeg)?), None),
            1 => (None, Some(raw.ok_or(Error::MissingRaw)?)),
            2 => (Some(jpeg.ok_or(Error::MissingJpeg)?), Some(raw.ok_or(Error::MissingRaw)?)),
            _ => return Err(Error::UnsupportedOutput(UnsupportedOutput::FileType(quality.file_type))),
        };
        if let Some(member) = &jpeg { member.validate().map_err(Error::Numbering)?; }
        if let Some(member) = &raw { member.validate().map_err(Error::Numbering)?; }
        self.actor.with_external_access(|services| {
            let mount = &mut services.mount;
            let mut profile = HeaderNumberProfile::new(mount.storage.storage_mut().backend(), number_report);
            let selected = mount.frames.numbering_owner(&mut profile).select().map_err(Error::Numbering)?;
            let outcome = match (jpeg, raw) {
                (Some(jpeg), Some(raw)) => PreparedOutputOutcome::Pair(mount.frames.save_prepared_pair(&mut profile, &selected, jpeg, raw, media_report).map_err(Error::Numbering)?),
                (Some(jpeg), None) => PreparedOutputOutcome::Single(mount.frames.save_prepared_single(&mut profile, &selected, jpeg, false, media_report).map_err(Error::Numbering)?),
                (None, Some(raw)) => PreparedOutputOutcome::Single(mount.frames.save_prepared_single(&mut profile, &selected, raw, true, media_report).map_err(Error::Numbering)?),
                (None, None) => unreachable!("validated required prepared member"),
            };
            Ok(observe(outcome))
        })
    }

    /// One externally admitted capture borrows the mount's existing numbered
    /// application and the header of its original settings storage together.
    pub fn with_capture<'owner, 'lease, 'data, K: PartialEq, B: OrdinaryDevelopPort<'owner, 'data, K>, Report, R>(
        &mut self, admission: CaptureAdmission<'owner, K>, lease: &'lease mut CaptureOutputLease<'owner, 'data, K>,
        backend: &mut B, report: Report,
        operation: impl for<'op> FnOnce(&mut MountedCapture<'op, 'a, 'w, 'm, 'owner, 'lease, 'data, I, D, K, B, Report>) -> R,
    ) -> Result<R, CaptureError> where Report: FnMut(NumberField, NumberFieldOutcome) {
        let output = self.configured_output()?;
        self.actor.with_external_access(|services| {
            let mount = &mut services.mount;
            let inner = mount.frames.begin_capture(admission, lease, backend, OutputRequest::Configured(output))?;
            let profile = HeaderNumberProfile::new(mount.storage.storage_mut().backend(), report);
            Ok(operation(&mut MountedCapture { inner, profile }))
        })
    }
}
