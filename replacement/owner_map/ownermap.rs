//! State of every stock function in an FFBOOT, from the image's words and the units linked into it.
//! ownermap IMAGE UNITS FUNCTIONS ROOTS STOCK_FILE:BASE... > TABLE
//! FUNCTIONS: decimal address, size. UNITS: elfmatch's output. ROOTS: hexadecimal addresses reached from outside,
//! and START-END for tables that only replaced code reads; `!START-END` removes the functions that start there from both
//! scans. `#` starts a comment.
//! Output per function: address, size, entry, entry's unit, changed words, live in the image, live in stock, body live,
//! a live referrer in the image, how it refers. OWNERMAP_TRACE=ADDRESS prints the chain that keeps an address live.
//!
//! A hole between functions is cut at every address some code or data names. A piece's words count as references only
//! when the piece is named itself. Code that names an address inside a function makes that function's words data too.

use std::{collections::BTreeSet, collections::HashSet, collections::VecDeque, env, fs};

const UNDEFINED: [u32; 2] = [0xe7f0_00f0, 0xe7f0_def0];
const ALIAS: u32 = 0x4000_0000;
/// The widest hole between two functions that is read as unlisted code.
const CODE_GAP: u32 = 0x1000;

#[derive(Clone, Copy)]
struct Function {
    start: u32,
    end: u32,
}

struct Unit {
    start: u32,
    end: u32,
    exec: bool,
    /// At most an eighth of the section's words differ from the image.
    close: bool,
    name: String,
    runs: Vec<(u32, u8)>,
}

impl Unit {
    /// ARM where the unit's ELF marks nothing.
    fn each_run(&self, mut run: impl FnMut(u32, u32, u8)) {
        let mut at = self.start;
        let mut kind = if self.exec { b'a' } else { b'd' };
        for &(start, next) in &self.runs {
            if start > at {
                run(at, start, kind);
            }
            (at, kind) = (start, next);
        }
        run(at, self.end, kind);
    }

    fn references(&self, memory: &Memory, mut found: impl FnMut(u32, u32, How)) {
        self.each_run(|start, end, kind| match kind {
            b'a' => arm_references(memory, start, end, &mut found, |_| {}),
            b't' => thumb_references(memory, start, end, &mut found),
            _ => (start & !3..end).step_by(4).filter_map(|at| memory.at(at).map(|value| (at, value))).for_each(|(at, value)| found(at, value, How::Word)),
        });
    }
}

struct Region {
    start: u32,
    end: u32,
}

struct Memory {
    words: Vec<u32>,
}

impl Memory {
    fn at(&self, address: u32) -> Option<u32> {
        self.words.get((address / 4) as usize).copied()
    }
}

fn bytes_to_words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}

fn hex(text: &str) -> u32 {
    u32::from_str_radix(text.trim_start_matches("0x"), 16).expect("a hexadecimal address")
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Branch,
    Pair,
    Literal,
    Word,
}

impl How {
    fn name(self) -> &'static str {
        match self {
            How::Branch => "branch",
            How::Pair => "pair",
            How::Literal => "literal",
            How::Word => "word",
        }
    }
}

/// `found` gets site, address and kind; `literal` gets the address of each pool word loaded.
fn arm_references(memory: &Memory, start: u32, end: u32, mut found: impl FnMut(u32, u32, How), mut literal: impl FnMut(u32)) {
    let mut held: [Option<u32>; 16] = [None; 16];
    for at in (start..end).step_by(4) {
        let Some(word) = memory.at(at) else { return };
        let condition = word >> 28;
        if word & 0x0e00_0000 == 0x0a00_0000 {
            let offset = ((word << 8) as i32 >> 6) as u32;
            let half = if condition == 15 { word >> 23 & 2 } else { 0 };
            found(at, at.wrapping_add(8).wrapping_add(offset).wrapping_add(half), How::Branch);
            continue;
        }
        if condition == 15 {
            continue;
        }
        let register = (word >> 12 & 15) as usize;
        match word & 0x0ff0_0000 {
            0x0300_0000 => held[register] = Some(word >> 4 & 0xf000 | word & 0xfff),
            0x0340_0000 => {
                if let Some(value) = held[register] {
                    let value = (word >> 4 & 0xf000 | word & 0xfff) << 16 | value & 0xffff;
                    held[register] = Some(value);
                    found(at, value, How::Pair);
                }
            }
            0x0280_0000 | 0x0240_0000 => {
                if let Some(base) = held[(word >> 16 & 15) as usize].filter(|&base| base > 0xffff) {
                    let offset = (word & 0xff).rotate_right(word >> 7 & 0x1e);
                    let value = if word & 0x0080_0000 != 0 { base.wrapping_add(offset) } else { base.wrapping_sub(offset) };
                    held[register] = Some(value);
                    found(at, value, How::Pair);
                }
            }
            _ => {}
        }
        if word & 0x0f7f_0000 == 0x051f_0000 {
            let offset = word & 0xfff;
            let from = at.wrapping_add(8);
            let source = if word & 0x0080_0000 != 0 { from.wrapping_add(offset) } else { from.wrapping_sub(offset) };
            if source & 3 == 0 {
                literal(source);
                if let Some(value) = memory.at(source) {
                    found(at, value, How::Literal);
                }
            }
        }
        if matches!(word & 0x0fff_0000, 0x028f_0000 | 0x024f_0000) {
            let value = (word & 0xff).rotate_right(word >> 7 & 0x1e);
            let from = at.wrapping_add(8);
            found(at, if word & 0x0080_0000 != 0 { from.wrapping_add(value) } else { from.wrapping_sub(value) }, How::Pair);
        }
    }
}

/// Thumb pool loads are not decoded: a unit's words are all read as data.
fn thumb_references(memory: &Memory, start: u32, end: u32, mut found: impl FnMut(u32, u32, How)) {
    let half = |at: u32| memory.at(at & !3).map_or(0, |word| word >> (8 * (at & 2)) & 0xffff);
    let mut held: [Option<u32>; 16] = [None; 16];
    for at in (start..end).step_by(2) {
        let (first, second) = (half(at), half(at + 2));
        if first & 0xf800 == 0xf000 && second & 0x9000 == 0x9000 || first & 0xf800 == 0xf000 && second & 0xd001 == 0xc000 {
            let sign = first >> 10 & 1;
            let (j1, j2) = (second >> 13 & 1, second >> 11 & 1);
            let raw = sign << 24 | (j1 ^ sign ^ 1) << 23 | (j2 ^ sign ^ 1) << 22 | (first & 0x3ff) << 12 | (second & 0x7ff) << 1;
            let offset = ((raw << 7) as i32 >> 7) as u32;
            let from = if second & 0x1000 == 0 { at.wrapping_add(4) & !3 } else { at.wrapping_add(4) };
            found(at, from.wrapping_add(offset), How::Branch);
        }
        if first & 0xfb70 == 0xf240 && second & 0x8000 == 0 {
            let value = (first & 15) << 12 | (first >> 10 & 1) << 11 | (second >> 12 & 7) << 8 | second & 0xff;
            let register = (second >> 8 & 15) as usize;
            if first & 0x0080 == 0 {
                held[register] = Some(value);
            } else if let Some(bottom) = held[register] {
                let value = value << 16 | bottom & 0xffff;
                held[register] = Some(value);
                found(at, value, How::Pair);
            }
        }
        let sum = if first & 0xfb50 == 0xf200 && second & 0x8000 == 0 {
            // ADDW and SUBW
            let offset = (first >> 10 & 1) << 11 | (second >> 12 & 7) << 8 | second & 0xff;
            Some((first & 15, second >> 8 & 15, if first & 0x00a0 == 0 { offset } else { offset.wrapping_neg() }))
        } else if (first & 0xfbe0 == 0xf100 || first & 0xfbe0 == 0xf1a0) && second & 0x8000 == 0 && first >> 10 & 1 == 0 && second >> 12 & 7 == 0 {
            Some((first & 15, second >> 8 & 15, if first & 0x00a0 == 0 { second & 0xff } else { (second & 0xff).wrapping_neg() }))
        } else if first & 0xfc00 == 0x1c00 {
            Some((first >> 3 & 7, first & 7, if first & 0x0200 == 0 { first >> 6 & 7 } else { (first >> 6 & 7).wrapping_neg() }))
        } else if first & 0xf000 == 0x3000 {
            Some((first >> 8 & 7, first >> 8 & 7, if first & 0x0800 == 0 { first & 0xff } else { (first & 0xff).wrapping_neg() }))
        } else {
            None
        };
        if let Some((from, to, offset)) = sum {
            if let Some(base) = held[from as usize].filter(|&base| base > 0xffff) {
                let value = base.wrapping_add(offset);
                held[to as usize] = Some(value);
                found(at, value, How::Pair);
            }
        }
    }
}

/// Whether an ARM word never runs on into the next one: a trap, a branch, or a load or move into the program counter.
fn leaves(word: u32) -> bool {
    UNDEFINED.contains(&word)
        || word >> 28 == 14
            && (word & 0x0f00_0000 == 0x0a00_0000
            || word & 0x0fff_ffd0 == 0x012f_ff10
            || word & 0x0e10_8000 == 0x0810_8000
            || word & 0x0c10_f000 == 0x0410_f000
            || word & 0x0c00_f000 == 0x0000_f000 && word & 0x0180_0000 != 0x0100_0000)
}

struct Map<'a> {
    functions: &'a [Function],
    memory: &'a Memory,
    holes: &'a [Region],
    roots: &'a [u32],
    unread: &'a [Region],
    cut: &'a [Region],
}

/// One hole's part between two named addresses.
struct Piece {
    start: u32,
    end: u32,
    code: bool,
}

fn within(regions: &[Region], address: u32) -> Option<usize> {
    let index = regions.partition_point(|region| region.start <= address).checked_sub(1)?;
    (address < regions[index].end).then_some(index)
}

impl Map<'_> {
    fn containing(&self, address: u32) -> Option<usize> {
        let address = address & !ALIAS;
        let index = self.functions.partition_point(|function| function.start <= address).checked_sub(1)?;
        (address < self.functions[index].end).then_some(index)
    }

    /// The function a value names as data or as an operand: its first address, with or without the Thumb bit.
    fn named(&self, value: u32) -> Option<usize> {
        let index = self.containing(value)?;
        (value & !ALIAS & !1 == self.functions[index].start).then_some(index)
    }
}

#[derive(Clone, Copy, Default)]
struct Reached {
    entry: Option<(u32, &'static str)>,
    body: bool,
}

/// `replaced[i]`: the stock body at i no longer runs from its entry.
fn reach(map: &Map, replaced: &[bool], owned: &[Unit]) -> Vec<Reached> {
    let memory = map.memory;
    let mut cuts: BTreeSet<u32> = map.holes.iter().map(|hole| hole.start).collect();
    let mut pools = HashSet::new();
    {
        let mut cut = |value: u32| {
            let address = value & !ALIAS & !3;
            if within(map.holes, address).is_some() {
                cuts.insert(address);
            }
        };
        for function in map.functions {
            arm_references(memory, function.start, function.end, |_, value, _| cut(value), |at| {
                pools.insert(at);
            });
        }
        for unit in owned {
            unit.references(memory, |_, value, _| cut(value));
        }
        for hole in map.holes {
            for at in (hole.start..hole.end).step_by(4) {
                if !pools.contains(&at) {
                    memory.at(at).into_iter().for_each(&mut cut);
                }
            }
        }
    }
    let starts: Vec<u32> = cuts.into_iter().collect();
    let pieces: Vec<Piece> = starts
        .iter()
        .enumerate()
        .map(|(index, &start)| {
            let hole = &map.holes[within(map.holes, start).unwrap()];
            Piece { start, end: starts.get(index + 1).map_or(hole.end, |&next| next.min(hole.end)), code: hole.end - hole.start < CODE_GAP }
        })
        .collect();

    let count = map.functions.len();
    let mut reached = vec![Reached::default(); count];
    let mut scanned = vec![false; 2 * count + pieces.len()];
    let tables = count + pieces.len();
    let mut queue = VecDeque::new();
    let mut referrer = vec![u32::MAX; count + pieces.len()];
    let mut note = |reached: &mut Vec<Reached>, queue: &mut VecDeque<usize>, scanned: &mut Vec<bool>, site: u32, value: u32, how: How| {
        let address = value & !ALIAS;
        if within(map.holes, address).is_some() {
            let piece = count + starts.partition_point(|&start| start <= address) - 1;
            if !scanned[piece] {
                scanned[piece] = true;
                referrer[piece] = site;
                queue.push_back(piece);
            }
            return;
        }
        if let (How::Pair | How::Literal, Some(index)) = (how, map.containing(value)) {
            let function = &map.functions[index];
            if address != function.start && !(function.start..function.end).contains(&site) && !scanned[tables + index] {
                scanned[tables + index] = true;
                queue.push_back(tables + index);
            }
        }
        let Some(index) = (if how == How::Branch { map.containing(value) } else { map.named(value) }) else { return };
        if within(map.cut, map.functions[index].start).is_some() {
            return;
        }
        let entry = address & !1 == map.functions[index].start;
        if entry && reached[index].entry.is_none() {
            reached[index].entry = Some((site, how.name()));
        }
        let outside = !(map.functions[index].start..map.functions[index].end).contains(&site);
        reached[index].body |= !entry && outside;
        if referrer[index] == u32::MAX && outside {
            referrer[index] = site;
        }
        if !scanned[index] && (!entry || !replaced[index]) {
            scanned[index] = true;
            queue.push_back(index);
        }
    };
    for &root in map.roots {
        note(&mut reached, &mut queue, &mut scanned, 0, root, How::Word);
    }
    for unit in owned {
        unit.references(memory, |site, value, how| note(&mut reached, &mut queue, &mut scanned, site, value, how));
    }
    while let Some(index) = queue.pop_front() {
        if let Some(function) = index.checked_sub(tables).map(|index| map.functions[index]) {
            for at in (function.start..function.end).step_by(4) {
                if let Some(value) = memory.at(at) {
                    note(&mut reached, &mut queue, &mut scanned, at, value, How::Word);
                }
            }
            continue;
        }
        let (start, end, code) = match map.functions.get(index) {
            Some(function) => (function.start, function.end, true),
            None => {
                let piece = &pieces[index - count];
                if within(map.unread, piece.start).is_some() {
                    continue;
                }
                for at in (piece.start..piece.end).step_by(4) {
                    if !pools.contains(&at) {
                        if let Some(value) = memory.at(at) {
                            note(&mut reached, &mut queue, &mut scanned, at, value, How::Word);
                        }
                    }
                }
                (piece.start, piece.end, piece.code)
            }
        };
        if code {
            arm_references(memory, start, end, |site, value, how| note(&mut reached, &mut queue, &mut scanned, site, value, how), |_| {});
            if memory.at(end - 4).is_some_and(|last| last != 0 && !leaves(last)) && !pools.contains(&(end - 4)) {
                note(&mut reached, &mut queue, &mut scanned, end - 4, end, How::Branch);
            }
        }
    }
    if let Ok(trace) = env::var("OWNERMAP_TRACE") {
        let mut at = hex(&trace);
        for _ in 0..40 {
            let node = map.containing(at).or_else(|| within(map.holes, at).map(|_| count + starts.partition_point(|&start| start <= at) - 1));
            let Some(node) = node else {
                eprintln!("{at:x} outside stock");
                break;
            };
            let start = map.functions.get(node).map_or_else(|| pieces[node - count].start, |function| function.start);
            eprintln!("{at:x} in {} {start:x} from {:x}", if node < count { "function" } else { "data" }, referrer[node]);
            at = referrer[node];
        }
    }
    reached
}

fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let image = Memory { words: bytes_to_words(&fs::read(&arguments[0]).expect("the image")) };
    let mut stock = Memory { words: vec![0; image.words.len()] };
    let mut regions = Vec::new();
    let reviewed = fs::read_to_string(&arguments[3]).expect("the roots");
    let (ranges, single): (Vec<&str>, Vec<&str>) =
        reviewed.lines().filter_map(|line| line.split('#').next()).flat_map(str::split_whitespace).partition(|text| text.contains('-'));
    let roots: Vec<u32> = single.into_iter().map(hex).collect();
    let region = |range: &str| range.split_once('-').map(|(start, end)| Region { start: hex(start), end: hex(end) });
    let (cut, unread): (Vec<&str>, Vec<&str>) = ranges.into_iter().partition(|range| range.starts_with('!'));
    let mut cut: Vec<Region> = cut.into_iter().filter_map(|range| region(&range[1..])).collect();
    let mut unread: Vec<Region> = unread.into_iter().filter_map(region).collect();
    cut.sort_by_key(|region| region.start);
    unread.sort_by_key(|region| region.start);
    for file in &arguments[4..] {
        let (path, base) = file.split_once(':').expect("FILE:BASE");
        let (words, start) = (bytes_to_words(&fs::read(path).expect("a stock file")), hex(base));
        stock.words[(start / 4) as usize..][..words.len()].copy_from_slice(&words);
        regions.push(Region { start, end: start + 4 * words.len() as u32 });
    }
    regions.sort_by_key(|region| region.start);
    let mut functions: Vec<Function> = fs::read_to_string(&arguments[2])
        .expect("the function list")
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let start: u32 = fields.next().unwrap().parse().expect("a decimal address");
            Function { start, end: start + fields.next().unwrap().parse::<u32>().expect("a size") }
        })
        .collect();
    functions.sort_by_key(|function| function.start);
    let units: Vec<Unit> = fs::read_to_string(&arguments[1])
        .expect("the unit list")
        .lines()
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            Unit { start: hex(fields[0]), end: hex(fields[1]), exec: fields[2] == "x", close: fields[3].parse::<u32>().expect("a count") * 32 <= hex(fields[1]) - hex(fields[0]), name: fields[5].rsplit('/').next().unwrap().to_owned(), runs: fields.get(6).map_or_else(Vec::new, |runs| runs.split(',').filter_map(|run| run.split_once(':')).map(|(at, kind)| (hex(at), kind.as_bytes()[0])).collect()) }
        })
        .collect();
    let unit_at = |address: u32| units.iter().filter(|unit| unit.exec && unit.start <= address && address < unit.end).min_by_key(|unit| unit.end - unit.start);

    let mut holes = Vec::new();
    for region in &regions {
        let mut at = region.start;
        for function in functions.iter().filter(|function| function.start >= region.start && function.start < region.end) {
            if function.start > at {
                holes.push(Region { start: at, end: function.start });
            }
            at = at.max(function.end);
        }
        if at < region.end {
            holes.push(Region { start: at, end: region.end });
        }
    }

    let entries: Vec<(&str, String)> = functions
        .iter()
        .map(|function| {
            let (old, new) = (stock.at(function.start).unwrap_or(0), image.at(function.start).unwrap_or(0));
            if old == new {
                // A unit placed over stock can keep the first word.
                return match unit_at(function.start) {
                    Some(unit) if unit.close && (function.start..function.end.min(unit.end)).step_by(4).any(|at| stock.at(at) != image.at(at)) => {
                        ("placed", unit.name.clone())
                    }
                    Some(unit) if unit.close && function.end <= unit.end => ("same-bytes", unit.name.clone()),
                    _ => ("stock", String::new()),
                };
            }
            if new == 0xe51f_f004 {
                let target = image.at(function.start + 4).unwrap_or(0) & !1;
                if let Some(unit) = unit_at(target) {
                    return ("branch", unit.name.clone());
                }
            }
            if UNDEFINED.contains(&new) {
                return ("filled", String::new());
            }
            if new & 0xff00_0000 == 0xea00_0000 {
                let target = function.start.wrapping_add(8).wrapping_add(((new << 8) as i32 >> 6) as u32);
                if let Some(unit) = unit_at(target) {
                    return ("branch", unit.name.clone());
                }
                if unit_at(function.start).is_none() {
                    return ("branch-unknown", format!("{target:x}"));
                }
            }
            match unit_at(function.start) {
                Some(unit) => ("placed", unit.name.clone()),
                None => ("changed-unknown", format!("{new:08x}")),
            }
        })
        .collect();
    let replaced: Vec<bool> = entries.iter().map(|(entry, _)| !matches!(*entry, "stock")).collect();

    let live = reach(&Map { functions: &functions, memory: &image, holes: &holes, roots: &roots, unread: &unread, cut: &cut }, &replaced, &units);
    let before = reach(&Map { functions: &functions, memory: &stock, holes: &holes, roots: &roots, unread: &[], cut: &cut }, &vec![false; functions.len()], &[]);
    for (index, function) in functions.iter().enumerate() {
        let changed = (function.start..function.end).step_by(4).filter(|&at| stock.at(at) != image.at(at)).count();
        let (site, how) = live[index].entry.unwrap_or((0, "-"));
        println!(
            "{:x}\t{}\t{}\t{}\t{changed}\t{}\t{}\t{}\t{site:x}\t{how}",
            function.start,
            function.end - function.start,
            entries[index].0,
            if entries[index].1.is_empty() { "-" } else { &entries[index].1 },
            live[index].entry.is_some() as u8,
            before[index].entry.is_some() as u8,
            live[index].body as u8,
        );
    }
}
