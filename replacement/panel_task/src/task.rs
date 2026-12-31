#![forbid(unsafe_code)]

use display_scanout::{
    panel::PanelCommand,
    panel_actor::{select_target, PanelMode, SourceClass},
    panel_device::{
        self, execute, initialize_registers, program_level, reset_pin, segments, ActiveTarget, CalibrationKey, ChannelValue, DelayTicks, DeviceRuntime, DeviceState, FeatureValue, FormatCode, OverrideValue,
        PanelLevel, PanelRegister, PhaseCode, ProgrammingOutcome, SequenceStep, TimerToken,
    },
};

use crate::{
    block::{Activity, Block, Node},
    stock::{self, Refused},
};

/// The operation of a request for Task 34.
pub mod operation {
    pub const COMMAND: u16 = 0x3200;
    pub const REFRESH: u16 = 0x3201;
}

/// The task's event flags.
pub mod event {
    pub const COMPLETED: u32 = 1;
    pub const CONTINUE: u32 = 2;
    pub const STEP: u32 = 4;
    pub const ALL: u32 = COMPLETED | CONTINUE | STEP;
}

/// The states in which the panel's timing belongs to Task 34; in `LIT` the light is on.
const DARK: u32 = 2;
const LIT: u32 = 3;
const LAST_TARGET: u32 = 11;
/// Configuration byte: the registers are written again every `REFRESH_TICKS`.
const REFRESHES: u32 = 0xfb2;

pub fn start(block: &Block, error: Option<crate::block::Action>) {
    block.length.set(8);
    block.payload.set(stock::address(&block.command));
    for word in [
        &block.events, &block.target, &block.source, &block.alternate, &block.format, &block.first_flag, &block.destination, &block.token, &block.transition, &block.parameters[0],
        &block.parameters[1], &block.timer, &block.alternate_polarity,
    ] {
        word.set(0);
    }
    block.activity.set(Activity::IDLE);
    block.timing.set(LAST_TARGET);
    for word in [&block.enabled, &block.second_flag, &block.refreshes] { word.set(1); }
    for channel in &block.channels { channel.set(5); }
    block.level.set(0);
    block.error.set(error);
    let _ = stock::post(operation::COMMAND, &[0, 0]);
}

/// Waits for one message or event and does what it asks.
pub fn turn(block: &Block) {
    let received = if block.activity.get() == Activity::IDLE { stock::receive(block) } else { stock::wait(event::ALL, &block.events) };
    if received.is_err() { report(block); }
    if react(block).is_err() { report(block); }
}

fn react(block: &Block) -> Result<(), Refused> {
    if block.activity.get() == Activity::IDLE {
        match block.operation.get() {
            operation::COMMAND => begin(block),
            operation::REFRESH if block.refreshes.get() != 0 => refresh(block),
            operation::REFRESH => (),
            _ => return Err(Refused),
        }
    } else {
        let events = block.events.get();
        if events & event::COMPLETED != 0 { finish(block) }
        else if events & event::CONTINUE != 0 { run_from(block, block.index.get()) }
        else if events & event::STEP != 0 { step(block) }
        else { return Err(Refused) }
    }
    Ok(())
}

fn report(block: &Block) { if let Some(error) = block.error.get() { error(); } }

fn begin(block: &Block) {
    let mode = if block.alternate.get() == 0 { PanelMode::Normal } else { PanelMode::Alternate };
    let target = PanelCommand::parse(block.command.get()).map_or(1, |command| select_target(mode, block.enabled.get() == 1, SourceClass::parse(block.source.get()), command).code());
    block.index.set(0);
    let Ok(segments) = segments(block.target.get(), target) else {
        report(block);
        return finish(block);
    };
    let mut count = 0;
    for segment in &segments {
        for step in *segment {
            let Some(node) = block.steps.get(count) else { break };
            node.ticks.set(step.identifier);
            node.action.set(step.callback.map(stock::action));
            node.next.set(if step.linked { stock::address(node) + size_of::<Node>() as u32 } else { 0 });
            count += 1;
        }
    }
    if count == 0 {
        block.count.set(0);
        block.target.set(target);
        if let Some(completion) = block.completion.get() { completion(); }
        return;
    }
    if let Some(node) = block.steps.get(count) {
        node.ticks.set(0);
        node.action.set(Some(stock::ARRIVAL));
        node.next.set(0);
    }
    block.count.set(count as u32 + 1);
    block.destination.set(target);
    run_from(block, 0);
    block.activity.set(Activity::BUSY);
}

/// Hands the steps from `first` to the operation service, up to the next one that waits for the task.
fn run_from(block: &Block, first: u32) {
    if first >= block.count.get() { return finish(block); }
    let Some(node) = block.steps.get(first as usize) else { return finish(block) };
    let mut next = first + 1;
    while next < block.count.get() && block.steps.get(next as usize - 1).is_some_and(|node| node.next.get() != 0) { next += 1; }
    block.index.set(next);
    stock::submit(node, &block.token);
}

/// Does the step the last run ended before, then goes on.
fn step(block: &Block) {
    let index = block.index.get();
    if index >= block.count.get() { return finish(block); }
    match block.steps.get(index as usize).and_then(|node| node.action.get()) {
        Some(action) => {
            action();
            run_from(block, index + 1);
        }
        None => run_from(block, index),
    }
}

fn finish(block: &Block) {
    if let Some(completion) = block.completion.get() {
        completion();
        block.completion.set(None);
    }
    block.activity.set(Activity::IDLE);
}

/// The last step of a list.
pub fn arrive(block: &Block) {
    block.target.set(block.destination.get());
    block.token.set(0);
    block.events.set(0);
    block.operation.set(0);
    signal(block, event::COMPLETED);
}

pub fn signal(block: &Block, event: u32) { if stock::set_flags(event).is_err() { report(block); } }

/// Asks the task for a refresh; the timer calls it.
pub fn ask_refresh(block: &Block) { if stock::post(operation::REFRESH, &[]).is_err() { report(block); } }

/// Writes the registers again, for the service that shows and changes them.
pub fn reset(block: &Block) { initialize_registers(&mut Device(block)); }

fn refresh(block: &Block) {
    stock::set_priority(7);
    if block.alternate.get() != 1 && stock::configuration(REFRESHES) != 0 && block.target.get() == LIT { reset_pin(&mut Device(block)); }
    stock::set_priority(6);
}

/// One step of a list. A format that has no level (13) leaves the light as it is; stock stops there for good.
pub fn perform(block: &Block, step: SequenceStep) {
    let mut device = Device(block);
    if execute(&mut state(block), step, &mut device) == ProgrammingOutcome::Held { device.panel_control_write(LIGHT_ON); }
}

const LIGHT_ON: u32 = 0x8000_8000;

fn state(block: &Block) -> DeviceState {
    DeviceState {
        timing: panel_device::SourceClass::from_stock(block.timing.get()),
        source: panel_device::SourceClass::from_stock(block.source.get()),
        format: FormatCode(block.format.get()),
        first_flag: FeatureValue(block.first_flag.get()),
        second_flag: FeatureValue(block.second_flag.get()),
        channel_first: ChannelValue(block.channels[0].get()),
        channel_second: ChannelValue(block.channels[1].get()),
        transition_enabled: FeatureValue(block.transition.get()),
        parameter_second: PhaseCode(block.parameters[0].get()),
        parameter_third: OverrideValue(block.parameters[1].get()),
        timer: TimerToken(block.timer.get()),
        programmed_level: PanelLevel(block.level.get()),
        alternate_serial_value: block.alternate_polarity.get() != 0,
    }
}

/// Sets the light to the level the settings give, when it is on.
fn relight(block: &Block) { if block.target.get() == LIT { let _ = program_level(&mut state(block), &mut Device(block)); } }

fn known_target(block: &Block) -> Result<bool, Refused> {
    let target = block.target.get();
    if target > LAST_TARGET { return Err(Refused); }
    Ok(target == DARK || target == LIT)
}

fn at_most(value: u32, limit: u32) -> Result<(), Refused> { if value > limit { Err(Refused) } else { Ok(()) } }

pub fn request(command: u32, completion: u32) -> Result<(), Refused> {
    at_most(command, 6)?;
    stock::post(operation::COMMAND, &[command, completion]).map_err(|_| Refused)
}

pub fn set_source(block: &Block, source: u32) -> Result<(), Refused> {
    at_most(source, 9)?;
    known_target(block)?;
    block.source.set(source);
    Ok(())
}

/// Channel 0 is the brightness.
pub fn set_channel(block: &Block, channel: u32, value: u32) -> Result<(), Refused> {
    at_most(channel, 1)?;
    at_most(value, 10)?;
    let cell = &block.channels[channel as usize];
    if cell.get() == value { return Ok(()); }
    let panel = known_target(block)?;
    cell.set(value);
    if panel && channel == 0 { relight(block); }
    Ok(())
}

pub fn set_alternate(block: &Block, alternate: u32) -> Result<(), Refused> {
    at_most(alternate, 1)?;
    block.alternate.set(alternate);
    Ok(())
}

pub fn set_enabled(block: &Block, enabled: u32) -> Result<(), Refused> {
    at_most(enabled, 1)?;
    block.enabled.set(enabled);
    Ok(())
}

pub fn set_transition(block: &Block, transition: u32) -> Result<(), Refused> {
    at_most(transition, 1)?;
    if block.transition.get() != transition {
        known_target(block)?;
        block.transition.set(transition);
    }
    Ok(())
}

/// The timings (bits) with levels of their own; `LAST_TARGET` has none.
const OWN_LEVELS: u32 = 1 << 2 | 1 << 4 | 1 << 9;

pub fn set_timing(block: &Block, timing: u32) -> Result<(), Refused> {
    at_most(timing, LAST_TARGET)?;
    let before = block.timing.get();
    if before == timing { return Ok(()); }
    let panel = known_target(block)?;
    block.timing.set(timing);
    if panel && timing != LAST_TARGET && (before == LAST_TARGET || (OWN_LEVELS >> timing ^ OWN_LEVELS >> before) & 1 != 0) { relight(block); }
    Ok(())
}

/// `format` as in `CalibrationMode`; the last two arguments of stock's entry are checked and go nowhere.
pub fn configure(block: &Block, format: u32, second: u32, third: u32, rest: [u32; 3]) -> Result<(), Refused> {
    at_most(format, 13)?;
    if format == 2 { return Err(Refused); }
    if second > 3 || third > 1 || rest[0] > 3 || rest[1] > 2 || rest[2] > 1 { return Err(Refused); }
    let panel = known_target(block)?;
    let before = [block.format.replace(format), block.parameters[0].replace(second), block.parameters[1].replace(third)];
    if panel && (before[0] != format || before[1] != second || before[2] != third) { relight(block); }
    Ok(())
}

pub fn set_second_flag(block: &Block, flag: u32) -> Result<(), Refused> {
    at_most(flag, 1)?;
    let panel = known_target(block)?;
    let changed = block.second_flag.replace(flag) != flag;
    if panel && changed { relight(block); }
    Ok(())
}

/// What the panel shows: 2 in the states with the light on or their television counterparts, 1 in the ones before.
pub fn output_class(block: &Block) -> u32 {
    match block.target.get() {
        3 | 5 | 7 | 9 | 13 => 2,
        2 | 4 | 6 | 8 | 12 => 1,
        _ => 0,
    }
}

/// The hardware a step works on.
struct Device<'a>(&'a Block);

impl DeviceRuntime for Device<'_> {
    fn calibration(&mut self, key: CalibrationKey) -> u8 { stock::configuration(key.0) }
    fn alternate_serial_value(&mut self) -> bool { self.0.alternate_polarity.get() != 0 }
    fn active_target(&mut self) -> ActiveTarget { if self.0.target.get() == LIT { ActiveTarget::Panel } else { ActiveTarget::Other } }
    fn delay(&mut self, ticks: DelayTicks) { stock::delay(ticks.0); }
    fn serial_write(&mut self, register: PanelRegister, value: u16) -> i32 { stock::write_register(register.0, value) }
    fn level_write(&mut self, value: u32) {
        self.0.level.set((value >> 2) as u16);
        stock::set_light(value);
    }
    fn panel_control_write(&mut self, value: u32) { stock::set_interface(value); }
    // Stock copies three colour bytes to its stack here and leaves them.
    fn read_colour(&mut self) {}
    fn route(&mut self) { stock::commit_plane(); }
    fn output_enable(&mut self, enabled: bool) { stock::enable_television(enabled); }
    // Empty functions in stock (`0x6d20fc`, `0x6e4c94`).
    fn graphic_enable(&mut self, _: bool) {}
    fn audio_gate(&mut self, _: bool) {}
    fn audio_output(&mut self, enabled: bool) { stock::enable_audio(enabled); }
    fn signal_event2(&mut self) { signal(self.0, event::CONTINUE); }
    fn signal_event4(&mut self) { signal(self.0, event::STEP); }
    fn signal_complete(&mut self, _: u8) { arrive(self.0); }
    fn timer_start(&mut self, ticks: DelayTicks) -> Result<u32, i32> { stock::start_timer(ticks.0, &self.0.timer) }
    fn timer_cancel(&mut self, token: u32) { stock::cancel_timer(token); }
    fn timer_store(&mut self, token: TimerToken) { self.0.timer.set(token.0); }
    fn notify_error(&mut self) { report(self.0); }
}
