//! Compares two roles' sequences of guest events: content and order by index, timing as slip against a declared
//! bound. The event type and its content comparison come from the pair.

use serde::Serialize;

/// Where an event landed: the number of stimuli fired before it, and the periods of the pair's guest clock since
/// the last of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Landing { pub stimulus: usize, pub period: u64, pub elapsed_ticks: u64 }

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
    BeyondBound { index: usize, slip: i64, bound: u64 },
    /// The fitted latency change across the sequence exceeds one guest-clock period.
    Growing { change_ticks: i64, period_ticks: u64 },
}

/// `slips` are the subject's landing period minus the reference's, per paired event.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct SequenceComparison<D> { pub events: usize, pub slips: Vec<i64>, pub latency_slips_ticks: Vec<i64>, pub findings: Vec<SequenceFinding<D>> }

impl<D> SequenceComparison<D> {
    pub fn equal(&self) -> bool { self.findings.is_empty() }
    pub fn largest_slip(&self) -> u64 { self.slips.iter().map(|slip| slip.unsigned_abs()).max().unwrap_or(0) }
}

pub fn compare<L: EventLaw>(law: &mut L, reference: &[Timed<L::Event>], subject: &[Timed<L::Event>], bound: u64,
    period_ticks: u64) -> SequenceComparison<L::Difference> {
    let mut findings = Vec::new();
    if let Some((index, difference)) = reference.iter().zip(subject).enumerate()
        .find_map(|(index, (left, right))| law.compare(&left.event, &right.event).map(|difference| (index, difference))) {
        findings.push(SequenceFinding::Content { index, difference });
    }
    if reference.len() != subject.len() { findings.push(SequenceFinding::Count { reference: reference.len(), subject: subject.len() }); }
    let slips: Vec<i64> = reference.iter().zip(subject).map(|(left, right)| right.landing.period as i64 - left.landing.period as i64).collect();
    for (index, (left, right)) in reference.iter().zip(subject).enumerate() {
        if left.landing.stimulus != right.landing.stimulus {
            findings.push(SequenceFinding::Stimulus { index, reference: left.landing.stimulus, subject: right.landing.stimulus });
        }
        if slips[index].unsigned_abs() > bound { findings.push(SequenceFinding::BeyondBound { index, slip: slips[index], bound }); }
    }
    let latency_slips_ticks: Vec<i64> = reference.iter().zip(subject)
        .map(|(left, right)| right.landing.elapsed_ticks as i64 - left.landing.elapsed_ticks as i64).collect();
    // Least-squares latency trend over the full index range, using exact integer arithmetic
    // so a change of exactly one period remains inside the boundary.
    let n = latency_slips_ticks.len() as i128;
    if n > 1 && findings.is_empty() {
        let covariance: i128 = latency_slips_ticks.iter().enumerate()
            .map(|(i, slip)| (2 * i as i128 - n + 1) * i128::from(*slip)).sum();
        let variance = n * (n + 1);
        let change = 6 * covariance; // fitted slope times n-1, with denominator n*(n+1)
        if change.abs() > i128::from(period_ticks) * variance {
            let magnitude = (change.abs() + variance - 1) / variance;
            findings.push(SequenceFinding::Growing { change_ticks: (change.signum() * magnitude) as i64, period_ticks });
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
        events.iter().map(|(event, stimulus, period)| Timed { event: *event, landing: Landing { stimulus: *stimulus, period: *period, elapsed_ticks: *period * 100 } }).collect()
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
    fn an_event_after_a_different_stimulus_is_refused() {
        let comparison = compared(&[('a', 0, 0), ('b', 1, 0)], &[('a', 0, 0), ('b', 0, 1)], 1);
        assert_eq!(comparison.findings, [SequenceFinding::Stimulus { index: 1, reference: 1, subject: 0 }]);
    }
}
