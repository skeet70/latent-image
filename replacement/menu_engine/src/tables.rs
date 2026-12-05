//! The engine over the composed tables the guest links: build with
//! `--cfg rb_menu_engine_tables` and `RB_MENU_ENGINE_{TREE,RECORDS}` naming the
//! outputs of `//replacement/bank/tables:menu-tree-rs`. Each test shows from the
//! tables that a `Refusal` or `DecodeError` cannot arise, or that the engine
//! handles every event on every registered node without one.

use super::block::{decode, mirror, DecodeError, RecordTable};
use super::engine::{apply, Effect, EngineServices, Refusal, RowWord, StageEvent, StageKind, StageNode, UiStateWord, CHAIN};
use super::frame::{FrameDepth, MenuClass, MenuFrameSnapshot, RowIndex, RowToken};
use super::state::{EngineState, MenuOpen, RowState, ROW_STATES, STACK_FRAMES};
use super::tree::{NodeIndex, NodeRef, RowChild, Tree, REGISTRY_SLOTS};

#[allow(unused_imports)]
use super::{
    block::RecordAddress,
    frame::{NodeId, NodeType, RowsPerPage},
    tree::{Availability, Label, Node, NodeWord10, Remember, Row, StringId, TreeIdentity, Values, Wrap},
};

include!(env!("RB_MENU_ENGINE_TREE"));
include!(env!("RB_MENU_ENGINE_RECORDS"));

/// `rb_select_values` as menu/recipe_bank_actions.c defines it.
mod linked {
    #[no_mangle]
    static rb_select_values: [u32; 18] =
        [0x60, 0, 0x61, 0, 0x62, 0, 0x63, 0, 0x64, 0, 0x65, 0, 0x66, 0, 0x67, 0, 0x7fff_fffe, 0];
}

fn refs() -> impl Iterator<Item = NodeRef> {
    (0..TREE.nodes.len()).map(|index| NodeRef::new(index as u16))
}

fn node(node: NodeRef) -> &'static Node {
    TREE.node(node).expect("in the tree")
}

fn children(of: &Node) -> impl Iterator<Item = RowChild> + '_ {
    (0..of.values.len()).filter_map(move |index| of.values.row(index)).map(|row| row.child)
}

fn ancestors(of: NodeRef) -> Vec<NodeRef> {
    let mut chain = Vec::new();
    let mut at = of;
    while let Some(parent) = node(at).parent {
        assert!(chain.len() < TREE.nodes.len(), "parent cycle at {of:?}");
        chain.push(parent);
        at = parent;
    }
    chain
}

/// Levels of pushes below `of`.
fn height(of: NodeRef, seen: usize) -> usize {
    assert!(seen <= TREE.nodes.len(), "child cycle at {of:?}");
    children(node(of))
        .filter_map(|child| match child {
            RowChild::Node(child) => Some(1 + height(child, seen + 1)),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

fn registered() -> impl Iterator<Item = (NodeIndex, NodeRef)> {
    (0..REGISTRY_SLOTS as u32).filter_map(|slot| {
        let index = NodeIndex::parse(slot)?;
        TREE.registered(index).map(|node| (index, node))
    })
}

#[test]
fn every_reference_in_the_tree_names_a_node() {
    let valid = |node: NodeRef| node.index() < TREE.nodes.len();
    for at in refs() {
        let of = node(at);
        assert!(of.parent.map_or(true, valid), "{at:?} parent");
        for child in children(of) {
            assert!(!matches!(child, RowChild::Node(child) if !valid(child)), "{at:?} child");
        }
    }
    assert!(TREE.registry.iter().flatten().all(|&node| valid(node)));
}

#[test]
fn the_record_table_serves_the_tree_and_every_engine_state_decodes() {
    assert!(RECORDS.serves(&TREE), "{:?}", DecodeError::TableMismatch);
    for at in refs() {
        for depth in [FrameDepth::Root, FrameDepth::First, FrameDepth::Second] {
            for open in [MenuOpen::Closed, MenuOpen::Open] {
                let state = EngineState { node: Some(at), push_classifier: depth, menu_open: open, ..EngineState::EMPTY };
                let (block, last_move) = mirror(&state, &RECORDS);
                assert_eq!(decode(&block, &last_move, &TREE, &RECORDS), Ok(state), "{at:?}");
            }
        }
    }
}

#[test]
fn every_linked_values_array_holds_only_leaf_rows() {
    for at in refs() {
        if let Values::Linked(_) = node(at).values {
            assert!(children(node(at)).all(|child| child == RowChild::Leaf), "{at:?}");
        }
    }
}

#[test]
fn no_node_has_more_rows_than_the_row_states() {
    let most = refs().map(|at| node(at).values.len()).max().unwrap_or(0);
    assert!(most < ROW_STATES, "{most} rows");
}

/// A node without values is current only after a push into it returns 0,
/// which every caller of `0xd4dd2c` rolls back (`restore_menu_state`), and
/// whose only later read is the child word of a second push, past address 0.
#[test]
fn every_node_without_values_is_queried_and_registered_only_under_a_parent() {
    for at in refs() {
        let of = node(at);
        if of.values == Values::Null {
            assert_eq!(of.availability, Availability::Queried, "{at:?}");
            assert!(of.parent.is_some() || !registered().any(|(_, node)| node == at), "{at:?} opens and stays");
        }
        if let Some(parent) = of.parent {
            assert!(node(parent).values.is_present(), "{at:?} has a parent without values");
        }
    }
}

#[test]
fn every_stack_index_a_push_or_pop_reaches_lies_inside_the_block() {
    let mut deepest = 0i64;
    let mut shallowest = 1i64;
    for (_, at) in registered() {
        let chain = ancestors(at);
        deepest = deepest.max(1 + height(at, 0) as i64);
        for (pops, ancestor) in chain.iter().enumerate() {
            let depth = 1 - (pops as i64 + 1);
            shallowest = shallowest.min(depth);
            deepest = deepest.max(depth + height(*ancestor, 0) as i64);
        }
    }
    assert!(deepest < STACK_FRAMES as i64, "a push reads stack[{deepest}]");
    assert!(shallowest >= -((0x384 - 0x16c) / 16), "a pop reads stack[{shallowest}]");
}

#[test]
fn a_chain_of_nested_pops_fits_its_pending_stack() {
    let longest = refs().map(|at| ancestors(at).len()).max().unwrap_or(0);
    assert!(3 * longest + 2 <= CHAIN, "{longest} parents");
}

#[test]
fn no_node_id_names_the_node_classifier_or_menu_open_word_as_a_remembered_slot() {
    for at in refs() {
        let id = node(at).id.get();
        assert!(!matches!(id, 0xaf | 0xb0 | 0x3fff_ffa5), "{at:?} id {id:#x}");
    }
}

/// Every row offered, no initial row, the terminator pair past the rows.
struct Offering;

impl EngineServices for Offering {
    fn perform(&mut self, _: &EngineState, _: Effect) {}

    fn availability(&mut self, _: &EngineState, _: MenuClass, _: RowToken) -> RowState {
        RowState::OFFERED
    }

    fn initial_row(&mut self, _: &EngineState, _: StageKind, _: StageNode, _: MenuClass) -> Option<RowToken> {
        None
    }

    fn row_word(&mut self, _: &EngineState, _: NodeRef, _: RowIndex, word: RowWord) -> u32 {
        match word {
            RowWord::Token => RowToken::TERMINATOR.get(),
            RowWord::Child => 0,
        }
    }

    fn node_at(&mut self, record: RecordAddress) -> Option<NodeRef> {
        RECORDS.node(record)
    }

    fn live_snapshot(&mut self, _: &EngineState) -> MenuFrameSnapshot {
        MenuFrameSnapshot::DETACHED
    }

    fn ui_state(&mut self) -> UiStateWord {
        UiStateWord::new(5)
    }
}

#[test]
fn every_kind_on_every_registered_node_runs_without_a_refusal() {
    let ids = |rows_per_page: u32| [0, 1, 2, rows_per_page, 0xe, 0x10, 0x11, 0x12, 0x15, 0x17, 0x18, 0x1a, 0x1d];
    let kinds = (0..=0x14).chain(0x45..=0x49);
    let mut events = 0usize;
    for (slot, _) in registered() {
        let mut opened = EngineState::EMPTY;
        let open = StageEvent { kind: 1, node: slot.raw(), id: 0, extra: 0 };
        apply(&TREE, &mut opened, open, &mut Offering).unwrap_or_else(|refusal: Refusal| panic!("open {slot:?}: {refusal:?}"));
        let current = opened.node.expect("an open leaves a node");
        let word = node(current).id.get();
        for kind in kinds.clone() {
            for id in ids(node(current).rows_per_page.get()) {
                let mut state = opened;
                let event = StageEvent { kind, node: word, id, extra: 0x21 };
                let result = apply(&TREE, &mut state, event, &mut Offering);
                assert!(result.is_ok(), "slot {slot:?} {event:x?}: {result:?}");
                let (block, last_move) = mirror(&state, &RECORDS);
                assert_eq!(decode(&block, &last_move, &TREE, &RECORDS), Ok(state), "slot {slot:?} {event:x?}");
                events += 1;
            }
        }
    }
    println!("{events} events over {} registered nodes", registered().count());
}
