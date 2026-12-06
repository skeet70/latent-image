extern crate menu_engine;
#[allow(dead_code)]
#[path = "present.rs"]
mod present;

use menu_engine::halt::{Halt, HaltClass, UnitEntry};
use present::{present, present_d40094, Byte, Dialog, Event, Node, Screen, Services, Word};

#[derive(Debug, Eq, PartialEq)]
enum Call { Preview, Node, Redraw(u16), Other }

struct Fake { node: u32, calls: Vec<Call> }

impl Fake {
    fn at(node: u32) -> Fake { Fake { node, calls: Vec::new() } }
}

impl Services for Fake {
    fn word(&mut self, _: Word) -> u32 { 0 }
    fn byte(&mut self, _: Byte) -> u8 { 0 }
    fn set_word(&mut self, _: Word, _: u32) {}
    fn set_byte(&mut self, _: Byte, _: u8) {}
    fn clear_preview(&mut self) { self.calls.push(Call::Preview) }
    fn node(&mut self) -> Node { self.calls.push(Call::Node); Node(self.node) }
    fn class(&mut self) -> u32 { self.calls.push(Call::Other); 0 }
    fn token(&mut self) -> u32 { self.calls.push(Call::Other); 0 }
    fn mode_d0(&mut self) -> u32 { self.calls.push(Call::Other); 0 }
    fn current(&mut self, _: u32, _: u32) -> u32 { self.calls.push(Call::Other); 0 }
    fn redraw(&mut self, screen: Screen) { self.calls.push(Call::Redraw(screen.0)) }
    fn dialog(&mut self, _: Dialog) { self.calls.push(Call::Other) }
    fn state_in(&mut self, _: u32, _: u32) -> u32 { self.calls.push(Call::Other); 0 }
    fn call_d38d28(&mut self, _: u32) { self.calls.push(Call::Other) }
    fn call_d18640(&mut self) { self.calls.push(Call::Other) }
    fn call_d1f0e0(&mut self) { self.calls.push(Call::Other) }
    fn call_d18bc4(&mut self) { self.calls.push(Call::Other) }
    fn call_d15904(&mut self) { self.calls.push(Call::Other) }
    fn call_61d018(&mut self) -> u32 { self.calls.push(Call::Other); 0 }
    fn call_61d1a4(&mut self) -> u32 { self.calls.push(Call::Other); 0 }
    fn call_63c28c(&mut self, _: u32) -> u32 { self.calls.push(Call::Other); 0 }
    fn call_d3b198(&mut self, _: u32, _: u32, _: u32) { self.calls.push(Call::Other) }
}

fn presenter(class: HaltClass, argument: u32) -> Result<(), Halt> {
    Err(Halt { entry: UnitEntry::Presenter, class, argument })
}

#[test]
fn an_event_other_than_0x816_halts_before_any_call() {
    for event in [0, 0x815, 0x817, 0x837, u32::MAX] {
        let mut arm = Fake::at(0);
        assert_eq!(present(&mut arm, Event(event)), presenter(HaltClass::PresenterEvent, event));
        assert!(arm.calls.is_empty());
        let mut path = Fake::at(0);
        assert_eq!(present_d40094(&mut path, Event(event)), presenter(HaltClass::PresenterEvent, event));
        assert!(path.calls.is_empty());
    }
}

#[test]
fn a_node_past_the_switch_halts_after_reading_it() {
    for node in [134, 135, 0x8000_0000, u32::MAX] {
        let mut arm = Fake::at(node);
        assert_eq!(present(&mut arm, Event(0x816)), presenter(HaltClass::PresenterNode, node));
        assert_eq!(arm.calls, [Call::Preview, Call::Node]);
    }
}

#[test]
fn every_node_of_the_switch_is_handled() {
    for node in 0..=133 {
        assert_eq!(present(&mut Fake::at(node), Event(0x816)), Ok(()), "node {node}");
    }
    let mut last = Fake::at(133);
    present(&mut last, Event(0x816)).unwrap();
    assert_eq!(last.calls, [Call::Preview, Call::Node, Call::Redraw(0x165)]);
}

#[test]
fn the_d40094_path_halts_on_a_presenter_node_it_forwards() {
    struct Forward(Fake);
    impl Services for Forward {
        fn word(&mut self, cell: Word) -> u32 { if cell == Word(0x0094_f66c) { 0xf000 } else { 0 } }
        fn byte(&mut self, cell: Byte) -> u8 { self.0.byte(cell) }
        fn set_word(&mut self, cell: Word, value: u32) { self.0.set_word(cell, value) }
        fn set_byte(&mut self, cell: Byte, value: u8) { self.0.set_byte(cell, value) }
        fn clear_preview(&mut self) { self.0.clear_preview() }
        fn node(&mut self) -> Node { self.0.node() }
        fn class(&mut self) -> u32 { self.0.class() }
        fn token(&mut self) -> u32 { self.0.token() }
        fn mode_d0(&mut self) -> u32 { self.0.mode_d0() }
        fn current(&mut self, property: u32, bank: u32) -> u32 { self.0.current(property, bank) }
        fn redraw(&mut self, screen: Screen) { self.0.redraw(screen) }
        fn dialog(&mut self, dialog: Dialog) { self.0.dialog(dialog) }
        fn state_in(&mut self, low: u32, high: u32) -> u32 { self.0.state_in(low, high) }
        fn call_d38d28(&mut self, code: u32) { self.0.call_d38d28(code) }
        fn call_d18640(&mut self) { self.0.call_d18640() }
        fn call_d1f0e0(&mut self) { self.0.call_d1f0e0() }
        fn call_d18bc4(&mut self) { self.0.call_d18bc4() }
        fn call_d15904(&mut self) { self.0.call_d15904() }
        fn call_61d018(&mut self) -> u32 { self.0.call_61d018() }
        fn call_61d1a4(&mut self) -> u32 { self.0.call_61d1a4() }
        fn call_63c28c(&mut self, value: u32) -> u32 { self.0.call_63c28c(value) }
        fn call_d3b198(&mut self, code: u32, first: u32, second: u32) { self.0.call_d3b198(code, first, second) }
    }
    let mut path = Forward(Fake::at(200));
    assert_eq!(present_d40094(&mut path, Event(0x816)), presenter(HaltClass::PresenterNode, 200));
}
