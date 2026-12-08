//! Comparison of the optional normal model virtual display observation.
//! Separate from the guest pending-commit law: neither proves a physical latch
//! nor associates a model clock boundary with a particular guest commit.
use fujimod_emulator::board::virtual_presentations::{Evidence, Sample};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BoundPresentation {
    pub timing: String,
    pub scanout: String,
    pub evidence: Evidence,
}

pub type Observation = Result<Option<BoundPresentation>, String>;

pub fn decode_bound(bytes: &[u8], digest: &str) -> Result<BoundPresentation, String> {
    if crate::bridge::sha256(bytes) != digest { return Err("virtual presentation artifact digest differs".into()); }
    serde_json::from_slice(bytes).map_err(|error| format!("virtual presentation artifact: {error}"))
}

#[derive(Serialize)]
struct RoleSummary<'a> {
    status: &'static str,
    observed: Option<u64>,
    omitted: Option<u64>,
    rendered: Option<usize>,
    no_frame: Option<usize>,
    error: Option<String>,
    timing: Option<&'a str>,
    scanout: Option<&'a str>,
}

fn summarize<'a>(observation: &'a Observation, complete: bool, end_tick: Option<u64>) -> RoleSummary<'a> {
    let empty = |status, error| RoleSummary { status, observed: None, omitted: None, rendered: None,
        no_frame: None, error, timing: None, scanout: None };
    let bound = match observation {
        Ok(Some(bound)) => bound,
        Ok(None) => return empty("not-observed", None),
        Err(error) => return empty("incomplete", Some(error.clone())),
    };
    let evidence = &bound.evidence;
    let result = evidence.validate_complete().and_then(|()| {
        let mut observed_banks = std::collections::BTreeSet::new();
        if evidence.events.iter().any(|event| observed_banks.insert(event.boundary.instance) && event.boundary.model_frame != 1) {
            return Err("virtual presentation reset-origin prefix is missing".into());
        }
        if bound.timing.is_empty() || bound.scanout.is_empty() || bound.timing == bound.scanout
            || !complete || evidence.start_tick != 0 || Some(evidence.end_tick) != end_tick {
            Err("virtual presentation evidence does not cover a complete reset-origin route".into())
        } else { Ok(()) }
    });
    RoleSummary { status: if result.is_ok() { "complete" } else { "incomplete" },
        observed: Some(evidence.observed), omitted: Some(evidence.omitted),
        rendered: Some(evidence.events.iter().filter(|event| matches!(event.sample, Sample::Rendered { .. })).count()),
        no_frame: Some(evidence.events.iter().filter(|event| matches!(event.sample, Sample::NoFrame { .. })).count()),
        error: result.err(), timing: Some(&bound.timing), scanout: Some(&bound.scanout) }
}

/// The virtual observation can independently refuse, even when the guest
/// commit law compares equal. Preserve every event (including repeats and
/// no-plane observations); associate events only with strictly preceding
/// role-local input ticks, never an input tied to the event tick.
pub fn compare(reference: &Observation, subject: &Observation, comparable_scenario: bool,
    reference_route: (bool, Option<u64>, &[u64]), subject_route: (bool, Option<u64>, &[u64])) -> serde_json::Value {
    let left = summarize(reference, reference_route.0, reference_route.1);
    let right = summarize(subject, subject_route.0, subject_route.1);
    let mut status = "incomplete";
    let mut difference = None;
    if left.status == "not-observed" && right.status == "not-observed" { status = "not-observed"; }
    if left.status == "complete" && right.status == "complete" {
        let l = reference.as_ref().unwrap().as_ref().unwrap();
        let r = subject.as_ref().unwrap().as_ref().unwrap();
        status = "equal-content-and-epoch";
        let epoch = |ticks: &[u64], observed: u64| {
            if ticks.binary_search(&observed).is_ok() { None } else { Some(ticks.partition_point(|tick| *tick < observed)) }
        };
        if !comparable_scenario {
            difference = Some(serde_json::json!({"reason":"different-or-unadmitted-route"}));
        } else if reference_route.2.iter().any(|tick| Some(*tick) > reference_route.1) ||
            subject_route.2.iter().any(|tick| Some(*tick) > subject_route.1) {
            difference = Some(serde_json::json!({"reason":"route-input-outside-observation"}));
        } else if l.timing != r.timing || l.scanout != r.scanout {
            difference = Some(serde_json::json!({"reason":"different-model-node-bindings"}));
        } else if reference_route.2.windows(2).any(|pair| pair[0]>pair[1]) || subject_route.2.windows(2).any(|pair| pair[0]>pair[1]) {
            difference = Some(serde_json::json!({"reason":"unordered-role-inputs"}));
        } else {
            for (index, (a,b)) in l.evidence.events.iter().zip(&r.evidence.events).enumerate() {
                let (a_epoch,b_epoch) = (epoch(reference_route.2,a.observed_tick),epoch(subject_route.2,b.observed_tick));
                if a_epoch.is_none() || b_epoch.is_none() || a_epoch != b_epoch || a.boundary.instance != b.boundary.instance
                    || a.boundary.model_frame != b.boundary.model_frame || a.sample != b.sample {
                    difference = Some(serde_json::json!({"reason":"virtual-event-difference","index":index,
                        "reference_epoch":a_epoch,"subject_epoch":b_epoch,"reference":a,"subject":b}));
                    break;
                }
            }
            if difference.is_none() && l.evidence.events.len() != r.evidence.events.len() {
                difference = Some(serde_json::json!({"reason":"virtual-event-count","reference":l.evidence.events.len(),"subject":r.evidence.events.len()}));
            }
        }
        if difference.is_some() { status = "refused"; }
        else if left.rendered == Some(0) && right.rendered == Some(0) { status = "no-rendered-output"; }
    }
    serde_json::json!({"schema":1,"status":status,
        "scope":"normal virtual phase-zero end-of-source-dispatch compositor content and input epoch, not timing equality, physical latch or guest commit correspondence",
        "reference":left,"subject":right,"difference":difference})
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_emulator::board::virtual_presentations::{Event, Incomplete};
    use fujimod_emulator_devices::bus::VirtualFrameBoundary;
    fn observations(ticks: &[u64], pixels: &str) -> Observation {
        let events = ticks.iter().enumerate().map(|(i,&tick)| Event { sequence: i as u64+1,
            boundary: VirtualFrameBoundary { instance:0, model_frame:i as i64+1,due_tick:tick as i64 },
            observed_tick: tick,
            sample: Sample::Rendered { width:1,height:1,rgb_bytes:3,rgb_sha256:pixels.repeat(64),
                frame_state_sha256:"a".repeat(64),controller_state_sha256:"b".repeat(64) } }).collect::<Vec<_>>();
        Ok(Some(BoundPresentation {timing:"timing".into(),scanout:"scanout".into(),evidence:Evidence{
            schema:1,timing_node:0,scanout_node:1,start_tick:0,end_tick:60,capacity:8,observed:events.len() as u64,
            omitted:0,invalidated:None,events}}))
    }
    #[test]
    fn role_local_exact_model_events_refuse_repeats_different_content_and_input_ties() {
        let a = observations(&[10,30],"c");
        let b = observations(&[11,31],"c");
        let route = (true,Some(60),&[20][..]);
        assert_eq!(compare(&a,&b,true,route,route)["status"],"equal-content-and-epoch");
        assert_eq!(compare(&a,&b,false,route,route)["status"],"refused");
        assert_eq!(compare(&a,&b,true,route,(true,Some(60),&[61]))["status"],"refused");
        let extra = observations(&[11,31,41],"c");
        assert_eq!(compare(&a,&extra,true,route,route)["difference"]["reason"],"virtual-event-count");
        let changed = observations(&[11,31],"d");
        assert_eq!(compare(&a,&changed,true,route,route)["status"],"refused");
        assert_eq!(compare(&a,&b,true,route,(true,Some(60),&[31]))["status"],"refused");
        assert_eq!(compare(&a,&b,true,route,(true,Some(60),&[40]))["status"],"refused");
    }
    #[test]
    fn missing_lost_invalid_and_partial_observation_cannot_qualify() {
        let a = observations(&[10,30],"c");
        let route = (true,Some(60),&[20][..]);
        assert_eq!(compare(&a,&Ok(None),true,route,route)["status"],"incomplete");
        assert_eq!(compare(&Ok(None),&Ok(None),true,route,route)["status"],"not-observed");
        assert_eq!(compare(&a,&a,true,route,(false,Some(60),&[20]))["status"],"incomplete");
        assert_eq!(compare(&a,&a,true,route,(true,Some(59),&[20]))["status"],"incomplete");
        let mut lost = observations(&[11,31],"c");
        lost.as_mut().unwrap().as_mut().unwrap().evidence.omitted=1;
        assert_eq!(compare(&a,&lost,true,route,route)["status"],"incomplete");
        let mut late = observations(&[11,31],"c");
        late.as_mut().unwrap().as_mut().unwrap().evidence.events[1].sample=Sample::Incomplete{reason:Incomplete::ClockMismatch};
        assert_eq!(compare(&a,&late,true,route,route)["status"],"incomplete");
        let mut missing = observations(&[11,31],"c");
        for event in &mut missing.as_mut().unwrap().as_mut().unwrap().evidence.events { event.boundary.model_frame += 1; }
        assert_eq!(compare(&a,&missing,true,route,route)["status"],"incomplete");
        let mut blank = observations(&[10,30],"c");
        for event in &mut blank.as_mut().unwrap().as_mut().unwrap().evidence.events {
            event.sample = Sample::NoFrame { controller_state_sha256: "b".repeat(64) };
        }
        assert_eq!(compare(&blank,&blank,true,route,route)["status"],"no-rendered-output");
        assert_eq!(compare(&blank,&a,true,route,route)["status"],"refused");
    }

    #[test]
    fn retained_virtual_artifact_must_match_its_role_receipt_digest() {
        let bound = observations(&[10],"c").unwrap().unwrap();
        let bytes = serde_json::to_vec(&bound).unwrap();
        let digest = crate::bridge::sha256(&bytes);
        assert_eq!(decode_bound(&bytes,&digest).unwrap().evidence,bound.evidence);
        assert!(decode_bound(&bytes,&"a".repeat(64)).is_err());
    }
}
