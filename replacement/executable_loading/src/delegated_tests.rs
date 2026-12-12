use std::vec::Vec;

use crate::delegated::{run, DelegatedPorts, Release};
use crate::protocol::CommandKind;

#[derive(Debug, Eq, PartialEq)]
enum Call {
    Action1,
    Action2,
    Section3,
    SelectedRegion(u32),
    Overlay(u32),
    CopyExtendedStorage,
    RegisterRelease(i32, Release),
    AwaitRelease,
    Auxiliary(u32),
}

struct Ports {
    calls: Vec<Call>,
    answer: fn(&Call) -> i32,
}

impl Ports {
    fn new(answer: fn(&Call) -> i32) -> Self { Self { calls: Vec::new(), answer } }
    fn call(&mut self, call: Call) -> i32 {
        let status = (self.answer)(&call);
        self.calls.push(call);
        status
    }
}

impl DelegatedPorts for Ports {
    fn action1(&mut self) -> i32 { self.call(Call::Action1) }
    fn action2(&mut self) -> i32 { self.call(Call::Action2) }
    fn section3(&mut self) -> i32 { self.call(Call::Section3) }
    fn selected_region(&mut self, index: u32) -> i32 { self.call(Call::SelectedRegion(index)) }
    fn overlay(&mut self, index: u32) -> i32 { self.call(Call::Overlay(index)) }
    fn copy_extended_storage(&mut self) -> i32 { self.call(Call::CopyExtendedStorage) }
    fn register_release(&mut self, kind: i32, release: Release) -> i32 { self.call(Call::RegisterRelease(kind, release)) }
    fn await_release(&mut self) -> i32 { self.call(Call::AwaitRelease) }
    fn auxiliary(&mut self, selection: u32) -> i32 { self.call(Call::Auxiliary(selection)) }
}

const ARGUMENT: u32 = 0x1234_5678;

fn calls(kind: CommandKind, answer: fn(&Call) -> i32) -> (i32, Vec<Call>) {
    let mut ports = Ports::new(answer);
    let status = run(kind, ARGUMENT, &mut ports);
    (status, ports.calls)
}

#[test]
fn register_completion_registers_stock_release_with_the_default_kind_then_waits_for_it() {
    assert_eq!(calls(CommandKind::RegisterCompletion, |_| 0),
        (0, std::vec![Call::RegisterRelease(0, Release::LoaderTask), Call::AwaitRelease]));
}

#[test]
fn a_refused_registration_does_not_wait_and_reports_the_refusal() {
    let refuse = |call: &Call| if matches!(call, Call::RegisterRelease(..)) { -255 } else { 0 };
    assert_eq!(calls(CommandKind::RegisterCompletion, refuse), (-255, std::vec![Call::RegisterRelease(0, Release::LoaderTask)]));
}

#[test]
fn a_failed_wait_is_not_taken_for_a_release() {
    let fail = |call: &Call| if *call == Call::AwaitRelease { -18 } else { 0 };
    assert_eq!(calls(CommandKind::RegisterCompletion, fail).0, -18);
}

#[test]
fn every_other_command_passes_stocks_arguments() {
    for (kind, expected) in [
        (CommandKind::FixedBlock, std::vec![Call::Action1]),
        (CommandKind::Selected, std::vec![Call::Action2, Call::Section3]),
        (CommandKind::Region, std::vec![Call::SelectedRegion(ARGUMENT)]),
        (CommandKind::Section3, std::vec![Call::Overlay(ARGUMENT)]),
        (CommandKind::Initialize, std::vec![Call::CopyExtendedStorage]),
        (CommandKind::Auxiliary, std::vec![Call::Auxiliary(0)]),
    ] {
        assert_eq!(calls(kind, |_| 0), (0, expected), "{kind:?}");
    }
}

#[test]
fn a_failed_action2_skips_section3() {
    let fail = |call: &Call| if *call == Call::Action2 { -5 } else { 0 };
    assert_eq!(calls(CommandKind::Selected, fail), (-5, std::vec![Call::Action2]));
}
