use crate::area2::{Area2Lifecycle, FirmwareVersion, SaveObservation};
use crate::mirror::{HeaderBackupDriver, SharedBacking};
use crate::record_store::{BlockBuffer, Callbacks, Entry, RecordMedium, Service, Staging};
use crate::shutdown::{KernelStatus, QueueId, RequestId, SaveArm, ServiceMessage, Shutdown, ShutdownRtos, TransitionToken};
use crate::shutdown_requests::OwnedCompletionAddress;

pub fn request_continuation(
    rtos: &mut impl ShutdownRtos,
    arm: SaveArm,
    completion: OwnedCompletionAddress,
) -> Result<(), KernelStatus> {
    let selector: u32 = match arm { SaveArm::Close => 0, SaveArm::Snapshot => 1 };
    let mut payload = [0; 12];
    payload[..4].copy_from_slice(&selector.to_le_bytes());
    payload[4..8].copy_from_slice(&0u32.to_le_bytes());
    payload[8..].copy_from_slice(&completion.word().to_le_bytes());
    let sender = rtos.current_task();
    rtos.post(ServiceMessage { operation: RequestId(0x13e7), sender, destination: QueueId(3), payload: &payload })
}

/// The ordinary close's independent outcomes. Successful publication is not
/// persistence success, callback completion or permission to power off.
pub struct ClosePublication<E> {
    pub settings: SaveObservation,
    pub extra: E,
    pub continuation: Result<(), KernelStatus>,
}

/// One admitted orderly close, in source order (x70view 55436fc85c,
/// system_transitions.c): settings close, extra configuration commit, then
/// continuation request regardless of either persistence result.
/// The extra commit belongs to the application's configuration owner; the
/// caller supplies that operation without coupling the Power and vendor crates.
pub fn close_and_request<D: HeaderBackupDriver, C: Callbacks, M: RecordMedium, S: Staging, B: BlockBuffer<M>, E>(
    shutdown: &mut Shutdown,
    token: TransitionToken,
    area2: &mut Area2Lifecycle<'_>,
    backing: &mut SharedBacking<'_, D>,
    version: FirmwareVersion,
    service: &mut Service<C>,
    entry: &mut Entry<'_, M, S, B>,
    commit_extra: impl FnOnce() -> E,
    rtos: &mut impl ShutdownRtos,
    completion: OwnedCompletionAddress,
) -> Option<ClosePublication<E>> {
    close_and_publish(shutdown, token, area2, backing, version, service, entry, commit_extra,
        || request_continuation(rtos, SaveArm::Close, completion))
}

/// Shared orderly save/extra-commit/publication transaction. The native entry
/// encodes its callback address; the portable application owns a typed request.
pub(crate) fn close_and_publish<D: HeaderBackupDriver, C: Callbacks, M: RecordMedium, S: Staging, B: BlockBuffer<M>, E>(
    shutdown: &mut Shutdown,
    token: TransitionToken,
    area2: &mut Area2Lifecycle<'_>,
    backing: &mut SharedBacking<'_, D>,
    version: FirmwareVersion,
    service: &mut Service<C>,
    entry: &mut Entry<'_, M, S, B>,
    commit_extra: impl FnOnce() -> E,
    publish: impl FnOnce() -> Result<(), KernelStatus>,
) -> Option<ClosePublication<E>> {
    let settings = shutdown.save(token, SaveArm::Close, area2, backing, version, service, entry)?;
    let extra = commit_extra();
    let continuation = publish();
    Some(ClosePublication { settings, extra, continuation })
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_power_persistence_shutdown_callback() -> i32 {
    let rtos = &mut crate::shutdown_rtos::NativeShutdownRtos;
    let sender = rtos.current_task();
    match rtos.post(ServiceMessage { operation: RequestId(0x93e7), sender, destination: QueueId(2), payload: &[] }) {
        Ok(()) => 0,
        Err(error) => error.0,
    }
}
