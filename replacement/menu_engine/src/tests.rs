use crate::block::{decode, last_move_writes, mirror, DecodeError, RecordAddress, RecordTable, BLOCK_LEN, LAST_MOVE_LEN};
use crate::engine::{
    apply, Effect, EngineResult, EngineServices, Notify, Refusal, SnapshotSlot, StageEvent, StageId, StageKind,
    StageNode, UiStateWord,
};
use crate::frame::{
    FrameDepth, MenuClass, MenuFrameSnapshot, NodeId, NodeType, PageNumber, RowIndex, RowToken, RowsPerPage, ScrollTop,
    VisibleCount, VisibleOrdinal,
};
use crate::state::{CursorFrame, EngineState, LastMove, MenuOpen, OpenNode, RowCount, RowState, StackDepth, ROW_STATES, STACK_FRAMES};
use crate::tree::{
    Availability, Node, NodeRef, NodeWord10, Remember, Row, RowChild, Tree, TreeIdentity, Values, Wrap, REGISTRY_SLOTS,
};

const TOP: NodeRef = NodeRef::new(0);
const PAGE: NodeRef = NodeRef::new(1);
const PICKER: NodeRef = NodeRef::new(2);
const STOPPING_PICKER: NodeRef = NodeRef::new(3);
const LONG: NodeRef = NodeRef::new(4);

const fn row(token: u32, child: Option<NodeRef>) -> Row {
    Row {
        token: RowToken::new(token),
        child: match child {
            Some(node) => RowChild::Node(node),
            None => RowChild::Leaf,
        },
    }
}

static TOP_ROWS: [Row; 1] = [row(0x10, Some(PAGE))];
static PAGE_ROWS: [Row; 3] = [row(0x20, None), row(0x21, Some(PICKER)), row(0x22, None)];
static PICKER_ROWS: [Row; 4] = [row(0, None), row(1, None), row(2, None), row(3, None)];
static LONG_ROWS: [Row; 10] = [
    row(0, None),
    row(1, None),
    row(2, None),
    row(3, None),
    row(4, None),
    row(5, None),
    row(6, None),
    row(7, None),
    row(8, None),
    row(9, None),
];

const fn node(id: u32, class: u32, wrap: Wrap, parent: Option<NodeRef>, rows: &'static [Row]) -> Node {
    Node {
        id: NodeId::new(id),
        node_type: NodeType::new(0),
        class: MenuClass::new(class),
        rows_per_page: RowsPerPage::new(7),
        wrap,
        availability: Availability::Queried,
        remember: Remember::On,
        parent,
        word10: NodeWord10::new(0x2a),
        values: Values::Rows(rows),
    }
}

static NODES: [Node; 5] = [
    node(0, 5, Wrap::Wraps, None, &TOP_ROWS),
    node(1, 5, Wrap::Wraps, Some(TOP), &PAGE_ROWS),
    node(1, 0x104, Wrap::Wraps, Some(PAGE), &PICKER_ROWS),
    node(2, 0x104, Wrap::Stops, Some(PAGE), &PICKER_ROWS),
    node(3, 0x105, Wrap::Wraps, Some(PAGE), &LONG_ROWS),
];

const fn registry() -> [Option<NodeRef>; REGISTRY_SLOTS] {
    let mut slots = [None; REGISTRY_SLOTS];
    slots[0] = Some(TOP);
    slots[1] = Some(PAGE);
    slots[0x7a] = Some(PAGE);
    slots
}

static TREE: Tree = Tree { nodes: &NODES, registry: registry(), identity: TreeIdentity([7; 32]) };

static RECORD_ADDRESSES: [RecordAddress; 5] = [
    RecordAddress::new(0x0078_0000),
    RecordAddress::new(0x0078_0040),
    RecordAddress::new(0x0078_0080),
    RecordAddress::new(0x0078_00c0),
    RecordAddress::new(0x0078_0100),
];

static RECORDS: RecordTable = RecordTable { tree: TreeIdentity([7; 32]), records: &RECORD_ADDRESSES };

const fn frame(cursor: u32, ordinal: u32, count: u32, scroll: u32) -> CursorFrame {
    CursorFrame {
        cursor: RowIndex::new(cursor),
        ordinal: VisibleOrdinal::new(ordinal),
        count: VisibleCount::new(count),
        scroll: ScrollTop::new(scroll),
    }
}

fn closed() -> EngineState {
    EngineState { last_move: LastMove { class: MenuClass::new(0x99), token: RowToken::new(9) }, ..EngineState::EMPTY }
}

fn at(node: NodeRef, live: CursorFrame, total: u32, depth: u32) -> EngineState {
    EngineState {
        node: OpenNode::Tree(node),
        word10: NodeWord10::new(0x2a),
        live,
        total: RowCount::new(total),
        saved: live,
        depth: StackDepth::new(depth),
        menu_open: MenuOpen::Open,
        ..closed()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Call {
    Perform(Effect),
    Availability(MenuClass, RowToken),
    InitialRow(StageKind, StageNode, MenuClass),
    Memory(u32),
    LiveSnapshot,
    UiState,
}

/// Answers from queues and records every call in order.
#[derive(Default)]
struct Answers {
    availability: Vec<RowState>,
    initial_row: Vec<Option<RowToken>>,
    memory: Vec<(u32, u32)>,
    records: Vec<(RecordAddress, NodeRef)>,
    ui_state: u32,
    calls: Vec<Call>,
}

impl EngineServices for Answers {
    fn perform(&mut self, _: &EngineState, effect: Effect) {
        self.calls.push(Call::Perform(effect));
    }

    fn availability(&mut self, _: &EngineState, class: MenuClass, token: RowToken) -> RowState {
        self.calls.push(Call::Availability(class, token));
        self.availability.remove(0)
    }

    fn initial_row(&mut self, _: &EngineState, kind: StageKind, node: StageNode, class: MenuClass) -> Option<RowToken> {
        self.calls.push(Call::InitialRow(kind, node, class));
        self.initial_row.remove(0)
    }

    fn memory_word(&mut self, address: u32) -> u32 {
        self.calls.push(Call::Memory(address));
        self.memory.iter().find(|(at, _)| *at == address).map_or(0, |(_, word)| *word)
    }

    fn open_node(&mut self, record: RecordAddress) -> OpenNode {
        self.records.iter().find(|(address, _)| *address == record).map_or(OpenNode::Record(record), |(_, node)| OpenNode::Tree(*node))
    }

    fn record_address(&mut self, node: OpenNode) -> RecordAddress {
        match node {
            OpenNode::Tree(node) => RECORD_ADDRESSES[node.index()],
            OpenNode::Record(address) => address,
        }
    }

    fn live_snapshot(&mut self, _: &EngineState) -> MenuFrameSnapshot {
        self.calls.push(Call::LiveSnapshot);
        MenuFrameSnapshot::DETACHED
    }

    fn ui_state(&mut self) -> UiStateWord {
        self.calls.push(Call::UiState);
        UiStateWord::new(self.ui_state)
    }
}

impl Answers {
    fn offering(rows: usize) -> Self {
        Answers { availability: vec![RowState::OFFERED; rows], initial_row: vec![None; 4], ..Answers::default() }
    }

    fn stores(&self) -> Vec<(FrameDepth, SnapshotSlot)> {
        self.calls
            .iter()
            .filter_map(|call| match *call {
                Call::Perform(Effect::StoreSnapshot { depth, slot, .. }) => Some((depth, slot)),
                _ => None,
            })
            .collect()
    }

    fn notifies(&self) -> Vec<Notify> {
        self.calls
            .iter()
            .filter_map(|call| match *call {
                Call::Perform(Effect::Notify(notify)) => Some(notify),
                _ => None,
            })
            .collect()
    }

    fn records(&self) -> Vec<MenuFrameSnapshot> {
        self.calls
            .iter()
            .filter_map(|call| match *call {
                Call::Perform(Effect::StoreSnapshot { record, .. }) => Some(record),
                _ => None,
            })
            .collect()
    }
}

fn notify(kind: StageKind, node: u32, id: u32, class: u32) -> Notify {
    Notify { kind, node: StageNode::new(node), id: StageId::new(id), class: MenuClass::new(class) }
}

/// The result and the state `apply` leaves.
struct Transition {
    result: EngineResult,
    state: EngineState,
}

fn run_on(tree: &Tree, state: &EngineState, event: StageEvent, answers: &mut Answers) -> Result<Transition, Refusal> {
    let mut after = *state;
    let result = apply(tree, &mut after, event, answers)?;
    Ok(Transition { result, state: after })
}

fn stage(kind: u32, node: u32, id: u32) -> StageEvent {
    StageEvent { kind, node, id, extra: 0 }
}

fn run(state: &EngineState, kind: u32, node: u32, id: u32, answers: &mut Answers) -> Result<Transition, Refusal> {
    run_on(&TREE, state, stage(kind, node, id), answers)
}

#[test]
fn round_trip_restores_every_byte() {
    let mut state = at(PICKER, frame(3, 3, 4, 0), 4, 2);
    state.word10_high = [0xab, 0xcd];
    state.row_states[2] = RowState::DISABLED;
    state.row_states[ROW_STATES - 1] = RowState::new(7);
    state.remembered[0x85] = RowToken::new(0x7fff_fffe);
    state.stack[9] = frame(5, 4, 3, 2);
    state.push_classifier = FrameDepth::Second;
    let (block, last_move) = mirror(&state, &RECORDS);
    assert_eq!(&block[0..4], &0x0078_0080u32.to_le_bytes());
    let decoded = decode(&block, &last_move, &TREE, &RECORDS).expect("decodes");
    assert_eq!(decoded, state);
    assert_eq!(mirror(&decoded, &RECORDS), (block, last_move));
}

#[test]
fn last_move_pair_stores_each_word_that_differs() {
    let mut state = at(PICKER, frame(0, 0, 4, 0), 4, 0);
    state.last_move = LastMove { class: MenuClass::new(0x104), token: RowToken::new(1) };
    assert_eq!(last_move_writes(&state, [0x104, 1]), (None, None));
    assert_eq!(last_move_writes(&state, [0x104, 0]), (None, Some(1)));
    assert_eq!(last_move_writes(&state, [0, 1]), (Some(0x104), None));
    assert_eq!(last_move_writes(&state, [0, 0]), (Some(0x104), Some(1)));
}

#[test]
fn decode_refuses_words_outside_the_block_domains_and_keeps_unknown_records() {
    let (block, last_move) = mirror(&at(PICKER, frame(0, 0, 4, 0), 4, 1), &RECORDS);
    let mut unknown_record = block;
    unknown_record[0..4].copy_from_slice(&0x0078_0004u32.to_le_bytes());
    assert_eq!(
        decode(&unknown_record, &last_move, &TREE, &RECORDS).map(|state| state.node),
        Ok(OpenNode::Record(RecordAddress::new(0x0078_0004)))
    );
    let mut classifier = block;
    classifier[0x428] = 3;
    assert_eq!(decode(&classifier, &last_move, &TREE, &RECORDS), Err(DecodeError::PushClassifier(3)));
    let other_tree = RecordTable { tree: TreeIdentity([8; 32]), records: &RECORD_ADDRESSES };
    assert_eq!(decode(&block, &last_move, &TREE, &other_tree), Err(DecodeError::TableMismatch));
    let zero_block = [0u8; BLOCK_LEN];
    assert_eq!(decode(&zero_block, &[0; LAST_MOVE_LEN], &TREE, &RECORDS).expect("closed").node, OpenNode::NONE);
}

#[test]
fn row_states_decode_as_the_words_availability_answered() {
    let (mut block, last_move) = mirror(&at(PICKER, frame(0, 0, 4, 0), 4, 1), &RECORDS);
    block[0x20 + 4 * 5] = 4;
    assert_eq!(decode(&block, &last_move, &TREE, &RECORDS).expect("decodes").row_states[5], RowState::new(4));
}

#[test]
fn row_step_down_from_the_last_row_wraps_to_the_first_selectable() {
    let mut state = at(PICKER, frame(3, 3, 4, 0), 4, 2);
    state.row_states[0] = RowState::DISABLED;
    let mut answers = Answers::default();
    let transition = run(&state, 4, 1, 1, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.live, frame(1, 1, 4, 0));
    assert_eq!(transition.state.last_move, LastMove { class: MenuClass::new(0x104), token: RowToken::new(1) });
    assert_eq!(answers.calls[0], Call::Perform(Effect::Notify(notify(StageKind::MoveDown, 1, 0x1d, 0x104))));
    assert_eq!(answers.stores(), [(FrameDepth::Second, SnapshotSlot::new(1)), (FrameDepth::Second, SnapshotSlot::new(1))]);
    assert_eq!(
        answers.records()[1],
        MenuFrameSnapshot {
            depth: FrameDepth::Second,
            node: NodeId::new(1),
            node_type: NodeType::new(0),
            class: MenuClass::new(0x104),
            cursor_token: RowToken::new(1),
            current_token: RowToken::new(3),
            cursor: RowIndex::new(1),
            visible_ordinal: VisibleOrdinal::new(1),
            visible_count: VisibleCount::new(4),
            page: PageNumber::new(1),
            scroll_top: ScrollTop::new(0),
        }
    );
}

#[test]
fn row_step_up_past_the_first_row_wraps_and_scrolls_to_the_last_page() {
    let state = at(LONG, frame(0, 0, 10, 0), 10, 2);
    let mut answers = Answers::default();
    let transition = run(&state, 5, 3, 1, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.live, frame(9, 9, 10, 3));
    assert_eq!(answers.notifies()[0].kind, StageKind::MoveUp);
    let back = run(&transition.state, 4, 3, 1, &mut Answers::default()).expect("owned");
    assert_eq!(back.state.live, frame(0, 0, 10, 0));
}

#[test]
fn row_step_up_skips_rows_that_are_not_selectable() {
    let mut state = at(PICKER, frame(2, 2, 4, 0), 4, 2);
    state.row_states[1] = RowState::DISABLED;
    state.row_states[0] = RowState::HIDDEN;
    let transition = run(&state, 5, 1, 1, &mut Answers::default()).expect("owned");
    assert_eq!(transition.state.live, frame(3, 2, 3, 0));
}

#[test]
fn a_row_step_past_the_end_of_a_node_that_stops_is_rejected_without_a_notification() {
    let state = at(STOPPING_PICKER, frame(3, 3, 4, 0), 4, 2);
    let mut answers = Answers::default();
    let transition = run(&state, 4, 2, 1, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(transition.state.live.cursor, RowIndex::new(3));
    assert!(answers.notifies().is_empty());
}

#[test]
fn a_move_by_the_rows_per_page_steps_to_the_first_row_of_the_next_page() {
    let state = at(LONG, frame(2, 2, 10, 0), 10, 2);
    let mut answers = Answers::default();
    let transition = run(&state, 4, 3, 7, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.live, frame(7, 7, 10, 1));
    assert_eq!(answers.notifies(), [notify(StageKind::MoveDown, 3, 0x1d, 0x105)]);
    let up = run(&at(LONG, frame(9, 9, 10, 3), 10, 2), 5, 3, 7, &mut Answers::default()).expect("owned");
    assert_eq!(up.state.live, frame(7, 7, 10, 3));
}

#[test]
fn a_move_by_the_rows_per_page_with_node_word_zero_steps_that_many_rows() {
    let state = at(LONG, frame(0, 0, 10, 0), 10, 2);
    let transition = run(&state, 4, 0, 7, &mut Answers::default()).expect("owned");
    assert_eq!(transition.state.live.cursor, RowIndex::new(7));
    let page = run(&state, 4, 3, 7, &mut Answers::default()).expect("owned");
    assert_eq!(page.state.live.cursor, RowIndex::new(7));
    let from_two = run(&at(LONG, frame(2, 2, 10, 0), 10, 2), 4, 0, 7, &mut Answers::default()).expect("owned");
    assert_eq!(from_two.state.live.cursor, RowIndex::new(9));
}

#[test]
fn a_move_of_zero_rows_is_rejected_and_only_the_wrapper_stores() {
    let state = at(PICKER, frame(1, 1, 4, 0), 4, 2);
    let mut answers = Answers::default();
    let transition = run(&state, 4, 1, 0, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(transition.state, state);
    assert_eq!(answers.calls.len(), 1);
    assert_eq!(answers.stores(), [(FrameDepth::Second, SnapshotSlot::new(1))]);
}

#[test]
fn a_kind_the_switch_sends_to_its_default_arm_is_rejected_and_only_the_wrapper_stores() {
    let state = at(PICKER, frame(1, 1, 4, 0), 4, 2);
    for kind in [0, 3, 0xc, 0xd, 0x14, 0x44, 0x49, 0xffff_ffff] {
        let mut answers = Answers::default();
        let transition = run(&state, kind, 1, 0x1d, &mut answers).expect("owned");
        assert_eq!(transition.result, EngineResult::Rejected, "kind {kind:#x}");
        assert_eq!(transition.state, state, "kind {kind:#x}");
        assert_eq!(answers.stores(), [(FrameDepth::Second, SnapshotSlot::new(1))], "kind {kind:#x}");
    }
}

#[test]
fn push_notifies_before_it_asks_availability_and_opens_the_child_at_its_initial_row() {
    let mut state = at(PAGE, frame(1, 1, 3, 0), 3, 1);
    state.stack[2] = frame(2, 2, 4, 0);
    let mut answers = Answers {
        availability: vec![RowState::OFFERED, RowState::OFFERED, RowState::DISABLED, RowState::DISABLED],
        initial_row: vec![Some(RowToken::new(0))],
        ..Answers::default()
    };
    let transition = run(&state, 0xe, 1, 0x1d, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    let after = transition.state;
    assert_eq!(after.node, OpenNode::Tree(PICKER));
    assert_eq!(after.depth, StackDepth::new(2));
    assert_eq!(after.stack[1], frame(1, 1, 3, 0));
    assert_eq!(after.remembered[1], RowToken::new(0x21));
    assert_eq!(after.push_classifier, FrameDepth::First);
    assert_eq!(after.live, frame(0, 0, 4, 0));
    assert_eq!(after.saved, frame(0, 0, 4, 0));
    assert_eq!(after.total, RowCount::new(4));
    assert_eq!(after.visible_at_open, VisibleCount::new(4));
    assert_eq!(&after.row_states[..5], &[RowState::OFFERED, RowState::OFFERED, RowState::DISABLED, RowState::DISABLED, RowState::OFFERED]);
    assert_eq!(after.last_move, state.last_move);
    let mut expected = vec![Call::Perform(Effect::Notify(notify(StageKind::Push, 1, 0x1d, 5))), Call::Perform(Effect::PageEntry)];
    expected.extend((0..4).map(|token| Call::Availability(MenuClass::new(0x104), RowToken::new(token))));
    expected.push(Call::InitialRow(StageKind::Push, StageNode::new(1), MenuClass::new(0x104)));
    assert_eq!(&answers.calls[..7], &expected[..]);
    assert_eq!(answers.stores(), [(FrameDepth::Second, SnapshotSlot::new(1)), (FrameDepth::Second, SnapshotSlot::new(1))]);
}

#[test]
fn push_keeping_a_restored_cursor_past_the_rows_reads_the_words_after_them() {
    let mut state = at(PAGE, frame(1, 1, 3, 0), 3, 1);
    state.stack[2] = frame(20, 19, 20, 13);
    let values = 0x0090_0000;
    let memory = vec![(0x0078_0080 + 0x20, values), (values + 8 * 20, 2)];
    let mut answers = Answers { availability: vec![RowState::OFFERED; 4], initial_row: vec![None], memory, ..Answers::default() };
    let transition = run(&state, 0xe, 1, 0x1d, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.live, frame(20, 2, 4, 0));
    assert!(answers.calls.contains(&Call::Memory(values + 8 * 20)));
    assert!(answers.calls.contains(&Call::Perform(Effect::StoreFromBlock { slot: SnapshotSlot::new(1) })));
}

#[test]
fn push_into_a_node_without_selectable_rows_pops_back_and_reopens_the_parent() {
    let mut state = at(PAGE, frame(1, 1, 3, 0), 3, 1);
    state.stack[2] = frame(2, 2, 4, 0);
    let mut availability = vec![RowState::DISABLED; 4];
    availability.extend([RowState::OFFERED; 3]);
    let mut answers = Answers { availability, initial_row: vec![None], ..Answers::default() };
    let transition = run(&state, 0xe, 1, 0x1d, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    let after = transition.state;
    assert_eq!(after.node, OpenNode::Tree(PAGE));
    assert_eq!(after.depth, StackDepth::new(1));
    assert_eq!(after.live, frame(1, 1, 3, 0));
    assert_eq!(after.stack[2], frame(2, 2, 4, 0));
    assert_eq!(after.total, RowCount::new(3));
    assert_eq!(answers.notifies(), [notify(StageKind::Push, 1, 0x1d, 5), notify(StageKind::Pop, 1, StageId::NESTED_POP.get(), 0x104)]);
    assert_eq!(
        answers.calls.iter().filter(|call| matches!(call, Call::InitialRow(..))).collect::<Vec<_>>(),
        [&Call::InitialRow(StageKind::Pop, StageNode::new(1), MenuClass::new(5))]
    );
    assert_eq!(answers.stores(), [(FrameDepth::First, SnapshotSlot::new(1)); 3]);
}

#[test]
fn open_of_a_node_without_selectable_rows_or_parent_is_rejected() {
    let mut answers = Answers { availability: vec![RowState::HIDDEN], ..Answers::default() };
    let transition = run(&closed(), 1, 0, 0, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(transition.state.menu_open, MenuOpen::Closed);
    assert_eq!(transition.state.visible_at_open, VisibleCount::new(0));
    assert!(answers.notifies().is_empty());
}

#[test]
fn pop_restores_the_parent_cursor() {
    let mut state = at(PICKER, frame(0, 0, 4, 0), 4, 2);
    state.stack[1] = frame(1, 1, 3, 0);
    state.remembered[1] = RowToken::new(0x55);
    let mut answers = Answers::offering(3);
    let transition = run(&state, 0xf, 1, 0x1a, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    let after = transition.state;
    assert_eq!(after.node, OpenNode::Tree(PAGE));
    assert_eq!(after.depth, StackDepth::new(1));
    assert_eq!(after.stack[2], frame(0, 0, 4, 0));
    assert_eq!(after.live, frame(1, 1, 3, 0));
    assert_eq!(after.remembered[1], RowToken::new(0x55));
    assert_eq!(answers.notifies(), [notify(StageKind::Pop, 1, 0x1a, 0x104)]);
    assert_eq!(answers.stores(), [(FrameDepth::First, SnapshotSlot::new(1)), (FrameDepth::First, SnapshotSlot::new(1))]);
}

#[test]
fn a_pop_below_the_first_stack_frame_restores_the_words_before_the_stack() {
    let mut state = at(PAGE, frame(1, 1, 3, 0), 3, 0);
    state.remembered[0x82..0x86].copy_from_slice(&[RowToken::new(1), RowToken::new(1), RowToken::new(1), RowToken::new(0)]);
    let mut answers = Answers::offering(1);
    let transition = run(&state, 0xf, 1, 0x1a, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.node, OpenNode::Tree(TOP));
    assert_eq!(transition.state.depth, StackDepth::new(u32::MAX));
    assert_eq!(transition.state.stack[0], frame(1, 1, 3, 0));
    assert_eq!(transition.state.live.cursor, RowIndex::new(1));
}

#[test]
fn a_push_past_the_last_stack_frame_is_refused() {
    let state = at(PAGE, frame(1, 1, 3, 0), 3, (STACK_FRAMES - 1) as u32);
    assert_eq!(run(&state, 0xe, 1, 0x1d, &mut Answers::offering(4)).err(), Some(Refusal::StackIndex));
}

#[test]
fn open_steps_past_a_hidden_initial_row() {
    let mut state = closed();
    state.remembered[1] = RowToken::new(0x22);
    state.stack[4] = frame(9, 9, 9, 9);
    let mut answers = Answers {
        availability: vec![RowState::HIDDEN, RowState::OFFERED, RowState::OFFERED],
        initial_row: vec![Some(RowToken::new(0x20))],
        ..Answers::default()
    };
    let transition = run(&state, 1, 1, 0, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    let after = transition.state;
    assert_eq!(after.node, OpenNode::Tree(PAGE));
    assert_eq!(after.menu_open, MenuOpen::Open);
    assert_eq!(after.depth, StackDepth::new(1));
    assert_eq!(after.stack, [CursorFrame::ZERO; STACK_FRAMES]);
    assert_eq!(after.live, frame(1, 0, 2, 0));
    assert_eq!(after.saved, frame(1, 0, 2, 0));
    assert_eq!(after.visible_at_open, VisibleCount::new(2));
    assert_eq!(answers.notifies(), [notify(StageKind::Open, 1, 0x1d, 5)]);
    assert_eq!(answers.stores(), [(FrameDepth::First, SnapshotSlot::new(1))]);
}

#[test]
fn open_with_seek_id_0xe_pushes_into_the_cursor_rows_child() {
    let mut state = closed();
    state.remembered[1] = RowToken::new(0x21);
    let mut answers = Answers::offering(3 + 4);
    let transition = run(&state, 1, 1, 0xe, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.node, OpenNode::Tree(PICKER));
    assert_eq!(transition.state.depth, StackDepth::new(2));
    assert_eq!(answers.notifies(), [notify(StageKind::Open, 1, 0x1d, 5), notify(StageKind::Push, 1, 0x1d, 5)]);
}

#[test]
fn open_of_an_empty_registry_slot_reads_the_record_at_address_0() {
    let memory = vec![(0x20, 0x0090_0000), (0x0090_0000, 0x40), (0x0090_0008, 0x7fff_fffe), (0x1c, 0)];
    let mut answers = Answers { availability: vec![RowState::OFFERED], initial_row: vec![None], memory, ..Answers::default() };
    let transition = run(&closed(), 1, 2, 0, &mut answers).expect("owned");
    assert_eq!(transition.state.node, OpenNode::NONE);
    assert_eq!(transition.state.total, RowCount::new(0));
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(transition.state.menu_open, MenuOpen::Closed);
}

#[test]
fn open_of_a_slot_past_the_registry_opens_the_record_its_word_names() {
    let slot = REGISTRY_SLOTS as u32 + 4;
    let record = 0x0091_0000;
    let values = 0x0092_0000;
    let memory = vec![
        (0x0081_babc + 4 * slot, record),
        (record, 0x55),
        (record + 8, 0x199),
        (record + 0xc, 7),
        (record + 0x20, values),
        (values, 0x40),
        (values + 8, 0x41),
        (values + 16, 0x7fff_fffe),
    ];
    let mut answers = Answers { availability: vec![RowState::OFFERED; 2], initial_row: vec![None], memory, ..Answers::default() };
    let transition = run(&closed(), 1, slot, 0, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.node, OpenNode::Record(RecordAddress::new(record)));
    assert_eq!(transition.state.total, RowCount::new(2));
    assert_eq!(answers.notifies(), [notify(StageKind::Open, slot, 0x1d, 0x199)]);
    assert!(answers.calls.contains(&Call::Perform(Effect::StoreFromBlock { slot: SnapshotSlot::new(0x55) })));
}

#[test]
fn an_event_without_an_open_node_reads_the_record_at_address_0() {
    let memory = vec![(0, 0x33), (8, 0x104), (0x10, 1)];
    for (kind, result) in [(4, EngineResult::Accepted), (0xe, EngineResult::Rejected), (3, EngineResult::Rejected)] {
        let mut answers = Answers { memory: memory.clone(), ..Answers::default() };
        let transition = run(&closed(), kind, 1, 1, &mut answers).expect("owned");
        assert_eq!(transition.result, result, "kind {kind:#x}");
        assert_eq!(transition.state.node, OpenNode::NONE, "kind {kind:#x}");
        assert!(answers.calls.contains(&Call::Memory(0)), "kind {kind:#x}");
    }
    let mut answers = Answers { memory: memory.clone(), ..Answers::default() };
    let moved = run(&closed(), 4, 1, 1, &mut answers).expect("owned");
    assert_eq!(moved.state.live.cursor, RowIndex::new(1));
    let mut answers = Answers { memory, ..Answers::default() };
    let close = run(&closed(), 2, 1, 0x1d, &mut answers).expect("owned");
    assert_eq!(close.result, EngineResult::Accepted);
    assert_eq!(answers.notifies(), [notify(StageKind::Close, 1, 0x1d, 0x104)]);
    assert_eq!(close.state.remembered, closed().remembered);
}

#[test]
fn kind_0x10_pushes_twice_the_second_time_from_the_landed_node() {
    let mut state = at(TOP, frame(0, 0, 1, 0), 1, 1);
    state.stack[2] = frame(1, 1, 3, 0);
    state.stack[3] = frame(2, 2, 4, 0);
    let mut answers = Answers::offering(3 + 4);
    let transition = run(&state, 0x10, 0, 0x1d, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.node, OpenNode::Tree(PICKER));
    assert_eq!(transition.state.depth, StackDepth::new(3));
    assert_eq!(answers.notifies(), [notify(StageKind::Push, 1, 0x1d, 5), notify(StageKind::Push, 1, 0x1d, 5)]);
    assert_eq!(transition.state.remembered[0], RowToken::new(0x10));
    assert_eq!(transition.state.remembered[1], RowToken::new(0x21));
}

#[test]
fn kinds_0x11_and_0x12_pop_two_and_three_levels() {
    let mut state = at(PICKER, frame(0, 0, 4, 0), 4, 3);
    state.stack[2] = frame(1, 1, 3, 0);
    state.stack[1] = frame(0, 0, 1, 0);
    let mut answers = Answers::offering(3 + 1);
    let twice = run(&state, 0x11, 1, 0x1a, &mut answers).expect("owned");
    assert_eq!(twice.result, EngineResult::Accepted);
    assert_eq!(twice.state.node, OpenNode::Tree(TOP));
    assert_eq!(twice.state.depth, StackDepth::new(1));
    assert_eq!(answers.notifies(), [notify(StageKind::Pop, 1, 0x1a, 0x104), notify(StageKind::Pop, 0, 0x1a, 5)]);
    let mut answers = Answers::offering(3 + 1);
    let thrice = run(&state, 0x12, 1, 0x1a, &mut answers).expect("owned");
    assert_eq!(thrice.result, EngineResult::Rejected);
    assert_eq!(thrice.state.node, OpenNode::Tree(TOP));
    assert_eq!(answers.notifies().len(), 2);
}

#[test]
fn close_notifies_and_clears_the_menu_open_flag() {
    let state = at(PICKER, frame(1, 1, 4, 0), 4, 2);
    let mut answers = Answers::default();
    let transition = run(&state, 2, 1, 0x1a, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.menu_open, MenuOpen::Closed);
    assert_eq!(answers.calls.first(), Some(&Call::Perform(Effect::Notify(notify(StageKind::Close, 1, 0x1a, 0x104)))));
}

#[test]
fn close_with_an_id_outside_its_range_is_rejected_without_a_notification() {
    let state = at(PICKER, frame(1, 1, 4, 0), 4, 2);
    let mut answers = Answers::default();
    let transition = run(&state, 2, 1, 0x1e, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(transition.state.menu_open, MenuOpen::Open);
    assert!(answers.notifies().is_empty());
}

#[test]
fn a_remembered_row_for_a_node_word_past_the_block_is_stored_in_memory_after_it() {
    let state = at(LONG, frame(2, 2, 10, 0), 10, 2);
    let mut answers = Answers::default();
    run(&state, 2, 0x18e, 0x1a, &mut answers).expect("owned");
    let beyond = Effect::StoreBeyondBlock { offset: 0x16c + 4 * 0x18e, value: RowToken::new(2) };
    assert!(answers.calls.contains(&Call::Perform(beyond)));
    let aliased = run(&state, 2, 0x8b, 0x1a, &mut Answers::default()).expect("owned");
    assert_eq!(aliased.state.stack[1].ordinal, VisibleOrdinal::new(2));
}

#[test]
fn a_block_total_other_than_the_open_nodes_rows_steps_past_the_terminator() {
    let mut state = at(PAGE, frame(3, 3, 3, 0), 5, 1);
    state.saved = frame(0, 0, 3, 0);
    let values = 0x0090_0000;
    let mut answers = Answers { memory: vec![(0x0078_0040 + 0x20, values), (values + 8 * 4, 0x99)], ..Answers::default() };
    let transition = run(&state, 4, 1, 1, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.live.cursor, RowIndex::new(4));
    assert!(answers.calls.contains(&Call::Memory(values + 8 * 4)));
    assert_eq!(answers.notifies(), [notify(StageKind::MoveDown, 1, 0x1d, 5)]);
    assert_eq!(answers.calls.iter().filter(|call| **call == Call::Perform(Effect::StoreFromBlock { slot: SnapshotSlot::new(1) })).count(), 2);
}

#[test]
fn kind_9_pushes_moves_up_and_pops() {
    let mut state = at(PAGE, frame(1, 1, 3, 0), 3, 1);
    state.stack[2] = frame(2, 2, 4, 0);
    let mut answers = Answers::offering(7);
    let transition = run(&state, 9, 1, 1, &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.node, OpenNode::Tree(PAGE));
    assert_eq!(transition.state.last_move, LastMove { class: MenuClass::new(0x104), token: RowToken::new(1) });
    let kinds: Vec<StageKind> = answers.notifies().iter().map(|notify| notify.kind).collect();
    assert_eq!(kinds, [StageKind::Push, StageKind::MoveUp, StageKind::Pop]);
}

#[test]
fn kind_0xe_with_seek_id_0x18_seeks_the_target_row_and_pushes_before_its_own_step() {
    let state = at(PAGE, frame(0, 0, 3, 0), 3, 1);
    let mut answers = Answers::offering(4);
    let transition = run_on(&TREE, &state, StageEvent { kind: 0xe, node: 1, id: 0x18, extra: 0x21 }, &mut answers).expect("owned");
    assert_eq!(transition.state.node, OpenNode::Tree(PICKER));
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(answers.notifies(), [notify(StageKind::MoveDown, 1, 0x1d, 5), notify(StageKind::Push, 1, 0x1d, 5)]);
}

const SECTION: NodeRef = NodeRef::new(1);
const SECTION_PAGE: NodeRef = NodeRef::new(2);

/// A type 5 section under the top node; its row 0 leads to a page.
static SECTION_TOP_ROWS: [Row; 1] = [row(0x10, Some(SECTION))];
static SECTION_ROWS: [Row; 2] = [row(0x30, Some(SECTION_PAGE)), row(0x31, None)];
static SECTION_NODES: [Node; 3] = [
    node(0, 5, Wrap::Wraps, None, &SECTION_TOP_ROWS),
    Node { node_type: NodeType::new(5), ..node(0x41, 0x110, Wrap::Wraps, Some(TOP), &SECTION_ROWS) },
    node(0x41, 0x111, Wrap::Wraps, Some(SECTION), &PICKER_ROWS),
];
static SECTION_TREE: Tree = Tree { nodes: &SECTION_NODES, registry: registry(), identity: TreeIdentity([8; 32]) };

fn section_page() -> EngineState {
    let mut state = at(SECTION_PAGE, frame(0, 0, 4, 0), 4, 3);
    state.stack[1] = frame(0, 0, 1, 0);
    state.stack[2] = frame(1, 1, 2, 0);
    state
}

#[test]
fn a_pop_onto_a_type_5_parent_pops_again_with_the_events_id() {
    let mut answers = Answers::offering(3);
    let transition = run_on(&SECTION_TREE, &section_page(), stage(0xf, 0x41, 0x1a), &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Accepted);
    assert_eq!(transition.state.node, OpenNode::Tree(TOP));
    assert_eq!(transition.state.depth, StackDepth::new(1));
    assert_eq!(answers.notifies(), [notify(StageKind::Pop, 0x41, 0x1a, 0x111), notify(StageKind::Pop, 0, 0x1a, 0x110)]);
}

#[test]
fn a_nested_pop_landing_on_a_type_5_node_pops_again() {
    let mut state = at(SECTION, frame(0, 0, 2, 0), 2, 2);
    state.stack[1] = frame(0, 0, 1, 0);
    let mut answers = Answers { availability: [[RowState::DISABLED; 4].as_slice(), &[RowState::OFFERED; 2], &[RowState::OFFERED]].concat(), initial_row: vec![None; 2], ..Answers::default() };
    let transition = run_on(&SECTION_TREE, &state, stage(0xe, 0x41, 0x1d), &mut answers).expect("owned");
    assert_eq!(transition.state.node, OpenNode::Tree(TOP));
    assert_eq!(transition.state.depth, StackDepth::new(1));
    assert_eq!(
        answers.notifies(),
        [
            notify(StageKind::Push, 0x41, 0x1d, 0x110),
            notify(StageKind::Pop, 0x41, StageId::NESTED_POP.get(), 0x111),
            notify(StageKind::Pop, 0, StageId::NESTED_POP.get(), 0x110),
        ]
    );
}

#[test]
fn a_seek_push_move_pop_on_a_type_5_node_pushes_instead_of_seeking_then_finds_no_child() {
    let mut state = at(SECTION, frame(0, 0, 2, 0), 2, 2);
    state.stack[3] = frame(0, 0, 4, 0);
    let mut answers = Answers::offering(4 + 4 + 2);
    let transition = run_on(&SECTION_TREE, &state, StageEvent { kind: 0xa, node: 0x41, id: 1, extra: 0x31 }, &mut answers).expect("owned");
    assert_eq!(answers.notifies(), [notify(StageKind::Push, 0x41, 0x1d, 0x110)]);
    assert_eq!(transition.state.node, OpenNode::Tree(SECTION_PAGE));
    assert_eq!(transition.result, EngineResult::Rejected);
}

/// The seek-class node `0x38`, of class `0x228`.
static MARK_ROWS: [Row; 2] = [row(0x2c, None), row(0x2d, None)];
static MARK_NODES: [Node; 1] = [node(0x38, 0x228, Wrap::Wraps, None, &MARK_ROWS)];
static MARK_TREE: Tree = Tree {
    nodes: &MARK_NODES,
    registry: {
        let mut slots = [None; REGISTRY_SLOTS];
        slots[0x38] = Some(NodeRef::new(0));
        slots
    },
    identity: TreeIdentity([9; 32]),
};

#[test]
fn kind_1_on_node_0x38_marks_slot_0x2a_in_ui_states_1_and_5() {
    for (ui_state, marked) in [(1, true), (5, true), (2, false)] {
        let mut answers = Answers { ui_state, ..Answers::offering(2) };
        let transition = run_on(&MARK_TREE, &closed(), stage(1, 0x38, 0), &mut answers).expect("owned");
        assert_eq!(transition.result, EngineResult::Accepted);
        let expected = if marked { RowToken::new(0x9e) } else { RowToken::new(0) };
        assert_eq!(transition.state.remembered[0x2a], expected, "ui state {ui_state}");
    }
}

static LINKED_VALUES: [u32; 6] = [0x60, 0, 0x61, 0x0078_0080, 0x7fff_fffe, 0];
static LINKED_PAGE_ROWS: [Row; 1] = [row(0x7e, Some(NodeRef::new(1)))];
static LINKED_NODES: [Node; 3] = [
    node(1, 5, Wrap::Wraps, None, &LINKED_PAGE_ROWS),
    Node { values: Values::Linked(&LINKED_VALUES), ..node(1, 0x285, Wrap::Wraps, Some(NodeRef::new(0)), &[]) },
    node(2, 0x104, Wrap::Wraps, Some(NodeRef::new(1)), &PICKER_ROWS),
];
static LINKED_TREE: Tree = Tree { nodes: &LINKED_NODES, registry: registry(), identity: TreeIdentity([10; 32]) };

#[test]
fn a_linked_values_array_gives_rows_through_its_terminator_and_children_by_record() {
    let state = at(NodeRef::new(0), frame(0, 0, 1, 0), 1, 1);
    let mut answers = Answers::offering(2);
    let pushed = run_on(&LINKED_TREE, &state, stage(0xe, 1, 0x1d), &mut answers).expect("owned");
    assert_eq!(pushed.state.node, OpenNode::Tree(NodeRef::new(1)));
    assert_eq!(pushed.state.total, RowCount::new(2));
    let mut onward = pushed.state;
    onward.live = frame(1, 1, 2, 0);
    let mut answers = Answers { records: vec![(RecordAddress::new(0x0078_0080), NodeRef::new(2))], ..Answers::offering(4) };
    let deeper = run_on(&LINKED_TREE, &onward, stage(0xe, 1, 0x1d), &mut answers).expect("owned");
    assert_eq!(deeper.state.node, OpenNode::Tree(NodeRef::new(2)));
    let mut answers = Answers::offering(4);
    let raw = run_on(&LINKED_TREE, &onward, stage(0xe, 1, 0x1d), &mut answers).expect("owned");
    assert_eq!(raw.state.node, OpenNode::Record(RecordAddress::new(0x0078_0080)));
}

static EMPTY_PARENT_ROWS: [Row; 1] = [row(0x10, Some(NodeRef::new(1)))];
static WITHOUT_VALUES_NODES: [Node; 2] = [
    node(5, 5, Wrap::Wraps, None, &EMPTY_PARENT_ROWS),
    Node { values: Values::Null, ..node(0x62, 0x48, Wrap::Wraps, None, &[]) },
];
static WITHOUT_VALUES_TREE: Tree = Tree { nodes: &WITHOUT_VALUES_NODES, registry: registry(), identity: TreeIdentity([11; 32]) };

#[test]
fn a_second_push_from_a_node_without_values_reads_its_child_word_from_memory() {
    let mut state = at(NodeRef::new(0), frame(0, 0, 1, 0), 1, 1);
    state.stack[2] = frame(3, 0, 0, 0);
    let mut answers = Answers::default();
    let transition = run_on(&WITHOUT_VALUES_TREE, &state, stage(0x10, 5, 0x1d), &mut answers).expect("owned");
    assert_eq!(transition.result, EngineResult::Rejected);
    assert_eq!(transition.state.node, OpenNode::Tree(NodeRef::new(1)));
    assert_eq!(transition.state.total, RowCount::new(0));
    assert!(answers.calls.contains(&Call::Memory(8 * 3 + 4)));
    let mut answers = Answers { memory: vec![(8 * 3 + 4, 0x0123_4560)], ..Answers::default() };
    let pushed = run_on(&WITHOUT_VALUES_TREE, &state, stage(0x10, 5, 0x1d), &mut answers).expect("owned");
    assert_eq!(pushed.state.node, OpenNode::Record(RecordAddress::new(0x0123_4560)));
}
