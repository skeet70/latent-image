//! Portable controller-100 stage consumer for the ordinary IMAGE SIZE route.
//! Controller-75's picker posts through this consumer; the special post,
//! value-eligibility predicate, router continuation and retained value effects
//! still cross service boundaries. No device or clock model is implied.

#![no_std]

#[path = "picker.rs"]
pub mod picker;
#[path = "ordinary_quality.rs"]
pub mod quality;

use menu_engine::{
    engine::{self, EngineResult, EngineServices, StageEvent, StageKind},
    frame::{MenuClass, NodeId, RowToken},
    state::{EngineState, OpenNode},
    tree::Tree,
};
use menu_value as value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub class: MenuClass,
    pub token: RowToken,
}

/// The three eligibility queries to the retained value predicate, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueMode { Three, Two, One }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValuePost {
    pub property: value::PropertyId,
    pub token: value::RowToken,
}
/// The retained effect boundary of controller 30's value application.
/// This receives the resolved commit after its ordered property writes and
/// owns any resulting image-configuration submission.
pub trait ImageConfigurationPort {
    fn value_effects(&mut self, commit: &value::Commit);
}

/// Controller 30's portable value consumer. Only this entry applies a value
/// in the portable stage-to-value handoff.
pub fn consume_value(tables: &value::ValueTables, post: ValuePost, services: &mut (impl value::Settings + ImageConfigurationPort)) -> Result<(), value::Refusal> {
    let commit = value::resolve(tables, tables.target(post.property, post.token))?;
    commit.write_to(services);
    services.value_effects(&commit);
    Ok(())
}

/// The retained services of controller 100 and the picker action.
pub trait Services: EngineServices {
    fn special_post(&mut self, event: StageEvent, previous: Option<Selection>, state: &EngineState);
    fn value_allowed(&mut self, mode: ValueMode, selection: Selection) -> bool;
    fn post_value(&mut self, post: ValuePost);
    /// Synchronously run the separate controller-30 consumer of this post.
    /// Its effects and return precede the enclosing stage's continuation.
    fn dispatch_value(&mut self, post: ValuePost) -> Result<(), value::Refusal>;
    /// The independent Menu admission query, including an outstanding pipeline reply.
    fn busy(&mut self) -> bool;
    fn router_continuation(&mut self, result: EngineResult) -> picker::RouterResult;
    fn notify(&mut self, code: picker::NotifyCode);
    fn read_word(&mut self, cell: picker::WordCell) -> u32;
    fn write_word(&mut self, cell: picker::WordCell, word: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    UnadmittedStage(u32),
    UnadmittedAction(picker::PickerAction),
    Engine(engine::Refusal),
    UnownedSelection,
    Value(value::Refusal),
}

fn selection(tree: &Tree, state: &EngineState) -> Option<Selection> {
    let OpenNode::Tree(reference) = state.node else { return None; };
    let node = tree.node(reference)?;
    Some(Selection { class: node.class, token: node.values.token(state.live.cursor.get() as usize)? })
}

/// The controller-100 rollback bracket and regular value-post branch, scoped
/// to Open, Close, Up, Down, Push and Pop on the ordinary route. On a rejected
/// engine result the block is restored, not the last-move pair outside it.
/// An engine refusal is a fault, not a rejected stock transition.
pub fn consume_stage(tree: &Tree, state: &mut EngineState, event: StageEvent, tables: &value::ValueTables, services: &mut impl Services) -> Result<EngineResult, Fault> {
    let Some(kind @ (StageKind::Open | StageKind::Close | StageKind::MoveDown | StageKind::MoveUp | StageKind::Push | StageKind::Pop)) = StageKind::parse(event.kind) else {
        return Err(Fault::UnadmittedStage(event.kind));
    };
    let checkpoint = *state;
    let previous = selection(tree, &checkpoint);
    let result = engine::apply(tree, &mut *state, event, services).map_err(Fault::Engine)?;
    if result == EngineResult::Rejected {
        let last_move = state.last_move;
        *state = checkpoint;
        state.last_move = last_move;
        return Ok(result);
    }
    services.special_post(event, previous, state);
    if !matches!(kind, StageKind::MoveDown | StageKind::MoveUp | StageKind::Push) {
        return Ok(result);
    }
    let selected = selection(tree, state).ok_or(Fault::UnownedSelection)?;
    if ![ValueMode::Three, ValueMode::Two, ValueMode::One].into_iter().any(|mode| services.value_allowed(mode, selected)) {
        return Ok(result);
    }
    let rule = tables.image_size_rule().ok_or(Fault::UnownedSelection)?;
    if selected.class.get() != u32::from(rule.size_property.get()) {
        return Err(Fault::UnownedSelection);
    }
    let post = ValuePost { property: rule.size_property, token: value::RowToken::new(selected.token.get()) };
    services.post_value(post);
    services.dispatch_value(post).map_err(Fault::Value)?;
    Ok(result)
}

/// A controller-75 picker action routed to the owned stage consumer. The
/// action's stage slot is local to this call: an ignored key cannot be replayed
/// after an independent pipeline release.
pub fn run_picker(action: picker::PickerAction, node: &picker::PickerNode, tree: &Tree, state: &mut EngineState, tables: &value::ValueTables, services: &mut impl Services) -> Result<picker::Outcome, Fault> {
    if action == picker::PickerAction::RouterTail {
        return Err(Fault::UnadmittedAction(action));
    }
    let mut route = PickerRoute { tree, state, tables, services, stage: None, fault: None };
    let result = picker::run(action, node, &mut route);
    match route.fault {
        Some(fault) => Err(fault),
        None => Ok(result),
    }
}

struct PickerRoute<'a, S> {
    tree: &'a Tree,
    state: &'a mut EngineState,
    tables: &'a value::ValueTables,
    services: &'a mut S,
    stage: Option<StageEvent>,
    fault: Option<Fault>,
}

impl<S: Services> PickerRoute<'_, S> {
    fn current(&self) -> Option<&menu_engine::tree::Node> {
        let OpenNode::Tree(reference) = self.state.node else { return None; };
        self.tree.node(reference)
    }
}

impl<S: Services> picker::PickerServices for PickerRoute<'_, S> {
    fn busy(&mut self) -> bool { self.services.busy() }
    fn node_id(&mut self) -> NodeId { self.current().map_or(NodeId::new(0), |node| node.id) }
    fn class(&mut self) -> picker::ClassId { picker::ClassId(self.current().map_or(0, |node| node.class.get())) }
    fn cursor_token(&mut self) -> RowToken { selection(self.tree, self.state).map_or(RowToken::TERMINATOR, |selection| selection.token) }
    fn stage_open(&mut self, kind: picker::StageKind, id: picker::StageId) {
        self.stage = Some(StageEvent { kind: kind.0, node: self.node_id().get(), id: id.0, extra: 0 });
    }
    fn router(&mut self) -> picker::RouterResult {
        let event = self.stage.take().expect("picker stage precedes router");
        match consume_stage(self.tree, self.state, event, self.tables, self.services) {
            Ok(result) => self.services.router_continuation(result),
            Err(fault) => {
                self.fault = Some(fault);
                // Stop the picker's post-router effects; the public entry returns the fault.
                picker::RouterResult(0)
            }
        }
    }
    fn notify(&mut self, code: picker::NotifyCode) { self.services.notify(code); }
    fn read_word(&mut self, cell: picker::WordCell) -> u32 { self.services.read_word(cell) }
    fn write_word(&mut self, cell: picker::WordCell, word: u32) { self.services.write_word(cell, word); }
}
