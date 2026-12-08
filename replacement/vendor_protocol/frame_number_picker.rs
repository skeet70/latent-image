//! Ordinary host FRAME NO picker policy. This local two-row tree is not the
//! stock menu tree or a claim about its eligibility predicate.

use super::FrameNumber;
use menu_engine::{block::RecordAddress, engine::{Effect, EngineResult, EngineServices, StageEvent, StageId, StageKind, StageNode, UiStateWord},
    frame::{MenuClass, MenuFrameSnapshot, NodeId, NodeType, RowToken, RowsPerPage}, state::{EngineState, MenuOpen, OpenNode, RowState},
    tree::{Availability, Node, NodeRef, NodeWord10, Remember, Row, RowChild, Tree, TreeIdentity, Values, Wrap, REGISTRY_SLOTS}};
use menu_value as value;
use ordinary_picker::{self as controller, picker};

const PAGE: NodeRef = NodeRef::new(0);
const PICKER: NodeRef = NodeRef::new(1);
const PAGE_CLASS: MenuClass = MenuClass::new(5);
const CLASS: MenuClass = MenuClass::new(FrameNumber::PROPERTY.get() as u32);
const NODE: NodeId = NodeId::new(1);
const CONT: RowToken = RowToken::new(1);
const RENEW: RowToken = RowToken::new(0);
const fn token(mode: FrameNumber) -> RowToken {
    match mode { FrameNumber::Continuous => CONT, FrameNumber::Renew => RENEW }
}
fn mode(token: RowToken) -> Option<FrameNumber> {
    match token { CONT => Some(FrameNumber::Continuous), RENEW => Some(FrameNumber::Renew), _ => None }
}
static PAGE_ROWS: [Row; 1] = [Row { token: RowToken::new(FrameNumber::PROPERTY.get() as u32), child: RowChild::Node(PICKER) }];
static PICKER_ROWS: [Row; 2] = [Row { token: CONT, child: RowChild::Leaf }, Row { token: RENEW, child: RowChild::Leaf }];
const fn node(class: MenuClass, parent: Option<NodeRef>, rows: &'static [Row]) -> Node {
    Node { id: NODE, node_type: NodeType::new(0), class, rows_per_page: RowsPerPage::new(2), wrap: Wrap::Wraps,
        availability: Availability::Queried, remember: Remember::Off, parent, word10: NodeWord10::new(0), values: Values::Rows(rows) }
}
static NODES: [Node; 2] = [node(PAGE_CLASS, None, &PAGE_ROWS), node(CLASS, Some(PAGE), &PICKER_ROWS)];
const fn registry() -> [Option<NodeRef>; REGISTRY_SLOTS] {
    let mut registry = [None; REGISTRY_SLOTS];
    registry[NODE.get() as usize] = Some(PAGE);
    registry
}
static TREE: Tree = Tree { nodes: &NODES, registry: registry(), identity: TreeIdentity([0; 32]) };
const PICKER_NODE: picker::PickerNode = picker::PickerNode { node: picker::NodeAddress(2), property: picker::PropertyId(FrameNumber::PROPERTY.get()) };

/// Movement uses the engine's row states cached on opening the picker.
/// OK separately checks the current policy; a fresh open refreshes navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickerPolicy {
    pub busy: bool,
    pub parent: RowState,
    pub continuous: RowState,
    pub renew: RowState,
}
impl PickerPolicy {
    pub const READY: Self = Self { busy: false, parent: RowState::OFFERED, continuous: RowState::OFFERED, renew: RowState::OFFERED };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerOpen { Opened(FrameNumber), AlreadyOpen(FrameNumber), Busy, Unavailable }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerEffect {
    Engine(Effect),
    StageAccepted { event: StageEvent, previous: Option<controller::Selection> },
    Notification(picker::NotifyCode),
    Word(picker::WordCell, u32),
}

pub(super) enum Confirmation { None, Back, Confirmed(value::RowToken) }

pub(super) struct FrameNumberPicker { state: EngineState }
impl FrameNumberPicker {
    pub(super) const fn new() -> Self { Self { state: EngineState::EMPTY } }
    pub(super) fn highlighted(&self) -> Option<FrameNumber> {
        if self.state.node != OpenNode::Tree(PICKER) { return None; }
        mode(controller::current_selection(&TREE, &self.state)?.token)
    }
    pub(super) fn open(&mut self, desired: FrameNumber, policy: PickerPolicy, effects: &mut impl FnMut(PickerEffect)) -> Result<PickerOpen, controller::Fault> {
        if policy.parent.raw() >= RowState::DISABLED.raw() { return Ok(PickerOpen::Unavailable); }
        let mut services = HostNavigation { policy, initial: Some(token(desired)), effects };
        if self.state.menu_open == MenuOpen::Closed && controller::navigate_stage(&TREE, &mut self.state,
            StageEvent { kind: StageKind::Open.raw(), node: NODE.get(), id: 0, extra: 0 }, &mut services)? == EngineResult::Rejected {
            return Ok(PickerOpen::Unavailable);
        }
        controller::navigate_stage(&TREE, &mut self.state,
            StageEvent { kind: StageKind::Push.raw(), node: NODE.get(), id: StageId::VALUE.get(), extra: 0 }, &mut services)?;
        Ok(self.highlighted().map_or(PickerOpen::Unavailable, PickerOpen::Opened))
    }
    pub(super) fn key(&mut self, action: picker::PickerAction, policy: PickerPolicy, effects: &mut impl FnMut(PickerEffect))
        -> Result<(picker::Outcome, Confirmation), controller::Fault> {
        let mut services = HostNavigation { policy, initial: None, effects };
        let (outcome, confirmation) = controller::run_confirmed_picker(action, &PICKER_NODE, &TREE, &mut self.state, &mut services)?;
        let confirmation = match confirmation {
            controller::Confirmation::None => Confirmation::None,
            controller::Confirmation::Back => Confirmation::Back,
            controller::Confirmation::Confirmed(selected) if selected.class == CLASS && mode(selected.token).is_some() =>
                Confirmation::Confirmed(value::RowToken::new(selected.token.get())),
            _ => return Err(controller::Fault::UnownedSelection),
        };
        Ok((outcome, confirmation))
    }
}

struct HostNavigation<'a, E> { policy: PickerPolicy, initial: Option<RowToken>, effects: &'a mut E }
impl<E: FnMut(PickerEffect)> EngineServices for HostNavigation<'_, E> {
    fn perform(&mut self, _: &EngineState, effect: Effect) {
        match effect {
            Effect::Notify(_) | Effect::StoreSnapshot { .. } | Effect::PageEntry => (self.effects)(PickerEffect::Engine(effect)),
            _ => unreachable!("ordinary host tree requested a detached engine effect"),
        }
    }
    fn availability(&mut self, _: &EngineState, class: MenuClass, token: RowToken) -> RowState {
        if class == PAGE_CLASS { return self.policy.parent; }
        if class != CLASS || self.policy.parent.raw() >= RowState::DISABLED.raw() { return RowState::HIDDEN; }
        match mode(token) { Some(FrameNumber::Continuous) => self.policy.continuous, Some(FrameNumber::Renew) => self.policy.renew, None => RowState::HIDDEN }
    }
    fn initial_row(&mut self, _: &EngineState, _: StageKind, _: StageNode, class: MenuClass) -> Option<RowToken> {
        (class == CLASS).then_some(self.initial).flatten()
    }
    fn memory_word(&mut self, _: u32) -> u32 { unreachable!("ordinary host tree has no external records") }
    fn open_node(&mut self, record: RecordAddress) -> OpenNode {
        match record.get() { 1 => OpenNode::Tree(PAGE), 2 => OpenNode::Tree(PICKER), _ => OpenNode::Record(record) }
    }
    fn record_address(&mut self, node: OpenNode) -> RecordAddress {
        match node { OpenNode::Tree(reference) => RecordAddress::new(reference.index() as u32 + 1), OpenNode::Record(record) => record }
    }
    fn live_snapshot(&mut self, _: &EngineState) -> MenuFrameSnapshot { unreachable!("ordinary host tree has no detached frame") }
    fn ui_state(&mut self) -> UiStateWord { UiStateWord::new(0) }
}
impl<E: FnMut(PickerEffect)> controller::NavigationServices for HostNavigation<'_, E> {
    fn special_post(&mut self, event: StageEvent, previous: Option<controller::Selection>, _: &EngineState) {
        (self.effects)(PickerEffect::StageAccepted { event, previous });
    }
    fn busy(&mut self) -> bool { self.policy.busy }
    fn router_continuation(&mut self, result: EngineResult) -> picker::RouterResult {
        picker::RouterResult(if result == EngineResult::Accepted { 2 } else { 0 })
    }
    fn notify(&mut self, code: picker::NotifyCode) { (self.effects)(PickerEffect::Notification(code)); }
    fn read_word(&mut self, _: picker::WordCell) -> u32 { 0 }
    fn write_word(&mut self, cell: picker::WordCell, word: u32) { (self.effects)(PickerEffect::Word(cell, word)); }
}
