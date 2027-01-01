//! The host side of the X-M1 ff80 service endpoint over FujiMod's USB port:
//! standard enumeration, twelve-byte control requests and bulk transfers on
//! OUT 2 and IN 0x81, with the RAM-push rendezvous hold of the retained
//! bridge (`tools/continue_rec_scanout.py`, `_FF80EndpointBridge`).

use crate::guest::{Press, RouteKey};
use crate::machine::{Hold, KeyPulse, Latch, Machine, PadRelease, RunOutcome, TICKS_PER_MS};
use crate::trace::CaptureScope;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;

/// A wait polls after this much board time and then at doubling intervals up to `WAIT_STEP`: 50 µs and 10 ms, the
/// board time its 1,000- and 200,000-instruction polls took at the 22,040 instructions per millisecond the UI's
/// long-press timer ran at in this bridge (reports/key-press-injection.md section 4), rounded up.
const FIRST_POLL: u64 = TICKS_PER_MS / 20;
const WAIT_STEP: u64 = 10 * TICKS_PER_MS;
/// Board time each wait inside a transfer may take: 5 s, the transport's per-transfer budget against a camera and
/// USB 2.0 §9.2.6.4's limit for a whole standard request. A RAM-push request's status stage also covers its installed
/// payload (the decode test's three digests and compare measured 43M instructions).
const WAIT_BUDGET: u64 = 5_000 * TICKS_PER_MS;
/// Board time the host gives the guest to activate the USB controller after the cable rises: 10 s
/// at the run document's 12 MHz device clock policy. Activation is paced by the guest's clock, so an
/// instruction budget shrinks as the guest's load grows: on the frame-edge model stock activated
/// 29.87M ticks (113.5M instructions) after the cable, while base and C1 spent a 140M-instruction
/// budget in 29.86M and 27.67M ticks (emulated).
const ACTIVATION_TICKS: u64 = 10_000 * TICKS_PER_MS;
/// The host waits at least 10 ms after SetAddress's status stage, as Linux's `hub_port_init` does
/// (`msleep(10)` after `hub_set_address`); USB 2.0 §9.2.6.3 gives the device 2 ms. Board ticks
/// run at the run document's 12 MHz device clock policy.
const SET_ADDRESS_RECOVERY_TICKS: u64 = 10 * TICKS_PER_MS;
/// The host's waits after a bus reset and after SetConfiguration: 50 ms, the board time their 1M-instruction form took
/// at the 22,040 instructions per millisecond above, to 10 ms.
const RESET_RECOVERY_TICKS: u64 = 50 * TICKS_PER_MS;
const CONFIGURED_SETTLE_TICKS: u64 = 50 * TICKS_PER_MS;
/// Harness tolerance for a guest that loses a control stage during enumeration.
const ENUMERATION_ATTEMPTS: u8 = 3;
const PACKET_BYTES: usize = 64;
const BULK_IN_PORT: usize = 1;

/// The two bulk endpoints of the guest's first interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BulkPipes { out: u8, input: u8, packet_bytes: usize }
impl BulkPipes {
    const FF80: Self = Self { out: 2, input: 0x81, packet_bytes: PACKET_BYTES };
    fn of(configuration: &[u8]) -> Result<Self, String> {
        const INTERFACE: u8 = 4;
        const ENDPOINT: u8 = 5;
        let (mut rest, mut interfaces, mut ends) = (configuration, 0, [None; 2]);
        while let Some(&length) = rest.first() {
            let (descriptor, next) = rest.split_at_checked(usize::from(length)).filter(|_| length >= 2).ok_or("a descriptor leaves the configuration")?;
            rest = next;
            match descriptor[1] {
                INTERFACE => interfaces += 1,
                ENDPOINT if interfaces == 1 => {
                    let &[_, _, address, attributes, low, high, ..] = descriptor else { return Err("an endpoint descriptor is too short".into()) };
                    if attributes & 3 == 2 && ends[usize::from(address >> 7)].replace((address, usize::from(u16::from_le_bytes([low, high])))).is_some() {
                        return Err("the interface has two bulk endpoints in one direction".into());
                    }
                }
                _ => {}
            }
        }
        match ends {
            [Some((out, packet_bytes)), Some((input, same))] if packet_bytes == same && matches!(same, 64 | 512) => Ok(Self { out, input, packet_bytes }),
            _ => Err(format!("no pair of bulk endpoints of one size in {ends:x?}")),
        }
    }
}
/// The rendezvous hold, from the locked entry's board tick: 180 ms, the board time of the retained bridge's
/// 4M-instruction floor at the 22,040 instructions per millisecond above, to 10 ms. Its UP hold did not enter stock
/// focus-area selection at 455,645 instructions and did at 1,778,831 (emulated). The card stays write-protected as long.
const RENDEZVOUS_HOLD_TICKS: u64 = 180 * TICKS_PER_MS;
pub const VENDOR_PRODUCT: [u8; 4] = [0xcb, 0x04, 0x80, 0xff];
/// 90 ms and 90 ms, the board time the 2M-instruction hold and release cap took at the 22,040 instructions per
/// millisecond the UI's long-press timer ran at in this bridge (reports/key-press-injection.md section 4), to 10 ms.
const DIAL_PUSH_PULSE: KeyPulse = KeyPulse::ticks(90 * TICKS_PER_MS, 90 * TICKS_PER_MS);
/// Controller 74's (modal 0x4a) state halfword, `0x01467588 + 2 * 74`.
const TOP_CONTROLLER_STATE: u64 = 0x0146_761c;
/// `[0x0096cc64, 0x0096ce26)`, the extent the stock BACK settings restore copies.
const LIVE_SETTINGS: u64 = 0x0096_cc64;
const LIVE_SETTINGS_BYTES: usize = 450;
const POWER_OFF_POLL: u64 = 1_000_000;

/// Instruction counts at which POWER was switched OFF and core 0 was seen at the stock terminal.
#[derive(Debug, Serialize)]
pub struct PowerOff {
    pub switched: u64,
    pub terminal: u64,
}

#[derive(Serialize)]
pub struct LocalUiDrain {
    pub instructions: u64,
    pub ran: u64,
    pub ticks: u64,
    pub ui: crate::application_observation::UiWorkViews,
    pub render: LocalRenderState,
}

#[derive(Serialize)]
pub struct LocalRenderState {
    initialized: u8,
    idle: [u32; 7],
    keys_released: Vec<bool>,
    task_statuses: Vec<Option<u8>>,
    graphics: crate::application_observation::GraphicsState,
}

#[derive(Serialize)]
#[serde(transparent)]
struct UiStateTick(u64);

#[derive(Serialize)]
pub struct UiState {
    instructions: crate::composed_catalog::Instructions,
    tick: UiStateTick,
    ui: crate::application_observation::UiWorkViews,
    source_mode: crate::application_observation::RawView,
}

/// Controller 74's state: 0x04 on the live-view root; live-view overlays, menus and SET-UP
/// pages use other values (crawl-4, reports/recipe-bank-ui-ownership.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TopControllerState(u16);
impl TopControllerState {
    const LIVE_VIEW_ROOT: Self = Self(0x04);
}
/// Trace labels the e2e arms on its runtime's rendezvous symbols.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RendezvousSite {
    Locked,
    Cpu0WindowExit,
    Cpu1WindowExit,
    QueryCallbackResult,
}

impl RendezvousSite {
    fn parse(label: &str) -> Option<Self> {
        Some(match label {
            "rendezvous-locked" => Self::Locked,
            "cpu0-window-exit" => Self::Cpu0WindowExit,
            "cpu1-window-exit" => Self::Cpu1WindowExit,
            "query-callback-result" => Self::QueryCallbackResult,
            _ => return None,
        })
    }
}

pub const RENDEZVOUS_LOCKED: &str = "rendezvous-locked";

#[derive(Deserialize)]
struct BusStatus {
    registers: Vec<u32>,
    rx_length: [usize; 2],
    rx_position: [usize; 2],
    setup_length: usize,
    setup_position: usize,
    tx_packets: Vec<usize>,
    active_dma: bool,
    options: LinkOptions,
}

#[derive(Deserialize)]
struct LinkOptions { packet_bytes: usize }

impl BusStatus {
    fn register(&self, offset: usize) -> u32 {
        self.registers.get(offset / 4).copied().unwrap_or(0)
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
enum Direction {
    In,
    Out,
}

#[derive(Deserialize)]
struct ActiveTransfer {
    direction: Direction,
    exact: usize,
}

#[derive(Deserialize)]
struct EndpointDma {
    active: Option<ActiveTransfer>,
}

#[derive(Deserialize)]
struct ControllerSave {
    endpoints: Option<EndpointDma>,
}

/// The inputs from the rendezvous lock to its release. The retained bridge's
/// `hold_rendezvous_inputs` holds UP, which opens focus-area selection at live view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendezvousInputs {
    DialPush,
    DialPushAndWriteProtect,
}

impl RendezvousInputs {
    fn names(self) -> Vec<&'static str> {
        match self {
            Self::DialPush => vec!["dial-push"],
            Self::DialPushAndWriteProtect => vec!["dial-push", "sd-write-protect"],
        }
    }
}

/// One rendezvous hold, from the locked entry to its release.
#[derive(Serialize)]
pub struct Rendezvous {
    latched_instructions: u64,
    latched_tick: u64,
    controller_74_state: u16,
    inputs: Vec<&'static str>,
    dial_push_latched: Option<bool>,
    /// The rendezvous dial push's release on the guest's input-status word.
    dial_push_release: Option<PadRelease>,
    window_exits: Vec<WindowExit>,
    callback_instructions: Option<u64>,
    released_instructions: Option<u64>,
    menu_after: Option<Value>,
    #[serde(skip)]
    settings_at_latch: Box<[u8; LIVE_SETTINGS_BYTES]>,
}

#[derive(Serialize)]
struct WindowExit {
    cpu1: bool,
    core: usize,
    instructions: u64,
}

/// A transfer request of the bridge protocol.
#[derive(Deserialize)]
#[serde(tag = "transfer", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Transfer {
    Control { bytes: String },
    BulkOut { endpoint: u8, bytes: String },
    BulkIn { endpoint: u8, count: usize },
}

/// Where transfer time goes: host-side bus queries and guest instructions
/// spent waiting for the endpoint.
#[derive(Default, Serialize)]
pub struct TransferProfile {
    pub transfers: u64,
    pub transfer_seconds: f64,
    pub transfer_instructions: u64,
    pub polls: u64,
    pub wait_instructions: u64,
    pub status_calls: u64,
    pub status_seconds: f64,
    pub dma_calls: u64,
    pub dma_seconds: f64,
}

pub struct Ff80 {
    pub machine: Machine,
    pub rendezvous: Vec<Rendezvous>,
    rendezvous_inputs: RendezvousInputs,
    rendezvous_complete: bool,
    /// Absolute index of the next trace hit the rendezvous protocol reads.
    hits_seen: usize,
    pub transfer_log: Vec<Value>,
    pub profile: TransferProfile,
    /// As the guest sent it at the last enumeration.
    configuration: Option<Vec<u8>>,
}

pub fn decode_hex(text: &str) -> Result<Vec<u8>, String> {
    if text.len() % 2 != 0 {
        return Err("hex payload has odd length".into());
    }
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[2 * index..2 * index + 2], 16).map_err(|_| "payload is not hex".into()))
        .collect()
}

pub fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl AsMut<Machine> for Ff80 {
    fn as_mut(&mut self) -> &mut Machine { &mut self.machine }
}

impl Ff80 {
    pub fn new(machine: Machine, rendezvous_inputs: RendezvousInputs) -> Self {
        let hits_seen = machine.traces.hit_count();
        Self {
            machine,
            rendezvous: Vec::new(),
            rendezvous_inputs,
            rendezvous_complete: false,
            hits_seen,
            transfer_log: Vec::new(),
            profile: TransferProfile::default(),
            configuration: None,
        }
    }

    fn usb(&self) -> String {
        self.machine.document.usb.0.clone()
    }

    fn status(&mut self) -> Result<BusStatus, String> {
        let started = Instant::now();
        let status = self.machine.session.usb_status(&self.usb())?;
        let status = serde_json::from_value(status["endpoint"].clone()).map_err(|e| format!("USB bus status: {e}"));
        self.profile.status_calls += 1;
        self.profile.status_seconds += started.elapsed().as_secs_f64();
        status
    }

    /// The endpoint's active DMA transfer, from the controller's full diagnostic state.
    fn dma(&mut self) -> Result<EndpointDma, String> {
        let started = Instant::now();
        let node = self.machine.session.node(&self.usb())?;
        let save: ControllerSave = serde_json::from_value(self.machine.session.board.device_save(node)?)
            .map_err(|e| format!("USB controller state: {e}"))?;
        self.profile.dma_calls += 1;
        self.profile.dma_seconds += started.elapsed().as_secs_f64();
        save.endpoints.ok_or_else(|| "USB endpoints are not connected".into())
    }

    /// Whether a rendezvous is latched or not yet released.
    pub fn rendezvous_active(&self) -> bool {
        self.rendezvous_complete || self.rendezvous.last().is_some_and(|event| event.released_instructions.is_none())
    }

    pub fn begin_capture_observation(&mut self, scope: CaptureScope) -> Result<(), String> {
        self.machine.require_running()?;
        if self.rendezvous_active() {
            return Err("capture observation cannot replace an active rendezvous trace".into());
        }
        if self.hits_seen != self.machine.traces.hit_count() {
            return Err("capture observation requires consumed rendezvous trace hits".into());
        }
        self.machine.begin_capture_observation(scope)?;
        self.hits_seen = 0;
        Ok(())
    }

    /// Starts the rendezvous protocol after the hits recorded so far.
    pub fn skip_trace_hits(&mut self) { self.hits_seen = self.machine.traces.hit_count(); }

    /// Removes the trace hits below `below` that the rendezvous protocol has read.
    pub fn release_trace_hits(&mut self, below: usize) -> Result<std::vec::Drain<'_, crate::trace::Hit>, String> {
        self.machine.traces.release_hits(below.min(self.hits_seen))
    }

    /// Applies the rendezvous protocol to entries recorded since the last call.
    fn observe(&mut self) -> Result<(), String> {
        while self.hits_seen < self.machine.traces.hit_count() {
            let hit = self.machine.traces.hits_from(self.hits_seen)?[0].clone();
            self.hits_seen += 1;
            let open = self.rendezvous.last().is_some_and(|event| event.released_instructions.is_none());
            match (RendezvousSite::parse(&hit.site), open) {
                (Some(RendezvousSite::Locked), false) => {
                    let masked = (0..self.machine.session.board.instruction_counts().len())
                        .map(|core| {
                            self.machine
                                .session
                                .board
                                .read_register(core, fujimod_emulator_cpu::Register::Arm32(fujimod_emulator_cpu::arm::Register::Cpsr))
                                .map(|cpsr| cpsr & 0x80 != 0)
                        })
                        .collect::<Result<Vec<bool>, String>>()?;
                    if hit.core != 0 || masked.iter().any(|masked| !masked) {
                        return Err(format!("rendezvous trace lacks two masked cores: core {} masks {masked:?}", hit.core));
                    }
                    let mut state = [0; 2];
                    self.machine.session.board.read_physical(TOP_CONTROLLER_STATE, &mut state)?;
                    let state = TopControllerState(u16::from_le_bytes(state));
                    if state != TopControllerState::LIVE_VIEW_ROOT {
                        return Err(format!(
                            "rendezvous refused: controller 74 state {:#04x} is not the live-view root {:#04x}; ram-push and ram-unload run only at the idle shooting screen with no menu open (transport/README.md)",
                            state.0, TopControllerState::LIVE_VIEW_ROOT.0));
                    }
                    let mut settings_at_latch = Box::new([0; LIVE_SETTINGS_BYTES]);
                    self.machine.session.board.read_physical(LIVE_SETTINGS, settings_at_latch.as_mut_slice())?;
                    if self.rendezvous_inputs == RendezvousInputs::DialPushAndWriteProtect {
                        self.machine.protect_card(true)?;
                    }
                    self.rendezvous.push(Rendezvous {
                        latched_instructions: hit.instructions,
                        latched_tick: hit.tick,
                        controller_74_state: state.0,
                        inputs: self.rendezvous_inputs.names(),
                        dial_push_latched: None,
                        dial_push_release: None,
                        window_exits: Vec::new(),
                        callback_instructions: None,
                        released_instructions: None,
                        menu_after: None,
                        settings_at_latch,
                    });
                    // At live view the dial push leaves the screen and the MENU path unchanged (emulated).
                    let latched = self.machine.dial_push(DIAL_PUSH_PULSE)? == Latch::Latched;
                    let event = self.rendezvous.last_mut().ok_or("rendezvous activity is missing")?;
                    event.dial_push_latched = Some(latched);
                    event.dial_push_release = self.machine.last_pad_release;
                }
                (Some(exit @ (RendezvousSite::Cpu0WindowExit | RendezvousSite::Cpu1WindowExit)), true) => {
                    let event = self.rendezvous.last_mut().ok_or("rendezvous activity is missing")?;
                    if event.callback_instructions.is_none() {
                        event.window_exits.push(WindowExit {
                            cpu1: exit == RendezvousSite::Cpu1WindowExit,
                            core: hit.core,
                            instructions: hit.instructions,
                        });
                    }
                }
                (Some(RendezvousSite::QueryCallbackResult), true) => {
                    let event = self.rendezvous.last_mut().ok_or("rendezvous activity is missing")?;
                    if event.callback_instructions.is_none() {
                        let cpu1 = event.window_exits.iter().filter(|exit| exit.cpu1).count();
                        if cpu1 != 1 || event.window_exits.len() != 2 {
                            return Err("incomplete rendezvous window trace".into());
                        }
                        event.callback_instructions = Some(hit.instructions);
                        self.rendezvous_complete = true;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn advance(&mut self, count: u64) -> Result<RunOutcome, String> {
        if count == 0 && !self.machine.traces.capture_observation_active() {
            self.machine.require_running()?;
            return Ok(RunOutcome::Completed);
        }
        let end = self.machine.instructions().saturating_add(count);
        loop {
            self.machine.require_running()?;
            let remaining = end.saturating_sub(self.machine.instructions());
            let outcome = self.machine.run(remaining);
            self.machine.require_running()?;
            self.observe()?;
            if outcome == RunOutcome::DrainRequired || self.machine.traces.paused {
                return Ok(outcome);
            }
            if self.machine.instructions() >= end {
                return Ok(RunOutcome::Completed);
            }
        }
    }

    /// Switches POWER OFF and runs until core 0 executes the stock terminal self-branch, within
    /// `budget` instructions.
    pub fn power_off(&mut self, budget: u64) -> Result<PowerOff, String> {
        self.machine.switch_power_off()?;
        let switched = self.machine.instructions();
        loop {
            if self.machine.at_power_off_terminal()? {
                return Ok(PowerOff { switched, terminal: self.machine.instructions() });
            }
            let spent = self.machine.instructions() - switched;
            if spent >= budget {
                return Err(format!("POWER OFF did not reach the stock terminal within {budget} instructions"));
            }
            if self.advance((budget - spent).min(POWER_OFF_POLL))? != RunOutcome::Completed {
                return Err("POWER OFF run paused before the stock terminal".into());
            }
        }
    }

    /// Runs `ticks` of board time; see `advance_to_tick`.
    pub fn advance_ticks(&mut self, ticks: u64) -> Result<RunOutcome, String> {
        let until = self.machine.session.board.now().saturating_add(ticks);
        self.advance_to_tick(until)
    }

    /// Runs to board tick `until`, each run bounded by the instructions the ticks left hold with no core waiting;
    /// returns early when a capture page must drain or a trace pause holds the guest.
    pub fn advance_to_tick(&mut self, until: u64) -> Result<RunOutcome, String> {
        loop {
            self.machine.require_running()?;
            let now = self.machine.session.board.now();
            if now >= until {
                return Ok(RunOutcome::Completed);
            }
            let outcome = self.machine.run_until(self.machine.hold_bound(until - now), Some(until));
            self.machine.require_running()?;
            self.observe()?;
            if outcome == RunOutcome::DrainRequired || self.machine.traces.paused {
                return Ok(outcome);
            }
        }
    }

    pub fn ui_state(&self) -> Result<UiState, String> {
        self.machine.require_running()?;
        Ok(UiState {
            instructions: crate::composed_catalog::Instructions(self.machine.instructions()),
            tick: UiStateTick(self.machine.session.board.now()),
            ui: crate::application_observation::UiWorkViews::read(&self.machine.session)?,
            source_mode: crate::application_observation::RawView::read(&self.machine.session, crate::provenance::Guest(0x9500ec), 10)?,
        })
    }

    /// Observes current deferred UI and render work, not future timer sends.
    pub fn local_ui_drain(&mut self, ticks: u64) -> Result<LocalUiDrain, String> {
        let before = self.machine.instructions();
        let from = self.machine.session.board.now();
        let until = from.saturating_add(ticks);
        let end = before.saturating_add(self.machine.hold_bound(ticks));
        loop {
            self.machine.require_running()?;
            let ui = crate::application_observation::UiWorkViews::read(&self.machine.session)?;
            let facts = &self.machine.document.firmware.render;
            if ui.drained() && facts.probe(&self.machine)?.drained {
                let read = |address: crate::run::Address, bytes| {
                    let address = address.0 & !0x4000_0000;
                    self.machine.read(address, bytes).map(|raw| raw.iter().rev().fold(0u32, |value, byte| value << 8 | u32::from(*byte)))
                };
                let render = LocalRenderState {
                    initialized: read(facts.initialized, 1)? as u8,
                    idle: [
                        read(facts.ui_pending, 4)?, read(facts.ui_busy, 1)?, read(facts.display_suppression, 4)?,
                        read(facts.batch_busy, 4)?, read(facts.batch_callback, 4)?, read(facts.commands_dirty, 4)?,
                        read(facts.display_pending, 4)?,
                    ],
                    keys_released: self.machine.document.firmware.keys.iter()
                        .map(|binding| self.machine.document.firmware.released(&self.machine.session, binding.key))
                        .collect::<Result<_, _>>()?,
                    task_statuses: facts.task_statuses(&self.machine)?,
                    graphics: crate::application_observation::GraphicsState::of(
                        &self.machine.session.board.device_save(self.machine.session.node(&facts.graphics.0)?)?)?,
                };
                return Ok(LocalUiDrain {
                    instructions: self.machine.instructions(), ran: self.machine.instructions() - before,
                    ticks: self.machine.session.board.now() - from, ui, render,
                });
            }
            let remaining = end.saturating_sub(self.machine.instructions());
            if remaining == 0 || self.machine.session.board.now() >= until {
                return Err("local-ui-drained endpoint not observed within its tick bound".into());
            }
            let outcome = self.machine.run_until(remaining.min(250_000), Some(until));
            self.machine.require_running()?;
            self.observe()?;
            if outcome == RunOutcome::DrainRequired {
                return Err("local-ui-drained cannot advance with a capture page outstanding".into());
            }
        }
    }

    /// Runs until `ready` holds, within `bound` board ticks.
    fn wait(&mut self, label: &str, bound: u64, mut ready: impl FnMut(&mut Self) -> Result<bool, String>) -> Result<(), WaitError> {
        let start = self.machine.progress();
        let mut step = FIRST_POLL;
        loop {
            self.machine.require_running().map_err(|e| format!("{label}: {e}"))?;
            self.profile.polls += 1;
            if ready(self)? {
                self.profile.wait_instructions += self.machine.instructions() - start.instructions;
                return Ok(());
            }
            let waited = self.machine.session.board.now() - start.ticks;
            if waited >= bound {
                return Err(WaitError::Expired(format!("{label}: board-tick budget expired")));
            }
            if self.advance_ticks(step.min(bound - waited)).map_err(|e| format!("{label}: {e}"))? != RunOutcome::Completed {
                return Err(WaitError::Failed(format!("{label}: a capture drain or trace pause stopped the wait")));
            }
            step = (step * 2).min(WAIT_STEP);
        }
    }

    pub fn release_rendezvous(&mut self) -> Result<(), String> {
        if !self.rendezvous_complete {
            return Ok(());
        }
        let latched = self.rendezvous.last().ok_or("rendezvous activity is missing")?.latched_tick;
        let held = self.machine.session.board.now() - latched;
        if held < RENDEZVOUS_HOLD_TICKS {
            self.advance_ticks(RENDEZVOUS_HOLD_TICKS - held)?;
        }
        if self.rendezvous_inputs == RendezvousInputs::DialPushAndWriteProtect {
            self.machine.protect_card(false)?;
        }
        let released = self.machine.instructions();
        let menu = self.machine.menu()?;
        let mut settings = [0; LIVE_SETTINGS_BYTES];
        self.machine.session.board.read_physical(LIVE_SETTINGS, &mut settings)?;
        let event = self.rendezvous.last_mut().ok_or("rendezvous activity is missing")?;
        event.released_instructions = Some(released);
        event.menu_after = Some(json!(menu.map(|m| json!({"menu_id": m.menu_id, "setting_id": m.setting_id, "cursor": m.cursor}))));
        self.rendezvous_complete = false;
        if let Some((offset, (now, latched))) = settings.iter().zip(event.settings_at_latch.iter()).enumerate().find(|(_, (now, latched))| now != latched) {
            return Err(format!("live setting byte {:#010x} changed from {latched:#04x} to {now:#04x} between the rendezvous latch and its release",
                LIVE_SETTINGS + offset as u64));
        }
        Ok(())
    }

    fn control_setup(&mut self, setup: [u8; 8]) -> Result<(), String> {
        self.machine.session.usb_setup(&self.usb(), &setup)
    }

    fn control_in(&mut self, setup: [u8; 8], count: usize) -> Result<Vec<u8>, WaitError> {
        self.control_setup(setup)?;
        let label = format!("control IN data for setup {}", encode_hex(&setup));
        let mut payload = Vec::new();
        while payload.len() < count {
            self.wait(&label, WAIT_BUDGET, |host| Ok(host.status()?.tx_packets[0] > 0))?;
            let packet = self.machine.session.usb_in(&self.usb(), 0x80, count - payload.len())?;
            let short = packet.len() < PACKET_BYTES;
            payload.extend(packet);
            if short {
                break;
            }
        }
        self.machine.session.usb_out(&self.usb(), 0, &[])?;
        Ok(payload)
    }

    /// A control request with a data stage to the host. `None`: the firmware took the setup and refused it, bit 4 of `0xfff54008`.
    pub fn control_read(&mut self, setup: [u8; 8]) -> Result<Option<Vec<u8>>, String> {
        /// A refusal must stand this long, for the register keeps an earlier one.
        const REFUSED_FOR: u64 = 5 * TICKS_PER_MS;
        if setup[0] & 0x80 == 0 {
            return Err("a control read has bit 7 of its first setup byte set".into());
        }
        self.control_setup(setup)?;
        let mut refused_since = None;
        self.wait(&format!("answer to setup {}", encode_hex(&setup)), WAIT_BUDGET, |host| {
            let status = host.status()?;
            if status.tx_packets[0] > 0 {
                refused_since = None;
                return Ok(true);
            }
            let refused = status.setup_position == status.setup_length && status.register(8) & 0x10 != 0;
            let now = host.machine.session.board.now();
            refused_since = refused.then(|| refused_since.unwrap_or(now));
            Ok(refused_since.is_some_and(|since| now - since >= REFUSED_FOR))
        })?;
        if refused_since.is_some() {
            return Ok(None);
        }
        let count = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        let mut payload = Vec::new();
        while payload.len() < count {
            self.wait("control read data", WAIT_BUDGET, |host| Ok(host.status()?.tx_packets[0] > 0))?;
            let packet = self.machine.session.usb_in(&self.usb(), 0x80, count - payload.len())?;
            let short = packet.len() < PACKET_BYTES;
            payload.extend(packet);
            if short { break; }
        }
        self.machine.session.usb_out(&self.usb(), 0, &[])?;
        Ok(Some(payload))
    }

    /// Takes the cable out. With `cause` the controller reports it first, as stock's end of a session needs.
    pub fn take_cable_out(&mut self, cause: bool) -> Result<(), String> {
        self.configuration = None;
        if cause { self.machine.session.usb_detach(&self.usb())?; }
        let cable = self.machine.document.usb_cable.0.clone();
        self.machine.session.logic_input(&cable, false)
    }

    fn control_status(&mut self, setup: [u8; 8]) -> Result<(), WaitError> {
        self.control_setup(setup)?;
        self.wait(&format!("control status IN for setup {}", encode_hex(&setup)), WAIT_BUDGET,
            |host| Ok(host.status()?.tx_packets[0] > 0))?;
        if !self.machine.session.usb_in(&self.usb(), 0x80, 64)?.is_empty() {
            return Err(WaitError::Failed("control status packet was not empty".into()));
        }
        Ok(())
    }

    fn control_out(&mut self, payload: &[u8]) -> Result<(), String> {
        let length = u16::try_from(payload.len()).map_err(|_| "control payload exceeds 16 bits")?.to_le_bytes();
        self.control_setup([0x43, 0, 0, 0, 0, 0, length[0], length[1]])?;
        self.wait("control OUT setup consumption", WAIT_BUDGET, |host| {
            let status = host.status()?;
            Ok(status.setup_position == status.setup_length)
        })?;
        self.machine.session.usb_out(&self.usb(), 0, payload)?;
        self.wait("control OUT status", WAIT_BUDGET, |host| Ok(host.status()?.tx_packets[0] > 0))?;
        if !self.machine.session.usb_in(&self.usb(), 0x80, 64)?.is_empty() {
            return Err("control OUT status packet was not empty".into());
        }
        Ok(())
    }

    fn bulk_out(&mut self, pipes: BulkPipes, payload: &[u8]) -> Result<(), String> {
        if self.status()?.active_dma {
            self.wait("bulk OUT DMA readiness", WAIT_BUDGET, |host| {
                Ok(match host.dma()?.active {
                    None => true,
                    Some(active) => active.direction == Direction::Out && active.exact == payload.len(),
                })
            })?;
        }
        for chunk in payload.chunks(pipes.packet_bytes) {
            self.machine.session.usb_out(&self.usb(), pipes.out, chunk)?;
            self.wait("bulk OUT packet consumption", WAIT_BUDGET, |host| {
                let status = host.status()?;
                Ok(status.rx_position[1] == status.rx_length[1])
            })?;
        }
        Ok(self.wait("bulk OUT DMA completion", WAIT_BUDGET, |host| Ok(!host.status()?.active_dma))?)
    }

    /// Ends with `count` bytes or with a packet that is not full.
    fn bulk_in(&mut self, pipes: BulkPipes, count: usize) -> Result<Vec<u8>, String> {
        let mut payload = Vec::new();
        while payload.len() < count {
            let usb = self.usb();
            self.wait("bulk IN reply", WAIT_BUDGET, |host| {
                let status = host.status()?;
                if status.tx_packets[BULK_IN_PORT] > 0 {
                    return Ok(true);
                }
                if status.register(0x030) & 4 == 0 {
                    host.machine.session.usb_in_token(&usb, pipes.input)?;
                }
                Ok(false)
            })?;
            let packet = self.machine.session.usb_in(&self.usb(), pipes.input, count - payload.len())?;
            let short = packet.len() < pipes.packet_bytes;
            payload.extend(packet);
            if short {
                break;
            }
        }
        Ok(payload)
    }

    /// Takes the addresses from the configuration the guest sent, and refuses packets that the link's speed does not have.
    fn pipes(&mut self) -> Result<BulkPipes, String> {
        let pipes = BulkPipes::of(self.configuration.as_deref().ok_or("the device is not enumerated")?)?;
        let link = self.status()?.options.packet_bytes;
        if pipes.packet_bytes != link {
            return Err(format!("bulk packets of {} bytes on a link for {link}", pipes.packet_bytes));
        }
        self.machine.session.usb_bulk_endpoints(&self.usb(), pipes.out, pipes.input)?;
        Ok(pipes)
    }

    pub fn host_bulk_out(&mut self, payload: &[u8]) -> Result<(), String> {
        let pipes = self.pipes()?;
        self.bulk_out(pipes, payload)
    }

    pub fn host_bulk_in(&mut self, most: usize) -> Result<Vec<u8>, String> {
        let pipes = self.pipes()?;
        self.bulk_in(pipes, most)
    }

    /// The device is not enumerated afterwards.
    pub fn bus_reset(&mut self) -> Result<(), String> {
        self.configuration = None;
        EnumerationPort::reset(self)?;
        wait_board_ticks(self, RESET_RECOVERY_TICKS, "bus reset recovery")
    }

    /// Raises the cable level first; enumerates the ff80 device.
    pub fn enumerate(&mut self) -> Result<Enumeration, EnumerationError> {
        self.enumerate_cable(EnumerationAttempts::Recovery)
    }

    pub fn enumerate_once(&mut self) -> Result<Enumeration, EnumerationError> {
        self.enumerate_cable(EnumerationAttempts::Once)
    }

    fn enumerate_cable(&mut self, attempts: EnumerationAttempts) -> Result<Enumeration, EnumerationError> {
        let cable = self.machine.document.usb_cable.0.clone();
        self.machine.session.logic_input(&cable, true)?;
        let enumeration = enumerate_port(self, ACTIVATION_TICKS, attempts)?;
        if enumeration.device[8..12] != VENDOR_PRODUCT {
            return Err(EnumerationError {
                message: format!("unexpected device descriptor {}", encode_hex(&enumeration.device)),
                attempts: enumeration.attempts, lost_stages: enumeration.lost_stages,
            });
        }
        Ok(enumeration)
    }

    /// Puts the cable in on a link of this speed, and enumerates whatever device the guest presents.
    pub fn plug(&mut self, speed: LinkSpeed) -> Result<Enumeration, EnumerationError> {
        self.machine.session.usb_speed(&self.usb(), speed == LinkSpeed::High)?;
        let cable = self.machine.document.usb_cable.0.clone();
        self.machine.session.logic_input(&cable, true)?;
        let enumeration = self.enumerate_attached()?;
        self.configuration = Some(enumeration.configuration.clone());
        Ok(enumeration)
    }

    /// Standard enumeration of whatever device the guest presents, once the
    /// controller activates within `ACTIVATION_TICKS`.
    pub fn enumerate_attached(&mut self) -> Result<Enumeration, EnumerationError> {
        enumerate_port(self, ACTIVATION_TICKS, EnumerationAttempts::Recovery)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum LinkSpeed { Full, High }

pub struct Enumeration {
    pub device: Vec<u8>,
    pub configuration: Vec<u8>,
    /// Bus resets the host made, the last starting the enumeration that completed.
    pub attempts: u8,
    /// One entry per timed-out attempt, in attempt order.
    pub lost_stages: Vec<EnumerationStage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnumerationStage {
    DeviceDescriptor,
    SetAddress,
    ConfigurationHeader,
    ConfigurationDescriptor,
    SetConfiguration,
}

#[derive(Debug)]
pub struct EnumerationError {
    pub attempts: u8,
    pub lost_stages: Vec<EnumerationStage>,
    message: String,
}

impl From<String> for EnumerationError {
    fn from(message: String) -> Self {
        Self { attempts: 0, lost_stages: Vec::new(), message }
    }
}

impl From<EnumerationError> for String {
    fn from(error: EnumerationError) -> Self {
        error.message
    }
}

enum AttemptError {
    Lost(EnumerationStage),
    Failed(String),
}

impl From<String> for AttemptError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl EnumerationStage {
    fn transfer<T>(self, result: Result<T, WaitError>) -> Result<T, AttemptError> {
        result.map_err(|error| match error {
            WaitError::Expired(_) => AttemptError::Lost(self),
            WaitError::Failed(message) => AttemptError::Failed(message),
        })
    }
}

#[derive(Debug)]
enum WaitError {
    /// The awaited condition did not hold within the wait's bound.
    Expired(String),
    Failed(String),
}

impl From<String> for WaitError {
    fn from(error: String) -> Self {
        WaitError::Failed(error)
    }
}

impl From<WaitError> for String {
    fn from(error: WaitError) -> Self {
        match error {
            WaitError::Expired(error) | WaitError::Failed(error) => error,
        }
    }
}

trait EnumerationPort {
    /// Waits up to `bound` board ticks for the controller to activate.
    fn await_activation(&mut self, bound: u64) -> Result<(), String>;
    fn reset(&mut self) -> Result<(), String>;
    fn control_in(&mut self, setup: [u8; 8], count: usize) -> Result<Vec<u8>, WaitError>;
    fn control_status(&mut self, setup: [u8; 8]) -> Result<(), WaitError>;
    fn advance_ticks(&mut self, ticks: u64) -> Result<RunOutcome, String>;
}

impl EnumerationPort for Ff80 {
    fn await_activation(&mut self, bound: u64) -> Result<(), String> {
        Ok(self.wait("USB controller activation", bound, |host| Ok(host.status()?.register(0x090) & 6 == 6))?)
    }
    fn reset(&mut self) -> Result<(), String> {
        self.machine.session.usb_reset(&self.usb())
    }
    fn control_in(&mut self, setup: [u8; 8], count: usize) -> Result<Vec<u8>, WaitError> {
        Ff80::control_in(self, setup, count)
    }
    fn control_status(&mut self, setup: [u8; 8]) -> Result<(), WaitError> {
        Ff80::control_status(self, setup)
    }
    fn advance_ticks(&mut self, ticks: u64) -> Result<RunOutcome, String> {
        Ff80::advance_ticks(self, ticks)
    }
}

enum EnumerationAttempts { Once, Recovery }

fn enumerate_port(port: &mut impl EnumerationPort, activation: u64, policy: EnumerationAttempts) -> Result<Enumeration, EnumerationError> {
    let limit = match policy { EnumerationAttempts::Once => 1, EnumerationAttempts::Recovery => ENUMERATION_ATTEMPTS };
    port.await_activation(activation)?;
    let mut lost_stages = Vec::new();
    for attempts in 1..=limit {
        match enumerate_after_reset(port) {
            Ok((device, configuration)) => return Ok(Enumeration { device, configuration, attempts, lost_stages }),
            Err(AttemptError::Lost(stage)) => lost_stages.push(stage),
            Err(AttemptError::Failed(message)) => return Err(EnumerationError { message, attempts, lost_stages }),
        }
    }
    let message = format!("each of {limit} enumerations lost a control stage: {lost_stages:?}");
    Err(EnumerationError { message, attempts: limit, lost_stages })
}

fn enumerate_after_reset(port: &mut impl EnumerationPort) -> Result<(Vec<u8>, Vec<u8>), AttemptError> {
    port.reset()?;
    wait_board_ticks(port, RESET_RECOVERY_TICKS, "bus reset recovery")?;
    let device = EnumerationStage::DeviceDescriptor.transfer(port.control_in([0x80, 6, 0, 1, 0, 0, 18, 0], 18))?;
    if device.len() != 18 {
        return Err(AttemptError::Failed(format!("unexpected device descriptor {}", encode_hex(&device))));
    }
    EnumerationStage::SetAddress.transfer(port.control_status([0, 5, 1, 0, 0, 0, 0, 0]))?;
    wait_board_ticks(port, SET_ADDRESS_RECOVERY_TICKS, "SetAddress recovery wait")?;
    let head = EnumerationStage::ConfigurationHeader.transfer(port.control_in([0x80, 6, 0, 2, 0, 0, 9, 0], 9))?;
    let total = head.get(2..4).map(|bytes| usize::from(u16::from_le_bytes([bytes[0], bytes[1]]))).unwrap_or(0);
    if head.len() != 9 || !(9..=256).contains(&total) {
        return Err(AttemptError::Failed(format!("unexpected configuration descriptor head {}", encode_hex(&head))));
    }
    let length = (total as u16).to_le_bytes();
    let configuration = EnumerationStage::ConfigurationDescriptor.transfer(port.control_in([0x80, 6, 0, 2, 0, 0, length[0], length[1]], total))?;
    if configuration.len() != total {
        return Err(AttemptError::Failed("configuration descriptor is truncated".into()));
    }
    EnumerationStage::SetConfiguration.transfer(port.control_status([0, 9, configuration[5], 0, 0, 0, 0, 0]))?;
    wait_board_ticks(port, CONFIGURED_SETTLE_TICKS, "configured settle")?;
    Ok((device, configuration))
}

fn wait_board_ticks(port: &mut impl EnumerationPort, ticks: u64, label: &str) -> Result<(), String> {
    if port.advance_ticks(ticks)? != RunOutcome::Completed {
        return Err(format!("{label}: a capture drain or trace pause stopped the wait"));
    }
    Ok(())
}

/// The FF80 service's session and memory-read frames.
mod service {
    pub const OPEN: u8 = 0xc0;
    pub const CLOSE: u8 = 0xc4;
    pub const REQUEST: u8 = 0xd0;
    pub const REPLY: u8 = 0xd1;
    pub const REPLY_HEAD: usize = 36;

    pub fn control(opcode: u8, length: usize, session: [u8; 2]) -> [u8; 12] {
        let [high, low] = (length as u16).to_be_bytes();
        [opcode, 0, 0, 0, 0, 0, 0, 0, high, low, session[1], session[0]]
    }

    pub fn memory_read(address: u32, count: u32) -> Vec<u8> {
        [0x20_0001, 0, 0, 0, 2, 0, 0, address, count].into_iter().flat_map(u32::to_le_bytes).collect()
    }
}

impl Ff80 {
    /// Reads `count` bytes at `address` through the FF80 service, in a session of its own.
    pub fn service_read(&mut self, address: u32, count: u32) -> Result<Vec<u8>, String> {
        self.release_rendezvous()?;
        self.control_out(&service::control(service::OPEN, 8, [0; 2]))?;
        let opened = self.bulk_in(BulkPipes::FF80, 8)?;
        let session = [opened[0], opened[1]];
        let request = service::memory_read(address, count);
        self.control_out(&service::control(service::REQUEST, request.len(), session))?;
        self.bulk_out(BulkPipes::FF80, &request)?;
        let length = service::REPLY_HEAD + count as usize;
        self.control_out(&service::control(service::REPLY, length, session))?;
        let reply = self.bulk_in(BulkPipes::FF80, length)?;
        self.control_out(&service::control(service::CLOSE, 2, session))?;
        self.bulk_in(BulkPipes::FF80, 2)?;
        if reply.len() != length { return Err(format!("the memory read returned {} of {length} bytes", reply.len())); }
        Ok(reply[service::REPLY_HEAD..].to_vec())
    }

    pub fn transfer(&mut self, request: &Transfer) -> Result<(usize, Vec<u8>), String> {
        let started = self.machine.instructions();
        let clock = Instant::now();
        self.release_rendezvous()?;
        let (kind, frame, result) = match request {
            Transfer::Control { bytes } => {
                let payload = decode_hex(bytes)?;
                if payload.len() != 12 {
                    return Err("control transfer must carry the internal twelve-byte request".into());
                }
                self.control_out(&payload)?;
                ("control", payload.clone(), (payload.len(), Vec::new()))
            }
            Transfer::BulkOut { endpoint, bytes } => {
                let payload = decode_hex(bytes)?;
                if *endpoint != BulkPipes::FF80.out {
                    return Err("RAM-push bridge admits only bulk OUT endpoint 2".into());
                }
                self.bulk_out(BulkPipes::FF80, &payload)?;
                ("bulk-out", payload.clone(), (payload.len(), Vec::new()))
            }
            Transfer::BulkIn { endpoint, count } => {
                if *endpoint != BulkPipes::FF80.input {
                    return Err("RAM-push bridge admits only bulk IN endpoint 0x81".into());
                }
                let payload = self.bulk_in(BulkPipes::FF80, *count)?;
                ("bulk-in", Vec::new(), (payload.len(), payload))
            }
        };
        let opcode = (frame.len() >= 4).then(|| format!("{:08x}", u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]])));
        let function = (frame.len() >= 20).then(|| u32::from_le_bytes([frame[16], frame[17], frame[18], frame[19]]));
        self.transfer_log.push(json!({
            "transfer": kind, "bytes": result.0, "opcode": opcode, "function": function,
            "instructions": self.machine.instructions() - started,
            "host_seconds": clock.elapsed().as_secs_f64(),
        }));
        self.profile.transfers += 1;
        self.profile.transfer_seconds += clock.elapsed().as_secs_f64();
        self.profile.transfer_instructions += self.machine.instructions() - started;
        Ok(result)
    }

    pub fn key(&mut self, key: RouteKey, pulse: KeyPulse) -> Result<(), String> {
        self.machine.key(key, pulse)?;
        self.observe()
    }

    pub fn latched_key(&mut self, key: RouteKey, pulse: KeyPulse) -> Result<(), String> {
        self.machine.press_latched(Press::Key(key), pulse)?;
        self.observe()
    }

    pub fn settled_key(&mut self, key: Press, pulse: KeyPulse, budget: Hold) -> Result<crate::render::Settle, String> {
        let settle = crate::render::settled_key(&mut self.machine, key, pulse, budget)?;
        self.observe()?;
        Ok(settle)
    }

    pub fn pending_settled_key(&mut self, pending: &mut crate::render::PendingSettle) -> Result<Option<crate::render::Settle>, String> {
        let result = pending.resume(&mut self.machine)?;
        self.observe()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET_ADDRESS: [u8; 8] = [0, 5, 1, 0, 0, 0, 0, 0];
    const CONFIGURATION: [u8; 18] = [9, 2, 18, 0, 1, 1, 0, 0xc0, 0, 9, 4, 0, 0, 0, 0xff, 0, 0, 0];

    /// A device answering descriptors at once, on a board clock of 5 instructions per 2 ticks,
    /// that loses the status stage of its next `lost_statuses` SetAddress requests.
    struct Bench {
        instructions: u64,
        drain: bool,
        lost_statuses: u8,
        setups: Vec<([u8; 8], u64)>,
        resets: Vec<u64>,
    }
    impl Bench {
        fn new() -> Self { Self { instructions: 0, drain: false, lost_statuses: 0, setups: Vec::new(), resets: Vec::new() } }
        fn now(&self) -> u64 { self.instructions * 2 / 5 }
        fn tick_of(&self, setup: [u8; 8]) -> u64 {
            self.setups.iter().find(|(seen, _)| seen[..4] == setup[..4]).map(|(_, tick)| *tick).expect("request sent")
        }
        fn sent(&self, setup: [u8; 8]) -> usize {
            self.setups.iter().filter(|(seen, _)| seen[..4] == setup[..4]).count()
        }
    }
    impl EnumerationPort for Bench {
        fn await_activation(&mut self, _: u64) -> Result<(), String> { Ok(()) }
        fn reset(&mut self) -> Result<(), String> { self.resets.push(self.now()); Ok(()) }
        fn control_in(&mut self, setup: [u8; 8], count: usize) -> Result<Vec<u8>, WaitError> {
            self.setups.push((setup, self.now()));
            Ok(if setup[3] == 1 { vec![0x12; 18] } else { CONFIGURATION[..count].to_vec() })
        }
        fn control_status(&mut self, setup: [u8; 8]) -> Result<(), WaitError> {
            self.setups.push((setup, self.now()));
            if setup == SET_ADDRESS && self.lost_statuses > 0 {
                self.lost_statuses -= 1;
                self.instructions += WAIT_BUDGET * 5 / 2;
                return Err(WaitError::Expired("control status IN: board-tick budget expired".into()));
            }
            Ok(())
        }
        fn advance_ticks(&mut self, ticks: u64) -> Result<RunOutcome, String> {
            if self.drain { return Ok(RunOutcome::DrainRequired); }
            self.instructions += ticks * 5 / 2;
            Ok(RunOutcome::Completed)
        }
    }

    #[test]
    fn enumeration_requests_follow_reset_and_set_address_by_board_time() {
        let mut bench = Bench::new();
        let configuration = enumerate_port(&mut bench, ACTIVATION_TICKS, EnumerationAttempts::Recovery).unwrap().configuration;
        assert_eq!(configuration, CONFIGURATION);
        assert_eq!(bench.tick_of([0x80, 6, 0, 1, 0, 0, 0, 0]) - bench.resets[0], 600_000);
        assert_eq!(bench.tick_of([0x80, 6, 0, 2, 0, 0, 0, 0]) - bench.tick_of(SET_ADDRESS), 120_000);
    }

    #[test]
    fn a_lost_status_stage_is_recovered_by_a_bus_reset_and_a_second_enumeration() {
        let mut bench = Bench::new();
        bench.lost_statuses = 1;
        let enumeration = enumerate_port(&mut bench, ACTIVATION_TICKS, EnumerationAttempts::Recovery).unwrap();
        assert_eq!((enumeration.attempts, enumeration.configuration.as_slice()), (2, CONFIGURATION.as_slice()));
        assert_eq!(enumeration.lost_stages, [EnumerationStage::SetAddress]);
        assert_eq!(bench.resets.len(), 2);
        assert_eq!(bench.sent(SET_ADDRESS), 2);
        assert!(bench.tick_of([0x80, 6, 0, 2, 0, 0, 0, 0]) > bench.resets[1]);
    }

    #[test]
    fn the_bulk_endpoints_come_from_the_first_interface() {
        let interface = [9, 4, 0, 0, 3, 6, 1, 1, 0];
        let end = |address: u8, attributes: u8, bytes: u16| [7, 5, address, attributes, bytes.to_le_bytes()[0], bytes.to_le_bytes()[1], 0];
        let of = |ends: &[[u8; 7]]| BulkPipes::of(&[&[9, 2, 0, 0, 1, 1, 0, 0xc0, 25][..], &interface, &ends.concat()].concat());
        let wanted = BulkPipes { out: 1, input: 0x82, packet_bytes: 512 };
        assert_eq!(of(&[end(0x83, 3, 8), end(0x82, 2, 512), end(1, 2, 512)]), Ok(wanted));
        assert!(of(&[end(0x82, 2, 512), end(1, 2, 64)]).is_err());
        assert!(of(&[end(0x82, 2, 512), end(0x83, 2, 512), end(1, 2, 512)]).is_err());
        assert!(of(&[end(0x82, 2, 512)]).is_err());
        assert!(of(&[]).is_err());
        let second = [&[9, 2, 0, 0, 2, 1, 0, 0xc0, 25][..], &end(0x82, 2, 64), &interface, &end(1, 2, 64), &end(0x81, 2, 64), &interface, &end(3, 2, 64)].concat();
        assert_eq!(BulkPipes::of(&second), Ok(BulkPipes { out: 1, input: 0x81, packet_bytes: 64 }));
        assert!(BulkPipes::of(&[9, 2, 0, 0, 1, 1, 0, 0xc0, 25, 7, 5, 1]).is_err());
        assert!(BulkPipes::of(&[0, 5]).is_err());
    }

    #[test]
    fn three_consecutive_lost_status_stages_fail_enumeration() {
        let mut bench = Bench::new();
        bench.lost_statuses = 3;
        let error = enumerate_port(&mut bench, ACTIVATION_TICKS, EnumerationAttempts::Recovery).err().unwrap();
        assert_eq!(error.attempts, 3);
        assert_eq!(error.lost_stages, [EnumerationStage::SetAddress; 3]);
        assert_eq!(bench.resets.len(), 3);
        assert_eq!(bench.sent([0x80, 6, 0, 2, 0, 0, 0, 0]), 0);
        assert_eq!(bench.sent([0, 9, CONFIGURATION[5], 0, 0, 0, 0, 0]), 0);
    }

    #[test]
    fn single_attempt_refuses_a_lost_stage_without_a_second_bus_reset() {
        let mut bench = Bench::new();
        bench.lost_statuses = 1;
        let error = enumerate_port(&mut bench, ACTIVATION_TICKS, EnumerationAttempts::Once).err().unwrap();
        assert_eq!(error.attempts, 1);
        assert_eq!(error.lost_stages, [EnumerationStage::SetAddress]);
        assert_eq!(bench.resets.len(), 1);
        assert_eq!(bench.sent(SET_ADDRESS), 1);
    }

    #[test]
    fn an_outstanding_capture_page_ends_enumeration_before_the_first_request() {
        let mut bench = Bench::new();
        bench.drain = true;
        assert!(enumerate_port(&mut bench, ACTIVATION_TICKS, EnumerationAttempts::Recovery).is_err());
        assert_eq!(bench.resets.len(), 1);
        assert!(bench.setups.is_empty());
    }
}
