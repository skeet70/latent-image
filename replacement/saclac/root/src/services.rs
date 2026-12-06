#![deny(unsafe_code)]

use xm1_saclac_calc::adjust::configuration::ControllerFlag;
use xm1_saclac_controllers::live_profile::AdjustmentPending;
use xm1_saclac_profile_records::field::{RecordField, RecordRead, SharedField, SharedRead, Value};
use xm1_saclac_profile_records::{Memory, ProfileRecords, StockEntries};
use xm1_saclac_interface::stock::record_handle_from_a2;
use xm1_saclac_interface::RecordHandle;
use xm1_saclac_shared::commands::Commands;
use xm1_saclac_shared::stock::{Machine, Stock};

/// The all-ones word, which names no slot; reads of ungated shared fields take it.
pub(crate) const NO_HANDLE: RecordHandle = record_handle_from_a2(u32::MAX);

/// The stock and owned services the bound modules reach; `machine` serves the rows in `stock`
/// and `peers` posts to saclac's peer queues.
pub struct Services<M, R, E, P> {
    pub(crate) machine: M,
    pub(crate) stock: Stock<M>,
    pub(crate) commands: Commands<Stock<M>>,
    pub(crate) records: ProfileRecords<R>,
    pub(crate) entries: E,
    pub(crate) peers: P,
    pub(crate) acquisition: crate::acquisition::AcquisitionState,
    pub(crate) search: xm1_saclac_search_bindings::State,
    pub(crate) selection_publication: crate::controller_services::SelectionPublication,
    pub(crate) round_callbacks: Option<crate::round_services::Callbacks>,
    pub(crate) pipeline: crate::shot_platform::PipelineState,
    /// Router-owned publication read synchronously by Shot while the S1 router is borrowed.
    pub(crate) s1_waiting: xm1_saclac_controllers::s1::Waiting,
}

#[cfg(target_arch = "arm")]
impl<P> Services<xm1_saclac_shared::stock::Guest, xm1_saclac_profile_records::stock::StockMemory, xm1_saclac_profile_records::stock::Stock, P> {
    /// `peers` must initialize its slot on return.
    #[allow(unsafe_code)]
    pub(crate) unsafe fn initialize(slot: &mut core::mem::MaybeUninit<Self>, peers: impl FnOnce(&mut core::mem::MaybeUninit<P>),
        round_callbacks: crate::round_services::Callbacks,
    ) {
        let _ = |value: &Self| { let Self { machine: _, stock: _, commands: _, records: _, entries: _, peers: _, acquisition: _, search: _, selection_publication: crate::controller_services::SelectionPublication { kind: _, speed: _, area: _, exposure: _ }, round_callbacks: _, pipeline: crate::shot_platform::PipelineState { restart: _, frame: _ }, s1_waiting: xm1_saclac_controllers::s1::Waiting { shot: _, capture: _, bridge: _, release: _ } } = value; };
        use xm1_saclac_profile_records::stock::{Stock as Entries, StockMemory};
        use xm1_saclac_shared::{place_field, place_fields, stock::Guest};
        unsafe {
            place_fields!(slot; machine = Guest, stock = Stock::new(Guest), commands = Commands::new(Stock::new(Guest)),
                records = ProfileRecords::new(StockMemory), entries = Entries, round_callbacks = Some(round_callbacks));
            peers(place_field!(slot, peers));
            crate::acquisition::AcquisitionState::initialize(place_field!(slot, acquisition));
            xm1_saclac_search_bindings::State::initialize(place_field!(slot, search));
            place_fields!(place_field!(slot, selection_publication); kind = 0, speed = 0, area = 0, exposure = 0);
            place_fields!(place_field!(slot, pipeline); restart = false, frame = None);
            place_fields!(place_field!(slot, s1_waiting); shot = false, capture = false, bridge = false, release = false);
        }
    }
}

impl<M: Machine + Clone, R: Memory, E: StockEntries, P> Services<M, R, E, P> {
    #[cfg(test)]
    pub fn new(machine: M, records: R, entries: E, peers: P) -> Self {
        Self {
            stock: Stock::new(machine.clone()),
            commands: Commands::new(Stock::new(machine.clone())),
            machine,
            records: ProfileRecords::new(records),
            entries,
            peers,
            acquisition: crate::acquisition::AcquisitionState::default(),
            search: xm1_saclac_search_bindings::State::default(),
            selection_publication: crate::controller_services::SelectionPublication::default(),
            round_callbacks: None,
            pipeline: crate::shot_platform::PipelineState::default(),
            s1_waiting: xm1_saclac_controllers::s1::Waiting::default(),
        }
    }

    pub fn records(&self) -> &ProfileRecords<R> { &self.records }

    /// The adjustment block's `+0x48` flag (`0x016d8750`): `0xfa8018` reads what `0xfa7ff8`
    /// writes, Root's `ControllerFlag::First`, which the live view sets through
    /// `GeometryFlag::Capture` on the capture command (`0xf30bfc`) and clears on the release
    /// command (`0xf30c08`). The measurement round reads it, and the qualification overlay
    /// encodes it as 0/1.
    pub fn adjustment_pending(&self) -> AdjustmentPending {
        if self.search.configuration.controller_flag(ControllerFlag::First) { AdjustmentPending::Pending } else { AdjustmentPending::Clear }
    }

    /// A scoped borrow of the same records, peers and planner state used by acquisition.
    pub fn search_bindings(&mut self) -> xm1_saclac_search_bindings::Bindings<'_, M, R, E, P> {
        xm1_saclac_search_bindings::Bindings::new(&mut self.machine, &mut self.records, &mut self.entries, &mut self.peers, &mut self.search)
    }

    pub fn configuration(&mut self) -> &mut xm1_saclac_calc::adjust::configuration::Configuration { &mut self.search.configuration }

    /// A record field, or zero when the registry selects neither record.
    pub(crate) fn field<T: Value + Default, W>(&self, record: RecordHandle, field: &RecordField<T, RecordRead, W>) -> T {
        self.records.read(record, field).unwrap_or_default()
    }

    /// A shared field, or zero when `record` may not read it.
    pub(crate) fn shared<T: Value + Default, W>(&self, record: RecordHandle, field: &SharedField<T, SharedRead, W>) -> T {
        self.records.read_shared(record, field).unwrap_or_default()
    }

    /// A shared byte block, or zeros when `record` may not read it.
    pub(crate) fn shared_bytes<const N: usize, W>(&self, record: RecordHandle, field: &SharedField<[u8; N], SharedRead, W>) -> [u8; N] {
        self.records.read_shared(record, field).unwrap_or([0; N])
    }
}
