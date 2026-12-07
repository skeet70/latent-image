//! The engine wrapper `0xbf95c8`: the kind switch `0xbfa234`, then the
//! snapshot store at the open node's record id. Every kind of the switch is
//! owned, its default arm included; `Refusal` lists the states the composed
//! tables cannot hold.
//!
//! The functions under the switch call each other: an open (`0xbfa800`) that
//! finds no selectable row pops to the parent through the switch, and the step
//! after a pop or push (`0xbfad04`) pops or pushes again on a node of type 5
//! or 7. `Machine::chain` runs those nested calls with an explicit stack: the
//! owned call graph has no cycle.

use core::ops::DerefMut;

use super::block::{self, RecordAddress};
use super::frame::{
    self, FrameCells, FrameDepth, FrameNode, MenuClass, MenuFrameSnapshot, PageNumber, RowIndex, RowToken, RowValues,
    RowsPerPage, ScrollTop, VisibleCount, VisibleOrdinal,
};
use super::frame::{word, NodeId, NodeType};
use super::state::{CursorFrame, EngineState, LastMove, MenuOpen, OpenNode, RowCount, RowState, StackDepth, ROW_STATES, STACK_FRAMES};
use super::tree::{Availability, Child, Node, NodeIndex, NodeWord10, Remember, Tree, Values, Wrap};

word!(
    /// The node word of a stage event, and the node argument the engine passes
    /// to notifications, the initial row and snapshot stores.
    StageNode
);
word!(
    /// Word 2 of a stage event.
    StageId
);
word!(
    /// Word 3 of a stage event.
    StageExtra
);
word!(
    /// The index `FUN_0061ceac` stores a depth-one or depth-two record at.
    SnapshotSlot
);
word!(
    /// A row move's repeat count, the id word of kinds 4 and 5.
    StepCount
);
word!(
    /// Word 0 of `0x00944580`, which `0xbfad04` compares with 1 and 5.
    UiStateWord
);

impl StageId {
    /// The id the engine passes with its own notifications.
    pub const VALUE: Self = Self::new(0x1d);
    /// The id `0xbfa800` passes to the nested pop of an empty node.
    pub const NESTED_POP: Self = Self::new(0x15);
    const SEEK: Self = Self::new(0x17);
    const SEEK_PUSH: Self = Self::new(0x18);
    const NONE: Self = Self::new(0);
}

impl From<NodeId> for StageNode {
    fn from(id: NodeId) -> Self {
        Self::new(id.get())
    }
}

/// The arms of the kind switch `0xbfa234` other than its default.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StageKind {
    Open = 1,
    Close = 2,
    MoveDown = 4,
    MoveUp = 5,
    PopMoveDownPush = 6,
    PopMoveUpPush = 7,
    PushMoveDownPop = 8,
    PushMoveUpPop = 9,
    SeekPushMoveDownPop = 0xa,
    SeekPushMoveUpPop = 0xb,
    Push = 0xe,
    Pop = 0xf,
    PushTwice = 0x10,
    PopTwice = 0x11,
    PopThrice = 0x12,
    Reopen = 0x13,
    Move45 = 0x45,
    Move46 = 0x46,
    Move47 = 0x47,
    Move48 = 0x48,
}

impl StageKind {
    pub const fn parse(raw: u32) -> Option<Self> {
        Some(match raw {
            1 => Self::Open,
            2 => Self::Close,
            4 => Self::MoveDown,
            5 => Self::MoveUp,
            6 => Self::PopMoveDownPush,
            7 => Self::PopMoveUpPush,
            8 => Self::PushMoveDownPop,
            9 => Self::PushMoveUpPop,
            0xa => Self::SeekPushMoveDownPop,
            0xb => Self::SeekPushMoveUpPop,
            0xe => Self::Push,
            0xf => Self::Pop,
            0x10 => Self::PushTwice,
            0x11 => Self::PopTwice,
            0x12 => Self::PopThrice,
            0x13 => Self::Reopen,
            0x45 => Self::Move45,
            0x46 => Self::Move46,
            0x47 => Self::Move47,
            0x48 => Self::Move48,
            _ => return None,
        })
    }

    pub const fn raw(self) -> u32 {
        self as u32
    }
}

/// The four words `0xd4dd2c` passes on: kind, node, id, extra.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StageEvent {
    pub kind: u32,
    pub node: u32,
    pub id: u32,
    pub extra: u32,
}

/// The direction argument of `0xbf9b1c` and `0xbfa800`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    /// `0x15`.
    Down,
    /// `0x16`.
    Up,
}

/// The value `0xd4dd2c`, the rollback bracket, `0xd42a64` and the value post
/// branch on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EngineResult {
    Accepted,
    Rejected,
}

impl EngineResult {
    const fn of(accepted: bool) -> Self {
        if accepted { Self::Accepted } else { Self::Rejected }
    }

    const fn accepted(self) -> bool {
        matches!(self, Self::Accepted)
    }
}

/// A state the composed tables cannot hold, where stock would read or write
/// memory the engine does not model. The guest halts with the code.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// A row-state index past `ROW_STATES`.
    RowStateIndex = 0x12,
    /// A cursor-stack index whose entry is not inside the block.
    StackIndex = 0x13,
    /// A `NodeRef` past the tree's nodes.
    TreeRef = 0x16,
    /// A remembered-row store onto the node, push-classifier or menu-open
    /// word.
    BlockWord = 0x17,
    /// More nested pops and steps than `CHAIN` holds.
    ChainDepth = 0x18,
}

impl Refusal {
    /// The halt argument.
    pub const fn code(self) -> u32 {
        self as u32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Notify {
    pub kind: StageKind,
    pub node: StageNode,
    pub id: StageId,
    pub class: MenuClass,
}

word!(
    /// A settings property `FUN_0061c91c` writes.
    PropertyId
);

impl PropertyId {
    /// The property `0xbf9a5c(0x7a)` writes with the remembered row's index.
    pub const REMEMBERED_7A: Self = Self::new(0x285);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// `FUN_00d5b350(kind, node, id, class)`.
    Notify(Notify),
    /// `FUN_0061ceac(slot)` with the record `FUN_0061cd14` writes.
    StoreSnapshot { depth: FrameDepth, slot: SnapshotSlot, record: MenuFrameSnapshot },
    /// `FUN_0061ceac(slot)` run by the owned frame service over the block,
    /// where the record reads past the tree's rows.
    StoreFromBlock { slot: SnapshotSlot },
    /// The installed bank's `rb_bank_page_entry` work at each call of
    /// `0xbfa800` (`menu/recipe_bank_arm.S`), before `0xbfa800` runs.
    #[cfg(not(rb_fixed_bank))]
    PageEntry,
    /// `FUN_0061c91c(property, value, 0)`.
    PropertyWrite { property: PropertyId, value: RowIndex },
    /// A remembered-row store past the block: `value` at `0x009571d0 + offset`.
    StoreBeyondBlock { offset: u32, value: RowToken },
}

/// A word of a `{token, child}` row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowWord {
    Token = 0,
    Child = 1,
}

/// A node record as `0xbf95c8`'s callees read it.
#[derive(Clone, Copy)]
struct Record {
    id: NodeId,
    node_type: NodeType,
    class: MenuClass,
    rows_per_page: RowsPerPage,
    wrap: Wrap,
    availability: Availability,
    remember: Remember,
    parent: Option<OpenNode>,
    word10: NodeWord10,
    rows: Rows,
}

/// Word `+0x20` of a record.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rows {
    Tree(Values),
    /// The pointer of a record read from memory.
    Memory(u32),
}

impl Rows {
    fn is_present(self) -> bool {
        match self {
            Self::Tree(values) => values.is_present(),
            Self::Memory(pointer) => pointer != 0,
        }
    }
}

/// What the engine asks of stock, in stock's order. Before each call the
/// adapter writes `state` to the block.
pub trait EngineServices {
    fn perform(&mut self, state: &EngineState, effect: Effect);
    /// `FUN_00d52684(class, token)`.
    fn availability(&mut self, state: &EngineState, class: MenuClass, token: RowToken) -> RowState;
    /// `FUN_00d588b8(kind, node, class)`; `None` for `0x7ffffffe`.
    fn initial_row(&mut self, state: &EngineState, kind: StageKind, node: StageNode, class: MenuClass)
        -> Option<RowToken>;
    /// The word at `address`, which stock reads for a record outside the
    /// tables, a row past a terminator or a registry slot past the registry.
    fn memory_word(&mut self, address: u32) -> u32;
    /// The node a record address names.
    fn open_node(&mut self, record: RecordAddress) -> OpenNode;
    fn record_address(&mut self, node: OpenNode) -> RecordAddress;
    /// `FUN_0061cd14` over the block, for a frame the tree's rows do not hold.
    fn live_snapshot(&mut self, state: &EngineState) -> MenuFrameSnapshot;
    /// `*0x00944580`.
    fn ui_state(&mut self) -> UiStateWord;
}

/// Stock decisions the negative controls replace.
pub(crate) trait Rules {
    fn wraps(wrap: Wrap) -> bool {
        wrap == Wrap::Wraps
    }

    fn selectable(state: RowState) -> bool {
        state.raw() < RowState::DISABLED.raw()
    }

    const INITIAL_ROW: bool = true;
    const LAST_MOVE: bool = true;
    const SCROLL: bool = true;
    const PUSH_CLASSIFIER: bool = true;
    const DOWN_BOTTOM_ARM: bool = true;
    const OPEN_BOTTOM_ARM: bool = true;
    /// `0xbf9a5c` returns for a node whose `Remember` is off.
    const REMEMBER_FLAG: bool = true;
    /// `0xbf9a5c` skips the write when the parent has the node's id.
    const REMEMBER_PARENT_ID: bool = true;
    /// A pop runs `0xbf9a5c`'s write.
    const POP_REMEMBERS: bool = true;
    /// Kind 2 clears `0x009575fc`.
    const CLOSE_CLEARS_MENU_OPEN: bool = true;
    /// The inner steps of kinds 6..`0xb` notify with id 0.
    const FRAME_NOTIFY_ID_ZERO: bool = true;
    /// Seek ids `0x17` and `0x18` run `0xbfad04`'s seek loop.
    const SEEK_STEPS: bool = true;
    /// The seek loop compares the cursor row's token with its target.
    const SEEK_TESTS_FIRST: bool = true;
    /// `0xbfa800` asks no availability on a node with fixed availability.
    const FIXED_UNQUERIED: bool = true;
    /// `0xbf9a5c(0x7a)` writes property `0x285`.
    const PROPERTY_WRITE: bool = true;
    /// Kinds `0x45`..`0x48` move by `0xbf9c1c`.
    const GROUP_ARMS: bool = true;
    /// Kind `0x13` makes no notification.
    const REOPEN_SILENT: bool = true;
    /// Kinds 4 and 5 repeat the step `id` times.
    const STEP_COUNT: bool = true;
    /// The repeated step stops once the cursor passes its start.
    const PASS_STOP: bool = true;
    /// `0xbfad04` pushes or pops again on an open node of type 5 or 7.
    const FRAMED_FOLLOW: bool = true;
    /// `0xbfad04`'s step after kind `0xf` is a pop.
    const FRAMED_POP: bool = true;
    /// `0xbfad04`'s framed step notifies with its fourth argument: `0x1d`
    /// after kind 1, the event's id after kinds `0xe` and `0xf`.
    const FRAMED_NOTIFY_ID: bool = true;
    /// Kind 9's inner move is upward.
    const PUSH_MOVE_UP: bool = true;
    const REFUSAL_REJECTS: bool = true;
}

pub(crate) struct Stock;

impl Rules for Stock {}

/// `0xbfad04`'s tail marks this node index after kind 1.
const SEEK_CLASS_NODE: StageNode = StageNode::new(0x38);
/// The class the open frame must have for the mark.
const SEEK_CLASS: MenuClass = MenuClass::new(0x228);
/// The remembered-row slot the mark writes, `0x009573e4`.
const SEEK_MARK_SLOT: u32 = 0x2a;
const SEEK_MARK: RowToken = RowToken::new(0x9e);
/// `0xbf9a5c` writes property `0x285` for this node index.
const PROPERTY_NODE: StageNode = StageNode::new(0x7a);
/// Node types for which `0xbfad04` pushes or pops again.
const FRAMED_TYPES: [NodeType; 2] = [NodeType::new(5), NodeType::new(7)];
/// Pending entries of one chain: a store per switch and a step per nested
/// pop, each of which moves to a parent.
pub(crate) const CHAIN: usize = 2 * STACK_FRAMES + 2;

/// Runs `event` on `state` in place: `0xbfa234`, then `FUN_0061ceac` at the
/// open node's id. On a refusal `state` is partly changed.
#[inline]
pub fn apply<S: EngineServices, P: DerefMut<Target = EngineState>>(
    tree: &Tree,
    state: P,
    event: StageEvent,
    services: &mut S,
) -> Result<EngineResult, Refusal> {
    apply_with::<Stock, S, P>(tree, state, event, services)
}

#[inline]
pub(crate) fn apply_with<R: Rules, S: EngineServices, P: DerefMut<Target = EngineState>>(
    tree: &Tree,
    state: P,
    event: StageEvent,
    services: &mut S,
) -> Result<EngineResult, Refusal> {
    let mut machine = Machine::<R, S, P> { tree, state, services, rules: core::marker::PhantomData };
    let result = machine.kind_switch(event)?;
    let id = machine.current()?.id;
    machine.store(SnapshotSlot::new(id.get()));
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CountMode {
    /// `0x36`.
    All,
    /// `0x37`.
    Visible,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OrdinalMode {
    /// Mode 0: the row index.
    Index,
    /// Mode 1: hidden rows before it are not counted.
    Visible,
}

/// The arms of `0xbf988c`, chosen by its fourth argument.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollRule {
    /// Kind 4.
    Down,
    /// Kind 5.
    Up,
    /// Kind 1, used by every node open.
    Open,
    /// Kinds `0x45`..`0x48`: the top stays.
    Keep,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RememberBranch {
    Off,
    NoParent,
    OtherParentId,
    SameParentId,
}

/// The step `0xbfab98` makes: a push into the cursor row's child or a pop to
/// the parent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    Push,
    Pop,
}

impl Switch {
    const fn kind(self) -> StageKind {
        match self {
            Self::Push => StageKind::Push,
            Self::Pop => StageKind::Pop,
        }
    }
}

/// `0xbfa800`'s kind argument.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    /// Kinds 1, `0xe` and `0xf`.
    Open(StageKind),
    /// Kind `0x13`: no scroll and no saved frame.
    Reopen,
}

impl OpenMode {
    const fn kind(self) -> StageKind {
        match self {
            Self::Open(kind) => kind,
            Self::Reopen => StageKind::Reopen,
        }
    }
}

/// How `0xbfa800` ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Opened {
    Done(bool),
    /// No row is selectable and the node has a parent: the result is
    /// `0xbfa234(0xf, node, 0x15, 0)`.
    NestedPop(StageNode),
}

/// `0xbfab98(kind, node, direction, notify_id)`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SwitchCall {
    switch: Switch,
    node: StageNode,
    direction: Direction,
    notify_id: StageId,
}

/// The work a chain resumes once the switch it started returns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// `0xbfab98`'s `FUN_0061ceac` after its open.
    Store(SnapshotSlot),
    /// `0xbfa234(0xf, ...)`'s `0xbfad04(0xf, id, type, 0x15, 0, 0)` after
    /// its switch.
    AfterNestedPop,
}

impl Pending {
    /// One word per entry; a slot equal to `AFTER_NESTED_POP` cannot be a
    /// store's, whose slots are node ids below 2^31 in the tables.
    const AFTER_NESTED_POP: u32 = u32::MAX;

    const fn word(self) -> u32 {
        match self {
            Self::Store(slot) => slot.get(),
            Self::AfterNestedPop => Self::AFTER_NESTED_POP,
        }
    }

    const fn from_word(word: u32) -> Self {
        if word == Self::AFTER_NESTED_POP { Self::AfterNestedPop } else { Self::Store(SnapshotSlot::new(word)) }
    }
}

/// `P` is the in-progress state: a borrow on the host, and in the guest a
/// zero-sized handle on the adapter's static state.
struct Machine<'a, R, S, P> {
    tree: &'a Tree,
    state: P,
    services: &'a mut S,
    rules: core::marker::PhantomData<R>,
}

fn framed(node: &Record) -> bool {
    FRAMED_TYPES.contains(&node.node_type)
}

impl<'a, R: Rules, S: EngineServices, P: DerefMut<Target = EngineState>> Machine<'a, R, S, P> {
    // Reads of the tree and the block.

    // Reads of the tree, the block and memory.

    /// The record of `node`: from the tree, or read from memory as stock reads it.
    #[inline(never)]
    fn record(&mut self, node: OpenNode) -> Result<Record, Refusal> {
        match node {
            OpenNode::Tree(node) => {
                let found = self.tree.node(node).ok_or(Refusal::TreeRef)?;
                Ok(Record {
                    id: found.id,
                    node_type: found.node_type,
                    class: found.class,
                    rows_per_page: found.rows_per_page,
                    wrap: found.wrap,
                    availability: found.availability,
                    remember: found.remember,
                    parent: found.parent.map(OpenNode::Tree),
                    word10: found.word10,
                    rows: Rows::Tree(found.values),
                })
            }
            OpenNode::Record(address) => {
                let mut word = |index: u32| self.services.memory_word(address.get().wrapping_add(4 * index));
                let words = [word(0), word(1), word(2), word(3), word(4), word(5), word(6), word(7), word(8), word(10)];
                let parent = match words[7] {
                    0 => None,
                    parent => Some(self.services.open_node(RecordAddress::new(parent))),
                };
                Ok(Record {
                    id: NodeId::new(words[0]),
                    node_type: NodeType::new(words[1]),
                    class: MenuClass::new(words[2]),
                    rows_per_page: RowsPerPage::new(words[3]),
                    wrap: if words[4] == 1 { Wrap::Stops } else { Wrap::Wraps },
                    availability: match words[5] {
                        0 => Availability::Queried,
                        1 => Availability::Fixed,
                        other => Availability::Other(other),
                    },
                    remember: if words[6] == 1 { Remember::On } else { Remember::Off },
                    parent,
                    word10: NodeWord10::new(words[9] as u16),
                    rows: Rows::Memory(words[8]),
                })
            }
        }
    }

    fn current(&mut self) -> Result<Record, Refusal> {
        self.record(self.state.node)
    }





    /// Rows of `node` before its terminator: 0 for no record or a null values
    /// pointer (`0xbf9794`), else the tree's or a scan of memory.
    #[inline(never)]
    fn rows_len(&mut self, node: OpenNode) -> Result<u32, Refusal> {
        if node == OpenNode::NONE {
            return Ok(0);
        }
        match self.record(node)?.rows {
            Rows::Tree(values) => Ok(values.len() as u32),
            Rows::Memory(0) => Ok(0),
            Rows::Memory(pointer) => {
                let mut row = 0u32;
                while !(self.services.memory_word(pointer.wrapping_add(row.wrapping_mul(8))) == RowToken::TERMINATOR.get()
                    && self.services.memory_word(pointer.wrapping_add(row.wrapping_mul(8)).wrapping_add(4)) == 0)
                {
                    row = row.wrapping_add(1);
                }
                Ok(row)
            }
        }
    }

    /// Word `word` of `values[row]` of `node`, from the tree where it holds the
    /// row and otherwise from memory, null values pointer included.
    #[inline(never)]
    fn row_word(&mut self, node: OpenNode, row: RowIndex, word: RowWord) -> Result<u32, Refusal> {
        let pointer = match self.record(node)?.rows {
            Rows::Tree(values) => {
                let index = row.get() as usize;
                if values.is_present() && index < values.len() {
                    return Ok(match word {
                        RowWord::Token => values.token(index).map_or(RowToken::TERMINATOR.get(), RowToken::get),
                        RowWord::Child => match values.child(index) {
                            Some(Child::Leaf) | None => 0,
                            Some(Child::Node(child)) => self.services.record_address(OpenNode::Tree(child)).get(),
                            Some(Child::Record(record)) => record.get(),
                        },
                    });
                }
                if values.is_present() && index == values.len() {
                    return Ok(match word {
                        RowWord::Token => RowToken::TERMINATOR.get(),
                        RowWord::Child => 0,
                    });
                }
                let record = self.services.record_address(node).get();
                self.services.memory_word(record.wrapping_add(0x20))
            }
            Rows::Memory(pointer) => pointer,
        };
        let address = pointer.wrapping_add(row.get().wrapping_mul(8)).wrapping_add(4 * word as u32);
        Ok(self.services.memory_word(address))
    }

    fn token(&mut self, node: OpenNode, row: RowIndex) -> Result<RowToken, Refusal> {
        Ok(RowToken::new(self.row_word(node, row, RowWord::Token)?))
    }

    /// The node a child word names, `None` for a leaf.
    fn child(&mut self, node: OpenNode, row: RowIndex) -> Result<Option<OpenNode>, Refusal> {
        if let Rows::Tree(values) = self.record(node)?.rows {
            match values.child(row.get() as usize) {
                Some(Child::Node(child)) => return Ok(Some(OpenNode::Tree(child))),
                Some(Child::Leaf) => return Ok(None),
                _ => {}
            }
        }
        Ok(match self.row_word(node, row, RowWord::Child)? {
            0 => None,
            record => Some(self.services.open_node(RecordAddress::new(record))),
        })
    }





    fn row_state(&self, row: u32) -> Result<RowState, Refusal> {
        self.state.row_states.get(row as usize).copied().ok_or(Refusal::RowStateIndex)
    }

    fn frame_at(&self, index: u32) -> Result<CursorFrame, Refusal> {
        let offset = block::stack_offset(index) as usize;
        let word = |at: usize| block::state_word(&self.state, offset.wrapping_add(at)).ok_or(Refusal::StackIndex);
        Ok(CursorFrame {
            cursor: RowIndex::new(word(0)?),
            ordinal: VisibleOrdinal::new(word(4)?),
            count: VisibleCount::new(word(8)?),
            scroll: ScrollTop::new(word(12)?),
        })
    }

    fn set_frame_at(&mut self, index: u32, frame: CursorFrame) -> Result<(), Refusal> {
        let offset = block::stack_offset(index) as usize;
        for (at, value) in [frame.cursor.get(), frame.ordinal.get(), frame.count.get(), frame.scroll.get()].into_iter().enumerate() {
            block::set_state_word(&mut self.state, offset.wrapping_add(4 * at), value).map_err(|_| Refusal::StackIndex)?;
        }
        Ok(())
    }

    /// `0xbf9794` and `0xbf9990` read row states only for this node.
    fn queried(node: &Record) -> bool {
        node.availability == Availability::Queried
    }

    /// `0xbf9794(mode, node, states)`.
    fn count_of(&mut self, node: OpenNode, mode: CountMode) -> Result<u32, Refusal> {
        let rows = self.rows_len(node)?;
        if rows == 0 || mode == CountMode::All || !Self::queried(&self.record(node)?) {
            return Ok(rows);
        }
        let mut hidden = 0u32;
        for row in 0..rows {
            if self.row_state(row)? == RowState::HIDDEN {
                hidden += 1;
            }
        }
        Ok(rows.wrapping_sub(hidden))
    }

    /// `0xbf985c(mode)`.
    fn count(&mut self, mode: CountMode) -> Result<u32, Refusal> {
        self.count_of(self.state.node, mode)
    }

    /// `0xbf9a2c(token, mode)`: 0 for a token in no row.
    fn ordinal(&mut self, token: RowToken, mode: OrdinalMode) -> Result<u32, Refusal> {
        let node = self.state.node;
        let rows = self.rows_len(node)?;
        if rows == 0 {
            return Ok(0);
        }
        let queried = Self::queried(&self.record(node)?);
        let mut hidden = 0u32;
        for index in 0..rows {
            if self.token(node, RowIndex::new(index))? == token {
                return Ok(index.wrapping_sub(hidden));
            }
            if mode == OrdinalMode::Visible && queried && self.row_state(index)? == RowState::HIDDEN {
                hidden += 1;
            }
        }
        Ok(0)
    }

    fn visible_ordinal_at(&mut self, row: RowIndex) -> Result<VisibleOrdinal, Refusal> {
        let token = self.token(self.state.node, row)?;
        Ok(VisibleOrdinal::new(self.ordinal(token, OrdinalMode::Visible)?))
    }

    // Effects and services.

    fn perform(&mut self, effect: Effect) {
        self.services.perform(&self.state, effect);
    }

    fn notify(&mut self, kind: StageKind, node: StageNode, id: StageId, class: MenuClass) {
        self.perform(Effect::Notify(Notify { kind, node, id, class }));
    }

    fn view(&self) -> View<'_> {
        View { tree: self.tree, state: &self.state }
    }

    /// The tree's rows hold every word `FUN_0061cd14` reads.
    fn view_in_rows(&self) -> bool {
        let node = match self.state.node {
            OpenNode::Tree(node) => self.tree.node(node),
            OpenNode::Record(address) => return address.get() == 0,
        };
        let Some(node) = node else { return false };
        let rows = node.values.len() as u32;
        node.values.is_present() && self.state.live.cursor.get() <= rows && self.state.saved.cursor.get() <= rows
    }

    /// `FUN_0061cd14` of the in-progress state.
    fn snapshot(&mut self) -> MenuFrameSnapshot {
        if self.view_in_rows() {
            let mut record = MenuFrameSnapshot::DETACHED;
            frame::fill(&self.view(), &mut record);
            record
        } else {
            self.services.live_snapshot(&self.state)
        }
    }

    /// `FUN_0061ceac`.
    fn store(&mut self, slot: SnapshotSlot) {
        if self.view_in_rows() {
            let record = self.snapshot();
            self.perform(Effect::StoreSnapshot { depth: record.depth, slot, record });
        } else {
            self.perform(Effect::StoreFromBlock { slot });
        }
    }

    /// A remembered-row word store at `remembered[index]`, unbounded.
    fn set_remembered(&mut self, index: u32, token: RowToken) -> Result<(), Refusal> {
        let offset = block::remembered_offset(index);
        if (offset as usize) < block::BLOCK_LEN {
            block::set_state_word(&mut self.state, offset as usize, token.get()).map_err(|_| Refusal::BlockWord)
        } else {
            self.perform(Effect::StoreBeyondBlock { offset, value: token });
            Ok(())
        }
    }

    /// The block word at `offset` modulo 2^32, as stock reads it; past the
    /// block, memory.
    fn block_word(&mut self, offset: u32) -> u32 {
        match block::state_word(&self.state, offset as usize) {
            Some(word) => word,
            None if offset == 0 => self.services.record_address(self.state.node).get(),
            None => self.services.memory_word(block::BLOCK_ADDRESS.wrapping_add(offset)),
        }
    }

    // The stock functions.

    /// `0xbf976c`.
    fn set_node(&mut self, node: OpenNode) -> Result<(), Refusal> {
        self.state.node = node;
        self.state.word10 = self.record(node)?.word10;
        Ok(())
    }

    /// `0xbf9b1c`.
    fn step(&mut self, direction: Direction) -> Result<bool, Refusal> {
        let last = self.state.total.get().wrapping_sub(1);
        if last == 0 {
            return Ok(false);
        }
        let node = self.current()?;
        let mut tries = 0u32;
        let mut row = self.state.live.cursor.get();
        loop {
            match direction {
                Direction::Up if row != 0 => row -= 1,
                Direction::Up if !R::wraps(node.wrap) => return Ok(false),
                Direction::Up => row = last,
                Direction::Down if row < last => row += 1,
                Direction::Down if !R::wraps(node.wrap) => return Ok(false),
                Direction::Down => row = 0,
            }
            if node.availability == Availability::Fixed || R::selectable(self.row_state(row)?) {
                break;
            }
            tries += 1;
            if last <= tries {
                return Ok(false);
            }
        }
        self.accept_row(row)
    }

    fn accept_row(&mut self, row: u32) -> Result<bool, Refusal> {
        let cursor = RowIndex::new(row);
        self.state.live.cursor = cursor;
        self.state.live.ordinal = self.visible_ordinal_at(cursor)?;
        self.state.live.count = VisibleCount::new(self.count(CountMode::Visible)?);
        Ok(true)
    }

    /// `0xbf988c`.
    fn scroll(&mut self, top: ScrollTop, ordinal: VisibleOrdinal, rule: ScrollRule) -> Result<ScrollTop, Refusal> {
        let page = self.current()?.rows_per_page.get();
        let top = top.get();
        let new = ordinal.get();
        if self.state.total.get() < page || !R::SCROLL {
            return Ok(ScrollTop::new(0));
        }
        let on_page = new <= page.wrapping_sub(1).wrapping_add(top);
        let from_bottom = 1u32.wrapping_sub(page).wrapping_add(new);
        let scrolled = match rule {
            ScrollRule::Down if new < top && on_page => {
                if page <= new { from_bottom } else { 0 }
            }
            ScrollRule::Down if new >= top && on_page => top,
            ScrollRule::Down if R::DOWN_BOTTOM_ARM => from_bottom,
            ScrollRule::Down => top,
            ScrollRule::Up if new < top && on_page => new,
            ScrollRule::Up if new >= top && on_page => top,
            ScrollRule::Up => self.count(CountMode::Visible)?.wrapping_sub(page),
            ScrollRule::Open if page <= new && R::OPEN_BOTTOM_ARM => from_bottom,
            ScrollRule::Open => 0,
            ScrollRule::Keep => top,
        };
        Ok(ScrollTop::new(scrolled))
    }

    #[inline(never)]
    fn remember_branch(&mut self, node: &Record) -> Result<RememberBranch, Refusal> {
        Ok(match (node.remember, node.parent) {
            (Remember::Off, _) if R::REMEMBER_FLAG => RememberBranch::Off,
            (_, None) => RememberBranch::NoParent,
            (_, Some(parent)) if self.record(parent)?.id != node.id => RememberBranch::OtherParentId,
            (_, Some(_)) => RememberBranch::SameParentId,
        })
    }

    /// `0xbf9a5c(index)`, run by kind 2 and each push and pop; it returns at
    /// once without a node.
    fn remember(&mut self, index: StageNode, switch: Option<Switch>) -> Result<(), Refusal> {
        let open = self.state.node;
        if open == OpenNode::NONE {
            return Ok(());
        }
        let node = self.record(open)?;
        let writes = match self.remember_branch(&node)? {
            RememberBranch::Off => return Ok(()),
            RememberBranch::SameParentId => !R::REMEMBER_PARENT_ID,
            RememberBranch::NoParent | RememberBranch::OtherParentId => true,
        };
        if writes && node.rows.is_present() && (R::POP_REMEMBERS || switch != Some(Switch::Pop)) {
            let token = self.token(open, self.state.live.cursor)?;
            self.set_remembered(index.get(), token)?;
        }
        if index == PROPERTY_NODE && R::PROPERTY_WRITE {
            let remembered = self.state.remembered.get(PROPERTY_NODE.get() as usize).copied().ok_or(Refusal::BlockWord)?;
            let value = RowIndex::new(self.ordinal(remembered, OrdinalMode::Index)?);
            self.perform(Effect::PropertyWrite { property: PropertyId::REMEMBERED_7A, value });
        }
        Ok(())
    }

    /// `0xbfa800(kind, node, direction)`.
    fn open_rows(&mut self, mode: OpenMode, node_word: StageNode, direction: Direction) -> Result<Opened, Refusal> {
        #[cfg(not(rb_fixed_bank))]
        self.perform(Effect::PageEntry);
        let fixed = self.current()?.availability == Availability::Fixed;
        self.state.total = RowCount::new(self.count(CountMode::All)?);
        self.state.row_states = [RowState::OFFERED; ROW_STATES];
        if !fixed || !R::FIXED_UNQUERIED {
            let mut row = 0u32;
            while row < self.state.total.get() {
                let open = self.state.node;
                let class = self.record(open)?.class;
                let token = self.token(open, RowIndex::new(row))?;
                let answer = self.availability(class, token);
                let open = self.state.node;
                if self.record(open)?.class == class {
                    if self.state.total.get() == 0 {
                        break;
                    }
                    let mut slot = 0u32;
                    while slot < self.state.total.get() {
                        if self.token(open, RowIndex::new(slot))? == token {
                            *self.state.row_states.get_mut(slot as usize).ok_or(Refusal::RowStateIndex)? = answer;
                            break;
                        }
                        slot += 1;
                    }
                }
                row += 1;
            }
            let mut selectable = false;
            for row in 0..self.state.total.get() {
                if R::selectable(self.row_state(row)?) {
                    selectable = true;
                    break;
                }
            }
            self.state.visible_at_open = VisibleCount::new(self.count(CountMode::Visible)?);
            if !selectable {
                return Ok(match self.current()?.parent {
                    None => Opened::Done(false),
                    Some(_) => Opened::NestedPop(node_word),
                });
            }
        }

        let open = self.current()?;
        let answer = self.initial_row(mode.kind(), node_word, open.class);
        if let (Some(token), true) = (answer, R::INITIAL_ROW) {
            self.state.live.cursor = RowIndex::new(self.ordinal(token, OrdinalMode::Index)?);
            self.state.live.ordinal = VisibleOrdinal::new(self.ordinal(token, OrdinalMode::Visible)?);
        }
        let result = if open.availability == Availability::Fixed || R::selectable(self.row_state(self.state.live.cursor.get())?) {
            true
        } else {
            if mode == OpenMode::Open(StageKind::Open) {
                self.state.live.cursor = RowIndex::new(self.state.total.get().wrapping_sub(1));
            }
            let stepped = self.step(direction)?;
            R::selectable(self.row_state(self.state.live.cursor.get())?) || stepped
        };
        if mode != OpenMode::Reopen {
            if open.rows.is_present() {
                let ordinal = self.visible_ordinal_at(self.state.live.cursor)?;
                self.state.live.scroll = self.scroll(ScrollTop::new(0), ordinal, ScrollRule::Open)?;
            }
            self.state.saved = self.state.live;
        }
        self.state.live.ordinal = self.visible_ordinal_at(self.state.live.cursor)?;
        self.state.live.count = VisibleCount::new(self.count(CountMode::Visible)?);
        Ok(Opened::Done(result))
    }

    fn availability(&mut self, class: MenuClass, token: RowToken) -> RowState {
        self.services.availability(&self.state, class, token)
    }

    fn initial_row(&mut self, kind: StageKind, node: StageNode, class: MenuClass) -> Option<RowToken> {
        self.services.initial_row(&self.state, kind, node, class)
    }

    /// `0xbf9f44(kind, node, id)`: kinds 4 and 5 step rows or a page, kinds
    /// `0x45`..`0x48` step by `0xbf9c1c`, any other kind returns 0.
    #[inline(never)]
    fn move_rows(&mut self, kind: StageKind, node_word: StageNode, id: StepCount) -> Result<EngineResult, Refusal> {
        let old_cursor = self.state.live.cursor;
        let old_scroll = self.state.live.scroll;
        let rows_per_page = self.current()?.rows_per_page.get();
        let page = rows_per_page == id.get() && node_word.get() != 0;
        let (direction, rule) = match kind {
            StageKind::MoveDown => (Direction::Down, ScrollRule::Down),
            StageKind::MoveUp => (Direction::Up, ScrollRule::Up),
            StageKind::Move45 | StageKind::Move46 | StageKind::Move47 | StageKind::Move48 => {
                let moved = if R::GROUP_ARMS {
                    self.group_step(kind)?
                } else {
                    self.step(if matches!(kind, StageKind::Move45 | StageKind::Move47) { Direction::Up } else { Direction::Down })?
                };
                if !moved {
                    return Ok(EngineResult::Rejected);
                }
                return self.move_tail(kind, node_word, old_scroll, ScrollRule::Keep);
            }
            _ => return Ok(EngineResult::Rejected),
        };
        if id.get() == 0 && !page {
            return Ok(EngineResult::Rejected);
        }
        let count = if R::STEP_COUNT { id.get() } else { 1 };
        let mut steps = 1u32;
        loop {
            if !self.step(direction)? {
                return Ok(EngineResult::Rejected);
            }
            let cursor = self.state.live.cursor;
            let ordinal = self.visible_ordinal_at(cursor)?.get();
            if page {
                if remainder(ordinal, rows_per_page) == 0 {
                    break;
                }
            } else {
                let passed_start = match direction {
                    Direction::Down => cursor <= old_cursor,
                    Direction::Up => old_cursor <= cursor,
                };
                if (passed_start && R::PASS_STOP) || count <= steps {
                    break;
                }
            }
            steps = steps.wrapping_add(1);
        }
        self.move_tail(kind, node_word, old_scroll, rule)
    }

    /// `0xbf9f44`'s tail: scroll, notify, the last-move pair and the snapshot
    /// store at the event's node.
    fn move_tail(&mut self, kind: StageKind, node_word: StageNode, old_scroll: ScrollTop, rule: ScrollRule) -> Result<EngineResult, Refusal> {
        let ordinal = self.visible_ordinal_at(self.state.live.cursor)?;
        self.state.live.scroll = self.scroll(old_scroll, ordinal, rule)?;
        let class = self.current()?.class;
        self.notify(kind, node_word, StageId::VALUE, class);
        let record = self.snapshot();
        if R::LAST_MOVE {
            self.state.last_move = LastMove { class: record.class, token: record.cursor_token };
        }
        self.store(SnapshotSlot::new(node_word.get()));
        Ok(EngineResult::Accepted)
    }

    fn hidden(&mut self, row: u32) -> Result<bool, Refusal> {
        Ok(self.row_state(row)? == RowState::HIDDEN)
    }

    fn row_selectable(&mut self, row: u32) -> Result<bool, Refusal> {
        Ok(R::selectable(self.row_state(row)?))
    }

    fn visible_ordinal_of_row(&mut self, row: u32) -> Result<u32, Refusal> {
        Ok(self.visible_ordinal_at(RowIndex::new(row))?.get())
    }

    /// `0xbf9c1c`: kinds `0x47` and `0x48` step to the fourth row not hidden,
    /// with wrap; kinds `0x45` and `0x46` move within a group of four visible
    /// ordinals.
    fn group_step(&mut self, kind: StageKind) -> Result<bool, Refusal> {
        let total = self.state.total.get();
        let mut cursor = self.state.live.cursor.get();
        match kind {
            StageKind::Move47 | StageKind::Move48 => {
                let last = total.wrapping_sub(1);
                if last == 0 {
                    return Ok(false);
                }
                let mut counted = 0u32;
                let mut tries = 0u32;
                loop {
                    let next = match kind {
                        StageKind::Move47 if cursor != 0 => cursor - 1,
                        StageKind::Move47 => last,
                        _ if cursor < last => cursor + 1,
                        _ => 0,
                    };
                    if !self.hidden(next)? {
                        counted += 1;
                    }
                    if counted == 4 {
                        if self.row_selectable(next)? {
                            return self.accept_row(next);
                        }
                        counted = 0;
                    }
                    tries += 1;
                    cursor = next;
                    if last <= tries {
                        return Ok(false);
                    }
                }
            }
            StageKind::Move46 => {
                for _ in 0..4 {
                    let ordinal = self.visible_ordinal_of_row(cursor)?;
                    let mut next = cursor;
                    if ordinal.wrapping_add(1) & 3 == 0 {
                        for back in (1..=3u32).rev() {
                            let mut row = cursor;
                            for _ in 0..back {
                                row = row.wrapping_sub(1);
                                while self.hidden(row)? {
                                    row = row.wrapping_sub(1);
                                }
                            }
                            if self.row_selectable(row)? {
                                return self.accept_row(row);
                            }
                        }
                    } else if total.wrapping_sub(1) != 0 {
                        next = cursor.wrapping_add(1);
                        if next <= total {
                            let mut gave_up = false;
                            if self.hidden(next)? {
                                loop {
                                    if next == cursor.wrapping_add(total.wrapping_sub(1)) {
                                        gave_up = true;
                                        break;
                                    }
                                    next += 1;
                                    if total < next {
                                        gave_up = true;
                                        break;
                                    }
                                    if !self.hidden(next)? {
                                        break;
                                    }
                                }
                            }
                            if !gave_up && self.row_selectable(next)? {
                                return self.accept_row(next);
                            }
                        }
                    }
                    cursor = next;
                }
                Ok(false)
            }
            _ => {
                for _ in 0..4 {
                    let ordinal = self.visible_ordinal_of_row(cursor)?;
                    let mut next = cursor;
                    if ordinal & 3 == 0 {
                        for forward in (1..=3u32).rev() {
                            if cursor.wrapping_add(1) < total {
                                let mut seen = 0u32;
                                let mut row = cursor + 1;
                                while row < total {
                                    if !self.hidden(row)? {
                                        seen += 1;
                                        if seen == forward {
                                            if self.row_selectable(row)? {
                                                return self.accept_row(row);
                                            }
                                            break;
                                        }
                                    }
                                    row += 1;
                                }
                            }
                        }
                    } else if total != 1 {
                        next = cursor.wrapping_sub(1);
                        let mut gave_up = false;
                        if self.hidden(next)? {
                            loop {
                                if next == 1u32.wrapping_sub(total).wrapping_add(cursor) {
                                    gave_up = true;
                                    break;
                                }
                                next = next.wrapping_sub(1);
                                if !self.hidden(next)? {
                                    break;
                                }
                            }
                        }
                        if !gave_up && self.row_selectable(next)? {
                            return self.accept_row(next);
                        }
                    }
                    cursor = next;
                }
                Ok(false)
            }
        }
    }

    /// `0xbfab98` up to its open: `None` with no call for a push from a row
    /// without a child or a pop from a node without a parent, else the
    /// landed node's id after the notification.
    fn switch_head(&mut self, call: SwitchCall) -> Result<Option<StageNode>, Refusal> {
        let source = self.state.node;
        let old_class = self.record(source)?.class;
        let depth = self.state.depth.get();
        let (target, new_depth) = match call.switch {
            Switch::Push => {
                let Some(child) = self.child(source, self.state.live.cursor)? else {
                    return Ok(None);
                };
                self.remember(call.node, Some(Switch::Push))?;
                if R::PUSH_CLASSIFIER {
                    self.state.push_classifier = self.snapshot().depth;
                }
                (child, depth.wrapping_add(1))
            }
            Switch::Pop => {
                let Some(parent) = self.record(source)?.parent else {
                    return Ok(None);
                };
                self.remember(call.node, Some(Switch::Pop))?;
                (parent, depth.wrapping_sub(1))
            }
        };
        self.set_node(target)?;
        self.set_frame_at(depth, self.state.live)?;
        self.state.depth = StackDepth::new(new_depth);
        self.state.live = self.frame_at(new_depth)?;
        let landed = StageNode::from(self.current()?.id);
        self.notify(call.switch.kind(), landed, call.notify_id, old_class);
        Ok(Some(landed))
    }

    /// `0xbfad04`'s step on a node of type 5 or 7 after a pop: another pop.
    fn framed_follow_after_nested_pop(&mut self) -> Result<Option<SwitchCall>, Refusal> {
        let current = self.current()?;
        if !framed(&current) || !R::FRAMED_FOLLOW {
            return Ok(None);
        }
        let switch = if R::FRAMED_POP { Switch::Pop } else { Switch::Push };
        let notify_id = if R::FRAMED_NOTIFY_ID { StageId::NESTED_POP } else { StageId::VALUE };
        Ok(Some(SwitchCall { switch, node: StageNode::from(current.id), direction: Direction::Down, notify_id }))
    }

    /// `0xbfab98(call)` with the nested pops its opens make; with
    /// `nested_pop`, `0xbfa234(0xf, node, 0x15, 0)` instead.
    fn chain(&mut self, start: SwitchCall, nested_pop: bool) -> Result<bool, Refusal> {
        let mut pending = [Pending::AFTER_NESTED_POP; CHAIN];
        let mut depth = 0usize;
        let push = |pending: &mut [u32; CHAIN], depth: &mut usize, entry: Pending| -> Result<(), Refusal> {
            *pending.get_mut(*depth).ok_or(Refusal::ChainDepth)? = entry.word();
            *depth += 1;
            Ok(())
        };
        if nested_pop {
            push(&mut pending, &mut depth, Pending::AfterNestedPop)?;
        }
        let mut next = Some(start);
        let mut result = false;
        while let Some(call) = next.take() {
            match self.switch_head(call)? {
                None => result = false,
                Some(landed) => {
                    push(&mut pending, &mut depth, Pending::Store(SnapshotSlot::new(landed.get())))?;
                    match self.open_rows(OpenMode::Open(call.switch.kind()), landed, call.direction)? {
                        Opened::Done(opened) => result = opened,
                        Opened::NestedPop(node) => {
                            push(&mut pending, &mut depth, Pending::AfterNestedPop)?;
                            next = Some(SwitchCall {
                                switch: Switch::Pop,
                                node,
                                direction: Direction::Down,
                                notify_id: StageId::NESTED_POP,
                            });
                            continue;
                        }
                    }
                }
            }
            while depth > 0 {
                depth -= 1;
                match Pending::from_word(pending.get(depth).copied().ok_or(Refusal::ChainDepth)?) {
                    Pending::Store(slot) => self.store(slot),
                    Pending::AfterNestedPop if result => {
                        if let Some(follow) = self.framed_follow_after_nested_pop()? {
                            next = Some(follow);
                            break;
                        }
                    }
                    Pending::AfterNestedPop => {}
                }
            }
        }
        Ok(result)
    }

    fn switch(&mut self, switch: Switch, node: StageNode, direction: Direction, notify_id: StageId) -> Result<EngineResult, Refusal> {
        Ok(EngineResult::of(self.chain(SwitchCall { switch, node, direction, notify_id }, false)?))
    }

    /// The result of `0xbfa800` run outside a switch.
    fn finish_open(&mut self, opened: Opened) -> Result<bool, Refusal> {
        match opened {
            Opened::Done(opened) => Ok(opened),
            Opened::NestedPop(node) => self.chain(
                SwitchCall { switch: Switch::Pop, node, direction: Direction::Down, notify_id: StageId::NESTED_POP },
                true,
            ),
        }
    }

    /// `0xbfad04(kind, node, node_type, id, seek, target)` with the open
    /// node's type.
    fn seek(&mut self, kind: StageKind, node_word: StageNode, id: StageId, seek: StageId, target: StageExtra) -> Result<EngineResult, Refusal> {
        let node_type = self.current()?.node_type;
        let result = if FRAMED_TYPES.contains(&node_type) {
            if R::FRAMED_FOLLOW {
                let switch = match kind {
                    StageKind::Pop if R::FRAMED_POP => Switch::Pop,
                    _ => Switch::Push,
                };
                let notify_id = match (R::FRAMED_NOTIFY_ID, kind) {
                    (true, _) => id,
                    (false, StageKind::Open) => seek,
                    (false, _) => StageId::VALUE,
                };
                self.switch(switch, node_word, Direction::Down, notify_id)?
            } else {
                EngineResult::Accepted
            }
        } else if !matches!(kind, StageKind::Open | StageKind::SeekPushMoveDownPop | StageKind::SeekPushMoveUpPop | StageKind::Push) {
            EngineResult::Accepted
        } else {
            match seek.get() {
                0xe | 0xf => self.switch(Switch::Push, node_word, Direction::Down, StageId::VALUE)?,
                0x10 => {
                    self.switch(Switch::Push, node_word, Direction::Down, StageId::VALUE)?;
                    let current = self.current_id()?;
                    self.switch(Switch::Push, current, Direction::Down, StageId::VALUE)?
                }
                0x11 | 0x12 => {
                    self.switch(Switch::Pop, node_word, Direction::Down, StageId::VALUE)?;
                    if seek.get() == 0x12 {
                        let current = self.current_id()?;
                        self.switch(Switch::Pop, current, Direction::Down, StageId::VALUE)?;
                    }
                    let current = self.current_id()?;
                    self.switch(Switch::Pop, current, Direction::Down, StageId::VALUE)?
                }
                0x17 | 0x18 if R::SEEK_STEPS => self.seek_rows(node_word, seek, target)?,
                _ => EngineResult::Accepted,
            }
        };
        if node_word == SEEK_CLASS_NODE && kind == StageKind::Open && self.current()?.class == SEEK_CLASS {
            let mode = self.services.ui_state().get();
            if mode == 5 || mode == 1 {
                self.set_remembered(SEEK_MARK_SLOT, SEEK_MARK)?;
            }
        }
        Ok(result)
    }

    fn current_id(&mut self) -> Result<StageNode, Refusal> {
        Ok(StageNode::from(self.current()?.id))
    }

    /// `0xbfad04`'s loop for seek ids `0x17` and `0x18`: up to total-rows
    /// times, stop when the cursor row's token equals `target` (`0x18` then
    /// pushes), otherwise `0xbf9f44(4, node, 1)`.
    fn seek_rows(&mut self, node_word: StageNode, seek: StageId, target: StageExtra) -> Result<EngineResult, Refusal> {
        let mut result = EngineResult::Accepted;
        let mut step = 0u32;
        while step < self.state.total.get() {
            let open = self.state.node;
            if self.record(open)?.rows.is_present() {
                let found = self.token(open, self.state.live.cursor)?.get() == target.get();
                if found && (R::SEEK_TESTS_FIRST || step != 0) {
                    if seek == StageId::SEEK_PUSH {
                        result = self.switch(Switch::Push, node_word, Direction::Down, StageId::VALUE)?;
                    }
                    return Ok(result);
                }
                result = self.move_rows(StageKind::MoveDown, node_word, StepCount::new(1))?;
            }
            step += 1;
        }
        Ok(result)
    }

    /// `0xbfa234(kind, node, id, extra)`.
    fn kind_switch(&mut self, event: StageEvent) -> Result<EngineResult, Refusal> {
        let node = StageNode::new(event.node);
        let id = StageId::new(event.id);
        let extra = StageExtra::new(event.extra);
        let Some(kind) = StageKind::parse(event.kind) else {
            return Ok(EngineResult::Rejected);
        };
        let inner = if R::FRAME_NOTIFY_ID_ZERO { StageId::NONE } else { id };
        let count = StepCount::new(event.id);
        Ok(match kind {
            StageKind::Open => self.open(node, id, extra)?,
            StageKind::Close => self.close(node, id)?,
            StageKind::MoveDown | StageKind::MoveUp | StageKind::Move45 | StageKind::Move46 | StageKind::Move47 | StageKind::Move48 => {
                self.move_rows(kind, node, count)?
            }
            StageKind::PopMoveDownPush | StageKind::PopMoveUpPush => {
                let up = kind == StageKind::PopMoveUpPush;
                let (direction, step) = if up { (Direction::Up, StageKind::MoveUp) } else { (Direction::Down, StageKind::MoveDown) };
                self.then(&[
                    Step::Switch(Switch::Pop, direction, inner),
                    Step::Move(step, count),
                    Step::Switch(Switch::Push, Direction::Down, inner),
                ], node)?
            }
            StageKind::PushMoveDownPop | StageKind::PushMoveUpPop => {
                let up = kind == StageKind::PushMoveUpPop;
                let step = if up && R::PUSH_MOVE_UP { StageKind::MoveUp } else { StageKind::MoveDown };
                let back = if up { Direction::Up } else { Direction::Down };
                self.then(&[
                    Step::Switch(Switch::Push, Direction::Down, inner),
                    Step::Move(step, count),
                    Step::Switch(Switch::Pop, back, inner),
                ], node)?
            }
            StageKind::SeekPushMoveDownPop | StageKind::SeekPushMoveUpPop => {
                let step = if kind == StageKind::SeekPushMoveUpPop { StageKind::MoveUp } else { StageKind::MoveDown };
                if !self.seek(kind, node, StageId::VALUE, StageId::SEEK, extra)?.accepted() {
                    return Ok(EngineResult::Rejected);
                }
                self.then(&[
                    Step::Switch(Switch::Push, Direction::Down, inner),
                    Step::Move(step, count),
                    Step::Switch(Switch::Pop, Direction::Down, inner),
                ], node)?
            }
            StageKind::Push | StageKind::Pop => {
                let switch = if kind == StageKind::Push { Switch::Push } else { Switch::Pop };
                if id == StageId::SEEK || id == StageId::SEEK_PUSH {
                    self.seek(kind, node, StageId::VALUE, id, extra)?;
                }
                if !self.switch(switch, node, Direction::Down, id)?.accepted() {
                    return Ok(if R::REFUSAL_REJECTS { EngineResult::Rejected } else { EngineResult::Accepted });
                }
                let current = self.current_id()?;
                self.seek(kind, current, id, StageId::NONE, StageExtra::new(0))?
            }
            StageKind::PushTwice | StageKind::PopTwice | StageKind::PopThrice => {
                let (switch, times) = match kind {
                    StageKind::PushTwice => (Switch::Push, 2),
                    StageKind::PopTwice => (Switch::Pop, 2),
                    _ => (Switch::Pop, 3),
                };
                let mut result = self.switch(switch, node, Direction::Down, id)?;
                for _ in 1..times {
                    let current = self.current_id()?;
                    result = self.switch(switch, current, Direction::Down, id)?;
                }
                result
            }
            StageKind::Reopen => self.reopen(node)?,
        })
    }

    /// Steps run in order while each accepts; the result is the last run.
    fn then(&mut self, steps: &[Step], node: StageNode) -> Result<EngineResult, Refusal> {
        let mut result = EngineResult::Rejected;
        for step in steps {
            result = match *step {
                Step::Switch(switch, direction, notify_id) => self.switch(switch, node, direction, notify_id)?,
                Step::Move(kind, count) => self.move_rows(kind, node, count)?,
            };
            if !result.accepted() {
                break;
            }
        }
        Ok(result)
    }

    /// Kind 2: `0xd5b350`, `0xbf9a5c` and `0x009575fc` = 0 for ids
    /// `0x1a`..=`0x1d`, otherwise 0 with no call.
    fn close(&mut self, node_word: StageNode, id: StageId) -> Result<EngineResult, Refusal> {
        if !(0x1a..=0x1d).contains(&id.get()) {
            return Ok(EngineResult::Rejected);
        }
        let class = self.current()?.class;
        self.notify(StageKind::Close, node_word, id, class);
        self.remember(node_word, None)?;
        if R::CLOSE_CLEARS_MENU_OPEN {
            self.state.menu_open = MenuOpen::Closed;
        }
        Ok(EngineResult::Accepted)
    }

    /// Kind `0x13`: `0xbfa800(0x13, node, 0x15)` on the open node.
    fn reopen(&mut self, node_word: StageNode) -> Result<EngineResult, Refusal> {
        let opened = self.open_rows(OpenMode::Reopen, node_word, Direction::Down)?;
        let opened = self.finish_open(opened)?;
        if opened && !R::REOPEN_SILENT {
            let class = self.current()?.class;
            self.notify(StageKind::Open, node_word, StageId::VALUE, class);
        }
        Ok(EngineResult::of(opened))
    }

    /// Kind 1.
    fn open(&mut self, node_word: StageNode, id: StageId, extra: StageExtra) -> Result<EngineResult, Refusal> {
        self.state.menu_open = MenuOpen::Open;
        let target = match NodeIndex::parse(node_word.get()) {
            Some(index) => self.tree.registered(index).map_or(OpenNode::NONE, OpenNode::Tree),
            None => {
                let slot = block::REGISTRY_ADDRESS.wrapping_add(node_word.get().wrapping_mul(4));
                let record = self.services.memory_word(slot);
                self.services.open_node(RecordAddress::new(record))
            }
        };
        self.set_node(target)?;
        self.state.depth = StackDepth::new(1);
        self.state.stack = [CursorFrame::ZERO; STACK_FRAMES];
        self.state.live = CursorFrame::ZERO;
        self.state.total = RowCount::new(self.count(CountMode::All)?);
        let remembered = RowToken::new(self.block_word(block::remembered_offset(node_word.get())));
        self.state.live.cursor = RowIndex::new(self.ordinal(remembered, OrdinalMode::Index)?);
        let opened = self.open_rows(OpenMode::Open(StageKind::Open), node_word, Direction::Down)?;
        if self.finish_open(opened)? {
            let class = self.current()?.class;
            self.notify(StageKind::Open, node_word, StageId::VALUE, class);
            if self.seek(StageKind::Open, node_word, StageId::VALUE, id, extra)?.accepted() {
                return Ok(EngineResult::Accepted);
            }
        }
        self.state.menu_open = MenuOpen::Closed;
        Ok(EngineResult::Rejected)
    }
}

/// One step of kinds 6..`0xb`.
#[derive(Clone, Copy)]
enum Step {
    Switch(Switch, Direction, StageId),
    Move(StageKind, StepCount),
}

/// The node `View::reload` gives when no node is open, which `frame::fill`
/// does not reach.
static NO_NODE: Node = Node {
    id: NodeId::DETACHED,
    node_type: NodeType::DETACHED,
    class: MenuClass::new(0),
    rows_per_page: RowsPerPage::new(1),
    wrap: Wrap::Wraps,
    availability: Availability::Queried,
    remember: Remember::Off,
    parent: None,
    word10: NodeWord10::new(0),
    values: Values::Null,
};

/// The frame cells of an in-progress state.
struct View<'a> {
    tree: &'a Tree,
    state: &'a EngineState,
}

#[derive(Clone, Copy)]
struct NodeView<'a> {
    tree: &'a Tree,
    node: &'a Node,
}

/// Rows past the terminator read as the terminator; `Machine::view_in_rows`
/// keeps reads below it.
#[derive(Clone, Copy)]
struct RowsView(Values);

impl RowValues for RowsView {
    fn is_present(self) -> bool {
        self.0.is_present()
    }

    fn token(self, row: RowIndex) -> RowToken {
        self.0.token(row.get() as usize).unwrap_or(RowToken::TERMINATOR)
    }

    fn has_child(self, row: RowIndex) -> bool {
        self.0.child(row.get() as usize).is_some_and(|child| child != Child::Leaf)
    }
}

impl<'a> FrameNode for NodeView<'a> {
    type Values = RowsView;

    fn id(self) -> NodeId {
        self.node.id
    }

    fn node_type(self) -> NodeType {
        self.node.node_type
    }

    fn class(self) -> MenuClass {
        self.node.class
    }

    fn rows_per_page(self) -> RowsPerPage {
        self.node.rows_per_page
    }

    fn parent(self) -> Option<Self> {
        let node = self.tree.node(self.node.parent?)?;
        Some(NodeView { tree: self.tree, node })
    }

    fn values(self) -> RowsView {
        RowsView(self.node.values)
    }
}

impl<'a> FrameCells for View<'a> {
    type Node = NodeView<'a>;

    fn current(&self) -> Option<NodeView<'a>> {
        let OpenNode::Tree(node) = self.state.node else { return None };
        let node = self.tree.node(node)?;
        Some(NodeView { tree: self.tree, node })
    }

    fn reload(&self) -> NodeView<'a> {
        self.current().unwrap_or(NodeView { tree: self.tree, node: &NO_NODE })
    }

    fn cursor(&self) -> RowIndex {
        self.state.live.cursor
    }

    fn visible_ordinal(&self) -> VisibleOrdinal {
        self.state.live.ordinal
    }

    fn visible_count(&self) -> VisibleCount {
        self.state.live.count
    }

    fn scroll_top(&self) -> ScrollTop {
        self.state.live.scroll
    }

    fn saved_cursor(&self) -> RowIndex {
        self.state.saved.cursor
    }

    fn page(&self, rows: RowsPerPage, visible: VisibleOrdinal) -> PageNumber {
        PageNumber::new(divide(rows.get().wrapping_add(visible.get()), rows.get()))
    }
}

/// `numerator % divisor` without a library call, by `divide`.
fn remainder(numerator: u32, divisor: u32) -> u32 {
    numerator.wrapping_sub(divide(numerator, divisor).wrapping_mul(divisor))
}

/// Unsigned division without a library call; a zero divisor gives 0 where
/// stock enters the loader's fatal divide.
fn divide(numerator: u32, divisor: u32) -> u32 {
    if divisor == 0 {
        return 0;
    }
    let mut quotient = 0u32;
    let mut remainder = 0u32;
    for bit in (0..32).rev() {
        remainder = (remainder << 1) | ((numerator >> bit) & 1);
        if remainder >= divisor {
            remainder -= divisor;
            quotient |= 1 << bit;
        }
    }
    quotient
}
