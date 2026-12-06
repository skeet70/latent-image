//! The typed form of the engine block `[0x009571d0,0x00957600)` and the
//! last-move pair `0x01467580`/`0x01467584`.

use super::frame::{word, FrameDepth, MenuClass, RowIndex, RowToken, ScrollTop, VisibleCount, VisibleOrdinal};
use super::block::RecordAddress;
use super::tree::{NodeRef, NodeWord10, REGISTRY_SLOTS};

pub const ROW_STATES: usize = 0x4f;
pub const STACK_FRAMES: usize = 10;

/// A row-state word: the answer of `FUN_00d52684`, which the engine stores as
/// it is. Rows below `DISABLED` are selectable.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowState(u32);

impl RowState {
    pub const OFFERED: Self = Self(0);
    pub const VARIANT: Self = Self(1);
    pub const DISABLED: Self = Self(2);
    pub const HIDDEN: Self = Self(3);

    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }
}

word!(
    /// Rows of the open node, `0x009571e8`.
    RowCount
);
word!(
    /// Index into `EngineState::stack`, `0x009575f4`; pops below the first
    /// frame wrap it.
    StackDepth
);

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuOpen {
    Closed = 0,
    Open = 1,
}

impl MenuOpen {
    pub const fn parse(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Closed),
            1 => Some(Self::Open),
            _ => None,
        }
    }

    pub const fn raw(self) -> u32 {
        self as u32
    }
}

/// Cursor, visible ordinal, visible count and scroll top: the live words at
/// `0x009571d8`, the saved copy at `0x0095732c` and each cursor-stack entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CursorFrame {
    pub cursor: RowIndex,
    pub ordinal: VisibleOrdinal,
    pub count: VisibleCount,
    pub scroll: ScrollTop,
}

impl CursorFrame {
    pub const ZERO: Self = Self {
        cursor: RowIndex::new(0),
        ordinal: VisibleOrdinal::new(0),
        count: VisibleCount::new(0),
        scroll: ScrollTop::new(0),
    };
}

/// The moved row's class and cursor token, written by `0xbf9f44`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LastMove {
    pub class: MenuClass,
    pub token: RowToken,
}

/// The block's node word: a node of the composed tables, or the record at
/// any other address, 0 included, whose words stock reads from memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenNode {
    Tree(NodeRef),
    Record(RecordAddress),
}

impl OpenNode {
    /// The word an all-zero block holds.
    pub const NONE: Self = Self::Record(RecordAddress::new(0));
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EngineState {
    pub node: OpenNode,
    pub word10: NodeWord10,
    /// Bytes `0x009571d6..0x009571d8`, which the engine never writes.
    pub word10_high: [u8; 2],
    pub live: CursorFrame,
    pub total: RowCount,
    pub visible_at_open: VisibleCount,
    pub row_states: [RowState; ROW_STATES],
    pub saved: CursorFrame,
    /// Row tokens by registry index.
    pub remembered: [RowToken; REGISTRY_SLOTS],
    pub stack: [CursorFrame; STACK_FRAMES],
    pub depth: StackDepth,
    pub push_classifier: FrameDepth,
    pub menu_open: MenuOpen,
    pub last_move: LastMove,
}

impl EngineState {
    /// The state an all-zero block decodes to.
    pub const EMPTY: Self = Self {
        node: OpenNode::NONE,
        word10: NodeWord10::new(0),
        word10_high: [0; 2],
        live: CursorFrame::ZERO,
        total: RowCount::new(0),
        visible_at_open: VisibleCount::new(0),
        row_states: [RowState::OFFERED; ROW_STATES],
        saved: CursorFrame::ZERO,
        remembered: [RowToken::new(0); REGISTRY_SLOTS],
        stack: [CursorFrame::ZERO; STACK_FRAMES],
        depth: StackDepth::new(0),
        push_classifier: FrameDepth::Root,
        menu_open: MenuOpen::Closed,
        last_move: LastMove { class: MenuClass::new(0), token: RowToken::new(0) },
    };
}
