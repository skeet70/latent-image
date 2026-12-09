//! Compose the actual machine-1 source/mode actions with one owned ordinary
//! receive workspace. The caller supplies the selected action and external
//! effects; deeper root/mode execution remains outside this owner.

use core::mem::MaybeUninit;
use super::{playback_consumer::{PlaybackMessageCode, PlaybackWorkMode}, playback_machine1 as machine1,
    playback_source_workspace::{prepare_and_dispatch, InitializedFields, PlaybackMachine,
        PlaybackMachineEvent, PlaybackModeOffset, Preparation, PreparationRequest,
        PreparationWorkspace, PreparedPayload, RequestError}};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Mode02,
    Mode03,
    Source12,
    Source13,
    Source14,
}
impl Action {
    fn preparation(self) -> Preparation {
        match self {
            Self::Mode02 | Self::Mode03 => Preparation::Mode,
            Self::Source12 | Self::Source13 | Self::Source14 => Preparation::Source,
        }
    }
}

/// The selected action binds its corresponding checked receive.
pub struct Machine1Request<'a> {
    action: Action,
    request: PreparationRequest<'a>,
}
impl<'a> Machine1Request<'a> {
    pub fn from_initialized(action: Action, code: PlaybackMessageCode, bytes: &'a [u8]) -> Result<Self, RequestError> {
        let request = PreparationRequest::from_initialized(action.preparation(), code, bytes).map_err(RequestError::Extent)?;
        Ok(Self { action, request })
    }

    pub fn from_parts(action: Action, code: PlaybackMessageCode,
        opaque: &'a [MaybeUninit<u8>], fields: InitializedFields) -> Result<Self, RequestError> {
        let request = PreparationRequest::from_parts(action.preparation(), code, opaque, fields)?;
        Ok(Self { action, request })
    }

    pub(crate) fn check_prior_kind(&self, kind: u32) -> Result<(), RequestError> {
        self.request.check_stable_kind(kind)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModeWords {
    pub step: u32,
    pub primary: u32,
    pub secondary: u32,
    pub command: u32,
    pub additional: u32,
}
impl ModeWords {
    fn word(&self, offset: PlaybackModeOffset) -> &u32 {
        match offset.bytes() {
            0x18 => &self.step,
            0x1c => &self.primary,
            0x20 => &self.secondary,
            0x28 => &self.command,
            0x34 => &self.additional,
            _ => unreachable!("ordinary preparation word"),
        }
    }
    fn word_mut(&mut self, offset: PlaybackModeOffset) -> &mut u32 {
        match offset.bytes() {
            0x18 => &mut self.step,
            0x1c => &mut self.primary,
            0x20 => &mut self.secondary,
            0x28 => &mut self.command,
            0x34 => &mut self.additional,
            _ => unreachable!("ordinary preparation word"),
        }
    }
}

/// Canonical initialized state of the ordinary preparation and actor subset.
/// Initial values are supplied by the caller, not inferred from a key or file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiverState {
    pub actor: machine1::State,
    pub code: PlaybackMessageCode,
    pub prior_mode_kind: u32,
    pub mode: ModeWords,
    pub root_event: Option<PlaybackMachineEvent>,
    pub mode_event: Option<PlaybackMachineEvent>,
    pub cancelled: bool,
    pub work_mode: PlaybackWorkMode,
    pub preset_latched: bool,
}

const PAYLOAD_START: usize = 0xd0;
/// All copied payload destinations and the intervening opaque bytes. The
/// existing prior-mode kind is a separate initialized header word.
pub const MESSAGE_PAYLOAD_BYTES: usize = 0x258 - PAYLOAD_START;

/// Genuine external operations, none of which receives mutable owner state.
/// The nested port is called only after the selected event is published.
pub trait ReceiverEffects {
    fn source_prelude(&mut self, prelude: machine1::SourcePrelude);
    fn request_output(&mut self);
    fn apply_mode_preset(&mut self);
    fn dispatch(&mut self, prepared: NestedView<'_>) -> i32;
}

pub struct NestedView<'a> {
    receiver: &'a Machine1Receiver,
    machine: PlaybackMachine,
    event: PlaybackMachineEvent,
}
impl NestedView<'_> {
    pub fn machine(&self) -> PlaybackMachine { self.machine }
    pub fn event(&self) -> PlaybackMachineEvent { self.event }
    pub fn state(&self) -> &ReceiverState { self.receiver.state() }
    pub fn copy_payload_workspace(&self, destination: &mut [MaybeUninit<u8>; MESSAGE_PAYLOAD_BYTES]) {
        destination.copy_from_slice(&self.receiver.payloads);
    }
}

/// An ordinary portable owner of the five explicitly selected machine-1
/// actions. The borrowed effect ports cannot change its prior header kind
/// during an admitted action; a different kind is supplied between receives.
pub struct Machine1Receiver {
    state: ReceiverState,
    payloads: [MaybeUninit<u8>; MESSAGE_PAYLOAD_BYTES],
}
impl Machine1Receiver {
    pub fn new(state: ReceiverState, payloads: [MaybeUninit<u8>; MESSAGE_PAYLOAD_BYTES]) -> Self {
        Self { state, payloads }
    }
    pub fn state(&self) -> &ReceiverState { &self.state }
    pub fn set_prior_mode_kind(&mut self, kind: u32) { self.state.prior_mode_kind = kind; }

    pub fn receive(&mut self, request: Machine1Request<'_>, effects: &mut impl ReceiverEffects) -> Result<i32, RequestError> {
        request.check_prior_kind(self.state.prior_mode_kind)?;
        self.state.code = request.request.code();
        let mut services = PreparedServices {
            workspace: ReceiverWorkspace { receiver: self, effects },
            expected: request.action.preparation(),
            pending: Some(request.request),
        };
        let result = match request.action {
            Action::Mode02 => machine1::action02(&mut services),
            Action::Mode03 => machine1::action03(&mut services),
            Action::Source12 => machine1::action12(&mut services),
            Action::Source13 => machine1::action13(&mut services),
            Action::Source14 => machine1::action14(&mut services),
        };
        assert!(services.pending.is_none(), "machine-1 preparation not invoked");
        Ok(result)
    }
}

struct ReceiverWorkspace<'w, E> {
    receiver: &'w mut Machine1Receiver,
    effects: &'w mut E,
}
impl<E: ReceiverEffects> PreparationWorkspace for ReceiverWorkspace<'_, E> {
    fn prior_mode_kind(&self) -> u32 { self.receiver.state.prior_mode_kind }
    fn mode_word(&self, offset: PlaybackModeOffset) -> u32 { *self.receiver.state.mode.word(offset) }
    fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) { *self.receiver.state.mode.word_mut(offset) = value; }
    fn copy_payload(&mut self, payload: PreparedPayload<'_>) {
        let start = payload.destination().bytes() - PAYLOAD_START;
        let end = start + payload.len();
        payload.copy_to(&mut self.receiver.payloads[start..end]);
    }
    fn set_cancelled(&mut self, cancelled: bool) { self.receiver.state.cancelled = cancelled; }
    fn set_work_mode(&mut self, mode: PlaybackWorkMode) { self.receiver.state.work_mode = mode; }
    fn request_output(&mut self) { self.effects.request_output(); }
    fn preset_latched(&self) -> bool { self.receiver.state.preset_latched }
    fn apply_mode_preset(&mut self) { self.effects.apply_mode_preset(); }
    fn set_preset_latched(&mut self) { self.receiver.state.preset_latched = true; }
    fn set_machine_event(&mut self, machine: PlaybackMachine, event: PlaybackMachineEvent) {
        match machine.index() {
            0 => self.receiver.state.root_event = Some(event),
            11 => self.receiver.state.mode_event = Some(event),
            _ => unreachable!("ordinary preparation machine"),
        }
    }
}

struct PreparedServices<'w, 'a, E> {
    workspace: ReceiverWorkspace<'w, E>,
    expected: Preparation,
    pending: Option<PreparationRequest<'a>>,
}
impl<E: ReceiverEffects> PreparedServices<'_, '_, E> {
    fn prepare(&mut self, preparation: Preparation) -> i32 {
        assert!(matches!((self.expected, preparation), (Preparation::Source, Preparation::Source) | (Preparation::Mode, Preparation::Mode)));
        let request = self.pending.take().expect("one preparation per action");
        prepare_and_dispatch(&mut self.workspace, request, |workspace, machine| {
            let receiver = &*workspace.receiver;
            let event = match machine.index() {
                0 => receiver.state.root_event,
                11 => receiver.state.mode_event,
                _ => unreachable!("ordinary preparation machine"),
            }.expect("published event");
            workspace.effects.dispatch(NestedView { receiver, machine, event })
        }).expect("owner-held kind was checked and remains stable")
    }
}
impl<E: ReceiverEffects> machine1::SourceModeServices for PreparedServices<'_, '_, E> {
    fn prepare_source(&mut self) -> i32 { self.prepare(Preparation::Source) }
    fn prepare_mode(&mut self) -> i32 { self.prepare(Preparation::Mode) }
    fn source_prelude(&mut self, prelude: machine1::SourcePrelude) { self.workspace.effects.source_prelude(prelude); }
    fn set_source_mode_state(&mut self, state: machine1::State) { self.workspace.receiver.state.actor = state; }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::playback_source_workspace::PayloadTooShort;
    use std::{vec, vec::Vec};
    use machine1::{SourcePrelude, State};

    #[derive(Debug, PartialEq, Eq)]
    enum Effect {
        Prelude(SourcePrelude),
        Output,
        Preset,
        Dispatch(usize),
    }
    struct ExpectedDispatch {
        machine: usize,
        event: u16,
        code: u16,
        actor: State,
        parameter: u32,
        preset_latched: bool,
        result: i32,
    }
    #[derive(Default)]
    struct Effects {
        calls: Vec<Effect>,
        expected: Option<ExpectedDispatch>,
    }
    impl ReceiverEffects for Effects {
        fn source_prelude(&mut self, prelude: SourcePrelude) { self.calls.push(Effect::Prelude(prelude)); }
        fn request_output(&mut self) { self.calls.push(Effect::Output); }
        fn apply_mode_preset(&mut self) { self.calls.push(Effect::Preset); }
        fn dispatch(&mut self, prepared: NestedView<'_>) -> i32 {
            let expected = self.expected.take().expect("unexpected nested dispatch");
            assert_eq!(prepared.machine().index(), expected.machine);
            assert_eq!(prepared.event(), PlaybackMachineEvent(expected.event));
            let state = prepared.state();
            assert_eq!(state.code.wire(), expected.code);
            assert_eq!(state.actor, expected.actor);
            assert_eq!(state.mode.primary, expected.parameter);
            assert_eq!(state.preset_latched, expected.preset_latched);
            let published = if expected.machine == 0 { state.root_event } else { state.mode_event };
            assert_eq!(published, Some(PlaybackMachineEvent(expected.event)));
            let mut payloads = [MaybeUninit::uninit(); MESSAGE_PAYLOAD_BYTES];
            prepared.copy_payload_workspace(&mut payloads);
            assert_bytes(&payloads, 4, &expected.parameter.to_le_bytes());
            assert_bytes(&payloads, 0, &[0x6a]);
            assert_bytes(&payloads, 0xc3, &[0x7b]);
            assert_bytes(&payloads, 0xc4, &[0x55]);
            self.calls.push(Effect::Dispatch(expected.machine));
            expected.result
        }
    }

    fn assert_bytes(bytes: &[MaybeUninit<u8>], offset: usize, expected: &[u8]) {
        // The controls read only supplied initialized fields, explicit opaque
        // sentinels and untouched initialized bytes, never the opaque remainder.
        for (byte, &value) in bytes[offset..offset + expected.len()].iter().zip(expected) {
            assert_eq!(unsafe { byte.assume_init() }, value);
        }
    }
    fn receiver() -> Machine1Receiver {
        Machine1Receiver::new(ReceiverState { actor: State::S3, code: PlaybackMessageCode::from_wire(0x101),
            prior_mode_kind: 0x89, mode: ModeWords { step: 0x99, primary: 0x98, secondary: 0x97, command: 0x96, additional: 0x95 },
            root_event: None, mode_event: None, cancelled: false, work_mode: PlaybackWorkMode::One, preset_latched: false },
            [MaybeUninit::new(0x55); MESSAGE_PAYLOAD_BYTES])
    }
    fn opaque_payload() -> [MaybeUninit<u8>; 0xc4] {
        let mut payload = [MaybeUninit::uninit(); 0xc4];
        payload[0].write(0x6a);
        payload[0xc3].write(0x7b);
        for byte in &mut payload[4..8] { byte.write(0x33); }
        payload
    }

    #[test]
    fn actual_source_actions_prepare_opaque_receive_and_return_nested_result() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x119);
        let mut receiver = receiver();
        let mut effects = Effects::default();
        for (index, action, prelude) in [(0, Action::Source12, None), (1, Action::Source13, Some(SourcePrelude::Action13)),
            (2, Action::Source14, Some(SourcePrelude::Action14))] {
            let parameter = 0x1234_5678 + index;
            let request = Machine1Request::from_parts(action, code, &payload, InitializedFields::Parameter(parameter)).unwrap();
            effects.expected = Some(ExpectedDispatch { machine: 0, event: 3, code: 0x119, actor: State::S3, parameter,
                preset_latched: false, result: -17 });
            assert_eq!(receiver.receive(request, &mut effects), Ok(-17));
            assert!(effects.expected.is_none());
            let mut expected = Vec::new();
            if let Some(prelude) = prelude { expected.push(Effect::Prelude(prelude)); }
            expected.extend([Effect::Output, Effect::Dispatch(0)]);
            assert_eq!(effects.calls, expected);
            assert_eq!(receiver.state().actor, State::S3);
            assert_eq!(receiver.state().root_event, Some(PlaybackMachineEvent(3)));
            assert_eq!(receiver.state().mode_event, None);
            assert_eq!(receiver.state().mode.primary, parameter);
            effects.calls.clear();
        }
    }

    #[test]
    fn actual_mode_actions_share_one_preset_and_use_the_real_dispatch_result() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x119);
        let mut receiver = receiver();
        let mut effects = Effects::default();
        let source = Machine1Request::from_parts(Action::Source12, code, &payload, InitializedFields::Parameter(0x4532)).unwrap();
        effects.expected = Some(ExpectedDispatch { machine: 0, event: 3, code: 0x119, actor: State::S3, parameter: 0x4532,
            preset_latched: false, result: -17 });
        assert_eq!(receiver.receive(source, &mut effects), Ok(-17));
        assert_eq!(effects.calls, [Effect::Output, Effect::Dispatch(0)]);
        effects.calls.clear();
        for (index, action, result, before, after) in [
            (0, Action::Mode02, 3, State::S3, State::S3),
            (1, Action::Mode02, -8, State::S3, State::S1),
            (2, Action::Mode03, 5, State::S1, State::S1),
            (3, Action::Mode03, 3, State::S1, State::S0),
        ] {
            let parameter = 0x1234 + index;
            let request = Machine1Request::from_parts(action, code, &payload, InitializedFields::Parameter(parameter)).unwrap();
            effects.expected = Some(ExpectedDispatch { machine: 11, event: 4, code: 0x119, actor: before, parameter,
                preset_latched: true, result });
            assert_eq!(receiver.receive(request, &mut effects), Ok(result));
            assert!(effects.expected.is_none());
            let mut expected = vec![Effect::Output];
            if index == 0 { expected.push(Effect::Preset); }
            expected.push(Effect::Dispatch(11));
            assert_eq!(effects.calls, expected);
            assert!(receiver.state().preset_latched);
            assert_eq!(receiver.state().actor, after);
            assert_eq!(receiver.state().root_event, Some(PlaybackMachineEvent(3)));
            assert_eq!(receiver.state().mode_event, Some(PlaybackMachineEvent(4)));
            assert_eq!(receiver.state().mode, ModeWords { primary: parameter, step: 0x99, secondary: 0x97, command: 0x96, additional: 0x95 });
            effects.calls.clear();
        }
        let source = Machine1Request::from_parts(Action::Source14, code, &payload, InitializedFields::Parameter(0x6754)).unwrap();
        effects.expected = Some(ExpectedDispatch { machine: 0, event: 3, code: 0x119, actor: State::S0, parameter: 0x6754,
            preset_latched: true, result: 23 });
        assert_eq!(receiver.receive(source, &mut effects), Ok(23));
        assert_eq!(effects.calls, [Effect::Prelude(SourcePrelude::Action14), Effect::Output, Effect::Dispatch(0)]);
        assert_eq!(receiver.state().mode_event, Some(PlaybackMachineEvent(4)));
        assert_eq!(receiver.state().actor, State::S0);
    }

    #[test]
    fn short_and_mismatched_requests_refuse_before_actual_machine1_effects() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x119);
        let mut receiver = receiver();
        let mut effects = Effects::default();
        let initial = *receiver.state();
        for action in [Action::Source12, Action::Source13, Action::Source14, Action::Mode02, Action::Mode03] {
            assert_eq!(Machine1Request::from_parts(action, code, &payload[..0xc3], InitializedFields::Parameter(7))
                .and_then(|request| receiver.receive(request, &mut effects)),
                Err(RequestError::Extent(PayloadTooShort { required: 0xc4, actual: 0xc3 })));
            assert_eq!(Machine1Request::from_parts(action, code, &payload, InitializedFields::None)
                .and_then(|request| receiver.receive(request, &mut effects)), Err(RequestError::UnexpectedFields));
        }
        assert!(effects.calls.is_empty());
        assert_bytes(&receiver.payloads, 0, &[0x55; MESSAGE_PAYLOAD_BYTES]);
        assert_eq!(*receiver.state(), initial);
    }

    #[test]
    fn stable_owner_kind_admits_unselected_opaque_mode_and_refuses_selected_missing_field() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x144);
        let mut receiver = receiver();
        let mut effects = Effects::default();
        receiver.set_prior_mode_kind(0x88);
        let selected_state = *receiver.state();
        let missing = Machine1Request::from_parts(Action::Mode02, code, &payload, InitializedFields::None).unwrap();
        assert_eq!(receiver.receive(missing, &mut effects), Err(RequestError::UnexpectedFields));
        assert!(effects.calls.is_empty());
        assert_eq!(*receiver.state(), selected_state);
        assert_bytes(&receiver.payloads, 0, &[0x55; MESSAGE_PAYLOAD_BYTES]);

        receiver.set_prior_mode_kind(0x89);
        let request = Machine1Request::from_parts(Action::Mode02, code, &payload, InitializedFields::None).unwrap();
        assert_eq!(receiver.receive(request, &mut effects), Ok(0));
        assert_eq!(effects.calls, [Effect::Output]);
        assert_eq!(receiver.state().actor, State::S1);
        assert_eq!(receiver.state().mode_event, None);
        assert_eq!(receiver.state().mode.primary, 0x98);
        assert_eq!(receiver.state().mode.step, 0);
        assert_eq!(receiver.state().prior_mode_kind, 0x89);
        assert_bytes(&receiver.payloads, 0, &[0x6a]);
        assert_bytes(&receiver.payloads, 0xc3, &[0x7b]);
        effects.calls.clear();

        receiver.set_prior_mode_kind(0x88);
        let request = Machine1Request::from_parts(Action::Mode03, code, &payload, InitializedFields::Parameter(0x1020)).unwrap();
        effects.expected = Some(ExpectedDispatch { machine: 11, event: 2, code: 0x144, actor: State::S1, parameter: 0x1020,
            preset_latched: false, result: 3 });
        assert_eq!(receiver.receive(request, &mut effects), Ok(3));
        assert_eq!(effects.calls, [Effect::Output, Effect::Dispatch(11)]);
        assert_eq!(receiver.state().actor, State::S0);
        assert_eq!(receiver.state().prior_mode_kind, 0x88);
        assert_eq!(receiver.state().mode_event, Some(PlaybackMachineEvent(2)));
    }
}
