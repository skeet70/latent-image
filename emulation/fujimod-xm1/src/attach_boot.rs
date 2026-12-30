//! The checkpointed first-start and ff80 attach procedure.
use crate::bridge::menu_value;
use crate::ff80::{Ff80, RendezvousInputs};
use crate::guest::RouteKey;
use crate::machine::{KeyPulse, Machine, TICKS_PER_MS};
use crate::reset_observation::{AttachPhase, ResetObserver};
use serde_json::{Value, json};

/// The board tick by which the first-start screen shows: 1,470 ms, the board time stock reached its former
/// 100M-instruction point at on the frame-edge model (tick 17,644,476, AttachQual run 20261210T203346Z), to 10 ms.
const FIRST_START_SCREEN_TICKS: u64 = 1_470 * TICKS_PER_MS;
/// Key pulses in the board time their instruction forms took at the 22,040 instructions per millisecond the UI's
/// long-press timer ran at in this bridge (reports/key-press-injection.md section 4), to 10 ms: 8M instructions are
/// 360 ms and 3M are 140 ms; the attach hold presses 360 ms.
const FIRST_START_PULSE: KeyPulse = KeyPulse::ticks(360 * TICKS_PER_MS, 360 * TICKS_PER_MS);
/// One step per press on stock's first-start lists and date fields: a longer hold repeats, and a press without the
/// settle can be lost.
const DECLARED_PULSE: KeyPulse = KeyPulse::ticks(140 * TICKS_PER_MS, 360 * TICKS_PER_MS);
/// 450 ms, the board time the 10M-instruction settle took at the 22,040 instructions per millisecond above, to 10 ms.
const DECLARED_SETTLE_TICKS: u64 = 450 * TICKS_PER_MS;

/// How attach meets the first-start screen.
pub enum FirstStart<'a> {
    /// A NAND with programmed settings shows none, and answering keys would reach the shooting screen.
    Programmed,
    /// Up×12, OK, OK: a language, then stock's default date accepted.
    Default,
    /// Keys a scenario declares: a language and a date entered on stock's own screens.
    Declared(&'a [RouteKey]),
}
/// 1,130 ms, the board time stock's former 40M-instruction settle took after its 100M-instruction first-start point
/// on the frame-edge model (ticks 17,644,476 to 31,216,922, the same run), to 10 ms.
const LIVE_VIEW_SETTLE_TICKS: u64 = 1_130 * TICKS_PER_MS;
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
    bridge.advance_to_tick(FIRST_START_SCREEN_TICKS)?;
    boundary(&bridge, AttachPhase::FirstStart)?;
    if rendezvous == RendezvousInputs::DialPushAndWriteProtect && !bridge.machine.card_present()? {
        return Err("the SD host does not read the inserted card as present".into());
    }
    match first_start {
        FirstStart::Programmed => (),
        FirstStart::Default => for key in [RouteKey::Up; 12].into_iter().chain([RouteKey::Ok, RouteKey::Ok]) {
            bridge.latched_key(key, FIRST_START_PULSE)?;
        },
        FirstStart::Declared(keys) => for &key in keys {
            bridge.latched_key(key, DECLARED_PULSE)?;
            bridge.advance_ticks(DECLARED_SETTLE_TICKS)?;
        },
    }
    bridge.advance_ticks(LIVE_VIEW_SETTLE_TICKS)?;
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
