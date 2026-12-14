use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::modal_permit::CoreId;
use crate::provenance::Guest;

const VIEWS: [u32; 2] = [0, 0x4000_0000];

#[derive(Clone, Copy)]
pub(crate) struct Route {
    pub(crate) core: CoreId,
    pub(crate) branch: Guest,
    pub(crate) target: Guest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RetainedProbePhase {
    Startup,
    UsbActivation,
    Readout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Point {
    pub(super) pc: Guest,
    #[serde(serialize_with = "serialize_core")]
    pub(super) core: CoreId,
    pub(super) retired: u64,
    pub(super) tick: u64,
}

fn serialize_core<S: serde::Serializer>(core: &CoreId, serializer: S) -> Result<S::Ok, S::Error> {
    core.0.serialize(serializer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum RefusalKind {
    InvalidCore,
    UnexpectedBranch,
    WrongTarget,
    WrongContinuation,
    HitLimit,
    CounterExhausted,
}

#[derive(Debug, Serialize)]
struct FirstRefusal {
    #[serde(flatten)]
    point: Point,
    phase: RetainedProbePhase,
    reason: RefusalKind,
}

#[derive(Default, Debug, Serialize)]
struct Counts {
    inside: u64,
    outside: u64,
    retained: u64,
}

#[derive(Debug, Serialize)]
struct Open {
    route: usize,
    branch: Point,
    target: Guest,
    continuation: Guest,
    entered: Option<Point>,
}

#[derive(Debug, Serialize)]
struct Closed {
    branch: Point,
    entered: Point,
    returned: Point,
}

pub(super) struct Scope {
    conditional: BTreeSet<u32>,
    branches: BTreeMap<u32, usize>,
    continuations: BTreeSet<u32>,
    routes: Vec<Route>,
    opened: [Option<Open>; 2],
    completed: Vec<Option<Closed>>,
    counts: BTreeMap<u32, [Counts; 2]>,
    first_refusal: Option<FirstRefusal>,
    phase: RetainedProbePhase,
}

#[derive(Serialize)]
pub(super) struct Summary<'a> {
    phase: RetainedProbePhase,
    open: &'a [Option<Open>; 2],
    completed: &'a [Option<Closed>],
    sites: &'a BTreeMap<u32, [Counts; 2]>,
    first_refused: Option<&'a FirstRefusal>,
    hit_limit: usize,
    total_retained: usize,
}

impl Scope {
    pub(super) fn new(routes: Vec<Route>, conditional: BTreeSet<u32>) -> Result<Self, String> {
        let mut branches = BTreeMap::new();
        let mut continuations = BTreeSet::new();
        for (index, route) in routes.iter().enumerate() {
            if route.core.0 >= 2 || route.branch.0 & 0xc000_0003 != 0 || route.branch.0 == 0x3fff_fffc
                || route.target.0 & 0xc000_0003 != 0 {
                return Err("invalid retained-probe route".into());
            }
            for view in VIEWS {
                let branch = route.branch.0 | view;
                if branches.insert(branch, index).is_some() || !continuations.insert(branch + 4) {
                    return Err("duplicate retained-probe route".into());
                }
            }
        }
        if routes.is_empty() || branches.keys().any(|pc| continuations.contains(pc)) {
            return Err("invalid retained-probe boundaries".into());
        }
        let completed = (0..routes.len()).map(|_| None).collect();
        Ok(Self {
            conditional, branches, continuations, routes, opened: [None, None], completed,
            counts: BTreeMap::new(), first_refusal: None, phase: RetainedProbePhase::Startup,
        })
    }

    pub(super) fn observe(&mut self, point: Point, probe: bool, used: usize, limit: usize) -> Result<bool, String> {
        let core = point.core.0;
        if core >= self.opened.len() {
            return self.refuse(point, RefusalKind::InvalidCore);
        }
        let decision = self.visit(point, core);
        let inside = decision.as_ref().copied().unwrap_or(self.opened[core].is_some());
        if probe {
            let count = &mut self.counts.entry(point.pc.0).or_default()[core];
            let total = if inside { &mut count.inside } else { &mut count.outside };
            let Some(next) = total.checked_add(1) else { return self.refuse(point, RefusalKind::CounterExhausted); };
            *total = next;
        }
        if let Err(reason) = decision { return self.refuse(point, reason); }
        let kept = probe && (inside || !self.conditional.contains(&point.pc.0));
        if kept && used >= limit { return self.refuse(point, RefusalKind::HitLimit); }
        Ok(kept || !probe)
    }

    fn visit(&mut self, point: Point, core: usize) -> Result<bool, RefusalKind> {
        let pc = point.pc.0;
        if let Some(&index) = self.branches.get(&pc) {
            let route = self.routes[index];
            if route.core != point.core || self.opened[core].is_some() || self.completed[index].is_some() {
                return Err(RefusalKind::UnexpectedBranch);
            }
            self.opened[core] = Some(Open {
                route: index,
                branch: point,
                target: Guest(route.target.0 | (pc & VIEWS[1])),
                continuation: Guest(pc + 4),
                entered: None,
            });
            return Ok(true);
        }
        let continuation = self.continuations.contains(&pc);
        let Some(open) = &mut self.opened[core] else {
            return if continuation { Err(RefusalKind::WrongContinuation) } else { Ok(false) };
        };
        match (open.entered, continuation) {
            (None, _) => {
                if point.pc != open.target || open.branch.retired.checked_add(1) != Some(point.retired) {
                    return Err(RefusalKind::WrongTarget);
                }
                open.entered = Some(point);
            }
            (Some(entered), true) => {
                if point.pc != open.continuation || point.retired <= entered.retired || point.tick < entered.tick {
                    return Err(RefusalKind::WrongContinuation);
                }
                self.completed[open.route] = Some(Closed { branch: open.branch, entered, returned: point });
                self.opened[core] = None;
            }
            (Some(_), false) => {}
        }
        Ok(true)
    }

    pub(super) fn retained(&mut self, point: Point) -> Result<(), String> {
        let kept = &mut self.counts.get_mut(&point.pc.0).ok_or("retained-probe hit was not counted")?[point.core.0].retained;
        if let Some(next) = kept.checked_add(1) {
            *kept = next;
            Ok(())
        } else {
            self.refuse(point, RefusalKind::CounterExhausted)
        }
    }

    fn refuse<T>(&mut self, point: Point, reason: RefusalKind) -> Result<T, String> {
        self.first_refusal.get_or_insert(FirstRefusal { point, phase: self.phase, reason });
        Err(match reason {
            RefusalKind::InvalidCore => "retained-probe event has an invalid core",
            RefusalKind::UnexpectedBranch => "retained-probe branch overlaps, repeats or runs on the wrong core",
            RefusalKind::WrongTarget => "retained-probe branch did not enter its exact next instruction",
            RefusalKind::WrongContinuation => "retained-probe continuation is stale or does not match its branch",
            RefusalKind::HitLimit => "trace hit limit reached",
            RefusalKind::CounterExhausted => "retained-probe counter exhausted",
        }.into())
    }

    pub(super) fn require_closed(&self) -> Result<(), String> {
        if self.first_refusal.is_some() || self.opened.iter().any(Option::is_some) || self.completed.iter().any(Option::is_none) {
            return Err("retained-probe scope did not close every admitted branch and continuation".into());
        }
        Ok(())
    }

    pub(super) fn advance(&mut self, phase: RetainedProbePhase) -> Result<(), String> {
        self.require_closed()?;
        if !matches!((self.phase, phase), (RetainedProbePhase::Startup, RetainedProbePhase::UsbActivation) | (RetainedProbePhase::UsbActivation, RetainedProbePhase::Readout)) {
            return Err("retained-probe phase is out of order".into());
        }
        self.phase = phase;
        Ok(())
    }

    pub(super) fn summary(&self, total_retained: usize, hit_limit: usize) -> Summary<'_> {
        Summary { phase: self.phase, open: &self.opened, completed: &self.completed, sites: &self.counts,
            first_refused: self.first_refusal.as_ref(), hit_limit, total_retained }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope::new(vec![
            Route { core: CoreId(0), branch: Guest(0x100), target: Guest(0x800) },
            Route { core: CoreId(1), branch: Guest(0x200), target: Guest(0x800) },
        ], [0xffff0018, 0x40001000].into_iter().collect()).unwrap()
    }

    fn point(core: usize, pc: u32, retired: u64) -> Point {
        Point { core: CoreId(core), pc: Guest(pc), retired, tick: 12 * retired }
    }

    fn capture(scope: &mut Scope, point: Point, used: &mut usize, limit: usize) -> Result<bool, String> {
        if !scope.observe(point, true, *used, limit)? { return Ok(false); }
        scope.retained(point)?;
        *used += 1;
        Ok(true)
    }

    #[test]
    fn interleaved_cores_keep_exception_and_alias_evidence_only_inside_their_own_splice() {
        let mut scope = scope();
        let mut used = 0;
        let events = [
            (point(0, 0x40000100, 10), true),
            (point(1, 0xffff0018, 5), false),
            (point(0, 0x40000800, 11), true),
            (point(1, 0x200, 9), true),
            (point(1, 0x800, 10), true),
            (point(0, 0x40001000, 17), true),
            (point(0, 0xffff0018, 18), true),
            (point(1, 0x204, 11), true),
            (point(1, 0x40001000, 12), false),
            (point(0, 0x40000104, 21), true),
        ];
        for (event, keep) in events { assert_eq!(capture(&mut scope, event, &mut used, 16), Ok(keep)); }
        scope.advance(RetainedProbePhase::UsbActivation).unwrap();
        scope.advance(RetainedProbePhase::Readout).unwrap();
        let report = serde_json::to_value(scope.summary(used, 16)).unwrap();
        assert_eq!(report["completed"][0]["returned"]["pc"], 0x40000104);
        assert_eq!(report["completed"][1]["entered"]["pc"], 0x800);
        assert_eq!(report["sites"][0xffff0018u32.to_string()][0], serde_json::json!({"inside":1,"outside":0,"retained":1}));
        assert_eq!(report["sites"][0xffff0018u32.to_string()][1], serde_json::json!({"inside":0,"outside":1,"retained":0}));
    }

    #[test]
    fn outside_volume_leaves_room_for_an_always_on_probe_but_real_in_scope_overflow_is_reported() {
        let mut scope = scope();
        let mut used = 0;
        for retired in 0..20000 {
            assert_eq!(capture(&mut scope, point(0, 0xffff0018, retired), &mut used, 3), Ok(false));
        }
        for event in [point(1, 0x500, 20000), point(0, 0x100, 20001), point(0, 0x800, 20002)] {
            assert_eq!(capture(&mut scope, event, &mut used, 3), Ok(true));
        }
        assert_eq!(capture(&mut scope, point(1, 0xffff0018, 20003), &mut used, 3), Ok(false));
        assert!(capture(&mut scope, point(0, 0xffff0018, 20003), &mut used, 3).is_err());
        let report = serde_json::to_value(scope.summary(used, 3)).unwrap();
        assert_eq!(report["first_refused"], serde_json::json!({
            "reason":"hit-limit","phase":"startup","pc":0xffff0018u32,"core":0,"retired":20003,"tick":240036,
        }));
        assert_eq!(report["sites"][0xffff0018u32.to_string()][0], serde_json::json!({"inside":1,"outside":20000,"retained":0}));
        assert_eq!(report["open"][0]["entered"]["retired"], 20002);
    }

    #[test]
    fn missing_overlap_wrong_core_wrong_alias_wrong_target_and_stale_continuations_fail_closed() {
        let branch = point(0, 0x100, 10);
        let entry = point(0, 0x800, 11);
        let cases = [
            (vec![point(1, 0x100, 10)], "unexpected-branch"),
            (vec![branch, point(0, 0xffff0018, 11)], "wrong-target"),
            (vec![branch, point(0, 0x800, 12)], "wrong-target"),
            (vec![branch, entry, point(0, 0x100, 12)], "unexpected-branch"),
            (vec![branch, entry, point(0, 0x40000104, 12)], "wrong-continuation"),
            (vec![branch, entry, point(0, 0x104, 11)], "wrong-continuation"),
            (vec![branch, entry, point(1, 0x104, 12)], "wrong-continuation"),
            (vec![point(0, 0x104, 12)], "wrong-continuation"),
            (vec![branch, entry, point(0, 0x104, 12), point(0, 0x104, 13)], "wrong-continuation"),
        ];
        for (events, reason) in cases {
            let mut scope = scope();
            let mut used = 0;
            let (&last, prior) = events.split_last().unwrap();
            for &event in prior { assert_eq!(capture(&mut scope, event, &mut used, 16), Ok(true)); }
            assert!(capture(&mut scope, last, &mut used, 16).is_err());
            let report = serde_json::to_value(scope.summary(used, 16)).unwrap();
            assert_eq!(report["first_refused"]["reason"], reason);
            assert_eq!(report["first_refused"]["pc"], last.pc.0);
            assert!(scope.advance(RetainedProbePhase::UsbActivation).is_err());
        }
        for prefix in [vec![branch], vec![branch, entry]] {
            let mut scope = scope();
            let mut used = 0;
            for event in prefix { assert_eq!(capture(&mut scope, event, &mut used, 16), Ok(true)); }
            assert!(scope.advance(RetainedProbePhase::UsbActivation).is_err());
            let report = serde_json::to_value(scope.summary(used, 16)).unwrap();
            assert_eq!(report["open"][0]["branch"]["pc"], 0x100);
        }
    }
}
