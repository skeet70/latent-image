//! Actual source preparation at 0x0120b40c and mode preparation at 0x0120cab0.
//! The dispatch caller consumes the returned machine selector.
//!
//! Bound to x70view 55436fc85c0560dd252b0410af6f2427fe198cd3 and the
//! authenticated overlay47 image identified in `playback_consumer`.
//! Preparation selects an event and can invoke the caller's nested dispatcher.
//! Root/source/mode action execution and asynchronous cancellation remain open.

use core::ptr::{copy, read_volatile, write_volatile};
use super::playback_consumer::{PlaybackMessageCode, PlaybackModeCommand, PlaybackSourceKind, PlaybackWorkMode};

const MESSAGE: usize = 0x014e_a6e4;
const MODE: usize = 0x014e_a678;
const CANCEL_FLAG: usize = 0x0151_14f1;

unsafe extern "C" {
    fn xm1_power_output_route_set_requested_level(slot: u32, level: u32, unused: u32) -> i32;
    fn xm1_scanout_mode_preset(selector: u32) -> i32;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum RootSelector {
    Selection100 = 0,
    Selection101 = 1,
    Selection102 = 2,
    Request103To119 = 3,
    Selection11e = 4,
    Request145Or146 = 5,
    Request128To141 = 6,
    Request11aOr11b = 7,
    Completion2a09 = 8,
    Completion560c = 9,
    Completion4f08 = 10,
    Other = 11,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum ModeSelector {
    Request142 = 0,
    Request144Kind87 = 1,
    Request144Kind88 = 2,
    Request143 = 3,
    Request103To119 = 4,
    Request102 = 5,
    Completion2a09 = 6,
    Completion2a0a = 7,
    Other = 8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PayloadTooShort {
    pub required: usize,
    pub actual: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackMachine(u8);

impl PlaybackMachine {
    pub const fn from_abi(value: u32) -> Option<Self> {
        if value < 96 { Some(Self(value as u8)) } else { None }
    }

    pub const fn index(self) -> usize { self.0 as usize }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackMachineEvent(pub u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackMachineCursor(pub u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackMessageOffset(usize);

impl PlaybackMessageOffset {
    pub const fn from_abi(offset: usize) -> Option<Self> {
        if offset & 3 == 0 && offset <= 0x25c { Some(Self(offset)) } else { None }
    }

    pub const fn bytes(self) -> usize { self.0 }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackModeOffset(usize);

impl PlaybackModeOffset {
    pub const fn from_abi(offset: usize) -> Option<Self> {
        if offset & 3 == 0 && offset <= 0x54 { Some(Self(offset)) } else { None }
    }

    pub const fn bytes(self) -> usize { self.0 }
}

pub struct NativePlaybackContext {
    _mapped: (),
}

impl NativePlaybackContext {
    /// # Safety
    /// Playback RAM, the output route state and its device registers must be mapped and initialized. The caller must serialize all access to the playback context. Source payloads must remain readable throughout each call.
    pub const unsafe fn new() -> Self {
        Self { _mapped: () }
    }

    pub fn message_code(&self) -> PlaybackMessageCode {
        PlaybackMessageCode::from_wire(unsafe { read_volatile(MESSAGE as *const u16) })
    }

    pub fn message_word(&self, offset: PlaybackMessageOffset) -> u32 {
        Self::word(MESSAGE + offset.0)
    }

    pub fn mode_word(&self, offset: PlaybackModeOffset) -> u32 {
        Self::word(MODE + offset.0)
    }

    pub fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) {
        Self::set_word(MODE + offset.0, value);
    }

    pub fn machine_event(&self, machine: PlaybackMachine) -> PlaybackMachineEvent {
        PlaybackMachineEvent(unsafe { read_volatile((0x014e_a4ec + machine.index() * 2) as *const u16) })
    }

    pub fn set_machine_event(&mut self, machine: PlaybackMachine, event: PlaybackMachineEvent) {
        unsafe { write_volatile((0x014e_a4ec + machine.index() * 2) as *mut u16, event.0) };
    }

    pub fn machine_cursor(&self, machine: PlaybackMachine) -> PlaybackMachineCursor {
        PlaybackMachineCursor(unsafe { read_volatile((0x014e_a5ac + machine.index() * 2) as *const u16) })
    }

    pub fn set_machine_cursor(&mut self, machine: PlaybackMachine, cursor: PlaybackMachineCursor) {
        unsafe { write_volatile((0x014e_a5ac + machine.index() * 2) as *mut u16, cursor.0) };
    }

    /// # Safety
    /// The incoming payload pointer must cover `length` readable bytes, and the destination must cover `length` writable bytes.
    pub unsafe fn copy_message_payload(&mut self, destination: PlaybackMessageOffset, length: usize) {
        let source = Self::word(MESSAGE + 8) as *const u8;
        unsafe { copy(source, (MESSAGE + destination.0) as *mut u8, length) };
    }

    fn word(address: usize) -> u32 {
        unsafe { read_volatile(address as *const u32) }
    }

    fn set_word(address: usize, value: u32) {
        unsafe { write_volatile(address as *mut u32, value) }
    }
}

/// Selects which preparation routine and nested machine consume the received message.
#[derive(Clone, Copy)]
pub enum Preparation { Source, Mode }

impl Preparation {
    pub fn payload_bytes(self, code: PlaybackMessageCode) -> usize {
        let code = code.wire();
        match self {
            Self::Source if code & 0x7f00 == 0x0100 => 0xc4,
            Self::Source => match code { 0x2a09 => 0x3c, 0x560c => 0x24, 0x4f08 => 4, _ => 0 },
            Self::Mode => match code { 0x0102..=0x0119 | 0x0142..=0x0144 => 0xc4, 0x2a09..=0x2a0a => 0x3c, _ => 0 },
        }
    }
}

/// A copy of the source-bound extent into its message workspace region.
/// Only the shared preparation logic constructs this checked pair.
pub struct PreparedPayload<'a> {
    destination: PlaybackMessageOffset,
    bytes: &'a [u8],
}

impl<'a> PreparedPayload<'a> {
    pub fn destination(&self) -> PlaybackMessageOffset { self.destination }
    pub fn bytes(&self) -> &'a [u8] { self.bytes }
}

/// Workspace operations used by both preparation routines, within one queue context.
pub trait PreparationWorkspace {
    fn message_word(&self, offset: PlaybackMessageOffset) -> u32;
    fn mode_word(&self, offset: PlaybackModeOffset) -> u32;
    fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32);
    fn copy_payload(&mut self, payload: PreparedPayload<'_>);
    fn set_cancelled(&mut self, cancelled: bool);
    fn set_work_mode(&mut self, mode: PlaybackWorkMode);
    fn request_output(&mut self);
    fn preset_latched(&self) -> bool;
    fn apply_mode_preset(&mut self);
    fn set_preset_latched(&mut self);
    fn set_machine_event(&mut self, machine: PlaybackMachine, event: PlaybackMachineEvent);
}

impl PreparationWorkspace for NativePlaybackContext {
    fn message_word(&self, offset: PlaybackMessageOffset) -> u32 { self.message_word(offset) }
    fn mode_word(&self, offset: PlaybackModeOffset) -> u32 { self.mode_word(offset) }
    fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) { self.set_mode_word(offset, value); }

    fn copy_payload(&mut self, payload: PreparedPayload<'_>) {
        unsafe { copy(payload.bytes.as_ptr(), (MESSAGE + payload.destination.0) as *mut u8, payload.bytes.len()) };
    }

    fn set_cancelled(&mut self, cancelled: bool) {
        unsafe { write_volatile(CANCEL_FLAG as *mut u8, u8::from(cancelled)) };
    }

    fn set_work_mode(&mut self, mode: PlaybackWorkMode) {
        Self::set_word(0x014e_a6d8, mode as u32);
    }

    fn request_output(&mut self) {
        unsafe { xm1_power_output_route_set_requested_level(2, 8, 0) };
    }

    fn preset_latched(&self) -> bool { Self::word(0x014e_a6d4) != 0 }

    fn apply_mode_preset(&mut self) {
        unsafe { xm1_scanout_mode_preset(1) };
    }

    fn set_preset_latched(&mut self) { Self::set_word(0x014e_a6d4, 1); }

    fn set_machine_event(&mut self, machine: PlaybackMachine, event: PlaybackMachineEvent) {
        self.set_machine_event(machine, event);
    }
}

fn copy_payload(workspace: &mut impl PreparationWorkspace, payload: &[u8], offset: usize, length: usize) -> Result<(), PayloadTooShort> {
    let source = payload.get(..length).ok_or(PayloadTooShort { required: length, actual: payload.len() })?;
    workspace.copy_payload(PreparedPayload { destination: PlaybackMessageOffset(offset), bytes: source });
    Ok(())
}

fn copy_mode_word(workspace: &mut impl PreparationWorkspace, destination: usize, source: usize) {
    let value = workspace.message_word(PlaybackMessageOffset(source));
    workspace.set_mode_word(PlaybackModeOffset(destination), value);
}

fn apply_source_kind(workspace: &mut impl PreparationWorkspace) {
    let command = PlaybackModeCommand::from_wire(workspace.mode_word(PlaybackModeOffset(0x28)));
    let source = PlaybackSourceKind::from_wire(workspace.message_word(PlaybackMessageOffset(0xe8)));
    workspace.set_work_mode(source.work_mode(command));
}

fn prepare_source(workspace: &mut impl PreparationWorkspace, code: PlaybackMessageCode, payload: &[u8]) -> Result<Option<RootSelector>, PayloadTooShort> {
    let code = code.wire();
    if code & 0x7f00 == 0x0100 {
        copy_payload(workspace, payload, 0xd0, 0xc4)?;
        workspace.request_output();
        let event = match code {
            0x0100 => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                workspace.set_mode_word(PlaybackModeOffset(0x18), 0);
                copy_mode_word(workspace, 0x28, 0xec);
                copy_mode_word(workspace, 0x34, 0x12c);
                apply_source_kind(workspace);
                RootSelector::Selection100
            }
            0x0101 => {
                copy_mode_word(workspace, 0x20, 0xd4);
                workspace.set_mode_word(PlaybackModeOffset(0x18), 0);
                let cancelled = workspace.message_word(PlaybackMessageOffset(0xe4)) == 0x80;
                workspace.set_cancelled(cancelled);
                RootSelector::Selection101
            }
            0x0102 => RootSelector::Selection102,
            0x0103..=0x0119 => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                RootSelector::Request103To119
            }
            0x011e => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                workspace.set_mode_word(PlaybackModeOffset(0x18), 8);
                copy_mode_word(workspace, 0x28, 0xec);
                apply_source_kind(workspace);
                RootSelector::Selection11e
            }
            0x0145..=0x0146 => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                RootSelector::Request145Or146
            }
            0x0128..=0x0141 => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                RootSelector::Request128To141
            }
            0x011a..=0x011b => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                RootSelector::Request11aOr11b
            }
            _ => return Ok(None),
        };
        Ok(Some(event))
    } else {
        let event = match code {
            0x2a09 => {
                copy_payload(workspace, payload, 0x194, 0x3c)?;
                RootSelector::Completion2a09
            }
            0x560c => {
                copy_payload(workspace, payload, 0x1d0, 0x24)?;
                RootSelector::Completion560c
            }
            0x4f08 => {
                copy_payload(workspace, payload, 0x254, 4)?;
                RootSelector::Completion4f08
            }
            _ => RootSelector::Other,
        };
        Ok(Some(event))
    }
}

fn prepare_mode(workspace: &mut impl PreparationWorkspace, code: PlaybackMessageCode, payload: &[u8]) -> Result<Option<ModeSelector>, PayloadTooShort> {
    let code = code.wire();
    if (0x0142..=0x0144).contains(&code) {
        copy_payload(workspace, payload, 0xd0, 0xc4)?;
        workspace.request_output();
        workspace.set_mode_word(PlaybackModeOffset(0x18), 0);
        let event = match code {
            0x0142 => {
                copy_mode_word(workspace, 0x1c, 0xd4);
                ModeSelector::Request142
            }
            0x0143 => {
                copy_mode_word(workspace, 0x20, 0xd4);
                ModeSelector::Request143
            }
            _ => match workspace.message_word(PlaybackMessageOffset(0x34)) {
                0x87 => {
                    copy_mode_word(workspace, 0x1c, 0xd4);
                    ModeSelector::Request144Kind87
                }
                0x88 => {
                    copy_mode_word(workspace, 0x1c, 0xd4);
                    ModeSelector::Request144Kind88
                }
                _ => return Ok(None),
            },
        };
        Ok(Some(event))
    } else if code & 0x7f00 == 0x0100 {
        match code {
            0x0103..=0x0119 => {
                copy_payload(workspace, payload, 0xd0, 0xc4)?;
                copy_mode_word(workspace, 0x1c, 0xd4);
                workspace.request_output();
                if !workspace.preset_latched() {
                    workspace.apply_mode_preset();
                    workspace.set_preset_latched();
                }
                Ok(Some(ModeSelector::Request103To119))
            }
            0x0102 => {
                copy_payload(workspace, payload, 0xd0, 0xc4)?;
                workspace.request_output();
                Ok(Some(ModeSelector::Request102))
            }
            _ => Ok(None),
        }
    } else {
        let event = match code {
            0x2a09 => {
                copy_payload(workspace, payload, 0x194, 0x3c)?;
                ModeSelector::Completion2a09
            }
            0x2a0a => {
                copy_payload(workspace, payload, 0x194, 0x3c)?;
                ModeSelector::Completion2a0a
            }
            _ => ModeSelector::Other,
        };
        Ok(Some(event))
    }
}

/// Prepare the current message, publish any selected event, and return the nested
/// dispatcher's result. An unselected message returns zero without dispatch.
pub fn prepare_and_dispatch<W: PreparationWorkspace>(
    workspace: &mut W,
    preparation: Preparation,
    code: PlaybackMessageCode,
    payload: &[u8],
    dispatch: impl FnOnce(&mut W, PlaybackMachine) -> i32,
) -> Result<i32, PayloadTooShort> {
    let (machine, selected) = match preparation {
        Preparation::Source => (PlaybackMachine(0), prepare_source(workspace, code, payload)?.map(|event| event as u16)),
        Preparation::Mode => (PlaybackMachine(11), prepare_mode(workspace, code, payload)?.map(|event| event as u16)),
    };
    if let Some(event) = selected {
        workspace.set_machine_event(machine, PlaybackMachineEvent(event));
        Ok(dispatch(workspace, machine))
    } else {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNSELECTED: PlaybackMachineEvent = PlaybackMachineEvent(u16::MAX);

    struct Workspace {
        message: [u8; 0x260],
        mode: [u32; 0x58 / 4],
        events: [PlaybackMachineEvent; 96],
        cancelled: bool,
        work_mode: PlaybackWorkMode,
        output_requests: usize,
        preset: bool,
        preset_calls: usize,
        dispatches: usize,
    }

    impl Workspace {
        fn new() -> Self {
            Self {
                message: [0x55; 0x260],
                mode: [0x99; 0x58 / 4],
                events: [UNSELECTED; 96],
                cancelled: false,
                work_mode: PlaybackWorkMode::One,
                output_requests: 0,
                preset: false,
                preset_calls: 0,
                dispatches: 0,
            }
        }

        fn run(&mut self, preparation: Preparation, code: u16, payload: &[u8], dispatch: impl FnOnce(&mut Self, PlaybackMachine) -> i32) -> Result<i32, PayloadTooShort> {
            let code = PlaybackMessageCode::from_wire(code);
            prepare_and_dispatch(self, preparation, code, payload, |workspace, machine| {
                workspace.dispatches += 1;
                dispatch(workspace, machine)
            })
        }
    }

    impl PreparationWorkspace for Workspace {
        fn message_word(&self, offset: PlaybackMessageOffset) -> u32 {
            u32::from_le_bytes(self.message[offset.bytes()..offset.bytes() + 4].try_into().unwrap())
        }
        fn mode_word(&self, offset: PlaybackModeOffset) -> u32 { self.mode[offset.bytes() / 4] }
        fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) {
            self.mode[offset.bytes() / 4] = value;
        }
        fn copy_payload(&mut self, payload: PreparedPayload<'_>) {
            let offset = payload.destination().bytes();
            self.message[offset..offset + payload.bytes().len()].copy_from_slice(payload.bytes());
        }
        fn set_cancelled(&mut self, cancelled: bool) { self.cancelled = cancelled; }
        fn set_work_mode(&mut self, mode: PlaybackWorkMode) { self.work_mode = mode; }
        fn request_output(&mut self) { self.output_requests += 1; }
        fn preset_latched(&self) -> bool { self.preset }
        fn apply_mode_preset(&mut self) {
            assert!(!self.preset);
            self.preset_calls += 1;
        }
        fn set_preset_latched(&mut self) { self.preset = true; }
        fn set_machine_event(&mut self, machine: PlaybackMachine, event: PlaybackMachineEvent) {
            self.events[machine.index()] = event;
        }
    }

    fn set_word(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn source_selection_prepares_workspace_before_returning_nested_result() {
        let mut workspace = Workspace::new();
        let mut payload = [0xa5; 0xc4];
        set_word(&mut payload, 0x04, 0x1234);
        set_word(&mut payload, 0x18, 0xcf);
        set_word(&mut payload, 0x1c, 0xd2);
        set_word(&mut payload, 0x5c, 0x56);
        let result = workspace.run(Preparation::Source, 0x0100, &payload, |state, machine| {
            assert_eq!(machine.index(), 0);
            assert_eq!(state.events[0], PlaybackMachineEvent(0));
            assert_eq!(state.mode[0x1c / 4], 0x1234);
            assert_eq!(state.mode[0x18 / 4], 0);
            assert_eq!(state.mode[0x28 / 4], 0xd2);
            assert_eq!(state.mode[0x34 / 4], 0x56);
            assert_eq!(state.work_mode, PlaybackWorkMode::Nine);
            assert_eq!(state.output_requests, 1);
            -17
        });
        assert_eq!(result, Ok(-17));
        assert_eq!(workspace.dispatches, 1);
        assert_eq!(&workspace.message[0xd0..0x194], &payload);
        assert_eq!(workspace.message[0xcf], 0x55);
        assert_eq!(workspace.message[0x194], 0x55);
        assert_eq!(workspace.events[11], UNSELECTED);
    }

    #[test]
    fn source_secondary_selection_sets_and_clears_cancellation() {
        let mut workspace = Workspace::new();
        let mut payload = [0; 0xc4];
        set_word(&mut payload, 4, 0xdef);
        for (word, cancelled) in [(0x80, true), (0x180, false)] {
            set_word(&mut payload, 0x14, word);
            assert_eq!(workspace.run(Preparation::Source, 0x0101, &payload, |state, machine| {
                assert_eq!(machine.index(), 0);
                assert_eq!(state.events[0], PlaybackMachineEvent(1));
                assert_eq!(state.mode[0x20 / 4], 0xdef);
                assert_eq!(state.mode[0x1c / 4], 0x99);
                assert_eq!(state.mode[0x18 / 4], 0);
                assert_eq!(state.cancelled, cancelled);
                3
            }), Ok(3));
        }
        assert_eq!(workspace.dispatches, 2);
        assert_eq!(workspace.output_requests, 2);
    }

    #[test]
    fn source_no_event_still_copies_family_payload_and_requests_output() {
        let mut workspace = Workspace::new();
        let payload = [0x23; 0xc4];
        assert_eq!(workspace.run(Preparation::Source, 0x8100, &payload, |_, _| panic!("unselected source dispatched")), Ok(0));
        assert_eq!(&workspace.message[0xd0..0x194], &payload);
        assert_eq!(workspace.output_requests, 1);
        assert_eq!(workspace.mode, [0x99; 0x58 / 4]);
        assert_eq!(workspace.events, [UNSELECTED; 96]);
        assert_eq!(workspace.dispatches, 0);
    }

    #[test]
    fn mode_144_selects_using_existing_message_and_clears_step_even_if_unselected() {
        for (kind, event) in [(0x87, Some(1)), (0x88, Some(2)), (0x89, None)] {
            let mut workspace = Workspace::new();
            set_word(&mut workspace.message, 0x34, kind);
            let mut payload = [0x4b; 0xc4];
            set_word(&mut payload, 4, 0x765);
            let result = workspace.run(Preparation::Mode, 0x0144, &payload, |state, machine| {
                assert_eq!(machine.index(), 11);
                assert_eq!(state.events[11], PlaybackMachineEvent(event.expect("unselected mode dispatched")));
                assert_eq!(state.mode[0x1c / 4], 0x765);
                assert_eq!(state.mode[0x18 / 4], 0);
                assert_eq!(state.output_requests, 1);
                3
            });
            assert_eq!(result, Ok(if event.is_some() { 3 } else { 0 }));
            assert_eq!(workspace.dispatches, usize::from(event.is_some()));
            assert_eq!(workspace.events[11], event.map(PlaybackMachineEvent).unwrap_or(UNSELECTED));
            assert_eq!(workspace.events[0], UNSELECTED);
            assert_eq!(workspace.mode[0x18 / 4], 0);
            assert_eq!(workspace.mode[0x1c / 4], if event.is_some() { 0x765 } else { 0x99 });
            assert_eq!(&workspace.message[0xd0..0x194], &payload);
            assert_eq!(workspace.output_requests, 1);
        }
    }

    #[test]
    fn repeated_mode_request_latches_preset_once_and_preserves_nested_results() {
        let mut workspace = Workspace::new();
        let mut payload = [0; 0xc4];
        for (value, result) in [(14, 3), (19, 5)] {
            set_word(&mut payload, 4, value);
            assert_eq!(workspace.run(Preparation::Mode, 0x0103, &payload, |state, machine| {
                assert_eq!(machine.index(), 11);
                assert_eq!(state.events[11], PlaybackMachineEvent(4));
                assert_eq!(state.mode[0x1c / 4], value);
                assert_eq!(state.mode[0x18 / 4], 0x99);
                assert!(state.preset);
                assert_eq!(state.preset_calls, 1);
                result
            }), Ok(result));
        }
        assert_eq!(workspace.dispatches, 2);
        assert_eq!(workspace.output_requests, 2);
        assert_eq!(workspace.preset_calls, 1);
    }

    #[test]
    fn mode_ignores_other_family_requests_without_preparing_or_dispatching() {
        let mut workspace = Workspace::new();
        assert_eq!(workspace.run(Preparation::Mode, 0x0100, &[], |_, _| panic!("unselected mode dispatched")), Ok(0));
        assert_eq!(workspace.message, [0x55; 0x260]);
        assert_eq!(workspace.mode, [0x99; 0x58 / 4]);
        assert_eq!(workspace.events, [UNSELECTED; 96]);
        assert_eq!(workspace.output_requests, 0);
        assert_eq!(workspace.dispatches, 0);
    }

    #[test]
    fn completion_payloads_use_the_native_entry_extent_and_select_their_machine() {
        let payload = [0x87; 0xc4];
        for (preparation, code, destination, length, machine, event) in [
            (Preparation::Source, 0x2a09, 0x194, 0x3c, 0, 8),
            (Preparation::Source, 0x560c, 0x1d0, 0x24, 0, 9),
            (Preparation::Source, 0x4f08, 0x254, 4, 0, 10),
            (Preparation::Mode, 0x2a09, 0x194, 0x3c, 11, 6),
            (Preparation::Mode, 0x2a0a, 0x194, 0x3c, 11, 7),
        ] {
            let mut workspace = Workspace::new();
            let extent = preparation.payload_bytes(PlaybackMessageCode::from_wire(code));
            assert_eq!(extent, length);
            assert_eq!(workspace.run(preparation, code, &payload[..extent], |state, selected| {
                assert_eq!(selected.index(), machine);
                assert_eq!(state.events[machine], PlaybackMachineEvent(event));
                assert_eq!(&state.message[destination..destination + length], &payload[..length]);
                9
            }), Ok(9));
            assert_eq!(workspace.dispatches, 1);
            assert_eq!(workspace.message[destination - 1], 0x55);
            assert_eq!(workspace.message[destination + length], 0x55);
            assert_eq!(workspace.output_requests, 0);
        }
    }

    #[test]
    fn short_payload_returns_before_workspace_changes_or_dispatch() {
        for preparation in [Preparation::Source, Preparation::Mode] {
            let mut workspace = Workspace::new();
            assert_eq!(workspace.run(preparation, 0x0103, &[0; 0xc3], |_, _| panic!("short payload dispatched")),
                Err(PayloadTooShort { required: 0xc4, actual: 0xc3 }));
            assert_eq!(workspace.message, [0x55; 0x260]);
            assert_eq!(workspace.mode, [0x99; 0x58 / 4]);
            assert_eq!(workspace.events, [UNSELECTED; 96]);
            assert_eq!(workspace.output_requests, 0);
            assert_eq!(workspace.dispatches, 0);
        }
    }
}
