#![forbid(unsafe_code)]

use xm1_saclac_shared::in_place::InPlaceCell;
use xm1_saclac_controllers::{lifecycle::{Effects, Request, Startup}, root::{Allocation, Branch, Context, Generation, Input, Outcome, Port, Utility}};
use xm1_saclac_imaging::driver::Isp;
use xm1_saclac_interface::{stock::record_handle_from_a2, ImageProcessor, Parameters, RecordHandle};
use xm1_saclac_profile_geometry::controller::{ProfileGeometry, Tables};
use xm1_saclac_profile_records::{Memory, StockEntries};
use xm1_saclac_shared::stock::Machine;
use crate::{controller_lifecycle::Lifecycle, geometry::GeometryBindings, record_contexts::Contexts, root_utilities::{Callbacks, Utilities}, services::Services, stock::geometry::Memory as GeometryMemory};

type Geometry<M, P, I, T> = ProfileGeometry<GeometryMemory<M>, GeometryBindings<M, P, I>, T>;

/// A root entry borrows the current input, its context cache and the persistent child dispatcher.
pub struct RootPorts<'a, 'entry, M, R, E, P, I, T, B> {
    services: &'a InPlaceCell<Services<M, R, E, P>>,
    geometry: &'a InPlaceCell<Geometry<M, P, I, T>>,
    contexts: &'entry mut Contexts,
    trigger: Input<'a>,
    callbacks: Callbacks,
    branches: B,
    record: RecordHandle,
}
impl<'a, 'entry, M, R, E, P, I, T, B> RootPorts<'a, 'entry, M, R, E, P, I, T, B> {
    pub fn new(services: &'a InPlaceCell<Services<M, R, E, P>>, geometry: &'a InPlaceCell<Geometry<M, P, I, T>>, contexts: &'entry mut Contexts, trigger: Input<'a>, callbacks: Callbacks, branches: B) -> Self
    where B: for<'input> FnMut(Branch, Input<'input>, RecordHandle) -> Outcome {
        Self { services, geometry, contexts, trigger, callbacks, branches, record: record_handle_from_a2(u32::MAX) }
    }
    fn lifecycle(&self) -> Lifecycle<'_, M, R, E, P, I, T> {
        Lifecycle { services: self.services, geometry: self.geometry, trigger: self.trigger, record: self.record }
    }
    fn utilities(&self) -> Utilities<'_, M, R, E, P> {
        Utilities { services: self.services, trigger: self.trigger, callbacks: self.callbacks }
    }
}
impl<M: Machine + Clone, R: Memory, E: StockEntries, P: ImageProcessor, I: Isp, T: Tables, B>
    Effects for RootPorts<'_, '_, M, R, E, P, I, T, B> {
    fn emit(&mut self, request: Request) { self.lifecycle().emit(request); }
}
impl<M: Machine + Clone, R: Memory, E: StockEntries, P: ImageProcessor, I: Isp, T: Tables,
    B: for<'input> FnMut(Branch, Input<'input>, RecordHandle) -> Outcome>
    Port for RootPorts<'_, '_, M, R, E, P, I, T, B> {
    fn startup(&mut self) -> Startup { self.lifecycle().startup() }
    fn initialize_contexts(&mut self) {
        Lifecycle { services: self.services, geometry: self.geometry, trigger: self.trigger, record: self.record }.initialize_contexts(self.contexts); #[cfg(xm1_c1_lens_link_forced)] lens_link_forced(&self.services.borrow().machine);
    }
    fn context(&mut self, context: Context, allocation: Allocation, trigger: Input<'_>) -> RecordHandle {
        self.record = self.contexts.acquire(context, allocation, trigger, &mut *self.services.borrow_mut());
        self.record
    }
    fn release(&mut self, context: Context, generation: Generation) {
        self.contexts.release(context, generation, &mut self.services.borrow_mut().entries);
    }
    fn initialize_services(&mut self, record: RecordHandle, _parameters: Parameters<'_>) {
        self.record = record;
        self.lifecycle().initialize_services();
    }
    fn stop_services(&mut self) { self.lifecycle().stop_services(); }
    fn child(&mut self, branch: Branch, input: Input<'_>, record: RecordHandle) -> Outcome { (self.branches)(branch, input, record) }
    fn utility(&mut self, utility: Utility, record: RecordHandle) { self.utilities().apply(utility, record); }
    fn autofocus_admitted(&mut self) -> bool { self.utilities().autofocus_admitted() }
    fn s1_lens_route(&mut self, record: RecordHandle) -> bool { self.utilities().s1_lens_route(record) }
    fn still_record(&mut self, record: RecordHandle) -> bool { self.utilities().still_record(record) }
    fn live_option_allowed(&mut self) -> bool { self.utilities().live_option_allowed() }
    fn fault(&mut self) { self.services.borrow().machine.enter(crate::stock::FAULT, &[]); }
}

// The lens-link guard's forced control (`-c1-lens-link-forced`, never ships), appended after every
// other line of this file so the shipping links' panic locations do not move: Root's first enable
// (the one `initialize_contexts` call, right after the ROOT_ENABLE milestone) posts one `0x7200`
// to lens communication through stock `0x6bd934(0, 0)`, the update flows' arguments (x70view
// c44204c8c1 `tu_006bd45c.c`: sender = the current task, callback word 0). C1's lens-link guard
// (site 0x0398) must refuse it and lens communication stay in state 1. Root runs on task 43 alone,
// so a plain load and store suffice.
#[cfg(xm1_c1_lens_link_forced)]
static LENS_LINK_POSTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(xm1_c1_lens_link_forced)]
fn lens_link_forced(machine: &impl Machine) {
    use core::sync::atomic::Ordering;
    if !LENS_LINK_POSTED.load(Ordering::Relaxed) {
        LENS_LINK_POSTED.store(true, Ordering::Relaxed);
        machine.enter(0x006b_d934, &[0, 0]);
    }
}
