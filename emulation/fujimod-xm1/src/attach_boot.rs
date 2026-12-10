//! The checkpointed first-start and ff80 attach procedure.
use crate::bridge::menu_value;
use crate::ff80::{Ff80, RendezvousInputs};
use crate::guest::RouteKey;
use crate::machine::{KeyPulse, Machine, TICKS_PER_MS};
use crate::reset_observation::{AttachPhase, ResetObserver};
use serde_json::{Value, json};

const FIRST_START_SCREEN: u64 = 100_000_000;
/// Key pulses in the board time their instruction forms took at the 22,040 instructions per millisecond the UI's
/// long-press timer ran at in this bridge (reports/key-press-injection.md section 4), to 10 ms: 8M instructions are
/// 360 ms and 3M are 140 ms; the attach hold presses 360 ms.
const FIRST_START_PULSE: KeyPulse = KeyPulse::ticks(360 * TICKS_PER_MS, 360 * TICKS_PER_MS);
/// One step per press on stock's first-start lists and date fields: a longer hold repeats, and a press without the
/// settle can be lost.
const DECLARED_PULSE: KeyPulse = KeyPulse::ticks(140 * TICKS_PER_MS, 360 * TICKS_PER_MS);
const DECLARED_SETTLE: u64 = 10_000_000;

/// How attach meets the first-start screen.
pub enum FirstStart<'a> {
    /// A NAND with programmed settings shows none, and answering keys would reach the shooting screen.
    Programmed,
    /// Up×12, OK, OK: a language, then stock's default date accepted.
    Default,
    /// Keys a scenario declares: a language and a date entered on stock's own screens.
    Declared(&'a [RouteKey]),
}
const LIVE_VIEW_SETTLE: u64 = 40_000_000;
const ATTACH_HOLD_TICKS: u64 = 360 * TICKS_PER_MS;

pub struct Attachment {
    pub pre_attach: Value,
    pub device: Vec<u8>,
    pub configuration: Vec<u8>,
}

pub fn attach(machine: Machine, rendezvous: RendezvousInputs, hold: Option<RouteKey>, first_start: FirstStart<'_>,
    mut observer: Option<&mut ResetObserver>, pre_attach: &mut Value)
    -> Result<(Ff80, Attachment), String> {
    let mut bridge = Ff80::new(machine, rendezvous);
    let mut boundary = |bridge: &Ff80, phase| observer.as_mut().map_or(Ok(()), |observer| observer.boundary(&bridge.machine, phase));
    bridge.advance(FIRST_START_SCREEN.saturating_sub(bridge.machine.instructions()))?;
    boundary(&bridge, AttachPhase::FirstStart)?;
    if rendezvous == RendezvousInputs::DialPushAndWriteProtect && !bridge.machine.card_present()? {
        return Err("the SD host does not read the inserted card as present".into());
    }
    match first_start {
        FirstStart::Programmed => (),
        FirstStart::Default => for key in [RouteKey::Up; 12].into_iter().chain([RouteKey::Ok, RouteKey::Ok]) {
            bridge.key(key, FIRST_START_PULSE)?;
        },
        FirstStart::Declared(keys) => for &key in keys {
            bridge.key(key, DECLARED_PULSE)?;
            bridge.advance(DECLARED_SETTLE)?;
        },
    }
    bridge.advance(LIVE_VIEW_SETTLE)?;
    boundary(&bridge, AttachPhase::LiveView)?;
    let pressed = bridge.machine.instructions();
    *pre_attach = json!({"instructions": pressed});
    if let Some(key) = hold {
        bridge.machine.press(key)?;
        bridge.advance_ticks(ATTACH_HOLD_TICKS)?;
    }
    let attached = bridge.machine.instructions();
    let enumeration = match bridge.enumerate() {
        Ok(enumeration) => enumeration,
        Err(error) => {
            pre_attach["enumeration_attempts"] = json!(error.attempts);
            pre_attach["enumeration_lost_stages"] = json!(error.lost_stages);
            return Err(error.into());
        }
    };
    pre_attach["enumeration_attempts"] = json!(enumeration.attempts);
    pre_attach["enumeration_lost_stages"] = json!(enumeration.lost_stages);
    if let Some(key) = hold {
        bridge.machine.release_key(key)?;
        let released = bridge.machine.instructions();
        bridge.advance_ticks(ATTACH_HOLD_TICKS)?;
        pre_attach["attach_hold"] = json!({"key": key, "pressed_instructions": pressed,
            "attach_instructions": attached, "released_instructions": released,
            "menu_after_release": menu_value(bridge.machine.menu()?)});
    }
    boundary(&bridge, AttachPhase::Attached)?;
    Ok((bridge, Attachment { pre_attach: pre_attach.take(), device: enumeration.device, configuration: enumeration.configuration }))
}
