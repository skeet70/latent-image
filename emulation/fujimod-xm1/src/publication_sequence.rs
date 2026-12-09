//! Publication equivalence requires independent producer, decision and completion witnesses.
//! Neither a buffer address nor a commit or refresh ordinal is a publication identity. Event IDs
//! are role-local tokens; the verifier pairs offers by lane and order, not by those IDs. Timing
//! evidence is returned separately for the pair's deadline law.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MissingWitness {
    ConsumedInput, PublicationOffer, PublicationDecision, Presentation, Completion,
    CallbackOffer, CallbackDecision, CallbackVisit, RefreshWork,
}

#[derive(Debug)]
pub enum Coverage<'a> { Complete, Missing(&'a [MissingWitness]) }

/// `queue` is a callback eligibility lane whose ordered visits the observer witnesses separately
/// from the presentation decision. A persistent registration can offer many invocation tokens.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Lane { Publication { engine: u32 }, Callback { engine: u32, queue: u32 } }

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "kebab-case")]
pub enum Origin { ConsumedInput(u64), Autonomous(u64), Work(u64) }

/// `I` is the guest-consumed input, including action and context; `P` is the immutable offered
/// publication/work, `W` the independently sampled offered work and context, `E` the ordered
/// observed effects (including visits/bus work), and `C` the completion observation. The source
/// of each is part of the pair's observation contract. No field may be reconstructed from the
/// comparator's expected result. A callback's own sample is independent of the frame sample.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event<I, P, W, E, C> {
    Consumed { id: u64, input: I },
    Offered { id: u64, lane: Lane, origin: Origin, content: P },
    Sampled { id: u64, lane: Lane, origin: Origin, selected: Option<u64>, offered_work: W },
    Performed { sample: u64, selected: Option<u64>, effects: E },
    Completed { offer: u64, completion: C },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct WitnessId(pub u64);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Witness<I, P, W, E, C> { pub identity: WitnessId, pub tick: u64, pub event: Event<I, P, W, E, C> }

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Side { BeforeSample, AfterSample }

/// One declared scenario case. IDs name independently witnessed events in that role, not a
/// post-hoc frame alignment. Order within a tick is the order of the witness stream.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Boundary { pub side: Side, pub offer: u64, pub sample: u64 }

pub struct Trace<'a, I, P, W, E, C> {
    pub coverage: Coverage<'a>,
    pub events: &'a [Witness<I, P, W, E, C>],
    pub boundaries: &'a [Boundary],
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Position { pub lane: Lane, pub index: usize }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CanonicalOrigin { Consumed(usize), Autonomous(u64), Work(Position) }

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "law", rename_all = "kebab-case")]
pub enum Finding {
    TickOrder { index: usize }, NoPublications,
    DuplicateWitness { id: WitnessId },
    DuplicateInput { id: u64 }, DuplicateOffer { id: u64 }, DuplicateSample { id: u64 },
    UnknownOrigin { origin: Origin }, PublicationOrigin { id: u64 }, OverlappingSample { lane: Lane },
    Eligibility { sample: u64, expected: Option<u64>, observed: Option<u64> },
    UnknownSample { id: u64 }, DuplicateEffect { sample: u64 }, EffectSelection { sample: u64 },
    UnknownOffer { id: u64 }, PrematureCompletion { offer: u64 }, DuplicateCompletion { offer: u64 },
    OutstandingSample { id: u64 }, OutstandingOffer { id: u64 }, MissingBoundary { offer: u64, sample: u64 },
    BoundaryOrder { offer: u64, sample: u64 }, BoundaryMismatch,
    ConsumedInputs, OfferCount { lane: Lane, reference: usize, subject: usize }, OfferContent { position: Position },
    AmbiguousRefresh { lane: Lane, index: usize }, RefreshWork { lane: Lane, index: usize }, RefreshEffects { lane: Lane, index: usize },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role { Reference, Subject }

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct OfferTiming { pub position: Position, pub offered: u64, pub sampled: u64, pub performed: u64, pub completed: u64 }

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct RefreshCount { pub lane: Lane, pub reference: usize, pub subject: usize }

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum Verdict {
    NoVerdict { reference_missing: Vec<MissingWitness>, subject_missing: Vec<MissingWitness> },
    Refused { role: Option<Role>, finding: Finding },
    Equal { reference_timing: Vec<OfferTiming>, subject_timing: Vec<OfferTiming>, refresh_counts: Vec<RefreshCount> },
}

struct Offer<'a, P, C> {
    position: Position, origin: CanonicalOrigin, content: &'a P, tick: u64, order: usize,
    sample: Option<u64>, completion: Option<(&'a C, u64)>,
}
struct Sample<'a, W, E> {
    position: Position, origin: CanonicalOrigin, selected: Option<u64>, work: &'a W, tick: u64, order: usize,
    performed: Option<(&'a E, u64)>,
}
struct Ledger<'a, I, P, W, E, C> {
    inputs: Vec<&'a I>, offers: BTreeMap<u64, Offer<'a, P, C>>, samples: BTreeMap<u64, Sample<'a, W, E>>,
    order: BTreeMap<Lane, Vec<u64>>, refreshes: BTreeMap<Lane, Vec<u64>>,
    boundaries: Vec<(Position, Position, CanonicalOrigin, Side)>,
}

impl<'a, I, P, W, E, C> Ledger<'a, I, P, W, E, C> {
    fn origin(&self, inputs: &BTreeMap<u64, usize>, origin: Origin) -> Result<CanonicalOrigin, Finding> {
        match origin {
            Origin::ConsumedInput(id) => inputs.get(&id).copied().map(CanonicalOrigin::Consumed),
            Origin::Autonomous(source) => Some(CanonicalOrigin::Autonomous(source)),
            Origin::Work(id) => self.offers.get(&id).map(|offer| CanonicalOrigin::Work(offer.position)),
        }.ok_or(Finding::UnknownOrigin { origin })
    }

    fn from_trace(trace: &Trace<'a, I, P, W, E, C>) -> Result<Self, Finding> {
        let mut ledger = Self { inputs: Vec::new(), offers: BTreeMap::new(), samples: BTreeMap::new(),
            order: BTreeMap::new(), refreshes: BTreeMap::new(), boundaries: Vec::new() };
        let mut inputs = BTreeMap::new();
        let mut pending: BTreeMap<Lane, VecDeque<u64>> = BTreeMap::new();
        let mut active = BTreeMap::new();
        let mut witnessed = std::collections::BTreeSet::new();
        let mut sample_counts = BTreeMap::new();
        let mut previous_tick = 0;
        for (order, witness) in trace.events.iter().enumerate() {
            if !witnessed.insert(witness.identity) { return Err(Finding::DuplicateWitness { id: witness.identity }); }
            let tick = witness.tick;
            if tick < previous_tick { return Err(Finding::TickOrder { index: order }); }
            previous_tick = tick;
            match &witness.event {
                Event::Consumed { id, input } => {
                    if inputs.insert(*id, ledger.inputs.len()).is_some() { return Err(Finding::DuplicateInput { id: *id }); }
                    ledger.inputs.push(input);
                }
                Event::Offered { id, lane, origin, content } => {
                    if ledger.offers.contains_key(id) { return Err(Finding::DuplicateOffer { id: *id }); }
                    if matches!(lane, Lane::Publication { .. }) && matches!(origin, Origin::Work(_)) {
                        return Err(Finding::PublicationOrigin { id: *id });
                    }
                    let origin = ledger.origin(&inputs, *origin)?;
                    let order_in_lane = ledger.order.entry(*lane).or_default();
                    let position = Position { lane: *lane, index: order_in_lane.len() };
                    order_in_lane.push(*id);
                    ledger.offers.insert(*id, Offer { position, origin, content, tick, order, sample: None, completion: None });
                    pending.entry(*lane).or_default().push_back(*id);
                }
                Event::Sampled { id, lane, origin, selected, offered_work } => {
                    if ledger.samples.contains_key(id) { return Err(Finding::DuplicateSample { id: *id }); }
                    if active.insert(*lane, *id).is_some() { return Err(Finding::OverlappingSample { lane: *lane }); }
                    let origin = ledger.origin(&inputs, *origin)?;
                    let expected = pending.entry(*lane).or_default().pop_front();
                    if expected != *selected { return Err(Finding::Eligibility { sample: *id, expected, observed: *selected }); }
                    if let Some(offer) = selected { ledger.offers.get_mut(offer).unwrap().sample = Some(*id); }
                    else { ledger.refreshes.entry(*lane).or_default().push(*id); }
                    let sample_index = sample_counts.entry(*lane).or_insert(0);
                    let position = Position { lane: *lane, index: *sample_index };
                    *sample_index += 1;
                    ledger.samples.insert(*id, Sample { position, origin, selected: *selected, work: offered_work,
                        tick, order, performed: None });
                }
                Event::Performed { sample, selected, effects } => {
                    let record = ledger.samples.get_mut(sample).ok_or(Finding::UnknownSample { id: *sample })?;
                    if record.performed.is_some() { return Err(Finding::DuplicateEffect { sample: *sample }); }
                    if record.selected != *selected { return Err(Finding::EffectSelection { sample: *sample }); }
                    record.performed = Some((effects, tick));
                    active.remove(&record.position.lane);
                }
                Event::Completed { offer, completion } => {
                    let record = ledger.offers.get_mut(offer).ok_or(Finding::UnknownOffer { id: *offer })?;
                    if record.completion.is_some() { return Err(Finding::DuplicateCompletion { offer: *offer }); }
                    if record.sample.and_then(|sample| ledger.samples[&sample].performed).is_none() {
                        return Err(Finding::PrematureCompletion { offer: *offer });
                    }
                    record.completion = Some((completion, tick));
                }
            }
        }
        if let Some((&id, _)) = ledger.samples.iter().find(|(_, sample)| sample.performed.is_none()) { return Err(Finding::OutstandingSample { id }); }
        if let Some((&id, _)) = ledger.offers.iter().find(|(_, offer)| offer.completion.is_none()) { return Err(Finding::OutstandingOffer { id }); }
        if !ledger.order.keys().any(|lane| matches!(lane, Lane::Publication { .. })) { return Err(Finding::NoPublications); }
        for boundary in trace.boundaries {
            let absent = Finding::MissingBoundary { offer: boundary.offer, sample: boundary.sample };
            let offer = ledger.offers.get(&boundary.offer).ok_or_else(|| Finding::MissingBoundary { offer: boundary.offer, sample: boundary.sample })?;
            let sample = ledger.samples.get(&boundary.sample).ok_or(absent)?;
            let side = if offer.order < sample.order { Side::BeforeSample } else { Side::AfterSample };
            if offer.position.lane != sample.position.lane || side != boundary.side {
                return Err(Finding::BoundaryOrder { offer: boundary.offer, sample: boundary.sample });
            }
            ledger.boundaries.push((offer.position, sample.position, sample.origin, side));
        }
        Ok(ledger)
    }

    fn timings(&self) -> Vec<OfferTiming> {
        self.order.values().flatten().map(|id| {
            let offer = &self.offers[id];
            let sample = &self.samples[&offer.sample.unwrap()];
            OfferTiming { position: offer.position, offered: offer.tick, sampled: sample.tick,
                performed: sample.performed.unwrap().1, completed: offer.completion.unwrap().1 }
        }).collect()
    }
}

/// The semantic judgment deliberately does not measure deadlines. It admits complete independent
/// witnesses only, requires every offered work item performed and completed once, and examines
/// every refresh by the same offered-work class, not by its timing-dependent ordinal. A class
/// with contradictory effects is insufficient to compare: improve the offered-work observation.
pub fn compare<I: Eq, P: Eq, W: Eq, E: Eq, C: Eq>(reference: &Trace<'_, I, P, W, E, C>, subject: &Trace<'_, I, P, W, E, C>) -> Verdict {
    if !matches!(reference.coverage, Coverage::Complete) || !matches!(subject.coverage, Coverage::Complete) {
        let missing = |coverage: &Coverage<'_>| match coverage { Coverage::Complete => Vec::new(), Coverage::Missing(kinds) => kinds.to_vec() };
        return Verdict::NoVerdict { reference_missing: missing(&reference.coverage), subject_missing: missing(&subject.coverage) };
    }
    let refused = |finding| Verdict::Refused { role: None, finding };
    let left = match Ledger::from_trace(reference) { Ok(ledger) => ledger, Err(finding) => return Verdict::Refused { role: Some(Role::Reference), finding } };
    let right = match Ledger::from_trace(subject) { Ok(ledger) => ledger, Err(finding) => return Verdict::Refused { role: Some(Role::Subject), finding } };
    if left.inputs != right.inputs { return refused(Finding::ConsumedInputs); }
    if left.boundaries != right.boundaries { return refused(Finding::BoundaryMismatch); }
    let lanes: std::collections::BTreeSet<_> = left.order.keys().chain(right.order.keys()).chain(left.refreshes.keys()).chain(right.refreshes.keys()).copied().collect();
    let mut refresh_counts = Vec::new();
    for lane in lanes {
        let a = left.order.get(&lane).map_or(&[][..], Vec::as_slice);
        let b = right.order.get(&lane).map_or(&[][..], Vec::as_slice);
        if a.len() != b.len() { return refused(Finding::OfferCount { lane, reference: a.len(), subject: b.len() }); }
        for (index, (a_id, b_id)) in a.iter().zip(b).enumerate() {
            let (a, b) = (&left.offers[a_id], &right.offers[b_id]);
            let (ac, bc) = (&left.samples[&a.sample.unwrap()], &right.samples[&b.sample.unwrap()]);
            if (a.origin, a.content, ac.origin, ac.work, ac.performed.unwrap().0, a.completion.unwrap().0)
                != (b.origin, b.content, bc.origin, bc.work, bc.performed.unwrap().0, b.completion.unwrap().0) {
                return refused(Finding::OfferContent { position: Position { lane, index } });
            }
        }
        let a = left.refreshes.get(&lane).map_or(&[][..], Vec::as_slice);
        let b = right.refreshes.get(&lane).map_or(&[][..], Vec::as_slice);
        refresh_counts.push(RefreshCount { lane, reference: a.len(), subject: b.len() });
        // Multiplicities are reported but an extra identical refresh is not a new offer.
        for (role, ids, own, peer_ids, peer) in [(Role::Reference, a, &left, b, &right), (Role::Subject, b, &right, a, &left)] {
            for (index, id) in ids.iter().enumerate() {
                let sample = &own.samples[id];
                let same_class = |other: &Sample<'_, W, E>| sample.origin == other.origin && sample.work == other.work;
                let effects = sample.performed.unwrap().0;
                if ids.iter().map(|id| &own.samples[id]).any(|other| same_class(other) && other.performed.unwrap().0 != effects) {
                    return Verdict::Refused { role: Some(role), finding: Finding::AmbiguousRefresh { lane, index } };
                }
                let Some(other) = peer_ids.iter().map(|id| &peer.samples[id]).find(|other| same_class(other)) else {
                    return Verdict::Refused { role: Some(role), finding: Finding::RefreshWork { lane, index } };
                };
                if other.performed.unwrap().0 != effects {
                    return Verdict::Refused { role: Some(role), finding: Finding::RefreshEffects { lane, index } };
                }
            }
        }
    }
    Verdict::Equal { reference_timing: left.timings(), subject_timing: right.timings(), refresh_counts }
}

#[cfg(test)]
mod tests {
    use super::*;
    type Row = Event<&'static str, &'static str, &'static str, &'static str, &'static str>;
    type Observation = Witness<&'static str, &'static str, &'static str, &'static str, &'static str>;
    const DISPLAY: Lane = Lane::Publication { engine: 1 };
    const CALLBACK: Lane = Lane::Callback { engine: 1, queue: 0 };
    fn witnessed(rows: Vec<Row>) -> Vec<Observation> {
        rows.into_iter().enumerate().map(|(tick, event)| Witness { identity: WitnessId(tick as u64 + 1), tick: tick as u64, event }).collect()
    }
    fn trace<'a>(events: &'a [Observation], boundaries: &'a [Boundary]) -> Trace<'a, &'static str, &'static str, &'static str, &'static str, &'static str> {
        Trace { coverage: Coverage::Complete, events, boundaries }
    }
    fn press(id: u64) -> Row { Event::Consumed { id, input: "menu-down pressed in menu" } }
    fn offer(id: u64, input: u64) -> Row { Event::Offered { id, lane: DISPLAY, origin: Origin::ConsumedInput(input), content: "new frame" } }
    fn sample(id: u64, selected: Option<u64>) -> Row { Event::Sampled { id, lane: DISPLAY, origin: Origin::Autonomous(1), selected, offered_work: if selected.is_some() { "new work" } else { "refresh work" } } }
    fn effect(sample: u64, selected: Option<u64>) -> Row { Event::Performed { sample, selected, effects: if selected.is_some() { "new presentation" } else { "refresh, bus writes" } } }
    fn complete(id: u64) -> Row { Event::Completed { offer: id, completion: "returned" } }
    fn before(input: u64, publication: u64, decision: u64) -> Vec<Row> {
        vec![press(input), offer(publication, input), sample(decision, Some(publication)), effect(decision, Some(publication)), complete(publication)]
    }
    fn after(input: u64, publication: u64, decision: u64) -> Vec<Row> {
        vec![press(input), sample(decision, None), effect(decision, None), offer(publication, input), sample(decision+1, Some(publication)),
            effect(decision+1, Some(publication)), complete(publication)]
    }
    fn equal(a: &[Observation], b: &[Observation], a_boundary: &[Boundary], b_boundary: &[Boundary]) -> Verdict {
        compare(&trace(a, a_boundary), &trace(b, b_boundary))
    }
    #[test]
    fn each_declared_boundary_side_compares_with_its_own_case() {
        for (side, scenario) in [(Side::BeforeSample, before as fn(u64,u64,u64)->Vec<Row>), (Side::AfterSample, after)] {
            let (a, b) = (witnessed(scenario(1, 2, 3)), witnessed(scenario(9, 10, 11)));
            let a_boundary = [Boundary { side, offer: 2, sample: 3 }];
            let b_boundary = [Boundary { side, offer: 10, sample: 11 }];
            assert!(matches!(equal(&a, &b, &a_boundary, &b_boundary), Verdict::Equal { .. }));
        }
        let (a,b) = (witnessed(before(1,2,3)), witnessed(after(9,10,11)));
        assert!(matches!(equal(&a, &b, &[Boundary {side:Side::BeforeSample,offer:2,sample:3}],
            &[Boundary {side:Side::AfterSample,offer:10,sample:11}]), Verdict::Refused { finding: Finding::BoundaryMismatch, .. }));
    }
    #[test]
    fn cannot_pass_over_eligible_or_duplicate_or_leave_outstanding_work() {
        let a = witnessed(before(1, 2, 3));
        for (rows, expected) in [
            (vec![press(1), offer(2,1), sample(3,None)], Finding::Eligibility { sample: 3, expected: Some(2), observed: None }),
            (vec![press(1), offer(2,1), sample(3,Some(2)), effect(3,Some(2)), sample(4,Some(2))],
                Finding::Eligibility { sample:4, expected:None, observed:Some(2) }),
            (vec![press(1), offer(2,1)], Finding::OutstandingOffer { id:2 }),
            (vec![press(1), offer(2,1), sample(3,Some(2)), effect(3,Some(2))], Finding::OutstandingOffer { id:2 }),
            (vec![press(1), offer(2,1), sample(3,Some(2)), complete(2)], Finding::PrematureCompletion { offer:2 }),
        ] {
            assert_eq!(equal(&a,&witnessed(rows),&[],&[]), Verdict::Refused { role:Some(Role::Subject), finding:expected });
        }
    }
    #[test]
    fn missing_witnesses_are_not_an_empty_success() {
        let a = witnessed(before(1,2,3));
        let missing = Trace { coverage: Coverage::Missing(&[MissingWitness::ConsumedInput, MissingWitness::PublicationOffer]), events: &[], boundaries: &[] };
        assert_eq!(compare(&trace(&a,&[]),&missing), Verdict::NoVerdict {reference_missing:vec![],
            subject_missing:vec![MissingWitness::ConsumedInput,MissingWitness::PublicationOffer]});
    }
    #[test]
    fn callback_offer_after_frame_sample_is_eligible_at_its_own_visit() {
        let rows = |visit_first: bool| {
            let mut rows = vec![press(1),offer(2,1),sample(3,Some(2))];
            let cb = Event::Offered { id:4, lane:CALLBACK, origin:Origin::Work(2), content:"callback" };
            let visit = Event::Sampled { id:5, lane:CALLBACK, origin:Origin::Work(2), selected:Some(4), offered_work:"callback slot" };
            if visit_first { rows.extend([visit,cb]); } else { rows.extend([cb,visit]); }
            rows.extend([Event::Performed {sample:5,selected:Some(4),effects:"callback visited"},complete(4),effect(3,Some(2)),complete(2)]);
            witnessed(rows)
        };
        let good = rows(false);
        assert!(matches!(equal(&good,&good,&[],&[]), Verdict::Equal { .. }));
        assert!(matches!(equal(&good,&rows(true),&[],&[]), Verdict::Refused { finding: Finding::Eligibility { sample:5,.. },.. }));
    }
    #[test]
    fn every_refresh_effect_matches_its_offered_work_even_when_count_differs() {
        let a = witnessed(after(1,2,3));
        let mut rows = after(1,2,3);
        rows.splice(3..3,[sample(8,None),effect(8,None)]);
        let b = witnessed(rows.clone());
        let result = equal(&a,&b,&[],&[]);
        assert!(matches!(result, Verdict::Equal { refresh_counts, .. } if refresh_counts[0].reference == 1 && refresh_counts[0].subject == 2));
        rows[4] = Event::Performed {sample:8,selected:None,effects:"different bus writes"};
        assert!(matches!(equal(&a,&witnessed(rows),&[],&[]), Verdict::Refused { finding:Finding::AmbiguousRefresh {..},.. }));
    }
    #[test]
    fn equal_counts_do_not_hide_changed_publication_or_input_origin() {
        let a = witnessed(before(1,2,3));
        let mut rows = before(1,2,3);
        rows[1] = Event::Offered { id:2,lane:DISPLAY,origin:Origin::Autonomous(10),content:"new frame" };
        assert!(matches!(equal(&a,&witnessed(rows),&[],&[]), Verdict::Refused { finding:Finding::OfferContent{..},.. }));
    }
}
