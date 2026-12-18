use crate::delegated;
use crate::nand::dma_native::ClockBinding;
use crate::nand::dma_read::{BlockCount, ByteCount, Failure, LowerStatus, PrimaryError, ReadReport};
use crate::protocol::{CommandKind, Request};
use crate::resident_transactions::Journal;
use crate::resident_selection::IndexedReads;
use crate::{Producer, ProducerCompletion, Retention};

extern "C" {
    fn xm1_loading_mode() -> u32;
    fn xm1_loading_resident_image5() -> i32;
    fn xm1_loading_resident_plain() -> i32;
}

#[derive(Clone, Copy)]
pub(super) struct ResidentBoot(());

impl ResidentBoot {
    pub(super) fn from_preloaded_mode() -> Option<Self> {
        (unsafe { xm1_loading_mode() } == 1).then_some(Self(()))
    }
}

pub(super) struct NativeProducer { _boot: ResidentBoot, journal: Journal, indexed: IndexedReads }

impl NativeProducer {
    pub(super) fn new(clock: &'static ClockBinding, boot: ResidentBoot) -> Self {
        Self { _boot: boot, journal: Journal::new(), indexed: IndexedReads::new(clock) }
    }
}

impl Producer for NativeProducer {
    fn execute(&mut self, request: Request) -> ProducerCompletion {
        let (status, offered) = match request.kind {
            CommandKind::Image5 => (unsafe { xm1_loading_resident_image5() }, Some(ByteCount::new(0))),
            CommandKind::Plain => (unsafe { xm1_loading_resident_plain() }, Some(ByteCount::new(0x36_0000))),
            _ => {
                let command = self.indexed.command(request, self.journal.transaction(request.id));
                let (status, failure) = delegated::execute_native(request, command);
                if let Some(failure) = failure { return failure; }
                (status, None)
            }
        };
        let report = |bytes| ReadReport { bytes, bad_blocks: BlockCount::new(0).unwrap() };
        if let Some(status) = LowerStatus::new(status) {
            ProducerCompletion::Failed {
                failure: Failure::Primary { primary: PrimaryError::Lower(status), cleanup: None },
                report: report(ByteCount::new(0)),
                retention: Retention::Released,
            }
        } else if let Some(bytes) = offered {
            ProducerCompletion::Skipped(report(bytes))
        } else {
            ProducerCompletion::Delegated
        }
    }
}
