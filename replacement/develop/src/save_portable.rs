#![no_std]

mod save_stage;
mod ordinary_scatter;
pub mod still_output;
use xm1_save_file_machine::machine::{SaveSession, SaveWorker};
use xm1_save_portable::contract::{DescriptorBank, RawStatus, SaveKind, SaveReturn, StorageVariant};
use xm1_save_portable::{facade, session::{SessionContext, SessionError, SessionServices}};
pub use save_stage::{SaveRequest, Services};

pub fn save_prepared<C: Services + SessionContext, W: SaveWorker>(
    context: &mut C, kind: SaveRequest, session: &mut SaveSession<'_, W::Handle>, worker: &mut W,
    bank: DescriptorBank, variant: StorageVariant, cached_status: RawStatus,
) -> Result<i32, SessionError<W::Error>> {
    save_stage::run(context, kind, |context, kind| {
        let mut services = SessionServices::new(context, session, worker, bank, variant, cached_status);
        let outcome = facade::run(&mut services, SaveKind::from_abi(kind.word() as i32), None)?;
        Ok(save_stage::StorageResult { completed: outcome.returned == SaveReturn::Success, status: outcome.status.0 })
    })
}
