use std::cell::RefCell;

use crate::lens_entries::{LensEntry, LENS_WORDS};
use crate::stock::{Argument, Machine};

struct LensMachine {
    words: [u32; 2],
    entered: RefCell<Vec<(u32, Vec<usize>)>>,
}

impl Machine for LensMachine {
    fn read_u8(&self, address: u32) -> u8 { panic!("byte read at {address:#x}") }
    fn read_u16(&self, address: u32) -> u16 { panic!("halfword read at {address:#x}") }
    fn read_u32(&self, address: u32) -> u32 {
        self.words[LENS_WORDS.iter().position(|&word| word == address).unwrap_or_else(|| panic!("word read at {address:#x}"))]
    }
    fn write_u8(&mut self, address: u32, _: u8) { panic!("write at {address:#x}") }
    fn write_u32(&mut self, address: u32, _: u32) { panic!("write at {address:#x}") }
    fn enter(&self, address: u32, arguments: &[usize]) -> u32 {
        self.entered.borrow_mut().push((address, arguments.to_vec()));
        7
    }
}

fn enter(words: [u32; 2], entry: LensEntry, arguments: &[Argument]) -> (Option<u32>, Vec<(u32, Vec<usize>)>) {
    let machine = LensMachine { words, entered: RefCell::default() };
    let result = machine.enter_lens(entry, arguments, &mut []);
    (result, machine.entered.into_inner())
}

#[test]
fn without_a_lens_every_entry_goes_out_as_stock_calls_it() {
    for (entry, address, arguments) in [
        (LensEntry::Start, 0x76_d8f8, vec![]),
        (LensEntry::Stop, 0x76_d950, vec![]),
        (LensEntry::ReportStatus, 0x76_f5dc, vec![0xf4_6f00, 1]),
        (LensEntry::SelectDrive, 0x76_f394, vec![2, 3, 1]),
        (LensEntry::SynchronizeAdjustment, 0x74_4c48, vec![0xf4_7200]),
        (LensEntry::Request, 0x74_2a6c, vec![9, 0]),
        (LensEntry::ReadAngularRate, 0x6b_7830, vec![0x100]),
        (LensEntry::RequestAngularRate, 0x6b_7840, vec![]),
    ] {
        let words: Vec<_> = arguments.iter().map(|&word| Argument::Word(word)).collect();
        let entered = vec![(address, arguments.iter().map(|&word| word as usize).collect())];
        assert_eq!(enter([0, 0], entry, &words), (Some(7), entered), "{entry:?}");
    }
}

#[test]
fn an_attached_or_unreadable_lens_withholds_the_entry() {
    for words in [[1, 0], [0, 1], [1, 1], [2, 0], [0, u32::MAX]] {
        assert_eq!(enter(words, LensEntry::Request, &[Argument::Word(5), Argument::Word(0)]), (None, vec![]), "{words:x?}");
    }
}
