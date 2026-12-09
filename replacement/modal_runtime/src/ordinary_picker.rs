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
    state::{EngineState, OpenNode, RowState},
    tree::{Tree, TreeIdentity},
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

/// Controller 30's portable landed-value consumer. Visit restoration shares
/// its ordered assignment and retained effects without fabricating a row post.
pub fn consume_value(tables: &value::ValueTables, post: ValuePost, services: &mut (impl value::Settings + ImageConfigurationPort)) -> Result<(), value::Refusal> {
    let commit = value::resolve(tables, tables.target(post.property, post.token))?;
    apply_commit(&commit, services);
    Ok(())
}

fn apply_commit(commit: &value::Commit, services: &mut (impl value::Settings + ImageConfigurationPort)) {
    commit.write_to(services);
    services.value_effects(commit);
}

/// Navigation and key services shared by the immediate-value and
/// confirmation-only application routes.
pub trait NavigationServices: EngineServices {
    fn special_post(&mut self, event: StageEvent, previous: Option<Selection>, state: &EngineState);
    fn busy(&mut self) -> bool;
    fn router_continuation(&mut self, result: EngineResult) -> picker::RouterResult;
    fn notify(&mut self, code: picker::NotifyCode);
    fn read_word(&mut self, cell: picker::WordCell) -> u32;
    fn write_word(&mut self, cell: picker::WordCell, word: u32);
}

/// The controller-100 immediate-value eligibility and dispatch services.
pub trait Services: NavigationServices + value::Settings + ImageConfigurationPort {
    /// The actual live stored property value, not a backing-store read.
    fn read_live(&mut self, property: value::PropertyId) -> value::ChoiceCode;
    fn value_allowed(&mut self, mode: ValueMode, selection: Selection) -> bool;
    fn post_value(&mut self, post: ValuePost);
    /// Synchronously run the separate controller-30 consumer of this post.
    /// Its effects and return precede the enclosing stage's continuation.
    fn dispatch_value(&mut self, post: ValuePost) -> Result<(), value::Refusal>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    UnadmittedStage(u32),
    UnadmittedAction(picker::PickerAction),
    Engine(engine::Refusal),
    UnownedSelection,
    Value(value::Refusal),
}

pub fn current_selection(tree: &Tree, state: &EngineState) -> Option<Selection> {
    let OpenNode::Tree(reference) = state.node else { return None; };
    let node = tree.node(reference)?;
    Some(Selection { class: node.class, token: node.values.token(state.live.cursor.get() as usize)? })
}

/// The shared rollback bracket restores the block on rejection, but not the
/// last-move pair outside it. Engine refusal remains a distinct fault.
fn navigation(tree: &Tree, state: &mut EngineState, event: StageEvent, services: &mut impl NavigationServices)
    -> Result<(StageKind, Option<Selection>, EngineResult), Fault> {
    let Some(kind @ (StageKind::Open | StageKind::Close | StageKind::MoveDown | StageKind::MoveUp | StageKind::Push | StageKind::Pop)) = StageKind::parse(event.kind) else {
        return Err(Fault::UnadmittedStage(event.kind));
    };
    let checkpoint = *state;
    let previous = current_selection(tree, &checkpoint);
    let result = engine::apply(tree, &mut *state, event, services).map_err(Fault::Engine)?;
    if result == EngineResult::Rejected {
        let last_move = state.last_move;
        *state = checkpoint;
        state.last_move = last_move;
    } else {
        services.special_post(event, previous, state);
    }
    Ok((kind, previous, result))
}

pub fn navigate_stage(tree: &Tree, state: &mut EngineState, event: StageEvent, services: &mut impl NavigationServices) -> Result<EngineResult, Fault> {
    navigation(tree, state, event, services).map(|(_, _, result)| result)
}

/// Lifetime of one ordinary IMAGE SIZE visit. Keep this beside one engine
/// state and route its stage transitions through this module; neither the
/// guest-facing frame nor the retained busy gate owns the opening pair.
#[derive(Default)]
pub struct ImageSizeVisit {
    opening: Option<Opening>,
}

struct Opening {
    tree: TreeIdentity,
    node: OpenNode,
    rule: value::ImageSizeRule,
    pair: value::StoredImageSizePair,
}

impl ImageSizeVisit {
    pub fn opening_pair(&self, tree: &Tree, state: &EngineState, tables: &value::ValueTables) -> Option<value::StoredImageSizePair> {
        self.opening.as_ref().filter(|opening| opening.tree == tree.identity
            && opening.node == state.node && Some(opening.rule) == tables.image_size_rule()).map(|opening| opening.pair)
    }

    fn retain_for(&mut self, tree: &Tree, state: &EngineState, tables: &value::ValueTables) {
        if self.opening_pair(tree, state, tables).is_none() { self.opening = None; }
    }
}

fn live_pair(rule: value::ImageSizeRule, services: &mut impl Services) -> value::StoredImageSizePair {
    value::StoredImageSizePair { size: services.read_live(rule.size_property), aspect: services.read_live(rule.aspect_property) }
}

/// The ordinary IMAGE SIZE route retains its immediate-value eligibility
/// and dispatch on accepted move or push. A direct stage exit discards its
/// visit; only an admitted picker BACK establishes cancellation intent.
pub fn consume_stage(tree: &Tree, state: &mut EngineState, visit: &mut ImageSizeVisit, event: StageEvent,
    tables: &value::ValueTables, services: &mut impl Services) -> Result<EngineResult, Fault> {
    consume_stage_with_exit(tree, state, visit, event, tables, services).map(|(result, _)| result)
}

fn consume_stage_with_exit(tree: &Tree, state: &mut EngineState, visit: &mut ImageSizeVisit, event: StageEvent,
    tables: &value::ValueTables, services: &mut impl Services) -> Result<(EngineResult, Option<Opening>), Fault> {
    visit.retain_for(tree, state, tables);
    let (kind, _, result) = navigation(tree, state, event, services)?;
    if result == EngineResult::Rejected {
        return Ok((result, None));
    }
    match kind {
        StageKind::Pop => {
            let exited = visit.opening.take().filter(|opening| opening.node != state.node);
            return Ok((result, exited));
        }
        StageKind::Open | StageKind::Push => {
            // A newly admitted visit takes its opening live values before
            // any landed value post, even when that post is ineligible.
            visit.opening = None;
            if let (Some(rule), OpenNode::Tree(reference)) = (tables.image_size_rule(), state.node) {
                if tree.node(reference).is_some_and(|node| node.class.get() == u32::from(rule.size_property.get())) {
                    visit.opening = Some(Opening { tree: tree.identity, node: state.node, rule,
                        pair: live_pair(rule, services) });
                }
            }
        }
        StageKind::Close => { visit.opening = None; }
        _ => { visit.retain_for(tree, state, tables); }
    }
    if !matches!(kind, StageKind::MoveDown | StageKind::MoveUp | StageKind::Push) {
        return Ok((result, None));
    }
    let selected = current_selection(tree, state).ok_or(Fault::UnownedSelection)?;
    if ![ValueMode::Three, ValueMode::Two, ValueMode::One].into_iter().any(|mode| services.value_allowed(mode, selected)) {
        return Ok((result, None));
    }
    let rule = tables.image_size_rule().ok_or(Fault::UnownedSelection)?;
    if selected.class.get() != u32::from(rule.size_property.get()) {
        return Err(Fault::UnownedSelection);
    }
    let post = ValuePost { property: rule.size_property, token: value::RowToken::new(selected.token.get()) };
    services.post_value(post);
    services.dispatch_value(post).map_err(Fault::Value)?;
    Ok((result, None))
}

/// A controller-75 picker action routed to the owned stage consumer. The
/// action's stage slot is local to this call: an ignored key cannot be replayed
/// after an independent pipeline release.
pub fn run_picker(action: picker::PickerAction, node: &picker::PickerNode, tree: &Tree, state: &mut EngineState,
    visit: &mut ImageSizeVisit, tables: &value::ValueTables, services: &mut impl Services) -> Result<picker::Outcome, Fault> {
    visit.retain_for(tree, state, tables);
    drive_picker(action, node, tree, state, services, |tree, state, event, services| {
        let (result, opening) = consume_stage_with_exit(tree, state, visit, event, tables, services)?;
        let routed = services.router_continuation(result);
        // A refused router may already have popped the navigation frame:
        // discard its opening snapshot without restoring. On acceptance the
        // renderer notification must see the restored pair, even when the
        // generic picker skips that notification for the resulting node.
        if action == picker::PickerAction::Back && routed.accepted() {
            if let Some(opening) = opening {
                if live_pair(opening.rule, services) != opening.pair {
                    let commit = value::resolve_image_size_restore(tables, opening.pair).map_err(Fault::Value)?;
                    apply_commit(&commit, services);
                }
            }
        }
        Ok(routed)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation { None, Back, Confirmed(Selection) }

/// Confirmation-only application policy. No immediate-value predicate is
/// assumed; confirmation rechecks availability before the actual OK pop.
pub fn run_confirmed_picker(action: picker::PickerAction, node: &picker::PickerNode, tree: &Tree, state: &mut EngineState,
    services: &mut impl NavigationServices) -> Result<(picker::Outcome, Confirmation), Fault> {
    use picker::PickerAction::{Up, Down, Ok as Confirm, Back};
    if !matches!(action, Up | Down | Confirm | Back) { return Err(Fault::UnadmittedAction(action)); }
    let mut confirmation = Confirmation::None;
    let result = drive_picker(action, node, tree, state, services, |tree, state, event, services| {
        if action == Confirm && StageKind::parse(event.kind) == Some(StageKind::Pop) {
            let selected = current_selection(tree, state).ok_or(Fault::UnownedSelection)?;
            if services.availability(state, selected.class, selected.token).raw() >= RowState::DISABLED.raw() {
                return Ok(services.router_continuation(EngineResult::Rejected));
            }
        }
        let (kind, previous, result) = navigation(tree, state, event, services)?;
        if kind == StageKind::Pop && result == EngineResult::Accepted {
            confirmation = match action {
                Confirm => Confirmation::Confirmed(previous.ok_or(Fault::UnownedSelection)?),
                Back => Confirmation::Back,
                _ => Confirmation::None,
            };
        }
        Ok(services.router_continuation(result))
    })?;
    if !matches!(result, picker::Outcome::Result(action) if picker::RouterResult(action.0).accepted()) {
        confirmation = Confirmation::None;
    }
    Ok((result, confirmation))
}

fn drive_picker<S: NavigationServices, F>(action: picker::PickerAction, node: &picker::PickerNode, tree: &Tree,
    state: &mut EngineState, services: &mut S, route_stage: F) -> Result<picker::Outcome, Fault>
where F: FnMut(&Tree, &mut EngineState, StageEvent, &mut S) -> Result<picker::RouterResult, Fault> {
    if action == picker::PickerAction::RouterTail {
        return Err(Fault::UnadmittedAction(action));
    }
    let mut route = PickerRoute { tree, state, services, route_stage, stage: None, fault: None };
    let result = picker::run(action, node, &mut route);
    match route.fault {
        Some(fault) => Err(fault),
        None => Ok(result),
    }
}

struct PickerRoute<'a, S, F> {
    tree: &'a Tree,
    state: &'a mut EngineState,
    services: &'a mut S,
    route_stage: F,
    stage: Option<StageEvent>,
    fault: Option<Fault>,
}

impl<S, F> PickerRoute<'_, S, F> {
    fn current(&self) -> Option<&menu_engine::tree::Node> {
        let OpenNode::Tree(reference) = self.state.node else { return None; };
        self.tree.node(reference)
    }
}

impl<S: NavigationServices, F> picker::PickerServices for PickerRoute<'_, S, F>
where F: FnMut(&Tree, &mut EngineState, StageEvent, &mut S) -> Result<picker::RouterResult, Fault> {
    fn busy(&mut self) -> bool { self.services.busy() }
    fn node_id(&mut self) -> NodeId { self.current().map_or(NodeId::new(0), |node| node.id) }
    fn class(&mut self) -> picker::ClassId { picker::ClassId(self.current().map_or(0, |node| node.class.get())) }
    fn cursor_token(&mut self) -> RowToken { current_selection(self.tree, self.state).map_or(RowToken::TERMINATOR, |selection| selection.token) }
    fn stage_open(&mut self, kind: picker::StageKind, id: picker::StageId) {
        self.stage = Some(StageEvent { kind: kind.0, node: self.node_id().get(), id: id.0, extra: 0 });
    }
    fn router(&mut self) -> picker::RouterResult {
        let event = self.stage.take().expect("picker stage precedes router");
        match (self.route_stage)(self.tree, self.state, event, self.services) {
            Ok(routed) => routed,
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
