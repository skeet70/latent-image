//! The retired-span stop. A UDF whose undefined entry names an address inside a span a stager declared
//! retired fails the run at the next board stop, naming the address and the span.
//!
//! Spans come from the stager declarations in [`DECLARATIONS`] and the directories a runner adds. A
//! directory contributes its `*-sd.json` stage manifests other than the stock-role twin's (`stock-role-*`),
//! `scanout-contract.json` and every file in its `lineage/` directory, where each stage step copies its parent
//! directory's manifests. Every stage manifest's parent FFBOOT is produced by another manifest in the set or is
//! one of [`ROOTS`].

use fujimod_emulator::board::Board;
use fujimod_emulator::board::observation::ObservationContext;
use fujimod_emulator_cpu::{Hook, HookId, Register, arm};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::fmt;
use std::path::{Path, PathBuf};

/// `off` disarms the stop; unset leaves it armed; any other value is refused.
pub const SWITCH: &str = "XM1_RETIRED_STOP";
/// Colon-separated declaration files and directories.
pub const DECLARATIONS: &str = "XM1_RETIRED_DECLARATIONS";

/// FFBOOT images a lineage may start from without a manifest: the bases of the two K6T lineages (the K1 image
/// under cold-queues and the image under cold-render, for CombineK6T's K6T `8cf6711c` and K7aTasks' `9060acfb`),
/// the resident-transactions image under KD1's cold-playback (S1T), and C1's Body B image under C1T.
pub const ROOTS: [(&str, &str); 6] = [
    ("6ec67750368f7f14c92f5e0b92d856bf507bda94d1ee7419514aba5d3be3698c", "parent of KD1's cold-playback (S1T)"),
    ("f0588490158f2ffc3cd189cc470ebc95c313ea688f257ec8b5f1b08fdbae552b", "K1 under CombineK6T's cold-queues"),
    ("41b951feb15f1cec338acc0f8c80461c0fec40f3d7a22dfa83f03bc700b114a7", "parent of CombineK6T's cold-render"),
    ("e17f27c098a14131da7d25eb9e7c2e83a29463dc5eacb119c6cbf2169e88982f", "K1 under K7aTasks' cold-queues"),
    ("b74d08ef6293e045d916247013a7c7bd87146e672ac959a563c6b14b1ff546dd", "parent of K7aTasks' cold-render"),
    ("4c327e308b25656c9cd6dc803abb545d8a2547e16f001bea78a82555e237bd0b", "C1's Body B image, C1T's specimen"),
];

/// Lowercase hex SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Sha256(String);

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(text))
        } else {
            Err(serde::de::Error::custom("not a lowercase SHA-256"))
        }
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A guest address written as a JSON number or as `0x` hex text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Address(u32);

impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form { Number(u32), Text(String) }
        match Form::deserialize(deserializer)? {
            Form::Number(value) => Ok(Self(value)),
            Form::Text(text) => text.strip_prefix("0x").and_then(|digits| u32::from_str_radix(digits, 16).ok()).map(Self)
                .ok_or_else(|| serde::de::Error::custom("address is not 0x hex text")),
        }
    }
}

/// Half-open.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub low: u32,
    pub high: u32,
    /// The declaring file and field.
    pub origin: String,
}

impl fmt::Display for Span {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "[{:#x},{:#x}) ({})", self.low, self.high, self.origin)
    }
}

#[derive(Deserialize)]
struct StartEnd { start: Address, end: Address }

#[derive(Deserialize)]
struct NamedRun { name: String, start: Address, end: Address }

#[derive(Deserialize)]
struct LowHigh { low: Address, high: Address }

/// A `stage-root-telemetry` report: `runs` (K2 onward) and `timer` (K1) are the loader extents the stage retired;
/// `occupied` are extents the stage placed code in, cut from every report's spans.
#[derive(Deserialize)]
struct StageManifest {
    ffboot_sha256: Option<Sha256>,
    parent_ffboot_sha256: Option<Sha256>,
    #[serde(default)]
    runs: Vec<NamedRun>,
    #[serde(default)]
    timer: Vec<StartEnd>,
    #[serde(default)]
    occupied: Vec<StartEnd>,
}

/// `display_scanout`'s contract: `carriers` are the retired stock display bodies.
#[derive(Deserialize)]
struct ScanoutContract { carriers: Vec<LowHigh> }

#[derive(Deserialize)]
struct PlatformCarrier { group: String, start: Address, end: Address }
#[derive(Deserialize)]
struct PlatformLoader { domain: String, carriers: Vec<PlatformCarrier> }
/// `stage-platform stage`'s `contract.json`: each loader's carriers.
#[derive(Deserialize)]
struct PlatformContract { loaders: Vec<PlatformLoader> }

#[derive(Deserialize)]
struct FitDomain { domain: String, runs: Vec<StartEnd> }
/// `stage-platform fit`'s report: each domain's retired runs.
#[derive(Deserialize)]
struct PlatformFit { domains: Vec<FitDomain> }

/// `image5-decoder-artifact contract`'s output.
#[derive(Deserialize)]
struct DecoderArtifact { retired: Vec<(Address, Address)> }

/// The settings-storage publication report; its `carriers` hold owned code.
#[derive(Deserialize)]
struct SettingsPublication { retired_regions: Vec<StartEnd> }

/// `stage-root-telemetry c1t`'s manifest: the specimen's fill runs, and `occupied` as in [`StageManifest`].
#[derive(Deserialize)]
struct C1tManifest {
    ffboot_sha256: Sha256,
    parent_ffboot_sha256: Sha256,
    fill_runs: Option<Vec<StartEnd>>,
    occupied: Vec<StartEnd>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum PieceKind {
    RtosPlatform,
    #[serde(other)]
    Other,
}

/// The fields that tell the declaration kinds apart.
#[derive(Deserialize)]
struct Shape {
    subsystem: Option<serde::de::IgnoredAny>,
    piece_kind: Option<PieceKind>,
    domains: Option<serde::de::IgnoredAny>,
    candidate_image4_sha256: Option<serde::de::IgnoredAny>,
    retired_regions: Option<serde::de::IgnoredAny>,
    specimen_ffboot_sha256: Option<serde::de::IgnoredAny>,
    card_use: Option<serde::de::IgnoredAny>,
}

fn span(low: Address, high: Address, origin: String) -> Result<Span, String> {
    if low.0 < high.0 { Ok(Span { low: low.0, high: high.0, origin }) } else { Err(format!("{origin}: empty or reversed span")) }
}

fn subtract(spans: Vec<Span>, cuts: &[(u32, u32)]) -> Vec<Span> {
    let mut spans = spans;
    for &(low, high) in cuts {
        spans = spans.into_iter().flat_map(|span| {
            if high <= span.low || span.high <= low { return vec![span]; }
            let mut parts = Vec::new();
            if span.low < low { parts.push(Span { high: low, ..span.clone() }); }
            if high < span.high { parts.push(Span { low: high, ..span.clone() }); }
            parts
        }).collect();
    }
    spans
}

struct Declaration {
    path: PathBuf,
    sha256: Sha256,
    spans: Vec<Span>,
    occupied: Vec<Span>,
    /// `(ffboot, parent)` of a stage or C1T manifest.
    lineage: Option<(Option<Sha256>, Option<Sha256>)>,
}

fn parse(path: &Path) -> Result<Declaration, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let refuse = |error: serde_json::Error| format!("retired declaration {}: {error}", path.display());
    let shape: Shape = serde_json::from_slice(&bytes).map_err(refuse)?;
    let mut lineage = None;
    let mut occupied = Vec::new();
    let spans = if shape.subsystem.is_some() {
        let contract: ScanoutContract = serde_json::from_slice(&bytes).map_err(refuse)?;
        contract.carriers.into_iter().map(|c| span(c.low, c.high, format!("{name} carriers"))).collect::<Result<_, _>>()?
    } else if shape.piece_kind == Some(PieceKind::RtosPlatform) {
        let contract: PlatformContract = serde_json::from_slice(&bytes).map_err(refuse)?;
        let name = &name;
        contract.loaders.into_iter().flat_map(|loader| loader.carriers.into_iter().map(move |c|
            span(c.start, c.end, format!("{name} loader {} carrier {}", loader.domain, c.group)))).collect::<Result<_, _>>()?
    } else if shape.domains.is_some() {
        let fit: PlatformFit = serde_json::from_slice(&bytes).map_err(refuse)?;
        let name = &name;
        fit.domains.into_iter().flat_map(|domain| domain.runs.into_iter().map(move |run|
            span(run.start, run.end, format!("{name} domain {} runs", domain.domain)))).collect::<Result<_, _>>()?
    } else if shape.candidate_image4_sha256.is_some() {
        let artifact: DecoderArtifact = serde_json::from_slice(&bytes).map_err(refuse)?;
        artifact.retired.into_iter().map(|(low, high)| span(low, high, format!("{name} retired"))).collect::<Result<_, _>>()?
    } else if shape.retired_regions.is_some() {
        let publication: SettingsPublication = serde_json::from_slice(&bytes).map_err(refuse)?;
        publication.retired_regions.into_iter().map(|r| span(r.start, r.end, format!("{name} retired_regions"))).collect::<Result<_, _>>()?
    } else if shape.specimen_ffboot_sha256.is_some() {
        let manifest: C1tManifest = serde_json::from_slice(&bytes).map_err(refuse)?;
        let fills = manifest.fill_runs.ok_or_else(|| format!("retired declaration {}: C1T manifest has no fill_runs", path.display()))?;
        lineage = Some((Some(manifest.ffboot_sha256), Some(manifest.parent_ffboot_sha256)));
        occupied = manifest.occupied.into_iter().map(|cut| span(cut.start, cut.end, format!("{name} occupied")))
            .collect::<Result<_, _>>()?;
        fills.into_iter().map(|r| span(r.start, r.end, format!("{name} fill_runs"))).collect::<Result<_, _>>()?
    } else if shape.card_use.is_some() {
        let manifest: StageManifest = serde_json::from_slice(&bytes).map_err(refuse)?;
        lineage = Some((manifest.ffboot_sha256, manifest.parent_ffboot_sha256));
        occupied = manifest.occupied.into_iter().map(|cut| span(cut.start, cut.end, format!("{name} occupied")))
            .collect::<Result<_, _>>()?;
        manifest.runs.into_iter().map(|run| span(run.start, run.end, format!("{name} runs {:?}", run.name)))
            .chain(manifest.timer.into_iter().map(|run| span(run.start, run.end, format!("{name} timer"))))
            .collect::<Result<_, _>>()?
    } else {
        return Err(format!("retired declaration {}: not a recognized stager declaration", path.display()));
    };
    Ok(Declaration { path: path.to_path_buf(), sha256: Sha256(crate::bridge::sha256(&bytes)), spans, occupied, lineage })
}

/// The declaration files of one directory, sorted.
fn directory_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let list = |directory: &Path, admit: &dyn Fn(&str) -> bool| -> Result<Vec<PathBuf>, String> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(directory).map_err(|error| format!("{}: {error}", directory.display()))? {
            let entry = entry.map_err(|error| format!("{}: {error}", directory.display()))?;
            let name = entry.file_name();
            if entry.file_type().map_err(|error| error.to_string())?.is_file() && name.to_str().is_some_and(admit) {
                files.push(entry.path());
            }
        }
        files.sort();
        Ok(files)
    };
    let mut files = list(directory, &|name| (name.ends_with("-sd.json") && !name.starts_with("stock-role-"))
        || name == "scanout-contract.json")?;
    let lineage = directory.join("lineage");
    if lineage.is_dir() {
        files.extend(list(&lineage, &|name| name.ends_with(".json"))?);
    }
    Ok(files)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ArmedFile {
    pub path: PathBuf,
    pub sha256: Sha256,
    pub spans: usize,
}

pub struct Declarations {
    files: Vec<ArmedFile>,
    spans: Vec<Span>,
    occupied: Vec<Span>,
}

impl Declarations {
    /// Identical files count once. Every report's `occupied` extents are cut from the spans. Refuses a stage manifest
    /// whose parent FFBOOT no manifest in the set produces and no root names.
    pub fn load(sources: &[PathBuf]) -> Result<Self, String> {
        let mut paths = Vec::new();
        for source in sources {
            if source.is_dir() { paths.extend(directory_files(source)?); } else { paths.push(source.clone()); }
        }
        let mut seen = BTreeSet::new();
        let mut declarations = Vec::new();
        for path in paths {
            let declaration = parse(&path)?;
            if seen.insert(declaration.sha256.clone()) { declarations.push(declaration); }
        }
        let produced: BTreeSet<&Sha256> = declarations.iter().filter_map(|d| d.lineage.as_ref()?.0.as_ref()).collect();
        for declaration in &declarations {
            let Some((_, Some(parent))) = &declaration.lineage else { continue };
            if !produced.contains(parent) && !ROOTS.iter().any(|(root, _)| *root == parent.0) {
                return Err(format!("retired-span lineage gap: {} names parent FFBOOT {parent}, which no declaration in the set \
                    produces and no root names; stage the image so its directory holds its lineage, or set {SWITCH}=off",
                    declaration.path.display()));
            }
        }
        let (mut spans, mut occupied) = (BTreeMap::new(), BTreeMap::new());
        let files = declarations.into_iter().map(|declaration| {
            let file = ArmedFile { path: declaration.path, sha256: declaration.sha256, spans: declaration.spans.len() };
            for span in declaration.spans { spans.entry((span.low, span.high)).or_insert(span); }
            for cut in declaration.occupied { occupied.entry((cut.low, cut.high)).or_insert(cut); }
            file
        }).collect();
        let cuts: Vec<(u32, u32)> = occupied.keys().copied().collect();
        let mut spans = subtract(spans.into_values().collect(), &cuts);
        spans.sort();
        Ok(Self { files, spans, occupied: occupied.into_values().collect() })
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    fn containing(&self, address: u32) -> Option<&Span> {
        let index = self.spans.partition_point(|span| span.low <= address);
        self.spans[..index].iter().rev().find(|span| address < span.high)
    }
}

/// A UDF executed inside a declared span.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Hit {
    pub core: usize,
    pub address: u32,
    pub thumb: bool,
    pub word: u32,
    pub span_low: u32,
    pub span_high: u32,
    pub origin: String,
}

impl fmt::Display for Hit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "retired-span stop: core {} executed UDF {:#010x} at {:#010x} ({}) inside retired span [{:#x},{:#x}) ({})",
            self.core, self.word, self.address, if self.thumb { "Thumb" } else { "ARM" }, self.span_low, self.span_high, self.origin)
    }
}

/// A32 UDF with condition AL, T16 UDF, or T32 UDF (first halfword high).
fn udf(word: u32, thumb: bool) -> bool {
    if thumb {
        let first = word >> 16;
        first & 0xff00 == 0xde00 || (first & 0xfff0 == 0xf7f0 && word & 0xf000 == 0xa000)
    } else {
        word & 0xfff0_00f0 == 0xe7f0_00f0
    }
}

struct Watch {
    core: usize,
    context: ObservationContext,
    declarations: std::rc::Rc<Declarations>,
    hit: RefCell<Option<Hit>>,
    failure: RefCell<Option<String>>,
}

impl Watch {
    fn entered(&self) -> Result<Option<Hit>, String> {
        let link = self.context.read_register(self.core, Register::Arm32(arm::Register::R(14)))? as u32;
        let thumb = self.context.read_register(self.core, arm::SPSR)? & 0x20 != 0;
        let address = link.wrapping_sub(if thumb { 2 } else { 4 });
        let Some(span) = self.declarations.containing(address) else { return Ok(None) };
        let mut bytes = [0; 4];
        self.context.read_memory(self.core, u64::from(address), &mut bytes)?;
        let word = if thumb {
            (u32::from(u16::from_le_bytes([bytes[0], bytes[1]])) << 16) | u32::from(u16::from_le_bytes([bytes[2], bytes[3]]))
        } else {
            u32::from_le_bytes(bytes)
        };
        Ok(udf(word, thumb).then(|| Hit {
            core: self.core, address, thumb, word, span_low: span.low, span_high: span.high, origin: span.origin.clone(),
        }))
    }

    fn halt(&self) {
        self.context.request_pause();
        if let Ok(cpu) = self.context.cpu(self.core) { let _ = cpu.stop_before_instruction(); }
    }
}

unsafe fn exception(kind: arm::Exception, data: *mut c_void) {
    if kind != arm::Exception::UndefinedInstruction { return; }
    // Stop keeps each watch boxed until its hook is removed.
    let watch = unsafe { &*data.cast::<Watch>() };
    if watch.hit.borrow().is_some() || watch.failure.borrow().is_some() { return; }
    match watch.entered() {
        Ok(None) => {}
        Ok(Some(hit)) => { *watch.hit.borrow_mut() = Some(hit); watch.halt(); }
        Err(error) => { *watch.failure.borrow_mut() = Some(format!("retired-span stop: undefined entry on core {}: {error}", watch.core)); watch.halt(); }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cut {
    pub low: u32,
    pub high: u32,
    pub origin: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub armed: bool,
    pub files: Vec<ArmedFile>,
    pub spans: usize,
    #[serde(default)]
    pub occupied: Vec<Cut>,
    pub hit: Option<Hit>,
}

impl Receipt {
    /// Why a gate refuses the result this record belongs to: the stop was off, or the result predates the record.
    pub fn refusal(record: Option<&Self>) -> Option<&'static str> {
        match record {
            Some(record) if record.armed => None,
            Some(_) => Some("the run's retired-span stop was off"),
            None => Some("the run records no retired-span stop state"),
        }
    }
}

enum State {
    Off,
    Armed { declarations: std::rc::Rc<Declarations>, watches: Vec<(Box<Watch>, Option<HookId>)> },
}

pub struct Stop(State);

impl Stop {
    /// Armed over [`DECLARATIONS`] and `extra`, unless [`SWITCH`] is `off`.
    pub fn for_staged_run(extra: &[PathBuf]) -> Result<Self, String> {
        match std::env::var(SWITCH) {
            Ok(value) if value == "off" => return Ok(Self(State::Off)),
            Ok(_) => return Err(format!("{SWITCH} must be unset or off")),
            Err(std::env::VarError::NotPresent) => {}
            Err(error) => return Err(format!("{SWITCH}: {error}")),
        }
        let mut sources: Vec<PathBuf> = std::env::var_os(DECLARATIONS)
            .map(|value| std::env::split_paths(&value).filter(|path| !path.as_os_str().is_empty()).collect())
            .unwrap_or_default();
        sources.extend_from_slice(extra);
        Ok(Self::armed(Declarations::load(&sources)?))
    }

    pub fn armed(declarations: Declarations) -> Self {
        Self(State::Armed { declarations: std::rc::Rc::new(declarations), watches: Vec::new() })
    }

    /// Hooks every core's undefined entry; a repeated call keeps installed hooks.
    pub fn arm(&mut self, board: &Board) -> Result<(), String> {
        let State::Armed { declarations, watches } = &mut self.0 else { return Ok(()) };
        if watches.is_empty() {
            for core in 0..board.instruction_counts().len() {
                watches.push((Box::new(Watch { core, context: board.observation_context(), declarations: declarations.clone(),
                    hit: RefCell::new(None), failure: RefCell::new(None) }), None));
            }
        }
        for (watch, hook) in watches.iter_mut() {
            if hook.is_some() { continue; }
            let data = (&**watch as *const Watch).cast_mut().cast();
            *hook = Some(unsafe { board.cpu(watch.core)?.install_hook(Hook::Exception { callback: exception, data }) }?);
        }
        Ok(())
    }

    pub fn disarm(&mut self, board: &Board) -> Result<(), String> {
        let State::Armed { watches, .. } = &mut self.0 else { return Ok(()) };
        for (watch, hook) in watches.iter_mut() {
            if let Some(id) = hook.take() { board.cpu(watch.core)?.remove_hook(id)?; }
        }
        Ok(())
    }

    /// The first hit or entry failure since arming.
    pub fn scan(&self) -> Result<(), String> {
        let State::Armed { watches, .. } = &self.0 else { return Ok(()) };
        for (watch, _) in watches {
            if let Some(error) = watch.failure.borrow().as_ref() { return Err(error.clone()); }
            if let Some(hit) = watch.hit.borrow().as_ref() { return Err(hit.to_string()); }
        }
        Ok(())
    }

    pub fn receipt(&self) -> Receipt {
        match &self.0 {
            State::Off => Receipt { armed: false, files: Vec::new(), spans: 0, occupied: Vec::new(), hit: None },
            State::Armed { declarations, watches } => Receipt {
                armed: true, files: declarations.files.clone(), spans: declarations.spans.len(),
                occupied: declarations.occupied.iter().map(|cut| Cut { low: cut.low, high: cut.high, origin: cut.origin.clone() }).collect(),
                hit: watches.iter().find_map(|(watch, _)| watch.hit.borrow().clone()),
            },
        }
    }
}

impl Drop for Stop {
    fn drop(&mut self) {
        // A hook still installed would call into a freed watch.
        if let State::Armed { watches, .. } = &mut self.0 {
            if watches.iter().any(|(_, hook)| hook.is_some()) {
                std::mem::forget(std::mem::take(watches));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(directory: &Path, name: &str, value: serde_json::Value) -> PathBuf {
        let path = directory.join(name);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        path
    }

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("retired-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("lineage")).unwrap();
        directory
    }

    fn digest(byte: char) -> String {
        std::iter::repeat_n(byte, 64).collect()
    }

    #[test]
    fn a_stage_manifest_whose_parent_is_absent_refuses_and_its_parent_closes_the_gap() {
        let directory = scratch("lineage");
        write(&directory, "cold-flags-sd.json", serde_json::json!({"card_use": "emulator-only",
            "ffboot_sha256": digest('b'), "parent_ffboot_sha256": digest('a'),
            "runs": [{"name": "flags", "start": 0x480cc, "end": 0x48e38, "owned_sha256": digest('c')}]}));
        let error = Declarations::load(std::slice::from_ref(&directory)).err().unwrap();
        assert!(error.contains(&digest('a')) && error.contains("cold-flags-sd.json"), "{error}");
        write(&directory.join("lineage"), "parent.json", serde_json::json!({"card_use": "emulator-only",
            "ffboot_sha256": digest('a'), "parent_ffboot_sha256": ROOTS[0].0}));
        let declarations = Declarations::load(&[directory.clone()]).unwrap();
        assert_eq!(declarations.containing(0x480cc).map(|span| span.high), Some(0x48e38));
        assert!(declarations.containing(0x48e38).is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn each_declaration_kind_contributes_only_its_retired_spans() {
        let directory = scratch("kinds");
        let files = [
            write(&directory, "scanout.json", serde_json::json!({"schema": 1, "subsystem": "display",
                "carriers": [{"low": 0x100, "high": 0x200}]})),
            write(&directory, "platform.json", serde_json::json!({"piece_kind": "rtos-platform",
                "loaders": [{"domain": "a", "carriers": [{"group": "timer", "start": "0x300", "end": "0x340"}]}]})),
            write(&directory, "decoder.json", serde_json::json!({"candidate_image4_sha256": digest('d'),
                "retired": [[0x400, 0x410]]})),
            write(&directory, "settings.json", serde_json::json!({"carriers": [{"start": 0x500, "end": 0x600}],
                "retired_regions": [{"start": 0x700, "end": 0x720}]})),
            write(&directory, "c1t.json", serde_json::json!({"specimen_ffboot_sha256": ROOTS[5].0,
                "ffboot_sha256": digest('e'), "parent_ffboot_sha256": ROOTS[5].0,
                "fill_runs": [{"start": "0x800", "end": "0x900"}], "occupied": [{"start": "0x840", "end": "0x850"}]})),
            write(&directory, "witness.json", serde_json::json!({"card_use": "emulator-only",
                "occupied": [{"start": 0x180, "end": 0x190}]})),
        ];
        let declarations = Declarations::load(&files).unwrap();
        let spans: Vec<(u32, u32)> = declarations.spans().iter().map(|span| (span.low, span.high)).collect();
        assert_eq!(spans, [(0x100, 0x180), (0x190, 0x200), (0x300, 0x340), (0x400, 0x410), (0x700, 0x720), (0x800, 0x840), (0x850, 0x900)]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_c1t_manifest_without_fill_runs_or_with_an_unknown_parent_refuses() {
        let directory = scratch("c1t");
        let manifest = |parent: &str, fills: Option<serde_json::Value>| {
            let mut value = serde_json::json!({"specimen_ffboot_sha256": ROOTS[5].0, "ffboot_sha256": digest('e'),
                "parent_ffboot_sha256": parent, "occupied": []});
            if let Some(fills) = fills { value["fill_runs"] = fills; }
            write(&directory, "c1t.json", value)
        };
        let fills = serde_json::json!([{"start": "0x800", "end": "0x900"}]);
        assert!(Declarations::load(&[manifest(ROOTS[5].0, None)]).is_err());
        assert!(Declarations::load(&[manifest(&digest('a'), Some(fills.clone()))]).is_err());
        assert!(Declarations::load(&[manifest(ROOTS[5].0, Some(fills))]).is_ok());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn udf_encodings_are_told_from_vfp_and_ordinary_words() {
        assert!(udf(0xe7f0_00f0, false));
        assert!(udf(0xe7ff_defe, false));
        assert!(!udf(0x17f0_00f0, false)); // condition NE
        assert!(!udf(0xeeb0_0a40, false)); // vmov.f32 s0, s0
        assert!(udf(0xde00_0000, true));
        assert!(udf(0xf7f0_a000, true));
        assert!(!udf(0x00f0_e7f0, true)); // the A32 fill read as Thumb halfwords
    }

    fn board(code: &[u32], pstate: u64) -> Board {
        use fujimod_emulator::board::{
            bus::{Bus, Mode},
            factory::{Engine, Graph, MemoryMap, Options, Processor, Ram},
            memory::BusMapping,
        };
        use fujimod_emulator_cpu::{ExecutionPolicy, Model, timeline::Ratio};
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let graph = Graph {
            processors: vec![Processor {
                model: Model::CortexR5F, rprofile: Some(Default::default()), mprofile: None,
                released: true, registers: vec![(Register::Pc, 0x1000), (Register::Pstate, pstate)],
            }],
            ram: vec![Ram { base: 0, size: 0x10000 }],
            peripherals: vec![], decoders: vec![],
            dma_mappings: vec![BusMapping::ram(0, 0x10000)],
            mappings: vec![MemoryMap { core: 0, address: 0, physical: 0, size: 0x10000, permissions: 7 }],
            instructions_per_tick: Ratio::new(24, 1).unwrap(),
        };
        let mut board = graph.build(Options { engine: Engine::Unicorn, translation_cache_bytes: 1 << 20 },
            Bus::new(Mode::Strict), None).unwrap();
        board.set_execution_policy(ExecutionPolicy::Exact).unwrap();
        // The undefined vector at 0x04 parks.
        board.write_physical(0x04, &0xeaff_fffe_u32.to_le_bytes()).unwrap();
        board.write_physical(0x1000, &code.iter().copied().flat_map(u32::to_le_bytes).collect::<Vec<_>>()).unwrap();
        board
    }

    fn declared(low: u32, high: u32) -> Declarations {
        Declarations { files: Vec::new(), spans: vec![Span { low, high, origin: "test runs".into() }], occupied: Vec::new() }
    }

    #[test]
    fn a_branch_into_a_declared_fill_stops_naming_the_udf_and_the_span() {
        // b 0x2000; the fill at 0x2000.
        let mut board = board(&[0xea00_03fe], 0x1d3);
        board.write_physical(0x2000, &[0xe7f0_00f0_u32; 4].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>()).unwrap();
        let mut stop = Stop::armed(declared(0x2000, 0x2010));
        stop.arm(&board).unwrap();
        let _ = board.run_window(16, 16, None, None);
        let error = stop.scan().unwrap_err();
        assert!(error.contains("0x00002000") && error.contains("[0x2000,0x2010)") && error.contains("test runs"), "{error}");
        stop.disarm(&board).unwrap();
    }

    #[test]
    fn a_udf_outside_every_span_enters_the_vector_without_a_stop() {
        let mut board = board(&[0xe7f0_00f0], 0x1d3);
        let mut stop = Stop::armed(declared(0x2000, 0x2010));
        stop.arm(&board).unwrap();
        let _ = board.run_window(16, 16, None, None);
        stop.scan().unwrap();
        assert_eq!(board.read_register(0, arm::PC).unwrap(), 0x04);
        stop.disarm(&board).unwrap();
    }

    #[test]
    fn a_thumb_udf_inside_a_span_stops_at_its_halfword() {
        // movs r0, #7; udf #0
        let mut board = board(&[0xde00_2007], 0x1f3);
        let mut stop = Stop::armed(declared(0x1002, 0x1004));
        stop.arm(&board).unwrap();
        let _ = board.run_window(16, 16, None, None);
        let error = stop.scan().unwrap_err();
        assert!(error.contains("at 0x00001002 (Thumb)"), "{error}");
        stop.disarm(&board).unwrap();
    }
}
