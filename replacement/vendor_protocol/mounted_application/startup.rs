//! Host ordinary admission is not a rollback of restoration, load or resave.
use super::MountedSettings;
use core::fmt;
use xm1_power_lifecycle::{area2::{self, Area2Record, OrdinaryStartup},
    record_store::{BlockBuffer, Callbacks, Entry, Handle, RecordMedium, Service, Staging}};
use xm1_property_service::{self as property, PersistedPropertyWriteResult, PropertyWriteOutcome, ValueBits};
use xm1_settings_storage_core::{InitializationOutcome, ProfileSelection, RequestOutcome, SettingsBank,
    SettingsConfiguration, WriteValue, mirror::{BackupDriver, DeviceStatus}};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupSource { SuppliedBacking, Area2(OrdinaryStartup) }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartupReport {
    pub source: StartupSource,
    pub load: Option<InitializationOutcome>,
    pub resave: Option<PersistedPropertyWriteResult>,
}
/// Refusal retains partial effects.
pub struct RejectedStartup<'a, D> { pub storage: MountedSettings<'a, D>, pub report: StartupReport }
impl<D> fmt::Debug for RejectedStartup<'_, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RejectedStartup").field("report", &self.report).finish_non_exhaustive()
    }
}
/// Consuming this owner retires the admission; it is not a detachable receipt.
pub struct PreparedMountedSettings<'a, D> { storage: MountedSettings<'a, D>, report: StartupReport }
impl<'a, D> PreparedMountedSettings<'a, D> {
    pub fn report(&self) -> StartupReport { self.report }
    pub fn storage(&self) -> &MountedSettings<'a, D> { &self.storage }
    pub(super) fn storage_mut(&mut self) -> &mut MountedSettings<'a, D> { &mut self.storage }
    pub fn into_storage(self) -> MountedSettings<'a, D> { self.storage }
}
impl<'a, D> core::ops::Deref for PreparedMountedSettings<'a, D> {
    type Target = MountedSettings<'a, D>;
    fn deref(&self) -> &Self::Target { self.storage() }
}
impl<'a, D: BackupDriver> PreparedMountedSettings<'a, D> {
    /// Does not establish the area-2 record/header selection or erased-state policy.
    pub fn from_supplied(storage: MountedSettings<'a, D>, configuration: &impl SettingsConfiguration)
        -> Result<Self, RejectedStartup<'a, D>> {
        Self::load(storage, configuration, StartupSource::SuppliedBacking)
    }

    pub fn restore_ordinary<C: Callbacks, M: RecordMedium, S: Staging, B: BlockBuffer<M>>(
        mut storage: MountedSettings<'a, D>, configuration: &impl SettingsConfiguration,
        working: &mut Area2Record, snapshot: &mut Area2Record, handle: Handle,
        service: &mut Service<C>, entry: &mut Entry<'_, M, S, B>,
    ) -> Result<Self, RejectedStartup<'a, D>> {
        let outcome = area2::restore_ordinary(storage.backend(), working, snapshot, handle, service, entry);
        let source = StartupSource::Area2(outcome);
        match outcome {
            OrdinaryStartup::Restored(_) => Self::load(storage, configuration, source),
            OrdinaryStartup::Rejected { .. } => Err(RejectedStartup { storage,
                report: StartupReport { source, load: None, resave: None } }),
        }
    }

    fn load(mut storage: MountedSettings<'a, D>, configuration: &impl SettingsConfiguration, source: StartupSource)
        -> Result<Self, RejectedStartup<'a, D>> {
        let mut resave = None;
        let load = storage.initialize(configuration, |storage| {
            resave = Some(property::write_persisted_property(storage, configuration,
                property::PropertyId::decode(0x49).unwrap(), WriteValue::Value(ValueBits::new(3)),
                SettingsBank::Active, ProfileSelection::Current));
        });
        let report = StartupReport { source, load: Some(load), resave };
        let loaded = load.requests.iter().all(|request| *request == RequestOutcome::success());
        let resaved = match (load.startup_resaved, resave) {
            (false, None) => true,
            (true, Some(result)) => result.property.assignment == PropertyWriteOutcome::Assigned
                && result.body_refreshed == Some(RequestOutcome::success())
                && result.body_written.is_some_and(|body| body.request == RequestOutcome::success()
                    && body.synchronized.iter().flatten().all(|write| write.status == DeviceStatus(0))),
            _ => false,
        };
        if loaded && resaved { Ok(Self { storage, report }) }
        else { Err(RejectedStartup { storage, report }) }
    }
}
