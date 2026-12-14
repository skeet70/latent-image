use super::{Machine, charger_execution as charger, charger_route::Profile, startup_dispatch_trace as trace};
use crate::bridge::sha256;
use crate::ff80::encode_hex;
use crate::modal_memory::FixedMemory;
use crate::modal_task::ValidatedTaskMemory;
use crate::provenance::Guest;
use crate::startup_dispatch_transcript::{self as transcript, ImageRole, Row, Transcript, WINDOWS, Wire};
use fujimod_emulator::board::factory::MemoryMap;
use fujimod_emulator::board::observation::{MemoryWatch, Records, ViewPolicy, WatchKinds, WatchRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const BANK_START: u32 = 0x00aca400;
const BANK_END: u32 = 0x00bf1a00;
const IDENTITY_OFFSET: usize = 0x520;
const IMMUTABLE_BYTES: usize = 0x540;
const RECORD_BYTES: usize = IDENTITY_OFFSET + transcript::WIRE_BYTES;
const IMMUTABLE_SHA256: &str = "a24016def5cfdc86a9af8a91057d61a5a0867270ae03b6d035981cfee9d589eb";
const PRELOAD_SHA256: &str = "25a5af90aab34ad4855e550646c28932b3f43646d84a4442e8b42b4bf5e01fd4";
const NO_CHARGE_IMMUTABLE_SHA256: &str = "7e7b078a1b7c8e0c09ca6de3a561518e0be911c198c180b0bcf034815b0a70f8";
const NO_CHARGE_PRELOAD_SHA256: &str = "77d4c8ca2f2199642ef72dd387b12e2b2295504913dd5e18832aed15083df313";
const PUBLICATIONS: [(u32, u32); 5] = [
    (0x69cdf8, 0xea10b588), (0x69ce18, 0xe30b2800), (0x69ce1c, 0xe3402022),
    (0x72b12c, 0xe30a3400), (0x72b130, 0xe34030ac),
];

fn snapshot(machine: &Machine, maps: &[MemoryMap], image: ImageRole) -> Result<[u8; RECORD_BYTES], String> {
    let memory = FixedMemory { session: &machine.session, maps };
    let mut record = [0; RECORD_BYTES];
    memory.read(Guest(BANK_START), &mut record).map_err(|error| format!("SD record view: {error:?}"))?;
    let expected = match image {
        ImageRole::StartupDispatch => IMMUTABLE_SHA256,
        ImageRole::NoCharge => NO_CHARGE_IMMUTABLE_SHA256,
    };
    if sha256(&record[..IMMUTABLE_BYTES]) != expected { return Err("SD immutable record differs".into()); }
    for (address, expected) in PUBLICATIONS {
        let mut bytes = [0; 4];
        memory.read(Guest(address), &mut bytes).map_err(|error| format!("SD publication {address:#x}: {error:?}"))?;
        if bytes != expected.to_le_bytes() { return Err(format!("SD publication differs at {address:#x}")); }
    }
    Ok(record)
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Source { CpuWrite, #[serde(other)] Other }

#[derive(Deserialize)]
struct Access { source: Source, core: Option<usize>, address: u32, physical: u32, size: u32, value: u32, before: [u8; 4], tick: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WordWrite { address: u32, value: u32, before: u32 }

fn row_writes(base: u32, row: &Row) -> [WordWrite; 6] {
    let address = base + row.sequence * 32;
    [
        WordWrite { address: address + 4, value: row.tag.raw(), before: 0 },
        WordWrite { address: address + 8, value: row.count, before: 0 },
        WordWrite { address: address + 12, value: row.a, before: 0 },
        WordWrite { address: address + 16, value: row.b, before: 0 },
        WordWrite { address, value: row.sequence, before: 0 },
        WordWrite { address: base, value: row.sequence, before: row.sequence - 1 },
    ]
}

#[derive(Default, Serialize)]
struct Attempts<'a> {
    per_lane: [usize; 2],
    first_forbidden: Option<&'a Value>,
    refusal: Option<&'static str>,
}

impl<'a> Attempts<'a> {
    fn compare(lanes: [&[Row]; 2], accesses: impl IntoIterator<Item = &'a Value>) -> Self {
        let lane_base = [WINDOWS[1].0, WINDOWS[4].0];
        let mut last_tick = [0; 2];
        let mut expected = std::array::from_fn::<_, 2, _>(|core| lanes[core].iter().flat_map(move |row| row_writes(lane_base[core], row)));
        let mut attempts = Self::default();
        for value in accesses {
            let matches = Access::deserialize(value).ok().and_then(|access| {
                let core = access.core.filter(|&core| core < 2)?;
                let expected = expected[core].next()?;
                if access.source != Source::CpuWrite || access.size != 4 || access.tick < last_tick[core]
                    || access.address != expected.address || access.physical != expected.address & 0x3fff_ffff
                    || access.value != expected.value || u32::from_le_bytes(access.before) != expected.before {
                    return None;
                }
                last_tick[core] = access.tick;
                Some(core)
            });
            match matches {
                Some(core) => attempts.per_lane[core] += 1,
                None => {
                    attempts.first_forbidden = Some(value);
                    attempts.refusal = Some("SD watch refused a protected access attempt");
                    return attempts;
                }
            }
        }
        if expected.iter_mut().any(|writes| writes.next().is_some()) {
            attempts.refusal = Some("SD watch did not witness every unique row and cursor write");
        }
        attempts
    }
}

fn require_quiet(records: &Records, cursor: usize) -> Result<(), String> {
    if let Some(violation) = records.violation() { return Err(format!("SD lease lost coverage: {violation}")); }
    if !records.rows_since(cursor)?.is_empty() { return Err("SD lease recorded an access after the paused cursor".into()); }
    Ok(())
}

fn snapshot_wire(record: &[u8; RECORD_BYTES]) -> &Wire {
    record[IDENTITY_OFFSET..].try_into().unwrap()
}

fn read_transcript(image: ImageRole, expected: &[u8; 32], wire: Option<&Wire>) -> Result<Transcript, String> {
    transcript::decode_for_role(image, expected, wire).map_err(|error| error.to_string())
}

struct Detached { wire: Wire, watch_cursor: usize, trace_cursor: usize }

pub(super) struct Dispatch {
    maps: Vec<MemoryMap>,
    image: ImageRole,
    charger: Option<Profile>,
    suffix: (u64, u64),
    identity: [u8; 32],
    trace_start: usize,
    detached: Option<Detached>,
    stock_pwm: Vec<charger::ProgramInterval>,
}

#[derive(Deserialize)]
struct ObservedSpan { physical: u64, size: u64 }

fn dispatcher_row(row: &Value, suffix: (u64, u64)) -> bool {
    let Ok(span) = ObservedSpan::deserialize(row) else { return true; };
    let overlaps = |start, end| span.physical < end && start < span.physical.saturating_add(span.size);
    overlaps(u64::from(BANK_START), u64::from(BANK_END)) || overlaps(suffix.0, suffix.1)
        || PUBLICATIONS.iter().any(|&(address, _)| overlaps(u64::from(address), u64::from(address) + 4))
}

impl Dispatch {
    pub(super) fn begin(machine: &mut Machine, suffix: (u64, u64), image: ImageRole, charger: Option<Profile>) -> Result<(Self, Box<MemoryWatch>), String> {
        let maps = crate::run::memory_maps(&machine.document)?;
        let preloaded = snapshot(machine, &maps, image)?;
        let expected = match image {
            ImageRole::StartupDispatch => PRELOAD_SHA256,
            ImageRole::NoCharge => NO_CHARGE_PRELOAD_SHA256,
        };
        if sha256(&preloaded) != expected || preloaded[IMMUTABLE_BYTES..].iter().any(|&byte| byte != 0) {
            return Err("SD reserved record differs from the exact preloaded artifact".into());
        }
        let identity = preloaded[IDENTITY_OFFSET..IMMUTABLE_BYTES].try_into().unwrap();
        let writes = |start: u32, end: u32| WatchRange { start: u64::from(start), end: u64::from(end), kinds: WatchKinds::WRITES };
        let mut ranges = vec![writes(BANK_START, BANK_END), WatchRange { start: suffix.0, end: suffix.1, kinds: WatchKinds::ALL }];
        ranges.extend(PUBLICATIONS.map(|(address, _)| writes(address, address + 4)));
        let limit = if charger.is_some() {
            ranges.extend(charger::watch_ranges());
            32768
        } else { 4096 };
        let lease = machine.session.board.memory_watch_begin_classified(ranges, limit, maps.clone(), ViewPolicy::Fixed)?;
        machine.traces.add_sites(&machine.session, trace::sites())?;
        machine.traces.stop_labels.retain(|label| !label.starts_with("sd-dispatch-"));
        machine.traces.arm_branch_targets(&machine.session, trace::branches(), trace::target_labels())?;
        machine.traces.fixed_stack_reads = Some(trace::stack_reads(maps.clone()));
        if charger.is_some() {
            let additions: std::collections::BTreeMap<_, _> = charger::sites().into_iter()
                .filter(|(pc, _)| !machine.traces.sites.contains_key(pc)).collect();
            let conditional = charger::conditional_sites().filter(|pc| additions.contains_key(pc)).collect();
            machine.traces.add_sites(&machine.session, additions)?;
            machine.traces.stop_labels.retain(|label| !label.starts_with("sd-no-charge-"));
            machine.traces.scope_retained_probes(charger::routes(), conditional)?;
            for (pc, reads) in charger::site_reads() { machine.traces.site_reads.entry(pc).or_insert(reads); }
            if let Some(samples) = &mut machine.traces.fixed_stack_reads { samples.sites.extend(charger::stack_sites()); }
        }
        Ok((Self { maps, image, charger, suffix, identity, trace_start: machine.traces.hit_count(), detached: None, stock_pwm: Vec::new() }, lease))
    }

    pub(super) fn detach(&mut self, machine: &Machine, watch: &MemoryWatch, before: &mut Value) -> Result<(), String> {
        let record = snapshot(machine, &self.maps, self.image);
        let wire = record.as_ref().map(snapshot_wire);
        let decoded = read_transcript(self.image, &self.identity, wire.as_ref().ok().copied());
        let hits = machine.traces.hits_from(self.trace_start);
        let audit = decoded.as_ref().ok().map(|decoded| trace::Audit::observe(hits.clone(), decoded));
        let records = watch.records.borrow();
        let watch_cursor = records.row_count();
        let violation = records.violation();
        let accesses = records.rows_since(0);
        let attempts = match (decoded.as_ref(), accesses.as_ref()) {
            (Ok(Transcript::Present { a, b, .. }), Ok(accesses)) => Some(Attempts::compare([&a.rows, &b.rows],
                accesses.iter().filter(|row| self.charger.is_none() || dispatcher_row(row, self.suffix)))),
            _ => None,
        };
        let charge = self.charger.map(|profile| charger::adjudicate(
            hits.as_ref().copied().unwrap_or_default(), charger::Coverage {
                rows: accesses.as_ref().copied().unwrap_or_default(),
                watch_fixed: accesses.is_ok() && hits.is_ok() && violation.is_none(),
                stack_views_sampled: audit.as_ref().is_some_and(|audit| audit.refusal.is_none()),
                requests: request_profile(profile),
            }));
        let refusal = record.as_ref().err().or(decoded.as_ref().err()).cloned()
            .or_else(|| audit.as_ref().and_then(|audit| audit.refusal.clone()))
            .or_else(|| violation.as_ref().map(|error| format!("SD lease lost coverage: {error}")))
            .or_else(|| accesses.as_ref().err().cloned())
            .or_else(|| attempts.as_ref().and_then(|attempts| attempts.refusal).map(str::to_owned))
            .or_else(|| machine.traces.require_closed_retained_probes().err())
            .or_else(|| charge.as_ref().filter(|charge| !charge.accepted()).map(|_| "SD charger call or retained stack evidence did not close".to_owned()));
        before["startup_dispatch_before_attach"] = json!({
            "decoded":decoded, "mapped_snapshot":wire.as_ref().map(|wire| encode_hex(*wire)),
            "windows":WINDOWS, "trace":audit,
            "trace_error":hits.as_ref().err(), "raw_dispatch_hits":hits.as_ref().ok().map(|hits| hits.iter().filter(|hit| hit.site.starts_with("sd-dispatch-")).collect::<Vec<_>>()),
            "lease":{"cursor":watch_cursor,"violation":violation,"attempts":attempts,"rows":accesses},
            "refusal":refusal,
        });
        if let Some(charge) = charge {
            before["startup_dispatch_before_attach"]["charger_execution"] = json!(charge);
            self.stock_pwm = charge.stock_pwm;
        }
        if let Some(error) = refusal { return Err(error); }
        self.detached = Some(Detached { wire: *wire.map_err(String::as_str)?, watch_cursor, trace_cursor: machine.traces.hit_count() });
        Ok(())
    }

    pub(super) fn detached_wire(&self) -> Option<&Wire> { self.detached.as_ref().map(|detached| &detached.wire) }

    pub(super) fn resolved_slot3(&self, enables: &[(usize,u64)]) -> bool {
        !enables.is_empty() && self.stock_pwm.len() == enables.len()
            && self.stock_pwm.iter().zip(enables).all(|(program,enable)| program.contains(enable))
    }

    pub(super) fn finish(&self, machine: &Machine, watch: &MemoryWatch) -> (Value, Option<String>) {
        let snapshot = snapshot(machine, &self.maps, self.image);
        let records = watch.records.borrow();
        let rows = self.detached.as_ref().map(|detached| records.rows_since(detached.watch_cursor));
        let trace = self.detached.as_ref().map(|detached| machine.traces.hits_from(detached.trace_cursor));
        let raw_trace = self.detached.is_none().then(|| machine.traces.hits_from(self.trace_start)
            .map(|hits| hits.iter().filter(|hit| hit.site.starts_with("sd-dispatch-")).collect::<Vec<_>>()));
        let unclosed_lease = self.detached.is_none().then(|| records.rows_since(0));
        let charge = self.charger.map(|profile| {
            let all_rows = records.rows_since(0);
            let all_hits = machine.traces.hits_from(self.trace_start);
            charger::adjudicate(all_hits.as_ref().copied().unwrap_or_default(), charger::Coverage {
                rows: all_rows.as_ref().copied().unwrap_or_default(),
                watch_fixed: all_rows.is_ok() && all_hits.is_ok() && records.violation().is_none(),
                stack_views_sampled: self.detached.is_some(),
                requests: request_profile(profile),
            })
        });
        let final_wire = snapshot.as_ref().map(snapshot_wire);
        let result = (|| {
            let detached = self.detached.as_ref().ok_or("SD dispatcher did not reach the paused boundary")?;
            let wire = final_wire.map_err(String::as_str)?;
            if self.charger.is_some() {
                machine.traces.require_closed_retained_probes()?;
                if records.violation().is_some() || records.rows_since(detached.watch_cursor)?.iter().any(|row| dispatcher_row(row, self.suffix)) {
                    return Err("SD dispatcher memory changed after the detached cursor".into());
                }
                if charge.as_ref().is_none_or(|charge| !charge.accepted()) {
                    return Err("SD charger call or retained stack observation is incomplete at Finish".into());
                }
            } else {
                require_quiet(&records, detached.watch_cursor)?;
            }
            if machine.traces.hits_from(detached.trace_cursor)?.iter().any(|hit| hit.site.starts_with("sd-dispatch-")) {
                return Err("SD dispatcher entered after the paused trace cursor".into());
            }
            if *wire != detached.wire { return Err("SD final and detached wire bytes differ".into()); }
            Ok::<_, String>(())
        })();
        let refusal = result.err();
        let mut report = json!({
            "detached_hex":self.detached_wire().map(|wire| encode_hex(wire)),
            "final_hex":final_wire.as_ref().map(|wire| encode_hex(*wire)),
            "detached_sha256":self.detached_wire().map(|wire| sha256(wire)),
            "final_sha256":final_wire.as_ref().map(|wire| sha256(*wire)),
            "access_rows_after_cursor":rows, "watch_violation":records.violation(),
            "dispatch_hits_after_cursor":trace.map(|hits| hits.map(|hits| hits.iter().filter(|hit| hit.site.starts_with("sd-dispatch-")).collect::<Vec<_>>())),
            "refused_run_trace":raw_trace, "refused_run_accesses":unclosed_lease,
            "refusal":refusal,
        });
        if let Some(charge) = charge { report["charger_execution"] = json!(charge); }
        (report, refusal)
    }
}

fn request_profile(profile: Profile) -> charger::RequestProfile {
    match profile {
        Profile::UnguardedNeverDone => charger::RequestProfile::Unguarded,
        Profile::GuardedNeverDone | Profile::OriginalDoneLow => charger::RequestProfile::Guarded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{RunOutcome, tests::machine_with_code};
    use crate::startup_dispatch_transcript::{Kind, Phase, Tag};
    use fujimod_emulator_cpu::{Register, arm};

    #[test]
    fn startup_dispatch_real_watch_binds_stores_and_rejects_an_unchanged_post_cursor_word() {
        let mut machine = machine_with_code(&[
            0xe5812004, 0xe5813008, 0xe581400c, 0xe5815010, 0xe5812000, 0xe5862000,
            0xe5862000, 0xeafffffe,
        ]);
        let board = &machine.session.board;
        for (register, value) in [(1, 0x40aca960), (2, 1), (3, 0x98), (4, 0x40a00), (5, 0), (6, 0x40aca940)] {
            board.write_register(0, Register::Arm32(arm::Register::R(register)), value).unwrap();
        }
        let mut watch = board.memory_watch_begin_classified(
            vec![WatchRange { start: BANK_START.into(), end: BANK_END.into(), kinds: WatchKinds::WRITES }],
            32, crate::run::memory_maps(&machine.document).unwrap(), ViewPolicy::Fixed,
        ).unwrap();
        assert_eq!(machine.run(6), RunOutcome::Completed);
        let row = Row { sequence: 1, tag: Tag { phase: Phase::Setup, kind: Kind::Entry }, count: 0x98, a: 0x40a00, b: 0 };
        let cursor = {
            let records = watch.records.borrow();
            assert!(records.violation().is_none());
            let attempts = Attempts::compare([&[row], &[]], records.rows_since(0).unwrap());
            assert_eq!(attempts.per_lane, [6, 0]);
            assert!(attempts.refusal.is_none(), "{:?}", attempts.first_forbidden);
            let cursor = records.row_count();
            assert!(require_quiet(&records, cursor).is_ok());
            cursor
        };
        assert_eq!(machine.run(1), RunOutcome::Completed);
        assert_eq!(machine.word(0xaca940).unwrap(), 1);
        assert!(require_quiet(&watch.records.borrow(), cursor).is_err());
        machine.session.board.memory_watch_end(&mut watch).unwrap();
    }

    #[test]
    fn startup_dispatch_watch_keeps_same_tick_lanes_and_rejects_a_duplicate_or_wrong_view() {
        let row_a = Row { sequence: 1, tag: Tag { phase: Phase::Setup, kind: Kind::Entry }, count: 4, a: 0x40a00, b: 0 };
        let row_b = Row { sequence: 1, tag: Tag { phase: Phase::Secondary, kind: Kind::Entry }, count: 7, a: 0xd0af0, b: 0 };
        let row = |core, address: u32, value| json!({
            "source":"cpu-write","core":core,"address":address,"physical":address & 0x3fff_ffff,
            "size":4,"value":value,"before":[0,0,0,0],"tick":8,
        });
        let mut rows = [
            row(0,0x40aca964,1), row(1,0x40acabc4,0x401), row(1,0x40acabc8,7), row(0,0x40aca968,4),
            row(1,0x40acabcc,0xd0af0), row(0,0x40aca96c,0x40a00), row(0,0x40aca970,0), row(0,0x40aca960,1),
            row(1,0x40acabd0,0), row(1,0x40acabc0,1), row(0,0x40aca940,1), row(1,0x40acaba0,1),
        ];
        let a = [row_a];
        let b = [row_b];
        let lanes = [&a[..], &b[..]];
        let valid = Attempts::compare(lanes, &rows);
        assert_eq!(valid.per_lane, [6, 6]);
        assert!(valid.refusal.is_none());
        assert!(Attempts::compare(lanes, &rows[..11]).refusal.is_some());
        rows[7] = row(0, 0xaca960, 1);
        assert_eq!(Attempts::compare(lanes, &rows).first_forbidden, Some(&rows[7]));
        rows[7] = rows[0].clone();
        assert_eq!(Attempts::compare(lanes, &rows).first_forbidden, Some(&rows[7]));
    }
}
