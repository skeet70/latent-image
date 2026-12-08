//! Compose the actual machine-1 source/mode actions with the receive
//! preparation on one ordinary queue workspace. Other actor services remain
//! caller-owned; the source/mode calls cannot bypass preparation.

use core::mem::MaybeUninit;
use super::{playback_consumer::PlaybackMessageCode, playback_machine1 as machine1,
    playback_source_workspace::{InitializedFields, PlaybackMachine, Preparation,
        PreparationRequest, PreparationWorkspace, ReadyPreparation, RequestError}};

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

    fn preparation_call(self) -> machine1::Call {
        match self.preparation() {
            Preparation::Mode => machine1::Call::Fn120cab0,
            Preparation::Source => machine1::Call::Fn120b40c,
        }
    }
}

/// The selected action owns its corresponding checked receive. Construction
/// and workspace-dependent validation precede even the action's prelude.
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

    pub fn dispatch<W: PreparationWorkspace + machine1::Services>(self, workspace: &mut W,
        dispatch: impl FnOnce(&mut W, PlaybackMachine) -> i32) -> Result<i32, RequestError> {
        let ready = self.request.ready(workspace)?;
        let mut services = PreparedServices { workspace, expected: self.action.preparation_call(), pending: Some((ready, dispatch)) };
        let result = match self.action {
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

struct PreparedServices<'w, 'a, W, D> {
    workspace: &'w mut W,
    expected: machine1::Call,
    pending: Option<(ReadyPreparation<'a>, D)>,
}
impl<W, D> machine1::Services for PreparedServices<'_, '_, W, D>
where W: PreparationWorkspace + machine1::Services, D: FnOnce(&mut W, PlaybackMachine) -> i32 {
    fn call(&mut self, call: machine1::Call) -> i32 {
        use machine1::Call as C;
        match call {
            C::Fn120b40c | C::Fn120cab0 => {
                assert_eq!(call, self.expected);
                let (request, dispatch) = self.pending.take().expect("one preparation per action");
                request.dispatch(self.workspace, dispatch)
            }
            _ => self.workspace.call(call),
        }
    }
    fn call_with(&mut self, call: machine1::CallWith, argument: u32) { self.workspace.call_with(call, argument); }
    fn set_state(&mut self, state: machine1::State) { self.workspace.set_state(state); }
    fn image_control(&self, byte: machine1::ImageControl) -> u8 { self.workspace.image_control(byte) }
    fn media_output(&self, word: machine1::MediaOutput) -> u32 { self.workspace.media_output(word) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{playback_consumer::PlaybackWorkMode, playback_source_workspace::{
        PayloadTooShort, PlaybackMachineEvent, PlaybackModeOffset, PreparedPayload}};
    use std::{vec, vec::Vec};
    use machine1::{Call, State};

    #[derive(Debug, PartialEq, Eq)]
    enum Effect {
        Prelude(Call),
        Copy(usize, usize),
        Mode(usize, u32),
        Output,
        Preset,
        Latch,
        Event(usize, u16),
        Dispatch(usize),
        State(State),
    }
    struct Workspace {
        message: [MaybeUninit<u8>; 0x260],
        mode: [u32; 0x58 / 4],
        events: [u16; 96],
        prior_kind: u32,
        preset: bool,
        state: State,
        effects: Vec<Effect>,
    }
    impl Workspace {
        fn new() -> Self {
            Self { message: [MaybeUninit::new(0x55); 0x260], mode: [0x99; 0x58 / 4],
                events: [u16::MAX; 96], prior_kind: 0x89, preset: false, state: State::S3, effects: Vec::new() }
        }
        fn assert_bytes(&self, offset: usize, expected: &[u8]) {
            // Only declared initialized words, explicitly written opaque
            // sentinels and exterior guards are observed in these controls.
            for (byte, &value) in self.message[offset..offset + expected.len()].iter().zip(expected) {
                assert_eq!(unsafe { byte.assume_init() }, value);
            }
        }
        fn receive(&mut self, machine: PlaybackMachine, parameter: u32, event: u16, result: i32) -> i32 {
            assert_eq!(self.mode[0x1c / 4], parameter);
            assert_eq!(self.events[machine.index()], event);
            self.assert_bytes(0xd4, &parameter.to_le_bytes());
            self.assert_bytes(0xcf, &[0x55]);
            self.assert_bytes(0xd0, &[0x6a]);
            self.assert_bytes(0x193, &[0x7b]);
            self.assert_bytes(0x194, &[0x55]);
            self.effects.push(Effect::Dispatch(machine.index()));
            result
        }
    }
    impl PreparationWorkspace for Workspace {
        fn prior_mode_kind(&self) -> u32 { self.prior_kind }
        fn mode_word(&self, offset: PlaybackModeOffset) -> u32 { self.mode[offset.bytes() / 4] }
        fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) {
            self.mode[offset.bytes() / 4] = value;
            self.effects.push(Effect::Mode(offset.bytes(), value));
        }
        fn copy_payload(&mut self, payload: PreparedPayload<'_>) {
            let start = payload.destination().bytes();
            let len = payload.len();
            payload.copy_to(&mut self.message[start..start + len]);
            self.effects.push(Effect::Copy(start, len));
        }
        fn set_cancelled(&mut self, _: bool) { panic!("unexpected cancellation") }
        fn set_work_mode(&mut self, _: PlaybackWorkMode) { panic!("unexpected work mode") }
        fn request_output(&mut self) { self.effects.push(Effect::Output); }
        fn preset_latched(&self) -> bool { self.preset }
        fn apply_mode_preset(&mut self) {
            assert!(!self.preset);
            self.effects.push(Effect::Preset);
        }
        fn set_preset_latched(&mut self) { self.preset = true; self.effects.push(Effect::Latch); }
        fn set_machine_event(&mut self, machine: PlaybackMachine, event: PlaybackMachineEvent) {
            self.events[machine.index()] = event.0;
            self.effects.push(Effect::Event(machine.index(), event.0));
        }
    }
    impl machine1::Services for Workspace {
        fn call(&mut self, call: Call) -> i32 {
            assert!(matches!(call, Call::Fn1210250 | Call::Fn12142f8), "preparation bypassed");
            self.effects.push(Effect::Prelude(call));
            99
        }
        fn call_with(&mut self, _: machine1::CallWith, _: u32) { panic!("unexpected control") }
        fn set_state(&mut self, state: State) { self.state = state; self.effects.push(Effect::State(state)); }
        fn image_control(&self, _: machine1::ImageControl) -> u8 { panic!("unexpected control read") }
        fn media_output(&self, _: machine1::MediaOutput) -> u32 { panic!("unexpected output read") }
    }

    fn opaque_payload() -> [MaybeUninit<u8>; 0xc4] {
        let mut payload = [MaybeUninit::uninit(); 0xc4];
        payload[0].write(0x6a);
        payload[0xc3].write(0x7b);
        // A distinct ignored representation cannot override the explicit word.
        for byte in &mut payload[4..8] { byte.write(0x33); }
        payload
    }

    #[test]
    fn actual_source_actions_prepare_opaque_receive_and_return_nested_result() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x119);
        let parameter = 0x1234_5678;
        for (action, prelude) in [(Action::Source12, None), (Action::Source13, Some(Call::Fn1210250)),
            (Action::Source14, Some(Call::Fn12142f8))] {
            let mut workspace = Workspace::new();
            let request = Machine1Request::from_parts(action, code, &payload, InitializedFields::Parameter(parameter)).unwrap();
            assert_eq!(request.dispatch(&mut workspace, |state, machine| state.receive(machine, parameter, 3, -17)), Ok(-17));
            let mut expected = Vec::new();
            if let Some(call) = prelude { expected.push(Effect::Prelude(call)); }
            expected.extend([Effect::Copy(0xd0, 0xc4), Effect::Output, Effect::Mode(0x1c, parameter),
                Effect::Event(0, 3), Effect::Dispatch(0)]);
            assert_eq!(workspace.effects, expected);
            assert_eq!(workspace.state, State::S3);
            assert_eq!(workspace.events[11], u16::MAX);
        }
    }

    #[test]
    fn actual_mode_actions_share_one_preset_and_use_the_real_dispatch_result() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x119);
        let mut workspace = Workspace::new();
        for (index, action, result, expected_state, state_changed) in [
            (0, Action::Mode02, 3, State::S3, false),
            (1, Action::Mode02, -8, State::S1, true),
            (2, Action::Mode03, 5, State::S1, false),
            (3, Action::Mode03, 3, State::S0, true),
        ] {
            let parameter = 0x1234 + index;
            let request = Machine1Request::from_parts(action, code, &payload, InitializedFields::Parameter(parameter)).unwrap();
            assert_eq!(request.dispatch(&mut workspace, |state, machine| state.receive(machine, parameter, 4, result)), Ok(result));
            let mut expected = vec![Effect::Copy(0xd0, 0xc4), Effect::Mode(0x1c, parameter), Effect::Output];
            if index == 0 { expected.extend([Effect::Preset, Effect::Latch]); }
            expected.extend([Effect::Event(11, 4), Effect::Dispatch(11)]);
            if state_changed { expected.push(Effect::State(expected_state)); }
            assert_eq!(workspace.effects, expected);
            assert!(workspace.preset);
            assert_eq!(workspace.state, expected_state);
            assert_eq!(workspace.events[0], u16::MAX);
            workspace.effects.clear();
        }
    }

    #[test]
    fn short_and_mismatched_requests_refuse_before_actual_machine1_effects() {
        let payload = opaque_payload();
        let code = PlaybackMessageCode::from_wire(0x119);
        let mut workspace = Workspace::new();
        for action in [Action::Source12, Action::Source13, Action::Source14, Action::Mode02, Action::Mode03] {
            assert_eq!(Machine1Request::from_parts(action, code, &payload[..0xc3], InitializedFields::Parameter(7))
                .and_then(|request| request.dispatch(&mut workspace, |_, _| panic!("short dispatch"))),
                Err(RequestError::Extent(PayloadTooShort { required: 0xc4, actual: 0xc3 })));
            assert_eq!(Machine1Request::from_parts(action, code, &payload, InitializedFields::None)
                .and_then(|request| request.dispatch(&mut workspace, |_, _| panic!("missing parameter dispatch"))), Err(RequestError::UnexpectedFields));
        }
        let code144 = PlaybackMessageCode::from_wire(0x144);
        workspace.prior_kind = 0x88;
        assert_eq!(Machine1Request::from_parts(Action::Mode02, code144, &payload, InitializedFields::None)
            .and_then(|request| request.dispatch(&mut workspace, |_, _| panic!("missing selected parameter"))), Err(RequestError::UnexpectedFields));
        assert!(workspace.effects.is_empty());
        workspace.assert_bytes(0, &[0x55; 0x260]);
        assert_eq!(workspace.mode, [0x99; 0x58 / 4]);
        assert_eq!(workspace.events, [u16::MAX; 96]);
        assert_eq!(workspace.state, State::S3);
        assert!(!workspace.preset);
    }

    #[test]
    fn unselected_mode_144_uses_the_real_zero_result_without_dispatch_or_parameter() {
        let payload = opaque_payload();
        let mut workspace = Workspace::new();
        let request = Machine1Request::from_parts(Action::Mode02, PlaybackMessageCode::from_wire(0x144),
            &payload, InitializedFields::None).unwrap();
        assert_eq!(request.dispatch(&mut workspace, |_, _| panic!("unselected dispatcher")), Ok(0));
        assert_eq!(workspace.effects, [
            Effect::Copy(0xd0, 0xc4), Effect::Output, Effect::Mode(0x18, 0), Effect::State(State::S1),
        ]);
        assert_eq!(workspace.state, State::S1);
        assert_eq!(workspace.events, [u16::MAX; 96]);
        assert_eq!(workspace.mode[0x1c / 4], 0x99);
        workspace.assert_bytes(0xd0, &[0x6a]);
        workspace.assert_bytes(0x193, &[0x7b]);
    }
}
