//! The delegated loader commands as X-M1 1.50 `flashloader_task` (`0x73b3a0`) runs them from its
//! jump table at `0x73b47c`: each command's stock callee with the arguments stock passes. `argument`
//! is the request's callback argument, which stock reads from the mailbox at `[r4, #0x14]`.

use crate::protocol::CommandKind;

/// The kind stock command 7 registers (`mov r0, #0` at `0x73b638`): lens data's default path.
pub const RELEASE_KIND: i32 = 0;

/// The callback lens data enters once a release registration is served.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Release {
    /// Stock `flashloader_release_task` (`0x73b378`): it runs the mailbox maintenance hook
    /// (`0x957618`, never set: stock's startup passes 0 and the owned loader leaves it zero) when
    /// its argument is nonzero, then wakes the task `flashloader_task_id` (`0x914830`) names, which
    /// is the owned loader task: it stores its id there before its first receive.
    LoaderTask,
}

pub trait DelegatedPorts {
    /// `0x6aa5b4()` (command 1, `0x73b4d4`).
    fn action1(&mut self) -> i32;
    /// `0x6aa5e4()` (command 2, `0x73b508`).
    fn action2(&mut self) -> i32;
    /// `0x6aa6f8()` (command 2 after a zero `action2`, `0x73b514`).
    fn section3(&mut self) -> i32;
    /// `0x6aa63c(argument)` (command 4, `0x73b594..0x73b598`).
    fn selected_region(&mut self, index: u32) -> i32;
    /// `0x6aa750(argument)` (command 5, `0x73b5d8..0x73b5dc`).
    fn overlay(&mut self, index: u32) -> i32;
    /// `0x69f920()` (command 6, `0x73b610`).
    fn copy_extended_storage(&mut self) -> i32;
    /// `0x6c1444(kind, release)` (command 7, `0x73b638..0x73b644`): posts `[release, kind]` to
    /// lens data (message `0x7400`, queue 100).
    fn register_release(&mut self, kind: i32, release: Release) -> i32;
    /// `0x7240c8()` (command 7 after a zero registration, `0x73b650`): sleeps the calling task until
    /// the release wakes it.
    fn await_release(&mut self) -> i32;
    /// `0x6aa838(selection)` (command 8, `0x73b674..0x73b678`).
    fn auxiliary(&mut self, selection: u32) -> i32;
}

/// Image5 and Plain are the producer's own reads and are refused here.
pub fn run(kind: CommandKind, argument: u32, ports: &mut impl DelegatedPorts) -> i32 {
    match kind {
        CommandKind::FixedBlock => ports.action1(),
        CommandKind::Selected => match ports.action2() {
            0 => ports.section3(),
            status => status,
        },
        CommandKind::Region => ports.selected_region(argument),
        CommandKind::Section3 => ports.overlay(argument),
        CommandKind::Initialize => ports.copy_extended_storage(),
        // Stock ignores the sleep's status; a failed sleep has not waited for the release, so it
        // is reported rather than taken for completion.
        CommandKind::RegisterCompletion => match ports.register_release(RELEASE_KIND, Release::LoaderTask) {
            0 => ports.await_release(),
            status => status,
        },
        CommandKind::Auxiliary => ports.auxiliary(0),
        CommandKind::Image5 | CommandKind::Plain => -30,
    }
}

#[cfg(target_arch = "arm")]
pub(super) fn execute_native(kind: CommandKind, argument: u32) -> i32 {
    use native::Retained;
    run(kind, argument, &mut Retained)
}

#[cfg(target_arch = "arm")]
mod native {
    use super::{DelegatedPorts, Release};
    #[cfg(loading_resident)]
    use crate::resident_selection::{
        auxiliary as xm1_loading_auxiliary, overlay as xm1_loading_region, region as xm1_loading_selected,
        section, ResourceSection,
    };

    extern "C" {
        fn xm1_loading_action1() -> i32;
        fn xm1_loading_initialize_storage() -> i32;
        fn xm1_loading_register_completion(kind: i32, release: unsafe extern "C" fn(i32)) -> i32;
        fn xm1_loading_release_task(maintenance_needed: i32);
        fn xm1_loading_sleep() -> i32;
    }

    #[cfg(not(loading_resident))]
    extern "C" {
        fn xm1_loading_action2() -> i32;
        fn xm1_loading_section3() -> i32;
        fn xm1_loading_selected(index: u32) -> i32;
        fn xm1_loading_region(index: u32) -> i32;
        fn xm1_loading_auxiliary(selection: u32) -> i32;
    }

    pub(super) struct Retained;

    impl DelegatedPorts for Retained {
        fn action1(&mut self) -> i32 { unsafe { xm1_loading_action1() } }
        #[cfg(not(loading_resident))]
        fn action2(&mut self) -> i32 { unsafe { xm1_loading_action2() } }
        #[cfg(loading_resident)]
        fn action2(&mut self) -> i32 { unsafe { section(ResourceSection::Two) } }
        #[cfg(not(loading_resident))]
        fn section3(&mut self) -> i32 { unsafe { xm1_loading_section3() } }
        #[cfg(loading_resident)]
        fn section3(&mut self) -> i32 { unsafe { section(ResourceSection::Three) } }
        fn selected_region(&mut self, index: u32) -> i32 { unsafe { xm1_loading_selected(index) } }
        fn overlay(&mut self, index: u32) -> i32 { unsafe { xm1_loading_region(index) } }
        fn copy_extended_storage(&mut self) -> i32 { unsafe { xm1_loading_initialize_storage() } }
        fn register_release(&mut self, kind: i32, release: Release) -> i32 {
            let release = match release { Release::LoaderTask => xm1_loading_release_task };
            unsafe { xm1_loading_register_completion(kind, release) }
        }
        fn await_release(&mut self) -> i32 { unsafe { xm1_loading_sleep() } }
        fn auxiliary(&mut self, selection: u32) -> i32 { unsafe { xm1_loading_auxiliary(selection) } }
    }
}
