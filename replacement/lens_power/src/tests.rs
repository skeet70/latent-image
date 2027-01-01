use crate::supply::{switch_on, Contacts, Pins, Register, Start, Ticks};

const LOGIC_ON: u32 = 0x8000_8000;

struct Lens { port0: u32, port2: u32, port13: u32, stores: Vec<(Register, u32)> }
impl Pins for Lens {
    fn load(&mut self, register: Register) -> u32 {
        match register { Register::Port0Input => self.port0, Register::Port2Input => self.port2, Register::Port13Input => self.port13, _ => 0 }
    }
    fn store(&mut self, register: Register, value: u32) { self.stores.push((register, value)); }
    fn update(&mut self, _: Register, _: u32, _: u32) {}
    fn wait(&mut self, _: Ticks) {}
}

#[test]
fn one_wrong_contact_keeps_the_second_supply_off() {
    let start = Start { first: false, second: false };
    let lens = |port0, port2, port13| Lens { port0, port2, port13, stores: Vec::new() };
    let mut fitting = lens(0x80, 0x1000, 0x120);
    assert_eq!(switch_on(&mut fitting, start), Contacts::Fitting);
    assert!(fitting.stores.contains(&(Register::Port2Level, LOGIC_ON)));
    for mut wrong in [lens(0x90, 0x1000, 0x120), lens(0, 0x1000, 0x120), lens(0x80, 0, 0x120), lens(0x80, 0x1000, 0x20), lens(0x80, 0x1000, 0x124), lens(0x80, 0x1000, 0x100)] {
        assert_eq!(switch_on(&mut wrong, start), Contacts::Refused);
        assert!(!wrong.stores.contains(&(Register::Port2Level, LOGIC_ON)));
    }
}
