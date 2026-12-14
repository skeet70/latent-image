use std::fmt;

use serde::Serialize;

pub const WINDOWS: [(u32, usize); 6] = [
    (0x40aca920, 32),
    (0x40aca940, 224),
    (0x40acaa20, 224),
    (0x40acab00, 160),
    (0x40acaba0, 224),
    (0x40acac80, 64),
];
pub const WIRE_BYTES: usize = 928;
pub type Wire = [u8; WIRE_BYTES];

const SLOT_BYTES: usize = 32;
const A_ROWS: usize = 18;
const B_ROWS: usize = 8;
const IDENTITY_BYTES: usize = 32;
const B_OFFSET: usize = IDENTITY_BYTES + (1 + A_ROWS) * SLOT_BYTES;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "presence")]
pub enum Transcript {
    Missing,
    Present {
        a: LaneTranscript,
        b: LaneTranscript,
        outcome: Outcome,
    },
}

impl Transcript {
    pub fn is_full_mode1(&self) -> bool {
        matches!(self, Self::Present { outcome: Outcome::FullMode1, .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Incomplete,
    Terminal,
    Complete,
    FullMode1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    A,
    B,
}

impl Lane {
    const fn capacity(self) -> usize {
        match self {
            Self::A => A_ROWS,
            Self::B => B_ROWS,
        }
    }

    const fn descriptor(self) -> u32 {
        match self {
            Self::A => 0x40063424,
            Self::B => 0x400f33e4,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct LaneTranscript {
    pub rows: Vec<Row>,
    pub loss: Loss,
    pub completion: LaneCompletion,
    pub outstanding: Option<Outstanding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Loss {
    None,
    Dropped(u32),
    Saturated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaneCompletion {
    Incomplete,
    Complete,
    Terminal { installer_status: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outstanding {
    Mode,
    Clear,
    Installer,
    Submit(TaskId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum TaskId {
    Root = 104,
    PrimaryIdle = 102,
    SecondaryIdle = 103,
    Standby = 93,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Row {
    pub sequence: u32,
    pub tag: Tag,
    pub count: u32,
    pub a: u32,
    pub b: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub phase: Phase,
    pub kind: Kind,
}

impl Tag {
    pub const fn raw(self) -> u32 {
        self.phase as u32 * 256 + self.kind as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum Phase {
    Setup = 0,
    Root = 1,
    Callback = 2,
    Idle = 3,
    Secondary = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum Kind {
    Entry = 1,
    IntentToReturn = 2,
    ModeBegin = 3,
    ModeReturn = 4,
    ClearBegin = 5,
    VoidReturn = 6,
    InstallerBegin = 7,
    InstallerReturn = 8,
    Terminal = 9,
    SubmitBegin = 10,
    SubmitReturn = 11,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Identity,
    CursorOutOfBounds { lane: Lane, committed: u32 },
    ReservedHeader { lane: Lane },
    LossBeforeCapacity { lane: Lane },
    Torn { lane: Lane, sequence: u32 },
    ReservedRow { lane: Lane, sequence: u32 },
    UnexpectedEvent { lane: Lane, sequence: u32 },
    InvalidPayload { lane: Lane, sequence: u32 },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity => f.write_str("startup dispatch wire identity mismatch"),
            Self::CursorOutOfBounds { lane, committed } => {
                write!(f, "startup dispatch lane {lane:?} cursor {committed} exceeds capacity")
            }
            Self::ReservedHeader { lane } => {
                write!(f, "startup dispatch lane {lane:?} has nonzero reserved header bytes")
            }
            Self::LossBeforeCapacity { lane } => {
                write!(f, "startup dispatch lane {lane:?} reports loss before capacity")
            }
            Self::Torn { lane, sequence } => {
                write!(f, "startup dispatch lane {lane:?} row {sequence} disagrees with the cursor")
            }
            Self::ReservedRow { lane, sequence } => {
                write!(f, "startup dispatch lane {lane:?} row {sequence} has nonzero reserved bytes")
            }
            Self::UnexpectedEvent { lane, sequence } => {
                write!(f, "startup dispatch lane {lane:?} row {sequence} is out of order")
            }
            Self::InvalidPayload { lane, sequence } => {
                write!(f, "startup dispatch lane {lane:?} row {sequence} has invalid payload")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRole { StartupDispatch = 1, NoCharge = 2 }

pub fn decode(expected_identity: &[u8; 32], bytes: Option<&Wire>) -> Result<Transcript, DecodeError> {
    decode_for_role(ImageRole::StartupDispatch, expected_identity, bytes)
}

pub fn decode_for_role(role: ImageRole, expected_identity: &[u8; 32], bytes: Option<&Wire>) -> Result<Transcript, DecodeError> {
    let Some(bytes) = bytes else {
        return Ok(Transcript::Missing);
    };
    let identity = &bytes[..IDENTITY_BYTES];
    if identity != expected_identity
        || &identity[..8] != b"XM1SDDSP"
        || word(identity, 8) != 1
        || word(identity, 12) != role as u32
        || all_zero(&identity[16..])
    {
        return Err(DecodeError::Identity);
    }

    let mut a = LaneDecoder::new(Lane::A, &bytes[IDENTITY_BYTES..B_OFFSET])?;
    let (a_completion, mode1) = primary(&mut a)?;
    let a = a.finish(a_completion)?;
    let mut b = LaneDecoder::new(Lane::B, &bytes[B_OFFSET..])?;
    let b_completion = if b.phase(Phase::Secondary, 0xd0af0, &[TaskId::SecondaryIdle, TaskId::Standby])?
        && b.phase(Phase::Callback, 0xd0a6c, &[])?
    {
        LaneCompletion::Complete
    } else {
        LaneCompletion::Incomplete
    };
    let b = b.finish(b_completion)?;

    let outcome = match (a.completion, b.completion, a.loss, b.loss) {
        (LaneCompletion::Terminal { .. }, _, _, _) => Outcome::Terminal,
        (LaneCompletion::Complete, LaneCompletion::Complete, Loss::None, Loss::None) => {
            if mode1 {
                Outcome::FullMode1
            } else {
                Outcome::Complete
            }
        }
        _ => Outcome::Incomplete,
    };
    Ok(Transcript::Present { a, b, outcome })
}

fn primary(decoder: &mut LaneDecoder<'_>) -> Result<(LaneCompletion, bool), DecodeError> {
    let phase = Phase::Setup;
    decoder.event(phase, Kind::Entry, Payload::Exact(0x40a00, 0))?;
    let Some(mode) = decoder.call(phase, Outstanding::Mode)? else {
        return Ok((LaneCompletion::Incomplete, false));
    };
    let mode1 = mode.a == 1;
    if mode1 && decoder.call(phase, Outstanding::Clear)?.is_none() {
        return Ok((LaneCompletion::Incomplete, mode1));
    }
    let Some(installer) = decoder.call(phase, Outstanding::Installer)? else {
        return Ok((LaneCompletion::Incomplete, mode1));
    };
    let completion = if installer.a != 0 {
        if decoder.event(phase, Kind::Terminal, Payload::Exact(1, 0))?.is_some() {
            LaneCompletion::Terminal { installer_status: installer.a }
        } else {
            LaneCompletion::Incomplete
        }
    } else if decoder.intent_to_return(phase)?
        && decoder.phase(Phase::Root, 0x40a38, &[TaskId::Root])?
        && decoder.phase(Phase::Idle, 0x40a40, &[TaskId::PrimaryIdle])?
        && decoder.phase(Phase::Callback, 0x40a6c, &[])?
    {
        LaneCompletion::Complete
    } else {
        LaneCompletion::Incomplete
    };
    Ok((completion, mode1))
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| byte == 0)
}

#[derive(Clone, Copy)]
enum Payload {
    Exact(u32, u32),
    RawA,
    RawB(u32),
}

impl Payload {
    fn accepts(self, a: u32, b: u32) -> bool {
        match self {
            Self::Exact(expected_a, expected_b) => (a, b) == (expected_a, expected_b),
            Self::RawA => b == 0,
            Self::RawB(expected_a) => a == expected_a,
        }
    }
}

struct LaneDecoder<'a> {
    lane: Lane,
    committed_rows: std::slice::ChunksExact<'a, u8>,
    rows: Vec<Row>,
    loss: Loss,
    outstanding: Option<Outstanding>,
}

impl<'a> LaneDecoder<'a> {
    fn new(lane: Lane, bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let committed = word(bytes, 0);
        let capacity = lane.capacity();
        if committed as usize > capacity {
            return Err(DecodeError::CursorOutOfBounds { lane, committed });
        }
        if !all_zero(&bytes[8..SLOT_BYTES]) {
            return Err(DecodeError::ReservedHeader { lane });
        }
        let loss = match word(bytes, 4) {
            0 => Loss::None,
            _ if (committed as usize) < capacity => return Err(DecodeError::LossBeforeCapacity { lane }),
            u32::MAX => Loss::Saturated,
            dropped => Loss::Dropped(dropped),
        };
        let slots = &bytes[SLOT_BYTES..];
        let (opened, unopened) = slots.split_at(committed as usize * SLOT_BYTES);
        let committed_rows = opened.chunks_exact(SLOT_BYTES);
        for (index, row) in committed_rows.clone().enumerate() {
            let sequence = index as u32 + 1;
            if word(row, 0) != sequence {
                return Err(DecodeError::Torn { lane, sequence });
            }
            if !all_zero(&row[20..]) {
                return Err(DecodeError::ReservedRow { lane, sequence });
            }
        }
        for (index, row) in unopened.chunks_exact(SLOT_BYTES).enumerate() {
            if !all_zero(row) {
                return Err(DecodeError::Torn { lane, sequence: committed + index as u32 + 1 });
            }
        }
        Ok(Self {
            lane,
            committed_rows,
            rows: Vec::with_capacity(committed as usize),
            loss,
            outstanding: None,
        })
    }

    fn event(&mut self, phase: Phase, kind: Kind, payload: Payload) -> Result<Option<Row>, DecodeError> {
        let Some(bytes) = self.committed_rows.next() else {
            return Ok(None);
        };
        let lane = self.lane;
        let sequence = word(bytes, 0);
        let tag = Tag { phase, kind };
        if word(bytes, 4) != tag.raw() {
            return Err(DecodeError::UnexpectedEvent { lane, sequence });
        }
        let a = word(bytes, 12);
        let b = word(bytes, 16);
        if !payload.accepts(a, b) {
            return Err(DecodeError::InvalidPayload { lane, sequence });
        }
        let row = Row { sequence, tag, count: word(bytes, 8), a, b };
        self.rows.push(row);
        Ok(Some(row))
    }

    fn call(&mut self, phase: Phase, call: Outstanding) -> Result<Option<Row>, DecodeError> {
        use Kind::*;
        use Payload::{Exact, RawA, RawB};
        let (begin, begin_payload, end, end_payload) = match call {
            Outstanding::Mode => (ModeBegin, Exact(0, 0), ModeReturn, RawA),
            Outstanding::Clear => (ClearBegin, Exact(0x89ec00, 0x8ae00), VoidReturn, Exact(0, 0)),
            Outstanding::Installer => (InstallerBegin, Exact(0, 0), InstallerReturn, RawA),
            Outstanding::Submit(id) => {
                let id = id as u32;
                (SubmitBegin, Exact(id, self.lane.descriptor()), SubmitReturn, RawB(id))
            }
        };
        if self.event(phase, begin, begin_payload)?.is_none() {
            return Ok(None);
        }
        let result = self.event(phase, end, end_payload)?;
        self.outstanding = result.is_none().then_some(call);
        Ok(result)
    }

    fn intent_to_return(&mut self, phase: Phase) -> Result<bool, DecodeError> {
        let value = if phase == Phase::Callback { 0x69cc6c } else { 0 };
        Ok(self.event(phase, Kind::IntentToReturn, Payload::Exact(value, 0))?.is_some())
    }

    fn phase(&mut self, phase: Phase, lr: u32, tasks: &[TaskId]) -> Result<bool, DecodeError> {
        if self.event(phase, Kind::Entry, Payload::Exact(lr, 0))?.is_none() {
            return Ok(false);
        }
        for &task in tasks {
            if self.call(phase, Outstanding::Submit(task))?.is_none() {
                return Ok(false);
            }
        }
        self.intent_to_return(phase)
    }

    fn finish(mut self, completion: LaneCompletion) -> Result<LaneTranscript, DecodeError> {
        if let Some(extra) = self.committed_rows.next() {
            return Err(DecodeError::UnexpectedEvent { lane: self.lane, sequence: word(extra, 0) });
        }
        Ok(LaneTranscript { rows: self.rows, loss: self.loss, completion, outstanding: self.outstanding })
    }
}

#[cfg(test)]
mod tests {
    use super::{DecodeError, ImageRole, Kind, Lane, LaneCompletion, Loss, Outcome, Outstanding, TaskId, Transcript, Wire, decode, decode_for_role};

    const IDENTITY: [u8; 32] = *b"XM1SDDSP\x01\x00\x00\x00\x01\x00\x00\x00\xb1\x2d\x45\xd8\xdd\xeb\x22\x56\x6e\xdb\xa8\x46\x97\x3c\x59\xbd";
    const A: [[u32; 5]; 18] = [
        [1, 0x001, 0x12345678, 0x40a00, 0],
        [2, 0x003, 0x12345678, 0, 0],
        [3, 0x004, 0x12345678, 1, 0],
        [4, 0x005, 0x12345678, 0x89ec00, 0x8ae00],
        [5, 0x006, 0x12345678, 0, 0],
        [6, 0x007, 0x12345678, 0, 0],
        [7, 0x008, 0x12345678, 0, 0],
        [8, 0x002, 0x12345678, 0, 0],
        [9, 0x101, 0x12345678, 0x40a38, 0],
        [10, 0x10a, 0x12345678, 104, 0x40063424],
        [11, 0x10b, 0x12345678, 104, 0],
        [12, 0x102, 0x12345678, 0, 0],
        [13, 0x301, 0x12345678, 0x40a40, 0],
        [14, 0x30a, 0x12345678, 102, 0x40063424],
        [15, 0x30b, 0x12345678, 102, 7],
        [16, 0x302, 0x12345678, 0, 0],
        [17, 0x201, 0x12345678, 0x40a6c, 0],
        [18, 0x202, 0x12345678, 0x69cc6c, 0],
    ];
    const B: [[u32; 5]; 8] = [
        [1, 0x401, 0x12345678, 0xd0af0, 0],
        [2, 0x40a, 0x12345678, 103, 0x400f33e4],
        [3, 0x40b, 0x12345678, 103, 0xffffffe7],
        [4, 0x40a, 0x12345678, 93, 0x400f33e4],
        [5, 0x40b, 0x12345678, 93, 0xdeadbeef],
        [6, 0x402, 0x12345678, 0, 0],
        [7, 0x201, 0x12345678, 0xd0a6c, 0],
        [8, 0x202, 0x12345678, 0x69cc6c, 0],
    ];

    fn put(wire: &mut Wire, offset: usize, value: u32) {
        wire[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn fixture(a: &[[u32; 5]], b: &[[u32; 5]]) -> Wire {
        let mut wire = [0; 928];
        wire[..32].copy_from_slice(&IDENTITY);
        for (header, rows) in [(32, a), (640, b)] {
            put(&mut wire, header, rows.len() as u32);
            for (index, row) in rows.iter().enumerate() {
                for (field, &value) in row.iter().enumerate() {
                    put(&mut wire, header + (index + 1) * 32 + field * 4, value);
                }
            }
        }
        wire
    }

    #[test]
    fn full_mode1_preserves_each_raw_sample_and_independent_status() {
        let transcript = decode(&IDENTITY, Some(&fixture(&A, &B))).unwrap();
        assert!(transcript.is_full_mode1());
        let Transcript::Present { a, b, outcome: Outcome::FullMode1 } = transcript else {
            panic!("expected full transcript");
        };
        for (lane, expected) in [(&a, A.as_slice()), (&b, B.as_slice())] {
            let facts: Vec<_> = lane.rows.iter().map(|row| [row.sequence, row.tag.raw(), row.count, row.a, row.b]).collect();
            assert_eq!(facts.as_slice(), expected);
        }
    }

    #[test]
    fn distinguishes_missing_empty_and_outstanding_prefixes() {
        assert_eq!(decode(&IDENTITY, None), Ok(Transcript::Missing));
        let Transcript::Present { a, b, outcome: Outcome::Incomplete } =
            decode(&IDENTITY, Some(&fixture(&[], &[]))).unwrap()
        else {
            panic!("expected empty transcript");
        };
        assert!(a.rows.is_empty() && b.rows.is_empty());
        assert_eq!(a.outstanding, None);
        assert_eq!(b.outstanding, None);

        let Transcript::Present { a, b, outcome: Outcome::Incomplete } =
            decode(&IDENTITY, Some(&fixture(&A[..2], &B[..4]))).unwrap()
        else {
            panic!("expected retained begins");
        };
        assert_eq!(a.outstanding, Some(Outstanding::Mode));
        assert_eq!(b.outstanding, Some(Outstanding::Submit(TaskId::Standby)));
        assert_eq!(b.rows.last().unwrap().tag.kind, Kind::SubmitBegin);
        assert_eq!(b.loss, Loss::None);
    }

    #[test]
    fn nonmode1_can_close_without_becoming_full_mode1() {
        for raw in [0, 2, u32::MAX] {
            let mut a = A;
            a[2][3] = raw;
            a.copy_within(5..18, 3);
            for (index, row) in a[..16].iter_mut().enumerate() {
                row[0] = index as u32 + 1;
            }
            let transcript = decode(&IDENTITY, Some(&fixture(&a[..16], &B))).unwrap();
            assert!(!transcript.is_full_mode1());
            assert!(matches!(transcript, Transcript::Present { outcome: Outcome::Complete, .. }));
        }
    }

    #[test]
    fn terminal_requires_nonzero_installer_return_and_ends_lane_a() {
        let mut a = A;
        a[6][3] = 0x80000000;
        let Transcript::Present { a: prefix, outcome: Outcome::Incomplete, .. } =
            decode(&IDENTITY, Some(&fixture(&a[..7], &[]))).unwrap()
        else {
            panic!("installer result without terminal marker is incomplete");
        };
        assert_eq!(prefix.completion, LaneCompletion::Incomplete);
        assert_eq!(prefix.outstanding, None);
        assert_eq!(
            decode(&IDENTITY, Some(&fixture(&a[..8], &[]))),
            Err(DecodeError::UnexpectedEvent { lane: Lane::A, sequence: 8 }),
        );

        a[7] = [8, 9, 0x12345678, 1, 0];
        let Transcript::Present { a: terminal, outcome: Outcome::Terminal, .. } =
            decode(&IDENTITY, Some(&fixture(&a[..8], &[]))).unwrap()
        else {
            panic!("expected observed terminal");
        };
        assert_eq!(terminal.completion, LaneCompletion::Terminal { installer_status: 0x80000000 });
        assert_eq!(
            decode(&IDENTITY, Some(&fixture(&a[..9], &[]))),
            Err(DecodeError::UnexpectedEvent { lane: Lane::A, sequence: 9 }),
        );
        a[6][3] = 0;
        assert_eq!(
            decode(&IDENTITY, Some(&fixture(&a[..8], &[]))),
            Err(DecodeError::UnexpectedEvent { lane: Lane::A, sequence: 8 }),
        );
        a[6] = [7, 9, 0x12345678, 1, 0];
        assert_eq!(
            decode(&IDENTITY, Some(&fixture(&a[..7], &[]))),
            Err(DecodeError::UnexpectedEvent { lane: Lane::A, sequence: 7 }),
        );
    }

    #[test]
    fn loss_requires_a_full_lane_and_does_not_relabel_committed_events() {
        let mut wire = fixture(&A, &B);
        put(&mut wire, 36, 3);
        put(&mut wire, 644, u32::MAX);
        let Transcript::Present { a, b, outcome: Outcome::Incomplete } = decode(&IDENTITY, Some(&wire)).unwrap() else {
            panic!("loss prevents full qualification");
        };
        assert_eq!(a.loss, Loss::Dropped(3));
        assert_eq!(b.loss, Loss::Saturated);
        assert_eq!(a.completion, LaneCompletion::Complete);
        assert_eq!(b.outstanding, None);

        let mut wire = fixture(&A[..17], &B);
        put(&mut wire, 36, 1);
        assert_eq!(decode(&IDENTITY, Some(&wire)), Err(DecodeError::LossBeforeCapacity { lane: Lane::A }));
    }

    #[test]
    fn rejects_reserved_payload_order_and_torn_publication() {
        for (offset, value, error) in [
            (40, 1, DecodeError::ReservedHeader { lane: Lane::A }),
            (84, 1, DecodeError::ReservedRow { lane: Lane::A, sequence: 1 }),
            (32, 19, DecodeError::CursorOutOfBounds { lane: Lane::A, committed: 19 }),
            (32, 17, DecodeError::Torn { lane: Lane::A, sequence: 18 }),
            (64, 0, DecodeError::Torn { lane: Lane::A, sequence: 1 }),
            (708, 0x40b, DecodeError::UnexpectedEvent { lane: Lane::B, sequence: 2 }),
            (716, 0x01000067, DecodeError::InvalidPayload { lane: Lane::B, sequence: 2 }),
            (720, 0x40063424, DecodeError::InvalidPayload { lane: Lane::B, sequence: 2 }),
            (140, 2, DecodeError::UnexpectedEvent { lane: Lane::A, sequence: 4 }),
        ] {
            let mut wire = fixture(&A, &B);
            put(&mut wire, offset, value);
            assert_eq!(decode(&IDENTITY, Some(&wire)), Err(error));
        }
        let mut wire = fixture(&A[..1], &[]);
        put(&mut wire, 100, 3);
        assert_eq!(decode(&IDENTITY, Some(&wire)), Err(DecodeError::Torn { lane: Lane::A, sequence: 2 }));
    }

    #[test]
    fn rejects_identity_mismatch_and_invalid_manifest_identity() {
        for (offset, value) in [(0, b'x'), (8, 2), (12, 2), (31, 0)] {
            let mut wire = fixture(&[], &[]);
            wire[offset] = value;
            assert_eq!(decode(&IDENTITY, Some(&wire)), Err(DecodeError::Identity));
            if offset < 16 {
                let matching_manifest = wire[..32].try_into().unwrap();
                assert_eq!(decode(&matching_manifest, Some(&wire)), Err(DecodeError::Identity));
            }
        }
        let mut wire = fixture(&[], &[]);
        wire[16..32].fill(0);
        let matching_manifest = wire[..32].try_into().unwrap();
        assert_eq!(decode(&matching_manifest, Some(&wire)), Err(DecodeError::Identity));
    }

    #[test]
    fn the_no_charge_role_has_a_separate_wire_identity() {
        let mut wire = fixture(&A, &B);
        assert_eq!(decode_for_role(ImageRole::NoCharge, &IDENTITY, Some(&wire)), Err(DecodeError::Identity));
        put(&mut wire, 12, 2);
        let new_identity = wire[..32].try_into().unwrap();
        assert_eq!(decode(&new_identity, Some(&wire)), Err(DecodeError::Identity));
        assert!(decode_for_role(ImageRole::NoCharge, &new_identity, Some(&wire)).unwrap().is_full_mode1());
    }
}
