//! Owned replacement for `FUN_00bfb028`. `rb_modal_dispatch(r0 = id)` returns
//! the action result, or zero for a null cell base or null action entry.
//!
//! Retained stock services: prehook `0x00d0cc68`; pointer tables `0x00cf58b8`,
//! `0x00cfe2a8`, `0x00d0013c`; event/width/state cells `0x014676e4`,
//! `0x00cd5e78`, `0x01467588`; prehook shadow `0x0095037e`.

#[cfg(target_arch = "arm")]
core::arch::global_asm!(include_str!("dispatch.S"), options(raw));

#[cfg(all(target_arch = "arm", not(rb_modal75_owned)))]
core::arch::global_asm!(include_str!("entry.S"), options(raw));

#[cfg(all(target_arch = "arm", rb_modal75_owned, not(rb_fixed_bank)))]
core::arch::global_asm!(include_str!("takeover.S"), options(raw));

#[cfg(all(target_arch = "arm", rb_modal75_owned, rb_fixed_bank))]
core::arch::global_asm!(include_str!("takeover_terminal.S"), options(raw));

const CELL_POINTERS: u32 = 0x00cf_58b8;
const ACTION_POINTERS: u32 = 0x00cf_e2a8;
const TRANSITION_POINTERS: u32 = 0x00d0_013c;
const EVENT_CELLS: u32 = 0x0146_76e4;
const WIDTH_CELLS: u32 = 0x00cd_5e78;
const STATE_CELLS: u32 = 0x0146_7588;
/// Machine ids `0..174`: the stock call sites pass 0..173 and the 174 state cells end where the event cells begin.
#[cfg(all(target_arch = "arm", rb_modal75_owned))]
const MACHINES: u32 = (EVENT_CELLS - STATE_CELLS) / 2;

/// The full word indexes the pointer tables; both table and halfword offsets
/// wrap at 32 bits.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct ControllerId(u32);

impl ControllerId {
    const fn new(word: u32) -> Self {
        Self(word)
    }

    const fn word(self) -> u32 {
        self.0
    }

    #[inline(always)]
    fn pointer_offset(self) -> u32 {
        self.0.wrapping_mul(4)
    }

    #[inline(always)]
    fn halfword_offset(self) -> u32 {
        self.0.wrapping_mul(2)
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Event(u16);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Width(u16);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct State(u16);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct CellIndex(u16);

impl CellIndex {
    #[inline(always)]
    fn compute(event: Event, width: Width, state: State) -> Self {
        let index = u32::from(event.0)
            .wrapping_mul(u32::from(width.0))
            .wrapping_add(u32::from(state.0));
        Self(index as u16)
    }

    #[inline(always)]
    fn byte_offset(self) -> u32 {
        u32::from(self.0).wrapping_mul(4)
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct ActionIndex(u16);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct CellHigh(i16);

impl CellHigh {
    #[inline(always)]
    fn from_word(word: u16) -> Self {
        Self(word as i16)
    }

    #[inline(always)]
    fn positive_index(self) -> Option<u16> {
        if self.0 > 0 { Some(self.0 as u16) } else { None }
    }

    #[inline(always)]
    fn state_value(self) -> StateValue {
        StateValue(self.0.wrapping_neg() as u16)
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct StateValue(u16);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct ActionTarget(u32);

impl ActionTarget {
    #[inline(always)]
    fn from_word(word: u32) -> Option<Self> {
        if word == 0 { None } else { Some(Self(word)) }
    }

    #[inline(always)]
    fn word(self) -> u32 {
        self.0
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct TransitionTarget(u32);

impl TransitionTarget {
    #[inline(always)]
    fn from_word(word: u32) -> Option<Self> {
        if word == 0 { None } else { Some(Self(word)) }
    }

    #[inline(always)]
    fn word(self) -> u32 {
        self.0
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct CellTable(u32);

impl CellTable {
    #[inline(always)]
    fn present(self) -> Option<CellAddress> {
        if self.0 == 0 { None } else { Some(CellAddress(self.0)) }
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct ActionTable(u32);

impl ActionTable {
    #[inline(always)]
    fn entry(self, index: ActionIndex) -> Option<ActionTarget> {
        let address = self.0.wrapping_add(u32::from(index.0).wrapping_mul(4));
        ActionTarget::from_word(unsafe { read_word(address) })
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct TransitionTable(u32);

impl TransitionTable {
    #[inline(always)]
    fn base(self) -> u32 {
        self.0
    }

    #[inline(always)]
    fn entry(self, index: u16) -> Option<TransitionTarget> {
        let address = self.0.wrapping_add(u32::from(index).wrapping_mul(4));
        TransitionTarget::from_word(unsafe { read_word(address) })
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct CellAddress(u32);

impl CellAddress {
    #[inline(always)]
    fn action_index(self) -> ActionIndex {
        ActionIndex(unsafe { read_half(self.0) })
    }

    #[inline(always)]
    fn high(self) -> CellHigh {
        CellHigh::from_word(unsafe { read_half(self.0.wrapping_add(2)) })
    }

    #[inline(always)]
    fn offset(address: u32, index: CellIndex) -> u32 {
        address.wrapping_add(index.byte_offset())
    }
}

#[derive(Clone, Copy)]
struct Captured {
    cell: CellTable,
    action: ActionTable,
    transition: TransitionTable,
    event: Event,
    width: Width,
    state: State,
}

impl Captured {
    #[inline(always)]
    unsafe fn capture(controller: ControllerId) -> Self {
        let cell = CellTable(unsafe { read_word(CELL_POINTERS.wrapping_add(controller.pointer_offset())) });
        let action = ActionTable(unsafe { read_word(ACTION_POINTERS.wrapping_add(controller.pointer_offset())) });
        let transition = TransitionTable(unsafe { read_word(TRANSITION_POINTERS.wrapping_add(controller.pointer_offset())) });
        let event = Event(unsafe { read_half(EVENT_CELLS.wrapping_add(controller.halfword_offset())) });
        let width = Width(unsafe { read_half(WIDTH_CELLS.wrapping_add(controller.halfword_offset())) });
        let state = State(unsafe { read_half(STATE_CELLS.wrapping_add(controller.halfword_offset())) });
        Self { cell, action, transition, event, width, state }
    }
}

#[inline(always)]
unsafe fn read_word(address: u32) -> u32 {
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

#[inline(always)]
unsafe fn read_half(address: u32) -> u16 {
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

#[inline(always)]
fn state_cell(controller: ControllerId) -> *mut u16 {
    STATE_CELLS.wrapping_add(controller.halfword_offset()) as *mut u16
}

#[repr(C)]
struct Residue {
    first: u32,
    second: u32,
}

#[inline(always)]
fn residue(packed: u64) -> Residue {
    Residue { first: packed as u32, second: (packed >> 32) as u32 }
}

unsafe extern "C" {
    fn rb_modal_call_prehook(controller: u32, state: u32, event: u32, doubled: u32) -> u64;
    fn rb_modal_call(target: u32, first: u32, second: u32, third: u32) -> u64;
}

#[cfg(rb_modal75_owned)]
#[path = "modal75.rs"]
mod modal75;

#[cfg(rb_modal75_owned)]
use modal75::picker;

#[cfg(rb_modal75_owned)]
unsafe extern "C" {
    fn rb_call_transition() -> u32;
}

/// The open menu node pointer, `firmware.current_menu`.
#[cfg(rb_modal75_owned)]
const OPEN_NODE: u32 = 0x0095_71d0;

#[cfg(rb_modal75_owned)]
#[allow(clashing_extern_declarations)]
unsafe extern "C" {
    fn rb_call_modal_query(query: u32) -> u32;
    fn rb_call_stage_open(kind: u32, id: u32);
    fn rb_call_redraw(code: u32);
    fn rb_lifecycle_node() -> u32;
    fn rb_lifecycle_class() -> u32;
    fn rb_lifecycle_token() -> u32;
}

#[cfg(all(rb_modal75_owned, not(rb_fixed_bank)))]
unsafe extern "C" {
    fn rb_bank_key_left() -> u32;
    fn rb_bank_key_right() -> u32;
}

#[cfg(rb_modal75_owned)]
struct ArmPicker;

#[cfg(rb_modal75_owned)]
impl picker::PickerServices for ArmPicker {
    fn busy(&mut self) -> bool {
        unsafe { rb_call_modal_query(0x53) != 0 }
    }
    fn node_id(&mut self) -> menu_engine::frame::NodeId {
        menu_engine::frame::NodeId::new(unsafe { rb_lifecycle_node() })
    }
    fn class(&mut self) -> picker::ClassId {
        picker::ClassId(unsafe { rb_lifecycle_class() })
    }
    fn cursor_token(&mut self) -> menu_engine::frame::RowToken {
        menu_engine::frame::RowToken::new(unsafe { rb_lifecycle_token() })
    }
    fn stage_open(&mut self, kind: picker::StageKind, id: picker::StageId) {
        unsafe { rb_call_stage_open(kind.0, id.0) }
    }
    fn router(&mut self) -> picker::RouterResult {
        picker::RouterResult(unsafe { rb_call_transition() })
    }
    fn notify(&mut self, code: picker::NotifyCode) {
        unsafe { rb_call_redraw(code.0) }
    }
    fn read_word(&mut self, cell: picker::WordCell) -> u32 {
        unsafe { read_word(cell.address()) }
    }
    fn write_word(&mut self, cell: picker::WordCell, value: u32) {
        unsafe { core::ptr::write_volatile(cell.address() as *mut u32, value) }
    }
}

#[cfg(rb_modal75_owned)]
struct ArmServices;

#[cfg(rb_modal75_owned)]
impl modal75::GenericServices for ArmServices {
    fn transition(&mut self) -> u32 {
        unsafe { rb_call_transition() }
    }

    fn write_state(&mut self, state: modal75::State75) {
        unsafe { core::ptr::write_volatile(state_cell(ControllerId::new(75)), state.raw()) };
    }
}

/// The stock action behind the bank's key arms; the fixed bank links no bank code.
#[cfg(all(rb_modal75_owned, not(rb_fixed_bank)))]
#[inline(never)]
fn stock_picker_action(target: ActionTarget) -> ActionTarget {
    if target.word() == rb_bank_key_left as *const () as usize as u32 {
        ActionTarget(0x00c6_f14c)
    } else if target.word() == rb_bank_key_right as *const () as usize as u32 {
        ActionTarget(0x00c7_0528)
    } else {
        target
    }
}

#[cfg(all(rb_modal75_owned, rb_fixed_bank))]
fn stock_picker_action(target: ActionTarget) -> ActionTarget {
    target
}

/// Reads the whole cell word, for a positive high halfword the selected
/// transition entry, and for a picker cell the open node, before the action.
#[cfg(rb_modal75_owned)]
#[inline(always)]
fn owned_plan(controller: ControllerId, captured: &Captured, cell: CellAddress, action: Option<ActionTarget>) -> modal75::Plan {
    if controller.word() != 75 {
        return modal75::Plan::Stock;
    }
    let action = action.map(stock_picker_action);
    let transition = cell.high().positive_index().map(|index| captured.transition.entry(index).map_or(0, TransitionTarget::word));
    modal75::plan(
        &modal75::TABLE,
        captured.event.0,
        captured.state.0,
        modal75::LiveCell { word: unsafe { read_word(cell.0) }, target: action.map_or(0, ActionTarget::word), transition },
        || picker::NodeAddress(unsafe { read_word(OPEN_NODE) }),
    )
}

/// # Safety
///
/// Every action and transition entry the captured tables can select must be
/// an admitted target of the `//replacement/modal_runtime:modal-closure` proof.
#[no_mangle]
pub unsafe extern "C" fn rb_modal_dispatch(controller: u32) -> u32 {
    #[cfg(rb_s2_progress)]
    {
        use core::ptr::{read_volatile, write_volatile};
        use xm1_trace_wire::display_progress::*;
        let cell = |offset: u32| (ALIAS | (BASE + offset)) as *mut u32;
        write_volatile(cell(MODAL_DISPATCHES), read_volatile(cell(MODAL_DISPATCHES)).wrapping_add(1));
        write_volatile(cell(MODAL_LAST_CONTROLLER), controller);
    }
    #[cfg(all(target_arch = "arm", rb_modal75_owned))]
    if controller >= MACHINES {
        menu_engine::halt::halt(menu_engine::halt::Halt {
            entry: menu_engine::halt::UnitEntry::Modal,
            class: menu_engine::halt::HaltClass::MachineId,
            argument: controller,
        });
    }
    let controller = ControllerId::new(controller);
    let captured = unsafe { Captured::capture(controller) };
    #[cfg(rb_s2_progress)]
    {
        use xm1_trace_wire::display_progress::*;
        unsafe { core::ptr::write_volatile((ALIAS | (BASE + MODAL_LAST_EVENT)) as *mut u32, u32::from(captured.event.0)); }
    }
    let Some(cell_base) = captured.cell.present() else {
        return 0;
    };

    // The stock event, width and state loads at 0x00bfb06c/0x00bfb078/0x00bfb084
    // are LDRH (e19270b3/e19280b3/e19240b3).
    let prehook = residue(unsafe {
        rb_modal_call_prehook(
            controller.word(),
            u32::from(captured.state.0),
            u32::from(captured.event.0),
            controller.word().wrapping_mul(2),
        )
    });

    let index = CellIndex::compute(captured.event, captured.width, captured.state);
    let cell = CellAddress(CellAddress::offset(cell_base.0, index));
    let action = captured.action.entry(cell.action_index());
    #[cfg(xm1_c1)]
    let refused = c1::updater_entry(controller.word(), cell.action_index().0, action.map(ActionTarget::word));
    #[cfg(xm1_c1)]
    let action = if refused { None } else { action };

    #[cfg(not(rb_modal75_owned))]
    let (carried_first, carried_second, result) = match action {
        Some(target) => {
            #[cfg(xm1_c1)]
            xm1_trace::dispatched(xm1_trace::CensusSet::Modal, controller.word() as u16, cell.action_index().0);
            // The retained prehook returns with r2 still holding the event.
            let action_residue = residue(unsafe {
                rb_modal_call(
                    target.word(),
                    prehook.first,
                    prehook.second,
                    u32::from(captured.event.0),
                )
            });
            (action_residue.first, action_residue.second, action_residue.first)
        }
        None => (prehook.first, prehook.second, 0),
    };

    #[cfg(rb_modal75_owned)]
    let owned = owned_plan(controller, &captured, cell, action);
    #[cfg(rb_modal75_owned)]
    let owned_result = match owned {
        modal75::Plan::Owned { action: modal75::OwnedAction::Generic(generic), .. } => Some(modal75::run_generic(generic, &mut ArmServices).0),
        modal75::Plan::Owned { action: modal75::OwnedAction::Picker(picker_action, node), .. } => match picker::run(picker_action, node, &mut ArmPicker) {
            picker::Outcome::Result(result) => Some(result.0),
            picker::Outcome::Decline => None,
        },
        _ => None,
    };
    #[cfg(rb_modal75_owned)]
    let (carried_first, carried_second, result) = match (owned_result, action) {
        (Some(result), _) => (result, prehook.second, result),
        (None, Some(target)) => {
            #[cfg(xm1_c1)]
            xm1_trace::dispatched(xm1_trace::CensusSet::Modal, controller.word() as u16, cell.action_index().0);
            let action_residue = residue(unsafe {
                rb_modal_call(
                    target.word(),
                    prehook.first,
                    prehook.second,
                    u32::from(captured.event.0),
                )
            });
            (action_residue.first, action_residue.second, action_residue.first)
        }
        (None, None) => (prehook.first, prehook.second, 0),
    };
    #[cfg(xm1_c1)]
    let (carried_first, result) = if refused { (c1::REFUSED_RESULT, c1::REFUSED_RESULT) } else { (carried_first, result) };

    let high = cell.high();
    if let Some(index) = high.positive_index() {
        if let Some(target) = captured.transition.entry(index) {
            let _ = unsafe {
                rb_modal_call(
                    target.word(),
                    carried_first,
                    carried_second,
                    captured.transition.base(),
                )
            };
        }
    } else {
        #[cfg(not(rb_modal75_owned))]
        unsafe { core::ptr::write_volatile(state_cell(controller), high.state_value().0) };
        #[cfg(rb_modal75_owned)]
        unsafe { core::ptr::write_volatile(state_cell(controller), modal75::post_action_state(owned, high.0).unwrap_or(high.state_value().0)) };
    }

    result
}

/// Body-B candidate C1: the UI action entries that reach the firmware updater's request posters
/// (C1Writers' caller walk from the firmware writer 0x6ab4cc, the raw erase/program routines and
/// the adjustment commit; the writers inventory of #186, "Irrecoverable writers against the owned
/// dispatchers' tables"). On no session route.
#[cfg(xm1_c1)]
mod c1 {
    /// (controller, action word): posts 0x601, 0x600 (opens FWUP0002.DAT), 0x602, 0x603 (in root
    /// state 4 the firmware writer, then the adjustment commit).
    const UPDATER_ENTRIES: [(u32, u32); 4] = [(43, 0xc32410), (44, 0xc32488), (45, 0xc32518), (46, 0xc32588)];
    const SITE: u16 = 0x0383;

    /// Each stock entry returns 2 after posting; a refused entry returns the same without posting.
    pub const REFUSED_RESULT: u32 = 2;

    /// Whether the selected action is an updater entry; each refusal is a `PersistRefused` record
    /// (operation 1, record kind 0xf, offset = controller << 8 | action index, length 0).
    pub fn updater_entry(controller: u32, index: u16, word: Option<u32>) -> bool {
        let Some(word) = word else { return false };
        if !UPDATER_ENTRIES.contains(&(controller, word)) { return false; }
        xm1_trace::persist_refused(SITE, 0, 1, 0xf, 0, controller << 8 | u32::from(index), 0);
        true
    }
}
