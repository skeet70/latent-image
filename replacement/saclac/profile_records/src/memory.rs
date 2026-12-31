#![forbid(unsafe_code)]

//! The three stock objects the view reads and writes, and a byte-array stand-in for them.

use core::marker::PhantomData;

use crate::field::Value;
use crate::stock::layout::{RECORD_BYTES, REGISTRY_BYTES, SHARED_BYTES};

/// One of the two profile records.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordIndex {
    First,
    Second,
}

impl RecordIndex {
    pub const fn index(self) -> usize {
        match self {
            RecordIndex::First => 0,
            RecordIndex::Second => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Block {
    Registry,
    Record(RecordIndex),
    Shared,
}

impl Block {
    #[inline(always)]
    const fn bytes(self) -> usize {
        match self {
            Block::Registry => REGISTRY_BYTES,
            Block::Record(_) => RECORD_BYTES,
            Block::Shared => SHARED_BYTES,
        }
    }
}

/// Where a `T` lies in one block: wholly inside it, at an offset that is a multiple of `T`'s
/// alignment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Location<T> {
    block: Block,
    offset: u16,
    value: PhantomData<T>,
}

impl<T: Value> Location<T> {
    #[inline(always)]
    pub(crate) const fn new(block: Block, offset: u16) -> Self {
        assert!(offset as usize + T::BYTES <= block.bytes(), "location outside its block");
        assert!(offset as usize % T::ALIGN == 0, "misaligned location");
        Self { block, offset, value: PhantomData }
    }

    /// The same place holding a `U` of the same width.
    #[inline(always)]
    pub(crate) const fn retype<U: Value>(self) -> Location<U> { Location::new(self.block, self.offset) }
}

impl<T> Location<T> {
    pub(crate) const fn block(&self) -> Block { self.block }

    pub(crate) const fn offset(&self) -> u16 { self.offset }
}

/// Scalar accesses are single loads and stores of their width. Byte blocks are copied in
/// ascending order, each access the widest the offset's alignment and the bytes left allow.
pub trait Memory {
    fn read_u8(&self, at: Location<u8>) -> u8;
    fn read_u16(&self, at: Location<u16>) -> u16;
    fn read_u32(&self, at: Location<u32>) -> u32;
    fn write_u8(&mut self, at: Location<u8>, value: u8);
    fn write_u16(&mut self, at: Location<u16>, value: u16);
    fn write_u32(&mut self, at: Location<u32>, value: u32);

    fn read_bytes<const N: usize>(&self, at: Location<[u8; N]>) -> [u8; N] {
        let mut bytes = [0; N];
        read_span(self, at.block, at.offset, &mut bytes);
        bytes
    }

    fn write_bytes<const N: usize>(&mut self, at: Location<[u8; N]>, bytes: [u8; N]) { write_span(self, at.block, at.offset, &bytes); }
}

/// A place inside a checked span, at `T`'s alignment.
#[inline(always)]
const fn part<T>(block: Block, offset: usize) -> Location<T> { Location { block, offset: offset as u16, value: PhantomData } }

/// How many of `length` bytes lie before the first word boundary.
const fn before_words(offset: usize, length: usize) -> usize {
    let head = offset.wrapping_neg() % 4;
    if head < length { head } else { length }
}

#[inline(never)]
fn read_span<M: Memory + ?Sized>(memory: &M, block: Block, offset: u16, into: &mut [u8]) {
    let mut at = offset as usize;
    let (head, rest) = into.split_at_mut(before_words(at, into.len()));
    let (words, tail) = rest.as_chunks_mut::<4>();
    at = read_short(memory, block, at, head);
    for word in words {
        *word = memory.read_u32(part(block, at)).to_le_bytes();
        at += 4;
    }
    read_short(memory, block, at, tail);
}

/// Fewer than four bytes that cross no word boundary; returns the offset after them.
fn read_short<M: Memory + ?Sized>(memory: &M, block: Block, start: usize, into: &mut [u8]) -> usize {
    let mut index = 0;
    loop {
        let at = start + index;
        match &mut into[index..] {
            [first, second, ..] if at % 2 == 0 => {
                [*first, *second] = memory.read_u16(part(block, at)).to_le_bytes();
                index += 2;
            }
            [first, ..] => {
                *first = memory.read_u8(part(block, at));
                index += 1;
            }
            [] => return at,
        }
    }
}

#[inline(never)]
fn write_span<M: Memory + ?Sized>(memory: &mut M, block: Block, offset: u16, bytes: &[u8]) {
    let mut at = offset as usize;
    let (head, rest) = bytes.split_at(before_words(at, bytes.len()));
    let (words, tail) = rest.as_chunks::<4>();
    at = write_short(memory, block, at, head);
    for word in words {
        memory.write_u32(part(block, at), u32::from_le_bytes(*word));
        at += 4;
    }
    write_short(memory, block, at, tail);
}

/// As `read_short`.
fn write_short<M: Memory + ?Sized>(memory: &mut M, block: Block, start: usize, bytes: &[u8]) -> usize {
    let mut index = 0;
    loop {
        let at = start + index;
        match &bytes[index..] {
            [first, second, ..] if at % 2 == 0 => {
                memory.write_u16(part(block, at), u16::from_le_bytes([*first, *second]));
                index += 2;
            }
            [first, ..] => {
                memory.write_u8(part(block, at), *first);
                index += 1;
            }
            [] => return at,
        }
    }
}

/// The registry, both records and the shared block as plain little-endian bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bytes {
    pub registry: [u8; REGISTRY_BYTES],
    pub records: [[u8; RECORD_BYTES]; 2],
    pub shared: [u8; SHARED_BYTES],
}

impl Default for Bytes {
    fn default() -> Self { Self { registry: [0; REGISTRY_BYTES], records: [[0; RECORD_BYTES]; 2], shared: [0; SHARED_BYTES] } }
}

impl Bytes {
    fn span<T: Value>(&self, at: Location<T>) -> &[u8] {
        let block: &[u8] = match at.block {
            Block::Registry => &self.registry,
            Block::Record(record) => &self.records[record.index()],
            Block::Shared => &self.shared,
        };
        &block[at.offset as usize..][..T::BYTES]
    }

    fn span_mut<T: Value>(&mut self, at: Location<T>) -> &mut [u8] {
        let block: &mut [u8] = match at.block {
            Block::Registry => &mut self.registry,
            Block::Record(record) => &mut self.records[record.index()],
            Block::Shared => &mut self.shared,
        };
        &mut block[at.offset as usize..][..T::BYTES]
    }
}

impl Memory for Bytes {
    fn read_u8(&self, at: Location<u8>) -> u8 { self.span(at)[0] }

    fn read_u16(&self, at: Location<u16>) -> u16 { u16::decode(self.span(at)) }

    fn read_u32(&self, at: Location<u32>) -> u32 { u32::decode(self.span(at)) }

    fn write_u8(&mut self, at: Location<u8>, value: u8) { self.span_mut(at)[0] = value }

    fn write_u16(&mut self, at: Location<u16>, value: u16) { value.encode(self.span_mut(at)) }

    fn write_u32(&mut self, at: Location<u32>, value: u32) { value.encode(self.span_mut(at)) }
}
