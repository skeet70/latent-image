//! Finds the linked units whose sections are in an FFBOOT.
//! elfmatch FFBOOT < LIST_OF_ELF_PATHS
//! elfmatch --placed STOCK < LIST_OF_ELF_PATHS: instead lists the executable sections linked over stock code that hold
//! other words than stock in at least half of their length. STOCK is an image of stock alone, 0 where it has nothing.
//! Output: start, end, exec (x) or data (d), words that differ from the image, section, ELF path, runs of ARM (a),
//! Thumb (t) and data (d) as ADDRESS:KIND. An executable section is listed when an eighth of its words are in the
//! image at its link address, since later units take over retired parts; a data section when half of them are.

use std::{collections::BTreeMap, env, fs, io, io::BufRead};

struct Section {
    start: u32,
    size: u32,
    file: usize,
    exec: bool,
    name: String,
    runs: String,
}

fn half(bytes: &[u8], at: usize) -> usize {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()) as usize
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn sections(elf: &[u8]) -> Vec<Section> {
    const PROGBITS: u32 = 1;
    const ALLOCATED: u32 = 2;
    const EXECUTABLE: u32 = 4;
    if elf.len() < 52 || &elf[..5] != b"\x7fELF\x01" || half(elf, 18) != 40 {
        return Vec::new();
    }
    let (table, entry, count, names) = (word(elf, 32) as usize, half(elf, 46), half(elf, 48), half(elf, 50));
    if entry != 40 || names >= count || table + entry * count > elf.len() {
        return Vec::new();
    }
    let strings = word(elf, table + 40 * names + 16) as usize;
    let mut marks: Vec<(u32, char)> = Vec::new();
    for header in (0..count).map(|index| table + 40 * index).filter(|&header| word(elf, header + 4) == 2) {
        let (symbols, size) = (word(elf, header + 16) as usize, word(elf, header + 20) as usize);
        let text = word(elf, table + 40 * word(elf, header + 24) as usize + 16) as usize;
        for symbol in (symbols..symbols + size).step_by(16) {
            let name = text + word(elf, symbol) as usize;
            let kind = match elf.get(name..name + 3) {
                Some([b'$', kind @ (b'a' | b't' | b'd'), 0 | b'.']) => *kind as char,
                _ => continue,
            };
            marks.push((word(elf, symbol + 4), kind));
        }
    }
    marks.sort_unstable();
    marks.dedup_by_key(|mark| mark.0);
    (0..count)
        .filter_map(|index| {
            let header = table + 40 * index;
            let flags = word(elf, header + 8);
            let (start, file, size) = (word(elf, header + 12), word(elf, header + 16) as usize, word(elf, header + 20));
            if word(elf, header + 4) != PROGBITS || flags & ALLOCATED == 0 || size < 4 || file + size as usize > elf.len() {
                return None;
            }
            let name = &elf[strings + word(elf, header) as usize..];
            let end = name.iter().position(|&byte| byte == 0)?;
            let mut runs: Vec<String> = Vec::new();
            let mut last = ' ';
            for &(at, kind) in marks.iter().filter(|mark| (start..start + size).contains(&mark.0)) {
                if kind != last {
                    runs.push(format!("{:x}:{kind}", at & !0x4000_0000));
                    last = kind;
                }
            }
            let name = String::from_utf8_lossy(&name[..end]).into_owned();
            Some(Section { start, size, file, exec: flags & EXECUTABLE != 0, name, runs: runs.join(",") })
        })
        .collect()
}

fn main() {
    let first = env::args().nth(1).expect("FFBOOT");
    let placed_over_stock = first == "--placed";
    let image = fs::read(if placed_over_stock { env::args().nth(2).expect("STOCK") } else { first }).expect("the image is readable");
    let mut found: BTreeMap<(u32, u32, bool), (u32, String, String, String)> = BTreeMap::new();
    for path in io::stdin().lock().lines().map(|line| line.expect("a path")) {
        let Ok(elf) = fs::read(&path) else { continue };
        for section in sections(&elf) {
            let start = section.start & !0x4000_0000;
            let (from, bytes) = (start as usize, section.size as usize & !3);
            if from < 0x1_0000 || from + bytes > image.len() {
                continue;
            }
            let linked = &elf[section.file..section.file + bytes];
            let placed = &image[from..from + bytes];
            if linked.iter().all(|&byte| byte == linked[0]) {
                continue;
            }
            let differ = linked.chunks_exact(4).zip(placed.chunks_exact(4)).filter(|(a, b)| a != b).count() as u32;
            if placed_over_stock {
                let empty = placed.iter().all(|&byte| byte == 0);
                if section.exec && !empty && differ as usize * 8 >= bytes {
                    println!("{start:x}\t{:x}\t{path}", start + section.size);
                }
                continue;
            }
            if differ as usize * 8 > bytes * if section.exec { 7 } else { 1 } {
                continue;
            }
            let key = (start, start + section.size, section.exec);
            if found.get(&key).is_none_or(|(least, ..)| differ < *least) {
                found.insert(key, (differ, section.name, path.clone(), section.runs));
            }
        }
    }
    let better = |start: u32, end: u32, differ: u32| {
        found.iter().any(|(&(from, to, _), &(least, ..))| from < end && start < to && least < differ && 2 * (to.min(end) - from.max(start)) > end - start)
    };
    for (&(start, end, exec), (differ, name, path, runs)) in &found {
        if better(start, end, *differ) {
            continue;
        }
        println!("{start:x}\t{end:x}\t{}\t{differ}\t{name}\t{path}\t{runs}", if exec { "x" } else { "d" });
    }
}
