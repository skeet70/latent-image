#![no_std]

//! The 16-byte trace record and its kind byte. The Haskell mirror of the record layout is
//! `Replacement.Trace.Layout`; the startup journal's container, ring layout and site block live here.

pub const RECORD_BYTES: u32 = 16;

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    RetainedEnter = 1,
    RetainedReturn = 2,
    PeerPost = 3,
    PeerRefused = 4,
    PersistRefused = 5,
    Halt = 6,
    HeapRefusal = 7,
    Panic = 8,
    CompletionTimeout = 9,
    Milestone = 10,
    KernelPost = 11,
    /// A NAND command issuer refused a request the request layer did not stop: (command, detail).
    StorageUntrusted = 12,
    /// A CPU exception reached stock's dispatcher: (pc, type << 24 | fault status bits 0..23).
    Exception = 13,
    /// Words are the device address and the observed value.
    MmioRead = 14,
    /// Words are the device address and the issued value.
    MmioWrite = 15,
    /// Retained code entering an owned entry: (source task << 16 | request code, request header).
    OwnedEnter = 16,
    /// That entry returning: (source task << 16 | request code, residue).
    OwnedReturn = 17,
}

impl Kind {
    pub const fn from_byte(byte: u8) -> Option<Kind> {
        Some(match byte {
            1 => Kind::RetainedEnter,
            2 => Kind::RetainedReturn,
            3 => Kind::PeerPost,
            4 => Kind::PeerRefused,
            5 => Kind::PersistRefused,
            6 => Kind::Halt,
            7 => Kind::HeapRefusal,
            8 => Kind::Panic,
            9 => Kind::CompletionTimeout,
            10 => Kind::Milestone,
            11 => Kind::KernelPost,
            12 => Kind::StorageUntrusted,
            13 => Kind::Exception,
            14 => Kind::MmioRead,
            15 => Kind::MmioWrite,
            16 => Kind::OwnedEnter,
            17 => Kind::OwnedReturn,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    pub clock: u32,
    pub site: u16,
    /// The kind byte without the wrapping ring's lap bit.
    pub kind: u8,
    pub context: u8,
    pub words: [u32; 2],
}

/// The startup journal's `BOOTJ002` container: the J001 sample, a ring header, the ring and its
/// summary.
pub mod journal {
    /// The header tag through byte 15.
    pub const TAG: [u8; 16] = *b"XM1JNL01BOOTJ002";
    /// Bytes 16..168 hold the J001 sample fields.
    pub const SAMPLE_END: u32 = 168;
    /// The shared recorder's digest: five words per core, then the JPEG pending word, its magic and the summary overflows.
    pub const TRACE_OFFSET: u32 = SAMPLE_END;
    pub const TRACE_WORDS: u32 = 14;
    pub const TRACE_BYTES: u32 = TRACE_WORDS * 4;
    /// Record size, capacity, stored, dropped, foreign, clock source, rate, modulus.
    pub const RING_HEADER_BYTES: u32 = 32;
    pub const RECORDS_OFFSET: u32 = TRACE_OFFSET + TRACE_BYTES + RING_HEADER_BYTES;
    /// Keep-first; records past `CAPACITY` continue in the wrapping ring.
    pub const CAPACITY: u32 = 112;
    pub const RECORDS_BYTES: u32 = CAPACITY * super::RECORD_BYTES;
    /// Record size, capacity, written, dropped.
    pub const WRAP_HEADER_BYTES: u32 = 16;
    pub const WRAP_OFFSET: u32 = RECORDS_OFFSET + RECORDS_BYTES;
    /// The latest records, overwritten oldest first; `written` counts every record past `CAPACITY`.
    pub const WRAP_CAPACITY: u32 = 52;
    pub const WRAP_BYTES: u32 = WRAP_CAPACITY * super::RECORD_BYTES;
    /// Summary: used request rows, used retained rows, then the rows.
    pub const SUMMARY_OFFSET: u32 = WRAP_OFFSET + WRAP_HEADER_BYTES + WRAP_BYTES;
    pub const REQUEST_ROWS: u32 = 24;
    pub const RETAINED_ROWS: u32 = 64;
    pub const REQUEST_ROW_BYTES: u32 = 16;
    pub const RETAINED_ROW_BYTES: u32 = 12;
    pub const SUMMARY_BYTES: u32 = 8 + REQUEST_ROWS * REQUEST_ROW_BYTES + RETAINED_ROWS * RETAINED_ROW_BYTES;
    /// Task 28's stack: base, size, fill word, and the bytes from the base still holding the fill.
    pub const STACK_OFFSET: u32 = SUMMARY_OFFSET + SUMMARY_BYTES;
    pub const STACK_FIELD_BYTES: u32 = 16;
    /// Tick cell `0x400c0800` times reload 30000 plus the up-counting kernel timer `0xfff91000`.
    pub const CLOCK_SOURCE: u32 = u32::from_le_bytes(*b"TICK");
    pub const CLOCK_HZ: u32 = 2_996_400;
    /// 0 means 2^32.
    pub const CLOCK_MODULUS: u32 = 0;

    /// The journal's site block (`replacement/file_service/journal-sites.json`).
    pub mod site {
        pub const WORKER: u16 = 0x0a01;
        pub const VOLUME: u16 = 0x0a02;
        pub const CATALOG: u16 = 0x0a03;
        pub const SEARCH: u16 = 0x0a04;
        pub const STORAGE: u16 = 0x0a05;
        pub const HANDLE: u16 = 0x0a06;
        pub const REQUEST: u16 = 0x0a07;
        pub const JOURNAL: u16 = 0x0a08;
        pub const JOURNAL_FINAL: u16 = 0x0a09;
        pub const JOURNAL_PLAY: u16 = 0x0a0a;
    }
}
