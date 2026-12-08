//! Compares two roles' sequences of guest events: content and order by index, timing as slip against a declared
//! bound. The event type and its content comparison come from the pair.

use serde::Serialize;

/// Where an event landed: the number of stimuli fired before it, and the periods of the pair's guest clock since
/// the last of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Landing { pub stimulus: usize, pub period: u64 }

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Timed<E> { pub event: E, pub landing: Landing }

/// A pair's content comparison of two events at the same index. Comparisons run in index order, so state such as a
/// renaming can span the sequence.
pub trait EventLaw {
    type Event;
    type Difference;
    fn compare(&mut self, reference: &Self::Event, subject: &Self::Event) -> Option<Self::Difference>;
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "law", rename_all = "kebab-case")]
pub enum SequenceFinding<D> {
    /// The first index whose events differ in content; later indices are not compared on content.
    Content { index: usize, difference: D },
    Count { reference: usize, subject: usize },
    /// An event followed a different stimulus in the two roles.
    Stimulus { index: usize, reference: usize, subject: usize },
    BeyondBound { index: usize, slip: i128, bound: u64 },
    /// The slip rose at two consecutive events.
    Growing { index: usize, slips: [i128; 3] },
}

/// `slips` are the subject's landing period minus the reference's, per paired event.
/// A difference between two u64 periods needs the full signed range of i128.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct SequenceComparison<D> { pub events: usize, pub slips: Vec<i128>, pub findings: Vec<SequenceFinding<D>> }

impl<D> SequenceComparison<D> {
    pub fn equal(&self) -> bool { self.findings.is_empty() }
    pub fn largest_slip(&self) -> u64 { self.slips.iter().map(|slip| slip.unsigned_abs() as u64).max().unwrap_or(0) }
}

pub fn compare<L: EventLaw>(law: &mut L, reference: &[Timed<L::Event>], subject: &[Timed<L::Event>], bound: u64) -> SequenceComparison<L::Difference> {
    let mut findings = Vec::new();
    if let Some((index, difference)) = reference.iter().zip(subject).enumerate()
        .find_map(|(index, (left, right))| law.compare(&left.event, &right.event).map(|difference| (index, difference))) {
        findings.push(SequenceFinding::Content { index, difference });
    }
    if reference.len() != subject.len() { findings.push(SequenceFinding::Count { reference: reference.len(), subject: subject.len() }); }
    let slips: Vec<i128> = reference.iter().zip(subject).map(|(left, right)| i128::from(right.landing.period) - i128::from(left.landing.period)).collect();
    for (index, (left, right)) in reference.iter().zip(subject).enumerate() {
        if left.landing.stimulus != right.landing.stimulus {
            findings.push(SequenceFinding::Stimulus { index, reference: left.landing.stimulus, subject: right.landing.stimulus });
        }
        if slips[index].unsigned_abs() > u128::from(bound) { findings.push(SequenceFinding::BeyondBound { index, slip: slips[index], bound }); }
    }
    if let Some(index) = (2..slips.len()).find(|index| slips[index - 2] < slips[index - 1] && slips[index - 1] < slips[*index]) {
        findings.push(SequenceFinding::Growing { index, slips: [slips[index - 2], slips[index - 1], slips[index]] });
    }
    SequenceComparison { events: reference.len().min(subject.len()), slips, findings }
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
        events.iter().map(|(event, stimulus, period)| Timed { event: *event, landing: Landing { stimulus: *stimulus, period: *period } }).collect()
    }

    fn compared(reference: &[(char, usize, u64)], subject: &[(char, usize, u64)], bound: u64) -> SequenceComparison<(char, char)> {
        compare(&mut Equality::default(), &timed(reference), &timed(subject), bound)
    }

    #[test]
    fn the_same_events_slipping_within_the_bound_compare_equal() {
        let comparison = compared(&[('a', 0, 0), ('b', 1, 2), ('c', 2, 0)], &[('a', 0, 1), ('b', 1, 1), ('c', 2, 0)], 1);
        assert!(comparison.equal());
        assert_eq!(comparison.largest_slip(), 1);
        assert_eq!(comparison.slips, [1, -1, 0]);
    }

    #[test]
    fn a_constant_offset_compares_equal() {
        assert!(compared(&[('a', 0, 0), ('b', 0, 1), ('c', 0, 2)], &[('a', 0, 1), ('b', 0, 2), ('c', 0, 3)], 1).equal());
    }

    #[test]
    fn the_first_different_event_is_refused_and_ends_the_content_comparison() {
        let mut law = Equality::default();
        let comparison = compare(&mut law, &timed(&[('a', 0, 0), ('b', 0, 1), ('c', 0, 2)]), &timed(&[('a', 0, 0), ('x', 0, 1), ('y', 0, 2)]), 1);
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
        assert_eq!(comparison.findings, [SequenceFinding::Growing { index: 2, slips: [0, 1, 2] }]);
    }

    #[test]
    fn an_event_after_a_different_stimulus_is_refused() {
        let comparison = compared(&[('a', 0, 0), ('b', 1, 0)], &[('a', 0, 0), ('b', 0, 1)], 1);
        assert_eq!(comparison.findings, [SequenceFinding::Stimulus { index: 1, reference: 1, subject: 0 }]);
    }

    #[test]
    fn full_width_periods_preserve_signed_order_bounds_and_exact_json() {
        let max = u64::MAX;
        let exact = i128::from(max);
        let reference = [('a', 0, max), ('b', 0, max), ('c', 0, 0)];
        let subject = [('a', 0, 0), ('b', 0, max), ('c', 0, max)];
        let comparison = compared(&reference, &subject, max - 1);
        assert_eq!(comparison.slips, [-exact, 0, exact]);
        assert_eq!(comparison.largest_slip(), max);
        assert_eq!(comparison.findings, [
            SequenceFinding::BeyondBound { index: 0, slip: -exact, bound: max - 1 },
            SequenceFinding::BeyondBound { index: 2, slip: exact, bound: max - 1 },
            SequenceFinding::Growing { index: 2, slips: [-exact, 0, exact] },
        ]);
        let report = serde_json::json!({"sequence": comparison, "largest_slip": comparison.largest_slip()});
        let parsed: serde_json::Value = serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(parsed["largest_slip"].as_u64(), Some(max));
        for (index, expected) in [-exact, 0, exact].into_iter().enumerate() {
            assert_eq!(parsed["sequence"]["slips"][index].as_number().unwrap().to_string(), expected.to_string());
            assert_eq!(parsed["sequence"]["findings"][2]["slips"][index].as_number().unwrap().to_string(), expected.to_string());
        }
        assert_eq!(parsed["sequence"]["findings"][0]["slip"].as_number().unwrap().to_string(), (-exact).to_string());
        assert_eq!(parsed["sequence"]["findings"][1]["slip"].as_u64(), Some(max));
        assert!(compared(&[('a', 0, max)], &[('a', 0, 0)], max).equal());
        assert_eq!(compared(&[('a', 0, max - 1)], &[('a', 0, max)], 0).slips, [1]);
    }
}
