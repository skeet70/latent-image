//! The guest/virtual receipt schema does not provide a causal producer stream; no model
//! frame ordinal or buffer address supplies a publication identity.
use crate::{application_observation::{self, ActorInputEvent, ActorInputObservation, ApplicationCheck, ApplicationRefusal, CommandContext, Decision, KeyStroke, ReceiveOutcome, RoleEvidence}, event_sequence, publication_sequence as publication, virtual_presentation_evidence as virtual_rgb};
use fujimod_emulator::board::virtual_presentations::Sample;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActorEvent<A, D> {
    Received { id: u64, action: A },
    Decided { id: u64, receive: Option<u64>, decision: Decision, context: D },
    Pumped { decision: u64, visits: usize, result: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActorContext {
    pub command: u32, pub argument: u32, pub modifier: u16,
    pub menu_id: Option<u32>, pub setting: Option<u32>, pub cursor: u32, pub level: u32,
}
impl From<CommandContext> for ActorContext {
    fn from(c: CommandContext) -> Self {
        Self { command:c.command, argument:c.argument, modifier:c.modifier, menu_id:c.menu.id,
            setting:c.menu.setting, cursor:c.menu.cursor, level:c.menu.level }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReceivedAction {
    Message { envelope_command: u32, payload: Vec<u8>, raw_command: u32, argument: u32, decoded: Option<KeyStroke>, context: ActorContext },
    Error { status: u32 },
}

/// Only the application checker can supply these validated actor stops; this does not
/// establish a causal link to any display publication or a board-clock observation.
pub fn actor_projection(evidence: &RoleEvidence<'_>) -> Result<Vec<ActorEvent<ReceivedAction, ActorContext>>, ApplicationRefusal> {
    project_actor_rows(&application_observation::input_events(evidence)?)
}
fn project_actor_rows(events: &[ActorInputEvent]) -> Result<Vec<ActorEvent<ReceivedAction, ActorContext>>, ApplicationRefusal> {
    let refuse = |detail| ApplicationRefusal::new(ApplicationCheck::QueueProvenance, detail);
    let mut rows = Vec::new();
    let mut decision = None;
    for event in events {
        match &event.observation {
            ActorInputObservation::Receive { token, queue_exit, outcome } => {
                if *token >= *queue_exit || *queue_exit >= event.sample { return Err(refuse("receive lifecycle order differs")); }
                let action = match outcome {
                    ReceiveOutcome::Message { envelope_command, payload, release_return, raw_command, argument, decoded, context } => {
                        if *release_return <= *token || *release_return >= *queue_exit { return Err(refuse("packet release is not inside the receive")); }
                        ReceivedAction::Message { envelope_command:*envelope_command,payload:payload.clone(),raw_command:*raw_command,argument:*argument,decoded:*decoded,context:(*context).into() }
                    }
                    ReceiveOutcome::Error { status } => ReceivedAction::Error { status:*status },
                };
                rows.push(ActorEvent::Received { id:token.0,action });
            }
            ActorInputObservation::ReceiveDecision { token, decision:outcome, context } => {
                if decision.replace(event.sample.0).is_some() { return Err(refuse("actor decision lacks its pump")); }
                rows.push(ActorEvent::Decided { id:event.sample.0,receive:Some(token.0),decision:*outcome,context:(*context).into() });
            }
            ActorInputObservation::PendingDecision { decision:outcome, context,.. } => {
                if decision.replace(event.sample.0).is_some() { return Err(refuse("actor decision lacks its pump")); }
                rows.push(ActorEvent::Decided { id:event.sample.0,receive:None,decision:*outcome,context:(*context).into() });
            }
            ActorInputObservation::Pump { visits, normalizer_result,.. } => rows.push(ActorEvent::Pumped {
                decision:decision.take().ok_or_else(|| refuse("pump lacks its actual actor decision"))?, visits:visits.len(),result:*normalizer_result,
            }),
        }
    }
    if decision.is_some() { return Err(refuse("actor decision lacks its pump")); }
    Ok(rows)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Effects<E> { pub ordered: Vec<E>, pub rgb: Option<Sample> }

/// The source must supply the relationship between the decision and observed RGB, not
/// infer it from matching pixels or clocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RgbLink { pub decision: u64, pub observation: u64 }

pub struct VirtualEvidence<'a> {
    pub observation: &'a virtual_rgb::Observation,
    pub links: &'a [RgbLink],
    pub end_tick: u64,
    pub input_ticks: &'a [u64],
}

pub struct Run<'a, A, P, W, E, C, D> {
    pub backend: &'a str,
    pub scenario: &'a str,
    pub run: &'a str,
    pub complete: bool,
    pub lost: u64,
    pub actor_count: usize,
    pub publication_count: usize,
    pub actor: Option<&'a [ActorEvent<A,D>]>,
    pub publication: Option<publication::Trace<'a, A, P, W, Effects<E>, C>>,
    pub rgb: Option<VirtualEvidence<'a>>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LaneHold { pub lane: publication::Lane, pub comparison: event_sequence::SequenceComparison<()> }
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum Admission {
    NotObservable { missing: &'static str },
    Refused { reason: &'static str },
    PublicationRefused { publication: publication::Verdict },
    Compared { publication: publication::Verdict, holds: Vec<LaneHold>, rgb: Option<serde_json::Value> },
}

pub fn not_observable() -> Admission {
    Admission::NotObservable { missing:"independent consumed-action, publication offer/decision/completion and callback-effect identities; virtual RGB is not guest commit identity" }
}
impl Admission {
    pub fn equal(&self) -> bool {
        matches!(self,Self::Compared { publication:publication::Verdict::Equal { .. },holds,rgb }
            if holds.iter().all(|hold|hold.comparison.equal()) && rgb.as_ref().is_none_or(|value|value["status"] == "equal-content-and-epoch"))
    }
}

#[derive(PartialEq, Eq)]
enum ActorContent<'a,A,D> { Receive(&'a A), Decision(Option<usize>,Decision,&'a D), Pump(usize,usize,u32) }
fn inputs<'a,A:Eq,P,W,E,C,D>(actor:&'a [ActorEvent<A,D>],trace:&publication::Trace<'_,A,P,W,Effects<E>,C>) -> Result<Vec<ActorContent<'a,A,D>>,&'static str> {
    let mut rows=Vec::new();
    let mut active=None;
    let mut waiting_pump=None;
    let mut decisions=BTreeSet::new();
    let mut receives=BTreeSet::new();
    let mut accepted=Vec::new();
    for event in actor {
        match event {
            ActorEvent::Received {id,action} => {
                if active.is_some() || waiting_pump.is_some() || !receives.insert(*id) { return Err("duplicate or overlapping actor receive"); }
                active=Some((*id,rows.len(),action));
                rows.push(ActorContent::Receive(action));
            }
            ActorEvent::Decided {id,receive,decision,context} => {
                if waiting_pump.is_some() || !decisions.insert(*id) || active.as_ref().map(|entry|entry.0) != *receive { return Err("unbound or duplicate actor decision"); }
                let consumed=active.take();
                if *decision == Decision::Dispatch {
                    if let Some((_,_,action))=consumed { accepted.push((*id,action)); }
                }
                waiting_pump=Some((*id,rows.len()));
                rows.push(ActorContent::Decision(consumed.map(|entry|entry.1),*decision,context));
            }
            ActorEvent::Pumped {decision,visits,result} => {
                let Some((id,index))=waiting_pump.take() else { return Err("pump without decision"); };
                if id != *decision { return Err("pump belongs to another decision"); }
                rows.push(ActorContent::Pump(index,*visits,*result));
            }
        }
    }
    if active.is_some() || waiting_pump.is_some() { return Err("incomplete actor iteration"); }
    if accepted.is_empty() { return Err("no consumed actions"); }
    let observed=trace.events.iter().filter_map(|row|match &row.event {publication::Event::Consumed {id,input}=>Some((*id,input)),_=>None});
    if !accepted.into_iter().eq(observed) { return Err("publication actions are not the independently consumed actions"); }
    Ok(rows)
}

#[derive(PartialEq, Eq)]
enum Origin { Consumed(usize), Autonomous(u64), Work(publication::Position) }
#[derive(PartialEq, Eq)]
enum Ordered<'a,W,E> {
    Consumed(usize), Offer(publication::Position),
    Decision(publication::Position,Origin,Option<publication::Position>,&'a W),
    Effect(publication::Position,Option<publication::Position>,&'a Effects<E>), Completion(publication::Position),
}
struct Order<'a,W,E> { events:Vec<Ordered<'a,W,E>>, epochs:BTreeMap<publication::Position,usize> }

/// Until a refresh is independently shown inert, every observed refresh effect is ordered
/// and counted, even if its work class and RGB repeat. Input and effect order within a tick
/// is the source's event order, never a sort by time.
fn ordered<'a,A,P,W,E,C>(trace:&publication::Trace<'a,A,P,W,Effects<E>,C>) -> Option<Order<'a,W,E>> {
    let mut offers=BTreeMap::new();
    let mut samples=BTreeMap::new();
    let mut offer_counts=BTreeMap::new();
    let mut sample_counts=BTreeMap::new();
    let mut inputs=BTreeMap::new();
    let mut events=Vec::new();
    let mut epochs=BTreeMap::new();
    for row in trace.events {
        let item=match &row.event {
            publication::Event::Consumed {id,..} => {
                let index=inputs.len(); inputs.insert(*id,index); Ordered::Consumed(index)
            }
            publication::Event::Offered {id,lane,..} => {
                let index=offer_counts.entry(*lane).or_insert(0);
                let position=publication::Position {lane:*lane,index:*index};
                *index+=1; offers.insert(*id,position); epochs.insert(position,inputs.len()); Ordered::Offer(position)
            }
            publication::Event::Sampled {id,lane,origin,selected,offered_work} => {
                let index=sample_counts.entry(*lane).or_insert(0);
                let position=publication::Position {lane:*lane,index:*index};
                *index+=1; samples.insert(*id,position);
                let origin=match origin {
                    publication::Origin::ConsumedInput(id)=>Origin::Consumed(*inputs.get(id)?),
                    publication::Origin::Autonomous(id)=>Origin::Autonomous(*id),
                    publication::Origin::Work(id)=>Origin::Work(*offers.get(id)?),
                };
                Ordered::Decision(position,origin,selected.map(|id|offers[&id]),offered_work)
            }
            publication::Event::Performed {sample,selected,effects} => Ordered::Effect(*samples.get(sample)?,selected.map(|id|offers[&id]),effects),
            publication::Event::Completed {offer,..} => Ordered::Completion(*offers.get(offer)?),
        };
        events.push(item);
    }
    Some(Order {events,epochs})
}

fn rgb_links<A,P,W,E,C>(trace:&publication::Trace<'_,A,P,W,Effects<E>,C>,rgb:&VirtualEvidence<'_>) -> bool {
    let Ok(Some(bound))=rgb.observation else { return false; };
    if !trace.events.iter().filter_map(|row|matches!(row.event,publication::Event::Consumed{..}).then_some(row.tick)).eq(rgb.input_ticks.iter().copied()) { return false; }
    let actual:BTreeMap<_,_>=bound.evidence.events.iter().map(|row|(row.sequence,row)).collect();
    let mut links=BTreeMap::new();
    let mut observed=BTreeSet::new();
    for link in rgb.links {
        if !observed.insert(link.observation) || links.insert(link.decision,link.observation).is_some() { return false; }
    }
    if observed.len()!=actual.len() { return false; }
    let display:BTreeSet<_>=trace.events.iter().filter_map(|row|match row.event {
        publication::Event::Sampled {id,lane:publication::Lane::Publication{..},..}=>Some(id),_=>None,
    }).collect();
    if display.len()!=links.len() { return false; }
    let mut last=None;
    for row in trace.events {
        if let publication::Event::Performed {sample,effects,..}=&row.event {
            if display.contains(sample) {
                let Some(observation)=links.remove(sample) else { return false; };
                let Some(event)=actual.get(&observation) else { return false; };
                if last.is_some_and(|previous|previous>=observation) || event.observed_tick!=row.tick || Some(&event.sample)!=effects.rgb.as_ref() { return false; }
                last=Some(observation);
            } else if effects.rgb.is_some() { return false; }
        }
    }
    links.is_empty()
}

struct PositionLaw;
impl event_sequence::EventLaw for PositionLaw {
    type Event=publication::Position;
    type Difference=();
    fn compare(&mut self,reference:&Self::Event,subject:&Self::Event)->Option<()> { (reference!=subject).then_some(()) }
}

/// Hold runs from the witnessed offer through completion, independently in each lane.
pub fn compare<A:Eq,P:Eq,W:Eq,E:Eq,C:Eq,D:Eq>(reference:&Run<'_,A,P,W,E,C,D>,subject:&Run<'_,A,P,W,E,C,D>,hold_bound:u64)->Admission {
    let refused=|reason|Admission::Refused{reason};
    if reference.backend.is_empty() || reference.scenario.is_empty() || reference.run.is_empty() || subject.run.is_empty()
        || reference.backend!=subject.backend || reference.scenario!=subject.scenario || reference.run==subject.run { return refused("different backend/scenario or missing/distinct run identity"); }
    if !reference.complete || !subject.complete || reference.lost!=0 || subject.lost!=0 { return refused("incomplete or lost producer evidence"); }
    let (Some(a),Some(b),Some(aa),Some(ba))=(&reference.publication,&subject.publication,reference.actor,subject.actor) else { return not_observable(); };
    if !matches!(a.coverage,publication::Coverage::Complete) || !matches!(b.coverage,publication::Coverage::Complete) { return not_observable(); }
    if reference.actor_count!=aa.len() || subject.actor_count!=ba.len() || reference.publication_count!=a.events.len() || subject.publication_count!=b.events.len() { return refused("producer event coverage differs"); }
    if a.boundaries.is_empty() || b.boundaries.is_empty() { return not_observable(); }
    let (x,y)=match (inputs(aa,a),inputs(ba,b)) { (Ok(x),Ok(y))=>(x,y),(Err(reason),_)|(_,Err(reason))=>return refused(reason) };
    if x!=y { return refused("actor receives, decisions or pump effects differ"); }
    let verdict=publication::compare(a,b);
    let publication::Verdict::Equal {reference_timing,subject_timing,..}=&verdict else { return Admission::PublicationRefused{publication:verdict}; };
    let (Some(x),Some(y))=(ordered(a),ordered(b)) else { return refused("unbound event identity"); };
    if x.events!=y.events { return refused("cross-lane action/offer/decision/effect/completion order differs"); }
    let timing=|offers:&[publication::OfferTiming],epochs:&BTreeMap<publication::Position,usize>| -> Option<BTreeMap<_,Vec<_>>> {
        let mut lanes:BTreeMap<_,Vec<_>>=BTreeMap::new();
        for offer in offers {
            let period=offer.completed.checked_sub(offer.offered)?;
            if period>hold_bound { return None; }
            lanes.entry(offer.position.lane).or_default().push(event_sequence::Timed {event:offer.position,landing:event_sequence::Landing {stimulus:*epochs.get(&offer.position)?,period}});
        }
        Some(lanes)
    };
    let (Some(at),Some(bt))=(timing(reference_timing,&x.epochs),timing(subject_timing,&y.epochs)) else { return refused("offer hold exceeds declared bound"); };
    let holds=at.iter().map(|(lane,left)|LaneHold{lane:*lane,comparison:event_sequence::compare(&mut PositionLaw,left,&bt[lane],hold_bound)}).collect();
    let rgb=match (&reference.rgb,&subject.rgb) {
        (None,None)=>None,
        (Some(x),Some(y)) if rgb_links(a,x)&&rgb_links(b,y)=>Some(virtual_rgb::compare(x.observation,y.observation,true,(true,Some(x.end_tick),x.input_ticks),(true,Some(y.end_tick),y.input_ticks))),
        _=>return refused("missing or unbound virtual RGB evidence"),
    };
    Admission::Compared {publication:verdict,holds,rgb}
}

#[cfg(test)]
#[path = "publication_validation_tests.rs"]
mod tests;
