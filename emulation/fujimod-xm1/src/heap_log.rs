//! The general heap's break extensions, logged by every machine when `XM1_HEAP_LOG` names a directory: one
//! `heap-PID-N.jsonl` per machine, a line with the break word `0x829a08` when the machine starts, then a line per entry
//! to `runtime_extend_heap_break` (`0x72b110`, r1 the increment) and per return to newlib's `malloc_extend_top`
//! (`0x89d110`, `0x89d188`: r0 the old break or -1, r11 the request), each with the break word at that point.
use fujimod_emulator::board::observation::InstructionPoints;
use fujimod_emulator::session::Session;
use fujimod_emulator_cpu::{Register, arm};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const ENTRY: u64 = 0x72b110;
const RETURNS: [u64; 2] = [0x89d110, 0x89d188];
const BREAK: u64 = 0x829a08;
/// `str r11, [sp, #-4]!`; a composed image publishes a branch here.
const ENTRY_WORD: u32 = 0xe52db004;
/// `cmn r0, #1` after each `bl 0x72b110`.
const RETURN_WORD: u32 = 0xe3700001;

static MACHINES: AtomicU32 = AtomicU32::new(0);

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    Start { instructions: u64, break_word: u32 },
    Entry { instructions: u64, core: usize, increment: u32, break_word: u32 },
    Return { instructions: u64, core: usize, site: u32, result: u32, request: u32, break_word: u32 },
}

struct CorePoints { points: Box<InstructionPoints>, resume: Option<(u64, u64)> }

pub struct Collector {
    points: Vec<CorePoints>,
    suspended_resume: Vec<Option<(u64, u64)>>,
    path: PathBuf,
}

pub fn expected_word(site: u64, word: u32) -> bool {
    match site {
        ENTRY => word == ENTRY_WORD || word >> 24 == 0xea,
        _ if RETURNS.contains(&site) => word == RETURN_WORD,
        _ => false,
    }
}

impl Collector {
    pub(crate) fn from_environment(session: &Session) -> Result<Option<Self>, String> {
        let Some(directory) = std::env::var_os("XM1_HEAP_LOG") else { return Ok(None) };
        let index = MACHINES.fetch_add(1, Ordering::Relaxed);
        let path = Path::new(&directory).join(format!("heap-{}-{index}.jsonl", std::process::id()));
        std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", Path::new(&directory).display()))?;
        std::fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut collector = Self { points: Vec::new(), suspended_resume: vec![None; session.board.instruction_counts().len()], path };
        let mut bytes = [0; 4];
        session.board.read_physical(BREAK, &mut bytes)?;
        collector.append(&Event::Start { instructions: session.board.instruction_counts().iter().sum(), break_word: u32::from_le_bytes(bytes) })?;
        collector.rearm(session)?;
        Ok(Some(collector))
    }

    pub(crate) fn disarm(&mut self, session: &Session) -> Result<(), String> {
        while let Some(core) = self.points.len().checked_sub(1) {
            session.board.instruction_points_end(core, &mut self.points[core].points)?;
            self.suspended_resume[core] = self.points[core].resume;
            self.points.pop();
        }
        Ok(())
    }

    pub(crate) fn rearm(&mut self, session: &Session) -> Result<(), String> {
        for core in 0..session.board.instruction_counts().len() {
            match session.board.instruction_points_begin(core, [ENTRY, RETURNS[0], RETURNS[1]].to_vec()) {
                Ok(points) => self.points.push(CorePoints { points, resume: self.suspended_resume[core] }),
                Err(error) => { self.disarm(session)?; return Err(error); }
            }
        }
        Ok(())
    }

    pub(crate) fn begin_advance(&self, session: &Session) -> Result<(), String> {
        let counts = session.board.instruction_counts();
        for (core, state) in self.points.iter().enumerate() {
            let pc = session.board.read_register(core, Register::Pc)?;
            let skip = state.resume.filter(|&(address, count)| address == pc && count == counts[core]);
            state.points.resume(pc, skip.map_or(!pc, |(address, _)| address));
        }
        Ok(())
    }

    pub(crate) fn collect(&mut self, session: &Session) -> Result<(), String> {
        let counts = session.board.instruction_counts();
        let instructions = counts.iter().sum();
        for core in 0..self.points.len() {
            let Some(site) = self.points[core].points.event() else { continue };
            let word = |address: u64| -> Result<u32, String> {
                let mut bytes = [0; 4];
                session.board.read_physical(address, &mut bytes)?;
                Ok(u32::from_le_bytes(bytes))
            };
            if !expected_word(site, word(site)?) { return Err(format!("heap log site {site:#x} holds another instruction")); }
            let register = |index| session.board.read_register(core, Register::Arm32(arm::Register::R(index)))
                .and_then(|value| u32::try_from(value).map_err(|_| "heap log register exceeds 32 bits".into()));
            let break_word = word(BREAK)?;
            let event = if site == ENTRY {
                Event::Entry { instructions, core, increment: register(1)?, break_word }
            } else {
                Event::Return { instructions, core, site: site as u32, result: register(0)?, request: register(11)?, break_word }
            };
            self.append(&event)?;
            let pc = session.board.read_register(core, Register::Pc)?;
            self.points[core].points.resume(pc, site);
            self.points[core].resume = (pc == site).then_some((site, counts[core]));
        }
        Ok(())
    }

    fn append(&self, event: &Event) -> Result<(), String> {
        let mut line = serde_json::to_vec(event).map_err(|error| error.to_string())?;
        line.push(b'\n');
        std::fs::OpenOptions::new().append(true).open(&self.path)
            .and_then(|mut file| file.write_all(&line)).map_err(|error| format!("{}: {error}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_admits_the_stock_word_and_a_published_branch_only() {
        assert!(expected_word(ENTRY, ENTRY_WORD));
        assert!(expected_word(ENTRY, 0xea0e2b3c));
        assert!(!expected_word(ENTRY, 0xe3700001));
        assert!(expected_word(0x89d188, RETURN_WORD));
        assert!(!expected_word(0x89d188, ENTRY_WORD));
        assert!(!expected_word(0x89d114, RETURN_WORD));
    }
}
