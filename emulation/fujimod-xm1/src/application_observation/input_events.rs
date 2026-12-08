//! Semantic observations of task1's actual loop, independent of any display publication.
//! The existing application samples supply native order (sample indices), not board ticks.
use super::checks::{mapping, code_identity, task_context, stack_context, task1_stream, receive_witnesses, pump_witnesses, committed, Kind, ReceiveWitness, PumpWitness};
use super::{view_word, ApplicationCheck, ApplicationRefusal, MenuIdentity, RoleEvidence, Sample, SampleIndex, MENU_STATE, MENU_LEVEL};
use crate::composed_catalog::{Core, Domain, Instructions, SiteKind};
use crate::guest::RouteKey;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyEdge { Press, Release }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct KeyStroke { pub key: RouteKey, pub edge: KeyEdge }

impl KeyStroke {
    // Ordinary route buttons only (E-PRESS-MAP-150).
    fn decode(raw: u32) -> Option<Self> {
        let edge = match raw & 0xc0 { 0 => KeyEdge::Press, 0x80 => KeyEdge::Release, _ => return None };
        let key = match raw & !0xc0 {
            1 => RouteKey::Ok, 2 => RouteKey::Up, 3 => RouteKey::Down, 4 => RouteKey::Left,
            5 => RouteKey::Right, 9 => RouteKey::Back, 0x32 => RouteKey::Q, _ => return None,
        };
        Some(Self { key, edge })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CommandContext {
    pub command: u32,
    pub argument: u32,
    pub modifier: u16,
    pub menu: MenuIdentity,
}

impl CommandContext {
    fn at(sample: &Sample) -> Result<Self, ApplicationRefusal> {
        let at = |address| view_word(&sample.state, address).ok_or_else(|| missing("controller or menu state at the actor stop was not viewed"));
        let node = at(MENU_STATE)?;
        let node_word = |offset| (node != 0).then(|| node.checked_add(offset).and_then(|address| view_word(&sample.state, address))).flatten();
        Ok(Self {
            command: at(0x944580)?, argument: at(0x944584)?, modifier: at(0x944588)? as u16,
            menu: MenuIdentity { node, id: node_word(0), setting: node_word(8), cursor: at(MENU_STATE + 8)?, level: at(MENU_LEVEL)? },
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum ReceiveOutcome {
    Message { envelope_command: u32, payload: Vec<u8>, release_return: SampleIndex,
        raw_command: u32, argument: u32, decoded: Option<KeyStroke>, context: CommandContext },
    Error { status: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision { Dispatch, Reject }

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum ActorInputObservation {
    /// The queue entry identifies this receive locally, never a physical stimulus or display offer.
    Receive { token: SampleIndex, queue_exit: SampleIndex, outcome: ReceiveOutcome },
    ReceiveDecision { token: SampleIndex, decision: Decision, context: CommandContext },
    /// The pending branch is independently witnessed; its origin is not established.
    PendingDecision { pending: SampleIndex, decision: Decision, context: CommandContext },
    /// A pump in the same iteration, regardless of the decision. No acceptance or causation is implied.
    Pump { entry: SampleIndex, visits: Vec<SampleIndex>, normalizer_result: u32 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ActorInputEvent {
    pub iteration: SampleIndex,
    pub sample: SampleIndex,
    pub instructions: Instructions,
    pub core: Core,
    pub domain: Domain,
    pub stack_bounds: [u32; 2],
    pub stack_pointer: u32,
    pub observation: ActorInputObservation,
}

fn missing(detail: &str) -> ApplicationRefusal { ApplicationRefusal::new(ApplicationCheck::QueueProvenance, detail) }

fn receive(read: ReceiveWitness, sample: &Sample) -> Result<ReceiveOutcome, ApplicationRefusal> {
    if read.status != 0 { return Ok(ReceiveOutcome::Error { status: read.status }); }
    let word = |offset| read.payload.get(offset..offset + 4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
    let raw_command = word(0).ok_or_else(|| missing("queue payload lacks its command word"))?;
    let argument = word(4).ok_or_else(|| missing("queue payload lacks its argument word"))?;
    let context = CommandContext::at(sample)?;
    if (raw_command, argument) != (context.command, context.argument) {
        return Err(missing("actual adapter handback command/argument differs from the copied payload"));
    }
    Ok(ReceiveOutcome::Message { envelope_command: read.envelope_command.ok_or_else(|| missing("no copied envelope"))?,
        release_return: read.release_return.ok_or_else(|| missing("no release return"))?, payload: read.payload,
        raw_command, argument, decoded: KeyStroke::decode(raw_command), context })
}

struct Iteration {
    head: SampleIndex,
    receive: Option<(SampleIndex, bool)>,
    pending: Option<SampleIndex>,
    decided: bool,
    pumped: bool,
}

/// Old recordings without actor-stop state cannot supply this independent input witness.
/// A final blocked loop without a receive handback is not a consumed input.
pub fn input_events(evidence: &RoleEvidence) -> Result<Vec<ActorInputEvent>, ApplicationRefusal> {
    mapping(evidence)?;
    code_identity(evidence)?;
    task_context(evidence)?;
    stack_context(evidence)?;
    let mut receives = BTreeMap::new();
    for read in receive_witnesses(evidence)? {
        let handback = read.handback.ok_or_else(|| missing("completed queue receive lacks its adapter handback"))?;
        if receives.insert(handback, read).is_some() { return Err(missing("duplicate receive handback")); }
    }
    let mut pumps: BTreeMap<_, PumpWitness> = pump_witnesses(evidence)?.into_iter().map(|pump| (pump.handback, pump)).collect();
    let stream = task1_stream(evidence, ApplicationCheck::QueueProvenance, |located| matches!(located.kind, Kind::Site(SiteKind::Task1)))?;
    let mut events = Vec::new();
    let mut iteration: Option<Iteration> = None;
    for located in stream {
        let (pc, sample) = (located.stock, located.sample);
        if pc == 0xc22f84 {
            if iteration.as_ref().is_some_and(|active| !active.pumped) { return Err(missing("loop restarted without a witnessed decision and pump")); }
            iteration = Some(Iteration { head: sample.index, receive: None, pending: None, decided: false, pumped: false });
            continue;
        }
        let zero = sample.registers.cpsr.0 & (1 << 30) != 0;
        let pending = match pc {
            0xc230a0 | 0xc230c0 => zero,
            0xc230d8 => sample.registers.r[0].0 == 1,
            0xc230f4 => !zero,
            // These sites are reached only after the respective deferred predicate succeeds.
            0xc23114 | 0xc2312c => true,
            _ => false,
        };
        if !pending && !matches!(pc, 0xc22fd8 | 0xc23150 | 0xc231ec | 0xc231fc | 0xc23278) { continue; }
        let active = iteration.as_mut().ok_or_else(|| missing("actor observation lacks its loop head"))?;
        if pending {
            if active.receive.is_some() || active.pending.replace(sample.index).is_some() || active.decided {
                return Err(missing("pending branch overlaps another input branch"));
            }
            continue;
        }
        let observation = match pc {
            0xc22fd8 | 0xc23150 => {
                let read = receives.remove(&sample.index).ok_or_else(|| missing("actor handback lacks queue receive provenance"))?;
                if active.receive.is_some() || active.pending.is_some() || active.decided || read.entry <= active.head {
                    return Err(missing("queue receive crosses or overlaps actor iterations"));
                }
                let token = read.entry;
                let queue_exit = read.exit;
                active.receive = Some((token, read.status == 0));
                ActorInputObservation::Receive { token, queue_exit, outcome: receive(read, sample)? }
            }
            0xc231ec | 0xc231fc => {
                if active.decided { return Err(missing("actor iteration has multiple decisions")); }
                active.decided = true;
                let decision = if pc == 0xc231fc { Decision::Dispatch } else { Decision::Reject };
                let context = CommandContext::at(sample)?;
                match (active.receive, active.pending) {
                    (Some((token, success)), None) if success || decision == Decision::Reject => ActorInputObservation::ReceiveDecision { token, decision, context },
                    (None, Some(pending)) if decision == Decision::Dispatch => ActorInputObservation::PendingDecision { pending, decision, context },
                    _ => return Err(missing("actor decision lacks the actual receive or pending branch")),
                }
            }
            0xc23278 => {
                let pump = pumps.remove(&sample.index).ok_or_else(|| missing("actor handback lacks pump sequence provenance"))?;
                if !active.decided || active.pumped || events.last().is_none_or(|event: &ActorInputEvent| event.sample >= pump.entry) {
                    return Err(missing("pump is not after a unique decision in its iteration"));
                }
                active.pumped = true;
                ActorInputObservation::Pump { entry: pump.entry, visits: pump.visits, normalizer_result: pump.result }
            }
            _ => unreachable!(),
        };
        let frame = committed(evidence.application, pc, sample, true).map_err(|detail| missing(&detail))?;
        events.push(ActorInputEvent { iteration: active.head, sample: sample.index, instructions: sample.stop,
            core: sample.core, domain: frame.domain, stack_bounds: [frame.base, frame.end], stack_pointer: sample.registers.sp.0, observation });
    }
    if !receives.is_empty() || !pumps.is_empty() || iteration.is_some_and(|active| active.receive.is_some() && !active.decided) {
        return Err(missing("completed input witnesses are not bound to a terminal actor decision"));
    }
    Ok(events)
}

/// The exact ordinary press/release sequence in a caller-selected observation window. A pending
/// dispatch is never a receive, and rejection is preserved, not treated as dispatch by its pump.
/// No physical-stimulus association is claimed by this projection.
pub fn witnessed_key_pair(events: &[ActorInputEvent], key: RouteKey) -> Result<[Decision; 2], ApplicationRefusal> {
    let mut observed = [None; 2];
    let mut pending = None;
    let mut count = 0;
    for event in events {
        match &event.observation {
            ActorInputObservation::Receive { token, outcome: ReceiveOutcome::Message { decoded: Some(stroke), .. }, .. } if stroke.key == key => {
                let expected = match count { 0 => KeyEdge::Press, 1 => KeyEdge::Release,
                    _ => return Err(missing("window has extra received key edges")) };
                if stroke.edge != expected || pending.is_some() {
                    return Err(missing("received key edges or decisions are out of order"));
                }
                pending = Some((*token, event.iteration, event.sample));
            }
            ActorInputObservation::ReceiveDecision { token, decision, .. } if pending.is_some_and(|(id, _, _)| id == *token) => {
                let (_, iteration, receive) = pending.take().unwrap();
                if event.iteration != iteration || event.sample <= receive {
                    return Err(missing("key decision does not follow its receive in the same iteration"));
                }
                observed[count] = Some(*decision);
                count += 1;
            }
            _ => {}
        }
    }
    match observed {
        [Some(press), Some(release)] => Ok([press, release]),
        _ => Err(missing("window lacks exactly one received key press followed by one received release with decisions")),
    }
}
