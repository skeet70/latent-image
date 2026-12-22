//! `XM1_SCANOUT_REGISTRATIONS`: every call into an X-M1 registration API on the route, with the function it
//! registers, the caller's return address and the API's detail word, aggregated to one row per distinct tuple and
//! written to `registrations.json`.

use super::{ALIAS, core_words, register};
use fujimod_emulator_cpu::{Register, arm};
use fujimod_xm1::machine::Machine;
use serde::Serialize;
use std::collections::BTreeMap;

/// `Field(base, offset)`: the word at `offset` from the address in register `base`. `Indirect(base, outer, inner)`:
/// the word at `inner` from the address stored at `outer` from register `base`.
#[derive(Clone, Copy)]
enum Operand { Register(u8), Field(u8, u32), Indirect(u8, u32, u32) }

/// Loader A and B entries are x70view `kernel0`/`kernel1` symbols at 55436fc85c (`kernel_create_cyclic`,
/// `kernel_define_irq`, `kernel_insert_timer`, `kernel_create_task`); the image-4 entries are its
/// `dispatch_register_callback`, `dispatch_create_task`, `xm1_register_interrupt_0064e918`, `software_timer_start`,
/// `dispatch_set_error_callback`, `dispatch_set_message_trace`, `dispatch_send_message` and the scanout scheduler's
/// registration `0x6c7318` and its frame-queue caller `0x6cfc68`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Api {
    DispatchRegisterCallback,
    CyclicCreateA,
    CyclicCreateB,
    IrqDefineA,
    IrqDefineB,
    TimerInsertA,
    TimerInsertB,
    ScanoutRegister,
    TaskCreateA,
    TaskCreateB,
    DispatchCreateTask,
    InterruptRegister,
    SoftwareTimerStart,
    ErrorCallback,
    MessageTrace,
    SendMessage,
    FrameQueue,
}

impl Api {
    pub(super) const ALL: [Self; 17] = [
        Self::DispatchRegisterCallback, Self::CyclicCreateA, Self::CyclicCreateB, Self::IrqDefineA, Self::IrqDefineB,
        Self::TimerInsertA, Self::TimerInsertB, Self::ScanoutRegister, Self::TaskCreateA, Self::TaskCreateB,
        Self::DispatchCreateTask, Self::InterruptRegister, Self::SoftwareTimerStart, Self::ErrorCallback, Self::MessageTrace,
        Self::SendMessage, Self::FrameQueue,
    ];

    pub(super) const fn entry(self) -> u32 {
        match self {
            Self::DispatchRegisterCallback => 0x0072_5424,
            Self::CyclicCreateA => 0x0004_d818,
            Self::CyclicCreateB => 0x000d_d7dc,
            Self::IrqDefineA => 0x0004_d8fc,
            Self::IrqDefineB => 0x000d_d8c0,
            Self::TimerInsertA => 0x0004_4c60,
            Self::TimerInsertB => 0x000d_4c20,
            Self::ScanoutRegister => 0x006c_7318,
            Self::TaskCreateA => 0x0004_d094,
            Self::TaskCreateB => 0x000d_d054,
            Self::DispatchCreateTask => 0x0072_5dd8,
            Self::InterruptRegister => 0x0064_e918,
            Self::SoftwareTimerStart => 0x0069_b328,
            Self::ErrorCallback => 0x0072_5b54,
            Self::MessageTrace => 0x0072_4cbc,
            Self::SendMessage => 0x0072_503c,
            Self::FrameQueue => 0x006c_fc68,
        }
    }

    /// `dispatch_register_callback(period, mode, callback, token)`; `kernel_create_cyclic(id, {attributes, argument,
    /// handler, period, phase})`; `kernel_define_irq(irq, {attributes, handler, priority, ...})`, a null request
    /// resetting the line; `kernel_insert_timer(context, {index, callback, argument}, expiry)`; the scanout packet
    /// `{callback, retention, order, phase}`; `kernel_create_task(id, {attributes, argument, entry, ...})`;
    /// `dispatch_create_task({channel, name, priority, stack bytes, entry, argument, attributes})`;
    /// `xm1_register_interrupt(line, handler, token)`; `software_timer_start(milliseconds, argument, handler, handle)`;
    /// the two setters take the function alone; on the media channel 28, `dispatch_send_message(channel, message)`
    /// carries a reply record at message `+8` whose first word is the completion callback.
    const fn target(self) -> Operand {
        match self {
            Self::SendMessage => Operand::Indirect(1, 8, 0),
            Self::DispatchRegisterCallback | Self::SoftwareTimerStart => Operand::Register(2),
            Self::InterruptRegister => Operand::Register(1),
            Self::ErrorCallback | Self::MessageTrace => Operand::Register(0),
            Self::DispatchCreateTask => Operand::Field(0, 0x10),
            Self::CyclicCreateA | Self::CyclicCreateB | Self::TaskCreateA | Self::TaskCreateB => Operand::Field(1, 8),
            Self::IrqDefineA | Self::IrqDefineB | Self::TimerInsertA | Self::TimerInsertB => Operand::Field(1, 4),
            Self::ScanoutRegister | Self::FrameQueue => Operand::Field(0, 0),
        }
    }

    /// The period of a cyclic or software timer, the line of an IRQ, the retention of a scanout callback, the argument
    /// of a timer entry, the id or channel of a task.
    const fn detail(self) -> Operand {
        match self {
            Self::DispatchRegisterCallback | Self::SoftwareTimerStart | Self::InterruptRegister | Self::SendMessage => Operand::Register(0),
            Self::ErrorCallback | Self::MessageTrace => Operand::Register(1),
            Self::DispatchCreateTask => Operand::Field(0, 0),
            Self::CyclicCreateA | Self::CyclicCreateB => Operand::Field(1, 0xc),
            Self::IrqDefineA | Self::IrqDefineB | Self::TaskCreateA | Self::TaskCreateB => Operand::Register(0),
            Self::TimerInsertA | Self::TimerInsertB => Operand::Field(1, 8),
            Self::ScanoutRegister | Self::FrameQueue => Operand::Field(0, 4),
        }
    }

    pub(super) fn at(pc: u32) -> Option<Self> { Self::ALL.into_iter().find(|api| api.entry() == pc & !ALIAS) }
}

const MEDIA_CHANNEL: u32 = 28;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Key { api: Api, target: Option<u32>, registrant: u32, detail: Option<u32>, core: usize, masked: bool }

#[derive(Serialize)]
struct Row { api: Api, target: Option<u32>, registrant: u32, detail: Option<u32>, core: usize, masked: bool, count: u64, first_tick: u64, last_tick: u64 }

#[derive(Default)]
pub(super) struct Registrations(BTreeMap<Key, (u64, u64, u64)>);

impl Registrations {
    pub(super) fn from_env() -> Option<Self> { std::env::var_os("XM1_SCANOUT_REGISTRATIONS").map(|_| Self::default()) }

    /// A null or unreadable pointer reads as no target. Messages on other channels are not recorded.
    pub(super) fn record(&mut self, machine: &Machine, core: usize, api: Api) -> Result<(), String> {
        if api == Api::SendMessage && register(machine, core, 0)? != MEDIA_CHANNEL { return Ok(()) }
        let field = |base: u32, offset: u32| -> Option<u32> {
            if base == 0 { return None }
            core_words(machine, core, base.wrapping_add(offset), 1).ok()?.first().copied()
        };
        let read = |operand| -> Result<Option<u32>, String> {
            Ok(match operand {
                Operand::Register(number) => Some(register(machine, core, number)?),
                Operand::Field(base, offset) => field(register(machine, core, base)?, offset),
                Operand::Indirect(base, outer, inner) => field(register(machine, core, base)?, outer).and_then(|record| field(record, inner)),
            })
        };
        let cpsr = u32::try_from(machine.session.board.read_register(core, Register::Arm32(arm::Register::Cpsr))?)
            .map_err(|error| error.to_string())?;
        let key = Key { api, target: read(api.target())?, registrant: register(machine, core, 14)? & !ALIAS, detail: read(api.detail())?,
            core, masked: cpsr & 0x80 != 0 };
        let tick = machine.session.board.now();
        let row = self.0.entry(key).or_insert((0, tick, tick));
        row.0 += 1;
        row.2 = tick;
        Ok(())
    }

    pub(super) fn json(&self) -> Result<Vec<u8>, String> {
        let rows: Vec<Row> = self.0.iter().map(|(key, (count, first_tick, last_tick))| Row { api: key.api, target: key.target,
            registrant: key.registrant, detail: key.detail, core: key.core, masked: key.masked, count: *count, first_tick: *first_tick,
            last_tick: *last_tick }).collect();
        serde_json::to_vec(&rows).map_err(|error| error.to_string())
    }
}
