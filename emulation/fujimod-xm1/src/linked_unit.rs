//! An owned unit's linked ELF and the single-word faults its code takes, for the native comparisons with stock.
use serde::Serialize;
use std::collections::BTreeMap;

pub struct Elf { pub sections: Vec<(u32, Vec<u8>)>, pub symbols: BTreeMap<String, u32> }
impl Elf {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or("short ELF");
        if bytes.get(..6) != Some(b"\x7fELF\x01\x01".as_slice()) { return Err("not a 32-bit little-endian ELF".into()); }
        let count = u32::from(u16::from_le_bytes(bytes[48..50].try_into().unwrap()));
        let table = word(32)?;
        let mut headers = Vec::new();
        for index in 0..count {
            let mut header = [0u32; 10];
            for (field, value) in header.iter_mut().enumerate() { *value = word((table + 40 * index) as usize + 4 * field)?; }
            headers.push(header);
        }
        let body = |header: &[u32; 10]| bytes.get(header[4] as usize..(header[4] + header[5]) as usize).ok_or("section leaves the ELF");
        let (mut sections, mut symbols) = (Vec::new(), BTreeMap::new());
        for header in &headers {
            match header[1] {
                1 if header[2] & 2 != 0 => sections.push((header[3], body(header)?.to_vec())),
                2 => {
                    let names = body(&headers[header[6] as usize])?;
                    for entry in body(header)?.chunks_exact(16) {
                        let at = |o: usize| u32::from_le_bytes(entry[o..o + 4].try_into().unwrap());
                        let name = names[at(0) as usize..].split(|byte| *byte == 0).next().unwrap();
                        symbols.insert(String::from_utf8_lossy(name).into_owned(), at(4));
                    }
                }
                _ => {}
            }
        }
        Ok(Self { sections, symbols })
    }
}

/// `mrc p14, 0, rd, c2, c0, 0`, which the CPU model refuses, as `movw rd` of 0x4003 on core 0 and 0x5003 on core 1.
#[allow(dead_code)]
pub fn with_identity(bytes: &[u8], core: u32) -> Vec<u8> {
    bytes.chunks_exact(4).flat_map(|word| {
        let word = u32::from_le_bytes(word.try_into().unwrap());
        (if word & 0xffff0fff == 0xee120e10 { 0xe3040003 | core << 16 | word & 0xf000 } else { word }).to_le_bytes()
    }).collect()
}

pub const NOP: u32 = 0xe320f000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Fault { BranchInverted, StoreDropped, CallDropped }

/// The fault an A32 word takes: a conditional branch, a store other than a push, or a call.
pub fn fault(word: u32) -> Option<(Fault, u32)> {
    let (condition, base) = (word >> 28, word >> 16 & 15);
    if condition == 15 { return None; }
    let single = word & 0x0c100000 == 0x04000000 && word & 0x02000010 != 0x02000010;
    let half_or_double = word & 0x0e1000f0 == 0x000000b0 || word & 0x0e1000f0 == 0x000000f0;
    let multiple = word & 0x0e100000 == 0x08000000;
    if (single || half_or_double || multiple) && base != 13 { return Some((Fault::StoreDropped, NOP)); }
    if word & 0x0f000000 == 0x0b000000 || word & 0x0ffffff0 == 0x012fff30 { return Some((Fault::CallDropped, NOP)); }
    if word & 0x0f000000 == 0x0a000000 && condition != 14 { return Some((Fault::BranchInverted, word ^ 1 << 28)); }
    None
}
