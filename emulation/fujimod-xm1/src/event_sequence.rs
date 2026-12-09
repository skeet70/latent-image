//! Compares two roles' sequences of guest events: content and order by index, timing as slip against a declared
//! bound. The event type and its content comparison come from the pair.

use serde::{Serialize, Serializer};

// serde_json::Value represents integer numbers from i64::MIN through u64::MAX.
// Preserve ordinary numeric reports and use an exact decimal string outside that range.
struct JsonInteger(i128);
impl Serialize for JsonInteger {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Ok(n) = i64::try_from(self.0) { serializer.serialize_i64(n) }
        else if let Ok(n) = u64::try_from(self.0) { serializer.serialize_u64(n) }
        else { serializer.collect_str(&self.0) }
    }
}
fn integer<S: Serializer>(n: &i128, s: S) -> Result<S::Ok, S::Error> { JsonInteger(*n).serialize(s) }
fn integers<S: Serializer>(ns: &[i128], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(ns.iter().copied().map(JsonInteger))
}

/// Elapsed time since the last stimulus, in the pair's clock ticks.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Landing { pub stimulus: usize, pub elapsed_ticks: u64 }

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Timed<E> { pub event: E, pub landing: Landing }

/// A pair's content comparison of two events at the same index. Comparisons run in index order, so state such as a
/// renaming can span the sequence.
pub trait EventLaw {
    type Event;
    type Difference;
    fn compare(&mut self, reference: &Self::Event, subject: &Self::Event) -> Option<Self::Difference>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SequenceRole { Reference, Subject }

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "law", rename_all = "kebab-case")]
pub enum SequenceFinding<D> {
    /// The first index whose events differ in content; later indices are not compared on content.
    Content { index: usize, difference: D },
    Count { reference: usize, subject: usize },
    /// An event followed a different stimulus in the two roles.
    Stimulus { index: usize, reference: usize, subject: usize },
    BeyondBound { index: usize, #[serde(serialize_with = "integer")] slip: i128, bound: u64 },
    /// The fitted latency change across the sequence exceeds one guest-clock period.
    Growing { #[serde(serialize_with = "integer")] change_ticks: i128, period_ticks: u64 },
    TrendOutOfRange,
    InvalidPeriod,
    LandingOrder { role: SequenceRole, index: usize, previous: Landing, current: Landing },
}

/// `slips` are the subject's landing period minus the reference's, per paired event.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct SequenceComparison<D> {
    pub events: usize,
    #[serde(serialize_with = "integers")] pub slips: Vec<i128>,
    #[serde(serialize_with = "integers")] pub latency_slips_ticks: Vec<i128>,
    pub findings: Vec<SequenceFinding<D>>,
}

impl<D> SequenceComparison<D> {
    pub fn equal(&self) -> bool { self.findings.is_empty() }
    pub fn largest_slip(&self) -> u64 {
        // Each magnitude is the difference between two u64 clock readings.
        self.slips.iter().map(|slip| slip.unsigned_abs() as u64).max().unwrap_or(0)
    }
    pub fn timing_admitted(&self) -> bool {
        !self.findings.iter().any(|finding| matches!(finding, SequenceFinding::InvalidPeriod | SequenceFinding::LandingOrder { .. }))
    }
}

pub fn compare<L: EventLaw>(law: &mut L, reference: &[Timed<L::Event>], subject: &[Timed<L::Event>], bound: u64,
    period_ticks: u64) -> SequenceComparison<L::Difference> {
    let mut findings = Vec::new();
    if period_ticks == 0 { findings.push(SequenceFinding::InvalidPeriod); }
    for (role, events) in [(SequenceRole::Reference, reference), (SequenceRole::Subject, subject)] {
        if let Some((index, pair)) = events.windows(2).enumerate().find(|(_, pair)| pair[0].landing > pair[1].landing) {
            findings.push(SequenceFinding::LandingOrder { role, index: index + 1,
                previous: pair[0].landing, current: pair[1].landing });
        }
    }
    if !findings.is_empty() {
        return SequenceComparison { events: reference.len().min(subject.len()),
            slips: Vec::new(), latency_slips_ticks: Vec::new(), findings };
    }
    if let Some((index, difference)) = reference.iter().zip(subject).enumerate()
        .find_map(|(index, (left, right))| law.compare(&left.event, &right.event).map(|difference| (index, difference))) {
        findings.push(SequenceFinding::Content { index, difference });
    }
    if reference.len() != subject.len() { findings.push(SequenceFinding::Count { reference: reference.len(), subject: subject.len() }); }
    let slips: Vec<i128> = reference.iter().zip(subject)
        .map(|(left, right)| i128::from(right.landing.elapsed_ticks / period_ticks) - i128::from(left.landing.elapsed_ticks / period_ticks)).collect();
    for (index, (left, right)) in reference.iter().zip(subject).enumerate() {
        if left.landing.stimulus != right.landing.stimulus {
            findings.push(SequenceFinding::Stimulus { index, reference: left.landing.stimulus, subject: right.landing.stimulus });
        }
        if slips[index].unsigned_abs() > u128::from(bound) { findings.push(SequenceFinding::BeyondBound { index, slip: slips[index], bound }); }
    }
    let latency_slips_ticks: Vec<i128> = reference.iter().zip(subject)
        .map(|(left, right)| i128::from(right.landing.elapsed_ticks) - i128::from(left.landing.elapsed_ticks)).collect();
    // Least-squares latency trend over the full index range, using exact integer arithmetic
    // so a change of exactly one period remains inside the boundary.
    let n = latency_slips_ticks.len() as i128;
    if n > 1 && findings.is_empty() {
        let change = latency_slips_ticks.iter().enumerate().try_fold(0i128, |sum, (i, slip)|
            sum.checked_add((2 * i as i128 - n + 1).checked_mul(*slip)?)).and_then(|sum| sum.checked_mul(6));
        match change {
            None => findings.push(SequenceFinding::TrendOutOfRange),
            Some(change) => {
                // Divide before testing the threshold; rounding outwards keeps the strict boundary exact.
                let variance = n as u128 * (n as u128 + 1);
                let magnitude = change.unsigned_abs().div_ceil(variance);
                if magnitude > u128::from(period_ticks) {
                    findings.push(SequenceFinding::Growing { change_ticks: change.signum() * magnitude as i128, period_ticks });
                }
            }
        }
    }
    SequenceComparison { events: reference.len().min(subject.len()), slips, latency_slips_ticks, findings }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compares events by equality; counts its comparisons.
    #[derive(Default)]
    struct Equality { compared: usize }

    impl EventLaw for Equality {
        type Event = char;
        type Difference = (char, char);
        fn compare(&mut self, reference: &char, subject: &char) -> Option<(char, char)> {
            self.compared += 1;
            (reference != subject).then_some((*reference, *subject))
        }
    }

    /// `events` as `(event, stimulus, period)`.
    fn timed(events: &[(char, usize, u64)]) -> Vec<Timed<char>> {
        events.iter().map(|(event, stimulus, period)| Timed { event: *event, landing: Landing { stimulus: *stimulus, elapsed_ticks: *period * 100 } }).collect()
    }

    fn compared(reference: &[(char, usize, u64)], subject: &[(char, usize, u64)], bound: u64) -> SequenceComparison<(char, char)> {
        compare(&mut Equality::default(), &timed(reference), &timed(subject), bound, 100)
    }

    #[test]
    fn the_same_events_slipping_within_the_bound_compare_equal() {
        let comparison = compared(&[('a', 0, 0), ('b', 1, 2), ('c', 2, 0)], &[('a', 0, 0), ('b', 1, 1), ('c', 2, 1)], 1);
        assert!(comparison.equal());
        assert_eq!(comparison.largest_slip(), 1);
        assert_eq!(comparison.slips, [0, -1, 1]);
    }

    #[test]
    fn a_constant_offset_compares_equal() {
        assert!(compared(&[('a', 0, 0), ('b', 0, 1), ('c', 0, 2)], &[('a', 0, 1), ('b', 0, 2), ('c', 0, 3)], 1).equal());
    }

    #[test]
    fn the_first_different_event_is_refused_and_ends_the_content_comparison() {
        let mut law = Equality::default();
        let comparison = compare(&mut law, &timed(&[('a', 0, 0), ('b', 0, 1), ('c', 0, 2)]), &timed(&[('a', 0, 0), ('x', 0, 1), ('y', 0, 2)]), 1, 100);
        assert_eq!(comparison.findings, [SequenceFinding::Content { index: 1, difference: ('b', 'x') }]);
        assert_eq!(law.compared, 2);
    }

    #[test]
    fn a_dropped_event_is_refused() {
        let comparison = compared(&[('a', 0, 0), ('b', 0, 1), ('c', 0, 2)], &[('a', 0, 0), ('c', 0, 2)], 1);
        assert!(comparison.findings.contains(&SequenceFinding::Content { index: 1, difference: ('b', 'c') }));
        assert!(comparison.findings.contains(&SequenceFinding::Count { reference: 3, subject: 2 }));
    }

    #[test]
    fn an_event_beyond_the_bound_is_refused_in_either_direction() {
        let late = compared(&[('a', 0, 0), ('b', 0, 1)], &[('a', 0, 0), ('b', 0, 3)], 1);
        assert_eq!(late.findings, [SequenceFinding::BeyondBound { index: 1, slip: 2, bound: 1 }]);
        let early = compared(&[('a', 0, 2)], &[('a', 0, 0)], 1);
        assert_eq!(early.findings, [SequenceFinding::BeyondBound { index: 0, slip: -2, bound: 1 }]);
    }

    #[test]
    fn a_growing_slip_is_refused_within_the_bound() {
        let comparison = compared(&[('a', 0, 0), ('b', 0, 1), ('c', 0, 2)], &[('a', 0, 0), ('b', 0, 2), ('c', 0, 4)], 2);
        assert_eq!(comparison.findings, [SequenceFinding::Growing { change_ticks: 200, period_ticks: 100 }]);
    }

    #[test]
    fn latency_growth_uses_the_continuous_tick_boundary_not_consecutive_period_counts() {
        let reference = timed(&[('a', 0, 0), ('b', 1, 0), ('c', 2, 0), ('d', 3, 0), ('e', 4, 0)]);
        let mut subject = reference.clone();
        // Plateau trend. The fitted change is exactly one period, then exceeds it.
        for (event, ticks) in subject.iter_mut().zip([0, 50, 50, 50, 125]) { event.landing.elapsed_ticks = ticks; }
        assert!(compare(&mut Equality::default(), &reference, &subject, 1, 100).equal());
        subject[4].landing.elapsed_ticks = 126;
        assert!(matches!(compare(&mut Equality::default(), &reference, &subject, 1, 100).findings.as_slice(),
            [SequenceFinding::Growing { .. }]));
    }

    #[test]
    fn signed_endpoint_differences_preserve_the_bound_and_json_values() {
        let event = |period| Timed { event: 'a', landing: Landing { stimulus: 0, elapsed_ticks: period } };
        let max = u64::MAX;
        let boundary = i64::MAX as u64;
        for (a, b, expected) in [(boundary, boundary+1, 1), (boundary+1, boundary, -1),
            (0, max, i128::from(max)), (max, 0, -i128::from(max))] {
            let compare_at = |bound| compare(&mut Equality::default(), &[event(a)], &[event(b)], bound, 1);
            let allowed = compare_at(max);
            assert!(allowed.equal());
            assert_eq!(allowed.largest_slip(), a.abs_diff(b));
            let rejected = compare_at(a.abs_diff(b) - 1);
            assert_eq!(rejected.findings, [SequenceFinding::BeyondBound { index: 0, slip: expected, bound: a.abs_diff(b)-1 }]);
            let wire = serde_json::to_value(&rejected).unwrap();
            for value in [&wire["slips"][0], &wire["latency_slips_ticks"][0], &wire["findings"][0]["slip"]] {
                if expected < i128::from(i64::MIN) { assert_eq!(value.as_str(), Some(expected.to_string().as_str())); }
                else { assert!(value.is_number()); assert_eq!(value.to_string(), expected.to_string()); }
            }
        }
    }

    #[test]
    fn fitted_change_outside_u64_is_reported_in_both_directions() {
        let event = |stimulus, elapsed_ticks| Timed { event: 'a', landing: Landing { stimulus, elapsed_ticks } };
        let (a, b) = ([event(0, u64::MAX), event(1, 0)], [event(0, 0), event(1, u64::MAX)]);
        for (left, right, sign) in [(&a, &b, 1), (&b, &a, -1)] {
            let fit = compare(&mut Equality::default(), left, right, u64::MAX, u64::MAX);
            let change = sign * 2 * i128::from(u64::MAX);
            assert_eq!(fit.findings, [SequenceFinding::Growing { change_ticks: change, period_ticks: u64::MAX }]);
            assert_eq!(serde_json::to_value(&fit).unwrap()["findings"][0]["change_ticks"], change.to_string());
        }
    }

    #[test]
    fn an_event_after_a_different_stimulus_is_refused() {
        let comparison = compared(&[('a', 0, 0), ('b', 1, 0)], &[('a', 0, 0), ('b', 0, 1)], 1);
        assert_eq!(comparison.findings, [SequenceFinding::Stimulus { index: 1, reference: 1, subject: 0 }]);
    }

    #[test]
    fn rejects_identical_nonmonotonic_timing_without_comparing_contents() {
        let reversed_stimulus = timed(&[('a', 1, 0), ('b', 0, 2)]);
        let reversed_elapsed = timed(&[('a', 1, 2), ('b', 1, 1)]);
        for events in [&reversed_stimulus, &reversed_elapsed] {
            let mut law = Equality::default();
            let compared = compare(&mut law, events, events, 1, 100);
            assert!(!compared.equal() && !compared.timing_admitted());
            assert_eq!(law.compared, 0);
            assert_eq!(compared.findings, [SequenceRole::Reference, SequenceRole::Subject].map(|role|
                SequenceFinding::LandingOrder { role, index: 1, previous: events[0].landing, current: events[1].landing }));
            assert!(compared.slips.is_empty() && compared.latency_slips_ticks.is_empty());
        }
    }

    #[test]
    fn zero_period_is_not_equality_even_for_empty_inputs() {
        let compared = compare(&mut Equality::default(), &[], &[], 1, 0);
        assert!(!compared.equal() && !compared.timing_admitted());
        assert_eq!(compared.findings, [SequenceFinding::InvalidPeriod]);
    }
}
