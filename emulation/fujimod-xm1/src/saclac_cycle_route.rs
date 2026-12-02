use super::saclac_interface::Event;
use super::{Address, Binding, Origin, parse_hex, require};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU8;

const SHIFT_LIMIT: u8 = 3;
const ENABLE_PASSES: [Pass; 4] = [Pass::One, Pass::Two, Pass::Three, Pass::One];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "u8", into = "u8")]
pub(super) enum Pass { Idle, One, Two, Three }

impl TryFrom<u8> for Pass {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Idle),
            1 => Ok(Self::One),
            2 => Ok(Self::Two),
            3 => Ok(Self::Three),
            _ => Err("Root cycle route: auxiliary pass is outside 0..=3"),
        }
    }
}

impl From<Pass> for u8 {
    fn from(pass: Pass) -> Self { pass as u8 }
}

#[derive(Deserialize)]
struct Document {
    schema: u32,
    wake_callback: String,
    start_pass: Pass,
    hold_cycles: NonZeroU8,
    window_cycles: NonZeroU8,
    timeout_ticks: u64,
    images: Vec<ImageDocument>,
}

#[derive(Deserialize)]
struct ImageDocument { sha256: String, enable: String, pass: String }

#[derive(Clone, Copy, Debug, Serialize)]
struct PassSample { at: Origin, stored: Pass, submitted: Pass }

#[derive(Default, Serialize)]
struct EnableSequence {
    enable: Option<Origin>,
    first_acquisition_completion: Option<Origin>,
    passes: Vec<PassSample>,
    selection: Option<Origin>,
}

impl EnableSequence {
    fn check(&self) -> Result<(), String> {
        require(self.enable.is_some() && self.first_acquisition_completion.is_some(),
            "Root cycle route: no acquisition completion before the first auxiliary submit since enable")?;
        require(self.passes.iter().map(|sample| (sample.stored, sample.submitted))
            .eq(ENABLE_PASSES.map(|pass| (pass, pass))), "Root cycle route: auxiliary passes since enable are not 1, 2, 3, 1")?;
        require(self.selection.is_some_and(|selection|
            self.passes[2].at.instructions < selection.instructions && selection.instructions < self.passes[3].at.instructions),
            "Root cycle route: first selection is not between storing pass 3 and wrapping to pass 1")
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct Start {
    pub(super) at: Origin,
    shift: u8,
    bank: Address,
    pass: Pass,
}

#[derive(Default, Serialize)]
pub(super) struct Witness {
    pub(super) start: Option<Start>,
    pub(super) release: Option<Origin>,
    pub(super) end: Option<Origin>,
    completed_cycles: u8,
    sequence: EnableSequence,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Edge { Continue, Start, End }

pub(super) struct CycleRoute {
    pub(super) wake_callback: Address,
    pub(super) enable_entry: Address,
    pub(super) pass_address: Address,
    pub(super) timeout_ticks: u64,
    pub(super) witness: Witness,
    start_pass: Pass,
    hold_cycles: u8,
    window_cycles: u8,
    skipped: u8,
}

impl CycleRoute {
    pub(super) fn parse(bytes: &[u8], binding: &Binding) -> Result<Self, String> {
        let doc: Document = serde_json::from_slice(bytes).map_err(|error| format!("Root cycle route: {error}"))?;
        require(doc.schema == 1, "Root cycle route: unsupported schema")?;
        require(doc.hold_cycles < doc.window_cycles && doc.timeout_ticks > 0, "Root cycle route: invalid bounds")?;
        let mut matches = doc.images.iter().filter(|image| image.sha256 == binding.sha256);
        let image = matches.next().ok_or("Root cycle route: no pass binding for this DAT")?;
        require(matches.next().is_none(), "Root cycle route: repeated DAT binding")?;
        let wake_callback = Address(parse_hex(&doc.wake_callback)?);
        let enable_entry = Address(parse_hex(&image.enable)?);
        require(wake_callback.0 % 4 == 0 && enable_entry.0 % 4 == 0, "Root cycle route: unaligned probe")?;
        Ok(Self {
            wake_callback, enable_entry, pass_address: Address(parse_hex(&image.pass)?), timeout_ticks: doc.timeout_ticks,
            start_pass: doc.start_pass, hold_cycles: doc.hold_cycles.get(), window_cycles: doc.window_cycles.get(),
            witness: Witness::default(), skipped: 0,
        })
    }

    pub(super) fn enable(&mut self, at: Origin) {
        if self.witness.start.is_none() {
            self.witness.sequence = EnableSequence { enable: Some(at), ..EnableSequence::default() };
        }
    }

    pub(super) fn require_started(&self) -> Result<(), String> {
        require(self.witness.start.is_some(), "Root cycle route: no eligible cycle before the deadline")
    }

    pub(super) fn interface(&mut self, at: Origin, event: &Event, read_pass: impl FnOnce() -> Result<Pass, String>) -> Result<(), String> {
        let sequence = &mut self.witness.sequence;
        if self.witness.start.is_some() || sequence.enable.is_none() { return Ok(()); }
        match event {
            Event::QueueIn { sender: 45, operation: 0x3b87, .. } if sequence.passes.is_empty() => {
                sequence.first_acquisition_completion.get_or_insert(at);
            }
            Event::PeerRequest { queue: 45, operation: 0x3d02, payload } if sequence.passes.len() < ENABLE_PASSES.len() => {
                let submitted = Pass::try_from(*payload.get(4).ok_or("Root cycle route: auxiliary request has no pass")?)?;
                sequence.passes.push(PassSample { at, stored: read_pass()?, submitted });
            }
            Event::PeerRequest { queue: 45, operation: 0x3d01, .. } => {
                sequence.selection.get_or_insert(at);
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn boundary(&mut self, at: Origin, bank: Address, anchor_bank: Address,
        read_pass: impl FnOnce() -> Result<Pass, String>) -> Result<Edge, String> {
        if self.witness.start.is_none() {
            require(self.skipped < SHIFT_LIMIT, "Root cycle route: shift of three or more cycles")?;
            if bank == anchor_bank {
                let pass = read_pass()?;
                if pass == self.start_pass {
                    self.witness.sequence.check()?;
                    self.witness.start = Some(Start { at, shift: self.skipped, bank, pass });
                    return Ok(Edge::Start);
                }
            }
            self.skipped += 1;
        } else {
            self.witness.completed_cycles += 1;
            if self.witness.completed_cycles == self.hold_cycles { self.witness.release = Some(at); }
            if self.witness.completed_cycles == self.window_cycles {
                self.witness.end = Some(at);
                return Ok(Edge::End);
            }
        }
        Ok(Edge::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &[u8] = br#"{
        "schema":1,"wake_callback":"0x1000","start_pass":2,"hold_cycles":1,"window_cycles":2,"timeout_ticks":100,
        "images":[{"sha256":"s","enable":"0x2000","pass":"0x3000"},{"sha256":"o","enable":"0x2004","pass":"0x3004"}]
    }"#;
    const A: Address = Address(0x4000);
    const B: Address = Address(0x5000);

    fn at(instructions: u64) -> Origin { Origin { board_tick: instructions, instructions } }

    fn route(image: &str, passes: [Pass; 4], selection_after: usize) -> CycleRoute {
        let mut route = CycleRoute::parse(PLAN, &Binding { path: Default::default(), sha256: image.into() }).unwrap();
        route.enable(at(1));
        route.interface(at(2), &Event::QueueIn { sender: 45, operation: 0x3b87, payload: vec![] },
            || panic!("completion does not carry a pass")).unwrap();
        for (index, pass) in passes.into_iter().enumerate() {
            route.interface(at(3 + index as u64 * 2), &Event::PeerRequest { queue: 45, operation: 0x3d02, payload: vec![0, 0, 0, 0, pass.into()] },
                || Ok(pass)).unwrap();
            if index + 1 == selection_after {
                route.interface(at(4 + index as u64 * 2), &Event::PeerRequest { queue: 45, operation: 0x3d01, payload: vec![] },
                    || panic!("selection does not carry a pass")).unwrap();
            }
        }
        route
    }

    #[test]
    fn a_route_without_the_declared_start_refuses() {
        let mut route = route("o", ENABLE_PASSES, 3);
        assert_eq!(wake(&mut route, 11, A, Pass::One), Ok(Edge::Continue));
        assert_eq!(wake(&mut route, 13, B, Pass::Two), Ok(Edge::Continue));
        assert!(route.require_started().is_err());
    }

    fn wake(route: &mut CycleRoute, tick: u64, bank: Address, pass: Pass) -> Result<Edge, String> {
        route.boundary(at(tick), bank, A, || Ok(pass))
    }

    #[test]
    fn roles_select_the_first_cycle_with_the_declared_bank_and_pass() {
        let mut stock = route("s", ENABLE_PASSES, 3);
        let mut owned = route("o", ENABLE_PASSES, 3);
        assert_eq!(wake(&mut stock, 11, A, Pass::Two), Ok(Edge::Start));
        assert_eq!(wake(&mut owned, 19, A, Pass::Three), Ok(Edge::Continue));
        assert_eq!(wake(&mut owned, 21, B, Pass::Two), Ok(Edge::Continue));
        assert_eq!(wake(&mut owned, 23, A, Pass::Two), Ok(Edge::Start));
        assert_eq!(stock.witness.start.unwrap().shift, 0);
        assert_eq!(owned.witness.start.unwrap().shift, 2);
        assert_eq!(wake(&mut owned, 25, B, Pass::Three), Ok(Edge::Continue));
        assert_eq!(owned.witness.release, Some(at(25)));
        assert_eq!(wake(&mut owned, 27, A, Pass::One), Ok(Edge::End));
        assert_eq!(owned.witness.end, Some(at(27)));
    }

    #[test]
    fn wakes_within_one_publish_period_open_separate_cycles() {
        let mut route = route("s", ENABLE_PASSES, 3);
        assert_eq!(wake(&mut route, 11, A, Pass::Two), Ok(Edge::Start));
        assert_eq!(wake(&mut route, 12, A, Pass::Two), Ok(Edge::Continue));
        assert_eq!(route.witness.release, Some(at(12)));
        assert_eq!(wake(&mut route, 13, A, Pass::Three), Ok(Edge::End));
        assert_eq!(route.witness.end, Some(at(13)));
    }

    #[test]
    fn a_match_three_cycles_late_cannot_start_the_route() {
        let mut route = route("s", ENABLE_PASSES, 3);
        for tick in [11, 13, 15] { assert_eq!(wake(&mut route, tick, A, Pass::One), Ok(Edge::Continue)); }
        assert!(wake(&mut route, 17, A, Pass::Two).is_err());
        assert!(route.witness.start.is_none());
    }

    #[test]
    fn a_matched_start_does_not_hide_a_wrong_enable_sequence() {
        for (passes, selection_after) in [([Pass::Two, Pass::Three, Pass::One, Pass::Two], 3), (ENABLE_PASSES, 2)] {
            let mut route = route("o", passes, selection_after);
            assert!(wake(&mut route, 11, A, Pass::Two).is_err());
            assert!(route.witness.start.is_none());
        }
    }
}
