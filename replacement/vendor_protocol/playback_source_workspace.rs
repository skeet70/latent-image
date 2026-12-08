//! Actual source preparation at 0x0120b40c and mode preparation at 0x0120cab0.
//! The dispatch caller consumes the returned machine selector.
//!
//! Bound to x70view 55436fc85c0560dd252b0410af6f2427fe198cd3 and the
//! authenticated overlay47 image identified in `playback_consumer`.
//! Preparation selects an event and can invoke the caller's nested dispatcher.
//! Nested root/mode machine execution and asynchronous cancellation remain open.

use core::{mem::MaybeUninit, ptr::{read_volatile, write_volatile}};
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
    /// Playback RAM and the retained route state must be mapped; the state words consulted
    /// by this context must be initialized. The caller serializes access to the context.
    pub const unsafe fn new() -> Self {
        Self { _mapped: () }
    }

    pub fn message_code(&self) -> PlaybackMessageCode {
        PlaybackMessageCode::from_wire(unsafe { read_volatile(MESSAGE as *const u16) })
    }

    fn prior_mode_kind(&self) -> u32 {
        Self::word(MESSAGE + 0x34)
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


    fn word(address: usize) -> u32 {
        unsafe { read_volatile(address as *const u32) }
    }

    fn set_word(address: usize, value: u32) {
        unsafe { write_volatile(address as *mut u32, value) }
    }
}

impl NativePlaybackContext {
    /// # Safety
    /// The payload must be the source-bound extent of this received message,
    /// disjoint from the preparation destination. Only the words actually
    /// consumed for this code and preparation need to be initialized; for
    /// mode 0144, that includes the parameter only for prior kind 87 or 88.
    /// The prior mode kind, when used, must also be initialized.
    pub(crate) unsafe fn prepare_received(
        &mut self, preparation: Preparation, code: PlaybackMessageCode,
        payload: &[MaybeUninit<u8>], dispatch: impl FnOnce(&mut Self, PlaybackMachine) -> i32,
    ) -> Result<i32, RequestError> {
        let request = PreparationRequest::checked(preparation, code, PayloadContents::Native(payload)).map_err(RequestError::Extent)?;
        prepare_and_dispatch(self, request, dispatch)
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

/// Words actually used by preparation, relative to the incoming family payload.
#[derive(Clone, Copy)]
#[repr(usize)]
enum PayloadWord {
    Parameter = 4,
    Cancellation = 0x14,
    SourceKind = 0x18,
    Command = 0x1c,
    Additional = 0x5c,
}
impl PayloadWord {
    const ALL: [Self; 5] = [Self::Parameter, Self::Cancellation, Self::SourceKind, Self::Command, Self::Additional];
}

/// The explicitly initialized subset a portable caller supplies. Everything
/// else in the copied extent remains opaque, including unwritten bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitializedFields {
    None,
    Parameter(u32),
    Cancellation { parameter: u32, word: u32 },
    Source { parameter: u32, kind: u32, command: u32 },
    Selection { parameter: u32, kind: u32, command: u32, additional: u32 },
}
impl InitializedFields {
    fn matches(self, preparation: Preparation, code: PlaybackMessageCode) -> bool {
        use InitializedFields as F;
        use Preparation as P;
        match (preparation, code.wire()) {
            (P::Source, 0x0100) => matches!(self, F::Selection { .. }),
            (P::Source, 0x0101) => matches!(self, F::Cancellation { .. }),
            (P::Source, 0x011e) => matches!(self, F::Source { .. }),
            (P::Source, 0x0103..=0x011b | 0x0128..=0x0141 | 0x0145..=0x0146) |
            (P::Mode, 0x0103..=0x0119 | 0x0142..=0x0143) => matches!(self, F::Parameter(_)),
            (P::Mode, 0x0144) => matches!(self, F::None | F::Parameter(_)),
            _ => self == F::None,
        }
    }

    fn value(self, word: PayloadWord) -> Option<u32> {
        use InitializedFields as F;
        use PayloadWord as W;
        match (self, word) {
            (F::Parameter(parameter) | F::Cancellation { parameter, .. } |
             F::Source { parameter, .. } | F::Selection { parameter, .. }, W::Parameter) => Some(parameter),
            (F::Cancellation { word, .. }, W::Cancellation) => Some(word),
            (F::Source { kind, .. } | F::Selection { kind, .. }, W::SourceKind) => Some(kind),
            (F::Source { command, .. } | F::Selection { command, .. }, W::Command) => Some(command),
            (F::Selection { additional, .. }, W::Additional) => Some(additional),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestError {
    Extent(PayloadTooShort),
    UnexpectedFields,
    /// A generic workspace selected a parameter-consuming mode after the
    /// payload copy, output request and step update. Those effects stand.
    MissingSelectedParameterAfterEffects,
}

#[derive(Clone, Copy)]
enum PayloadContents<'a> {
    Initialized(&'a [u8]),
    Parts { opaque: &'a [MaybeUninit<u8>], fields: InitializedFields },
    // Only the narrowly scoped native receive entry constructs this view;
    // native selected word reads retain their original post-copy timing.
    Native(&'a [MaybeUninit<u8>]),
}
impl PayloadContents<'_> {
    fn len(self) -> usize {
        match self {
            Self::Initialized(bytes) => bytes.len(),
            Self::Parts { opaque, .. } | Self::Native(opaque) => opaque.len(),
        }
    }

    fn word(self, word: PayloadWord) -> u32 {
        match self {
            Self::Initialized(bytes) => {
                let offset = word as usize;
                u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
            }
            Self::Parts { fields, .. } => fields.value(word).expect("checked initialized field"),
            Self::Native(_) => NativePlaybackContext::word(MESSAGE + 0xd0 + word as usize),
        }
    }

    fn copy_to(self, destination: &mut [MaybeUninit<u8>]) {
        let length = destination.len();
        match self {
            Self::Initialized(bytes) => {
                for (dst, &src) in destination.iter_mut().zip(&bytes[..length]) {
                    dst.write(src);
                }
            }
            Self::Native(opaque) => destination.copy_from_slice(&opaque[..length]),
            Self::Parts { opaque, fields } => {
                // The explicit words are authoritative. Never read an opaque
                // byte as initialized, or copy an unspecified version of a
                // known word to the destination.
                let mut start = 0;
                for word in PayloadWord::ALL {
                    if let Some(value) = fields.value(word) {
                        let offset = word as usize;
                        destination[start..offset].copy_from_slice(&opaque[start..offset]);
                        for (dst, src) in destination[offset..offset + 4].iter_mut().zip(value.to_le_bytes()) {
                            dst.write(src);
                        }
                        start = offset + 4;
                    }
                }
                destination[start..].copy_from_slice(&opaque[start..length]);
            }
        }
    }
}

/// A receive checked before any action, including its preparatory effects.
pub struct PreparationRequest<'a> {
    preparation: Preparation,
    code: PlaybackMessageCode,
    contents: PayloadContents<'a>,
}
impl<'a> PreparationRequest<'a> {
    fn checked(preparation: Preparation, code: PlaybackMessageCode, contents: PayloadContents<'a>) -> Result<Self, PayloadTooShort> {
        let required = preparation.payload_bytes(code);
        let actual = contents.len();
        if actual < required { return Err(PayloadTooShort { required, actual }); }
        Ok(Self { preparation, code, contents })
    }

    pub fn from_initialized(preparation: Preparation, code: PlaybackMessageCode, bytes: &'a [u8]) -> Result<Self, PayloadTooShort> {
        Self::checked(preparation, code, PayloadContents::Initialized(bytes))
    }

    /// The opaque extent excludes the meaning of the explicitly supplied
    /// words: those values are inserted at their known offsets during copy.
    /// For mode 0144 the parameter may be omitted when the prior kind sampled
    /// during preparation selects no event.
    pub fn from_parts(preparation: Preparation, code: PlaybackMessageCode,
        opaque: &'a [MaybeUninit<u8>], fields: InitializedFields) -> Result<Self, RequestError> {
        let request = Self::checked(preparation, code, PayloadContents::Parts { opaque, fields }).map_err(RequestError::Extent)?;
        if !fields.matches(preparation, code) { return Err(RequestError::UnexpectedFields); }
        Ok(request)
    }

    pub(crate) fn code(&self) -> PlaybackMessageCode { self.code }

    fn parameter_available(&self) -> bool {
        !matches!(self.contents, PayloadContents::Parts { fields: InitializedFields::None, .. })
    }

    /// Only the ordinary receiver can reserve this stable, owner-held kind
    /// across the action. A generic workspace must instead sample it after
    /// the preceding preparation effects.
    pub(crate) fn check_stable_kind(&self, kind: u32) -> Result<(), RequestError> {
        if matches!((self.preparation, self.code.wire(), kind), (Preparation::Mode, 0x0144, 0x87 | 0x88)) &&
            !self.parameter_available() {
            return Err(RequestError::UnexpectedFields);
        }
        Ok(())
    }

    fn copy_payload(&self, workspace: &mut impl PreparationWorkspace, offset: usize, length: usize) {
        workspace.copy_payload(PreparedPayload { destination: PlaybackMessageOffset(offset), contents: self.contents, length });
    }

    fn word(&self, word: PayloadWord) -> u32 { self.contents.word(word) }
}

/// A checked copy of the specified extent into the message workspace.
pub struct PreparedPayload<'a> {
    destination: PlaybackMessageOffset,
    contents: PayloadContents<'a>,
    length: usize,
}
impl PreparedPayload<'_> {
    pub fn destination(&self) -> PlaybackMessageOffset { self.destination }
    pub fn len(&self) -> usize { self.length }
    pub fn is_empty(&self) -> bool { self.length == 0 }
    pub fn copy_to(&self, destination: &mut [MaybeUninit<u8>]) {
        assert_eq!(destination.len(), self.length);
        self.contents.copy_to(destination);
    }
}

/// Workspace operations used by both preparation routines, within one queue context.
pub trait PreparationWorkspace {
    fn prior_mode_kind(&self) -> u32;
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
    fn prior_mode_kind(&self) -> u32 { self.prior_mode_kind() }
    fn mode_word(&self, offset: PlaybackModeOffset) -> u32 { self.mode_word(offset) }
    fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) { self.set_mode_word(offset, value); }

    fn copy_payload(&mut self, payload: PreparedPayload<'_>) {
        let destination = unsafe { core::slice::from_raw_parts_mut(
            (MESSAGE + payload.destination.0) as *mut MaybeUninit<u8>, payload.len()) };
        payload.copy_to(destination);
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


fn copy_mode_word(workspace: &mut impl PreparationWorkspace, request: &PreparationRequest<'_>, destination: usize, word: PayloadWord) {
    workspace.set_mode_word(PlaybackModeOffset(destination), request.word(word));
}

fn apply_source_kind(workspace: &mut impl PreparationWorkspace, request: &PreparationRequest<'_>) {
    let command = PlaybackModeCommand::from_wire(workspace.mode_word(PlaybackModeOffset(0x28)));
    let source = PlaybackSourceKind::from_wire(request.word(PayloadWord::SourceKind));
    workspace.set_work_mode(source.work_mode(command));
}

fn prepare_source(workspace: &mut impl PreparationWorkspace, request: &PreparationRequest<'_>) -> Option<RootSelector> {
    use PayloadWord as W;
    let code = request.code.wire();
    if code & 0x7f00 == 0x0100 {
        request.copy_payload(workspace, 0xd0, 0xc4);
        workspace.request_output();
        let event = match code {
            0x0100 => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                workspace.set_mode_word(PlaybackModeOffset(0x18), 0);
                copy_mode_word(workspace, request, 0x28, W::Command);
                copy_mode_word(workspace, request, 0x34, W::Additional);
                apply_source_kind(workspace, request);
                RootSelector::Selection100
            }
            0x0101 => {
                copy_mode_word(workspace, request, 0x20, W::Parameter);
                workspace.set_mode_word(PlaybackModeOffset(0x18), 0);
                let cancelled = request.word(W::Cancellation) == 0x80;
                workspace.set_cancelled(cancelled);
                RootSelector::Selection101
            }
            0x0102 => RootSelector::Selection102,
            0x0103..=0x0119 => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                RootSelector::Request103To119
            }
            0x011e => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                workspace.set_mode_word(PlaybackModeOffset(0x18), 8);
                copy_mode_word(workspace, request, 0x28, W::Command);
                apply_source_kind(workspace, request);
                RootSelector::Selection11e
            }
            0x0145..=0x0146 => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                RootSelector::Request145Or146
            }
            0x0128..=0x0141 => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                RootSelector::Request128To141
            }
            0x011a..=0x011b => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                RootSelector::Request11aOr11b
            }
            _ => return None,
        };
        Some(event)
    } else {
        let event = match code {
            0x2a09 => {
                request.copy_payload(workspace, 0x194, 0x3c);
                RootSelector::Completion2a09
            }
            0x560c => {
                request.copy_payload(workspace, 0x1d0, 0x24);
                RootSelector::Completion560c
            }
            0x4f08 => {
                request.copy_payload(workspace, 0x254, 4);
                RootSelector::Completion4f08
            }
            _ => RootSelector::Other,
        };
        Some(event)
    }
}

fn prepare_mode(workspace: &mut impl PreparationWorkspace, request: &PreparationRequest<'_>) -> Result<Option<ModeSelector>, RequestError> {
    use PayloadWord as W;
    let code = request.code.wire();
    if (0x0142..=0x0144).contains(&code) {
        request.copy_payload(workspace, 0xd0, 0xc4);
        workspace.request_output();
        workspace.set_mode_word(PlaybackModeOffset(0x18), 0);
        let event = match code {
            0x0142 => {
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                ModeSelector::Request142
            }
            0x0143 => {
                copy_mode_word(workspace, request, 0x20, W::Parameter);
                ModeSelector::Request143
            }
            _ => {
                let kind = workspace.prior_mode_kind();
                if !matches!(kind, 0x87 | 0x88) { return Ok(None); }
                if !request.parameter_available() { return Err(RequestError::MissingSelectedParameterAfterEffects); }
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                if kind == 0x87 { ModeSelector::Request144Kind87 } else { ModeSelector::Request144Kind88 }
            }
        };
        Ok(Some(event))
    } else if code & 0x7f00 == 0x0100 {
        Ok(match code {
            0x0103..=0x0119 => {
                request.copy_payload(workspace, 0xd0, 0xc4);
                copy_mode_word(workspace, request, 0x1c, W::Parameter);
                workspace.request_output();
                if !workspace.preset_latched() {
                    workspace.apply_mode_preset();
                    workspace.set_preset_latched();
                }
                Some(ModeSelector::Request103To119)
            }
            0x0102 => {
                request.copy_payload(workspace, 0xd0, 0xc4);
                workspace.request_output();
                Some(ModeSelector::Request102)
            }
            _ => None,
        })
    } else {
        let event = match code {
            0x2a09 => {
                request.copy_payload(workspace, 0x194, 0x3c);
                ModeSelector::Completion2a09
            }
            0x2a0a => {
                request.copy_payload(workspace, 0x194, 0x3c);
                ModeSelector::Completion2a0a
            }
            _ => ModeSelector::Other,
        };
        Ok(Some(event))
    }
}

/// Prepare the current message, publish any selected event, and return the nested
/// dispatcher's result. An unselected message returns zero without dispatch.
/// A generic opaque mode request can refuse late if the sampled kind requires
/// an omitted parameter; its preceding copy/output/step effects remain.
pub fn prepare_and_dispatch<W: PreparationWorkspace>(
    workspace: &mut W,
    request: PreparationRequest<'_>,
    dispatch: impl FnOnce(&mut W, PlaybackMachine) -> i32,
) -> Result<i32, RequestError> {
    let (machine, selected) = match request.preparation {
        Preparation::Source => (PlaybackMachine(0), prepare_source(workspace, &request).map(|event| event as u16)),
        Preparation::Mode => (PlaybackMachine(11), prepare_mode(workspace, &request)?.map(|event| event as u16)),
    };
    drop(request);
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
        message: [MaybeUninit<u8>; 0x260],
        mode: [u32; 0x58 / 4],
        events: [PlaybackMachineEvent; 96],
        cancelled: bool,
        work_mode: PlaybackWorkMode,
        output_requests: usize,
        kind_after_output: Option<u32>,
        preset: bool,
        preset_calls: usize,
        dispatches: usize,
    }

    impl Workspace {
        fn new() -> Self {
            Self {
                message: [MaybeUninit::new(0x55); 0x260],
                mode: [0x99; 0x58 / 4],
                events: [UNSELECTED; 96],
                cancelled: false,
                work_mode: PlaybackWorkMode::One,
                output_requests: 0,
                kind_after_output: None,
                preset: false,
                preset_calls: 0,
                dispatches: 0,
            }
        }

        fn run(&mut self, preparation: Preparation, code: u16, payload: &[u8], dispatch: impl FnOnce(&mut Self, PlaybackMachine) -> i32) -> Result<i32, RequestError> {
            let request = PreparationRequest::from_initialized(preparation, PlaybackMessageCode::from_wire(code), payload)
                .map_err(RequestError::Extent)?;
            prepare_and_dispatch(self, request, |workspace, machine| {
                workspace.dispatches += 1;
                dispatch(workspace, machine)
            })
        }

        // Existing fully initialized test inputs and guarded partial inputs
        // explicitly establish the byte ranges tested here.
        fn assert_message(&self, offset: usize, expected: &[u8]) {
            for (byte, &value) in self.message[offset..offset + expected.len()].iter().zip(expected) {
                assert_eq!(unsafe { byte.assume_init() }, value);
            }
        }

        fn set_prior_kind(&mut self, kind: u32) {
            for (byte, value) in self.message[0x34..0x38].iter_mut().zip(kind.to_le_bytes()) {
                byte.write(value);
            }
        }
    }

    impl PreparationWorkspace for Workspace {
        fn prior_mode_kind(&self) -> u32 {
            u32::from_le_bytes(core::array::from_fn(|i| unsafe { self.message[0x34 + i].assume_init() }))
        }
        fn mode_word(&self, offset: PlaybackModeOffset) -> u32 { self.mode[offset.bytes() / 4] }
        fn set_mode_word(&mut self, offset: PlaybackModeOffset, value: u32) {
            self.mode[offset.bytes() / 4] = value;
        }
        fn copy_payload(&mut self, payload: PreparedPayload<'_>) {
            let offset = payload.destination().bytes();
            payload.copy_to(&mut self.message[offset..offset + payload.len()]);
        }
        fn set_cancelled(&mut self, cancelled: bool) { self.cancelled = cancelled; }
        fn set_work_mode(&mut self, mode: PlaybackWorkMode) { self.work_mode = mode; }
        fn request_output(&mut self) {
            self.output_requests += 1;
            if let Some(kind) = self.kind_after_output {
                self.assert_message(0xd0, &[0xa3]);
                assert_eq!(self.mode[0x18 / 4], 0x99);
                self.set_prior_kind(kind);
            }
        }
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
        workspace.assert_message(0xd0, &payload);
        workspace.assert_message(0xcf, &[0x55]);
        workspace.assert_message(0x194, &[0x55]);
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
        workspace.assert_message(0xd0, &payload);
        assert_eq!(workspace.output_requests, 1);
        assert_eq!(workspace.mode, [0x99; 0x58 / 4]);
        assert_eq!(workspace.events, [UNSELECTED; 96]);
        assert_eq!(workspace.dispatches, 0);
    }

    #[test]
    fn mode_144_selects_using_existing_message_and_clears_step_even_if_unselected() {
        for (kind, event) in [(0x87, Some(1)), (0x88, Some(2)), (0x89, None)] {
            let mut workspace = Workspace::new();
            workspace.set_prior_kind(kind);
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
            workspace.assert_message(0xd0, &payload);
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
        workspace.assert_message(0, &[0x55; 0x260]);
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
                state.assert_message(destination, &payload[..length]);
                9
            }), Ok(9));
            assert_eq!(workspace.dispatches, 1);
            workspace.assert_message(destination - 1, &[0x55]);
            workspace.assert_message(destination + length, &[0x55]);
            assert_eq!(workspace.output_requests, 0);
        }
    }

    #[test]
    fn short_payload_returns_before_workspace_changes_or_dispatch() {
        for preparation in [Preparation::Source, Preparation::Mode] {
            let mut workspace = Workspace::new();
            assert_eq!(workspace.run(preparation, 0x0103, &[0; 0xc3], |_, _| panic!("short payload dispatched")),
                Err(RequestError::Extent(PayloadTooShort { required: 0xc4, actual: 0xc3 })));
            workspace.assert_message(0, &[0x55; 0x260]);
            assert_eq!(workspace.mode, [0x99; 0x58 / 4]);
            assert_eq!(workspace.events, [UNSELECTED; 96]);
            assert_eq!(workspace.output_requests, 0);
            assert_eq!(workspace.dispatches, 0);
        }
    }

    #[test]
    fn opaque_mode_144_requires_a_parameter_only_for_the_selected_prior_kind() {
        let mut opaque = [MaybeUninit::uninit(); 0xc4];
        opaque[0].write(0xab);
        let code = PlaybackMessageCode::from_wire(0x144);

        let mut workspace = Workspace::new();
        workspace.set_prior_kind(0x89);
        let request = PreparationRequest::from_parts(Preparation::Mode, code, &opaque, InitializedFields::None).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |_, _| panic!("unselected mode dispatched")), Ok(0));
        assert_eq!(workspace.output_requests, 1);
        assert_eq!(workspace.mode[0x18 / 4], 0);
        assert_eq!(workspace.mode[0x1c / 4], 0x99);
        assert_eq!(workspace.events, [UNSELECTED; 96]);
        workspace.assert_message(0xd0, &[0xab]);

        let mut workspace = Workspace::new();
        workspace.set_prior_kind(0x87);
        let request = PreparationRequest::from_parts(Preparation::Mode, code, &opaque, InitializedFields::None).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |_, _| panic!("missing field dispatched")), Err(RequestError::MissingSelectedParameterAfterEffects));
        workspace.assert_message(0xd0, &[0xab]);
        assert_eq!(workspace.output_requests, 1);
        assert_eq!(workspace.mode[0x18 / 4], 0);
        assert_eq!(workspace.mode[0x1c / 4], 0x99);
        assert_eq!(workspace.events, [UNSELECTED; 96]);

        let request = PreparationRequest::from_parts(Preparation::Mode, code, &opaque, InitializedFields::Parameter(0x5678)).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |state, machine| {
            assert_eq!(machine.index(), 11);
            assert_eq!(state.events[11], PlaybackMachineEvent(1));
            assert_eq!(state.mode[0x1c / 4], 0x5678);
            state.assert_message(0xd4, &0x5678u32.to_le_bytes());
            state.assert_message(0xd0, &[0xab]);
            -9
        }), Ok(-9));
    }

    #[test]
    fn opaque_and_initialized_mode_sample_the_kind_after_the_output_request() {
        let initialized = {
            let mut bytes = [0x55; 0xc4];
            bytes[0] = 0xa3;
            set_word(&mut bytes, 4, 0x7654);
            bytes
        };
        let mut opaque = [MaybeUninit::uninit(); 0xc4];
        opaque[0].write(0xa3);
        let code = PlaybackMessageCode::from_wire(0x144);
        for (initial_kind, late_kind, selected) in [(0x89, 0x87, Some(1)), (0x87, 0x89, None), (0x87, 0x88, Some(2))] {
            let mut full = Workspace::new();
            let mut parts = Workspace::new();
            for workspace in [&mut full, &mut parts] {
                workspace.set_prior_kind(initial_kind);
                workspace.kind_after_output = Some(late_kind);
            }
            let fields = if selected.is_some() { InitializedFields::Parameter(0x7654) } else { InitializedFields::None };
            let full_request = PreparationRequest::from_initialized(Preparation::Mode, code, &initialized).unwrap();
            let parts_request = PreparationRequest::from_parts(Preparation::Mode, code, &opaque, fields).unwrap();
            for (workspace, request) in [(&mut full, full_request), (&mut parts, parts_request)] {
                assert_eq!(prepare_and_dispatch(workspace, request, |state, machine| {
                    assert_eq!(machine.index(), 11);
                    assert_eq!(state.events[11], PlaybackMachineEvent(selected.unwrap()));
                    assert_eq!(state.mode[0x1c / 4], 0x7654);
                    assert_eq!(state.prior_mode_kind(), late_kind);
                    -19
                }), Ok(if selected.is_some() { -19 } else { 0 }));
            }
            assert_eq!(parts.mode, full.mode);
            assert_eq!(parts.events, full.events);
            assert_eq!(parts.output_requests, full.output_requests);
        }
        let mut workspace = Workspace::new();
        workspace.set_prior_kind(0x89);
        workspace.kind_after_output = Some(0x88);
        let request = PreparationRequest::from_parts(Preparation::Mode, code, &opaque, InitializedFields::None).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |_, _| panic!("missing late field dispatched")),
            Err(RequestError::MissingSelectedParameterAfterEffects));
        assert_eq!(workspace.prior_mode_kind(), 0x88);
        workspace.assert_message(0xd0, &[0xa3]);
        assert_eq!(workspace.output_requests, 1);
        assert_eq!(workspace.mode[0x18 / 4], 0);
        assert_eq!(workspace.mode[0x1c / 4], 0x99);
        assert_eq!(workspace.events, [UNSELECTED; 96]);
    }

    #[test]
    fn opaque_source_requests_project_only_the_explicitly_initialized_words() {
        let opaque = [MaybeUninit::uninit(); 0xc4];
        let mut workspace = Workspace::new();
        let request = PreparationRequest::from_parts(Preparation::Source, PlaybackMessageCode::from_wire(0x100), &opaque,
            InitializedFields::Selection { parameter: 0x1234, kind: 0xcf, command: 0xd2, additional: 0x56 }).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |state, machine| {
            assert_eq!(machine.index(), 0);
            assert_eq!(state.events[0], PlaybackMachineEvent(0));
            assert_eq!(state.mode[0x1c / 4], 0x1234);
            assert_eq!(state.mode[0x18 / 4], 0);
            assert_eq!(state.mode[0x28 / 4], 0xd2);
            assert_eq!(state.mode[0x34 / 4], 0x56);
            assert_eq!(state.work_mode, PlaybackWorkMode::Nine);
            for (offset, word) in [(0xd4, 0x1234u32), (0xe8, 0xcf), (0xec, 0xd2), (0x12c, 0x56)] {
                state.assert_message(offset, &word.to_le_bytes());
            }
            -11
        }), Ok(-11));
        let request = PreparationRequest::from_parts(Preparation::Source, PlaybackMessageCode::from_wire(0x101), &opaque,
            InitializedFields::Cancellation { parameter: 0x9876, word: 0x80 }).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |state, machine| {
            assert_eq!(machine.index(), 0);
            assert_eq!(state.events[0], PlaybackMachineEvent(1));
            assert_eq!(state.mode[0x20 / 4], 0x9876);
            assert!(state.cancelled);
            state.assert_message(0xd4, &0x9876u32.to_le_bytes());
            state.assert_message(0xe4, &0x80u32.to_le_bytes());
            17
        }), Ok(17));
        let request = PreparationRequest::from_parts(Preparation::Source, PlaybackMessageCode::from_wire(0x11e), &opaque,
            InitializedFields::Source { parameter: 0x4321, kind: 0xcf, command: 0xd2 }).unwrap();
        assert_eq!(prepare_and_dispatch(&mut workspace, request, |state, machine| {
            assert_eq!(machine.index(), 0);
            assert_eq!(state.events[0], PlaybackMachineEvent(4));
            assert_eq!(state.mode[0x1c / 4], 0x4321);
            assert_eq!(state.mode[0x18 / 4], 8);
            assert_eq!(state.mode[0x28 / 4], 0xd2);
            assert_eq!(state.work_mode, PlaybackWorkMode::Nine);
            for (offset, word) in [(0xd4, 0x4321u32), (0xe8, 0xcf), (0xec, 0xd2)] {
                state.assert_message(offset, &word.to_le_bytes());
            }
            21
        }), Ok(21));
        assert_eq!(workspace.output_requests, 3);
    }
}
