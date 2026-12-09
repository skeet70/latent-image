//! Ordinary receive delivery into the owned machine-1 workspace. Only the
//! mode caller rows already described by ModeEntryCaller are selected here;
//! the source action and deeper dispatcher remain explicit external inputs.

use core::{cell::Cell, mem::MaybeUninit, ptr};
use super::{playback_consumer::{PlaybackMessageCode, SourceSelector}, playback_machine1::State,
    playback_machine1_preparation::{Action, Machine1Receiver, Machine1Request, ReceiverEffects, ReceiverState},
    playback_source_workspace::{InitializedFields, RequestError}};
pub use super::playback_request::{Message119Fields, Message119Payload, MESSAGE119_BYTES};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceAction { Source12, Source13, Source14 }
impl SourceAction {
    fn action(self) -> Action {
        match self {
            Self::Source12 => Action::Source12,
            Self::Source13 => Action::Source13,
            Self::Source14 => Action::Source14,
        }
    }
}

/// The exact 0119 producer is separate from other supplied mode payloads.
/// A source caller supplies the action and its expected current actor state;
/// there is no inferred source event-to-action table.
#[derive(Debug)]
pub enum ReceiveInput<'a> {
    ModeParts { code: PlaybackMessageCode, opaque: &'a [MaybeUninit<u8>], fields: InitializedFields },
    Mode119(Message119Payload<'a>),
    Source119 { selected: SourceAction, expected_state: State, payload: Message119Payload<'a> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmissionError {
    UnsupportedMode { code: PlaybackMessageCode, state: State },
    ProducerRequired,
    SourceStateMismatch { expected: State, actual: State },
    InvalidRequest(RequestError),
}

// ModeEntryCaller.hs supplies state 0 for Action2 on 0142..0144, and state 1
// for Action3 on its exact message cases. Do not extrapolate other table rows.
fn mode_action(state: State, code: PlaybackMessageCode) -> Result<Action, AdmissionError> {
    match (state, code.wire()) {
        (State::S0, 0x0142..=0x0144) => Ok(Action::Mode02),
        (State::S1, 0x0102 | 0x0103 | 0x0119 | 0x0120 | 0x0142..=0x0144 | 0x2a09..=0x2a0a | 0x560c) => Ok(Action::Mode03),
        _ => Err(AdmissionError::UnsupportedMode { code, state }),
    }
}

struct Admitted<'a> {
    action: Action,
    selector: SourceSelector,
    request: Machine1Request<'a>,
}
impl<'a> ReceiveInput<'a> {
    fn admit(&self, state: &ReceiverState) -> Result<Admitted<'a>, AdmissionError> {
        let (action, code, opaque, fields) = match self {
            Self::ModeParts { code, opaque, fields } => {
                if code.wire() == Message119Payload::CODE { return Err(AdmissionError::ProducerRequired); }
                (mode_action(state.actor, *code)?, *code, *opaque, *fields)
            }
            Self::Mode119(payload) => {
                let code = PlaybackMessageCode::from_wire(Message119Payload::CODE);
                (mode_action(state.actor, code)?, code, &payload.bytes()[..], InitializedFields::Parameter(payload.fields().argument1c))
            }
            Self::Source119 { selected, expected_state, payload } => {
                if state.actor != *expected_state {
                    return Err(AdmissionError::SourceStateMismatch { expected: *expected_state, actual: state.actor });
                }
                (selected.action(), PlaybackMessageCode::from_wire(Message119Payload::CODE), &payload.bytes()[..],
                    InitializedFields::Parameter(payload.fields().argument1c))
            }
        };
        let request = Machine1Request::from_parts(action, code, opaque, fields).map_err(AdmissionError::InvalidRequest)?;
        request.check_prior_kind(state.prior_mode_kind).map_err(AdmissionError::InvalidRequest)?;
        Ok(Admitted { action, selector: code.source_selector(), request })
    }
}

/// The source classifier calls two retained services, in this order, before
/// machine 1 on SnapshotSource. Their deeper work is caller-owned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotStage { First, Second }
pub trait ReceiveEffects: ReceiverEffects {
    fn snapshot_source(&mut self, stage: SnapshotStage);
}

/// The issuer is borrowed for the owner's lifetime, not embedded in a movable
/// slot. Identity plus a nonwrapping serial distinguishes visits and owners.
#[derive(Debug)]
pub struct ReceiveIssuer { serial: Cell<u64> }
impl ReceiveIssuer {
    pub const fn new() -> Self { Self { serial: Cell::new(0) } }
    fn issue(&self) -> Option<ReceiveTicket<'_>> {
        let serial = self.serial.get().checked_add(1)?;
        self.serial.set(serial);
        Some(ReceiveTicket { issuer: self, serial })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ReceiveTicket<'o> { issuer: &'o ReceiveIssuer, serial: u64 }
impl ReceiveTicket<'_> {
    fn matches(self, other: ReceiveTicket<'_>) -> bool { ptr::eq(self.issuer, other.issuer) && self.serial == other.serial }
}

#[derive(Debug)]
pub enum PostError<'a> {
    Busy(ReceiveInput<'a>),
    Exhausted(ReceiveInput<'a>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchError { Empty, WrongOperation, PendingDispatch, TooLate }

#[derive(Debug, Eq, PartialEq)]
pub enum ReceiveReceipt {
    /// The request was refused at dequeue, before publication or effects.
    Refused(AdmissionError),
    /// The selected action was admitted; this is its actual receiver result,
    /// not a claim that any deeper source/mode work succeeded.
    Admitted { selector: SourceSelector, action: Action, result: Result<i32, RequestError> },
}

/// Holds one canonical actor/workspace across receive visits. The public
/// state is read-only during a slot; kind can be supplied between visits.
pub struct PlaybackReceiveOwner<'o> {
    receiver: Machine1Receiver,
    issuer: &'o ReceiveIssuer,
    last_selector: Option<SourceSelector>,
}
impl<'o> PlaybackReceiveOwner<'o> {
    pub fn new(receiver: Machine1Receiver, issuer: &'o ReceiveIssuer) -> Self {
        Self { receiver, issuer, last_selector: None }
    }
    pub fn state(&self) -> &ReceiverState { self.receiver.state() }
    pub fn last_selector(&self) -> Option<SourceSelector> { self.last_selector }
    pub fn set_prior_mode_kind(&mut self, kind: u32) { self.receiver.set_prior_mode_kind(kind); }
    pub fn slot<'s, 'r>(&'s mut self) -> ReceiveSlot<'s, 'o, 'r> {
        ReceiveSlot { owner: self, pending: None }
    }
}

enum Pending<'o, 'r> {
    Posted { ticket: ReceiveTicket<'o>, input: ReceiveInput<'r> },
    Dispatched { ticket: ReceiveTicket<'o>, receipt: ReceiveReceipt },
}
impl<'o> Pending<'o, '_> {
    fn ticket(&self) -> ReceiveTicket<'o> {
        match self { Self::Posted { ticket, .. } | Self::Dispatched { ticket, .. } => *ticket }
    }
}

/// Exactly one posted receive or undelivered result. Dropping the slot ends
/// the safe input borrow or discards a result; it cannot undo actual effects.
pub struct ReceiveSlot<'s, 'o, 'r> {
    owner: &'s mut PlaybackReceiveOwner<'o>,
    pending: Option<Pending<'o, 'r>>,
}
impl<'o, 'r> ReceiveSlot<'_, 'o, 'r> {
    pub fn post(&mut self, input: ReceiveInput<'r>) -> Result<ReceiveTicket<'o>, PostError<'r>> {
        if self.pending.is_some() { return Err(PostError::Busy(input)); }
        let Some(ticket) = self.owner.issuer.issue() else { return Err(PostError::Exhausted(input)); };
        self.pending = Some(Pending::Posted { ticket, input });
        Ok(ticket)
    }

    fn check(&self, ticket: ReceiveTicket<'_>) -> Result<&Pending<'o, 'r>, DispatchError> {
        let pending = self.pending.as_ref().ok_or(DispatchError::Empty)?;
        if !pending.ticket().matches(ticket) { return Err(DispatchError::WrongOperation); }
        Ok(pending)
    }

    pub fn dispatch_one(&mut self, ticket: ReceiveTicket<'_>, effects: &mut impl ReceiveEffects) -> Result<(), DispatchError> {
        if matches!(self.check(ticket)?, Pending::Dispatched { .. }) { return Err(DispatchError::TooLate); }
        let Some(Pending::Posted { ticket, input }) = self.pending.take() else { unreachable!() };
        let receipt = match input.admit(self.owner.receiver.state()) {
            Err(error) => ReceiveReceipt::Refused(error),
            Ok(admitted) => {
                self.owner.last_selector = Some(admitted.selector);
                if admitted.selector.snapshots_source() {
                    effects.snapshot_source(SnapshotStage::First);
                    effects.snapshot_source(SnapshotStage::Second);
                }
                let result = self.owner.receiver.receive(admitted.request, effects);
                ReceiveReceipt::Admitted { selector: admitted.selector, action: admitted.action, result }
            }
        };
        self.pending = Some(Pending::Dispatched { ticket, receipt });
        Ok(())
    }

    pub fn receive(&mut self, ticket: ReceiveTicket<'_>) -> Result<ReceiveReceipt, DispatchError> {
        if matches!(self.check(ticket)?, Pending::Posted { .. }) { return Err(DispatchError::PendingDispatch); }
        let Some(Pending::Dispatched { receipt, .. }) = self.pending.take() else { unreachable!() };
        Ok(receipt)
    }

    pub fn cancel(&mut self, ticket: ReceiveTicket<'_>) -> Result<ReceiveInput<'r>, DispatchError> {
        if matches!(self.check(ticket)?, Pending::Dispatched { .. }) { return Err(DispatchError::TooLate); }
        let Some(Pending::Posted { input, .. }) = self.pending.take() else { unreachable!() };
        Ok(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{playback_consumer::PlaybackWorkMode, playback_machine1::SourcePrelude,
        playback_machine1_preparation::{ModeWords, NestedView, MESSAGE_PAYLOAD_BYTES},
        playback_source_workspace::{PlaybackMachineEvent, PayloadTooShort}};
    use std::{vec, vec::Vec};

    fn new_owner(issuer: &ReceiveIssuer) -> PlaybackReceiveOwner<'_> {
        PlaybackReceiveOwner::new(Machine1Receiver::new(ReceiverState {
            actor: State::S0, code: PlaybackMessageCode::from_wire(0x100), prior_mode_kind: 0x89,
            mode: ModeWords { step: 91, primary: 92, secondary: 93, command: 94, additional: 95 },
            root_event: None, mode_event: None, cancelled: false, work_mode: PlaybackWorkMode::One, preset_latched: false,
        }, [MaybeUninit::new(0x55); MESSAGE_PAYLOAD_BYTES]), issuer)
    }
    fn fields(parameter: u32) -> Message119Fields {
        Message119Fields { argument18: 0x1876_0001, argument1c: parameter, argument14: 0x1476_0003,
            argument10: 0x1076_0004, event: 0x2076_0005, argument04: 0x0476_0006,
            argument0c: 0x0c76_0007, argument08: 0x0876_0009, argument20: 0x2076_0010,
            argument2c: 0x2c76_0011, argument30: 0x3076_0012 }
    }
    fn bytes119() -> [MaybeUninit<u8>; MESSAGE119_BYTES] {
        let mut bytes = [MaybeUninit::uninit(); MESSAGE119_BYTES];
        for (offset, value) in [(8, 0x32), (0x47, 0x57), (0xbb, 0x79)] { bytes[offset].write(value); }
        bytes
    }
    // Independent expected positions; do not derive these from the writer enum.
    fn expected_words(parameter: u32) -> [(usize, u32); 12] {
        [(0, 0x1876_0001u32), (4, parameter), (0x18, 0x1476_0003), (0x1c, 0x1076_0004),
            (0x20, 0x2076_0005), (0x24, 0x0476_0006), (0x2c, 0x0c76_0007), (0x48, 0x119),
            (0x58, 0x0876_0009), (0x60, 0x2076_0010), (0xbc, 0x2c76_0011), (0xc0, 0x3076_0012)]
    }
    fn assert_known(bytes: &[MaybeUninit<u8>], parameter: u32) {
        for (offset, word) in expected_words(parameter) {
            let got = core::array::from_fn(|i| unsafe { bytes[offset + i].assume_init() });
            assert_eq!(u32::from_le_bytes(got), word);
        }
        for (offset, value) in [(8, 0x32), (0x47, 0x57), (0xbb, 0x79)] {
            assert_eq!(unsafe { bytes[offset].assume_init() }, value);
        }
    }

    #[derive(Debug, Eq, PartialEq)]
    enum Effect { Snapshot(SnapshotStage), Prelude(SourcePrelude), Output, Preset, Dispatch(usize, u16) }
    struct Expected {
        code: u16, machine: usize, event: u16, actor: State, parameter: u32, preset: bool, result: i32,
    }
    #[derive(Default)]
    struct Effects { calls: Vec<Effect>, expected: Option<Expected> }
    impl ReceiverEffects for Effects {
        fn source_prelude(&mut self, prelude: SourcePrelude) { self.calls.push(Effect::Prelude(prelude)); }
        fn request_output(&mut self) { self.calls.push(Effect::Output); }
        fn apply_mode_preset(&mut self) { self.calls.push(Effect::Preset); }
        fn dispatch(&mut self, prepared: NestedView<'_>) -> i32 {
            let expected = self.expected.take().expect("unexpected nested dispatch");
            assert_eq!(prepared.machine().index(), expected.machine);
            assert_eq!(prepared.event(), PlaybackMachineEvent(expected.event));
            assert_eq!(prepared.state().code.wire(), expected.code);
            assert_eq!(prepared.state().actor, expected.actor);
            assert_eq!(prepared.state().mode.primary, expected.parameter);
            assert_eq!(prepared.state().preset_latched, expected.preset);
            if expected.code == 0x119 {
                let mut copied = [MaybeUninit::uninit(); MESSAGE_PAYLOAD_BYTES];
                prepared.copy_payload_workspace(&mut copied);
                assert_known(&copied, expected.parameter);
                assert_eq!(unsafe { copied[MESSAGE119_BYTES].assume_init() }, 0x55);
            }
            self.calls.push(Effect::Dispatch(expected.machine, expected.event));
            expected.result
        }
    }
    impl ReceiveEffects for Effects {
        fn snapshot_source(&mut self, stage: SnapshotStage) { self.calls.push(Effect::Snapshot(stage)); }
    }
    #[test]
    fn producer_changes_only_the_twelve_documented_words_in_an_opaque_history() {
        let mut history = core::array::from_fn(|index| (index as u8).wrapping_mul(17).wrapping_add(3));
        let mut storage = history.map(MaybeUninit::new);
        let parameter = 0x7654_3210;
        for (offset, word) in expected_words(parameter) {
            history[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        let payload = fields(parameter).encode(&mut storage);
        // The initial history is fully initialized, unlike the partial
        // producer receive tests. Its untouched bytes remain initialized.
        for (byte, expected) in payload.bytes().iter().zip(history) {
            assert_eq!(unsafe { byte.assume_init() }, expected);
        }
    }

    #[test]
    fn actual_dequeue_selects_qualified_mode_actions_across_one_receiver() {
        let issuer = ReceiveIssuer::new();
        let mut owner = new_owner(&issuer);
        let opaque = [MaybeUninit::uninit(); MESSAGE119_BYTES];
        let mut a = bytes119();
        let mut b = bytes119();
        let mut c = bytes119();
        let mut d = bytes119();
        let mut effects = Effects::default();
        let mut slot = owner.slot();
        let code142 = PlaybackMessageCode::from_wire(0x142);
        let ticket = slot.post(ReceiveInput::ModeParts { code: code142, opaque: &opaque, fields: InitializedFields::Parameter(0x1420) }).unwrap();
        assert!(effects.calls.is_empty());
        assert_eq!(slot.receive(ticket), Err(DispatchError::PendingDispatch));
        effects.expected = Some(Expected { code: 0x142, machine: 11, event: 0, actor: State::S0, parameter: 0x1420, preset: false, result: 5 });
        slot.dispatch_one(ticket, &mut effects).unwrap();
        assert_eq!(slot.receive(ticket), Ok(ReceiveReceipt::Admitted { selector: SourceSelector::ModeSelection, action: Action::Mode02, result: Ok(5) }));
        assert_eq!(effects.calls, [Effect::Output, Effect::Dispatch(11, 0)]);
        assert_eq!(slot.owner.state().actor, State::S1);
        effects.calls.clear();

        for (storage, parameter, result, preset_first) in [(&mut a, 0x1191, -8, true), (&mut b, 0x1192, 3, false)] {
            let payload = fields(parameter).encode(storage);
            assert_known(payload.bytes(), parameter);
            let ticket = slot.post(ReceiveInput::Mode119(payload)).unwrap();
            effects.expected = Some(Expected { code: 0x119, machine: 11, event: 4, actor: State::S1, parameter, preset: true, result });
            slot.dispatch_one(ticket, &mut effects).unwrap();
            assert_eq!(slot.receive(ticket), Ok(ReceiveReceipt::Admitted { selector: SourceSelector::SnapshotSource, action: Action::Mode03, result: Ok(result) }));
            let mut expected = vec![Effect::Snapshot(SnapshotStage::First), Effect::Snapshot(SnapshotStage::Second), Effect::Output];
            if preset_first { expected.push(Effect::Preset); }
            expected.push(Effect::Dispatch(11, 4));
            assert_eq!(effects.calls, expected);
            assert_eq!(slot.owner.state().actor, if result == 3 { State::S0 } else { State::S1 });
            effects.calls.clear();
        }
        let before = *slot.owner.state();
        let rejected = slot.post(ReceiveInput::Mode119(fields(0x1193).encode(&mut c))).unwrap();
        slot.dispatch_one(rejected, &mut effects).unwrap();
        assert_eq!(slot.receive(rejected), Ok(ReceiveReceipt::Refused(AdmissionError::UnsupportedMode { code: PlaybackMessageCode::from_wire(0x119), state: State::S0 })));
        assert!(effects.calls.is_empty());
        assert_eq!(*slot.owner.state(), before);

        let source = slot.post(ReceiveInput::Source119 { selected: SourceAction::Source12, expected_state: State::S0, payload: fields(0x1194).encode(&mut d) }).unwrap();
        effects.expected = Some(Expected { code: 0x119, machine: 0, event: 3, actor: State::S0, parameter: 0x1194, preset: true, result: -17 });
        slot.dispatch_one(source, &mut effects).unwrap();
        assert_eq!(slot.receive(source), Ok(ReceiveReceipt::Admitted { selector: SourceSelector::SnapshotSource, action: Action::Source12, result: Ok(-17) }));
        assert_eq!(effects.calls, [Effect::Snapshot(SnapshotStage::First), Effect::Snapshot(SnapshotStage::Second), Effect::Output, Effect::Dispatch(0, 3)]);
        drop(slot);
        assert_eq!(owner.state().actor, State::S0);
        assert_eq!(owner.state().root_event, Some(PlaybackMachineEvent(3)));
        assert_eq!(owner.state().mode_event, Some(PlaybackMachineEvent(4)));
        assert_eq!(owner.last_selector(), Some(SourceSelector::SnapshotSource));
    }

    #[test]
    fn foreign_busy_cancelled_and_late_tickets_cannot_execute_or_consume_another_input() {
        let issuer = ReceiveIssuer::new();
        let foreign_issuer = ReceiveIssuer::new();
        let mut owner = new_owner(&issuer);
        let mut foreign = new_owner(&foreign_issuer);
        let mut a = bytes119();
        let mut b = bytes119();
        let mut c = bytes119();
        let original = fields(0x11aa).encode(&mut a);
        let original_bytes = original.bytes();
        let mut slot = owner.slot();
        let mut foreign_slot = foreign.slot();
        let first = slot.post(ReceiveInput::Source119 { selected: SourceAction::Source13, expected_state: State::S0, payload: original }).unwrap();
        let other = foreign_slot.post(ReceiveInput::Mode119(fields(0x11bb).encode(&mut b))).unwrap();
        let mut effects = Effects::default();
        assert_eq!(slot.dispatch_one(other, &mut effects), Err(DispatchError::WrongOperation));
        assert_eq!(slot.receive(other), Err(DispatchError::WrongOperation));
        assert!(matches!(slot.cancel(other), Err(DispatchError::WrongOperation)));
        let busy = fields(0x11cc).encode(&mut c);
        let busy_bytes = busy.bytes();
        match slot.post(ReceiveInput::Mode119(busy)) {
            Err(PostError::Busy(ReceiveInput::Mode119(returned))) => assert!(ptr::eq(returned.bytes(), busy_bytes)),
            other => panic!("busy input ownership {other:?}"),
        }
        assert!(effects.calls.is_empty());
        assert_eq!(slot.owner.last_selector(), None);
        let cancelled = slot.cancel(first).unwrap();
        match &cancelled {
            ReceiveInput::Source119 { payload, .. } => assert!(ptr::eq(payload.bytes(), original_bytes)),
            _ => panic!("cancelled wrong input"),
        }
        assert_eq!(slot.dispatch_one(first, &mut effects), Err(DispatchError::Empty));
        let second = slot.post(cancelled).unwrap();
        assert_eq!(slot.dispatch_one(first, &mut effects), Err(DispatchError::WrongOperation));
        effects.expected = Some(Expected { code: 0x119, machine: 0, event: 3, actor: State::S0, parameter: 0x11aa, preset: false, result: 19 });
        slot.dispatch_one(second, &mut effects).unwrap();
        let observed = [Effect::Snapshot(SnapshotStage::First), Effect::Snapshot(SnapshotStage::Second), Effect::Prelude(SourcePrelude::Action13), Effect::Output, Effect::Dispatch(0, 3)];
        assert_eq!(effects.calls, observed);
        assert!(matches!(slot.cancel(second), Err(DispatchError::TooLate)));
        assert_eq!(slot.dispatch_one(second, &mut effects), Err(DispatchError::TooLate));
        assert_eq!(slot.receive(second), Ok(ReceiveReceipt::Admitted { selector: SourceSelector::SnapshotSource, action: Action::Source13, result: Ok(19) }));
        assert_eq!(slot.receive(second), Err(DispatchError::Empty));
        assert_eq!(effects.calls, observed);
        assert!(foreign_slot.cancel(other).is_ok());
        assert_eq!(foreign_slot.owner.last_selector(), None);
    }

    #[test]
    fn dequeue_refusals_do_not_publish_or_invoke_the_receiver() {
        let issuer = ReceiveIssuer::new();
        let mut owner = new_owner(&issuer);
        owner.set_prior_mode_kind(0x88);
        let opaque = [MaybeUninit::uninit(); MESSAGE119_BYTES];
        let mut source = bytes119();
        let mut effects = Effects::default();
        let old = *owner.state();
        let mut slot = owner.slot();
        let code = PlaybackMessageCode::from_wire(0x144);
        for (input, reason) in [
            (ReceiveInput::ModeParts { code, opaque: &opaque, fields: InitializedFields::None }, AdmissionError::InvalidRequest(RequestError::UnexpectedFields)),
            (ReceiveInput::ModeParts { code, opaque: &opaque[..195], fields: InitializedFields::Parameter(7) }, AdmissionError::InvalidRequest(RequestError::Extent(PayloadTooShort { required: 196, actual: 195 }))),
            (ReceiveInput::ModeParts { code: PlaybackMessageCode::from_wire(0x0200), opaque: &[], fields: InitializedFields::None }, AdmissionError::UnsupportedMode { code: PlaybackMessageCode::from_wire(0x0200), state: State::S0 }),
            (ReceiveInput::ModeParts { code: PlaybackMessageCode::from_wire(0x119), opaque: &opaque, fields: InitializedFields::Parameter(7) }, AdmissionError::ProducerRequired),
            (ReceiveInput::Source119 { selected: SourceAction::Source14, expected_state: State::S3, payload: fields(0x11ee).encode(&mut source) }, AdmissionError::SourceStateMismatch { expected: State::S3, actual: State::S0 }),
        ] {
            let ticket = slot.post(input).unwrap();
            slot.dispatch_one(ticket, &mut effects).unwrap();
            assert_eq!(slot.receive(ticket), Ok(ReceiveReceipt::Refused(reason)));
            assert!(effects.calls.is_empty());
            assert_eq!(*slot.owner.state(), old);
            assert_eq!(slot.owner.last_selector(), None);
        }
        drop(slot);
        owner.set_prior_mode_kind(0x89);
        let mut slot = owner.slot();
        let ticket = slot.post(ReceiveInput::ModeParts { code, opaque: &opaque, fields: InitializedFields::None }).unwrap();
        slot.dispatch_one(ticket, &mut effects).unwrap();
        assert_eq!(slot.receive(ticket), Ok(ReceiveReceipt::Admitted { selector: SourceSelector::ModeSelection, action: Action::Mode02, result: Ok(0) }));
        assert_eq!(effects.calls, [Effect::Output]);
        assert_eq!(slot.owner.state().actor, State::S1);
        assert_eq!(slot.owner.state().mode_event, None);
        effects.calls.clear();
        let unqualified = PlaybackMessageCode::from_wire(0x104);
        let ticket = slot.post(ReceiveInput::ModeParts { code: unqualified, opaque: &opaque, fields: InitializedFields::Parameter(7) }).unwrap();
        slot.dispatch_one(ticket, &mut effects).unwrap();
        assert_eq!(slot.receive(ticket), Ok(ReceiveReceipt::Refused(AdmissionError::UnsupportedMode { code: unqualified, state: State::S1 })));
        assert!(effects.calls.is_empty());
        assert_eq!(slot.owner.last_selector(), Some(SourceSelector::ModeSelection));
    }

    #[test]
    fn dropping_dispatched_slot_discards_only_result_and_cannot_replay_across_visits() {
        let issuer = ReceiveIssuer::new();
        let mut owner = new_owner(&issuer);
        let mut storage = bytes119();
        let mut effects = Effects::default();
        let old = {
            let mut slot = owner.slot();
            let ticket = slot.post(ReceiveInput::Source119 {
                selected: SourceAction::Source14, expected_state: State::S0, payload: fields(0xaaaa).encode(&mut storage),
            }).unwrap();
            effects.expected = Some(Expected { code: 0x119, machine: 0, event: 3, actor: State::S0, parameter: 0xaaaa, preset: false, result: 77 });
            slot.dispatch_one(ticket, &mut effects).unwrap();
            ticket
        };
        assert_eq!(owner.state().root_event, Some(PlaybackMachineEvent(3)));
        assert_eq!(owner.state().mode.primary, 0xaaaa);
        assert_eq!(effects.calls, [Effect::Snapshot(SnapshotStage::First), Effect::Snapshot(SnapshotStage::Second),
            Effect::Prelude(SourcePrelude::Action14), Effect::Output, Effect::Dispatch(0, 3)]);
        effects.calls.clear();
        let opaque = [MaybeUninit::uninit(); MESSAGE119_BYTES];
        let mut slot = owner.slot();
        let next = slot.post(ReceiveInput::ModeParts { code: PlaybackMessageCode::from_wire(0x142),
            opaque: &opaque, fields: InitializedFields::Parameter(0xbbbb) }).unwrap();
        assert_eq!(slot.dispatch_one(old, &mut effects), Err(DispatchError::WrongOperation));
        assert_eq!(slot.receive(old), Err(DispatchError::WrongOperation));
        assert!(effects.calls.is_empty());
        effects.expected = Some(Expected { code: 0x142, machine: 11, event: 0, actor: State::S0, parameter: 0xbbbb, preset: false, result: 5 });
        slot.dispatch_one(next, &mut effects).unwrap();
        assert_eq!(slot.receive(next), Ok(ReceiveReceipt::Admitted { selector: SourceSelector::ModeSelection, action: Action::Mode02, result: Ok(5) }));
        assert_eq!(slot.owner.state().root_event, Some(PlaybackMachineEvent(3)));
        assert_eq!(slot.owner.state().actor, State::S1);
    }
}
