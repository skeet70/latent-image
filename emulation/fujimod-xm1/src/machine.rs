//! A strict X-M1 session and its run document; runs record armed instruction
//! points and stop at the R4F guard's refusals.

use crate::frame_capture::CapturedFrame;
use crate::guest::{HDMI_CONNECTOR, DialTurn, GpioKey, MenuState, ModeDialPosition, ModeDialWindow, PhysicalShutterPosition, Press, RouteKey, ShutterStage, set_adc};
use crate::modal_permit::CoreId;
use crate::r4f::Guard;
use crate::run::RunDocument;
use crate::sd_host::{CardPull, Contacts, MediaRead, ReadFault, RetainedCard, SectorAddress, SectorCount, SdHost};
use crate::trace::{CaptureMemory, CaptureScope, CollectionOutcome, InstructionCount, TraceSites};
use fujimod_emulator::session::Session;
use fujimod_emulator_devices::exr2::irq::InterruptController;
use fujimod_emulator_devices::exr2::scanout_frame::Frame as ScanoutFrame;
use fujimod_emulator_devices::parts::hdmi_sink::Television;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

const RELEASE_POLL: u64 = 250_000;
const PHASE_POLL: u64 = 20_000;
/// Longest run between two guard scans.
const GUARD_WINDOW: u64 = 1_000_000;


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunOutcome {
    Completed,
    Stopped,
    DrainRequired,
    Failed,
}

/// Lowest-index CPU with a sticky native execution refusal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeExecutionRefusal {
    pub core: CoreId,
}

impl std::fmt::Display for NativeExecutionRefusal {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(output, "native execution refusal on core {}", self.core.0)
    }
}

/// How long a press holds its input, or how long a host wait may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Instructions(u64),
    /// Board ticks of guest time.
    BoardTicks(u64),
}

impl Hold {
    /// A quarter of the bound, in its unit.
    pub const fn quarter(self) -> Self {
        match self {
            Self::Instructions(count) => Self::Instructions(count / 4),
            Self::BoardTicks(ticks) => Self::BoardTicks(ticks / 4),
        }
    }
}

/// Board ticks per millisecond at the run document's 12 MHz device clock policy.
pub const TICKS_PER_MS: u64 = 12_000;

/// Guest progress: machine instructions and board ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spent {
    pub instructions: u64,
    pub ticks: u64,
}

/// Instructions a run may still take before `bound` is spent, or `None` once it is. A tick bound counts board time
/// alone, whatever the instructions spent, and converts the ticks left at the full rate (`rate` instructions per tick
/// as (numerator, denominator), no core waiting): the most those ticks can hold. With cores waiting, a run of that
/// many instructions passes the tick endpoint, so tick-bounded loops advance in polls and check between them.
pub fn remaining(bound: Hold, spent: Spent, (numerator, denominator): (u64, u64)) -> Option<u64> {
    let left = match bound {
        Hold::Instructions(budget) => budget.saturating_sub(spent.instructions),
        Hold::BoardTicks(ticks) => (ticks.saturating_sub(spent.ticks) * numerator).div_ceil(denominator),
    };
    (left > 0).then_some(left)
}

/// A hold, and a cap on the wait for the debounced release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPulse {
    pub hold: Hold,
    pub release: Hold,
}

impl KeyPulse {
    pub const fn instructions(hold: u64, release: u64) -> Self {
        Self { hold: Hold::Instructions(hold), release: Hold::Instructions(release) }
    }

    pub const fn ticks(hold: u64, release: u64) -> Self {
        Self { hold: Hold::BoardTicks(hold), release: Hold::BoardTicks(release) }
    }
}

enum InputPad {
    Adc(RouteKey),
    Gpio(GpioKey, GpioReleaseKey),
}

pub struct PendingPress {
    press: Press,
    pad: InputPad,
    hold_end: u64,
    hold_until: Option<u64>,
    release_budget: Hold,
    release_start: Option<Spent>,
    poll_end: Option<u64>,
}

/// Board ticks between two X-M1 key-scanner samples (period argument 25, 25 ms at 12 MHz).
pub const SCAN_INTERVAL_TICKS: u64 = 300_000;

/// Two scan intervals, the longest an ADC key row waits for its second matching sample, plus
/// 120,000 ticks (10 ms); 2.4 of the 40 scans before rows 14..20 repeat.
pub const SCANNED_HOLD_TICKS: u64 = 2 * SCAN_INTERVAL_TICKS + 120_000;
pub const SCANNED_HOLD: Hold = Hold::BoardTicks(SCANNED_HOLD_TICKS);

/// Release caps of the bridge's ADC keys: 270 ms and 540 ms, the board time their 6M- and 12M-instruction caps took
/// at the 22,040 instructions per millisecond the UI's long-press timer ran at in this bridge
/// (reports/key-press-injection.md section 4), to 10 ms.
pub const MENU_PULSE: KeyPulse = KeyPulse { hold: SCANNED_HOLD, release: Hold::BoardTicks(270 * TICKS_PER_MS) };
pub const DIRECTIONAL_PULSE: KeyPulse = KeyPulse { hold: SCANNED_HOLD, release: Hold::BoardTicks(540 * TICKS_PER_MS) };

/// The default pulse of an ADC key.
pub fn key_pulse(key: RouteKey) -> KeyPulse {
    match key {
        RouteKey::Up | RouteKey::Down | RouteKey::Left | RouteKey::Right => DIRECTIONAL_PULSE,
        RouteKey::Ok | RouteKey::Back | RouteKey::Q => MENU_PULSE,
    }
}

/// A press's key-table row at the end of its hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Latch {
    Latched,
    /// The row read released at `hold_end` guest instructions.
    Unlatched { hold_end: u64 },
    /// The sub-command dial has no key-table row.
    Untracked,
}

#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
struct ReleaseRoute(String);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(transparent)]
pub struct ReleaseSegment(String);

#[derive(Default, Debug, Serialize)]
struct ReleaseContext {
    route: Option<ReleaseRoute>,
    segment: Option<ReleaseSegment>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(transparent)]
struct GuestInstructions(u64);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(transparent)]
struct BoardTicks(u64);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum CapUnit {
    Instructions,
    BoardTicks,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(transparent)]
struct KeyRow(u64);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum GpioReleaseKey {
    Play,
    Fn,
    DialPush,
    DialLeft,
    DialRight,
    HalfPress,
    FullPress,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(untagged)]
enum ReleaseKey {
    Adc(RouteKey),
    Gpio(GpioReleaseKey),
}

#[derive(Debug, Serialize)]
pub struct KeyReleaseObservation {
    route: Option<ReleaseRoute>,
    segment: Option<ReleaseSegment>,
    key: ReleaseKey,
    row: Option<KeyRow>,
    /// The release cap, in `cap_unit`.
    cap: u64,
    cap_unit: CapUnit,
    instructions_used: GuestInstructions,
    ticks_used: BoardTicks,
    instructions: GuestInstructions,
}

/// A GPIO press's release on the input-status word the guest reads. The host queues a pad request; the board applies
/// it with the device events due at the current tick, which it processes before the guest's next instruction.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct PadRelease {
    /// Board tick and machine instruction count at which the host queued the release.
    pub requested_tick: u64,
    pub requested_instructions: u64,
    /// Whether the input-status word still read pressed when the release was queued.
    pub pressed_at_request: bool,
    /// Board tick and instruction count once the word read released.
    pub applied_tick: u64,
    pub applied_instructions: u64,
}

pub struct Machine {
    pub document: RunDocument,
    pub session: Session,
    /// The first strict stop; no input is admitted after it.
    pub failure: Option<String>,
    pub traces: TraceSites,
    pub render_provenance: Option<crate::render_provenance::Collector>,
    pub render_stack_diagnostic: Option<crate::render_stack::Collector>,
    heap_log: Option<crate::heap_log::Collector>,
    device_stores: Option<crate::device_stores::Collector>,
    pc_profile: Option<crate::pc_profile::Collector>,
    pub stack_observation: Option<crate::stack_observation::Collector>,
    pub guard: Guard,
    pub retired: crate::retired::Stop,
    pub key_release_observations: Vec<KeyReleaseObservation>,
    release_context: ReleaseContext,
    release_log: Option<PathBuf>,
    native_refusal: Option<NativeExecutionRefusal>,
    /// The latest GPIO press's release.
    pub last_pad_release: Option<PadRelease>,
    /// Presentation tracking's state when the current guard began.
    presentation_guard: Option<crate::presentation::Mark>,
}

pub fn instructions(session: &Session) -> u64 {
    session.board.instruction_counts().iter().sum()
}

impl AsMut<Machine> for Machine {
    fn as_mut(&mut self) -> &mut Machine { self }
}

/// What the interrupts of each core did to each other since the reset or the restored checkpoint: the most lines in service at
/// once, `[interrupted, taken, count]` and, for each line, `[line, ticks, since, behind]` of its longest wait while enabled.
pub fn interrupt_nesting(machine: &Machine) -> Result<serde_json::Value, String> {
    ["irq0", "irq1"].into_iter().map(|name| {
        machine.session.board.inspect_device::<InterruptController, _>(machine.session.node(name)?, |controller| {
            let nesting = controller.nesting();
            Ok(serde_json::json!({
                "deepest": nesting.deepest,
                "interrupted": nesting.pairs.iter().map(|((outer, taken), count)| (outer, taken, count)).collect::<Vec<_>>(),
                "longest_waits": nesting.longest_waits.iter().map(|(line, wait)| (line, wait.ticks, wait.since, wait.behind)).collect::<Vec<_>>(),
            }))
        })
    }).collect()
}

impl Machine {
    /// A machine with the R4F guard and the retired-span stop armed.
    pub fn new(document: RunDocument, session: Session) -> Result<Self, String> {
        Self::declared(document, session, &[])
    }

    /// As [`Machine::new`], with `declarations` added to the retired-span stop's sources.
    pub fn declared(document: RunDocument, session: Session, declarations: &[PathBuf]) -> Result<Self, String> {
        let mut guard = Guard::for_staged_run()?;
        guard.arm(&session.board)?;
        let mut retired = crate::retired::Stop::for_staged_run(declarations)?;
        retired.arm(&session.board)?;
        let heap_log = crate::heap_log::Collector::from_environment(&session)?;
        let device_stores = crate::device_stores::Collector::from_environment(&session, document.devices.get())?;
        let pc_profile = crate::pc_profile::Collector::from_environment(&session)?;
        Ok(Self {
            document, session, failure: None, traces: TraceSites::default(), guard, retired,
            render_provenance: None,
            render_stack_diagnostic: None,
            heap_log,
            device_stores,
            pc_profile,
            stack_observation: None,
            key_release_observations: Vec::new(),
            release_context: ReleaseContext {
                route: std::env::var("XM1_KEY_RELEASE_ROUTE").ok().map(ReleaseRoute),
                segment: None,
            },
            release_log: std::env::var_os("XM1_KEY_RELEASE_LOG").map(PathBuf::from),
            native_refusal: None,
            last_pad_release: None,
            presentation_guard: None,
        })
    }

    pub fn begin_render_provenance(&mut self, presentation: Option<crate::presentation::OwnedSites>) -> Result<(), String> {
        if self.render_provenance.is_some() { return Err("render provenance already active".into()); }
        let (_, graph) = crate::run::graph(&self.document)?;
        self.render_provenance = Some(crate::render_provenance::Collector::begin(&self.session, graph.mappings)?);
        self.traces.begin_presentation_tracking(&self.session, presentation)?;
        self.traces.render_object_provenance_sequence = Some(0);
        Ok(())
    }

    pub fn begin_render_stack_diagnostic(&mut self, request: crate::render_stack::BeginRequest) -> Result<(), String> {
        if self.render_stack_diagnostic.is_some() { return Err("render stack diagnostic already active".into()); }
        let (_, graph) = crate::run::graph(&self.document)?;
        self.render_stack_diagnostic = Some(crate::render_stack::Collector::begin(&self.session, &graph, request)?);
        Ok(())
    }

    pub fn begin_stack_observation(&mut self, request: crate::stack_observation::Request) -> Result<(), String> {
        if self.stack_observation.is_some() { return Err("stack observation already active".into()); }
        self.stack_observation = Some(crate::stack_observation::Collector::begin(&self.session, request)?);
        Ok(())
    }

    /// The stack observation's report; RESTART begins a new low-water after it.
    pub fn stack_observation_report(&self, restart: bool) -> Result<serde_json::Value, String> {
        let collector = self.stack_observation.as_ref().ok_or("stack observation is not active")?;
        let report = collector.report()?;
        if restart { collector.restart(); }
        Ok(report)
    }

    fn collect_render_provenance(&mut self) -> Result<(), String> {
        if let Some(collector) = &mut self.render_provenance {
            collector.collect(&self.session)?;
            self.traces.render_object_provenance_sequence = Some(collector.sequence());
        }
        Ok(())
    }

    pub(crate) fn begin_capture_observation(&mut self, scope: CaptureScope) -> Result<(), String> {
        if self.traces.needs_capture_memory(scope) {
            let (_, graph) = crate::run::graph(&self.document)?;
            self.traces.prepare_memory(&self.session, CaptureMemory::from_graph(graph)?);
        }
        self.traces.begin_capture_observation(scope)
    }

    pub fn set_release_context(&mut self, segment: Option<ReleaseSegment>) {
        self.release_context.segment = segment;
    }

    fn observe_incomplete_release(&mut self, key: ReleaseKey, row: Option<KeyRow>, cap: Hold, start: Spent) {
        let instructions = self.instructions();
        let (cap, cap_unit) = match cap {
            Hold::Instructions(count) => (count, CapUnit::Instructions),
            Hold::BoardTicks(ticks) => (ticks, CapUnit::BoardTicks),
        };
        let observation = KeyReleaseObservation {
            route: self.release_context.route.clone(),
            segment: self.release_context.segment.clone(),
            key,
            row,
            cap,
            cap_unit,
            instructions_used: GuestInstructions(instructions - start.instructions),
            ticks_used: BoardTicks(self.session.board.now() - start.ticks),
            instructions: GuestInstructions(instructions),
        };
        if let Some(path) = &self.release_log {
            let result = (|| -> Result<(), String> {
                let mut line = serde_json::to_vec(&observation).map_err(|error| error.to_string())?;
                line.push(b'\n');
                std::fs::OpenOptions::new().create(true).append(true).open(path)
                    .and_then(|mut file| file.write_all(&line)).map_err(|error| error.to_string())
            })();
            if let Err(error) = result {
                eprintln!("{}: key-release observation: {error}", path.display());
            }
        }
        self.key_release_observations.push(observation);
    }

    /// Removes host instrumentation before a session checkpoint.
    pub fn disarm(&mut self) -> Result<(), String> {
        if let Some(collector) = &mut self.render_stack_diagnostic { collector.disarm(&self.session)?; }
        if let Some(collector) = &mut self.render_provenance { collector.disarm(&self.session)?; }
        if let Some(collector) = &mut self.heap_log { collector.disarm(&self.session)?; }
        if let Some(collector) = &mut self.device_stores { collector.disarm(&self.session)?; }
        if let Some(collector) = &mut self.stack_observation { collector.disarm(&self.session)?; }
        self.traces.teardown(&self.session)?;
        self.retired.disarm(&self.session.board)?;
        self.guard.disarm(&self.session.board)
    }

    pub fn rearm(&mut self) -> Result<(), String> {
        self.guard.arm(&self.session.board)?;
        self.retired.arm(&self.session.board)?;
        if let Some(collector) = &mut self.render_provenance { collector.rearm(&self.session)?; }
        if let Some(collector) = &mut self.heap_log { collector.rearm(&self.session)?; }
        if let Some(collector) = &mut self.device_stores { collector.rearm(&self.session)?; }
        if let Some(collector) = &mut self.stack_observation { collector.rearm(&self.session)?; }
        self.traces.reinstall(&self.session)
    }

    /// Fails `require_presentations` from now on when a tracked presentation fails; no effect while presentation
    /// tracking is inactive.
    pub fn guard_presentations(&mut self) {
        self.presentation_guard = self.traces.presentation_mark();
    }

    pub fn end_presentation_guard(&mut self) {
        self.presentation_guard = None;
    }

    /// Fails when a tracked presentation failed, or tracking failed, since `guard_presentations`.
    pub fn require_presentations(&self) -> Result<(), String> {
        match self.presentation_guard {
            Some(mark) => self.traces.presentations_since(mark).map_err(|failure| format!("a presentation failed during the key: {failure}")),
            None => Ok(()),
        }
    }

    /// The latest presentation acknowledged since `guard_presentations`.
    pub fn acknowledged_presentation(&self) -> Option<crate::presentation::Acknowledgement> {
        self.presentation_guard.and_then(|mark| self.traces.acknowledged_presentation_since(mark))
    }

    pub fn instructions(&self) -> u64 {
        instructions(&self.session)
    }

    /// Instructions and board ticks so far.
    pub fn progress(&self) -> Spent {
        Spent { instructions: self.instructions(), ticks: self.session.board.now() }
    }

    /// Instructions a run may still take within `bound`, counted from `start`; `None` once it is spent.
    pub fn left(&self, bound: Hold, start: Spent) -> Option<u64> {
        let now = self.progress();
        let rate = &self.document.execution.instructions_per_tick;
        remaining(bound, Spent { instructions: now.instructions - start.instructions, ticks: now.ticks - start.ticks },
            (rate.numerator, rate.denominator))
    }

    pub fn native_execution_refusal(&self) -> Option<NativeExecutionRefusal> {
        self.native_refusal
    }

    fn pending_native_refusal(&self) -> Option<NativeExecutionRefusal> {
        let mut core = CoreId(0);
        // Board CPU indices are dense; cpu() fails only for an out-of-bounds index.
        while let Ok(cpu) = self.session.board.cpu(core.0) {
            if cpu.execution_refused() {
                return Some(NativeExecutionRefusal { core });
            }
            core.0 += 1;
        }
        None
    }

    fn consume_native_refusal(&mut self, cause: NativeExecutionRefusal) -> RunOutcome {
        self.native_refusal = Some(cause);
        self.failure = Some(cause.to_string());
        RunOutcome::Failed
    }

    /// Records every armed site entered, and returns early after a stop label's entry.
    pub fn run(&mut self, count: u64) -> RunOutcome {
        self.run_until(count, None)
    }

    /// Runs at most `count` instructions, ending at board tick `until` when given.
    pub fn run_until(&mut self, count: u64, until: Option<u64>) -> RunOutcome {
        let outcome = self.run_until_observed(count, until);
        if let Some(collector) = &mut self.device_stores {
            if let Err(error) = collector.flush_due(&self.session) {
                self.failure.get_or_insert(error);
                return RunOutcome::Failed;
            }
        }
        outcome
    }

    fn run_until_observed(&mut self, count: u64, until: Option<u64>) -> RunOutcome {
        if self.traces.paused && self.failure.is_none() {
            return RunOutcome::Stopped;
        }
        if self.failure.is_some() {
            return RunOutcome::Failed;
        }
        let entry_native_refusal = self.pending_native_refusal();
        if self.traces.capture_page_outstanding() && entry_native_refusal.is_none() {
            return RunOutcome::DrainRequired;
        }
        let mut current = match InstructionCount::from_board(&self.session) {
            Ok(current) => current,
            Err(error) => {
                self.failure = Some(error);
                return RunOutcome::Failed;
            }
        };
        let end = current.value().saturating_add(count);
        let collected = if self.traces.capture_observation_active() || self.traces.modal_observation_active() || self.traces.presentation_tracking_active() {
            match self.traces.collect(&self.session, current) {
                Ok(collected) => collected,
                Err(error) => {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            }
        } else {
            CollectionOutcome::Continue
        };
        if let Some(cause) = entry_native_refusal {
            if let Err(error) = self.retired.scan().and_then(|()| self.guard.scan(&self.session.board)) {
                self.failure = Some(error);
                return RunOutcome::Failed;
            }
            return self.consume_native_refusal(cause);
        }
        match collected {
            CollectionOutcome::Stop => return RunOutcome::Stopped,
            CollectionOutcome::DrainRequired => return RunOutcome::DrainRequired,
            CollectionOutcome::Continue => {}
        }
        loop {
            if current.value() >= end || until.is_some_and(|tick| self.session.board.now() >= tick) {
                return RunOutcome::Completed;
            }
            let window = end.min(current.value().saturating_add(GUARD_WINDOW));
            if let Some(collector) = &self.render_stack_diagnostic {
                if let Err(error) = collector.before_advance(&self.session) {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            }
            if let Err(error) = self.traces.before_advance(&self.session) {
                self.failure = Some(error);
                return RunOutcome::Failed;
            }
            if let Some(collector) = &self.render_provenance {
                if let Err(error) = collector.begin_advance(&self.session) {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            }
            if let Some(collector) = &self.heap_log {
                if let Err(error) = collector.begin_advance(&self.session) {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            }
            if let Some(collector) = &mut self.device_stores { collector.begin_advance(&self.session); }
            self.traces.begin_advance();
            let result = match &mut self.pc_profile {
                Some(profile) => profile.run_window(&mut self.session, window, self.document.execution.quantum, until),
                None => self.session.board.run_window(window, self.document.execution.quantum, None, until),
            };
            let stack_result = self.render_stack_diagnostic.as_mut()
                .map(|collector| collector.after_advance(&self.session)).unwrap_or(Ok(()));
            let refused = self.retired.scan().and_then(|()| self.guard.scan(&self.session.board));
            let stores = self.device_stores.as_mut().map(|collector| collector.collect(&self.session)).unwrap_or(Ok(()));
            if let Err(error) = refused.and(result).and(stack_result).and(stores) {
                self.failure = Some(error);
                return RunOutcome::Failed;
            }
            current = match InstructionCount::from_board(&self.session) {
                Ok(current) => current,
                Err(error) => {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            };
            if let Err(error) = self.collect_render_provenance() {
                self.failure = Some(error);
                return RunOutcome::Failed;
            }
            if let Some(collector) = &mut self.heap_log {
                if let Err(error) = collector.collect(&self.session) {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            }
            let collected = match self.traces.collect(&self.session, current) {
                Ok(collected) => collected,
                Err(error) => {
                    self.failure = Some(error);
                    return RunOutcome::Failed;
                }
            };
            if let Some(cause) = self.pending_native_refusal() {
                return self.consume_native_refusal(cause);
            }
            match collected {
                CollectionOutcome::Stop => return RunOutcome::Stopped,
                CollectionOutcome::DrainRequired => return RunOutcome::DrainRequired,
                CollectionOutcome::Continue => {}
            }
        }
    }

    /// The instructions `ticks` board ticks take with no core waiting.
    pub fn hold_bound(&self, ticks: u64) -> u64 {
        let rate = &self.document.execution.instructions_per_tick;
        (ticks * rate.numerator).div_ceil(rate.denominator)
    }

    fn hold(&mut self, hold: Hold) {
        match hold {
            Hold::Instructions(count) => {
                self.run(count);
            }
            Hold::BoardTicks(ticks) => {
                let until = self.session.board.now().saturating_add(ticks);
                self.run_until(self.hold_bound(ticks), Some(until));
            }
        }
    }

    /// Releases Fn and the sub-command dial, which the scenario's input levels hold from reset: the boot ROM's card
    /// route needs both, and stock ignores every dial step while the dial is pushed.
    pub fn release_boot_keys(&mut self) -> Result<(), String> {
        let gpio = &self.document.gpio.0;
        for key in [self.document.firmware.dial_push(&self.session)?, self.document.firmware.fn_key(&self.session)?] {
            self.session.gpio(gpio, key.port, key.pin, !key.pressed_high)?;
        }
        Ok(())
    }

    pub fn dial_push(&mut self, pulse: KeyPulse) -> Result<Latch, String> {
        self.require_running()?;
        let key = self.document.firmware.dial_push(&self.session)?;
        self.gpio_press(key, GpioReleaseKey::DialPush, pulse)
    }

    /// Lets go of the sub-command dial's push, which the boot gesture holds from the reset on. The scanner takes no turn while it is held.
    pub fn release_dial_push(&mut self, settle: Hold) -> Result<(), String> {
        self.require_running()?;
        let key = self.document.firmware.dial_push(&self.session)?;
        self.session.gpio(&self.document.gpio.0, key.port, key.pin, !key.pressed_high)?;
        self.hold(settle);
        self.require_running()
    }

    pub fn play(&mut self, pulse: KeyPulse) -> Result<Latch, String> {
        self.require_running()?;
        let key = self.document.firmware.play(&self.session)?;
        self.gpio_press(key, GpioReleaseKey::Play, pulse)
    }

    pub fn fn_key(&mut self, pulse: KeyPulse) -> Result<Latch, String> {
        self.require_running()?;
        let key = self.document.firmware.fn_key(&self.session)?;
        self.gpio_press(key, GpioReleaseKey::Fn, pulse)
    }

    /// Sets the POWER switch's MCU status bit to OFF.
    pub fn switch_power_off(&mut self) -> Result<(), String> {
        use fujimod_emulator_devices::capability::SerialStatus;
        use crate::guest::POWER_SWITCH;
        self.require_running()?;
        let node = self.session.node(POWER_SWITCH.node)?;
        let status = self.session.board.inspect_capability::<dyn SerialStatus, _>(node,
            |serial| serial.status_value(POWER_SWITCH.route, POWER_SWITCH.register))?;
        self.session.serial_status_input(POWER_SWITCH.node, POWER_SWITCH.route, POWER_SWITCH.register, status | POWER_SWITCH.off)
    }

    /// Plugs `television` in, detection pin included, before the guest's next instruction.
    pub fn attach_television(&mut self, television: &Television) -> Result<(), String> {
        self.require_running()?;
        self.session.hdmi_attach(HDMI_CONNECTOR.sink, HDMI_CONNECTOR.transmitter, television)?;
        self.set_hdmi_detect(true)
    }

    /// Takes the cable out; without one it only raises the detection pin.
    pub fn detach_television(&mut self) -> Result<(), String> {
        self.require_running()?;
        self.session.hdmi_connection(HDMI_CONNECTOR.sink, HDMI_CONNECTOR.transmitter, false)?;
        self.set_hdmi_detect(false)
    }

    fn set_hdmi_detect(&mut self, cable: bool) -> Result<(), String> {
        let detect = HDMI_CONNECTOR.detect;
        self.session.gpio(&self.document.gpio.0, detect.port, detect.pin, !cable)?;
        self.apply_due_inputs()
    }

    /// Whether core 0 is at the stock power-off terminal and that address holds `b .`.
    pub fn at_power_off_terminal(&self) -> Result<bool, String> {
        use crate::guest::POWER_OFF_TERMINAL;
        if self.session.board.read_register(0, fujimod_emulator_cpu::Register::Pc)? != u64::from(POWER_OFF_TERMINAL) {
            return Ok(false);
        }
        let mut word = [0; 4];
        self.session.board.read_physical(u64::from(POWER_OFF_TERMINAL), &mut word)?;
        Ok(u32::from_le_bytes(word) == 0xeaff_fffe)
    }

    pub fn shutter(&mut self, stage: ShutterStage, pulse: KeyPulse) -> Result<Latch, String> {
        self.require_running()?;
        let key = self.document.firmware.shutter(&self.session, stage)?;
        let release = match stage {
            ShutterStage::Half => GpioReleaseKey::HalfPress,
            ShutterStage::Full => GpioReleaseKey::FullPress,
        };
        self.gpio_press(key, release, pulse)
    }

    pub fn set_shutter_position(&mut self, position: PhysicalShutterPosition) -> Result<(), String> {
        self.require_running()?;
        let half = self.document.firmware.shutter(&self.session, ShutterStage::Half)?;
        let full = self.document.firmware.shutter(&self.session, ShutterStage::Full)?;
        let gpio = &self.document.gpio.0;
        let mut drive = |key: GpioKey, pressed| {
            self.session.gpio(gpio, key.port, key.pin, if pressed { key.pressed_high } else { !key.pressed_high })
        };
        match position {
            PhysicalShutterPosition::Released => {
                drive(full, false)?;
                drive(half, false)
            }
            PhysicalShutterPosition::Half => {
                drive(full, false)?;
                drive(half, true)
            }
            PhysicalShutterPosition::Full => {
                drive(half, true)?;
                drive(full, true)
            }
        }
    }

    /// Releases the pad after the hold and waits for the row's debounced release byte.
    fn gpio_press(&mut self, key: GpioKey, release: GpioReleaseKey, pulse: KeyPulse) -> Result<Latch, String> {
        let released = self.document.firmware.key_table.base.0
            + key.row * self.document.firmware.key_table.row_bytes
            + self.document.firmware.key_table.released_offset;
        self.session.gpio(&self.document.gpio.0, key.port, key.pin, key.pressed_high)?;
        self.hold(pulse.hold);
        self.session.gpio(&self.document.gpio.0, key.port, key.pin, !key.pressed_high)?;
        let start = self.progress();
        let mut sampled = [0];
        self.session.board.read_physical(released, &mut sampled)?;
        let latch = if sampled[0] == 0 { Latch::Unlatched { hold_end: start.instructions } } else { Latch::Latched };
        self.apply_pad_release(key, release, start)?;
        while self.failure.is_none() {
            self.session.board.read_physical(released, &mut sampled)?;
            if sampled[0] == 0 {
                break;
            }
            let Some(left) = self.left(pulse.release, start) else {
                self.observe_incomplete_release(ReleaseKey::Gpio(release), Some(KeyRow(key.row)), pulse.release, start);
                break;
            };
            self.run(left.min(RELEASE_POLL));
        }
        self.require_running()?;
        Ok(latch)
    }

    /// Applies the release queued at `requested` to the input-status word the guest reads, and fails unless the word
    /// then reads `key` released: no press returns with its release still queued, even when its row reads released
    /// at once and the release wait does not step the guest.
    fn apply_pad_release(&mut self, key: GpioKey, release: GpioReleaseKey, requested: Spent) -> Result<(), String> {
        let pressed = |machine: &Self| machine.session.gpio_level(&machine.document.gpio.0, key.port, key.pin)
            .map(|high| high == key.pressed_high);
        let pressed_at_request = pressed(self)?;
        self.apply_due_inputs()?;
        if pressed(self)? {
            return Err(format!("the {release:?} pad still reads pressed after the board applied its due inputs"));
        }
        let applied = self.progress();
        self.last_pad_release = Some(PadRelease {
            requested_tick: requested.ticks, requested_instructions: requested.instructions, pressed_at_request,
            applied_tick: applied.ticks, applied_instructions: applied.instructions,
        });
        Ok(())
    }

    /// Processes the device events due at the current board tick, a queued pad request among them, as the board does
    /// at the start of every run before the guest's next instruction; runs no instruction, so it holds while every
    /// core waits or a trace pause holds the guest. A window ending at the current tick stops after that processing
    /// (FujiMod `Board::run_inner`).
    fn apply_due_inputs(&mut self) -> Result<(), String> {
        self.require_running()?;
        let start = InstructionCount::from_board(&self.session)?.value();
        let now = self.session.board.now();
        self.session.board.run_window(start + 1, self.document.execution.quantum, None, Some(now))?;
        if InstructionCount::from_board(&self.session)?.value() != start || self.session.board.now() != now {
            return Err("applying due inputs advanced the guest".into());
        }
        Ok(())
    }

    pub fn require_running(&self) -> Result<(), String> {
        match &self.failure {
            Some(failure) => Err(format!("the machine stopped: {failure}")),
            None => Ok(()),
        }
    }

    pub fn menu(&self) -> Result<Option<MenuState>, String> {
        self.document.firmware.menu(&self.session)
    }

    pub fn press_once(&mut self, press: Press, pulse: KeyPulse) -> Result<Latch, String> {
        match press {
            Press::Key(key) => self.key(key, pulse),
            Press::Dial(turn) => self.turn_dial(turn, pulse).map(|()| Latch::Untracked),
            Press::Shutter(stage) => self.shutter(stage, pulse),
            Press::Play => self.play(pulse),
            Press::Fn => self.fn_key(pulse),
        }
    }

    /// Presses once and fails when the key-table row read released at the end of the hold.
    pub fn press_latched(&mut self, press: Press, pulse: KeyPulse) -> Result<(), String> {
        let latch = self.press_once(press, pulse)?;
        self.require_running()?;
        match latch {
            Latch::Unlatched { hold_end } => Err(format!(
                "{press:?} press was not latched: its key row read released when the hold ended, at instruction {hold_end}")),
            Latch::Latched | Latch::Untracked => Ok(()),
        }
    }

    /// Drives the dial's four phases, each within a quarter of `pulse.hold` and refused unless
    /// the scanner samples it, then waits up to `pulse.release` for the released phase.
    pub fn turn_dial(&mut self, turn: DialTurn, pulse: KeyPulse) -> Result<(), String> {
        if self.failure.is_some() {
            return Err("Restore the checkpoint before another input after a strict stop".into());
        }
        self.document.firmware.subcommand_ready(&self.session)?;
        const RELEASED: u8 = 0b11;
        if self.document.firmware.subcommand_sampled(&self.session)? != RELEASED {
            return Err("the sub-command scanner has not sampled released pads".into());
        }
        let (port, pins) = (self.document.firmware.subcommand.port, self.document.firmware.subcommand.pins);
        let gpio = self.document.gpio.0.clone();
        let phase_budget = pulse.hold.quarter();
        for (pin8, pin9) in turn.phases() {
            self.session.gpio(&gpio, port, pins[0], pin8)?;
            self.session.gpio(&gpio, port, pins[1], pin9)?;
            let phase = u8::from(pin8) << 1 | u8::from(pin9);
            if !self.run_until_sampled(phase, phase_budget)? {
                return Err(format!("the sub-command scanner did not sample phase {phase:02b}"));
            }
        }
        let start = self.progress();
        if !self.run_until_sampled(RELEASED, pulse.release)? {
            let key = match turn {
                DialTurn::Left => GpioReleaseKey::DialLeft,
                DialTurn::Right => GpioReleaseKey::DialRight,
            };
            self.observe_incomplete_release(ReleaseKey::Gpio(key), None, pulse.release, start);
        }
        self.require_running()
    }

    fn run_until_sampled(&mut self, phase: u8, budget: Hold) -> Result<bool, String> {
        let start = self.progress();
        loop {
            self.require_running()?;
            if self.document.firmware.subcommand_sampled(&self.session)? == phase {
                return Ok(true);
            }
            let Some(left) = self.left(budget, start) else {
                return Ok(false);
            };
            self.run(left.min(PHASE_POLL));
        }
    }

    pub fn key(&mut self, key: RouteKey, pulse: KeyPulse) -> Result<Latch, String> {
        if self.failure.is_some() {
            return Err("Restore the checkpoint before another input after a strict stop".into());
        }
        let (channel, sample) = self.document.firmware.pressed_sample(&self.session, key)?;
        set_adc(&mut self.session, &self.document.adc, channel, sample)?;
        self.hold(pulse.hold);
        let released = self.document.firmware.released_sample;
        set_adc(&mut self.session, &self.document.adc, channel, released)?;
        let start = self.progress();
        let latch = if self.document.firmware.released(&self.session, key)? { Latch::Unlatched { hold_end: start.instructions } } else { Latch::Latched };
        while self.failure.is_none() && !self.document.firmware.released(&self.session, key)? {
            let Some(left) = self.left(pulse.release, start) else {
                let row = KeyRow(self.document.firmware.binding(key)?.row);
                self.observe_incomplete_release(ReleaseKey::Adc(key), Some(row), pulse.release, start);
                break;
            };
            self.run(left.min(RELEASE_POLL));
        }
        Ok(latch)
    }

    /// Holds the ADC key `key` pressed until `release_key`; returns the held sample.
    pub fn press(&mut self, key: RouteKey) -> Result<u16, String> {
        let (channel, sample) = self.document.firmware.pressed_sample(&self.session, key)?;
        set_adc(&mut self.session, &self.document.adc, channel, sample)?;
        Ok(sample)
    }

    pub fn release_key(&mut self, key: RouteKey) -> Result<(), String> {
        let channel = self.document.firmware.binding(key)?.channel;
        let released = self.document.firmware.released_sample;
        set_adc(&mut self.session, &self.document.adc, channel, released)
    }

    pub fn start_pending_press(&mut self, press: Press, pulse: KeyPulse) -> Result<PendingPress, String> {
        self.require_running()?;
        let pad = match press {
            Press::Key(key) => InputPad::Adc(key),
            Press::Play => InputPad::Gpio(self.document.firmware.play(&self.session)?, GpioReleaseKey::Play),
            Press::Fn => InputPad::Gpio(self.document.firmware.fn_key(&self.session)?, GpioReleaseKey::Fn),
            Press::Shutter(stage) => InputPad::Gpio(self.document.firmware.shutter(&self.session, stage)?,
                match stage { ShutterStage::Half => GpioReleaseKey::HalfPress, ShutterStage::Full => GpioReleaseKey::FullPress }),
            Press::Dial(_) => return Err("trace-paused keys do not support dial phases".into()),
        };
        let (hold, until) = match pulse.hold {
            Hold::Instructions(count) => (count, None),
            Hold::BoardTicks(ticks) => (self.hold_bound(ticks), Some(self.session.board.now().checked_add(ticks).ok_or("input tick endpoint overflow")?)),
        };
        let hold_end = self.instructions().checked_add(hold).ok_or("input instruction endpoint overflow")?;
        match pad {
            InputPad::Adc(key) => { self.press(key)?; }
            InputPad::Gpio(key, _) => self.session.gpio(&self.document.gpio.0, key.port, key.pin, key.pressed_high)?,
        }
        Ok(PendingPress { press, pad, hold_end, hold_until: until, release_budget: pulse.release,
            release_start: None, poll_end: None })
    }

    pub fn continue_pending_press(&mut self, pending: &mut PendingPress) -> Result<bool, String> {
        self.require_running()?;
        if pending.release_start.is_none() {
            self.run_until(pending.hold_end.saturating_sub(self.instructions()), pending.hold_until);
            self.require_running()?;
            if self.traces.paused { return Ok(false); }
            match pending.pad {
                InputPad::Adc(key) => self.release_key(key)?,
                InputPad::Gpio(key, _) => self.session.gpio(&self.document.gpio.0, key.port, key.pin, !key.pressed_high)?,
            }
            let start = self.progress();
            pending.release_start = Some(start);
            if self.pending_pad_released(&pending.pad)? {
                return Err(format!("{:?} press was not latched: its key row read released when the hold ended, at instruction {}",
                    pending.press, start.instructions));
            }
        }
        let start = pending.release_start.ok_or("input release phase is absent")?;
        loop {
            if let Some(endpoint) = pending.poll_end {
                self.run(endpoint.saturating_sub(self.instructions()));
                self.require_running()?;
                if self.traces.paused { return Ok(false); }
                pending.poll_end = None;
            }
            if self.pending_pad_released(&pending.pad)? { return Ok(true); }
            let Some(left) = self.left(pending.release_budget, start) else {
                match pending.pad {
                    InputPad::Adc(key) => {
                        let row = KeyRow(self.document.firmware.binding(key)?.row);
                        self.observe_incomplete_release(ReleaseKey::Adc(key), Some(row), pending.release_budget, start);
                    }
                    InputPad::Gpio(key, release) => self.observe_incomplete_release(ReleaseKey::Gpio(release), Some(KeyRow(key.row)), pending.release_budget, start),
                }
                return Ok(true);
            };
            pending.poll_end = Some(self.instructions() + left.min(RELEASE_POLL));
        }
    }

    fn pending_pad_released(&self, pad: &InputPad) -> Result<bool, String> {
        match *pad {
            InputPad::Adc(key) => self.document.firmware.released(&self.session, key),
            InputPad::Gpio(key, _) => {
                let address = self.document.firmware.key_table.base.0
                    + key.row * self.document.firmware.key_table.row_bytes
                    + self.document.firmware.key_table.released_offset;
                Ok(self.read(address, 1)?[0] == 0)
            }
        }
    }

    /// Holds the mode-dial ADC channel at the position's calibrated midpoint.
    pub fn set_mode_dial(&mut self, position: ModeDialPosition) -> Result<ModeDialWindow, String> {
        if self.failure.is_some() {
            return Err("Restore the checkpoint before another input after a strict stop".into());
        }
        let window = self.document.firmware.mode_dial_window(&self.session, position)?;
        let channel = self.document.firmware.mode_dial.channel;
        set_adc(&mut self.session, &self.document.adc, channel, window.midpoint())?;
        Ok(window)
    }

    /// PNG of the first scanout output presenting configured graphics.
    pub fn frame(&self) -> Result<Option<Vec<u8>>, String> {
        let Some((_, _, frame)) = self.observed_frame()? else {
            return Ok(None);
        };
        let rgb = frame.rgb.ok_or("scanout did not return RGB")?;
        let width = u32::try_from(frame.width).map_err(|_| "frame width")?;
        let height = u32::try_from(frame.height).map_err(|_| "frame height")?;
        Ok(Some(fujimod_recording::Frame::rgb(width, height, rgb)?.png()?.to_vec()))
    }

    pub fn capture_frame(&self) -> Result<CapturedFrame, String> {
        let (state, instance, frame) = self.observed_frame()?.ok_or("no display plane to capture")?;
        CapturedFrame::new(self.document.scanout.clone(), instance, InstructionCount::from_board(&self.session)?, state, frame)
    }

    pub fn presents_display_plane(&self) -> Result<bool, String> {
        Ok(self.observed_frame()?.is_some())
    }

    pub fn select_presentation_target(&mut self) -> Result<Option<crate::presentation::FrameToken>, String> {
        self.traces.select_presentation_target()
    }

    pub fn presentation_acknowledgement(&self, token: crate::presentation::FrameToken) -> Result<Option<crate::presentation::Acknowledgement>, String> {
        self.traces.presentation_acknowledgement(token)
    }

    fn observed_frame(&self) -> Result<Option<(serde_json::Value, usize, ScanoutFrame)>, String> {
        let name = &self.document.scanout.0;
        let state = self.session.scanout_state(name)?;
        let instances = state["instances"].as_array().into_iter().flatten();
        let graphics = instances.clone().find(|instance| {
            instance["graphics"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|layer| layer["channels"].as_array().into_iter().flatten())
                .any(|channel| {
                    channel["enabled"] == true
                        && channel["configured"] == true
                        && channel["width"].as_u64().is_some_and(|n| n > 1)
                        && channel["height"].as_u64().is_some_and(|n| n > 1)
                })
        });
        if let Some(metadata) = graphics {
            if let Some(instance) = metadata["instance"].as_u64() {
                let instance = usize::try_from(instance).map_err(|_| "scanout instance")?;
                if let Some(frame) = self.session.scanout(name, instance, true, false)? {
                    return Ok(Some((state, instance, frame)));
                }
            }
        }
        for metadata in instances {
            let instance = metadata["instance"].as_u64().ok_or_else(|| format!("scanout instance missing; native_scanout_state={state}"))?;
            let instance = usize::try_from(instance).map_err(|_| "scanout instance")?;
            if let Some(frame) = self.session.scanout(name, instance, true, false)? {
                return Ok(Some((state, instance, frame)));
            }
        }
        Ok(None)
    }

    pub fn read(&self, address: u64, count: usize) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; count];
        self.session.board.read_physical(address, &mut bytes)?;
        Ok(bytes)
    }

    pub fn word(&self, address: u64) -> Result<u32, String> {
        let bytes = self.read(address, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn card_contacts(&self) -> Result<Contacts, String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.inspect_device::<SdHost, _>(node, |host| Ok(host.contacts()))
    }

    /// Inserts `card` into the unexecuted SD host and requests card detect low; the GPIO
    /// applies the request once the board runs.
    pub fn insert_card(&mut self, card: RetainedCard) -> Result<(), String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.edit_device::<SdHost, _>(node, |host| host.insert(card))?;
        let Contacts { gpio, detect, .. } = self.card_contacts()?;
        self.session.gpio(&gpio.0, detect.port, detect.pin, false)
    }

    pub fn card_present(&self) -> Result<bool, String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.inspect_device::<SdHost, _>(node, |host| host.present())
    }

    pub fn inject_read_faults(&mut self, faults: Vec<ReadFault>) -> Result<(), String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.device_input::<SdHost, _>(node, |host, _| { host.inject(faults); Ok(()) })
    }

    /// Raises card detect once an injected fault has pulled the card.
    pub fn follow_pulled_card(&mut self) -> Result<(), String> {
        let node = self.session.node(&self.document.sd.0)?;
        if self.session.board.inspect_device::<SdHost, _>(node, |host| Ok(host.pulled() && host.present()?))? {
            let Contacts { gpio, detect, .. } = self.card_contacts()?;
            self.session.gpio(&gpio.0, detect.port, detect.pin, true)?;
        }
        Ok(())
    }

    pub fn pull_card(&mut self, pull: CardPull) -> Result<(), String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.device_input::<SdHost, _>(node, |host, _| host.pull(pull))
    }

    /// Whether a declared pull has not happened yet.
    pub fn card_pull_pending(&self) -> Result<bool, String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.inspect_device::<SdHost, _>(node, |host| Ok(host.pull_pending()))
    }

    /// Puts a pulled card back and lowers card detect.
    pub fn return_card(&mut self) -> Result<(), String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.device_input::<SdHost, _>(node, |host, _| host.push_back())?;
        let Contacts { gpio, detect, .. } = self.card_contacts()?;
        self.session.gpio(&gpio.0, detect.port, detect.pin, false)
    }

    /// Drives the SD host's write-protect pad.
    pub fn protect_card(&mut self, protected: bool) -> Result<(), String> {
        let Contacts { gpio, protect, .. } = self.card_contacts()?;
        self.session.gpio(&gpio.0, protect.port, protect.pin, protected)
    }

    /// The SD host's diagnostic state: presence, card state, counters and recent commands.
    pub fn card_state(&self) -> Result<serde_json::Value, String> {
        self.session.board.device_save(self.session.node(&self.document.sd.0)?)
    }

    pub fn read_media(&self, first: SectorAddress, count: SectorCount) -> Result<MediaRead, String> {
        let node = self.session.node(&self.document.sd.0)?;
        self.session.board.inspect_device::<SdHost, _>(node, |host| host.read_sectors(first, count))
    }

    pub fn read_nand(&self, first: crate::nand_read::RowAddress, count: crate::nand_read::RowCount) -> Result<crate::nand_read::NandRead, String> {
        use fujimod_emulator_devices::capability::NandStore;
        self.session.board.inspect_capability::<dyn NandStore, _>(
            self.session.node(&self.document.nand.0)?,
            |controller| crate::nand_read::read(controller.medium(), first, count),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::run::ValidatedUpdate;

    const RUN: &[u8] = include_bytes!("../data/xm1-150.json");
    const ROM_BYTES: usize = 16384;
    const SPIN: u32 = 0xeaff_fffe;

    fn machine() -> Machine {
        machine_with_code(&[SPIN])
    }

    pub(crate) fn machine_with_code(code: &[u32]) -> Machine {
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let document = RunDocument::parse(RUN).unwrap();
        let mut rom = vec![0u8; ROM_BYTES];
        for (bytes, instruction) in rom.chunks_exact_mut(4).zip(code) {
            bytes.copy_from_slice(&instruction.to_le_bytes());
        }
        let update = ValidatedUpdate(vec![0xff; document.update_flash_offset + 2048]);
        let mut session = crate::run::open(&document, &update, &rom).unwrap();
        session.board.set_execution_policy(document.execution_policy.into()).unwrap();
        Machine::new(document, session).unwrap()
    }

    const NOP: u32 = 0xe1a0_0000;

    fn power_status(machine: &Machine) -> u8 {
        use crate::guest::POWER_SWITCH;
        use fujimod_emulator_devices::capability::SerialStatus;
        let node = machine.session.node(POWER_SWITCH.node).unwrap();
        machine.session.board.inspect_capability::<dyn SerialStatus, _>(node,
            |serial| serial.status_value(POWER_SWITCH.route, POWER_SWITCH.register)).unwrap()
    }

    fn code_at(machine: &Machine, address: u32, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        machine.session.board.write_physical(u64::from(address), &bytes).unwrap();
    }

    #[test]
    fn power_off_sets_only_the_mcu_off_bit() {
        let mut machine = machine();
        let before = power_status(&machine);
        assert_eq!(before & 1, 0);
        machine.switch_power_off().unwrap();
        assert_eq!(power_status(&machine), before | 1);
    }

    #[test]
    fn the_power_off_terminal_requires_core_zero_at_its_self_branch() {
        use fujimod_emulator_cpu::Register;
        let machine = machine();
        assert!(!machine.at_power_off_terminal().unwrap());
        code_at(&machine, 0x00ec5818, &[SPIN]);
        machine.session.board.write_register(0, Register::Pc, 0x00ec5818).unwrap();
        assert!(machine.at_power_off_terminal().unwrap());
        code_at(&machine, 0x00ec5818, &[NOP]);
        assert!(!machine.at_power_off_terminal().unwrap());
    }

    #[test]
    fn render_provenance_refuses_unrelated_code_at_source_address() {
        use fujimod_emulator_cpu::Register;
        let mut machine = machine();
        machine.begin_render_provenance(None).unwrap();
        machine.session.board.write_physical(0x6dcc44, &SPIN.to_le_bytes()).unwrap();
        machine.session.board.write_register(0, Register::Pc, 0x6dcc44).unwrap();
        assert_eq!(machine.run(100), RunOutcome::Failed);
        assert_eq!(render_batch(&mut machine)["coverage"], "refused");
    }

    fn render_event(machine: &mut Machine, site: u32, base: u32, object: u32) {
        use fujimod_emulator_cpu::{Register, arm};
        let branch = 0xea00_0000 | ((0u32.wrapping_sub(site + 12) >> 2) & 0x00ff_ffff);
        let source: u32 = match site {
            0x6dcc44 | 0x6dce5c | 0x6dcf20 => 0xe2505000,
            0x117d804 | 0x117d760 => 0xe5840004,
            0x89cdc4 => 0xe92d4008,
            _ => panic!("unknown fixture site"),
        };
        machine.session.board.write_physical(u64::from(site), &source.to_le_bytes()).unwrap();
        machine.session.board.write_physical(u64::from(site + 4), &branch.to_le_bytes()).unwrap();
        for (register, value) in [(Register::Pc, site), (Register::Arm32(arm::Register::R(0)), base),
            (Register::Arm32(arm::Register::R(4)), object), (Register::Arm32(arm::Register::R(13)), 0x00a00000)] {
            machine.session.board.write_register(0, register, u64::from(value)).unwrap();
        }
        assert_eq!(machine.run(100), RunOutcome::Completed);
    }

    fn render_batch(machine: &mut Machine) -> serde_json::Value {
        serde_json::to_value(machine.render_provenance.as_mut().unwrap().drain(&machine.session).unwrap()).unwrap()
    }

    #[test]
    fn render_provenance_covers_idle_gaps_and_preserves_free_reuse_identity() {
        let mut machine = machine();
        machine.begin_render_provenance(None).unwrap();
        render_event(&mut machine, 0x6dcc44, 0x01000000, 0);
        render_event(&mut machine, 0x117d804, 0x01000000, 0x02000000);
        let first = render_batch(&mut machine);
        assert_eq!(first["sequence_start"], 0);
        assert_eq!(first["sequence_end"], 2);
        assert_eq!(first["events"][0]["ordinal"], 1);
        assert_eq!(machine.run(100), RunOutcome::Completed);
        render_event(&mut machine, 0x89cdc4, 0x01000000, 0);
        render_event(&mut machine, 0x6dcc44, 0x01000000, 0);
        let second = render_batch(&mut machine);
        assert_eq!(second["start"], first["end"]);
        assert_eq!(second["sequence_start"], 2);
        assert_eq!(second["sequence_end"], 4);
        assert_eq!(second["coverage"], "continuous");
        assert_eq!(second["events"][0]["kind"], "free");
        assert_eq!(second["events"][1]["ordinal"], 2);
        assert_eq!(second["events"][1]["allocation_base"], "0x01000000");
        let empty = render_batch(&mut machine);
        assert_eq!(empty["sequence_start"], 4);
        assert_eq!(empty["sequence_end"], 4);
        assert_eq!(empty["events"], serde_json::json!([]));
    }

    #[test]
    fn render_trace_hits_carry_the_exact_provenance_boundary() {
        let mut machine = machine();
        machine.begin_render_provenance(None).unwrap();
        machine.traces.arm(&machine.session, [(0x117d804, "bind".into())].into()).unwrap();
        render_event(&mut machine, 0x6dcc44, 0x01000000, 0);
        render_event(&mut machine, 0x117d804, 0x01000000, 0x02000000);
        let batch = render_batch(&mut machine);
        let hit = serde_json::to_value(&machine.traces.hits[0]).unwrap();
        assert_eq!(hit["render_object_provenance_sequence"], 2);
        assert_eq!(hit["instructions"], batch["events"][1]["instructions"]);
    }

    fn presentation_event(machine: &mut Machine, site: crate::presentation::Site, result: u32) -> RunOutcome {
        use fujimod_emulator_cpu::{Register, arm};
        let pc = site.address();
        let branch = 0xea00_0000 | ((0u32.wrapping_sub(pc + 12) >> 2) & 0x00ff_ffff);
        machine.session.board.write_physical(u64::from(pc), &site.word().to_le_bytes()).unwrap();
        machine.session.board.write_physical(u64::from(pc + 4), &branch.to_le_bytes()).unwrap();
        let fp = if site == crate::presentation::Site::Enter { 0x12345678 } else { 0x009ffffc };
        for (register, value) in [
            (Register::Pc, pc), (Register::Arm32(arm::Register::R(13)), 0x00a00000),
            (Register::Arm32(arm::Register::R(11)), fp),
            (Register::Arm32(arm::Register::R(0)), result), (Register::Arm32(arm::Register::R(4)), result),
        ] {
            machine.session.board.write_register(0, register, u64::from(value)).unwrap();
        }
        machine.run(100)
    }

    #[test]
    fn presentation_completion_preserves_overlapping_user_capture_across_a_page_retry() {
        use crate::presentation::Site;
        use crate::trace::{CaptureCursor, CaptureScope};
        let mut machine = machine();
        machine.begin_render_provenance(None).unwrap();
        machine.traces.arm(&machine.session, Site::ALL.map(|site| (site.address(), format!("user-{:x}", site.address()))).into()).unwrap();
        machine.begin_capture_observation(CaptureScope::Capture).unwrap();
        for _ in 0..64 {
            for site in Site::ALL {
                assert_eq!(presentation_event(&mut machine, site, 0), RunOutcome::Completed);
            }
        }
        assert_eq!(presentation_event(&mut machine, Site::Enter, 0), RunOutcome::DrainRequired);
        let target = machine.select_presentation_target().unwrap().unwrap();
        assert!(machine.presentation_acknowledgement(target).unwrap().is_none());
        let page = serde_json::to_value(machine.traces.capture_observation_page(CaptureCursor::new(0)).unwrap()).unwrap();
        let mut hits = page["hits"].as_array().unwrap().clone();
        let mut cursor = page["next"].as_u64().unwrap();
        machine.traces.acknowledge_capture_observation(CaptureCursor::new(cursor)).unwrap();
        assert_eq!(machine.run(100), RunOutcome::Completed);
        for site in [Site::AfterWait, Site::Finish] {
            assert_eq!(presentation_event(&mut machine, site, 0), RunOutcome::Completed);
        }
        loop {
            let page = serde_json::to_value(machine.traces.capture_observation_page(CaptureCursor::new(cursor)).unwrap()).unwrap();
            let entries = page["hits"].as_array().unwrap();
            if entries.is_empty() { break; }
            hits.extend(entries.iter().cloned());
            cursor = page["next"].as_u64().unwrap();
            machine.traces.acknowledge_capture_observation(CaptureCursor::new(cursor)).unwrap();
        }
        assert_eq!(hits.len(), 195);
        for frame in hits.chunks_exact(3) {
            assert_eq!(frame.iter().map(|hit| hit["site"].as_str().unwrap()).collect::<Vec<_>>(),
                ["user-6d7920", "user-6d7da4", "user-6d7df4"]);
        }
        let proof = serde_json::to_value(machine.presentation_acknowledgement(target).unwrap().unwrap()).unwrap();
        assert_eq!(proof["selected_frame"], 65);
        assert_eq!(proof["completed_frame"], 65);
        machine.disarm().unwrap();
        machine.rearm().unwrap();
        assert!(machine.select_presentation_target().unwrap().is_none());
    }

    /// An A32 `b 0x0` placed at `pc`.
    fn branch_to_zero(pc: u32) -> u32 { 0xea00_0000 | ((0u32.wrapping_sub(pc + 8) >> 2) & 0x00ff_ffff) }

    /// Runs `word` at `pc` with sp 0x00a00000, r11 `fp` and r0 = r4 = `result`, then `b 0x0`.
    fn instruction_event(machine: &mut Machine, pc: u32, word: u32, fp: u32, result: u32) -> RunOutcome {
        use fujimod_emulator_cpu::{Register, arm};
        machine.session.board.write_physical(u64::from(pc), &word.to_le_bytes()).unwrap();
        machine.session.board.write_physical(u64::from(pc + 4), &branch_to_zero(pc + 4).to_le_bytes()).unwrap();
        for (register, value) in [
            (Register::Pc, pc), (Register::Arm32(arm::Register::R(13)), 0x00a00000),
            (Register::Arm32(arm::Register::R(11)), fp),
            (Register::Arm32(arm::Register::R(0)), result), (Register::Arm32(arm::Register::R(4)), result),
        ] {
            machine.session.board.write_register(0, register, u64::from(value)).unwrap();
        }
        machine.run(100)
    }

    const ENTER: u32 = 0x006d_7920;
    const OWNED_WAIT: u32 = 0x006d_8000;
    const OWNED_FINISH: u32 = 0x006d_8100;
    const MOV_R4_R0: u32 = 0xe1a0_4000;
    const MOV_R0_R4: u32 = 0xe1a0_0004;

    fn owned_sites() -> crate::presentation::OwnedSites {
        serde_json::from_value(serde_json::json!({
            "published_enter": format!("{:#010x}", branch_to_zero(ENTER)),
            "after_wait": {"pc": format!("{OWNED_WAIT:#010x}"), "word": "0xe1a04000"},
            "finish": {"pc": format!("{OWNED_FINISH:#010x}"), "word": "0xe1a00004"},
            "hand_off_return": {"pc": "0x006d8200", "word": "0xe8bd8010"},
            "front_store": {"pc": "0x006d8300", "word": "0xe5c32160"},
        })).unwrap()
    }

    #[test]
    fn configured_owned_sites_acknowledge_an_owned_frame_and_a_stock_fallback_frame() {
        let mut machine = machine();
        machine.begin_render_provenance(Some(owned_sites())).unwrap();
        assert_eq!(instruction_event(&mut machine, ENTER, branch_to_zero(ENTER), 0, 0), RunOutcome::Completed);
        let owned = machine.select_presentation_target().unwrap().unwrap();
        assert_eq!(instruction_event(&mut machine, OWNED_WAIT, MOV_R4_R0, 0x009ffffc, 0), RunOutcome::Completed);
        assert!(machine.presentation_acknowledgement(owned).unwrap().is_none());
        assert_eq!(instruction_event(&mut machine, OWNED_FINISH, MOV_R0_R4, 0x009ffffc, 0), RunOutcome::Completed);
        assert!(machine.presentation_acknowledgement(owned).unwrap().is_some());
        assert_eq!(instruction_event(&mut machine, ENTER, 0xe92d_49f0, 0, 0), RunOutcome::Completed);
        let fallback = machine.select_presentation_target().unwrap().unwrap();
        assert_ne!(fallback, owned);
        assert_eq!(instruction_event(&mut machine, 0x006d_7da4, 0xe284_4f46, 0x009ffffc, 0), RunOutcome::Completed);
        assert_eq!(instruction_event(&mut machine, 0x006d_7df4, MOV_R0_R4, 0x009ffffc, 0), RunOutcome::Completed);
        assert!(machine.presentation_acknowledgement(fallback).unwrap().is_some());
    }

    #[test]
    fn a_failed_owned_wait_refuses_the_owned_frame() {
        let mut machine = machine();
        machine.begin_render_provenance(Some(owned_sites())).unwrap();
        assert_eq!(instruction_event(&mut machine, ENTER, branch_to_zero(ENTER), 0, 0), RunOutcome::Completed);
        let owned = machine.select_presentation_target().unwrap().unwrap();
        assert_eq!(instruction_event(&mut machine, OWNED_WAIT, MOV_R4_R0, 0x009ffffc, (-50i32) as u32), RunOutcome::Completed);
        assert_eq!(instruction_event(&mut machine, OWNED_FINISH, MOV_R0_R4, 0x009ffffc, 0), RunOutcome::Completed);
        assert!(machine.presentation_acknowledgement(owned).is_err());
    }

    #[test]
    fn the_published_entry_without_configuration_and_a_wrong_owned_word_stop_the_machine() {
        for (sites, pc, word) in [(None, ENTER, branch_to_zero(ENTER)), (Some(owned_sites()), OWNED_WAIT, 0xe284_4f46)] {
            let mut machine = machine();
            machine.begin_render_provenance(sites).unwrap();
            let first = instruction_event(&mut machine, pc, word, 0x009ffffc, 0);
            let outcome = if first == RunOutcome::Failed { first } else { machine.run(1) };
            assert_eq!(outcome, RunOutcome::Failed);
        }
    }

    fn write_row(machine: &Machine, row: u64, record: &[u8; 28]) {
        let table = &machine.document.firmware.key_table;
        machine.session.board.write_physical(table.base.0 + row * table.row_bytes, record).unwrap();
    }

    fn play_record(released_byte: u8) -> [u8; 28] {
        let mut record = [0u8; 28];
        record[0..4].copy_from_slice(&11u32.to_le_bytes());
        record[9] = 2;
        record[12..16].copy_from_slice(&(2u32 << 16 | 9).to_le_bytes());
        record[21] = released_byte;
        record
    }

    fn full_press_record(released_byte: u8) -> [u8; 28] {
        let mut record = [0u8; 28];
        record[0..4].copy_from_slice(&8u32.to_le_bytes());
        record[9] = 4;
        record[12..16].copy_from_slice(&3u32.to_le_bytes());
        record[16..18].copy_from_slice(&1u16.to_le_bytes());
        record[18..20].copy_from_slice(&33u16.to_le_bytes());
        record[21] = released_byte;
        record
    }

    fn fn_record(released_byte: u8) -> [u8; 28] {
        let mut record = [0u8; 28];
        record[0..4].copy_from_slice(&0x28u32.to_le_bytes());
        record[9] = 2;
        record[12..16].copy_from_slice(&11u32.to_le_bytes());
        record[16] = 1;
        record[20] = 2;
        record[21] = released_byte;
        record
    }

    #[test]
    fn fn_drives_gpio0_11_low_during_hold_and_high_on_release() {
        let mut machine = machine_with_code(&[
            0xe59f_000c, 0xe59f_200c, 0xe590_1000, 0xe582_1000, 0xeaff_fffc,
            0xfff8_9014, 0x00a0_0000,
        ]);
        write_row(&machine, 13, &fn_record(0));
        let mut word = [0u8; 4];
        machine.run(100);
        machine.require_running().unwrap();
        machine.session.board.read_physical(0x00a0_0000, &mut word).unwrap();
        assert_ne!(u32::from_le_bytes(word) & (1 << 11), 0);
        let start = machine.session.board.now();
        let latch = machine.press_once(Press::Fn, KeyPulse { hold: Hold::BoardTicks(10_000), release: Hold::Instructions(0) }).unwrap();
        assert!((10_000..10_100).contains(&(machine.session.board.now() - start)));
        machine.session.board.read_physical(0x00a0_0000, &mut word).unwrap();
        assert_eq!(u32::from_le_bytes(word) & (1 << 11), 0);
        machine.run(100);
        machine.require_running().unwrap();
        machine.session.board.read_physical(0x00a0_0000, &mut word).unwrap();
        assert_ne!(u32::from_le_bytes(word) & (1 << 11), 0);
        assert!(matches!(latch, Latch::Unlatched { .. }));
    }

    #[test]
    fn a_gpio_press_returns_with_its_release_on_the_input_status_word() {
        let mut machine = machine_with_code(&[0xeaff_fffe]);
        write_row(&machine, 13, &fn_record(0));
        let key = machine.document.firmware.fn_key(&machine.session).unwrap();
        let gpio = machine.document.gpio.0.clone();
        let latch = machine.press_once(Press::Fn, KeyPulse::ticks(10_000, 10_000)).unwrap();
        assert!(matches!(latch, Latch::Unlatched { .. }));
        assert_eq!(machine.session.gpio_level(&gpio, key.port, key.pin).unwrap(), !key.pressed_high);
        let release = machine.last_pad_release.unwrap();
        assert!(release.pressed_at_request);
        assert_eq!((release.applied_tick, release.applied_instructions), (release.requested_tick, release.requested_instructions));
        assert_eq!(release.applied_instructions, machine.instructions());
    }

    #[test]
    fn fn_requires_a_latched_row_and_observes_incomplete_release() {
        let mut machine = machine();
        write_row(&machine, 13, &fn_record(0));
        assert!(machine.press_latched(Press::Fn, KeyPulse::instructions(0, 3)).is_err());
        write_row(&machine, 13, &fn_record(1));
        machine.press_latched(Press::Fn, KeyPulse::instructions(0, 3)).unwrap();
        let observed = serde_json::to_value(&machine.key_release_observations).unwrap();
        assert_eq!(observed[0]["key"], "fn");
        assert_eq!(observed[0]["row"], 13);
        assert_eq!(observed[0]["cap"], 3);
    }

    #[test]
    fn full_press_reports_its_row_and_bounded_release_cap() {
        let mut machine = machine();
        let row = machine.document.firmware.shutter.full.row.get();
        write_row(&machine, row, &full_press_record(1));
        machine.shutter(ShutterStage::Full, KeyPulse::instructions(0, 3)).unwrap();
        let observed = serde_json::to_value(&machine.key_release_observations).unwrap();
        assert_eq!(observed.as_array().unwrap().len(), 1);
        assert_eq!(observed[0]["key"].as_str(), Some("full-press"));
        assert_eq!(observed[0]["row"], row);
        assert_eq!(observed[0]["cap"], 3u64);
        assert_eq!(observed[0]["instructions_used"], 3u64);
        assert_eq!(observed[0]["cap_unit"], "instructions");
    }

    #[test]
    fn a_row_outside_its_declared_binding_is_refused() {
        let mut machine = machine();
        let row = machine.document.firmware.play.row.get();
        let mut record = play_record(0);
        record[9] = 3;
        write_row(&machine, row, &record);
        assert!(machine.play(KeyPulse::instructions(0, 0)).is_err());
    }

    /// Registers the scanner and loads disjoint calibrated intervals, each row reading
    /// `released_byte` at `+0x15`.
    fn adc_keys(machine: &Machine, released_byte: u8) {
        const CALIBRATION: u64 = 0x00a0_0000;
        let firmware = &machine.document.firmware;
        let board = &machine.session.board;
        board.write_physical(firmware.scanner_registered.0, &1u32.to_le_bytes()).unwrap();
        board.write_physical(firmware.calibration_pointer.0, &(CALIBRATION as u32).to_le_bytes()).unwrap();
        for (index, binding) in firmware.keys.iter().enumerate() {
            let low = 100 * index as u16 + 10;
            board.write_physical(CALIBRATION + u64::from(binding.low_tag), &low.to_le_bytes()).unwrap();
            board.write_physical(CALIBRATION + u64::from(binding.high_tag), &(low + 50).to_le_bytes()).unwrap();
            let mut record = [0u8; 28];
            record[0..4].copy_from_slice(&binding.code.to_le_bytes());
            record[9] = 1;
            record[12..16].copy_from_slice(&(binding.channel as u32).to_le_bytes());
            record[16..18].copy_from_slice(&binding.low_tag.to_le_bytes());
            record[18..20].copy_from_slice(&binding.high_tag.to_le_bytes());
            record[21] = released_byte;
            write_row(machine, binding.row, &record);
        }
    }

    #[test]
    fn a_press_whose_row_never_latches_fails_at_that_press() {
        let mut machine = machine();
        adc_keys(&machine, 0);
        assert!(machine.press_latched(Press::Key(RouteKey::Ok), KeyPulse::instructions(0, 3)).is_err());
    }

    #[test]
    fn a_press_whose_row_latches_passes() {
        let mut machine = machine();
        adc_keys(&machine, 1);
        machine.press_latched(Press::Key(RouteKey::Ok), KeyPulse::instructions(0, 3)).unwrap();
    }

    #[test]
    fn a_gpio_press_whose_row_never_latches_fails_at_that_press() {
        let mut machine = machine();
        let row = machine.document.firmware.shutter.full.row.get();
        write_row(&machine, row, &full_press_record(0));
        assert!(machine.press_latched(Press::Shutter(ShutterStage::Full), KeyPulse::instructions(0, 3)).is_err());
    }

    #[test]
    fn a_board_tick_hold_holds_for_that_guest_time() {
        let mut machine = machine();
        let row = machine.document.firmware.shutter.full.row.get();
        write_row(&machine, row, &full_press_record(0));
        let ticks = machine.session.board.now();
        machine.press_once(Press::Shutter(ShutterStage::Full), KeyPulse { hold: Hold::BoardTicks(10_000), release: Hold::Instructions(1) }).unwrap();
        let held = machine.session.board.now() - ticks;
        assert!((10_000..10_100).contains(&held), "held {held} ticks");
    }

    #[test]
    fn a_board_tick_release_cap_ends_the_release_wait_on_board_time() {
        let mut machine = machine();
        let row = machine.document.firmware.shutter.full.row.get();
        write_row(&machine, row, &full_press_record(1));
        machine.shutter(ShutterStage::Full, KeyPulse::ticks(0, 10_000)).unwrap();
        let observed = serde_json::to_value(&machine.key_release_observations).unwrap();
        assert_eq!((observed[0]["cap"].as_u64(), observed[0]["cap_unit"].as_str()), (Some(10_000), Some("board-ticks")));
        let used = observed[0]["ticks_used"].as_u64().unwrap();
        assert!((10_000..10_100).contains(&used), "waited {used} ticks");
    }

    #[test]
    fn a_tick_bound_runs_out_on_board_time_alone() {
        let activation = Hold::BoardTicks(120_000_000);
        let loaded = Spent { instructions: 140_000_000, ticks: 29_860_000 };
        assert_eq!(remaining(activation, loaded, (24, 1)), Some((120_000_000 - 29_860_000) * 24));
        assert_eq!(remaining(Hold::Instructions(140_000_000), loaded, (24, 1)), None);
        assert_eq!(remaining(activation, Spent { instructions: 0, ticks: 119_999_999 }, (5, 2)), Some(3));
        assert_eq!(remaining(activation, Spent { instructions: 0, ticks: 120_000_000 }, (24, 1)), None);
        assert_eq!(remaining(activation, Spent { instructions: 0, ticks: 120_000_001 }, (24, 1)), None);
    }

    #[test]
    fn a_tick_bound_counts_board_time_from_its_start() {
        let mut machine = machine();
        let start = machine.progress();
        assert_eq!(machine.run(240_000), RunOutcome::Completed);
        let spent = machine.session.board.now() - start.ticks;
        assert_eq!(machine.left(Hold::BoardTicks(spent + 100), start), Some(machine.hold_bound(100)));
        assert_eq!(machine.left(Hold::BoardTicks(spent), start), None);
        assert_eq!(machine.left(Hold::Instructions(240_001), start), Some(1));
    }

    #[test]
    fn trace_hits_carry_the_board_tick_of_their_entry() {
        let mut machine = machine();
        const SITE: u32 = 0x0010_0000;
        machine.traces.arm(&machine.session, [(SITE, "site".into())].into()).unwrap();
        assert_eq!(instruction_event(&mut machine, SITE, NOP, 0, 0), RunOutcome::Completed);
        assert_eq!(machine.run(240_000), RunOutcome::Completed);
        assert_eq!(instruction_event(&mut machine, SITE, NOP, 0, 0), RunOutcome::Completed);
        let hits = serde_json::to_value(&machine.traces.hits).unwrap();
        let tick = |index: usize| hits[index]["tick"].as_u64().unwrap();
        assert!(machine.hold_bound(tick(1) - tick(0)) >= 240_000, "hits {} and {} ticks", tick(0), tick(1));
        assert!(tick(1) <= machine.session.board.now());
    }
}
