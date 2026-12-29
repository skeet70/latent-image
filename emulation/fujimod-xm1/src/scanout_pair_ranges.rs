//! `XM1_SCANOUT_WATCH_RANGES`: the accesses to chosen physical ranges, through any processor address that maps them.

use fujimod_emulator::board::observation::{WatchKinds, WatchRange};
use serde::{Deserialize, Serialize, Serializer};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access { CpuFetch, CpuWrite, CpuRead, HostRead, HostWrite, ModelBusRead, ModelBusWrite }

/// `address` is the one the processor used.
#[derive(Deserialize)]
pub struct AccessRecord { pub source: Access, pub address: u64, pub physical: u64, pub size: u64, pub core: Option<usize>, pub pc: Option<u64>, pub tick: Option<u64> }

#[derive(Deserialize)]
pub struct AccessBatch { pub enabled: bool, pub violation: Option<String>, pub records: Vec<AccessRecord> }

impl AccessBatch {
    pub fn complete(&self, limit: usize) -> bool { self.enabled && self.violation.is_none() && self.records.len() < limit }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct DataSite { pub core: usize, pub pc: u64, pub address: u64, pub write: bool }

/// `fetches`, `first_fetch_ticks` (by core) and `reads` are keyed by physical address. The two write counts, by access
/// class, split at the first fetch from any watched range.
#[derive(Serialize)]
pub struct RangeWatch {
    pub low: u32,
    pub high: u32,
    pub fetches: BTreeMap<u32, u64>,
    pub first_fetch_ticks: BTreeMap<u32, [Option<u64>; 2]>,
    pub reads: BTreeMap<u32, u64>,
    #[serde(serialize_with = "site_rows")]
    pub sites: BTreeMap<DataSite, u64>,
    pub writes_before_fetch: BTreeMap<&'static str, u64>,
    pub writes_after_fetch: BTreeMap<&'static str, u64>,
}

fn site_rows<S: Serializer>(sites: &BTreeMap<DataSite, u64>, serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Row { #[serde(flatten)] site: DataSite, count: u64 }
    serializer.collect_seq(sites.iter().map(|(site, count)| Row { site: *site, count: *count }))
}

#[derive(Default)]
pub struct Ranges { rows: Vec<RangeWatch>, fetched: bool }

impl Ranges {
    /// `LOW:HIGH[,LOW:HIGH...]` (hex, physical, high exclusive), disjoint from each other and from `reserved`.
    pub fn parse(spec: &str, reserved: &[(u32, u32)]) -> Result<Self, String> {
        let hex = |text: &str| u32::from_str_radix(text.trim_start_matches("0x"), 16).map_err(|error| error.to_string());
        let mut rows: Vec<RangeWatch> = Vec::new();
        for item in spec.split(',') {
            let (low, high) = item.split_once(':').ok_or("XM1_SCANOUT_WATCH_RANGES is LOW:HIGH,…")?;
            let (low, high) = (hex(low)?, hex(high)?);
            let overlaps = |(start, end): (u32, u32)| low < end && start < high;
            if low >= high || reserved.iter().any(|range| overlaps(*range)) || rows.iter().any(|row| overlaps((row.low, row.high))) {
                return Err("watched ranges overlap each other, a carrier or the body".into());
            }
            rows.push(RangeWatch { low, high, fetches: BTreeMap::new(), first_fetch_ticks: BTreeMap::new(), reads: BTreeMap::new(),
                sites: BTreeMap::new(), writes_before_fetch: BTreeMap::new(), writes_after_fetch: BTreeMap::new() });
        }
        Ok(Self { rows, fetched: false })
    }

    pub fn is_empty(&self) -> bool { self.rows.is_empty() }

    pub fn rows(&self) -> &[RangeWatch] { &self.rows }

    pub fn classes(&self) -> impl Iterator<Item = WatchRange> + '_ {
        self.rows.iter().map(|row| WatchRange { start: u64::from(row.low), end: u64::from(row.high),
            kinds: WatchKinds::CPU_FETCH.union(WatchKinds::CPU_READ).union(WatchKinds::WRITES) })
    }

    /// Returns whether `record` touched a range.
    pub fn count(&mut self, record: &AccessRecord) -> Result<bool, String> {
        let low = u32::try_from(record.physical).map_err(|error| error.to_string())?;
        let high = low.checked_add(u32::try_from(record.size).map_err(|error| error.to_string())?).ok_or("guard row overflows")?;
        let Some(row) = self.rows.iter_mut().find(|row| low < row.high && row.low < high) else { return Ok(false) };
        let mut data = |write| {
            let (Some(core), Some(pc)) = (record.core, record.pc) else { return Err("watched CPU access without core or pc") };
            *row.sites.entry(DataSite { core, pc, address: record.address, write }).or_insert(0) += 1;
            Ok(())
        };
        let class = match record.source {
            Access::CpuFetch => {
                *row.fetches.entry(low).or_insert(0) += 1;
                let (Some(core @ 0..2), Some(tick)) = (record.core, record.tick) else { return Err("watched fetch without core or tick".into()) };
                row.first_fetch_ticks.entry(low).or_default()[core].get_or_insert(tick);
                self.fetched = true;
                return Ok(true);
            }
            Access::CpuRead => {
                data(false)?;
                *row.reads.entry(low).or_insert(0) += 1;
                return Ok(true);
            }
            Access::CpuWrite => {
                data(true)?;
                "cpu"
            }
            Access::HostWrite => "host",
            Access::ModelBusWrite => "model-bus",
            Access::HostRead | Access::ModelBusRead => return Ok(true),
        };
        let writes = if self.fetched { &mut row.writes_after_fetch } else { &mut row.writes_before_fetch };
        *writes.entry(class).or_insert(0) += 1;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "scanout_pair_ranges_tests.rs"]
mod tests;
